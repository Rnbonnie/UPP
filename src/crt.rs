//! The CRT owns a separate on-exit table for every DLL. Calling exit from
//! the executable must not drain DLL tables while those modules are attached.
use std::{
    collections::HashMap,
    sync::{LazyLock, Mutex},
};
use tux_crt::runtime::OnexitTable;
static TABLES: LazyLock<Mutex<HashMap<usize, Vec<usize>>>> = LazyLock::new(Default::default);

extern "win64" fn init(table: *mut OnexitTable) -> i32 {
    let rc = tux_crt::runtime::crt_initialize_onexit_table(table);
    if rc == 0 {
        TABLES.lock().unwrap().entry(table as usize).or_default();
    }
    rc
}
extern "win64" fn register(table: *mut OnexitTable, f: usize) -> i32 {
    if table.is_null() || f == 0 {
        return -1;
    }
    TABLES
        .lock()
        .unwrap()
        .entry(table as usize)
        .or_default()
        .push(f);
    0
}
extern "win64" fn execute(table: *mut OnexitTable) -> i32 {
    if table.is_null() {
        return -1;
    }
    // A callback can register additional callbacks. Do not hold the lock over a call.
    loop {
        let mut tables = TABLES.lock().unwrap();
        let Some(f) = tables.get_mut(&(table as usize)).and_then(Vec::pop) else {
            tables.remove(&(table as usize));
            break;
        };
        drop(tables);
        let cb: unsafe extern "win64" fn() = unsafe { std::mem::transmute(f) };
        unsafe { cb() };
    }
    0
}
extern "win64" fn exit(code: i32) -> ! {
    eprintln!("[upp] guest exit({code})");
    tux_crt::runtime::crt_exit(code)
}
extern "win64" fn rint(x: f64) -> f64 { x.round_ties_even() }
extern "win64" fn rintf(x: f32) -> f32 { x.round_ties_even() }
extern "win64" fn lrintf(x: f32) -> i32 { x.round_ties_even() as i32 }
extern "win64" fn llrint(x: f64) -> i64 { x.round_ties_even() as i64 }
extern "win64" fn llrintf(x: f32) -> i64 { x.round_ties_even() as i64 }

pub fn lookup(dll: &str, name: &str) -> Option<usize> {
    let dll = tux_kernel::registry::normalize_dll_name(dll);
    if !tux_crt::is_crt_dll(&dll) {
        return None;
    }
    let target = name.strip_prefix("_o_").unwrap_or(name);
    if let Some(addr)=crate::files::lookup(target){return Some(addr);}
    let addr = match target {
        "_initialize_onexit_table" => init as *const (),
        "_register_onexit_function" => register as *const (),
        "_execute_onexit_table" => execute as *const (),
        "exit" => exit as *const (),
        "_exit" => tux_crt::runtime::crt_quick_exit as *const (),
        // Round to integer in the default (nearest, ties to even) mode; long is 32-bit.
        "rint" => rint as *const (),
        "rintf" => rintf as *const (),
        "lrintf" => lrintf as *const (),
        "llrint" => llrint as *const (),
        "llrintf" => llrintf as *const (),
        _ if dll.starts_with("api-ms-win-crt-private-") && target != name => {
            return tux_crt::lookup_symbol(target)
        }
        _ => return None,
    };
    Some(addr as usize)
}
