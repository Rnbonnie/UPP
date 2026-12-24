//! WinRT restricted error info and language exception error info.
use super::*;
use crate::oleaut;
use std::sync::atomic::{AtomicU32, Ordering};

// {1cf2b120-547d-101b-8e65-08002b2bd119}
const IERROR_INFO: Guid = [
    0x20, 0xb1, 0xf2, 0x1c, 0x7d, 0x54, 0x1b, 0x10, 0x8e, 0x65, 0x08, 0x00, 0x2b, 0x2b, 0xd1, 0x19,
];
// {82ba7092-4c88-427d-a7bc-16dd93feb67e}
const IRESTRICTED_ERROR_INFO: Guid = [
    0x92, 0x70, 0xba, 0x82, 0x88, 0x4c, 0x7d, 0x42, 0xa7, 0xbc, 0x16, 0xdd, 0x93, 0xfe, 0xb6, 0x7e,
];
// {04a2dbf3-df83-116c-0946-0812abf6e07d}
const ILANG_EXC_ERROR_INFO: Guid = [
    0xf3, 0xdb, 0xa2, 0x04, 0x83, 0xdf, 0x6c, 0x11, 0x09, 0x46, 0x08, 0x12, 0xab, 0xf6, 0xe0, 0x7d,
];
// {5746e5c4-5b97-424c-b620-2822915734dd}
const ILANG_EXC_ERROR_INFO2: Guid = [
    0xc4, 0xe5, 0x46, 0x57, 0x97, 0x5b, 0x4c, 0x42, 0xb6, 0x20, 0x28, 0x22, 0x91, 0x57, 0x34, 0xdd,
];

#[repr(C)]
struct RestrictedVtbl {
    query: unsafe extern "win64" fn(*mut ErrorObj, *const Guid, *mut usize) -> Hr,
    add_ref: unsafe extern "win64" fn(*mut ErrorObj) -> u32,
    release: unsafe extern "win64" fn(*mut ErrorObj) -> u32,
    get_details: unsafe extern "win64" fn(
        *mut ErrorObj,
        *mut *mut u16,
        *mut Hr,
        *mut *mut u16,
        *mut *mut u16,
    ) -> Hr,
    get_reference: unsafe extern "win64" fn(*mut ErrorObj, *mut *mut u16) -> Hr,
}

#[repr(C)]
struct ErrorInfoVtbl {
    query: unsafe extern "win64" fn(*mut usize, *const Guid, *mut usize) -> Hr,
    add_ref: unsafe extern "win64" fn(*mut usize) -> u32,
    release: unsafe extern "win64" fn(*mut usize) -> u32,
    get_guid: unsafe extern "win64" fn(*mut usize, *mut Guid) -> Hr,
    get_source: unsafe extern "win64" fn(*mut usize, *mut *mut u16) -> Hr,
    get_description: unsafe extern "win64" fn(*mut usize, *mut *mut u16) -> Hr,
    get_help_file: unsafe extern "win64" fn(*mut usize, *mut *mut u16) -> Hr,
    get_help_context: unsafe extern "win64" fn(*mut usize, *mut u32) -> Hr,
}

#[repr(C)]
struct LangExcVtbl {
    query: unsafe extern "win64" fn(*mut usize, *const Guid, *mut usize) -> Hr,
    add_ref: unsafe extern "win64" fn(*mut usize) -> u32,
    release: unsafe extern "win64" fn(*mut usize) -> u32,
    get_lang_exc: unsafe extern "win64" fn(*mut usize, *mut usize) -> Hr,
    get_prev: unsafe extern "win64" fn(*mut usize, *mut usize) -> Hr,
    capture_prop: unsafe extern "win64" fn(*mut usize, usize) -> Hr,
    get_prop_head: unsafe extern "win64" fn(*mut usize, *mut usize) -> Hr,
}

#[repr(C)]
struct ErrorObj {
    restricted_vtbl: &'static RestrictedVtbl,
    error_info_vtbl: &'static ErrorInfoVtbl,
    lang_exc_vtbl: &'static LangExcVtbl,
    refs: AtomicU32,
    hr: Hr,
    message: Vec<u16>,
    lang_exc: usize,
}

