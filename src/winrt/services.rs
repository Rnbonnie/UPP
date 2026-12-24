//! Built-in WinRT services needed during UWP startup:
//! - Windows.System.MemoryManager
//! - Windows.ApplicationModel.Resources.Core.ResourceContext
use super::*;
use std::sync::atomic::{AtomicI64, Ordering};

pub(super) const MEMORY_MANAGER: &str = "Windows.System.MemoryManager";
pub(super) const RESOURCE_CONTEXT: &str = "Windows.ApplicationModel.Resources.Core.ResourceContext";
pub(super) const CORE_INPUT_VIEW: &str = "Windows.UI.ViewManagement.Core.CoreInputView";
pub(super) const DEVICE_INFO: &str = "Windows.Devices.Enumeration.DeviceInformation";
pub(super) const DATA_TRANSFER_MANAGER: &str = "Windows.ApplicationModel.DataTransfer.DataTransferManager";

// {94ea2b94-e9cc-49e0-c0ff-ee64ca8f5b90}
const IAGILE_OBJECT: Guid = [
    0x94, 0x2b, 0xea, 0x94, 0xcc, 0xe9, 0xe0, 0x49, 0xc0, 0xff, 0xee, 0x64, 0xca, 0x8f, 0x5b, 0x90,
];
// {5c6c279c-d7ca-4779-9188-4057219ce64c}
const IMEMORY_MANAGER_STATICS: Guid = [
    0x9c, 0x27, 0x6c, 0x5c, 0xca, 0xd7, 0x79, 0x47, 0x91, 0x88, 0x40, 0x57, 0x21, 0x9c, 0xe6, 0x4c,
];
// {6eee351f-6d62-423f-9479-b01f9c9f7669}: GetAppMemoryReport, GetProcessMemoryReport
const IMEMORY_MANAGER_STATICS2: Guid = [
    0x1f, 0x35, 0xee, 0x6e, 0x62, 0x6d, 0x3f, 0x42, 0x94, 0x79, 0xb0, 0x1f, 0x9c, 0x9f, 0x76, 0x69,
];
// {6d65339b-4d6f-45bc-9c5e-e49b3ff2758d}
const IAPP_MEMORY_REPORT: Guid = [
    0x9b, 0x33, 0x65, 0x6d, 0x6f, 0x4d, 0xbc, 0x45, 0x9c, 0x5e, 0xe4, 0x9b, 0x3f, 0xf2, 0x75, 0x8d,
];
// {087305a8-9b70-4782-8741-3a982b6ce5e4}
const IPROCESS_MEMORY_REPORT: Guid = [
    0xa8, 0x05, 0x73, 0x08, 0x70, 0x9b, 0x82, 0x47, 0x87, 0x41, 0x3a, 0x98, 0x2b, 0x6c, 0xe5, 0xe4,
];
// {41f752ef-12af-41b9-ab36-b1eb4b512460}
const IRESOURCE_CONTEXT_STATICS2: Guid = [
    0xef, 0x52, 0xf7, 0x41, 0xaf, 0x12, 0xb9, 0x41, 0xab, 0x36, 0xb1, 0xeb, 0x4b, 0x51, 0x24, 0x60,
];
// {2fa22f4b-707e-4b27-ad0d-d0d8cd468fd2}
const IRESOURCE_CONTEXT: Guid = [
    0x4b, 0x2f, 0xa2, 0x2f, 0x7e, 0x70, 0x27, 0x4b, 0xad, 0x0d, 0xd0, 0xd8, 0xcd, 0x46, 0x8f, 0xd2,
];

#[repr(C)]
struct Obj {
    vtbl: &'static Inspectable,
    iid: Guid,
    name: &'static str,
}
type ObjPtr = *const Obj;

#[repr(C)]
struct Inspectable {
    query: unsafe extern "win64" fn(ObjPtr, *const Guid, *mut ObjPtr) -> Hr,
    add_ref: extern "win64" fn(ObjPtr) -> u32,
    release: extern "win64" fn(ObjPtr) -> u32,
    iids: unsafe extern "win64" fn(ObjPtr, *mut u32, *mut *mut Guid) -> Hr,
    name: unsafe extern "win64" fn(ObjPtr, *mut H) -> Hr,
    trust: unsafe extern "win64" fn(ObjPtr, *mut i32) -> Hr,
}

unsafe extern "win64" fn query(this: ObjPtr, iid: *const Guid, out: *mut ObjPtr) -> Hr {
    if out.is_null() {
        return POINTER;
    }
    *out = ptr::null();
    if iid.is_null() {
        return POINTER;
    }
    if !matches!(*iid, UNKNOWN | INSPECTABLE | IAGILE_OBJECT) && *iid != (*this).iid {
        eprintln!(
            "[upp] unsupported interface on {}: {:02x?}",
            (*this).name,
            *iid
        );
        return NO_INTERFACE;
    }
    *out = this;
    0
}
extern "win64" fn add_ref(_: ObjPtr) -> u32 {
    2
}
extern "win64" fn release(_: ObjPtr) -> u32 {
    1
}
unsafe extern "win64" fn iids(this: ObjPtr, count: *mut u32, out: *mut *mut Guid) -> Hr {
    if out.is_null() || count.is_null() {
        return POINTER;
    }
    *count = 0;
    *out = tux_kernel::extra::win_co_task_mem_alloc(16) as *mut Guid;
    if (*out).is_null() {
        return 0x8007_000eu32 as Hr;
    }
    **out = (*this).iid;
    *count = 1;
    0
}
unsafe extern "win64" fn get_name(this: ObjPtr, out: *mut H) -> Hr {
    string((*this).name, out)
}
unsafe extern "win64" fn get_trust(_: ObjPtr, out: *mut i32) -> Hr {
    if out.is_null() {
        return POINTER;
    }
    *out = 0;
    0
}

const BASE: Inspectable = Inspectable {
    query,
    add_ref,
    release,
    iids,
    name: get_name,
    trust: get_trust,
};

// --- MemoryManager ---
static NEXT_TOKEN: AtomicI64 = AtomicI64::new(1);

fn rss_bytes() -> u64 {
    let page = unsafe { libc::sysconf(libc::_SC_PAGESIZE) }.max(4096) as u64;
    std::fs::read_to_string("/proc/self/statm")
        .ok()
        .and_then(|s| s.split_whitespace().nth(1)?.parse::<u64>().ok())
        .map_or(64 * 1024 * 1024, |pages| pages * page)
}

fn mem_limit_bytes() -> u64 {
    std::fs::read_to_string("/proc/meminfo")
        .ok()
        .and_then(|s| {
            let line = s.lines().find(|l| l.starts_with("MemTotal:"))?;
            let kb = line.split_whitespace().nth(1)?.parse::<u64>().ok()?;
            Some(kb * 1024)
        })
        .unwrap_or(4 * 1024 * 1024 * 1024)
}

#[repr(C)]
struct MemoryManagerVtbl {
    base: Inspectable,
    usage: unsafe extern "win64" fn(ObjPtr, *mut u64) -> Hr,
    limit: unsafe extern "win64" fn(ObjPtr, *mut u64) -> Hr,
    level: unsafe extern "win64" fn(ObjPtr, *mut i32) -> Hr,
    add_increased: unsafe extern "win64" fn(ObjPtr, usize, *mut i64) -> Hr,
    rem_increased: extern "win64" fn(ObjPtr, i64) -> Hr,
    add_decreased: unsafe extern "win64" fn(ObjPtr, usize, *mut i64) -> Hr,
    rem_decreased: extern "win64" fn(ObjPtr, i64) -> Hr,
    add_limit_changing: unsafe extern "win64" fn(ObjPtr, usize, *mut i64) -> Hr,
    rem_limit_changing: extern "win64" fn(ObjPtr, i64) -> Hr,
}

