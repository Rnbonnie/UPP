//! PC GameInput runtime (GameInputRedist.dll / GameInput.dll), API version 2.
//!
//! The GameInput import library calls `GameInputInitialize(IID_IGameInput_v0)` for a legacy
//! object and queries the versioned IGameInput from it (v2: bbaa66d2-...). Devices are the
//! focused UPP window's keyboard and mouse plus evdev game controllers (see evdev.rs).
//! An input thread with a guest TEB samples them, records readings and runs callbacks.
mod abi;
mod desktop;
mod device;
mod evdev;
mod reading;

use abi::*;
use device::Device;
use reading::{Hub, Payload, Reading, ReadingRef};
use std::{
    cell::RefCell,
    ffi::CStr,
    sync::{
        atomic::{AtomicU32, AtomicU64, AtomicUsize, Ordering},
        Arc, LazyLock, Mutex,
    },
    time::Duration,
};
use tux_kernel::kernel32;

/// Synthetic HMODULE for the redistributable. Outside every mapped image.
const MODULE: usize = 0x7ffe_00f1_0000;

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
        "GameInputCreate" | "#1" => create_legacy as *const () as usize,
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

/// Verbose call log (UPP_TRACE_GAMEINPUT=1).
pub(crate) fn trace(f: impl FnOnce() -> String) {
    static ON: LazyLock<bool> = LazyLock::new(|| std::env::var_os("UPP_TRACE_GAMEINPUT").is_some_and(|v| v != "0"));
    if *ON {
        eprintln!("[upp] GameInput: {}", f());
    }
}

/// Microseconds on the monotonic clock, as GetCurrentTimestamp reports them.
fn now_us() -> u64 {
    let mut ts = libc::timespec { tv_sec: 0, tv_nsec: 0 };
    unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut ts) };
    ts.tv_sec as u64 * 1_000_000 + ts.tv_nsec as u64 / 1000
}

// --- Devices, readings and callbacks ------------------------------------------------

#[derive(Clone, Copy, Debug)]
enum Watch {
    Reading { device: usize, kind: u32 },
    Device { device: usize, kind: u32, filter: u32 },
    SystemButton { device: usize, filter: u32 },
    KeyboardLayout,
}

struct Callback {
    token: u64,
    context: usize,
    func: usize,
    watch: Watch,
    stopped: bool,
    /// Invocations in progress; UnregisterCallback waits for them.
    busy: Arc<AtomicU32>,
}

