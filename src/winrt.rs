//! Small WinRT ABI subset for a native, headless CoreApplication probe.
use std::{cell::Cell, ptr, slice, sync::OnceLock};

pub static APP_ID: OnceLock<String> = OnceLock::new();
type Hr = i32;
const POINTER: Hr = 0x80004003u32 as Hr;
const INVALID_ARG: Hr = 0x80070057u32 as Hr;
const NOT_IMPL: Hr = 0x80004001u32 as Hr;
const NO_INTERFACE: Hr = 0x80004002u32 as Hr;
const CORE: &str = "Windows.ApplicationModel.Core.CoreApplication";

thread_local! { static APARTMENT: Cell<(u32,u32)> = const { Cell::new((0,0)) }; }

extern "win64" fn initialize(mode: u32) -> Hr {
    if mode > 1 {
        return INVALID_ARG;
    }
    APARTMENT.with(|state| {
        let (old, count) = state.get();
        if count > 0 && mode != old {
            return 0x80010106u32 as Hr;
        }
        state.set((mode, count.saturating_add(1)));
        (count != 0) as Hr
    })
}
extern "win64" fn uninitialize() {
    APARTMENT.with(|state| {
        let (mode, count) = state.get();
        state.set((mode, count.saturating_sub(1)));
    })
}

// A reference lives in the caller's HSTRING_HEADER (24 bytes on x64).
// Owned strings use the same header and a separate null-terminated allocation.
#[repr(C)]
struct Header {
    borrowed: u32,
    len: u32,
    reserved: u64,
    data: *const u16,
}
type H = *mut Header;
const _: () = assert!(size_of::<Header>() == 24);
static EMPTY: u16 = 0;
unsafe extern "win64" fn length(s: H) -> u32 {
    if s.is_null() {
        0
    } else {
        (*s).len
    }
}
unsafe extern "win64" fn raw(s: H, len: *mut u32) -> *const u16 {
    if !len.is_null() {
        *len = length(s);
    }
    if s.is_null() {
        &EMPTY
    } else {
        (*s).data
    }
}
unsafe extern "win64" fn create(data: *const u16, len: u32, out: *mut H) -> Hr {
    if out.is_null() {
        return POINTER;
    }
    *out = ptr::null_mut();
    if len == 0 {
        return 0;
    }
    if data.is_null() {
        return POINTER;
    }
    let mut buf = slice::from_raw_parts(data, len as usize).to_vec();
    buf.push(0);
    let data = Box::into_raw(buf.into_boxed_slice()) as *const u16;
    *out = Box::into_raw(Box::new(Header {
        borrowed: 0,
        len,
        reserved: 0,
        data,
    }));
    0
}
unsafe extern "win64" fn reference(data: *const u16, len: u32, header: H, out: *mut H) -> Hr {
    if out.is_null() {
        return POINTER;
    }
    *out = ptr::null_mut();
    if header.is_null() {
        return POINTER;
    }
    if len == 0 {
        return 0;
    }
    if data.is_null() {
        return POINTER;
    }
    if *data.add(len as usize) != 0 {
        return 0x80000017u32 as Hr;
    }
    header.write(Header {
        borrowed: 1,
        len,
        reserved: 0,
        data,
    });
    *out = header;
    0
}
unsafe extern "win64" fn duplicate(s: H, out: *mut H) -> Hr {
    create(raw(s, ptr::null_mut()), length(s), out)
}
unsafe extern "win64" fn delete(s: H) -> Hr {
    if !s.is_null() && (*s).borrowed == 0 {
        let h = Box::from_raw(s);
        let buf = ptr::slice_from_raw_parts_mut(h.data.cast_mut(), h.len as usize + 1);
        drop(Box::from_raw(buf));
    }
    0
}
unsafe fn string(text: &str, out: *mut H) -> Hr {
    let buf: Vec<_> = text.encode_utf16().collect();
    create(buf.as_ptr(), buf.len() as u32, out)
}

type Guid = [u8; 16];
const ICORE: Guid = [
    0xa4, 0xf7, 0xac, 0x0a, 0x1d, 0x5e, 0xdf, 0x49, 0x80, 0x34, 0xfb, 0x6a, 0x68, 0xbc, 0x5e, 0xd1,
];
const UNKNOWN: Guid = [0, 0, 0, 0, 0, 0, 0, 0, 0xc0, 0, 0, 0, 0, 0, 0, 0x46];
const INSPECTABLE: Guid = [
    0xe0, 0xe2, 0x86, 0xaf, 0x2d, 0xb1, 0x6a, 0x4c, 0x9c, 0x5a, 0xd7, 0xaa, 0x65, 0x10, 0x1e, 0x90,
];

