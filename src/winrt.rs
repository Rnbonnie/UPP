//! Small WinRT ABI subset for a native, headless CoreApplication probe.
mod error;
pub mod manifest;
mod text_core;
mod ui_settings;
mod services;
mod xaml;
use std::{cell::Cell, ptr, slice, sync::OnceLock};

pub static APP_ID: OnceLock<String> = OnceLock::new();
type Hr = i32;
const POINTER: Hr = 0x80004003u32 as Hr;
const INVALID_ARG: Hr = 0x80070057u32 as Hr;
const NOT_IMPL: Hr = 0x80004001u32 as Hr;
const NO_INTERFACE: Hr = 0x80004002u32 as Hr;
const CORE: &str = "Windows.ApplicationModel.Core.CoreApplication";

static MTA_REFS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
thread_local! { static APARTMENT: Cell<(u32,u32)> = const { Cell::new((0,0)) }; }

fn current_apartment() -> Option<u32> {
    APARTMENT.with(|state| {
        let (mode, count) = state.get();
        if count > 0 {
            Some(mode)
        } else if MTA_REFS.load(std::sync::atomic::Ordering::Acquire) > 0 {
            Some(1) // Implicit MTA when another thread initialized MTA.
        } else {
            None
        }
    })
}

pub fn ensure_mta() {
    MTA_REFS.fetch_add(1, std::sync::atomic::Ordering::AcqRel);
}

extern "win64" fn initialize(mode: u32) -> Hr {
    if mode > 1 {
        return INVALID_ARG;
    }
    APARTMENT.with(|state| {
        let (old, count) = state.get();
        if count > 0 && mode != old {
            return 0x80010106u32 as Hr;
        }
        if mode == 1 {
            MTA_REFS.fetch_add(1, std::sync::atomic::Ordering::AcqRel);
        }
        state.set((mode, count.saturating_add(1)));
        (count != 0) as Hr
    })
}
extern "win64" fn uninitialize() {
    APARTMENT.with(|state| {
        let (mode, count) = state.get();
        if count > 0 {
            if mode == 1 {
                MTA_REFS.fetch_sub(1, std::sync::atomic::Ordering::AcqRel);
            }
            state.set((mode, count - 1));
        }
    })
}