unsafe extern "win64" fn mm_usage(_: ObjPtr, out: *mut u64) -> Hr {
    if out.is_null() {
        return POINTER;
    }
    *out = rss_bytes();
    0
}
unsafe extern "win64" fn mm_limit(_: ObjPtr, out: *mut u64) -> Hr {
    if out.is_null() {
        return POINTER;
    }
    *out = mem_limit_bytes();
    0
}
unsafe extern "win64" fn mm_level(_: ObjPtr, out: *mut i32) -> Hr {
    if out.is_null() {
        return POINTER;
    }
    *out = 0; // AppMemoryUsageLevel::Low
    0
}
unsafe extern "win64" fn event_add(_: ObjPtr, _handler: usize, token: *mut i64) -> Hr {
    if token.is_null() {
        return POINTER;
    }
    *token = NEXT_TOKEN.fetch_add(1, Ordering::Relaxed);
    0
}
extern "win64" fn event_remove(_: ObjPtr, _token: i64) -> Hr {
    0
}

static MM_VTBL: MemoryManagerVtbl = MemoryManagerVtbl {
    base: BASE,
    usage: mm_usage,
    limit: mm_limit,
    level: mm_level,
    add_increased: event_add,
    rem_increased: event_remove,
    add_decreased: event_add,
    rem_decreased: event_remove,
    add_limit_changing: event_add,
    rem_limit_changing: event_remove,
};
static MM_OBJ: Obj = Obj {
    vtbl: &MM_VTBL.base,
    iid: IMEMORY_MANAGER_STATICS,
    name: MEMORY_MANAGER,
};

// Reports are snapshots. The guest sees resident memory as both commit and working set.
#[repr(C)]
struct ReportVtbl<const N: usize> {
    base: Inspectable,
    values: [unsafe extern "win64" fn(ObjPtr, *mut u64) -> Hr; N],
}
static APP_REPORT_VTBL: ReportVtbl<4> = ReportVtbl { base: BASE, values: [mm_usage, mm_usage, mm_usage, mm_limit] };
static APP_REPORT: Obj = Obj { vtbl: &APP_REPORT_VTBL.base, iid: IAPP_MEMORY_REPORT, name: "Windows.System.AppMemoryReport" };
static PROCESS_REPORT_VTBL: ReportVtbl<2> = ReportVtbl { base: BASE, values: [mm_usage, mm_usage] };
static PROCESS_REPORT: Obj = Obj {
    vtbl: &PROCESS_REPORT_VTBL.base,
    iid: IPROCESS_MEMORY_REPORT,
    name: "Windows.System.ProcessMemoryReport",
};
#[repr(C)]
struct MemoryManager2Vtbl {
    base: Inspectable,
    reports: [unsafe extern "win64" fn(ObjPtr, *mut ObjPtr) -> Hr; 2],
}
unsafe extern "win64" fn app_report(_: ObjPtr, out: *mut ObjPtr) -> Hr {
    if out.is_null() { return POINTER; }
    *out = &APP_REPORT;
    0
}
unsafe extern "win64" fn process_report(_: ObjPtr, out: *mut ObjPtr) -> Hr {
    if out.is_null() { return POINTER; }
    *out = &PROCESS_REPORT;
    0
}
static MM2_VTBL: MemoryManager2Vtbl = MemoryManager2Vtbl { base: BASE, reports: [app_report, process_report] };
static MM2_OBJ: Obj = Obj { vtbl: &MM2_VTBL.base, iid: IMEMORY_MANAGER_STATICS2, name: MEMORY_MANAGER };

pub(super) unsafe fn memory_manager_factory(iid: *const Guid, out: *mut This) -> Hr {
    if !iid.is_null() && *iid == IMEMORY_MANAGER_STATICS2 {
        return query(&MM2_OBJ, iid, out.cast());
    }
    query(&MM_OBJ, iid, out.cast())
}

// --- ResourceContext ---
// Windows SDK IResourceContextStatics2 has 5 methods (slots 6..10).
#[repr(C)]
struct ResourceContextStatics2Vtbl {
    base: Inspectable,
    get_for_current_view: unsafe extern "win64" fn(ObjPtr, *mut ObjPtr) -> Hr,
    set_global_qualifier_value: extern "win64" fn(ObjPtr, H, H) -> Hr,
    reset_global_qualifier_values: extern "win64" fn(ObjPtr) -> Hr,
    reset_global_qualifier_values_for_specified: extern "win64" fn(ObjPtr, usize) -> Hr,
    get_for_view_independent_use: unsafe extern "win64" fn(ObjPtr, *mut ObjPtr) -> Hr,
}

#[repr(C)]
struct ResourceContextVtbl {
    base: Inspectable,
    get_qualifier_values: extern "win64" fn(ObjPtr, usize) -> Hr,
    reset: extern "win64" fn(ObjPtr) -> Hr,
    reset_qualifiers: extern "win64" fn(ObjPtr, usize) -> Hr,
    override_to_match: extern "win64" fn(ObjPtr, usize) -> Hr,
    clone: unsafe extern "win64" fn(ObjPtr, *mut ObjPtr) -> Hr,
    get_languages: extern "win64" fn(ObjPtr, usize) -> Hr,
    put_languages: extern "win64" fn(ObjPtr, usize) -> Hr,
}

unsafe extern "win64" fn rc_get_instance(_: ObjPtr, out: *mut ObjPtr) -> Hr {
    if out.is_null() {
        return POINTER;
    }
    *out = &RC_INSTANCE;
    0
}
// --- ResourceContext QualifierValues (IObservableMap<String, String> + IMap<String, String>) ---
// {1e036276-2f60-55f6-b7f3-f86079e6900b}
const IOBS_MAP_STR_STR: Guid = [
    0x76, 0x62, 0x03, 0x1e, 0x60, 0x2f, 0xf6, 0x55, 0xb7, 0xf3, 0xf8, 0x60, 0x79, 0xe6, 0x90, 0x0b,
];
// {3c2925fe-8519-45c1-aa79-197b6718c1c1}
const IMAP_STR_STR: Guid = [
    0xfe, 0x25, 0x29, 0x3c, 0x19, 0x85, 0xc1, 0x45, 0xaa, 0x79, 0x19, 0x7b, 0x67, 0x18, 0xc1, 0xc1,
];

#[repr(C)]
struct ObsMapVtbl {
    query: unsafe extern "win64" fn(*mut QualMapObj, *const Guid, *mut usize) -> Hr,
    add_ref: unsafe extern "win64" fn(*mut QualMapObj) -> u32,
    release: unsafe extern "win64" fn(*mut QualMapObj) -> u32,
    iids: unsafe extern "win64" fn(*mut QualMapObj, *mut u32, *mut *mut Guid) -> Hr,
    name: unsafe extern "win64" fn(*mut QualMapObj, *mut H) -> Hr,
    trust: unsafe extern "win64" fn(*mut QualMapObj, *mut i32) -> Hr,
    add_map_changed: unsafe extern "win64" fn(*mut QualMapObj, usize, *mut i64) -> Hr,
    remove_map_changed: extern "win64" fn(*mut QualMapObj, i64) -> Hr,
}

#[repr(C)]
struct QualMapVtbl {
    query: unsafe extern "win64" fn(*mut usize, *const Guid, *mut usize) -> Hr,
    add_ref: unsafe extern "win64" fn(*mut usize) -> u32,
    release: unsafe extern "win64" fn(*mut usize) -> u32,
    iids: unsafe extern "win64" fn(*mut usize, *mut u32, *mut *mut Guid) -> Hr,
    name: unsafe extern "win64" fn(*mut usize, *mut H) -> Hr,
    trust: unsafe extern "win64" fn(*mut usize, *mut i32) -> Hr,
    lookup: unsafe extern "win64" fn(*mut usize, H, *mut H) -> Hr,
    size: unsafe extern "win64" fn(*mut usize, *mut u32) -> Hr,
    has_key: unsafe extern "win64" fn(*mut usize, H, *mut u8) -> Hr,
    get_view: extern "win64" fn(*mut usize, *mut usize) -> Hr,
    insert: unsafe extern "win64" fn(*mut usize, H, H, *mut u8) -> Hr,
    remove: unsafe extern "win64" fn(*mut usize, H) -> Hr,
    clear: unsafe extern "win64" fn(*mut usize) -> Hr,
}

