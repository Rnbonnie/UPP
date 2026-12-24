//! OLEAUT32 BSTR, VARIANT, and per-thread COM error info helpers.
use std::{cell::Cell, ptr};
use tux_kernel::kernel32::{win_heap_alloc, win_heap_free};

type Hr = i32;
const S_OK: Hr = 0;
const S_FALSE: Hr = 1;
const E_POINTER: Hr = 0x8000_4003u32 as Hr;
const E_INVALIDARG: Hr = 0x8007_0057u32 as Hr;

const VT_EMPTY: u16 = 0;
const VT_BSTR: u16 = 8;
const VT_DISPATCH: u16 = 9;
const VT_UNKNOWN: u16 = 13;

// Shared per-thread slot for COM IErrorInfo and WinRT IRestrictedErrorInfo.
thread_local! {
    static ERROR_INFO: Cell<usize> = const { Cell::new(0) };
}

pub unsafe fn com_add_ref(obj: usize) {
    if obj == 0 {
        return;
    }
    let vtbl = *(obj as *const *const usize);
    let add_ref: unsafe extern "win64" fn(usize) -> u32 = std::mem::transmute(*vtbl.add(1));
    add_ref(obj);
}

pub unsafe fn com_release(obj: usize) {
    if obj == 0 {
        return;
    }
    let vtbl = *(obj as *const *const usize);
    let release: unsafe extern "win64" fn(usize) -> u32 = std::mem::transmute(*vtbl.add(2));
    release(obj);
}

pub unsafe fn com_query_interface(obj: usize, iid: &[u8; 16], out: *mut usize) -> Hr {
    if obj == 0 || out.is_null() {
        return E_POINTER;
    }
    *out = 0;
    let vtbl = *(obj as *const *const usize);
    let qi: unsafe extern "win64" fn(usize, *const [u8; 16], *mut usize) -> Hr =
        std::mem::transmute(*vtbl);
    qi(obj, iid, out)
}

pub fn peek_error_info() -> usize {
    ERROR_INFO.with(Cell::get)
}

pub fn take_error_info() -> usize {
    ERROR_INFO.with(|slot| slot.replace(0))
}

pub unsafe fn swap_error_info(new_info: usize) {
    if new_info != 0 {
        com_add_ref(new_info);
    }
    let prev = ERROR_INFO.with(|slot| slot.replace(new_info));
    if prev != 0 {
        com_release(prev);
    }
}

pub unsafe extern "win64" fn sys_alloc_string_len(input: *const u16, len: u32) -> *mut u16 {
    let byte_len = match len.checked_mul(2) {
        Some(n) => n,
        None => return ptr::null_mut(),
    };
    let total = match (byte_len as usize).checked_add(6) {
        Some(n) => n,
        None => return ptr::null_mut(),
    };
    let base = win_heap_alloc(0, 8 /* HEAP_ZERO_MEMORY */, total) as *mut u8;
    if base.is_null() {
        return ptr::null_mut();
    }
    (base as *mut u32).write_unaligned(byte_len);
    let data = base.add(4) as *mut u16;
    if !input.is_null() && len > 0 {
        ptr::copy_nonoverlapping(input, data, len as usize);
    }
    *data.add(len as usize) = 0;
    data
}

pub unsafe extern "win64" fn sys_alloc_string(input: *const u16) -> *mut u16 {
    if input.is_null() {
        return ptr::null_mut();
    }
    let mut len = 0usize;
    while *input.add(len) != 0 {
        len += 1;
    }
    if len > u32::MAX as usize / 2 {
        return ptr::null_mut();
    }
    sys_alloc_string_len(input, len as u32)
}

pub unsafe fn alloc_bstr_from_utf16(units: &[u16]) -> *mut u16 {
    sys_alloc_string_len(units.as_ptr(), units.len() as u32)
}

pub unsafe extern "win64" fn sys_free_string(bstr: *mut u16) {
    if !bstr.is_null() {
        let base = (bstr as *mut u8).sub(4) as usize;
        win_heap_free(0, 0, base);
    }
}

pub unsafe extern "win64" fn sys_string_len(bstr: *const u16) -> u32 {
    if bstr.is_null() {
        return 0;
    }
    let byte_len = ((bstr as *const u8).sub(4) as *const u32).read_unaligned();
    byte_len / 2
}

pub unsafe extern "win64" fn variant_init(var: *mut u8) {
    if !var.is_null() {
        (var as *mut u16).write_unaligned(VT_EMPTY);
    }
}

pub unsafe extern "win64" fn variant_clear(var: *mut u8) -> Hr {
    if var.is_null() {
        return E_INVALIDARG;
    }
    let vt = (var as *const u16).read_unaligned();
    let payload = var.add(8) as *mut usize;
    match vt {
        VT_BSTR => {
            let bstr = payload.read_unaligned() as *mut u16;
            sys_free_string(bstr);
            payload.write_unaligned(0);
        }
        VT_DISPATCH | VT_UNKNOWN => {
            let unk = payload.read_unaligned();
            if unk != 0 {
                com_release(unk);
                payload.write_unaligned(0);
            }
        }
        _ => {}
    }
    (var as *mut u16).write_unaligned(VT_EMPTY);
    S_OK
}

pub unsafe extern "win64" fn get_error_info(reserved: u32, out: *mut usize) -> Hr {
    if reserved != 0 {
        return E_INVALIDARG;
    }
    if out.is_null() {
        return E_POINTER;
    }
    let obj = take_error_info();
    *out = obj;
    if obj != 0 { S_OK } else { S_FALSE }
}

pub unsafe extern "win64" fn set_error_info(reserved: u32, info: usize) -> Hr {
    if reserved != 0 {
        return E_INVALIDARG;
    }
    swap_error_info(info);
    S_OK
}

pub fn lookup(dll: &str, name: &str) -> Option<usize> {
    let norm = tux_kernel::registry::normalize_dll_name(dll);
    if norm != "oleaut32.dll" {
        return None;
    }
    let addr = match name {
        "SysAllocString" | "#2" => sys_alloc_string as *const (),
        "SysAllocStringLen" | "#4" => sys_alloc_string_len as *const (),
        "SysFreeString" | "#6" => sys_free_string as *const (),
        "SysStringLen" | "#7" => sys_string_len as *const (),
        "VariantInit" | "#8" => variant_init as *const (),
        "VariantClear" | "#9" => variant_clear as *const (),
        "GetErrorInfo" | "#200" => get_error_info as *const (),
        "SetErrorInfo" | "#201" => set_error_info as *const (),
        _ => return None,
    };
    Some(addr as usize)
}