enum Note {
    Status(&'static Device, u32, u32),
    Reading(ReadingRef),
    Guide(&'static Device, bool),
}

struct Runtime {
    hub: Mutex<Hub>,
    devices: Mutex<Vec<&'static Device>>,
    keyboard: &'static Device,
    mouse: &'static Device,
    pads: Option<Mutex<evdev::Pads>>,
    callbacks: Mutex<Vec<Callback>>,
    /// Tokens of async enumerations the input thread still has to run.
    pending: Mutex<Vec<u64>>,
    focus_policy: AtomicU32,
}

static NEXT_TOKEN: AtomicU64 = AtomicU64::new(1);
thread_local! {
    /// Callbacks running on this thread, so unregistering from inside one does not wait on itself.
    static RUNNING: RefCell<Vec<u64>> = const { RefCell::new(Vec::new()) };
}

impl Runtime {
    fn new(with_pads: bool) -> Runtime {
        let rt = Runtime {
            hub: Mutex::new(Hub::default()),
            devices: Mutex::new(Vec::new()),
            keyboard: device::keyboard(),
            mouse: device::mouse(),
            pads: with_pads.then(|| Mutex::new(evdev::Pads::default())),
            callbacks: Mutex::new(Vec::new()),
            pending: Mutex::new(Vec::new()),
            focus_policy: AtomicU32::new(0),
        };
        rt.devices.lock().unwrap().extend([rt.keyboard, rt.mouse]);
        // Nobody is registered yet; this only records the initial state.
        drop(rt.sample(Duration::ZERO));
        rt
    }

    /// Reads every source once and records changes. Blocks up to `wait` for controller input.
    fn sample(&self, wait: Duration) -> Vec<Note> {
        let events = match &self.pads {
            Some(p) => p.lock().unwrap().poll(wait),
            None => {
                std::thread::sleep(wait);
                Vec::new()
            }
        };
        let ts = now_us();
        let mut notes = Vec::new();
        let mut hub = self.hub.lock().unwrap();
        for e in events {
            match e {
                evdev::Event::Connected(d) => {
                    let mut list = self.devices.lock().unwrap();
                    if !list.iter().any(|x| std::ptr::eq(*x, d)) {
                        list.push(d);
                    }
                    notes.push(Note::Status(d, STATUS_CONNECTED, 0));
                }
                evdev::Event::Disconnected(d) => notes.push(Note::Status(d, 0, STATUS_CONNECTED)),
                evdev::Event::State(d, s) => notes.extend(hub.push(d, ts, Payload::Gamepad(s)).map(Note::Reading)),
                evdev::Event::Guide(d, on) => notes.push(Note::Guide(d, on)),
            }
        }
        notes.extend(hub.push(self.keyboard, ts, Payload::Keys(desktop::keys())).map(Note::Reading));
        notes.extend(hub.push(self.mouse, ts, Payload::Mouse(desktop::mouse())).map(Note::Reading));
        notes
    }

    fn connected(&self, device: usize, kind: u32) -> Vec<&'static Device> {
        self.devices
            .lock()
            .unwrap()
            .iter()
            .filter(|d| d.connected() && (device == 0 || d.ptr() == device) && (kind == 0 || d.kinds() & kind != 0))
            .copied()
            .collect()
    }

    /// Runs the guest callbacks `pick` selects, outside every lock.
    fn invoke(&self, pick: impl Fn(&Callback) -> bool, call: impl Fn(u64, usize, usize)) {
        let chosen: Vec<(u64, usize, usize, Arc<AtomicU32>)> = self
            .callbacks
            .lock()
            .unwrap()
            .iter()
            .filter(|c| !c.stopped && pick(c))
            .map(|c| {
                c.busy.fetch_add(1, Ordering::AcqRel);
                (c.token, c.context, c.func, c.busy.clone())
            })
            .collect();
        for (token, context, func, busy) in chosen {
            RUNNING.with(|r| r.borrow_mut().push(token));
            call(token, context, func);
            RUNNING.with(|r| r.borrow_mut().retain(|t| *t != token));
            busy.fetch_sub(1, Ordering::AcqRel);
        }
    }

    fn device_status(&self, d: &'static Device, current: u32, previous: u32, ts: u64, only: Option<u64>) {
        self.invoke(
            |c| match c.watch {
                Watch::Device { device, kind, filter } => {
                    only.is_none_or(|t| t == c.token)
                        && (device == 0 || device == d.ptr())
                        && (kind == 0 || d.kinds() & kind != 0)
                        && (current ^ previous) & filter != 0
                }
                _ => false,
            },
            |token, context, func| unsafe {
                trace(|| format!("device callback {token}: {:?} {previous:#x} -> {current:#x}", d.name));
                let f: extern "win64" fn(u64, usize, usize, u64, u32, u32) = std::mem::transmute(func);
                f(token, context, d.ptr(), ts, current, previous);
                trace(|| format!("device callback {token} returned"));
            },
        );
    }

    /// Reports every connected device a device callback asks for, as newly connected.
    fn enumerate(&self, token: u64) {
        let watch = self.callbacks.lock().unwrap().iter().find(|c| c.token == token).map(|c| c.watch);
        let Some(Watch::Device { device, kind, .. }) = watch else { return };
        for d in self.connected(device, kind) {
            self.device_status(d, d.status.load(Ordering::Acquire), 0, now_us(), Some(token));
        }
    }

    fn dispatch(&self, notes: Vec<Note>) {
        for note in notes {
            match note {
                Note::Status(d, cur, prev) => {
                    trace(|| format!("device {:?} status {prev:#x} -> {cur:#x}", d.name));
                    self.device_status(d, cur, prev, now_us(), None);
                }
                Note::Reading(r) => self.invoke(
                    |c| matches!(c.watch, Watch::Reading { device, kind } if r.matches(kind, unsafe { Device::from_ptr(device) })),
                    |token, context, func| unsafe {
                        let f: extern "win64" fn(u64, usize, usize) = std::mem::transmute(func);
                        f(token, context, r.as_ptr());
                    },
                ),
                Note::Guide(d, on) => {
                    let (cur, prev) = if on { (SYSTEM_BUTTON_GUIDE, 0) } else { (0, SYSTEM_BUTTON_GUIDE) };
                    self.invoke(
                        |c| matches!(c.watch, Watch::SystemButton { device, filter } if (device == 0 || device == d.ptr()) && filter & SYSTEM_BUTTON_GUIDE != 0),
                        |token, context, func| unsafe {
                            let f: extern "win64" fn(u64, usize, usize, u64, u32, u32) = std::mem::transmute(func);
                            f(token, context, d.ptr(), now_us(), cur, prev);
                        },
                    );
                }
            }
        }
    }

    fn run(&self) {
        loop {
            let notes = self.sample(Duration::from_millis(4));
            let pending = std::mem::take(&mut *self.pending.lock().unwrap());
            for token in pending {
                self.enumerate(token);
            }
            self.dispatch(notes);
        }
    }

    fn register(&self, watch: Watch, context: usize, func: usize) -> u64 {
        let token = NEXT_TOKEN.fetch_add(1, Ordering::Relaxed);
        self.callbacks.lock().unwrap().push(Callback { token, context, func, watch, stopped: false, busy: Arc::default() });
        token
    }

    fn unregister(&self, token: u64) -> bool {
        let removed = {
            let mut list = self.callbacks.lock().unwrap();
            list.iter().position(|c| c.token == token).map(|i| list.remove(i))
        };
        let Some(c) = removed else { return false };
        if !RUNNING.with(|r| r.borrow().contains(&token)) {
            while c.busy.load(Ordering::Acquire) != 0 {
                std::thread::sleep(Duration::from_millis(1));
            }
        }
        true
    }
}

static RUNTIME: LazyLock<&'static Runtime> = LazyLock::new(|| {
    let pads = !cfg!(test) && std::env::var("UPP_GAMEINPUT_EVDEV").as_deref() != Ok("0");
    let rt: &'static Runtime = Box::leak(Box::new(Runtime::new(pads)));
    if !cfg!(test) {
        if let Err(e) = tux_kernel::threads::spawn_guest_thread("gameinput".into(), move || rt.run()) {
            eprintln!("[upp] GameInput: input thread failed: {e}");
        }
    }
    let names: Vec<String> = rt.connected(0, 0).iter().map(|d| d.name.clone()).collect();
    eprintln!("[upp] GameInput v2 devices: {}", names.join(", "));
    rt
});

