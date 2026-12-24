//! IGameInputDevice (v2). Devices live for the whole process: a controller that is
//! unplugged keeps its object with a disconnected status and gets it back on reconnect,
//! so pointers the title holds never dangle.
use super::abi::*;
use super::evdev::Rumble;
use std::ffi::CString;
use std::sync::{
    atomic::{AtomicU32, Ordering},
    Mutex,
};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Style {
    Xbox,
    PlayStation,
    Generic,
}

/// What the evdev reader learned about a controller.
pub struct PadDesc {
    pub name: String,
    pub vendor: u16,
    pub product: u16,
    pub version: u16,
    /// Stable identity (USB/Bluetooth unique id or physical path, plus name).
    pub key: String,
    pub style: Style,
    pub rumble: bool,
    pub guide: bool,
}

#[repr(C)]
pub struct Device {
    vtbl: *const usize,
    pub info: DeviceInfo,
    pub status: AtomicU32,
    refs: AtomicU32,
    pub name: String,
    /// Identity used to match a reconnecting controller.
    pub key: String,
    pub rumble: Mutex<Option<Rumble>>,
    pub last_rumble: Mutex<RumbleParams>,
}
unsafe impl Send for Device {}
unsafe impl Sync for Device {}

impl Device {
    pub fn kinds(&self) -> u32 { self.info.supported_input }
    pub fn connected(&self) -> bool { self.status.load(Ordering::Acquire) & STATUS_CONNECTED != 0 }
    pub fn ptr(&'static self) -> usize { self as *const Device as usize }
    /// # Safety
    /// `p` is null or a pointer previously handed out by `ptr`.
    pub unsafe fn from_ptr(p: usize) -> Option<&'static Device> { (p != 0).then(|| &*(p as *const Device)) }
}

fn leak<T>(v: T) -> *const T { Box::leak(Box::new(v)) }
fn text(s: &str) -> *const u8 { CString::new(s.replace('\0', "")).unwrap().into_raw() as *const u8 }

/// 32-byte APP_LOCAL_DEVICE_ID derived from a stable key (four salted FNV-1a hashes).
pub fn device_id(key: &str) -> [u8; 32] {
    let mut out = [0u8; 32];
    for (salt, chunk) in out.chunks_mut(8).enumerate() {
        let mut h = 0xcbf2_9ce4_8422_2325u64 ^ (salt as u64).wrapping_mul(0x9e37_79b9_7f4a_7c15);
        for b in key.bytes() {
            h = (h ^ b as u64).wrapping_mul(0x100_0000_01b3);
        }
        chunk.copy_from_slice(&h.to_le_bytes());
    }
    out
}

fn base_info(key: &str, name: &str, pnp: &str, kinds: u32, usage: u16) -> DeviceInfo {
    let id = device_id(key);
    DeviceInfo {
        vendor_id: 0,
        product_id: 0,
        revision_number: 0,
        usage: Usage { page: 1, id: usage },
        hardware_version: Version::default(),
        firmware_version: Version::default(),
        device_id: id,
        device_root_id: id,
        device_family: FAMILY_HID,
        supported_input: kinds,
        supported_rumble_motors: 0,
        supported_system_buttons: 0,
        container_id: Guid::new(
            u32::from_le_bytes(id[..4].try_into().unwrap()),
            u16::from_le_bytes([id[4], id[5]]),
            u16::from_le_bytes([id[6], id[7]]),
            id[8..16].try_into().unwrap(),
        ),
        display_name: text(name),
        pnp_path: text(pnp),
        keyboard_info: std::ptr::null(),
        mouse_info: std::ptr::null(),
        sensors_info: std::ptr::null(),
        arcade_stick_info: std::ptr::null(),
        flight_stick_info: std::ptr::null(),
        gamepad_info: std::ptr::null(),
        racing_wheel_info: std::ptr::null(),
        ui_navigation_info: std::ptr::null(),
        controller_axis_count: 0,
        controller_axis_info: std::ptr::null(),
        controller_button_count: 0,
        controller_button_info: std::ptr::null(),
        controller_switch_count: 0,
        controller_switch_info: std::ptr::null(),
        force_feedback_motor_count: 0,
        force_feedback_motor_info: std::ptr::null(),
    }
}

fn make(info: DeviceInfo, name: &str, key: &str) -> &'static Device {
    Box::leak(Box::new(Device {
        vtbl: vtable(),
        info,
        status: AtomicU32::new(STATUS_CONNECTED),
        refs: AtomicU32::new(1),
        name: name.into(),
        key: key.into(),
        rumble: Mutex::new(None),
        last_rumble: Mutex::new(RumbleParams::default()),
    }))
}

