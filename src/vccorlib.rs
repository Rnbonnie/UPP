//! Clean-room subset of vccorlib140_app.dll and concrt140_app.dll for C++/CX WinRT DLLs.
use std::{mem::MaybeUninit, ptr, slice, sync::atomic::{AtomicU32, Ordering}};
use tux_kernel::sync;

type Hr = i32;
const E_POINTER: Hr = 0x8000_4003u32 as Hr;
const E_INVALIDARG: Hr = 0x8007_0057u32 as Hr;
const REGDB_E_CLASSNOTREG: Hr = 0x8004_0154u32 as Hr;

// {00000035-0000-0000-c000-000000000046}
const IID_IACTIVATION_FACTORY: [u8; 16] = [
    0x35, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0xc0, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x46,
];

extern "win64" fn initialize_data(_flags: i32) -> Hr {
    0
}

extern "win64" fn uninitialize_data(_flags: i32) {}

#[repr(C)]
struct ModuleBaseVtbl {
    dtor: usize,
    inc_object_count: unsafe extern "win64" fn(usize) -> u32,
    dec_object_count: unsafe extern "win64" fn(usize) -> u32,
    get_object_count: unsafe extern "win64" fn(usize) -> u32,
    get_first_entry: unsafe extern "win64" fn(usize) -> *const *const CreatorMap,
    get_mid_entry: unsafe extern "win64" fn(usize) -> *const *const CreatorMap,
    get_last_entry: unsafe extern "win64" fn(usize) -> *const *const CreatorMap,
    get_lock: unsafe extern "win64" fn(usize) -> *mut usize,
}

#[repr(C)]
struct FactoryCache {
    factory: usize,
    cookie: usize,
}

#[repr(C)]
struct CreatorMap {
    factory_creator:
        unsafe extern "win64" fn(*mut u32, *const CreatorMap, *const [u8; 16], *mut usize) -> Hr,
    get_runtime_name: unsafe extern "win64" fn() -> *const u16,
    get_trust_level: unsafe extern "win64" fn() -> i32,
    factory_cache: *mut FactoryCache,
    server_name: *const u16,
}

unsafe extern "win64" fn terminate_module(module: usize) -> u8 {
    if module == 0 {
        return 1;
    }
    let vtbl = *(module as *const *const ModuleBaseVtbl);
    let count = ((*vtbl).get_object_count)(module);
    u8::from(count == 0)
}

unsafe fn utf16_cstr_eq(cstr: *const u16, target: &[u16]) -> bool {
    if cstr.is_null() {
        return false;
    }
    let mut i = 0usize;
    while i < target.len() {
        if *cstr.add(i) != target[i] {
            return false;
        }
        i += 1;
    }
    *cstr.add(i) == 0
}

unsafe extern "win64" fn get_activation_factory(
    module: usize,
    class_id: crate::winrt::H,
    out: *mut usize,
) -> Hr {
    if out.is_null() {
        return E_POINTER;
    }
    *out = 0;
    if module == 0 || class_id.is_null() {
        return E_INVALIDARG;
    }
    let mut len = 0u32;
    let raw_ptr = crate::winrt::raw(class_id, &mut len);
    if raw_ptr.is_null() || len == 0 {
        return E_INVALIDARG;
    }
    let target = slice::from_raw_parts(raw_ptr, len as usize);

    let vtbl = *(module as *const *const ModuleBaseVtbl);
    let mid = ((*vtbl).get_mid_entry)(module);
    let last = ((*vtbl).get_last_entry)(module);
    if mid.is_null() || last.is_null() || mid > last {
        return REGDB_E_CLASSNOTREG;
    }
    let mut cursor = mid;
    while cursor < last {
        let entry = *cursor;
        cursor = cursor.add(1);
        if entry.is_null() {
            continue;
        }
        let get_name = (*entry).get_runtime_name;
        if get_name as usize == 0 {
            continue;
        }
        let name = get_name();
        if utf16_cstr_eq(name, target) {
            let mut flags = 1u32; // InProc
            let creator = (*entry).factory_creator;
            return creator(&mut flags, entry, &IID_IACTIVATION_FACTORY, out);
        }
    }
    eprintln!(
        "[upp] vccorlib GetActivationFactory miss: {}",
        String::from_utf16_lossy(target)
    );
    REGDB_E_CLASSNOTREG
}