#[repr(C)]
struct QualMapObj {
    obs_vtbl: &'static ObsMapVtbl,
    map_vtbl: &'static QualMapVtbl,
    entries: std::sync::Mutex<std::collections::HashMap<String, String>>,
}

unsafe fn qm_from_map(this: *mut usize) -> *mut QualMapObj {
    (this as *mut u8).sub(std::mem::offset_of!(QualMapObj, map_vtbl)) as *mut QualMapObj
}

unsafe fn h_to_string(s: H) -> String {
    let mut len = 0u32;
    let p = raw(s, &mut len);
    if p.is_null() || len == 0 {
        String::new()
    } else {
        String::from_utf16_lossy(slice::from_raw_parts(p, len as usize))
    }
}

unsafe extern "win64" fn qm_qi(this: *mut QualMapObj, iid: *const Guid, out: *mut usize) -> Hr {
    if out.is_null() { return POINTER; }
    *out = 0;
    if iid.is_null() { return POINTER; }
    *out = match *iid {
        UNKNOWN | INSPECTABLE | IAGILE_OBJECT | IOBS_MAP_STR_STR => this as usize,
        IMAP_STR_STR => &mut (*this).map_vtbl as *mut _ as usize,
        _ => {
            eprintln!("[upp] unsupported interface on QualifierValues: {:02x?}", *iid);
            return NO_INTERFACE;
        }
    };
    0
}
unsafe extern "win64" fn qm_add_ref(_: *mut QualMapObj) -> u32 { 2 }
unsafe extern "win64" fn qm_release(_: *mut QualMapObj) -> u32 { 1 }
unsafe extern "win64" fn qm_iids(_: *mut QualMapObj, count: *mut u32, out: *mut *mut Guid) -> Hr {
    if out.is_null() || count.is_null() { return POINTER; }
    *count = 0;
    *out = tux_kernel::extra::win_co_task_mem_alloc(32) as *mut Guid;
    if (*out).is_null() { return 0x8007_000eu32 as Hr; }
    **out = IOBS_MAP_STR_STR;
    *(*out).add(1) = IMAP_STR_STR;
    *count = 2;
    0
}
unsafe extern "win64" fn qm_name(_: *mut QualMapObj, out: *mut H) -> Hr {
    string("Windows.Foundation.Collections.IObservableMap`2<String, String>", out)
}
unsafe extern "win64" fn qm_trust(_: *mut QualMapObj, out: *mut i32) -> Hr {
    if out.is_null() { return POINTER; }
    *out = 0; 0
}
unsafe extern "win64" fn qm_add_changed(_: *mut QualMapObj, _handler: usize, token: *mut i64) -> Hr {
    if token.is_null() { return POINTER; }
    *token = NEXT_TOKEN.fetch_add(1, Ordering::Relaxed);
    0
}
extern "win64" fn qm_remove_changed(_: *mut QualMapObj, _token: i64) -> Hr { 0 }

unsafe extern "win64" fn qm_map_qi(this: *mut usize, iid: *const Guid, out: *mut usize) -> Hr {
    qm_qi(qm_from_map(this), iid, out)
}
unsafe extern "win64" fn qm_map_add_ref(_: *mut usize) -> u32 { 2 }
unsafe extern "win64" fn qm_map_release(_: *mut usize) -> u32 { 1 }
unsafe extern "win64" fn qm_map_iids(this: *mut usize, count: *mut u32, out: *mut *mut Guid) -> Hr {
    qm_iids(qm_from_map(this), count, out)
}
unsafe extern "win64" fn qm_map_name(this: *mut usize, out: *mut H) -> Hr {
    qm_name(qm_from_map(this), out)
}
unsafe extern "win64" fn qm_map_trust(this: *mut usize, out: *mut i32) -> Hr {
    qm_trust(qm_from_map(this), out)
}
unsafe extern "win64" fn qm_lookup(this: *mut usize, key: H, out: *mut H) -> Hr {
    if out.is_null() { return POINTER; }
    *out = ptr::null_mut();
    let k = h_to_string(key).to_ascii_lowercase();
    let map = (*qm_from_map(this)).entries.lock().unwrap();
    if let Some((_, v)) = map.iter().find(|(ek, _)| ek.to_ascii_lowercase() == k) {
        string(v, out)
    } else {
        eprintln!("[upp] QualifierValues miss: {:?} (key={:#x})", h_to_string(key), key as usize);
        0x8000_000bu32 as Hr // E_BOUNDS
    }
}
unsafe extern "win64" fn qm_size(this: *mut usize, out: *mut u32) -> Hr {
    if out.is_null() { return POINTER; }
    *out = (*qm_from_map(this)).entries.lock().unwrap().len() as u32;
    0
}
unsafe extern "win64" fn qm_has_key(this: *mut usize, key: H, out: *mut u8) -> Hr {
    if out.is_null() { return POINTER; }
    let k = h_to_string(key).to_ascii_lowercase();
    let map = (*qm_from_map(this)).entries.lock().unwrap();
    *out = u8::from(map.keys().any(|ek| ek.to_ascii_lowercase() == k));
    0
}
extern "win64" fn qm_get_view(_: *mut usize, out: *mut usize) -> Hr {
    if !out.is_null() { unsafe { *out = 0; } }
    NOT_IMPL
}
unsafe extern "win64" fn qm_insert(this: *mut usize, key: H, val: H, replaced: *mut u8) -> Hr {
    let k = h_to_string(key);
    let v = h_to_string(val);
    let prev = (*qm_from_map(this)).entries.lock().unwrap().insert(k, v).is_some();
    if !replaced.is_null() { *replaced = u8::from(prev); }
    0
}
unsafe extern "win64" fn qm_remove(this: *mut usize, key: H) -> Hr {
    let k = h_to_string(key);
    (*qm_from_map(this)).entries.lock().unwrap().remove(&k);
    0
}
unsafe extern "win64" fn qm_clear(this: *mut usize) -> Hr {
    (*qm_from_map(this)).entries.lock().unwrap().clear();
    0
}
static OBS_VTBL: ObsMapVtbl = ObsMapVtbl {
    query: qm_qi, add_ref: qm_add_ref, release: qm_release, iids: qm_iids,
    name: qm_name, trust: qm_trust, add_map_changed: qm_add_changed, remove_map_changed: qm_remove_changed,
};
static QM_VTBL: QualMapVtbl = QualMapVtbl {
    query: qm_map_qi, add_ref: qm_map_add_ref, release: qm_map_release, iids: qm_map_iids,
    name: qm_map_name, trust: qm_map_trust, lookup: qm_lookup, size: qm_size,
    has_key: qm_has_key, get_view: qm_get_view, insert: qm_insert, remove: qm_remove, clear: qm_clear,
};
static QUAL_MAP: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
fn qual_map_ptr() -> usize {
    *QUAL_MAP.get_or_init(|| {
        let mut map = std::collections::HashMap::new();
        for (k, v) in [
            ("Language", "en-US"),
            ("Contrast", "standard"),
            ("Scale", "100"),
            ("HomeRegion", "001"),
            ("TargetSize", "256"),
            ("LayoutDirection", "LTR"),
            ("Theme", "light"),
            ("AlternateForm", ""),
            ("DXFeatureLevel", "DX11"),
            ("Configuration", ""),
            ("DeviceFamily", "Desktop"),
            ("Custom", ""),
        ] {
            map.insert(k.to_string(), v.to_string());
        }
        Box::into_raw(Box::new(QualMapObj {
            obs_vtbl: &OBS_VTBL,
            map_vtbl: &QM_VTBL,
            entries: std::sync::Mutex::new(map),
        })) as usize
    })
}