// --- Exports and IGameInput ---------------------------------------------------------

#[repr(C)]
struct Object {
    vtbl: *const usize,
}
unsafe impl Send for Object {}
unsafe impl Sync for Object {}

static ROOT_REFS: AtomicU32 = AtomicU32::new(0);
static ROOT: LazyLock<Object> = LazyLock::new(|| {
    let v: [usize; 17] = [
        query as *const () as usize,
        add_ref as *const () as usize,
        release as *const () as usize,
        get_current_timestamp as *const () as usize,
        get_current_reading as *const () as usize,
        get_next_reading as *const () as usize,
        get_previous_reading as *const () as usize,
        register_reading_callback as *const () as usize,
        register_device_callback as *const () as usize,
        register_system_button_callback as *const () as usize,
        register_keyboard_layout_callback as *const () as usize,
        stop_callback as *const () as usize,
        unregister_callback as *const () as usize,
        create_dispatcher as *const () as usize,
        find_device_from_id as *const () as usize,
        find_device_from_platform_string as *const () as usize,
        set_focus_policy as *const () as usize,
    ];
    Object { vtbl: Box::leak(Box::new(v)).as_ptr() }
});
/// What GameInputInitialize(IID_IGameInput_v0) returns: IUnknown only, then queried for v2.
/// Its v0 methods are not implemented and log their first use.
static LEGACY: LazyLock<Object> = LazyLock::new(|| {
    let mut v = LEGACY_SLOTS.to_vec();
    v[0] = query as *const () as usize;
    v[1] = add_ref as *const () as usize;
    v[2] = release as *const () as usize;
    Object { vtbl: Box::leak(v.into_boxed_slice()).as_ptr() }
});
fn root() -> usize { &*ROOT as *const Object as usize }
fn legacy() -> usize { &*LEGACY as *const Object as usize }