static RESTRICTED_VTBL: RestrictedVtbl = RestrictedVtbl {
    query: restricted_qi,
    add_ref: restricted_add_ref,
    release: restricted_release,
    get_details,
    get_reference,
};
static ERROR_INFO_VTBL: ErrorInfoVtbl = ErrorInfoVtbl {
    query: error_info_qi,
    add_ref: error_info_add_ref,
    release: error_info_release,
    get_guid,
    get_source,
    get_description,
    get_help_file,
    get_help_context,
};
static LANG_EXC_VTBL: LangExcVtbl = LangExcVtbl {
    query: lang_exc_qi,
    add_ref: lang_exc_add_ref,
    release: lang_exc_release,
    get_lang_exc,
    get_prev,
    capture_prop,
    get_prop_head,
};

unsafe fn from_error_info(this: *mut usize) -> *mut ErrorObj {
    (this as *mut u8).sub(std::mem::offset_of!(ErrorObj, error_info_vtbl)) as *mut ErrorObj
}

unsafe fn from_lang_exc(this: *mut usize) -> *mut ErrorObj {
    (this as *mut u8).sub(std::mem::offset_of!(ErrorObj, lang_exc_vtbl)) as *mut ErrorObj
}

unsafe extern "win64" fn restricted_qi(this: *mut ErrorObj, iid: *const Guid, out: *mut usize) -> Hr {
    if out.is_null() {
        return POINTER;
    }
    *out = 0;
    if iid.is_null() {
        return POINTER;
    }
    let ptr = match *iid {
        UNKNOWN | IRESTRICTED_ERROR_INFO => this as usize,
        IERROR_INFO => &mut (*this).error_info_vtbl as *mut _ as usize,
        ILANG_EXC_ERROR_INFO | ILANG_EXC_ERROR_INFO2 => &mut (*this).lang_exc_vtbl as *mut _ as usize,
        _ => return NO_INTERFACE,
    };
    restricted_add_ref(this);
    *out = ptr;
    0
}

unsafe extern "win64" fn restricted_add_ref(this: *mut ErrorObj) -> u32 {
    (*this).refs.fetch_add(1, Ordering::Relaxed) + 1
}

unsafe extern "win64" fn restricted_release(this: *mut ErrorObj) -> u32 {
    let prev = (*this).refs.fetch_sub(1, Ordering::Release);
    if prev == 1 {
        std::sync::atomic::fence(Ordering::Acquire);
        let obj = Box::from_raw(this);
        if obj.lang_exc != 0 {
            oleaut::com_release(obj.lang_exc);
        }
        0
    } else {
        prev - 1
    }
}

unsafe extern "win64" fn get_details(
    this: *mut ErrorObj,
    description: *mut *mut u16,
    error: *mut Hr,
    restricted_description: *mut *mut u16,
    capability_sid: *mut *mut u16,
) -> Hr {
    let obj = &*this;
    if !description.is_null() {
        *description = oleaut::alloc_bstr_from_utf16(&obj.message);
    }
    if !error.is_null() {
        *error = obj.hr;
    }
    if !restricted_description.is_null() {
        *restricted_description = oleaut::alloc_bstr_from_utf16(&obj.message);
    }
    if !capability_sid.is_null() {
        *capability_sid = ptr::null_mut();
    }
    0
}

unsafe extern "win64" fn get_reference(_this: *mut ErrorObj, reference: *mut *mut u16) -> Hr {
    if !reference.is_null() {
        *reference = ptr::null_mut();
    }
    0
}

unsafe extern "win64" fn error_info_qi(this: *mut usize, iid: *const Guid, out: *mut usize) -> Hr {
    restricted_qi(from_error_info(this), iid, out)
}
unsafe extern "win64" fn error_info_add_ref(this: *mut usize) -> u32 {
    restricted_add_ref(from_error_info(this))
}
unsafe extern "win64" fn error_info_release(this: *mut usize) -> u32 {
    restricted_release(from_error_info(this))
}
unsafe extern "win64" fn get_guid(_this: *mut usize, guid: *mut Guid) -> Hr {
    if guid.is_null() {
        return POINTER;
    }
    *guid = [0; 16];
    0
}
unsafe extern "win64" fn get_source(_this: *mut usize, out: *mut *mut u16) -> Hr {
    if out.is_null() {
        return POINTER;
    }
    *out = ptr::null_mut();
    0
}
unsafe extern "win64" fn get_description(this: *mut usize, out: *mut *mut u16) -> Hr {
    if out.is_null() {
        return POINTER;
    }
    let obj = &*from_error_info(this);
    *out = oleaut::alloc_bstr_from_utf16(&obj.message);
    0
}
unsafe extern "win64" fn get_help_file(_this: *mut usize, out: *mut *mut u16) -> Hr {
    if out.is_null() {
        return POINTER;
    }
    *out = ptr::null_mut();
    0
}
unsafe extern "win64" fn get_help_context(_this: *mut usize, out: *mut u32) -> Hr {
    if out.is_null() {
        return POINTER;
    }
    *out = 0;
    0
}