extern "win64" fn rc_get_qualifiers(_: ObjPtr, out: usize) -> Hr {
    if out == 0 { return POINTER; }
    unsafe { *(out as *mut usize) = qual_map_ptr(); }
    0
}
extern "win64" fn rc_reset_qualifiers(_: ObjPtr, _: usize) -> Hr {
    eprintln!("[upp] ResourceContext::ResetQualifierValues called");
    NOT_IMPL
}
extern "win64" fn rc_override(_: ObjPtr, _: usize) -> Hr {
    eprintln!("[upp] ResourceContext::OverrideToMatch called");
    NOT_IMPL
}
// --- ResourceContext Languages (IVectorView<HSTRING>) ---
// {2f13c006-a03a-5f69-b090-75a43e33423e}
const IVEC_VIEW_STR: Guid = [
    0x06, 0xc0, 0x13, 0x2f, 0x3a, 0xa0, 0x69, 0x5f, 0xb0, 0x90, 0x75, 0xa4, 0x3e, 0x33, 0x42, 0x3e,
];

#[repr(C)]
struct LangViewVtbl {
    query: unsafe extern "win64" fn(*mut LangViewObj, *const Guid, *mut usize) -> Hr,
    add_ref: unsafe extern "win64" fn(*mut LangViewObj) -> u32,
    release: unsafe extern "win64" fn(*mut LangViewObj) -> u32,
    iids: unsafe extern "win64" fn(*mut LangViewObj, *mut u32, *mut *mut Guid) -> Hr,
    name: unsafe extern "win64" fn(*mut LangViewObj, *mut H) -> Hr,
    trust: unsafe extern "win64" fn(*mut LangViewObj, *mut i32) -> Hr,
    get_at: unsafe extern "win64" fn(*mut LangViewObj, u32, *mut H) -> Hr,
    size: unsafe extern "win64" fn(*mut LangViewObj, *mut u32) -> Hr,
    index_of: unsafe extern "win64" fn(*mut LangViewObj, H, *mut u32, *mut u8) -> Hr,
    get_many: unsafe extern "win64" fn(*mut LangViewObj, u32, u32, *mut H, *mut u32) -> Hr,
}

#[repr(C)]
struct LangViewObj {
    vtbl: &'static LangViewVtbl,
}

unsafe extern "win64" fn lv_qi(this: *mut LangViewObj, iid: *const Guid, out: *mut usize) -> Hr {
    if out.is_null() { return POINTER; }
    *out = 0;
    if iid.is_null() { return POINTER; }
    if !matches!(*iid, UNKNOWN | INSPECTABLE | IAGILE_OBJECT | IVEC_VIEW_STR) {
        eprintln!("[upp] unsupported interface on Languages: {:02x?}", *iid);
        return NO_INTERFACE;
    }
    *out = this as usize;
    0
}
unsafe extern "win64" fn lv_add_ref(_: *mut LangViewObj) -> u32 { 2 }
unsafe extern "win64" fn lv_release(_: *mut LangViewObj) -> u32 { 1 }
unsafe extern "win64" fn lv_iids(_: *mut LangViewObj, count: *mut u32, out: *mut *mut Guid) -> Hr {
    if out.is_null() || count.is_null() { return POINTER; }
    *count = 0;
    *out = tux_kernel::extra::win_co_task_mem_alloc(16) as *mut Guid;
    if (*out).is_null() { return 0x8007_000eu32 as Hr; }
    **out = IVEC_VIEW_STR;
    *count = 1;
    0
}
unsafe extern "win64" fn lv_name(_: *mut LangViewObj, out: *mut H) -> Hr {
    string("Windows.Foundation.Collections.IVectorView`1<String>", out)
}
unsafe extern "win64" fn lv_trust(_: *mut LangViewObj, out: *mut i32) -> Hr {
    if out.is_null() { return POINTER; }
    *out = 0; 0
}
unsafe extern "win64" fn lv_get_at(_: *mut LangViewObj, idx: u32, out: *mut H) -> Hr {
    if out.is_null() { return POINTER; }
    if idx != 0 { return 0x8000_000bu32 as Hr; }
    string("en-US", out)
}
unsafe extern "win64" fn lv_size(_: *mut LangViewObj, out: *mut u32) -> Hr {
    if out.is_null() { return POINTER; }
    *out = 1; 0
}
unsafe extern "win64" fn lv_index_of(_: *mut LangViewObj, val: H, idx: *mut u32, found: *mut u8) -> Hr {
    if idx.is_null() || found.is_null() { return POINTER; }
    if h_to_string(val).eq_ignore_ascii_case("en-US") {
        *idx = 0; *found = 1;
    } else {
        *idx = 0; *found = 0;
    }
    0
}
unsafe extern "win64" fn lv_get_many(_: *mut LangViewObj, start: u32, cap: u32, items: *mut H, actual: *mut u32) -> Hr {
    if actual.is_null() { return POINTER; }
    if start == 0 && cap >= 1 && !items.is_null() {
        let hr = string("en-US", items);
        *actual = if hr == 0 { 1 } else { 0 };
        hr
    } else {
        *actual = 0;
        0
    }
}
static LV_VTBL: LangViewVtbl = LangViewVtbl {
    query: lv_qi, add_ref: lv_add_ref, release: lv_release, iids: lv_iids,
    name: lv_name, trust: lv_trust, get_at: lv_get_at, size: lv_size,
    index_of: lv_index_of, get_many: lv_get_many,
};
static LANG_VIEW: LangViewObj = LangViewObj { vtbl: &LV_VTBL };

extern "win64" fn rc_get_languages(_: ObjPtr, out: usize) -> Hr {
    if out == 0 { return POINTER; }
    unsafe { *(out as *mut usize) = &LANG_VIEW as *const LangViewObj as usize; }
    0
}
extern "win64" fn rc_put_languages(_: ObjPtr, _: usize) -> Hr {
    eprintln!("[upp] ResourceContext::put_Languages called");
    NOT_IMPL
}
extern "win64" fn rc_set_global(_: ObjPtr, _: H, _: H) -> Hr {
    0
}
extern "win64" fn rc_reset(_: ObjPtr) -> Hr {
    0
}
extern "win64" fn rc_reset_specified(_: ObjPtr, _: usize) -> Hr {
    0
}

static RC_INSTANCE_VTBL: ResourceContextVtbl = ResourceContextVtbl {
    base: BASE,
    get_qualifier_values: rc_get_qualifiers,
    reset: rc_reset,
    reset_qualifiers: rc_reset_qualifiers,
    override_to_match: rc_override,
    clone: rc_get_instance,
    get_languages: rc_get_languages,
    put_languages: rc_put_languages,
};
static RC_INSTANCE: Obj = Obj {
    vtbl: &RC_INSTANCE_VTBL.base,
    iid: IRESOURCE_CONTEXT,
    name: RESOURCE_CONTEXT,
};
static RC_STATICS_VTBL: ResourceContextStatics2Vtbl = ResourceContextStatics2Vtbl {
    base: BASE,
    get_for_current_view: rc_get_instance,
    set_global_qualifier_value: rc_set_global,
    reset_global_qualifier_values: rc_reset,
    reset_global_qualifier_values_for_specified: rc_reset_specified,
    get_for_view_independent_use: rc_get_instance,
};
static RC_STATICS: Obj = Obj {
    vtbl: &RC_STATICS_VTBL.base,
    iid: IRESOURCE_CONTEXT_STATICS2,
    name: RESOURCE_CONTEXT,
};

pub(super) unsafe fn resource_context_factory(iid: *const Guid, out: *mut This) -> Hr {
    query(&RC_STATICS, iid, out.cast())
}

// --- CoreInputView ---
// {7d9b97cd-edbe-49cf-a54f-337de052907f}
const ICORE_INPUT_VIEW_STATICS: Guid = [
    0xcd, 0x97, 0x9b, 0x7d, 0xbe, 0xed, 0xcf, 0x49, 0xa5, 0x4f, 0x33, 0x7d, 0xe0, 0x52, 0x90, 0x7f,
];
// {c770cd7a-7001-4c32-bf94-25c1f554cbf1}
const ICORE_INPUT_VIEW: Guid = [
    0x7a, 0xcd, 0x70, 0xc7, 0x01, 0x70, 0x32, 0x4c, 0xbf, 0x94, 0x25, 0xc1, 0xf5, 0x54, 0xcb, 0xf1,
];

