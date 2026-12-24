//! Windows.UI.Text.Core for a host without an input method editor.
//! Edit contexts accept every notification and never raise events, so text input
//! reaches the title only through WM_CHAR messages.
use super::*;
use std::sync::atomic::{AtomicI64, Ordering};

pub(super) const CLASS: &str = "Windows.UI.Text.Core.CoreTextServicesManager";

const fn guid(v: u128) -> Guid {
    let b = v.to_be_bytes();
    [b[3], b[2], b[1], b[0], b[5], b[4], b[7], b[6], b[8], b[9], b[10], b[11], b[12], b[13], b[14], b[15]]
}
const IAGILE_OBJECT: Guid = guid(0x94ea2b94_e9cc_49e0_c0ff_ee64ca8f5b90);
const ISTATICS: Guid = guid(0x1520a388_e2cf_4d65_aeb9_b32d86fe39b9);

#[repr(C)]
struct Obj {
    vtbl: *const *const (),
    name: &'static str,
    iid: Guid,
}
unsafe impl Sync for Obj {}
type P = *const Obj;

unsafe extern "win64" fn query(this: P, iid: *const Guid, out: *mut P) -> Hr {
    if out.is_null() || iid.is_null() {
        return POINTER;
    }
    *out = ptr::null();
    if matches!(*iid, UNKNOWN | INSPECTABLE | IAGILE_OBJECT) || *iid == (*this).iid {
        *out = this;
        return 0;
    }
    eprintln!("[upp] unsupported interface on {}: {:02x?}", (*this).name, *iid);
    NO_INTERFACE
}
extern "win64" fn add_ref(_: P) -> u32 { 2 }
extern "win64" fn release(_: P) -> u32 { 1 }
unsafe extern "win64" fn iids(this: P, count: *mut u32, out: *mut *mut Guid) -> Hr {
    if out.is_null() || count.is_null() {
        return POINTER;
    }
    *out = tux_kernel::extra::win_co_task_mem_alloc(16) as *mut Guid;
    if (*out).is_null() {
        *count = 0;
        return 0x8007_000eu32 as Hr;
    }
    **out = (*this).iid;
    *count = 1;
    0
}
unsafe extern "win64" fn name(this: P, out: *mut H) -> Hr { string((*this).name, out) }
unsafe extern "win64" fn trust(_: P, out: *mut i32) -> Hr {
    if out.is_null() { return POINTER; }
    *out = 0;
    0
}

unsafe fn put<T>(out: *mut T, v: T) -> Hr {
    if out.is_null() { return POINTER; }
    out.write_unaligned(v);
    0
}
static TOKEN: AtomicI64 = AtomicI64::new(1);
unsafe extern "win64" fn add_event(_: P, handler: usize, token: *mut i64) -> Hr {
    if handler == 0 { return POINTER; }
    put(token, TOKEN.fetch_add(1, Ordering::Relaxed))
}
extern "win64" fn remove_event(_: P, _: i64) -> Hr { 0 }
extern "win64" fn accept(_: P) -> Hr { 0 }
extern "win64" fn accept_value(_: P, _: usize) -> Hr { 0 }
unsafe extern "win64" fn get_name(_: P, out: *mut H) -> Hr { put(out, ptr::null_mut()) }
unsafe extern "win64" fn get_u32(_: P, out: *mut u32) -> Hr { put(out, 0) }
unsafe extern "win64" fn get_bool(_: P, out: *mut u8) -> Hr { put(out, 0) }
// NotifyTextChanged(CoreTextRange, i32, CoreTextRange): ranges are 8-byte structs passed by value.
extern "win64" fn text_changed(_: P, _range: u64, _len: i32, _selection: u64) -> Hr { 0 }
extern "win64" fn selection_changed(_: P, _selection: u64) -> Hr { 0 }

struct Table<const N: usize>([*const (); N]);
unsafe impl<const N: usize> Sync for Table<N> {}
macro_rules! table {
    ($($f:expr),* $(,)?) => {
        Table([query as *const (), add_ref as *const (), release as *const (), iids as *const (),
            name as *const (), trust as *const (), $($f as *const ()),*])
    };
}

// ICoreTextEditContext: four property pairs, nine events, five notifications.
static CONTEXT_VTBL: Table<37> = table!(
    get_name, accept_value, get_u32, accept_value, get_bool, accept_value, get_u32, accept_value,
    add_event, remove_event, add_event, remove_event, add_event, remove_event,
    add_event, remove_event, add_event, remove_event, add_event, remove_event,
    add_event, remove_event, add_event, remove_event, add_event, remove_event,
    accept, accept, text_changed, selection_changed, accept,
);
static CONTEXT: Obj = Obj {
    vtbl: CONTEXT_VTBL.0.as_ptr(),
    name: "Windows.UI.Text.Core.CoreTextEditContext",
    iid: guid(0xbf6608af_4041_47c3_b263_a918eb5eaef2),
};

// The guest receives no Language object; it must handle a failed query.
unsafe extern "win64" fn input_language(_: P, out: *mut usize) -> Hr {
    if !out.is_null() { *out = 0; }
    NOT_IMPL
}
unsafe extern "win64" fn create_context(_: P, out: *mut P) -> Hr { put(out, &CONTEXT as P) }
static MANAGER_VTBL: Table<10> = table!(input_language, add_event, remove_event, create_context);
static MANAGER: Obj = Obj {
    vtbl: MANAGER_VTBL.0.as_ptr(),
    name: CLASS,
    iid: guid(0xc2507d83_6e0a_4a7f_8bb5_37e8cfd3b8c7),
};

unsafe extern "win64" fn for_current_view(_: P, out: *mut P) -> Hr { put(out, &MANAGER as P) }
static STATICS_VTBL: Table<7> = table!(for_current_view);
static STATICS: Obj = Obj { vtbl: STATICS_VTBL.0.as_ptr(), name: CLASS, iid: ISTATICS };

pub(super) unsafe fn factory(iid: *const Guid, out: *mut This) -> Hr {
    query(&STATICS, iid, out.cast())
}