// IUnknown, IInspectable, ICoreApplication in Windows SDK order. Process singleton.
#[repr(C)]
struct Core(&'static Vtable);
type This = *const Core;
#[repr(C)]
struct Vtable {
    query: unsafe extern "win64" fn(This, *const Guid, *mut This) -> Hr,
    add_ref: extern "win64" fn(This) -> u32,
    release: extern "win64" fn(This) -> u32,
    iids: unsafe extern "win64" fn(This, *mut u32, *mut *mut Guid) -> Hr,
    name: unsafe extern "win64" fn(This, *mut H) -> Hr,
    trust: unsafe extern "win64" fn(This, *mut i32) -> Hr,
    id: unsafe extern "win64" fn(This, *mut H) -> Hr,
    add_suspending: extern "win64" fn(This, usize, usize) -> Hr,
    remove_suspending: extern "win64" fn(This, usize) -> Hr,
    add_resuming: extern "win64" fn(This, usize, usize) -> Hr,
    remove_resuming: extern "win64" fn(This, usize) -> Hr,
    properties: extern "win64" fn(This, usize) -> Hr,
    current_view: extern "win64" fn(This, usize) -> Hr,
    run: extern "win64" fn(This, usize) -> Hr,
    run_factories: extern "win64" fn(This, usize) -> Hr,
}
unsafe extern "win64" fn query(this: This, iid: *const Guid, out: *mut This) -> Hr {
    if out.is_null() {
        return POINTER;
    }
    *out = ptr::null();
    if iid.is_null() {
        return POINTER;
    }
    if !matches!(*iid, ICORE | UNKNOWN | INSPECTABLE) {
        return NO_INTERFACE;
    }
    *out = this;
    0
}
extern "win64" fn retain(_: This) -> u32 {
    2
}
extern "win64" fn release(_: This) -> u32 {
    1
}
unsafe extern "win64" fn iids(_: This, n: *mut u32, out: *mut *mut Guid) -> Hr {
    if n.is_null() || out.is_null() {
        return POINTER;
    }
    *n = 0;
    *out = ptr::null_mut();
    NOT_IMPL
}
unsafe extern "win64" fn name(_: This, out: *mut H) -> Hr {
    string(CORE, out)
}
unsafe extern "win64" fn trust(_: This, out: *mut i32) -> Hr {
    if out.is_null() {
        return POINTER;
    }
    *out = 0;
    0
}
unsafe extern "win64" fn id(_: This, out: *mut H) -> Hr {
    string(APP_ID.get().unwrap(), out)
}
extern "win64" fn unsupported(_: This, _: usize) -> Hr {
    NOT_IMPL
}
extern "win64" fn event(_: This, _: usize, _: usize) -> Hr {
    NOT_IMPL
}
static APPLICATION: Core = Core(&Vtable {
    query,
    add_ref: retain,
    release,
    iids,
    name,
    trust,
    id,
    add_suspending: event,
    remove_suspending: unsupported,
    add_resuming: event,
    remove_resuming: unsupported,
    properties: unsupported,
    current_view: unsupported,
    run: unsupported,
    run_factories: unsupported,
});
unsafe extern "win64" fn factory(class: H, iid: *const Guid, out: *mut This) -> Hr {
    if out.is_null() {
        return POINTER;
    }
    *out = ptr::null();
    if APARTMENT.with(|s| s.get().1) == 0 {
        return 0x800401f0u32 as Hr;
    }
    let text = slice::from_raw_parts(raw(class, ptr::null_mut()), length(class) as usize);
    if !text.iter().copied().eq(CORE.encode_utf16()) {
        eprintln!("Unknown WinRT class: {}", String::from_utf16_lossy(text));
        return 0x80040154u32 as Hr;
    }
    query(&APPLICATION, iid, out)
}

pub fn lookup(dll: &str, symbol: &str) -> Option<usize> {
    let dll = tux_kernel::registry::normalize_dll_name(dll);
    if dll != "combase.dll" && !dll.starts_with("api-ms-win-core-winrt-") {
        return None;
    }
    let addr = match symbol {
        "RoInitialize" => initialize as *const (),
        "RoUninitialize" => uninitialize as *const (),
        "WindowsCreateString" => create as *const (),
        "WindowsCreateStringReference" => reference as *const (),
        "WindowsGetStringRawBuffer" => raw as *const (),
        "WindowsGetStringLen" => length as *const (),
        "WindowsDuplicateString" => duplicate as *const (),
        "WindowsDeleteString" => delete as *const (),
        "RoGetActivationFactory" => factory as *const (),
        _ => return None,
    };
    Some(addr as usize)
}