unsafe extern "win64" fn get_object_context() -> usize {
    let mut ctx: crate::winrt::ContextPtr = ptr::null();
    let hr = crate::winrt::object_context(&crate::winrt::UNKNOWN, &mut ctx);
    if hr < 0 {
        0
    } else {
        ctx as usize
    }
}

unsafe extern "win64" fn get_activation_factory_by_pcwstr(
    name: *const u16,
    iid: *const [u8; 16],
    out: *mut usize,
) -> Hr {
    if out.is_null() {
        return E_POINTER;
    }
    *out = 0;
    if name.is_null() || iid.is_null() {
        return E_INVALIDARG;
    }
    let mut len = 0usize;
    while len < 32767 && *name.add(len) != 0 {
        len += 1;
    }
    let mut header = MaybeUninit::<crate::winrt::Header>::uninit();
    let mut href: crate::winrt::H = ptr::null_mut();
    let hr = crate::winrt::reference(name, len as u32, header.as_mut_ptr(), &mut href);
    if hr < 0 {
        return hr;
    }
    crate::winrt::factory(href, iid, out.cast())
}

// --- Platform::Object / Delegate ---
extern "win64" fn identity_ctor(this: usize) -> usize {
    this
}

// --- Platform::Details::EventSource (stub-free, lazy heap-backed) ---
unsafe extern "win64" fn event_source_init(target: *mut usize) {
    if !target.is_null() {
        *target = 0;
    }
}

// --- Platform::Type ---
#[repr(C)]
struct AbiTypeDescriptor {
    type_name: *const u16,
    type_id: i32,
}

#[repr(C)]
struct TypeVtbl {
    query: unsafe extern "win64" fn(*mut TypeObj, *const [u8; 16], *mut usize) -> Hr,
    add_ref: unsafe extern "win64" fn(*mut TypeObj) -> u32,
    release: unsafe extern "win64" fn(*mut TypeObj) -> u32,
    iids: unsafe extern "win64" fn(*mut TypeObj, *mut u32, *mut usize) -> Hr,
    name: unsafe extern "win64" fn(*mut TypeObj, *mut crate::winrt::H) -> Hr,
    trust: unsafe extern "win64" fn(*mut TypeObj, *mut i32) -> Hr,
}

#[repr(C)]
struct TypeObj {
    vtbl: &'static TypeVtbl,
    refs: AtomicU32,
    type_name: Vec<u16>,
    type_code: i32,
}

// {00000000-0000-0000-c000-000000000046}
const IID_IUNKNOWN: [u8; 16] = [
    0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0xc0, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x46,
];
// {af86e2e0-b12d-4c6a-9c5a-d7aa65101e90}
const IID_IINSPECTABLE: [u8; 16] = [
    0xe0, 0xe2, 0x86, 0xaf, 0x2d, 0xb1, 0x6a, 0x4c, 0x9c, 0x5a, 0xd7, 0xaa, 0x65, 0x10, 0x1e, 0x90,
];

unsafe extern "win64" fn type_qi(this: *mut TypeObj, iid: *const [u8; 16], out: *mut usize) -> Hr {
    if out.is_null() {
        return E_POINTER;
    }
    *out = 0;
    if iid.is_null() {
        return E_POINTER;
    }
    if !matches!(*iid, IID_IUNKNOWN | IID_IINSPECTABLE) {
        return 0x8000_4002u32 as Hr;
    }
    type_add_ref(this);
    *out = this as usize;
    0
}
unsafe extern "win64" fn type_add_ref(this: *mut TypeObj) -> u32 {
    (*this).refs.fetch_add(1, Ordering::Relaxed) + 1
}
unsafe extern "win64" fn type_release(this: *mut TypeObj) -> u32 {
    let prev = (*this).refs.fetch_sub(1, Ordering::Release);
    if prev == 1 {
        std::sync::atomic::fence(Ordering::Acquire);
        drop(Box::from_raw(this));
        0
    } else {
        prev - 1
    }
}
unsafe extern "win64" fn type_iids(_: *mut TypeObj, n: *mut u32, out: *mut usize) -> Hr {
    if n.is_null() || out.is_null() {
        return E_POINTER;
    }
    *n = 0;
    *out = 0;
    0x8000_4001u32 as Hr
}
unsafe extern "win64" fn type_get_name(_: *mut TypeObj, out: *mut crate::winrt::H) -> Hr {
    let buf: Vec<u16> = "Platform.Type".encode_utf16().collect();
    crate::winrt::create(buf.as_ptr(), buf.len() as u32, out)
}
unsafe extern "win64" fn type_trust(_: *mut TypeObj, out: *mut i32) -> Hr {
    if out.is_null() {
        return E_POINTER;
    }
    *out = 0;
    0
}