/// The keyboard of the focused UPP window.
pub fn keyboard() -> &'static Device {
    let mut info = base_info("upp:keyboard", "Keyboard", r"\\?\UPP#KEYBOARD#0", KIND_KEYBOARD, 6);
    info.keyboard_info = leak(KeyboardInfo {
        kind: 0, // ANSI
        layout: 0x0409,
        key_count: 104,
        function_key_count: 12,
        max_simultaneous_keys: 16,
        platform_type: 4,
        platform_subtype: 0,
    });
    make(info, "Keyboard", "upp:keyboard")
}

/// The pointer over UPP windows.
pub fn mouse() -> &'static Device {
    let mut info = base_info("upp:mouse", "Mouse", r"\\?\UPP#MOUSE#0", KIND_MOUSE, 2);
    info.mouse_info = leak(MouseInfo {
        supported_buttons: MOUSE_LEFT | MOUSE_RIGHT | MOUSE_MIDDLE | MOUSE_BUTTON4 | MOUSE_BUTTON5,
        sample_rate: 250,
        has_wheel_x: true,
        has_wheel_y: true,
    });
    make(info, "Mouse", "upp:mouse")
}

// GameInputLabel values
const XBOX_LABELS: [i32; 14] = [4, 5, 7, 8, 9, 10, 11, 12, 13, 14, 15, 18, 17, 20];
// Options, Share, Cross, Circle, Square, Triangle, D-pad icons, L1, R1, L3, R3
const PLAYSTATION_LABELS: [i32; 14] = [103, 104, 78, 79, 80, 81, 83, 84, 85, 86, 112, 118, 114, 120];
const NONE: i32 = 0;

pub fn gamepad(d: &PadDesc) -> &'static Device {
    let pnp = format!(r"\\?\HID#VID_{:04X}&PID_{:04X}#{}", d.vendor, d.product, d.key);
    let mut info = base_info(&d.key, &d.name, &pnp, PAD_KINDS, 5);
    info.vendor_id = d.vendor;
    info.product_id = d.product;
    info.revision_number = d.version;
    info.device_family = if d.style == Style::Xbox && d.vendor == 0x045e { FAMILY_XBOX_ONE } else { FAMILY_HID };
    if d.rumble {
        info.supported_rumble_motors = RUMBLE_LOW_FREQUENCY | RUMBLE_HIGH_FREQUENCY;
    }
    if d.guide {
        info.supported_system_buttons = SYSTEM_BUTTON_GUIDE;
    }
    let labels = if d.style == Style::PlayStation { PLAYSTATION_LABELS } else { XBOX_LABELS };
    info.gamepad_info = leak(GamepadInfo { labels });
    let mut ui = [NONE; 21];
    // menu, view, accept, cancel, up, down, left, right, context 1-2, page left/right
    for (slot, label) in [(0, 0), (1, 1), (2, 2), (3, 3), (4, 6), (5, 7), (6, 8), (7, 9), (8, 4), (9, 5), (14, 10), (15, 11)] {
        ui[slot] = labels[label];
    }
    info.ui_navigation_info = leak(UiNavigationInfo { labels: ui });
    // Axes: LX, LY, RX, RY, LT, RT. Xbox labels for sticks do not exist; triggers do.
    let axes: Vec<ControllerInputInfo> = [NONE, NONE, NONE, NONE, 16, 19]
        .into_iter()
        .map(|label| ControllerInputInfo { mapped_input_kinds: KIND_GAMEPAD, label })
        .collect();
    info.controller_axis_count = axes.len() as u32;
    info.controller_axis_info = Box::leak(axes.into_boxed_slice()).as_ptr();
    // Buttons follow GameInputGamepadButtons bit order.
    let order = [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13];
    let buttons: Vec<ControllerInputInfo> = order
        .into_iter()
        .map(|i| ControllerInputInfo { mapped_input_kinds: KIND_GAMEPAD | KIND_UI_NAVIGATION, label: labels[i] })
        .collect();
    info.controller_button_count = buttons.len() as u32;
    info.controller_button_info = Box::leak(buttons.into_boxed_slice()).as_ptr();
    info.controller_switch_count = 1;
    info.controller_switch_info = leak(ControllerSwitchInfo { mapped_input_kinds: KIND_GAMEPAD, label: NONE, kind: SWITCH_8WAY });
    make(info, &d.name, &d.key)
}

/// Gamepad button bit order of `GetControllerButtonState`.
pub const BUTTON_ORDER: [u32; GP_BUTTON_COUNT] = [
    GP_MENU, GP_VIEW, GP_A, GP_B, GP_X, GP_Y, GP_UP, GP_DOWN, GP_LEFT, GP_RIGHT, GP_LB, GP_RB, GP_LS, GP_RS,
];

// --- COM ---------------------------------------------------------------------------

fn vtable() -> *const usize {
    static V: std::sync::LazyLock<[usize; 11]> = std::sync::LazyLock::new(|| {
        [
            query as *const () as usize,
            add_ref as *const () as usize,
            release as *const () as usize,
            get_device_info as *const () as usize,
            get_haptic_info as *const () as usize,
            get_device_status as *const () as usize,
            create_force_feedback_effect as *const () as usize,
            is_force_feedback_motor_powered_on as *const () as usize,
            set_force_feedback_motor_gain as *const () as usize,
            set_rumble_state as *const () as usize,
            direct_input_escape as *const () as usize,
        ]
    });
    V.as_ptr()
}