// A reference lives in the caller's HSTRING_HEADER (24 bytes on x64).
// Owned strings use the same header and a separate null-terminated allocation.
#[repr(C)]
pub(crate) struct Header {
    borrowed: u32,
    len: u32,
    reserved: u64,
    data: *const u16,
}
pub(crate) type H = *mut Header;
const _: () = assert!(size_of::<Header>() == 24);
static EMPTY: u16 = 0;
pub(crate) unsafe extern "win64" fn length(s: H) -> u32 {
    if s.is_null() {
        0
    } else {
        (*s).len
    }
}
pub(crate) unsafe extern "win64" fn raw(s: H, len: *mut u32) -> *const u16 {
    if !len.is_null() {
        *len = length(s);
    }
    if s.is_null() {
        &EMPTY
    } else {
        (*s).data
    }
}
pub(crate) unsafe extern "win64" fn create(data: *const u16, len: u32, out: *mut H) -> Hr {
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
pub(crate) unsafe extern "win64" fn reference(data: *const u16, len: u32, header: H, out: *mut H) -> Hr {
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
unsafe extern "win64" fn is_empty(s: H) -> i32 {
    if length(s) == 0 { 1 } else { 0 }
}
unsafe extern "win64" fn compare_ordinal(s1: H, s2: H, result: *mut i32) -> Hr {
    if result.is_null() {
        return POINTER;
    }
    let a = slice::from_raw_parts(raw(s1, ptr::null_mut()), length(s1) as usize);
    let b = slice::from_raw_parts(raw(s2, ptr::null_mut()), length(s2) as usize);
    *result = match a.cmp(b) {
        std::cmp::Ordering::Less => -1,
        std::cmp::Ordering::Equal => 0,
        std::cmp::Ordering::Greater => 1,
    };
    0
}
unsafe extern "win64" fn concat(s1: H, s2: H, out: *mut H) -> Hr {
    if out.is_null() {
        return POINTER;
    }
    let a = slice::from_raw_parts(raw(s1, ptr::null_mut()), length(s1) as usize);
    let b = slice::from_raw_parts(raw(s2, ptr::null_mut()), length(s2) as usize);
    let mut buf = Vec::with_capacity(a.len() + b.len());
    buf.extend_from_slice(a);
    buf.extend_from_slice(b);
    create(buf.as_ptr(), buf.len() as u32, out)
}
unsafe extern "win64" fn substring(s: H, start: u32, out: *mut H) -> Hr {
    if out.is_null() {
        return POINTER;
    }
    let len = length(s);
    if start > len {
        return 0x8000_000bu32 as Hr; // E_BOUNDS
    }
    let slice_ = slice::from_raw_parts(raw(s, ptr::null_mut()).add(start as usize), (len - start) as usize);
    create(slice_.as_ptr(), slice_.len() as u32, out)
}
unsafe extern "win64" fn substring_len(s: H, start: u32, sub_len: u32, out: *mut H) -> Hr {
    if out.is_null() {
        return POINTER;
    }
    let len = length(s);
    if start > len || sub_len > len - start {
        return 0x8000_000bu32 as Hr; // E_BOUNDS
    }
    let slice_ = slice::from_raw_parts(raw(s, ptr::null_mut()).add(start as usize), sub_len as usize);
    create(slice_.as_ptr(), slice_.len() as u32, out)
}
unsafe fn string(text: &str, out: *mut H) -> Hr {
    let buf: Vec<_> = text.encode_utf16().collect();
    create(buf.as_ptr(), buf.len() as u32, out)
}

type Guid = [u8; 16];
const ICORE: Guid = [
    0xa4, 0xf7, 0xac, 0x0a, 0x1d, 0x5e, 0xdf, 0x49, 0x80, 0x34, 0xfb, 0x6a, 0x68, 0xbc, 0x5e, 0xd1,
];
pub(crate) const UNKNOWN: Guid = [0, 0, 0, 0, 0, 0, 0, 0, 0xc0, 0, 0, 0, 0, 0, 0, 0x46];
const INSPECTABLE: Guid = [
    0xe0, 0xe2, 0x86, 0xaf, 0x2d, 0xb1, 0x6a, 0x4c, 0x9c, 0x5a, 0xd7, 0xaa, 0x65, 0x10, 0x1e, 0x90,
];

// IUnknown, IInspectable, ICoreApplication in Windows SDK order. Process singleton.
#[repr(C)]
pub(crate) struct Core(&'static Vtable);
pub(crate) type This = *const Core;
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
/// Classes this host can activate: built in or provided by a package DLL.
pub(super) fn class_known(name: &str) -> bool {
    [
        text_core::CLASS, ui_settings::CLASS, CORE, xaml::CLASS, xaml::PROPERTY_METADATA,
        xaml::DEPENDENCY_PROPERTY, services::MEMORY_MANAGER, services::RESOURCE_CONTEXT,
        services::CORE_INPUT_VIEW, services::DEVICE_INFO, services::DATA_TRANSFER_MANAGER,
        services::API_INFORMATION,
    ]
    .contains(&name)
        || manifest::lookup_dll(name).is_some()
}

pub(crate) unsafe extern "win64" fn factory(class: H, iid: *const Guid, out: *mut This) -> Hr {
    if out.is_null() {
        return POINTER;
    }
    *out = ptr::null();
    let text = slice::from_raw_parts(raw(class, ptr::null_mut()), length(class) as usize);
    if std::env::var_os("UPP_TRACE_WINRT").is_some() {
        static CALLS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let n = CALLS.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1;
        eprintln!("[upp] activation #{n} {} {:02x?}", String::from_utf16_lossy(text), iid.as_ref());
    }
    if current_apartment().is_none() {
        eprintln!(
            "[upp] RoGetActivationFactory before Co/RoInitialize: {}",
            String::from_utf16_lossy(text)
        );
        return 0x800401f0u32 as Hr;
    }
    if text.iter().copied().eq(xaml::CLASS.encode_utf16()) {
        return xaml::factory(iid, out);
    }
    if text.iter().copied().eq(xaml::PROPERTY_METADATA.encode_utf16()) {
        return xaml::property_metadata_factory(iid, out);
    }
    if text.iter().copied().eq(xaml::DEPENDENCY_PROPERTY.encode_utf16()) {
        return xaml::dependency_property_factory(iid, out);
    }
    if text.iter().copied().eq(services::MEMORY_MANAGER.encode_utf16()) {
        return services::memory_manager_factory(iid, out);
    }
    if text.iter().copied().eq(services::RESOURCE_CONTEXT.encode_utf16()) {
        return services::resource_context_factory(iid, out);
    }
    if text.iter().copied().eq(services::CORE_INPUT_VIEW.encode_utf16()) {
        return services::core_input_view_factory(iid, out);
    }
    if text.iter().copied().eq(services::API_INFORMATION.encode_utf16()) {
        return services::api_information_factory(iid, out);
    }
    if text.iter().copied().eq(services::DEVICE_INFO.encode_utf16()) {
        return services::device_info_factory(iid, out);
    }
    if text.iter().copied().eq(services::DATA_TRANSFER_MANAGER.encode_utf16()) {
        return services::data_transfer_manager_factory(iid, out);
    }
    if text.iter().copied().eq(text_core::CLASS.encode_utf16()) {
        return text_core::factory(iid, out);
    }
    if text.iter().copied().eq(ui_settings::CLASS.encode_utf16()) {
        return ui_settings::factory(iid, out);
    }
    if text.iter().copied().eq(CORE.encode_utf16()) {
        return query(&APPLICATION, iid, out);
    }
    let class_name = String::from_utf16_lossy(text);
    if let Some(dll_path) = manifest::lookup_dll(&class_name) {
        if let Some(mgr) = crate::loader_ctx::ModuleManager::global() {
            let norm = tux_kernel::registry::normalize_dll_name(dll_path);
            if let Some(module) = mgr.get_or_load_companion(&norm) {
                mgr.initialize_pending_dlls();
                crate::tls_sync::after_load(module.image.base);
                let sym = tux_pe::ImportSymbol::Name {
                    hint: 0,
                    name: "DllGetActivationFactory".into(),
                };
                if let Some(tux_pe::ResolvedExport::Address(addr)) = module.image.lookup_export(&sym) {
                    let get_factory: unsafe extern "win64" fn(H, *mut usize) -> Hr =
                        std::mem::transmute(addr);
                    let mut raw_factory = 0usize;
                    let hr = get_factory(class, &mut raw_factory);
                    if hr < 0 || raw_factory == 0 {
                        return if hr < 0 { hr } else { 0x8004_0154u32 as Hr };
                    }
                    let qi_hr = crate::oleaut::com_query_interface(
                        raw_factory,
                        &*iid,
                        out as *mut usize,
                    );
                    crate::oleaut::com_release(raw_factory);
                    return qi_hr;
                }
            } else {
                eprintln!("[upp] manifest class {class_name} requires missing DLL {dll_path}");
            }
        }
    }
    eprintln!("Unknown WinRT class: {} {:02x?}", class_name, iid.as_ref());
    0x80040154u32 as Hr
}

pub fn lookup(dll: &str, symbol: &str) -> Option<usize> {
    let dll = tux_kernel::registry::normalize_dll_name(dll);
    if let Some(addr) = error::lookup(&dll, symbol) {
        return Some(addr);
    }
    if matches!(dll.as_str(),"ole32.dll"|"combase.dll") || dll.starts_with("api-ms-win-core-com-") {
        match symbol {
            "CoInitializeEx"=>return Some(co_initialize as *const () as usize),
            "CoUninitialize"=>return Some(uninitialize as *const () as usize),
            "CoGetObjectContext"=>return Some(object_context as *const () as usize),
            "CoGetContextToken"=>return Some(context_token as *const () as usize),
            "CoGetApartmentType"=>return Some(apartment_type as *const () as usize),
            "CoTaskMemRealloc"=>return Some(co_task_mem_realloc as *const () as usize),
            "CoCreateFreeThreadedMarshaler"=>return Some(create_ftm as *const () as usize),
            _=>(),
        }
    }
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
        "WindowsIsStringEmpty" => is_empty as *const (),
        "WindowsCompareStringOrdinal" => compare_ordinal as *const (),
        "WindowsConcatString" => concat as *const (),
        "WindowsSubstring" => substring as *const (),
        "WindowsSubstringWithSpecifiedLength" => substring_len as *const (),
        "WindowsDuplicateString" => duplicate as *const (),
        "WindowsDeleteString" => delete as *const (),
        "RoGetActivationFactory" => factory as *const (),
        _ => return None,
    };
    Some(addr as usize)
}

unsafe extern "win64" fn co_task_mem_realloc(pv: usize, cb: usize) -> usize {
    if pv == 0 {
        return tux_kernel::kernel32::win_heap_alloc(0, 0, cb);
    }
    if cb == 0 {
        tux_kernel::kernel32::win_heap_free(0, 0, pv);
        return 0;
    }
    tux_kernel::kernel32::win_heap_realloc(0, 0, pv, cb)
}

// {00000003-0000-0000-c000-000000000046}
const IMARSHAL: Guid = [
    0x03, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0xc0, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x46,
];
// {0000033a-0000-0000-c000-000000000046}
const CLSID_FTM: Guid = [
    0x3a, 0x03, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0xc0, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x46,
];

#[repr(C)]
struct FtmInnerVtbl {
    query: unsafe extern "win64" fn(*mut FtmObj, *const Guid, *mut usize) -> Hr,
    add_ref: unsafe extern "win64" fn(*mut FtmObj) -> u32,
    release: unsafe extern "win64" fn(*mut FtmObj) -> u32,
}

#[repr(C)]
struct FtmMarshalVtbl {
    query: unsafe extern "win64" fn(*mut usize, *const Guid, *mut usize) -> Hr,
    add_ref: unsafe extern "win64" fn(*mut usize) -> u32,
    release: unsafe extern "win64" fn(*mut usize) -> u32,
    get_unmarshal_class: unsafe extern "win64" fn(*mut usize, *const Guid, usize, u32, usize, u32, *mut Guid) -> Hr,
    get_marshal_size_max: unsafe extern "win64" fn(*mut usize, *const Guid, usize, u32, usize, u32, *mut u32) -> Hr,
    marshal_interface: unsafe extern "win64" fn(*mut usize, usize, *const Guid, usize, u32, usize, u32) -> Hr,
    unmarshal_interface: unsafe extern "win64" fn(*mut usize, usize, *const Guid, *mut usize) -> Hr,
    release_marshal_data: unsafe extern "win64" fn(*mut usize, usize) -> Hr,
    disconnect_object: unsafe extern "win64" fn(*mut usize, u32) -> Hr,
}

#[repr(C)]
struct FtmObj {
    inner_vtbl: &'static FtmInnerVtbl,
    marshal_vtbl: &'static FtmMarshalVtbl,
    outer: usize,
    refs: std::sync::atomic::AtomicU32,
}

static FTM_INNER_VTBL: FtmInnerVtbl = FtmInnerVtbl {
    query: ftm_inner_qi,
    add_ref: ftm_inner_add_ref,
    release: ftm_inner_release,
};
static FTM_MARSHAL_VTBL: FtmMarshalVtbl = FtmMarshalVtbl {
    query: ftm_marshal_qi,
    add_ref: ftm_marshal_add_ref,
    release: ftm_marshal_release,
    get_unmarshal_class: ftm_get_unmarshal_class,
    get_marshal_size_max: ftm_get_marshal_size_max,
    marshal_interface: ftm_marshal_interface,
    unmarshal_interface: ftm_unmarshal_interface,
    release_marshal_data: ftm_release_marshal_data,
    disconnect_object: ftm_disconnect_object,
};

unsafe extern "win64" fn ftm_inner_qi(this: *mut FtmObj, iid: *const Guid, out: *mut usize) -> Hr {
    if out.is_null() {
        return POINTER;
    }
    *out = 0;
    if iid.is_null() {
        return POINTER;
    }
    match *iid {
        UNKNOWN => {
            ftm_inner_add_ref(this);
            *out = this as usize;
            0
        }
        IMARSHAL => {
            ftm_inner_add_ref(this);
            *out = &mut (*this).marshal_vtbl as *mut _ as usize;
            0
        }
        _ => NO_INTERFACE,
    }
}
unsafe extern "win64" fn ftm_inner_add_ref(this: *mut FtmObj) -> u32 {
    (*this).refs.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1
}
unsafe extern "win64" fn ftm_inner_release(this: *mut FtmObj) -> u32 {
    let prev = (*this).refs.fetch_sub(1, std::sync::atomic::Ordering::Release);
    if prev == 1 {
        std::sync::atomic::fence(std::sync::atomic::Ordering::Acquire);
        drop(Box::from_raw(this));
        0
    } else {
        prev - 1
    }
}
unsafe fn ftm_from_marshal(this: *mut usize) -> *mut FtmObj {
    (this as *mut u8).sub(std::mem::offset_of!(FtmObj, marshal_vtbl)) as *mut FtmObj
}
unsafe extern "win64" fn ftm_marshal_qi(this: *mut usize, iid: *const Guid, out: *mut usize) -> Hr {
    let obj = ftm_from_marshal(this);
    if (*obj).outer != 0 && iid.as_ref().is_some_and(|g| *g != IMARSHAL) {
        return crate::oleaut::com_query_interface((*obj).outer, &*iid, out);
    }
    ftm_inner_qi(obj, iid, out)
}
unsafe extern "win64" fn ftm_marshal_add_ref(this: *mut usize) -> u32 {
    let obj = ftm_from_marshal(this);
    if (*obj).outer != 0 {
        let vtbl = *((*obj).outer as *const *const usize);
        let add_ref: unsafe extern "win64" fn(usize) -> u32 = std::mem::transmute(*vtbl.add(1));
        return add_ref((*obj).outer);
    }
    ftm_inner_add_ref(obj)
}
unsafe extern "win64" fn ftm_marshal_release(this: *mut usize) -> u32 {
    let obj = ftm_from_marshal(this);
    if (*obj).outer != 0 {
        let vtbl = *((*obj).outer as *const *const usize);
        let rel: unsafe extern "win64" fn(usize) -> u32 = std::mem::transmute(*vtbl.add(2));
        return rel((*obj).outer);
    }
    ftm_inner_release(obj)
}
unsafe extern "win64" fn ftm_get_unmarshal_class(
    _: *mut usize, _: *const Guid, _: usize, _: u32, _: usize, _: u32, cid: *mut Guid,
) -> Hr {
    if cid.is_null() {
        return POINTER;
    }
    *cid = CLSID_FTM;
    0
}
unsafe extern "win64" fn ftm_get_marshal_size_max(
    _: *mut usize, _: *const Guid, _: usize, _: u32, _: usize, _: u32, size: *mut u32,
) -> Hr {
    if size.is_null() {
        return POINTER;
    }
    *size = 8;
    0
}
unsafe extern "win64" fn ftm_marshal_interface(
    _: *mut usize, _: usize, _: *const Guid, _: usize, _: u32, _: usize, _: u32,
) -> Hr {
    NOT_IMPL
}
unsafe extern "win64" fn ftm_unmarshal_interface(
    _: *mut usize, _: usize, _: *const Guid, _: *mut usize,
) -> Hr {
    NOT_IMPL
}
unsafe extern "win64" fn ftm_release_marshal_data(_: *mut usize, _: usize) -> Hr {
    0
}
unsafe extern "win64" fn ftm_disconnect_object(_: *mut usize, _: u32) -> Hr {
    0
}

unsafe extern "win64" fn create_ftm(outer: usize, out: *mut usize) -> Hr {
    if out.is_null() {
        return POINTER;
    }
    let obj = Box::into_raw(Box::new(FtmObj {
        inner_vtbl: &FTM_INNER_VTBL,
        marshal_vtbl: &FTM_MARSHAL_VTBL,
        outer,
        refs: std::sync::atomic::AtomicU32::new(1),
    }));
    *out = obj as usize;
    0
}

unsafe extern "win64" fn co_initialize(reserved:usize,flags:u32)->Hr {
    if reserved!=0 || flags & !14 != 0 {return INVALID_ARG;}
    initialize(if flags & 2 !=0 {0} else {1})
}


#[repr(C)]
pub(crate) struct Context(&'static ContextVtable);
pub(crate) type ContextPtr = *const Context;
#[repr(C)]
struct ContextVtable {
    query:unsafe extern "win64" fn(ContextPtr,*const Guid,*mut ContextPtr)->Hr,
    add_ref:extern "win64" fn(ContextPtr)->u32,
    release:extern "win64" fn(ContextPtr)->u32,
}

unsafe extern "win64" fn query_context(this:ContextPtr,iid:*const Guid,out:*mut ContextPtr)->Hr{
    if out.is_null(){return POINTER;}
    *out=ptr::null();
    if iid.is_null(){return POINTER;}
    if *iid!=UNKNOWN {
        eprintln!("[upp] unsupported COM context interface {:02x?}",*iid);
        return NO_INTERFACE;
    }
    *out=this;
    0
}

extern "win64" fn retain_context(_:ContextPtr)->u32{2}
extern "win64" fn release_context(_:ContextPtr)->u32{1}
static CONTEXT:ContextVtable=ContextVtable{query:query_context,add_ref:retain_context,release:release_context};
static MTA:Context=Context(&CONTEXT);
// Keep tokens valid for the lifetime of the guest process, even after thread exit.
thread_local! { static STA:&'static Context=Box::leak(Box::new(Context(&CONTEXT))); }

unsafe extern "win64" fn context_token(out:*mut ContextPtr)->Hr {
    if out.is_null(){return POINTER;}
    let Some(mode) = current_apartment() else {
        *out = ptr::null();
        return 0x800401f0u32 as Hr;
    };
    *out = if mode == 1 { &MTA } else { STA.with(|obj| *obj) };
    0
}
pub(crate) unsafe extern "win64" fn object_context(iid:*const Guid,out:*mut ContextPtr)->Hr {
    let rc=context_token(out);
    if rc!=0{return rc;}
    query_context(*out,iid,out)
}
unsafe extern "win64" fn apartment_type(ty:*mut i32,qualifier:*mut i32)->Hr{
    if ty.is_null() || qualifier.is_null(){return POINTER;}
    let Some(mode) = current_apartment() else {
        return 0x800401f0u32 as Hr;
    };
    *ty = mode as i32;
    *qualifier = 0;
    0
}