static TYPE_VTBL: TypeVtbl = TypeVtbl {
    query: type_qi,
    add_ref: type_add_ref,
    release: type_release,
    iids: type_iids,
    name: type_get_name,
    trust: type_trust,
};

unsafe extern "win64" fn abi_make_type_id(desc: *const AbiTypeDescriptor) -> *mut TypeObj {
    if desc.is_null() {
        return ptr::null_mut();
    }
    let name_ptr = (*desc).type_name;
    let mut name = Vec::new();
    if !name_ptr.is_null() {
        let mut i = 0usize;
        while i < 4096 && *name_ptr.add(i) != 0 {
            name.push(*name_ptr.add(i));
            i += 1;
        }
    }
    Box::into_raw(Box::new(TypeObj {
        vtbl: &TYPE_VTBL,
        refs: AtomicU32::new(1),
        type_name: name,
        type_code: (*desc).type_id,
    }))
}

unsafe extern "win64" fn type_get_full_name(this: *mut TypeObj) -> crate::winrt::H {
    if this.is_null() {
        return ptr::null_mut();
    }
    let mut out: crate::winrt::H = ptr::null_mut();
    let _ = crate::winrt::create(
        (*this).type_name.as_ptr(),
        (*this).type_name.len() as u32,
        &mut out,
    );
    out
}

unsafe extern "win64" fn type_get_type_code(this: *mut TypeObj) -> i32 {
    if this.is_null() {
        0
    } else {
        (*this).type_code
    }
}

#[repr(C)]
struct XamlTypeName {
    name: crate::winrt::H,
    kind: i32,
}

unsafe extern "win64" fn type_to_xaml_type_name(
    out: *mut XamlTypeName,
    this: *mut TypeObj,
) -> *mut XamlTypeName {
    if !out.is_null() {
        let name = type_get_full_name(this);
        let kind = if !this.is_null() && (*this).type_code != 0 {
            0 // TypeKind::Primitive
        } else {
            1 // TypeKind::Metadata
        };
        out.write(XamlTypeName { name, kind });
    }
    out
}

// --- Platform::Details::CreateValue ---
// {4bd682dd-7554-40e9-9a9b-82654ede7e62}
const IID_IPROPERTY_VALUE: [u8; 16] = [
    0xdd, 0x82, 0xd6, 0x4b, 0x54, 0x75, 0xe9, 0x40, 0x9a, 0x9b, 0x82, 0x65, 0x4e, 0xde, 0x7e, 0x62,
];

#[repr(C)]
struct BoxedObj {
    vtbl: &'static BoxedVtbl,
    refs: AtomicU32,
    type_code: i32,
    value: [u8; 16],
}

#[repr(C)]
struct BoxedVtbl {
    query: unsafe extern "win64" fn(*mut BoxedObj, *const [u8; 16], *mut usize) -> Hr,
    add_ref: unsafe extern "win64" fn(*mut BoxedObj) -> u32,
    release: unsafe extern "win64" fn(*mut BoxedObj) -> u32,
    iids: unsafe extern "win64" fn(*mut BoxedObj, *mut u32, *mut usize) -> Hr,
    name: unsafe extern "win64" fn(*mut BoxedObj, *mut crate::winrt::H) -> Hr,
    trust: unsafe extern "win64" fn(*mut BoxedObj, *mut i32) -> Hr,
    get_type: unsafe extern "win64" fn(*mut BoxedObj, *mut i32) -> Hr,
    get_is_numeric: unsafe extern "win64" fn(*mut BoxedObj, *mut u8) -> Hr,
}