unsafe extern "win64" fn initialize(iid: *const Guid, out: *mut usize) -> u32 {
    if out.is_null() { return E_POINTER; }
    let iid = Guid::read(iid).unwrap_or_default();
    eprintln!("[upp] GameInputInitialize({iid})");
    let object = if iid == IID_GAMEINPUT {
        root()
    } else if iid == IID_GAMEINPUT_V0 || iid == IID_UNKNOWN {
        legacy()
    } else {
        eprintln!("[upp] GameInput: interface {iid} is not supported (only API v2)");
        *out = 0;
        return E_NOINTERFACE;
    };
    LazyLock::force(&RUNTIME);
    add_ref(object);
    *out = object;
    S_OK
}
unsafe extern "win64" fn create_legacy(out: *mut usize) -> u32 { initialize(&IID_GAMEINPUT_V0, out) }

unsafe extern "win64" fn query(this: usize, iid: *const Guid, out: *mut usize) -> u32 {
    if out.is_null() { return E_POINTER; }
    let iid = Guid::read(iid).unwrap_or_default();
    trace(|| format!("QueryInterface({iid}) on {}", if this == root() { "IGameInput" } else { "legacy object" }));
    let object = if iid == IID_GAMEINPUT {
        root()
    } else if iid == IID_UNKNOWN {
        this
    } else if iid == IID_GAMEINPUT_V0 {
        legacy()
    } else {
        eprintln!("[upp] GameInput QueryInterface({iid}) -> E_NOINTERFACE");
        *out = 0;
        return E_NOINTERFACE;
    };
    add_ref(object);
    *out = object;
    S_OK
}
// The runtime outlives every reference, as the system-wide GameInput service does.
extern "win64" fn add_ref(_: usize) -> u32 { ROOT_REFS.fetch_add(1, Ordering::Relaxed) + 1 }
extern "win64" fn release(_: usize) -> u32 {
    // Saturating: an extra Release must not wrap the count.
    match ROOT_REFS.load(Ordering::Relaxed) {
        0 => 0,
        _ => ROOT_REFS.fetch_sub(1, Ordering::Relaxed) - 1,
    }
}
extern "win64" fn get_current_timestamp(_: usize) -> u64 { now_us() }

unsafe fn hand_out(result: Result<ReadingRef, u32>, out: *mut usize) -> u32 {
    if out.is_null() { return E_POINTER; }
    match result {
        Ok(r) => {
            *out = r.into_raw();
            S_OK
        }
        Err(hr) => {
            *out = 0;
            hr
        }
    }
}
unsafe extern "win64" fn get_current_reading(_: usize, kind: u32, device: usize, out: *mut usize) -> u32 {
    let r = RUNTIME.hub.lock().unwrap().current(kind, Device::from_ptr(device));
    hand_out(r, out)
}
unsafe extern "win64" fn get_next_reading(_: usize, reference: usize, kind: u32, device: usize, out: *mut usize) -> u32 {
    let Some(reference) = Reading::from_ptr(reference) else { return hand_out(Err(E_INVALIDARG), out) };
    let r = RUNTIME.hub.lock().unwrap().next(reference, kind, Device::from_ptr(device));
    hand_out(r, out)
}
unsafe extern "win64" fn get_previous_reading(_: usize, reference: usize, kind: u32, device: usize, out: *mut usize) -> u32 {
    let Some(reference) = Reading::from_ptr(reference) else { return hand_out(Err(E_INVALIDARG), out) };
    let r = RUNTIME.hub.lock().unwrap().previous(reference, kind, Device::from_ptr(device));
    hand_out(r, out)
}