#[repr(C)]
struct CoreInputViewStaticsVtbl {
    base: Inspectable,
    get_for_current_view: unsafe extern "win64" fn(ObjPtr, *mut ObjPtr) -> Hr,
}

#[repr(C)]
struct CoreInputViewVtbl {
    base: Inspectable,
    add_occlusions_changed: unsafe extern "win64" fn(ObjPtr, usize, *mut i64) -> Hr,
    remove_occlusions_changed: extern "win64" fn(ObjPtr, i64) -> Hr,
    get_occlusions: extern "win64" fn(ObjPtr, usize) -> Hr,
    try_show_primary_view: unsafe extern "win64" fn(ObjPtr, *mut u8) -> Hr,
    try_hide_primary_view: unsafe extern "win64" fn(ObjPtr, *mut u8) -> Hr,
}

unsafe extern "win64" fn civ_get_for_current_view(_: ObjPtr, out: *mut ObjPtr) -> Hr {
    if out.is_null() {
        return POINTER;
    }
    *out = &CIV_INSTANCE;
    0
}
extern "win64" fn civ_get_occlusions(_: ObjPtr, _: usize) -> Hr {
    NOT_IMPL
}
unsafe extern "win64" fn civ_try_show(_: ObjPtr, out: *mut u8) -> Hr {
    if out.is_null() {
        return POINTER;
    }
    *out = 0;
    0
}
unsafe extern "win64" fn civ_try_hide(_: ObjPtr, out: *mut u8) -> Hr {
    if out.is_null() {
        return POINTER;
    }
    *out = 1;
    0
}

static CIV_INSTANCE_VTBL: CoreInputViewVtbl = CoreInputViewVtbl {
    base: BASE,
    add_occlusions_changed: event_add,
    remove_occlusions_changed: event_remove,
    get_occlusions: civ_get_occlusions,
    try_show_primary_view: civ_try_show,
    try_hide_primary_view: civ_try_hide,
};
static CIV_INSTANCE: Obj = Obj {
    vtbl: &CIV_INSTANCE_VTBL.base,
    iid: ICORE_INPUT_VIEW,
    name: CORE_INPUT_VIEW,
};
static CIV_STATICS_VTBL: CoreInputViewStaticsVtbl = CoreInputViewStaticsVtbl {
    base: BASE,
    get_for_current_view: civ_get_for_current_view,
};
static CIV_STATICS: Obj = Obj {
    vtbl: &CIV_STATICS_VTBL.base,
    iid: ICORE_INPUT_VIEW_STATICS,
    name: CORE_INPUT_VIEW,
};

pub(super) unsafe fn core_input_view_factory(iid: *const Guid, out: *mut This) -> Hr {
    query(&CIV_STATICS, iid, out.cast())
}

// --- DeviceInformation (IDeviceInformationStatics2) ---
// {493b4f34-a84f-45fd-9167-15d1cb1bd1f9}
const IDEVICE_INFO_STATICS2: Guid = [
    0x34, 0x4f, 0x3b, 0x49, 0x4f, 0xa8, 0xfd, 0x45, 0x91, 0x67, 0x15, 0xd1, 0xcb, 0x1b, 0xd1, 0xf9,
];
// {c9eab97d-8f6b-4f96-a9f4-abc814e22271}
const IDEVICE_WATCHER: Guid = [
    0x7d, 0xb9, 0xea, 0xc9, 0x6b, 0x8f, 0x96, 0x4f, 0xa9, 0xf4, 0xab, 0xc8, 0x14, 0xe2, 0x22, 0x71,
];

#[repr(C)]
struct DeviceWatcherVtbl {
    base: Inspectable,
    add_added: unsafe extern "win64" fn(ObjPtr, usize, *mut i64) -> Hr,
    remove_added: extern "win64" fn(ObjPtr, i64) -> Hr,
    add_updated: unsafe extern "win64" fn(ObjPtr, usize, *mut i64) -> Hr,
    remove_updated: extern "win64" fn(ObjPtr, i64) -> Hr,
    add_removed: unsafe extern "win64" fn(ObjPtr, usize, *mut i64) -> Hr,
    remove_removed: extern "win64" fn(ObjPtr, i64) -> Hr,
    add_enum_completed: unsafe extern "win64" fn(ObjPtr, usize, *mut i64) -> Hr,
    remove_enum_completed: extern "win64" fn(ObjPtr, i64) -> Hr,
    add_stopped: unsafe extern "win64" fn(ObjPtr, usize, *mut i64) -> Hr,
    remove_stopped: extern "win64" fn(ObjPtr, i64) -> Hr,
    get_status: unsafe extern "win64" fn(ObjPtr, *mut i32) -> Hr,
    start: extern "win64" fn(ObjPtr) -> Hr,
    stop: extern "win64" fn(ObjPtr) -> Hr,
}
extern "win64" fn dw_nop(_: ObjPtr) -> Hr {
    0
}
unsafe extern "win64" fn dw_status(_: ObjPtr, out: *mut i32) -> Hr {
    if out.is_null() { return POINTER; }
    *out = 1; // DeviceWatcherStatus::Started
    0
}
static DW_VTBL: DeviceWatcherVtbl = DeviceWatcherVtbl {
    base: BASE,
    add_added: event_add, remove_added: event_remove,
    add_updated: event_add, remove_updated: event_remove,
    add_removed: event_add, remove_removed: event_remove,
    add_enum_completed: event_add, remove_enum_completed: event_remove,
    add_stopped: event_add, remove_stopped: event_remove,
    get_status: dw_status, start: dw_nop, stop: dw_nop,
};
static DW_INSTANCE: Obj = Obj { vtbl: &DW_VTBL.base, iid: IDEVICE_WATCHER, name: "Windows.Devices.Enumeration.DeviceWatcher" };

#[repr(C)]
struct DeviceInfoStatics2Vtbl {
    base: Inspectable,
    get_aqs_filter: unsafe extern "win64" fn(ObjPtr, i32, *mut H) -> Hr,
    create_from_id_async: extern "win64" fn(ObjPtr, H, usize, i32, *mut usize) -> Hr,
    find_all_async: extern "win64" fn(ObjPtr, H, usize, i32, *mut usize) -> Hr,
    create_watcher: unsafe extern "win64" fn(ObjPtr, H, usize, i32, *mut ObjPtr) -> Hr,
}
unsafe extern "win64" fn di_get_aqs(_: ObjPtr, _class: i32, out: *mut H) -> Hr {
    if out.is_null() { return POINTER; }
    string("", out)
}
// {00000036-0000-0000-c000-000000000046}
const IASYNC_INFO: Guid = [
    0x36, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0xc0, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x46,
];
// {d5aa9506-1464-57d4-859d-7ee9b26cb1f9}
const IASYNC_OP_DEV_INFO: Guid = [
    0x06, 0x95, 0xaa, 0xd5, 0x64, 0x14, 0xd4, 0x57, 0x85, 0x9d, 0x7e, 0xe9, 0xb2, 0x6c, 0xb1, 0xf9,
];
// {aba0fb95-4398-489d-8e44-e6130927011f}
const IDEVICE_INFO: Guid = [
    0x95, 0xfb, 0xa0, 0xab, 0x98, 0x43, 0x9d, 0x48, 0x8e, 0x44, 0xe6, 0x13, 0x09, 0x27, 0x01, 0x1f,
];
// {bb78502a-f79d-54fa-92c9-90c5039fdf7e}
const IMAP_VIEW_STR_OBJ: Guid = [
    0x2a, 0x50, 0x78, 0xbb, 0x9d, 0xf7, 0xfa, 0x54, 0x92, 0xc9, 0x90, 0xc5, 0x03, 0x9f, 0xdf, 0x7e,
];