unsafe extern "win64" fn boxed_qi(this: *mut BoxedObj, iid: *const [u8; 16], out: *mut usize) -> Hr {
    if out.is_null() {
        return E_POINTER;
    }
    *out = 0;
    if iid.is_null() {
        return E_POINTER;
    }
    if !matches!(*iid, IID_IUNKNOWN | IID_IINSPECTABLE | IID_IPROPERTY_VALUE) {
        return 0x8000_4002u32 as Hr;
    }
    boxed_add_ref(this);
    *out = this as usize;
    0
}
unsafe extern "win64" fn boxed_add_ref(this: *mut BoxedObj) -> u32 {
    (*this).refs.fetch_add(1, Ordering::Relaxed) + 1
}
unsafe extern "win64" fn boxed_release(this: *mut BoxedObj) -> u32 {
    let prev = (*this).refs.fetch_sub(1, Ordering::Release);
    if prev == 1 {
        std::sync::atomic::fence(Ordering::Acquire);
        drop(Box::from_raw(this));
        0
    } else {
        prev - 1
    }
}
unsafe extern "win64" fn boxed_iids(_: *mut BoxedObj, n: *mut u32, out: *mut usize) -> Hr {
    if n.is_null() || out.is_null() {
        return E_POINTER;
    }
    *n = 0;
    *out = 0;
    0x8000_4001u32 as Hr
}
unsafe extern "win64" fn boxed_name(_: *mut BoxedObj, out: *mut crate::winrt::H) -> Hr {
    let buf: Vec<u16> = "Windows.Foundation.IReference".encode_utf16().collect();
    crate::winrt::create(buf.as_ptr(), buf.len() as u32, out)
}
unsafe extern "win64" fn boxed_trust(_: *mut BoxedObj, out: *mut i32) -> Hr {
    if out.is_null() {
        return E_POINTER;
    }
    *out = 0;
    0
}
unsafe extern "win64" fn boxed_get_type(this: *mut BoxedObj, out: *mut i32) -> Hr {
    if out.is_null() {
        return E_POINTER;
    }
    // Map Platform::TypeCode to Windows.Foundation.PropertyType for scalar types.
    *out = match (*this).type_code {
        3 => 11,  // Boolean
        4 => 10,  // Char16
        6 => 1,   // UInt8
        7 => 2,   // Int16
        8 => 3,   // UInt16
        9 => 4,   // Int32
        10 => 5,  // UInt32
        11 => 6,  // Int64
        12 => 7,  // UInt64
        13 => 8,  // Single
        14 => 9,  // Double
        16 => 14, // DateTime
        18 => 12, // String
        _ => 0,
    };
    0
}
unsafe extern "win64" fn boxed_is_numeric(this: *mut BoxedObj, out: *mut u8) -> Hr {
    if out.is_null() {
        return E_POINTER;
    }
    *out = u8::from((6..=14).contains(&(*this).type_code));
    0
}
static BOXED_VTBL: BoxedVtbl = BoxedVtbl {
    query: boxed_qi,
    add_ref: boxed_add_ref,
    release: boxed_release,
    iids: boxed_iids,
    name: boxed_name,
    trust: boxed_trust,
    get_type: boxed_get_type,
    get_is_numeric: boxed_is_numeric,
};

unsafe extern "win64" fn create_value(type_code: i32, value: *const u8) -> usize {
    if type_code == 0 {
        return 0;
    }
    if type_code == 1 {
        if value.is_null() {
            return 0;
        }
        let obj = *(value as *const usize);
        if obj != 0 {
            crate::oleaut::com_add_ref(obj);
        }
        return obj;
    }
    if type_code == 18 && !value.is_null() {
        // String: HSTRING pointer passed directly (or via pointer-to-HSTRING).
        let mut h = *(value as *const crate::winrt::H);
        let mut out: crate::winrt::H = ptr::null_mut();
        if !h.is_null() {
            let mut len = 0u32;
            let raw = crate::winrt::raw(h, &mut len);
            let _ = crate::winrt::create(raw, len, &mut out);
        }
        h = out;
        let mut buf = [0u8; 16];
        buf[..8].copy_from_slice(&(h as usize).to_le_bytes());
        return Box::into_raw(Box::new(BoxedObj {
            vtbl: &BOXED_VTBL,
            refs: AtomicU32::new(1),
            type_code,
            value: buf,
        })) as usize;
    }
    let copy_len = match type_code {
        3 | 5 | 6 => 1,
        4 | 7 | 8 => 2,
        9 | 10 | 13 => 4,
        11 | 12 | 14 | 16 => 8,
        _ => 16,
    };
    let mut buf = [0u8; 16];
    if !value.is_null() {
        ptr::copy_nonoverlapping(value, buf.as_mut_ptr(), copy_len);
    }
    eprintln!("[upp] vccorlib CreateValue(type_code={type_code})");
    Box::into_raw(Box::new(BoxedObj {
        vtbl: &BOXED_VTBL,
        refs: AtomicU32::new(1),
        type_code,
        value: buf,
    })) as usize
}