unsafe fn registered(watch: Watch, context: usize, func: usize, out: *mut u64) -> Result<u64, u32> {
    if func == 0 {
        if !out.is_null() { *out = 0; }
        return Err(E_INVALIDARG);
    }
    let token = RUNTIME.register(watch, context, func);
    eprintln!("[upp] GameInput: callback {token} registered for {watch:?}");
    if !out.is_null() { *out = token; }
    Ok(token)
}
fn hr(r: Result<u64, u32>) -> u32 { r.err().unwrap_or(S_OK) }
unsafe extern "win64" fn register_reading_callback(_: usize, device: usize, kind: u32, context: usize, func: usize, out: *mut u64) -> u32 {
    hr(registered(Watch::Reading { device, kind }, context, func, out))
}
unsafe extern "win64" fn register_device_callback(
    _: usize, device: usize, kind: u32, filter: u32, enumeration: u32, context: usize, func: usize, out: *mut u64,
) -> u32 {
    let token = match registered(Watch::Device { device, kind, filter }, context, func, out) {
        Ok(t) => t,
        Err(e) => return e,
    };
    trace(|| format!("callback {token} enumeration kind {enumeration}"));
    match enumeration {
        BLOCKING_ENUMERATION => RUNTIME.enumerate(token),
        ASYNC_ENUMERATION => RUNTIME.pending.lock().unwrap().push(token),
        _ => {}
    }
    S_OK
}
unsafe extern "win64" fn register_system_button_callback(_: usize, device: usize, filter: u32, context: usize, func: usize, out: *mut u64) -> u32 {
    hr(registered(Watch::SystemButton { device, filter }, context, func, out))
}
// Keyboard layouts never change while running, so this callback never fires.
unsafe extern "win64" fn register_keyboard_layout_callback(_: usize, _device: usize, context: usize, func: usize, out: *mut u64) -> u32 {
    hr(registered(Watch::KeyboardLayout, context, func, out))
}
extern "win64" fn stop_callback(_: usize, token: u64) {
    if let Some(c) = RUNTIME.callbacks.lock().unwrap().iter_mut().find(|c| c.token == token) {
        c.stopped = true;
    }
}
extern "win64" fn unregister_callback(_: usize, token: u64) -> bool {
    trace(|| format!("UnregisterCallback({token})"));
    RUNTIME.unregister(token)
}
unsafe extern "win64" fn create_dispatcher(_: usize, out: *mut usize) -> u32 {
    eprintln!("[upp] GameInput CreateDispatcher is not implemented; callbacks run on the input thread");
    if !out.is_null() { *out = 0; }
    E_NOTIMPL
}
unsafe extern "win64" fn find_device_from_id(_: usize, id: *const [u8; 32], out: *mut usize) -> u32 {
    if out.is_null() || id.is_null() { return E_POINTER; }
    let id = id.read_unaligned();
    match RUNTIME.devices.lock().unwrap().iter().find(|d| d.info.device_id == id) {
        Some(d) => {
            device::add_ref(d.ptr());
            *out = d.ptr();
            S_OK
        }
        None => {
            *out = 0;
            DEVICE_NOT_FOUND
        }
    }
}
unsafe extern "win64" fn find_device_from_platform_string(_: usize, _value: *const u16, out: *mut usize) -> u32 {
    if !out.is_null() { *out = 0; }
    DEVICE_NOT_FOUND
}
extern "win64" fn set_focus_policy(_: usize, policy: u32) {
    trace(|| format!("SetFocusPolicy({policy:#x})"));
    RUNTIME.focus_policy.store(policy, Ordering::Relaxed);
}

static SEEN: AtomicUsize = AtomicUsize::new(0);
fn unknown(slot: usize, a: usize, b: usize, c: usize) -> u32 {
    if slot < 64 && SEEN.fetch_or(1 << slot, Ordering::Relaxed) & (1 << slot) == 0 {
        eprintln!("[upp] IGameInput v0 slot {slot}({a:#x}, {b:#x}, {c:#x}) not implemented");
    }
    E_NOTIMPL
}
macro_rules! slots {
    ($($n:literal)*) => {
        static LEGACY_SLOTS: LazyLock<Vec<usize>> = LazyLock::new(|| vec![$({
            extern "win64" fn f(_: usize, a: usize, b: usize, c: usize) -> u32 { unknown($n, a, b, c) }
            f as *const () as usize
        }),*]);
    };
}
slots!(0 1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 16 17 18 19 20 21 22 23);

#[cfg(test)]
mod tests {
    use super::*;

    static SEEN_DEVICES: Mutex<Vec<(u64, usize, usize, u32, u32)>> = Mutex::new(Vec::new());
    extern "win64" fn on_device(token: u64, ctx: usize, device: usize, _ts: u64, cur: u32, prev: u32) {
        SEEN_DEVICES.lock().unwrap().push((token, ctx, device, cur, prev));
        // Unregistering from inside the callback must not wait for itself.
        if ctx == 2 {
            assert!(unregister_callback(root(), token));
        }
    }
    static READINGS: AtomicU32 = AtomicU32::new(0);
    extern "win64" fn on_reading(_token: u64, _ctx: usize, reading: usize) {
        assert_ne!(reading, 0);
        READINGS.fetch_add(1, Ordering::Relaxed);
    }