#[repr(C)]
struct EmptyMapViewVtbl {
    base: Inspectable,
    lookup: extern "win64" fn(ObjPtr, H, *mut usize) -> Hr,
    size: unsafe extern "win64" fn(ObjPtr, *mut u32) -> Hr,
    has_key: unsafe extern "win64" fn(ObjPtr, H, *mut u8) -> Hr,
    split: unsafe extern "win64" fn(ObjPtr, *mut usize, *mut usize) -> Hr,
}
extern "win64" fn emv_lookup(_: ObjPtr, _: H, out: *mut usize) -> Hr {
    if !out.is_null() { unsafe { *out = 0; } }
    0x8000_000bu32 as Hr // E_BOUNDS
}
unsafe extern "win64" fn emv_size(_: ObjPtr, out: *mut u32) -> Hr {
    if out.is_null() { return POINTER; }
    *out = 0; 0
}
unsafe extern "win64" fn emv_has_key(_: ObjPtr, _: H, out: *mut u8) -> Hr {
    if out.is_null() { return POINTER; }
    *out = 0; 0
}
unsafe extern "win64" fn emv_split(_: ObjPtr, a: *mut usize, b: *mut usize) -> Hr {
    if !a.is_null() { *a = 0; }
    if !b.is_null() { *b = 0; }
    0
}
static EMV_VTBL: EmptyMapViewVtbl = EmptyMapViewVtbl {
    base: BASE, lookup: emv_lookup, size: emv_size, has_key: emv_has_key, split: emv_split,
};
static EMPTY_PROPS: Obj = Obj { vtbl: &EMV_VTBL.base, iid: IMAP_VIEW_STR_OBJ, name: "Windows.Foundation.Collections.IMapView`2<String, Object>" };

#[repr(C)]
struct DeviceInfoVtbl {
    base: Inspectable,
    get_id: unsafe extern "win64" fn(ObjPtr, *mut H) -> Hr,
    get_name: unsafe extern "win64" fn(ObjPtr, *mut H) -> Hr,
    get_is_enabled: unsafe extern "win64" fn(ObjPtr, *mut u8) -> Hr,
    get_is_default: unsafe extern "win64" fn(ObjPtr, *mut u8) -> Hr,
    get_enclosure: unsafe extern "win64" fn(ObjPtr, *mut usize) -> Hr,
    get_properties: unsafe extern "win64" fn(ObjPtr, *mut ObjPtr) -> Hr,
    update: extern "win64" fn(ObjPtr, usize) -> Hr,
    thumb: extern "win64" fn(ObjPtr, *mut usize) -> Hr,
    glyph: extern "win64" fn(ObjPtr, *mut usize) -> Hr,
}
unsafe extern "win64" fn dev_id(_: ObjPtr, out: *mut H) -> Hr {
    if out.is_null() { return POINTER; }
    string("{00000000-0000-0000-FFFF-FFFFFFFFFFFF}", out)
}
unsafe extern "win64" fn dev_name(_: ObjPtr, out: *mut H) -> Hr {
    if out.is_null() { return POINTER; }
    string("Linux Host", out)
}
unsafe extern "win64" fn dev_enabled(_: ObjPtr, out: *mut u8) -> Hr {
    if out.is_null() { return POINTER; }
    *out = 1; 0
}
unsafe extern "win64" fn dev_default(_: ObjPtr, out: *mut u8) -> Hr {
    if out.is_null() { return POINTER; }
    *out = 1; 0
}
unsafe extern "win64" fn dev_enclosure(_: ObjPtr, out: *mut usize) -> Hr {
    if out.is_null() { return POINTER; }
    *out = 0; 0
}
unsafe extern "win64" fn dev_properties(_: ObjPtr, out: *mut ObjPtr) -> Hr {
    if out.is_null() { return POINTER; }
    *out = &EMPTY_PROPS; 0
}
extern "win64" fn dev_update(_: ObjPtr, _: usize) -> Hr { 0 }
extern "win64" fn dev_not_impl(_: ObjPtr, out: *mut usize) -> Hr {
    if !out.is_null() { unsafe { *out = 0; } }
    NOT_IMPL
}
static DEV_INFO_VTBL: DeviceInfoVtbl = DeviceInfoVtbl {
    base: BASE, get_id: dev_id, get_name: dev_name, get_is_enabled: dev_enabled,
    get_is_default: dev_default, get_enclosure: dev_enclosure, get_properties: dev_properties,
    update: dev_update, thumb: dev_not_impl, glyph: dev_not_impl,
};
static DEV_INFO_OBJ: Obj = Obj { vtbl: &DEV_INFO_VTBL.base, iid: IDEVICE_INFO, name: DEVICE_INFO };

