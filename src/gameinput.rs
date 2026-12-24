//! PC GameInput runtime (GameInputRedist.dll / GameInput.dll) with no attached devices.
//! Keyboard and mouse reach PC games through window messages; GameInput only adds
//! gamepads, so an empty device list keeps the title on its desktop input path.
//! Unknown vtable slots log their first call so new usage appears in the log.
use std::{
    ffi::CStr,
    sync::atomic::{AtomicU64, AtomicUsize, Ordering},
};
use tux_kernel::kernel32;

/// Synthetic HMODULE for the redistributable. Outside every mapped image.
const MODULE: usize = 0x7ffe_00f1_0000;

const READING_NOT_FOUND: u32 = 0x838a_0003;
const NOT_IMPL: u32 = 0x8000_4001;

fn is_gameinput(name: &str) -> bool {
    matches!(tux_kernel::registry::normalize_dll_name(name).as_str(), "gameinputredist.dll" | "gameinput.dll")
}

unsafe extern "win64" fn load_w(name: *const u16) -> usize { load_ex_w(name, 0, 0) }
unsafe extern "win64" fn load_a(name: *const i8) -> usize { load_ex_a(name, 0, 0) }
unsafe extern "win64" fn load_ex_w(name: *const u16, file: usize, flags: u32) -> usize {
    if name.is_null() { return tux_kernel::extra::win_load_library_ex_w(name, file, flags); }
    let text = tux_kernel::extra::read_utf16(name);
    if is_gameinput(&text) { return MODULE; }
    let h = tux_kernel::extra::win_load_library_ex_w(name, file, flags);
    if h == 0 { eprintln!("[upp] LoadLibrary({text:?}) failed"); }
    h
}
unsafe extern "win64" fn load_ex_a(name: *const i8, file: usize, flags: u32) -> usize {
    if name.is_null() { return tux_kernel::extra::win_load_library_ex_a(name, file, flags); }
    let text = CStr::from_ptr(name).to_string_lossy();
    if is_gameinput(&text) { return MODULE; }
    let h = tux_kernel::extra::win_load_library_ex_a(name, file, flags);
    if h == 0 { eprintln!("[upp] LoadLibrary({text:?}) failed"); }
    h
}
unsafe extern "win64" fn proc_address(module: usize, name: usize) -> usize {
    if module != MODULE {
        return kernel32::win_get_proc_address(module, name);
    }
    let symbol = if name >= 0x10000 { CStr::from_ptr(name as *const i8).to_string_lossy().into_owned() } else { format!("#{name}") };
    match symbol.as_str() {
        "GameInputInitialize" => initialize as *const () as usize,
        "GameInputCreate" | "#1" => create as *const () as usize,
        _ => {
            eprintln!("[upp] GameInput export {symbol} missing");
            tux_abi::set_last_error(127);
            0
        }
    }
}
/// Titles check that the redistributable exists in System32 before loading it.
/// Empty files suffice: LoadLibrary never maps them (see `load_ex_w`).
pub fn install_placeholders() {
    for name in ["GameInputRedist.dll", "GameInput.dll"] {
        let path = tux_kernel::vfs::resolve_guest_path(&format!(r"C:\Windows\System32\{name}"), true);
        if !path.exists() {
            let _ = std::fs::File::create(path);
        }
    }
}

pub fn lookup(dll: &str, name: &str) -> Option<usize> {
    let dll = tux_kernel::registry::normalize_dll_name(dll);
    if !matches!(dll.as_str(), "kernel32.dll" | "kernelbase.dll") && !dll.starts_with("api-ms-win-core-libraryloader-") {
        return None;
    }
    Some(match name {
        "LoadLibraryW" => load_w as *const () as usize,
        "LoadLibraryA" => load_a as *const () as usize,
        "LoadLibraryExW" => load_ex_w as *const () as usize,
        "LoadLibraryExA" => load_ex_a as *const () as usize,
        "GetProcAddress" => proc_address as *const () as usize,
        "FreeLibrary" => free as *const () as usize,
        _ => return None,
    })
}

extern "win64" fn free(module: usize) -> i32 { (module == MODULE) as i32 | tux_kernel::extra::win_free_library(module) }

#[repr(C)]
struct Object {
    vtbl: *const usize,
}
unsafe impl Send for Object {}
unsafe impl Sync for Object {}
const SLOTS: usize = 48;
static INSTANCE: std::sync::LazyLock<Object> = std::sync::LazyLock::new(|| {
    let mut v: Vec<usize> = VTABLE.to_vec();
    v[0] = query as *const () as usize;
    v[1] = add_ref as *const () as usize;
    v[2] = release as *const () as usize;
    v[3] = timestamp as *const () as usize;
    v[4] = current_reading as *const () as usize;
    v[5] = relative_reading as *const () as usize;
    v[6] = relative_reading as *const () as usize;
    v[7] = reading_callback as *const () as usize;
    v[8] = device_callback as *const () as usize;
    v[9] = button_callback as *const () as usize;
    v[10] = layout_callback as *const () as usize;
    v[11] = stop_callback as *const () as usize;
    v[12] = unregister as *const () as usize;
    v[14] = find_device as *const () as usize;
    v[15] = find_device as *const () as usize;
    v[16] = focus_policy as *const () as usize;
    Object { vtbl: Box::leak(v.into_boxed_slice()).as_ptr() }
});
static CREATED: AtomicU64 = AtomicU64::new(0);

