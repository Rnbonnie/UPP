//! Dynamic function tables (unwind data for generated code): RtlAddGrowableFunctionTable,
//! RtlGrowFunctionTable, RtlDeleteGrowableFunctionTable, RtlAddFunctionTable and
//! RtlDeleteFunctionTable. JIT engines such as V8 resolve them from ntdll with
//! GetProcAddress and call them unchecked. Entries go to the unwinder's .pdata store,
//! so exceptions in generated code unwind like those in loaded images.
use std::{collections::HashMap, sync::Mutex};
use tux_pe::PdataEntry;

/// RUNTIME_FUNCTION: BeginAddress, EndAddress, UnwindData (RVAs from the range base).
#[repr(C)]
#[derive(Clone, Copy)]
struct RuntimeFunction {
    begin: u32,
    end: u32,
    unwind: u32,
}

struct Table {
    entries: usize,
    base: usize,
    size: usize,
}
static TABLES: Mutex<Option<HashMap<usize, Table>>> = Mutex::new(None);

unsafe fn register(entries: usize, count: u32, base: usize, size: usize) {
    let list = (0..count as usize)
        .map(|i| {
            let rf = (entries as *const RuntimeFunction).add(i);
            let RuntimeFunction { begin, end, unwind } = rf.read_unaligned();
            PdataEntry {
                begin_va: base + begin as usize,
                end_va: base + end as usize,
                unwind_va: base + unwind as usize,
                entry_va: rf as usize,
            }
        })
        .collect();
    tux_abi::register_pdata(base, size, list);
}

unsafe extern "win64" fn add_growable(handle: *mut usize, entries: usize, count: u32, _max: u32,
                                      range_base: usize, range_end: usize) -> u32 {
    if handle.is_null() || entries == 0 || range_end <= range_base {
        return 0xC000_000D; // STATUS_INVALID_PARAMETER
    }
    register(entries, count, range_base, range_end - range_base);
    TABLES.lock().unwrap().get_or_insert_with(HashMap::new)
        .insert(range_base, Table { entries, base: range_base, size: range_end - range_base });
    *handle = range_base;
    0
}

unsafe extern "win64" fn grow(handle: usize, count: u32) {
    if let Some(t) = TABLES.lock().unwrap().as_ref().and_then(|m| m.get(&handle)) {
        register(t.entries, count, t.base, t.size);
    }
}

unsafe extern "win64" fn delete_growable(handle: usize) {
    if TABLES.lock().unwrap().as_mut().and_then(|m| m.remove(&handle)).is_some() {
        tux_abi::register_pdata(handle, 0, Vec::new());
    }
}

/// RtlAddFunctionTable(FunctionTable, EntryCount, BaseAddress) -> BOOLEAN.
unsafe extern "win64" fn add(entries: usize, count: u32, base: usize) -> u8 {
    if entries == 0 || count == 0 {
        return 0;
    }
    // A loaded image already owns its .pdata; keep it.
    if tux_abi::lookup_image_base(base) == Some(base) {
        return 1;
    }
    let end = (0..count as usize)
        .map(|i| (entries as *const RuntimeFunction).add(i).read_unaligned().end as usize)
        .max()
        .unwrap_or(0);
    register(entries, count, base, end);
    TABLES.lock().unwrap().get_or_insert_with(HashMap::new).insert(entries, Table { entries, base, size: end });
    1
}

unsafe extern "win64" fn delete(entries: usize) -> u8 {
    match TABLES.lock().unwrap().as_mut().and_then(|m| m.remove(&entries)) {
        Some(t) => {
            tux_abi::register_pdata(t.base, 0, Vec::new());
            1
        }
        None => 0,
    }
}

pub fn lookup(dll: &str, name: &str) -> Option<usize> {
    let dll = tux_kernel::registry::normalize_dll_name(dll);
    if !matches!(dll.as_str(), "ntdll.dll" | "kernel32.dll" | "kernelbase.dll")
        && !dll.starts_with("api-ms-win-core-rtlsupport-")
    {
        return None;
    }
    let f: *const () = match name {
        "RtlAddGrowableFunctionTable" => add_growable as _,
        "RtlGrowFunctionTable" => grow as _,
        "RtlDeleteGrowableFunctionTable" => delete_growable as _,
        "RtlAddFunctionTable" => add as _,
        "RtlDeleteFunctionTable" => delete as _,
        _ => return None,
    };
    Some(f as usize)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn growable_table_feeds_the_unwinder() {
        let code = vec![0xc3u8; 0x1000];
        let base = code.as_ptr() as usize;
        let table = [RuntimeFunction { begin: 0x10, end: 0x20, unwind: 0x800 },
                     RuntimeFunction { begin: 0x40, end: 0x80, unwind: 0x900 }];
        let mut handle = 0;
        unsafe {
            assert_eq!(add_growable(&mut handle, table.as_ptr() as usize, 1, 2, base, base + 0x1000), 0);
            assert_eq!(tux_abi::lookup_function_entry(base + 0x18).map(|e| e.1.unwind_va), Some(base + 0x800));
            assert!(tux_abi::lookup_function_entry(base + 0x50).is_none());
            grow(handle, 2);
            assert_eq!(tux_abi::lookup_function_entry(base + 0x50).map(|e| e.1.begin_va), Some(base + 0x40));
            delete_growable(handle);
            assert!(tux_abi::lookup_function_entry(base + 0x18).is_none());
        }
    }
}