#[repr(C)]
struct AsyncInfoVtbl {
    query: unsafe extern "win64" fn(*mut usize, *const Guid, *mut usize) -> Hr,
    add_ref: extern "win64" fn(*mut usize) -> u32,
    release: extern "win64" fn(*mut usize) -> u32,
    iids: unsafe extern "win64" fn(*mut usize, *mut u32, *mut *mut Guid) -> Hr,
    name: unsafe extern "win64" fn(*mut usize, *mut H) -> Hr,
    trust: unsafe extern "win64" fn(*mut usize, *mut i32) -> Hr,
    get_id: unsafe extern "win64" fn(*mut usize, *mut u32) -> Hr,
    get_status: unsafe extern "win64" fn(*mut usize, *mut i32) -> Hr,
    get_error: unsafe extern "win64" fn(*mut usize, *mut Hr) -> Hr,
    cancel: extern "win64" fn(*mut usize) -> Hr,
    close: extern "win64" fn(*mut usize) -> Hr,
}
#[repr(C)]
struct AsyncOpVtbl {
    query: unsafe extern "win64" fn(*mut AsyncOpObj, *const Guid, *mut usize) -> Hr,
    add_ref: extern "win64" fn(*mut AsyncOpObj) -> u32,
    release: extern "win64" fn(*mut AsyncOpObj) -> u32,
    iids: unsafe extern "win64" fn(*mut AsyncOpObj, *mut u32, *mut *mut Guid) -> Hr,
    name: unsafe extern "win64" fn(*mut AsyncOpObj, *mut H) -> Hr,
    trust: unsafe extern "win64" fn(*mut AsyncOpObj, *mut i32) -> Hr,
    put_completed: unsafe extern "win64" fn(*mut AsyncOpObj, usize) -> Hr,
    get_completed: unsafe extern "win64" fn(*mut AsyncOpObj, *mut usize) -> Hr,
    get_results: unsafe extern "win64" fn(*mut AsyncOpObj, *mut ObjPtr) -> Hr,
}
#[repr(C)]
struct AsyncOpObj {
    op_vtbl: &'static AsyncOpVtbl,
    info_vtbl: &'static AsyncInfoVtbl,
}
unsafe extern "win64" fn ao_qi(this: *mut AsyncOpObj, iid: *const Guid, out: *mut usize) -> Hr {
    if out.is_null() { return POINTER; }
    *out = 0;
    if iid.is_null() { return POINTER; }
    *out = match *iid {
        UNKNOWN | INSPECTABLE | IAGILE_OBJECT | IASYNC_OP_DEV_INFO => this as usize,
        IASYNC_INFO => &mut (*this).info_vtbl as *mut _ as usize,
        _ => {
            eprintln!("[upp] unsupported interface on DeviceInfoAsyncOp: {:02x?}", *iid);
            return NO_INTERFACE;
        }
    };
    0
}
extern "win64" fn ao_add_ref(_: *mut AsyncOpObj) -> u32 { 2 }
extern "win64" fn ao_release(_: *mut AsyncOpObj) -> u32 { 1 }
unsafe extern "win64" fn ao_iids(_: *mut AsyncOpObj, n: *mut u32, out: *mut *mut Guid) -> Hr {
    if n.is_null() || out.is_null() { return POINTER; }
    *n = 0; *out = tux_kernel::extra::win_co_task_mem_alloc(32) as *mut Guid;
    if (*out).is_null() { return 0x8007_000eu32 as Hr; }
    **out = IASYNC_OP_DEV_INFO; *(*out).add(1) = IASYNC_INFO; *n = 2; 0
}
unsafe extern "win64" fn ao_name(_: *mut AsyncOpObj, out: *mut H) -> Hr {
    string("Windows.Foundation.IAsyncOperation`1<Windows.Devices.Enumeration.DeviceInformation>", out)
}
unsafe extern "win64" fn ao_trust(_: *mut AsyncOpObj, out: *mut i32) -> Hr {
    if out.is_null() { return POINTER; }
    *out = 0; 0
}
unsafe extern "win64" fn ao_put_completed(this: *mut AsyncOpObj, handler: usize) -> Hr {
    if handler != 0 {
        let vtbl = *(handler as *const *const usize);
        let invoke: unsafe extern "win64" fn(usize, *mut AsyncOpObj, i32) -> Hr =
            std::mem::transmute(*vtbl.add(3));
        let _ = invoke(handler, this, 1 /* AsyncStatus::Completed */);
    }
    0
}
unsafe extern "win64" fn ao_get_completed(_: *mut AsyncOpObj, out: *mut usize) -> Hr {
    if out.is_null() { return POINTER; }
    *out = 0; 0
}
unsafe extern "win64" fn ao_get_results(_: *mut AsyncOpObj, out: *mut ObjPtr) -> Hr {
    if out.is_null() { return POINTER; }
    *out = &DEV_INFO_OBJ; 0
}
unsafe fn ao_from_info(this: *mut usize) -> *mut AsyncOpObj {
    (this as *mut u8).sub(std::mem::offset_of!(AsyncOpObj, info_vtbl)) as *mut AsyncOpObj
}
unsafe extern "win64" fn ai_qi(this: *mut usize, iid: *const Guid, out: *mut usize) -> Hr {
    ao_qi(ao_from_info(this), iid, out)
}
extern "win64" fn ai_add_ref(_: *mut usize) -> u32 { 2 }
extern "win64" fn ai_release(_: *mut usize) -> u32 { 1 }
unsafe extern "win64" fn ai_iids(this: *mut usize, n: *mut u32, out: *mut *mut Guid) -> Hr {
    ao_iids(ao_from_info(this), n, out)
}
unsafe extern "win64" fn ai_name(this: *mut usize, out: *mut H) -> Hr {
    ao_name(ao_from_info(this), out)
}
unsafe extern "win64" fn ai_trust(this: *mut usize, out: *mut i32) -> Hr {
    ao_trust(ao_from_info(this), out)
}
unsafe extern "win64" fn ai_id(_: *mut usize, out: *mut u32) -> Hr {
    if out.is_null() { return POINTER; }
    *out = 1; 0
}
unsafe extern "win64" fn ai_status(_: *mut usize, out: *mut i32) -> Hr {
    if out.is_null() { return POINTER; }
    *out = 1; // Completed
    0
}
unsafe extern "win64" fn ai_error(_: *mut usize, out: *mut Hr) -> Hr {
    if out.is_null() { return POINTER; }
    *out = 0; 0
}
extern "win64" fn ai_nop(_: *mut usize) -> Hr { 0 }
static AO_VTBL: AsyncOpVtbl = AsyncOpVtbl {
    query: ao_qi, add_ref: ao_add_ref, release: ao_release, iids: ao_iids,
    name: ao_name, trust: ao_trust, put_completed: ao_put_completed,
    get_completed: ao_get_completed, get_results: ao_get_results,
};
static AI_VTBL: AsyncInfoVtbl = AsyncInfoVtbl {
    query: ai_qi, add_ref: ai_add_ref, release: ai_release, iids: ai_iids,
    name: ai_name, trust: ai_trust, get_id: ai_id, get_status: ai_status,
    get_error: ai_error, cancel: ai_nop, close: ai_nop,
};
static DEV_INFO_ASYNC: AsyncOpObj = AsyncOpObj { op_vtbl: &AO_VTBL, info_vtbl: &AI_VTBL };

extern "win64" fn di_create_async(_: ObjPtr, a: H, _: usize, c: i32, out: *mut usize) -> Hr {
    eprintln!("[upp] DeviceInformation::CreateFromIdAsync(id={:?}, kind={c})", unsafe { h_to_string(a) });
    if out.is_null() { return POINTER; }
    unsafe { *out = &DEV_INFO_ASYNC as *const AsyncOpObj as usize; }
    0
}
extern "win64" fn di_find_async(_: ObjPtr, _: H, _: usize, _: i32, out: *mut usize) -> Hr {
    eprintln!("[upp] DeviceInformation::FindAllAsyncWithKindAqsFilterAndAdditionalProperties called");
    if !out.is_null() { unsafe { *out = 0; } }
    NOT_IMPL
}
unsafe extern "win64" fn di_create_watcher(_: ObjPtr, aqs: H, _: usize, _: i32, out: *mut ObjPtr) -> Hr {
    eprintln!("[upp] DeviceInformation::CreateWatcher(aqs={:?})", h_to_string(aqs));
    if out.is_null() { return POINTER; }
    *out = &DW_INSTANCE;
    0
}
static DI_STATICS2_VTBL: DeviceInfoStatics2Vtbl = DeviceInfoStatics2Vtbl {
    base: BASE,
    get_aqs_filter: di_get_aqs,
    create_from_id_async: di_create_async,
    find_all_async: di_find_async,
    create_watcher: di_create_watcher,
};
static DI_STATICS2: Obj = Obj { vtbl: &DI_STATICS2_VTBL.base, iid: IDEVICE_INFO_STATICS2, name: DEVICE_INFO };
pub(super) unsafe fn device_info_factory(iid: *const Guid, out: *mut This) -> Hr {
    query(&DI_STATICS2, iid, out.cast())
}

// --- DataTransferManager (IDataTransferManagerInterop) ---
// {3a3dcd6c-3eab-43dc-bcde-45671ce800c8}
const IDTM_INTEROP: Guid = [
    0x6c, 0xcd, 0x3d, 0x3a, 0xab, 0x3e, 0xdc, 0x43, 0xbc, 0xde, 0x45, 0x67, 0x1c, 0xe8, 0x00, 0xc8,
];
// {a5caee9b-8708-49d1-8d36-67d25a8da00c}
const IDTM: Guid = [
    0x9b, 0xee, 0xca, 0xa5, 0x08, 0x87, 0xd1, 0x49, 0x8d, 0x36, 0x67, 0xd2, 0x5a, 0x8d, 0xa0, 0x0c,
];