unsafe extern "win64" fn lang_exc_qi(this: *mut usize, iid: *const Guid, out: *mut usize) -> Hr {
    restricted_qi(from_lang_exc(this), iid, out)
}
unsafe extern "win64" fn lang_exc_add_ref(this: *mut usize) -> u32 {
    restricted_add_ref(from_lang_exc(this))
}
unsafe extern "win64" fn lang_exc_release(this: *mut usize) -> u32 {
    restricted_release(from_lang_exc(this))
}
unsafe extern "win64" fn get_lang_exc(this: *mut usize, out: *mut usize) -> Hr {
    if out.is_null() {
        return POINTER;
    }
    let obj = &*from_lang_exc(this);
    if obj.lang_exc != 0 {
        oleaut::com_add_ref(obj.lang_exc);
    }
    *out = obj.lang_exc;
    0
}
unsafe extern "win64" fn get_prev(_this: *mut usize, out: *mut usize) -> Hr {
    if out.is_null() {
        return POINTER;
    }
    *out = 0;
    0
}
unsafe extern "win64" fn capture_prop(_this: *mut usize, _exc: usize) -> Hr {
    0
}
unsafe extern "win64" fn get_prop_head(_this: *mut usize, out: *mut usize) -> Hr {
    if out.is_null() {
        return POINTER;
    }
    *out = 0;
    0
}

unsafe fn store_error(hr: Hr, message: Vec<u16>, lang_exc: usize) {
    if lang_exc != 0 {
        oleaut::com_add_ref(lang_exc);
    }
    let obj = Box::into_raw(Box::new(ErrorObj {
        restricted_vtbl: &RESTRICTED_VTBL,
        error_info_vtbl: &ERROR_INFO_VTBL,
        lang_exc_vtbl: &LANG_EXC_VTBL,
        refs: AtomicU32::new(1),
        hr,
        message,
        lang_exc,
    }));
    // Transfer initial ref into TLS directly.
    let prev = oleaut::take_error_info();
    if prev != 0 {
        oleaut::com_release(prev);
    }
    let _ = oleaut::set_error_info(0, obj as usize);
    restricted_release(obj);
}

unsafe fn hstring_to_vec(msg: H) -> Vec<u16> {
    let mut len = 0u32;
    let ptr = raw(msg, &mut len);
    if ptr.is_null() || len == 0 {
        return Vec::new();
    }
    slice::from_raw_parts(ptr, len as usize).to_vec()
}

pub unsafe extern "win64" fn originate_error(hr: Hr, msg: H) -> i32 {
    if hr >= 0 {
        return 0;
    }
    let text = hstring_to_vec(msg);
    eprintln!(
        "[upp] RoOriginateError({:#x}, {:?})",
        hr as u32,
        String::from_utf16_lossy(&text)
    );
    store_error(hr, text, 0);
    1
}

pub unsafe extern "win64" fn originate_error_w(hr: Hr, cch_max: u32, msg: *const u16) -> i32 {
    if hr >= 0 {
        return 0;
    }
    let mut text = Vec::new();
    if !msg.is_null() {
        let mut i = 0usize;
        while i < cch_max as usize && *msg.add(i) != 0 {
            text.push(*msg.add(i));
            i += 1;
        }
    }
    eprintln!(
        "[upp] RoOriginateErrorW({:#x}, {:?})",
        hr as u32,
        String::from_utf16_lossy(&text)
    );
    store_error(hr, text, 0);
    1
}