fn guid(p: *const u8) -> String {
    if p.is_null() { return "null".into(); }
    let b = unsafe { std::slice::from_raw_parts(p, 16) };
    format!("{:08x}-{:04x}-{:04x}-{:02x?}",
        u32::from_le_bytes(b[..4].try_into().unwrap()),
        u16::from_le_bytes([b[4], b[5]]), u16::from_le_bytes([b[6], b[7]]), &b[8..])
}

unsafe extern "win64" fn initialize(iid: *const u8, out: *mut usize) -> u32 {
    eprintln!("[upp] GameInputInitialize({})", guid(iid));
    create(out)
}
unsafe extern "win64" fn create(out: *mut usize) -> u32 {
    if out.is_null() { return 0x8000_4003; }
    CREATED.store(now_us(), Ordering::Relaxed);
    *out = &*INSTANCE as *const Object as *const () as usize;
    0
}

fn now_us() -> u64 {
    let mut ts = libc::timespec { tv_sec: 0, tv_nsec: 0 };
    unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut ts) };
    ts.tv_sec as u64 * 1_000_000 + ts.tv_nsec as u64 / 1000
}

unsafe extern "win64" fn query(this: usize, iid: *const u8, out: *mut usize) -> u32 {
    if out.is_null() { return 0x8000_4003; }
    eprintln!("[upp] GameInput QueryInterface({})", guid(iid));
    *out = this;
    0
}
extern "win64" fn add_ref(_: usize) -> u32 { 2 }
extern "win64" fn release(_: usize) -> u32 { 1 }
// Slot 3 is GetCurrentTimestamp in every published IGameInput version.
extern "win64" fn timestamp(_: usize) -> u64 { now_us() }

// IGameInput v1 (bbaa66d2-837a-40f7-a303-917d500955f4) is the v0 layout without
// GetTemporalReading. Slot 8 receives (device, kind, status filter) as v0 slot 9 does.
const DEVICE_NOT_FOUND: u32 = 0x838a_0001;
static TOKEN: AtomicU64 = AtomicU64::new(1);
unsafe fn token(out: *mut u64) -> u32 {
    if out.is_null() { return 0x8007_0057; }
    *out = TOKEN.fetch_add(1, Ordering::Relaxed);
    0
}
unsafe fn none(out: *mut usize, hr: u32) -> u32 {
    if !out.is_null() { *out = 0; }
    hr
}
unsafe extern "win64" fn current_reading(_: usize, _kind: u32, _device: usize, out: *mut usize) -> u32 { none(out, READING_NOT_FOUND) }
unsafe extern "win64" fn relative_reading(_: usize, _reference: usize, _kind: u32, _device: usize, out: *mut usize) -> u32 { none(out, READING_NOT_FOUND) }
unsafe extern "win64" fn reading_callback(_: usize, _device: usize, _kind: u32, _threshold: f32, _ctx: usize, _f: usize, out: *mut u64) -> u32 { token(out) }
// No device ever connects, so device callbacks are never invoked, even for blocking enumeration.
unsafe extern "win64" fn device_callback(_: usize, _device: usize, _kind: u32, _filter: u32, _enumeration: u32, _ctx: usize, _f: usize, out: *mut u64) -> u32 { token(out) }
unsafe extern "win64" fn button_callback(_: usize, _device: usize, _filter: u32, _ctx: usize, _f: usize, out: *mut u64) -> u32 { token(out) }
unsafe extern "win64" fn layout_callback(_: usize, _device: usize, _ctx: usize, _f: usize, out: *mut u64) -> u32 { token(out) }
extern "win64" fn stop_callback(_: usize, _token: u64) {}
extern "win64" fn unregister(_: usize, _token: u64) -> i32 { 1 }
unsafe extern "win64" fn find_device(_: usize, _id: usize, out: *mut usize) -> u32 { none(out, DEVICE_NOT_FOUND) }
extern "win64" fn focus_policy(_: usize, _policy: u32) {}

static SEEN: AtomicUsize = AtomicUsize::new(0);
fn unknown(slot: usize, a: usize, b: usize, c: usize) -> u32 {
    if slot < 64 && SEEN.fetch_or(1 << slot, Ordering::Relaxed) & (1 << slot) == 0 {
        eprintln!("[upp] IGameInput slot {slot}({a:#x}, {b:#x}, {c:#x}) not implemented");
    }
    NOT_IMPL
}

macro_rules! slots {
    ($($n:literal)*) => {
        static VTABLE: std::sync::LazyLock<[usize; SLOTS]> = std::sync::LazyLock::new(|| {
            let mut v = [0usize; SLOTS];
            $( v[$n] = {
                extern "win64" fn f(_: usize, a: usize, b: usize, c: usize) -> u32 { unknown($n, a, b, c) }
                f as *const () as usize
            }; )*
            v
        });
    };
}
slots!(0 1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 16 17 18 19 20 21 22 23 24 25 26 27 28 29 30 31 32 33 34 35 36 37 38 39 40 41 42 43 44 45 46 47);