#[repr(C)]
struct DtmInteropVtbl {
    query: unsafe extern "win64" fn(*const DtmInteropObj, *const Guid, *mut usize) -> Hr,
    add_ref: extern "win64" fn(*const DtmInteropObj) -> u32,
    release: extern "win64" fn(*const DtmInteropObj) -> u32,
    get_for_window: unsafe extern "win64" fn(*const DtmInteropObj, usize, *const Guid, *mut ObjPtr) -> Hr,
    show_share_ui: extern "win64" fn(*const DtmInteropObj, usize) -> Hr,
}
#[repr(C)]
struct DtmInteropObj {
    vtbl: &'static DtmInteropVtbl,
}
unsafe extern "win64" fn dtm_interop_qi(this: *const DtmInteropObj, iid: *const Guid, out: *mut usize) -> Hr {
    if out.is_null() { return POINTER; }
    *out = 0;
    if iid.is_null() { return POINTER; }
    if !matches!(*iid, UNKNOWN | IAGILE_OBJECT | IDTM_INTEROP) {
        return NO_INTERFACE;
    }
    *out = this as usize;
    0
}
extern "win64" fn dtm_interop_add_ref(_: *const DtmInteropObj) -> u32 { 2 }
extern "win64" fn dtm_interop_release(_: *const DtmInteropObj) -> u32 { 1 }
#[repr(C)]
struct DtmVtbl {
    base: Inspectable,
    add_data_requested: unsafe extern "win64" fn(ObjPtr, usize, *mut i64) -> Hr,
    remove_data_requested: extern "win64" fn(ObjPtr, i64) -> Hr,
    add_target_chosen: unsafe extern "win64" fn(ObjPtr, usize, *mut i64) -> Hr,
    remove_target_chosen: extern "win64" fn(ObjPtr, i64) -> Hr,
}
unsafe extern "win64" fn dtm_get_for_window(_: *const DtmInteropObj, _hwnd: usize, iid: *const Guid, out: *mut ObjPtr) -> Hr {
    query(&DTM_INSTANCE, iid, out)
}
extern "win64" fn dtm_show_share(_: *const DtmInteropObj, _hwnd: usize) -> Hr {
    0
}
static DTM_INSTANCE_VTBL: DtmVtbl = DtmVtbl {
    base: BASE,
    add_data_requested: event_add,
    remove_data_requested: event_remove,
    add_target_chosen: event_add,
    remove_target_chosen: event_remove,
};
static DTM_INSTANCE: Obj = Obj { vtbl: &DTM_INSTANCE_VTBL.base, iid: IDTM, name: DATA_TRANSFER_MANAGER };
static DTM_INTEROP_VTBL: DtmInteropVtbl = DtmInteropVtbl {
    query: dtm_interop_qi, add_ref: dtm_interop_add_ref, release: dtm_interop_release,
    get_for_window: dtm_get_for_window, show_share_ui: dtm_show_share,
};
static DTM_INTEROP: DtmInteropObj = DtmInteropObj { vtbl: &DTM_INTEROP_VTBL };
// {c54ec2ec-9f97-4d63-9868-395e271ad8f5}: IDataTransferManagerStatics2::IsSupported.
// There is no share panel, so sharing is reported as unsupported.
const IDTM_STATICS2: Guid = [
    0xec, 0xc2, 0x4e, 0xc5, 0x97, 0x9f, 0x63, 0x4d, 0x98, 0x68, 0x39, 0x5e, 0x27, 0x1a, 0xd8, 0xf5,
];
#[repr(C)]
struct DtmStatics2Vtbl {
    base: Inspectable,
    is_supported: unsafe extern "win64" fn(ObjPtr, *mut u8) -> Hr,
}
unsafe extern "win64" fn dtm_is_supported(_: ObjPtr, out: *mut u8) -> Hr {
    if out.is_null() { return POINTER; }
    *out = 0;
    0
}
static DTM_STATICS2_VTBL: DtmStatics2Vtbl = DtmStatics2Vtbl { base: BASE, is_supported: dtm_is_supported };
static DTM_STATICS2: Obj = Obj { vtbl: &DTM_STATICS2_VTBL.base, iid: IDTM_STATICS2, name: DATA_TRANSFER_MANAGER };

pub(super) unsafe fn data_transfer_manager_factory(iid: *const Guid, out: *mut This) -> Hr {
    if !iid.is_null() && *iid == IDTM_STATICS2 {
        return query(&DTM_STATICS2, iid, out.cast());
    }
    dtm_interop_qi(&DTM_INTEROP, iid, out.cast())
}

// --- ApiInformation (IApiInformationStatics) ---
// Titles probe for optional APIs before using them. Types count as present when
// UPP implements them (built in or from the package manifest); contracts as on
// Windows 11 24H2 for the universal and foundation contracts.
pub(super) const API_INFORMATION: &str = "Windows.Foundation.Metadata.ApiInformation";
// {997439fe-f681-4a11-b416-c13a47e8ba36}
const IAPI_INFORMATION_STATICS: Guid = [
    0xfe, 0x39, 0x74, 0x99, 0x81, 0xf6, 0x11, 0x4a, 0xb4, 0x16, 0xc1, 0x3a, 0x47, 0xe8, 0xba, 0x36,
];

pub(super) fn contract_present(name: &str, major: u16) -> bool {
    match name {
        "Windows.Foundation.UniversalApiContract" => major <= 19,
        "Windows.Foundation.FoundationContract" => major <= 4,
        _ => false,
    }
}

fn type_present(name: &str) -> bool {
    super::class_known(name)
}

unsafe fn answer(what: &str, args: &[H], present: bool, out: *mut u8) -> Hr {
    if out.is_null() {
        return POINTER;
    }
    if std::env::var_os("UPP_TRACE_WINRT").is_some() {
        let args: Vec<String> = args.iter().map(|&h| h_to_string(h)).collect();
        eprintln!("[upp] ApiInformation::{what}({}) -> {present}", args.join(", "));
    }
    *out = present as u8;
    0
}

#[repr(C)]
struct ApiInformationVtbl {
    base: Inspectable,
    is_type_present: unsafe extern "win64" fn(ObjPtr, H, *mut u8) -> Hr,
    is_method_present: unsafe extern "win64" fn(ObjPtr, H, H, *mut u8) -> Hr,
    is_method_present_with_arity: unsafe extern "win64" fn(ObjPtr, H, H, u32, *mut u8) -> Hr,
    is_event_present: unsafe extern "win64" fn(ObjPtr, H, H, *mut u8) -> Hr,
    is_property_present: unsafe extern "win64" fn(ObjPtr, H, H, *mut u8) -> Hr,
    is_read_only_property_present: unsafe extern "win64" fn(ObjPtr, H, H, *mut u8) -> Hr,
    is_writeable_property_present: unsafe extern "win64" fn(ObjPtr, H, H, *mut u8) -> Hr,
    is_enum_named_value_present: unsafe extern "win64" fn(ObjPtr, H, H, *mut u8) -> Hr,
    is_contract_present: unsafe extern "win64" fn(ObjPtr, H, u16, *mut u8) -> Hr,
    is_contract_present_minor: unsafe extern "win64" fn(ObjPtr, H, u16, u16, *mut u8) -> Hr,
}
unsafe extern "win64" fn ai_type(_: ObjPtr, t: H, out: *mut u8) -> Hr {
    answer("IsTypePresent", &[t], type_present(&h_to_string(t)), out)
}
unsafe extern "win64" fn ai_member(_: ObjPtr, t: H, m: H, out: *mut u8) -> Hr {
    answer("IsMemberPresent", &[t, m], type_present(&h_to_string(t)), out)
}
unsafe extern "win64" fn ai_method_arity(_: ObjPtr, t: H, m: H, _arity: u32, out: *mut u8) -> Hr {
    answer("IsMethodPresent", &[t, m], type_present(&h_to_string(t)), out)
}
unsafe extern "win64" fn ai_contract(_: ObjPtr, c: H, major: u16, out: *mut u8) -> Hr {
    answer("IsApiContractPresent", &[c], contract_present(&h_to_string(c), major), out)
}
unsafe extern "win64" fn ai_contract_minor(_: ObjPtr, c: H, major: u16, _minor: u16, out: *mut u8) -> Hr {
    answer("IsApiContractPresent", &[c], contract_present(&h_to_string(c), major), out)
}
static API_INFO_VTBL: ApiInformationVtbl = ApiInformationVtbl {
    base: BASE,
    is_type_present: ai_type,
    is_method_present: ai_member,
    is_method_present_with_arity: ai_method_arity,
    is_event_present: ai_member,
    is_property_present: ai_member,
    is_read_only_property_present: ai_member,
    is_writeable_property_present: ai_member,
    is_enum_named_value_present: ai_member,
    is_contract_present: ai_contract,
    is_contract_present_minor: ai_contract_minor,
};
static API_INFORMATION_OBJ: Obj = Obj { vtbl: &API_INFO_VTBL.base, iid: IAPI_INFORMATION_STATICS, name: API_INFORMATION };
pub(super) unsafe fn api_information_factory(iid: *const Guid, out: *mut This) -> Hr {
    query(&API_INFORMATION_OBJ, iid, out.cast())
}