// --- Platform::Details::GetIBoxVtable ---
// Thunk vtable placed at obj + 0x08; forwards IInspectable calls back to obj.
#[repr(C)]
struct IBoxThunkVtbl {
    query: unsafe extern "win64" fn(usize, *const [u8; 16], *mut usize) -> Hr,
    add_ref: unsafe extern "win64" fn(usize) -> u32,
    release: unsafe extern "win64" fn(usize) -> u32,
    iids: unsafe extern "win64" fn(usize, *mut u32, *mut usize) -> Hr,
    name: unsafe extern "win64" fn(usize, *mut crate::winrt::H) -> Hr,
    trust: unsafe extern "win64" fn(usize, *mut i32) -> Hr,
    get_value: unsafe extern "win64" fn(usize, *mut usize) -> Hr,
}

unsafe fn ibox_base(this: usize) -> (usize, *const usize) {
    let base = this - 8;
    let vtbl = *(base as *const *const usize);
    (base, vtbl)
}

unsafe extern "win64" fn ibox_qi(this: usize, iid: *const [u8; 16], out: *mut usize) -> Hr {
    let (base, vtbl) = ibox_base(this);
    let f: unsafe extern "win64" fn(usize, *const [u8; 16], *mut usize) -> Hr =
        std::mem::transmute(*vtbl);
    f(base, iid, out)
}
unsafe extern "win64" fn ibox_add_ref(this: usize) -> u32 {
    let (base, vtbl) = ibox_base(this);
    let f: unsafe extern "win64" fn(usize) -> u32 = std::mem::transmute(*vtbl.add(1));
    f(base)
}
unsafe extern "win64" fn ibox_release(this: usize) -> u32 {
    let (base, vtbl) = ibox_base(this);
    let f: unsafe extern "win64" fn(usize) -> u32 = std::mem::transmute(*vtbl.add(2));
    f(base)
}
unsafe extern "win64" fn ibox_iids(this: usize, n: *mut u32, out: *mut usize) -> Hr {
    let (base, vtbl) = ibox_base(this);
    let f: unsafe extern "win64" fn(usize, *mut u32, *mut usize) -> Hr =
        std::mem::transmute(*vtbl.add(3));
    f(base, n, out)
}
unsafe extern "win64" fn ibox_name(this: usize, out: *mut crate::winrt::H) -> Hr {
    let (base, vtbl) = ibox_base(this);
    let f: unsafe extern "win64" fn(usize, *mut crate::winrt::H) -> Hr =
        std::mem::transmute(*vtbl.add(4));
    f(base, out)
}
unsafe extern "win64" fn ibox_trust(this: usize, out: *mut i32) -> Hr {
    let (base, vtbl) = ibox_base(this);
    let f: unsafe extern "win64" fn(usize, *mut i32) -> Hr = std::mem::transmute(*vtbl.add(5));
    f(base, out)
}
unsafe extern "win64" fn ibox_get_value(_: usize, out: *mut usize) -> Hr {
    if !out.is_null() {
        *out = 0;
    }
    0x8000_4001u32 as Hr
}

static IBOX_VTBL: IBoxThunkVtbl = IBoxThunkVtbl {
    query: ibox_qi,
    add_ref: ibox_add_ref,
    release: ibox_release,
    iids: ibox_iids,
    name: ibox_name,
    trust: ibox_trust,
    get_value: ibox_get_value,
};

extern "win64" fn get_ibox_vtable(_obj: usize) -> usize {
    &IBOX_VTBL as *const IBoxThunkVtbl as usize
}

// --- Platform::Details::Heap ---
// C++/CX passes (object_size, full_size) where full_size includes tracking/control overhead.
unsafe extern "win64" fn heap_allocate(size: usize, full_size: usize) -> usize {
    let bytes = size.max(full_size).max(1);
    tux_kernel::kernel32::win_heap_alloc(0, 8 /* HEAP_ZERO_MEMORY */, bytes)
}

unsafe extern "win64" fn heap_free(ptr: usize) {
    if ptr != 0 {
        tux_kernel::kernel32::win_heap_free(0, 0, ptr);
    }
}