unsafe fn this(p: usize) -> &'static Device { &*(p as *const Device) }

unsafe extern "win64" fn query(this_: usize, iid: *const Guid, out: *mut usize) -> u32 {
    if out.is_null() { return E_POINTER; }
    match Guid::read(iid) {
        Some(g) if g == IID_UNKNOWN || g == IID_DEVICE => {
            add_ref(this_);
            *out = this_;
            S_OK
        }
        g => {
            super::trace(|| format!("IGameInputDevice QueryInterface({}) -> E_NOINTERFACE", g.unwrap_or_default()));
            *out = 0;
            E_NOINTERFACE
        }
    }
}
pub unsafe extern "win64" fn add_ref(p: usize) -> u32 { this(p).refs.fetch_add(1, Ordering::Relaxed) + 1 }
// Devices are never freed (see module docs); the count only mirrors the title's view.
unsafe extern "win64" fn release(p: usize) -> u32 {
    let refs = &this(p).refs;
    match refs.load(Ordering::Relaxed) {
        0 | 1 => 1,
        _ => refs.fetch_sub(1, Ordering::Relaxed) - 1,
    }
}
unsafe extern "win64" fn get_device_info(p: usize, out: *mut *const DeviceInfo) -> u32 {
    if out.is_null() { return E_POINTER; }
    *out = &this(p).info;
    S_OK
}
unsafe extern "win64" fn get_haptic_info(_: usize, _info: usize) -> u32 { HAPTIC_INFO_NOT_FOUND }
unsafe extern "win64" fn get_device_status(p: usize) -> u32 { this(p).status.load(Ordering::Acquire) }
unsafe extern "win64" fn create_force_feedback_effect(_: usize, _motor: u32, _params: usize, out: *mut usize) -> u32 {
    if !out.is_null() { *out = 0; }
    FEEDBACK_NOT_SUPPORTED
}
extern "win64" fn is_force_feedback_motor_powered_on(_: usize, _motor: u32) -> bool { false }
extern "win64" fn set_force_feedback_motor_gain(_: usize, _motor: u32, _gain: f32) {}
unsafe extern "win64" fn set_rumble_state(p: usize, params: *const RumbleParams) {
    let d = this(p);
    let params = if params.is_null() { RumbleParams::default() } else { params.read_unaligned() };
    {
        let mut last = d.last_rumble.lock().unwrap();
        if *last == params { return; }
        *last = params;
    }
    if let Some(r) = d.rumble.lock().unwrap().as_mut() {
        r.set(params.low_frequency, params.high_frequency);
    }
}
unsafe extern "win64" fn direct_input_escape(_: usize, _cmd: u32, _in: usize, _in_size: u32, _out: usize, _out_size: u32, written: *mut u32) -> u32 {
    if !written.is_null() { *written = 0; }
    E_NOTIMPL
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn device_info_describes_inputs() {
        let pad = gamepad(&PadDesc {
            name: "Wireless Controller".into(),
            vendor: 0x054c,
            product: 0x0ce6,
            version: 0x8111,
            key: "usb-test:pad".into(),
            style: Style::PlayStation,
            rumble: true,
            guide: true,
        });
        unsafe {
            let mut info: *const DeviceInfo = std::ptr::null();
            assert_eq!(get_device_info(pad.ptr(), &mut info), S_OK);
            let info = &*info;
            assert_eq!((info.vendor_id, info.product_id, info.usage.id), (0x054c, 0x0ce6, 5));
            assert_eq!(info.supported_input & KIND_GAMEPAD, KIND_GAMEPAD);
            assert_eq!(info.supported_rumble_motors, 3);
            assert_eq!((*info.gamepad_info).labels[2], 78);
            assert_eq!(info.controller_button_count, 14);
            assert_eq!(std::ffi::CStr::from_ptr(info.display_name as _).to_str(), Ok("Wireless Controller"));
            assert_eq!(get_device_status(pad.ptr()), STATUS_CONNECTED);
            let mut out = 0usize;
            assert_eq!(query(pad.ptr(), &IID_DEVICE, &mut out), S_OK);
            assert_eq!(out, pad.ptr());
            assert_eq!(query(pad.ptr(), &IID_READING, &mut out), E_NOINTERFACE);
            assert_eq!(out, 0);
        }
        assert_eq!(device_id("a"), device_id("a"));
        assert_ne!(device_id("a"), device_id("b"));
        let m = mouse();
        assert!(!m.info.mouse_info.is_null() && m.info.keyboard_info.is_null());
        assert_ne!(m.info.device_id, keyboard().info.device_id);
    }
}