pub unsafe extern "win64" fn originate_language_exception(
    hr: Hr,
    msg: H,
    lang_exc: usize,
) -> i32 {
    let text = hstring_to_vec(msg);
    eprintln!(
        "[upp] RoOriginateLanguageException({:#x}, {:?}, exc={:#x})",
        hr as u32,
        String::from_utf16_lossy(&text),
        lang_exc
    );
    store_error(hr, text, lang_exc);
    1
}

pub unsafe extern "win64" fn transform_error(old_hr: Hr, new_hr: Hr, msg: H) -> i32 {
    if old_hr == new_hr {
        return 0;
    }
    if new_hr >= 0 {
        return 0;
    }
    originate_error(new_hr, msg)
}

pub unsafe extern "win64" fn get_restricted_error_info(out: *mut usize) -> Hr {
    if out.is_null() {
        return POINTER;
    }
    *out = 0;
    let obj = oleaut::take_error_info();
    if obj == 0 {
        return 1; // S_FALSE
    }
    let hr = oleaut::com_query_interface(obj, &IRESTRICTED_ERROR_INFO, out);
    oleaut::com_release(obj);
    if hr >= 0 { 0 } else { 1 }
}

pub unsafe extern "win64" fn set_restricted_error_info(info: usize) -> Hr {
    oleaut::set_error_info(0, info)
}

unsafe fn log_error_info(prefix: &str, info: usize) {
    if info == 0 {
        return;
    }
    let mut rei = 0usize;
    if oleaut::com_query_interface(info, &IRESTRICTED_ERROR_INFO, &mut rei) >= 0 && rei != 0 {
        let vtbl = *(rei as *const *const usize);
        let gd: unsafe extern "win64" fn(
            usize,
            *mut *mut u16,
            *mut Hr,
            *mut *mut u16,
            *mut *mut u16,
        ) -> Hr = std::mem::transmute(*vtbl.add(3));
        let mut desc = ptr::null_mut();
        let mut rdesc = ptr::null_mut();
        let mut cap = ptr::null_mut();
        let mut hr = 0i32;
        if gd(rei, &mut desc, &mut hr, &mut rdesc, &mut cap) >= 0 {
            let d = if desc.is_null() {
                String::new()
            } else {
                let n = oleaut::sys_string_len(desc) as usize;
                String::from_utf16_lossy(slice::from_raw_parts(desc, n))
            };
            let rd = if rdesc.is_null() {
                String::new()
            } else {
                let n = oleaut::sys_string_len(rdesc) as usize;
                String::from_utf16_lossy(slice::from_raw_parts(rdesc, n))
            };
            eprintln!("[upp] {prefix}: hr={:#x} desc={d:?} restricted={rd:?}", hr as u32);
            oleaut::sys_free_string(desc);
            oleaut::sys_free_string(rdesc);
            oleaut::sys_free_string(cap);
        }
        oleaut::com_release(rei);
    }
}

pub unsafe extern "win64" fn report_unhandled_error(info: usize) -> Hr {
    log_error_info("RoReportUnhandledError", info);
    0
}

pub extern "win64" fn capture_error_context(_hr: Hr) -> Hr {
    0
}

pub unsafe extern "win64" fn fail_fast_with_error_context(hr: Hr) -> ! {
    eprintln!("[upp] RoFailFastWithErrorContext({:#x})", hr as u32);
    let info = oleaut::peek_error_info();
    if info != 0 {
        log_error_info("fail-fast context", info);
    }
    std::process::exit(102);
}

pub fn lookup(dll: &str, symbol: &str) -> Option<usize> {
    if dll != "combase.dll" && !dll.starts_with("api-ms-win-core-winrt-error-") {
        return None;
    }
    let addr = match symbol {
        "RoOriginateError" => originate_error as *const (),
        "RoOriginateErrorW" => originate_error_w as *const (),
        "RoOriginateLanguageException" => originate_language_exception as *const (),
        "RoTransformError" => transform_error as *const (),
        "GetRestrictedErrorInfo" => get_restricted_error_info as *const (),
        "SetRestrictedErrorInfo" => set_restricted_error_info as *const (),
        "RoReportUnhandledError" => report_unhandled_error as *const (),
        "RoCaptureErrorContext" => capture_error_context as *const (),
        "RoFailFastWithErrorContext" => fail_fast_with_error_context as *const (),
        _ => return None,
    };
    Some(addr as usize)
}