// --- Concurrency::reader_writer_lock backed by SRWLOCK ---
unsafe extern "win64" fn rw_lock_ctor(this: *mut usize) -> *mut usize {
    if !this.is_null() {
        sync::win_initialize_srwlock(this);
    }
    this
}

unsafe extern "win64" fn rw_lock_dtor(_this: *mut usize) {}

unsafe extern "win64" fn scoped_lock_ctor(this: *mut usize, lock: *mut usize) -> *mut usize {
    if !this.is_null() {
        *this = lock as usize;
        if !lock.is_null() {
            sync::win_acquire_srwlock_exclusive(lock);
        }
    }
    this
}

unsafe extern "win64" fn scoped_lock_dtor(this: *mut usize) {
    if !this.is_null() {
        let lock = *this as *mut usize;
        if !lock.is_null() {
            sync::win_release_srwlock_exclusive(lock);
        }
    }
}

pub fn lookup(dll: &str, name: &str) -> Option<usize> {
    let norm = tux_kernel::registry::normalize_dll_name(dll);
    match norm.as_str() {
        "vccorlib140_app.dll" | "vccorlib140.dll" => Some(match name {
            "?InitializeData@Details@Platform@@YAJH@Z" => initialize_data as *const (),
            "?UninitializeData@Details@Platform@@YAXH@Z" => uninitialize_data as *const (),
            "?TerminateModule@Details@Platform@@YA_NPEAVModuleBase@1WRL@Microsoft@@@Z" => {
                terminate_module as *const ()
            }
            "?GetActivationFactory@Details@Platform@@YAJPEAVModuleBase@1WRL@Microsoft@@PEAUHSTRING__@@PEAPEAUIActivationFactory@@@Z" => {
                get_activation_factory as *const ()
            }
            "?GetObjectContext@Details@Platform@@YAPEAUIUnknown@@XZ" => {
                get_object_context as *const ()
            }
            "?GetActivationFactoryByPCWSTR@@YAJPEAXAEAVGuid@Platform@@PEAPEAX@Z" => {
                get_activation_factory_by_pcwstr as *const ()
            }
            "?Allocate@Heap@Details@Platform@@SAPEAX_K0@Z"
            | "?AllocateException@Heap@Details@Platform@@SAPEAX_K0@Z" => heap_allocate as *const (),
            "?Free@Heap@Details@Platform@@SAXPEAX@Z"
            | "?AlignedFree@Heap@Details@Platform@@SAXPEAX@Z" => heap_free as *const (),
            "??0Object@Platform@@QE$AAA@XZ" | "??0Delegate@Platform@@QE$AAA@XZ" => {
                identity_ctor as *const ()
            }
            "?EventSourceInitialize@Details@Platform@@YAXPEAPEAX@Z" => {
                event_source_init as *const ()
            }
            "?__abi_make_type_id@@YAPE$AAVType@Platform@@AEBU__abi_type_descriptor@@@Z" => {
                abi_make_type_id as *const ()
            }
            "?get@FullName@Type@Platform@@QE$AAAPE$AAVString@3@XZ" => {
                type_get_full_name as *const ()
            }
            "?GetTypeCode@Type@Platform@@SA?AW4TypeCode@2@PE$AAV12@@Z" => {
                type_get_type_code as *const ()
            }
            "??BType@Platform@@SA?AVTypeName@Interop@Xaml@UI@Windows@@PE$AAV01@@Z" => {
                type_to_xaml_type_name as *const ()
            }
            "?CreateValue@Details@Platform@@YAPE$AAVObject@2@W4TypeCode@2@PEBX@Z" => {
                create_value as *const ()
            }
            "?GetIBoxVtable@Details@Platform@@YAPEAXPEAX@Z" => get_ibox_vtable as *const (),
            _ => return None,
        } as usize),
        "concrt140_app.dll" | "concrt140.dll" => Some(match name {
            "??0reader_writer_lock@Concurrency@@QEAA@XZ" => rw_lock_ctor as *const (),
            "??1reader_writer_lock@Concurrency@@QEAA@XZ" => rw_lock_dtor as *const (),
            "??0scoped_lock@reader_writer_lock@Concurrency@@QEAA@AEAV12@@Z" => {
                scoped_lock_ctor as *const ()
            }
            "??1scoped_lock@reader_writer_lock@Concurrency@@QEAA@XZ" => {
                scoped_lock_dtor as *const ()
            }
            _ => return None,
        } as usize),
        _ => None,
    }
}