    #[test]
    fn initialize_query_enumerate_and_read() {
        unsafe {
            let mut legacy_obj = 0usize;
            assert_eq!(initialize(&IID_GAMEINPUT_V0, &mut legacy_obj), S_OK);
            assert_eq!(legacy_obj, legacy());
            let mut gi = 0usize;
            assert_eq!(query(legacy_obj, &IID_GAMEINPUT, &mut gi), S_OK);
            assert_eq!(gi, root());
            let mut none = 1usize;
            assert_eq!(query(gi, &IID_GAMEINPUT_V1, &mut none), E_NOINTERFACE);
            assert_eq!(none, 0);
            assert_eq!(initialize(&IID_GAMEINPUT_V1, &mut none), E_NOINTERFACE);

            // Blocking enumeration reports the mouse (Minecraft asks for gamepads and mice).
            let mut token = 0u64;
            let f = on_device as *const () as usize;
            assert_eq!(register_device_callback(gi, 0, KIND_GAMEPAD | KIND_MOUSE, STATUS_CONNECTED, BLOCKING_ENUMERATION, 1, f, &mut token), S_OK);
            assert_ne!(token, 0);
            let seen: Vec<_> = SEEN_DEVICES.lock().unwrap().iter().filter(|s| s.0 == token).copied().collect();
            assert_eq!(seen, [(token, 1, RUNTIME.mouse.ptr(), STATUS_CONNECTED, 0)]);
            assert!(unregister_callback(gi, token));
            assert!(!unregister_callback(gi, token));

            // A callback may unregister itself.
            let mut self_token = 0u64;
            assert_eq!(register_device_callback(gi, 0, KIND_KEYBOARD, STATUS_CONNECTED, BLOCKING_ENUMERATION, 2, f, &mut self_token), S_OK);
            assert!(SEEN_DEVICES.lock().unwrap().iter().any(|s| s.0 == self_token && s.2 == RUNTIME.keyboard.ptr()));
            assert!(!unregister_callback(gi, self_token));

            // Current keyboard reading and FindDeviceFromId.
            let mut r = 0usize;
            assert_eq!(get_current_reading(gi, KIND_KEYBOARD, 0, &mut r), S_OK);
            let reading = Reading::from_ptr(r).unwrap();
            assert_eq!(reading.kind, KIND_KEYBOARD);
            assert!(std::ptr::eq(reading.device, RUNTIME.keyboard));
            let mut next = 1usize;
            assert_eq!(get_next_reading(gi, r, KIND_KEYBOARD, 0, &mut next), READING_NOT_FOUND);
            assert_eq!(next, 0);
            let mut dev = 0usize;
            assert_eq!(find_device_from_id(gi, &RUNTIME.mouse.info.device_id, &mut dev), S_OK);
            assert_eq!(dev, RUNTIME.mouse.ptr());
            assert_eq!(find_device_from_id(gi, &[0u8; 32], &mut dev), DEVICE_NOT_FOUND);
            assert_eq!(get_current_reading(gi, KIND_GAMEPAD, 0, &mut dev), READING_NOT_FOUND);

            // Reading callbacks run for new readings; stopped ones do not.
            let mut rt = 0u64;
            let f = on_reading as *const () as usize;
            assert_eq!(register_reading_callback(gi, RUNTIME.mouse.ptr(), KIND_MOUSE, 0, f, &mut rt), S_OK);
            let moved = MouseState { position_x: 3, positions: MOUSE_RELATIVE_POSITION, ..Default::default() };
            let note = RUNTIME.hub.lock().unwrap().push(RUNTIME.mouse, now_us(), Payload::Mouse(moved)).unwrap();
            RUNTIME.dispatch(vec![Note::Reading(note)]);
            assert_eq!(READINGS.load(Ordering::Relaxed), 1);
            stop_callback(gi, rt);
            let note = RUNTIME.hub.lock().unwrap().push(RUNTIME.mouse, now_us(), Payload::Mouse(MouseState { position_x: 4, ..moved })).unwrap();
            RUNTIME.dispatch(vec![Note::Reading(note)]);
            assert_eq!(READINGS.load(Ordering::Relaxed), 1);
            assert!(unregister_callback(gi, rt));
            let (mut cur, mut prev) = (0usize, 0usize);
            assert_eq!(get_current_reading(gi, KIND_MOUSE, 0, &mut cur), S_OK);
            assert_eq!(get_previous_reading(gi, cur, KIND_MOUSE, 0, &mut prev), S_OK);
            assert_eq!(Reading::from_ptr(prev).unwrap().payload, Payload::Mouse(moved));
            release(gi);
            release(legacy_obj);
        }
    }
}

