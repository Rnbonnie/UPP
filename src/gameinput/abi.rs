//! GameInput API v2 types (GameInput.h, namespace GameInput::v2, x64 layout).
//! Field order and sizes follow the public header; tests pin every offset the title reads.
#![allow(dead_code)]

/// IGameInput v0. The import library asks for it and queries the versioned interface.
pub const IID_GAMEINPUT_V0: Guid = Guid::new(0x11be2a7e, 0x4254, 0x445a, [0x9c, 0x09, 0xff, 0xc4, 0x0f, 0x00, 0x69, 0x18]);
pub const IID_GAMEINPUT_V1: Guid = Guid::new(0x40ffb7e4, 0x6150, 0x407a, [0xb4, 0x39, 0x13, 0x2b, 0xad, 0xc0, 0x8d, 0x2d]);
pub const IID_GAMEINPUT: Guid = Guid::new(0xbbaa66d2, 0x837a, 0x40f7, [0xa3, 0x03, 0x91, 0x7d, 0x50, 0x09, 0x55, 0xf4]);
pub const IID_READING: Guid = Guid::new(0x65f06483, 0xdb76, 0x40b7, [0xb7, 0x45, 0xf5, 0x91, 0xfa, 0xe5, 0x5f, 0xc9]);
pub const IID_DEVICE: Guid = Guid::new(0x39a0c9f2, 0xf055, 0x4089, [0x96, 0xe7, 0x25, 0xb2, 0x75, 0x6d, 0x30, 0x77]);
pub const IID_UNKNOWN: Guid = Guid::new(0, 0, 0, [0xc0, 0, 0, 0, 0, 0, 0, 0x46]);

pub const S_OK: u32 = 0;
pub const E_NOTIMPL: u32 = 0x8000_4001;
pub const E_NOINTERFACE: u32 = 0x8000_4002;
pub const E_POINTER: u32 = 0x8000_4003;
pub const E_INVALIDARG: u32 = 0x8007_0057;
pub const DEVICE_NOT_FOUND: u32 = 0x838a_0002;
pub const READING_NOT_FOUND: u32 = 0x838a_0003;
pub const REFERENCE_READING_TOO_OLD: u32 = 0x838a_0004;
pub const FEEDBACK_NOT_SUPPORTED: u32 = 0x838a_0007;
pub const HAPTIC_INFO_NOT_FOUND: u32 = 0x838a_000a;

// GameInputKind
pub const KIND_CONTROLLER_AXIS: u32 = 0x2;
pub const KIND_CONTROLLER_BUTTON: u32 = 0x4;
pub const KIND_CONTROLLER_SWITCH: u32 = 0x8;
pub const KIND_CONTROLLER: u32 = 0xe;
pub const KIND_KEYBOARD: u32 = 0x10;
pub const KIND_MOUSE: u32 = 0x20;
pub const KIND_GAMEPAD: u32 = 0x4_0000;
pub const KIND_UI_NAVIGATION: u32 = 0x100_0000;
pub const PAD_KINDS: u32 = KIND_GAMEPAD | KIND_CONTROLLER | KIND_UI_NAVIGATION;

// GameInputEnumerationKind
pub const NO_ENUMERATION: u32 = 0;
pub const ASYNC_ENUMERATION: u32 = 1;
pub const BLOCKING_ENUMERATION: u32 = 2;

pub const STATUS_CONNECTED: u32 = 1;
pub const SYSTEM_BUTTON_GUIDE: u32 = 1;

// GameInputFocusPolicy
pub const ENABLE_BACKGROUND_INPUT: u32 = 0x40;

// GameInputGamepadButtons
pub const GP_MENU: u32 = 0x1;
pub const GP_VIEW: u32 = 0x2;
pub const GP_A: u32 = 0x4;
pub const GP_B: u32 = 0x8;
pub const GP_X: u32 = 0x10;
pub const GP_Y: u32 = 0x20;
pub const GP_UP: u32 = 0x40;
pub const GP_DOWN: u32 = 0x80;
pub const GP_LEFT: u32 = 0x100;
pub const GP_RIGHT: u32 = 0x200;
pub const GP_LB: u32 = 0x400;
pub const GP_RB: u32 = 0x800;
pub const GP_LS: u32 = 0x1000;
pub const GP_RS: u32 = 0x2000;
pub const GP_BUTTON_COUNT: usize = 14;

// GameInputMouseButtons / GameInputMousePositions
pub const MOUSE_LEFT: u32 = 0x1;
pub const MOUSE_RIGHT: u32 = 0x2;
pub const MOUSE_MIDDLE: u32 = 0x4;
pub const MOUSE_BUTTON4: u32 = 0x8;
pub const MOUSE_BUTTON5: u32 = 0x10;
pub const MOUSE_ABSOLUTE_POSITION: u32 = 0x1;
pub const MOUSE_RELATIVE_POSITION: u32 = 0x2;

// GameInputDeviceFamily
pub const FAMILY_XBOX_ONE: i32 = 1;
pub const FAMILY_HID: i32 = 3;

// GameInputRumbleMotors
pub const RUMBLE_LOW_FREQUENCY: u32 = 1;
pub const RUMBLE_HIGH_FREQUENCY: u32 = 2;

// GameInputSwitchKind / GameInputSwitchPosition
pub const SWITCH_8WAY: i32 = 2;

#[repr(C)]
#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub struct Guid {
    pub data1: u32,
    pub data2: u16,
    pub data3: u16,
    pub data4: [u8; 8],
}
impl Guid {
    pub const fn new(data1: u32, data2: u16, data3: u16, data4: [u8; 8]) -> Self { Guid { data1, data2, data3, data4 } }
    /// # Safety
    /// `p` is null or points at 16 readable bytes.
    pub unsafe fn read(p: *const Guid) -> Option<Guid> { (!p.is_null()).then(|| p.read_unaligned()) }
}
impl std::fmt::Display for Guid {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        let d = self.data4;
        write!(f, "{:08x}-{:04x}-{:04x}-{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
            self.data1, self.data2, self.data3, d[0], d[1], d[2], d[3], d[4], d[5], d[6], d[7])
    }
}

#[repr(C)]
#[derive(Clone, Copy, Default, PartialEq, Debug)]
pub struct GamepadState {
    pub buttons: u32,
    pub left_trigger: f32,
    pub right_trigger: f32,
    pub left_x: f32,
    pub left_y: f32,
    pub right_x: f32,
    pub right_y: f32,
}

#[repr(C)]
#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub struct KeyState {
    pub scan_code: u32,
    pub code_point: u32,
    pub virtual_key: u8,
    pub is_dead_key: bool,
}

#[repr(C)]
#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub struct MouseState {
    pub buttons: u32,
    pub positions: u32,
    pub position_x: i64,
    pub position_y: i64,
    pub absolute_x: i64,
    pub absolute_y: i64,
    pub wheel_x: i64,
    pub wheel_y: i64,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct Usage {
    pub page: u16,
    pub id: u16,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct Version {
    pub major: u16,
    pub minor: u16,
    pub build: u16,
    pub revision: u16,
}

#[repr(C)]
pub struct KeyboardInfo {
    pub kind: i32,
    pub layout: u32,
    pub key_count: u32,
    pub function_key_count: u32,
    pub max_simultaneous_keys: u32,
    pub platform_type: u32,
    pub platform_subtype: u32,
}

#[repr(C)]
pub struct MouseInfo {
    pub supported_buttons: u32,
    pub sample_rate: u32,
    pub has_wheel_x: bool,
    pub has_wheel_y: bool,
}

/// GameInputGamepadInfo: 14 GameInputLabel values from menu to right thumbstick.
#[repr(C)]
pub struct GamepadInfo {
    pub labels: [i32; 14],
}

/// GameInputUiNavigationInfo: 21 labels from menu to guide.
#[repr(C)]
pub struct UiNavigationInfo {
    pub labels: [i32; 21],
}

#[repr(C)]
pub struct ControllerInputInfo {
    pub mapped_input_kinds: u32,
    pub label: i32,
}

#[repr(C)]
pub struct ControllerSwitchInfo {
    pub mapped_input_kinds: u32,
    pub label: i32,
    pub kind: i32,
}

#[repr(C)]
pub struct DeviceInfo {
    pub vendor_id: u16,
    pub product_id: u16,
    pub revision_number: u16,
    pub usage: Usage,
    pub hardware_version: Version,
    pub firmware_version: Version,
    pub device_id: [u8; 32],
    pub device_root_id: [u8; 32],
    pub device_family: i32,
    pub supported_input: u32,
    pub supported_rumble_motors: u32,
    pub supported_system_buttons: u32,
    pub container_id: Guid,
    pub display_name: *const u8,
    pub pnp_path: *const u8,
    pub keyboard_info: *const KeyboardInfo,
    pub mouse_info: *const MouseInfo,
    pub sensors_info: *const u8,
    pub arcade_stick_info: *const u8,
    pub flight_stick_info: *const u8,
    pub gamepad_info: *const GamepadInfo,
    pub racing_wheel_info: *const u8,
    pub ui_navigation_info: *const UiNavigationInfo,
    pub controller_axis_count: u32,
    pub controller_axis_info: *const ControllerInputInfo,
    pub controller_button_count: u32,
    pub controller_button_info: *const ControllerInputInfo,
    pub controller_switch_count: u32,
    pub controller_switch_info: *const ControllerSwitchInfo,
    pub force_feedback_motor_count: u32,
    pub force_feedback_motor_info: *const u8,
}

#[repr(C)]
#[derive(Clone, Copy, Default, PartialEq, Debug)]
pub struct RumbleParams {
    pub low_frequency: f32,
    pub high_frequency: f32,
    pub left_trigger: f32,
    pub right_trigger: f32,
}

// GameInputUiNavigationButtons
pub const UI_MENU: u32 = 0x1;
pub const UI_VIEW: u32 = 0x2;
pub const UI_ACCEPT: u32 = 0x4;
pub const UI_CANCEL: u32 = 0x8;
pub const UI_UP: u32 = 0x10;
pub const UI_DOWN: u32 = 0x20;
pub const UI_LEFT: u32 = 0x40;
pub const UI_RIGHT: u32 = 0x80;
pub const UI_CONTEXT1: u32 = 0x100;
pub const UI_CONTEXT2: u32 = 0x200;
pub const UI_PAGE_LEFT: u32 = 0x4000;
pub const UI_PAGE_RIGHT: u32 = 0x8000;

/// UI navigation as a gamepad maps it: A accepts, B cancels, shoulders page.
pub fn ui_navigation(buttons: u32) -> u32 {
    const MAP: [(u32, u32); 12] = [
        (GP_MENU, UI_MENU), (GP_VIEW, UI_VIEW), (GP_A, UI_ACCEPT), (GP_B, UI_CANCEL),
        (GP_UP, UI_UP), (GP_DOWN, UI_DOWN), (GP_LEFT, UI_LEFT), (GP_RIGHT, UI_RIGHT),
        (GP_X, UI_CONTEXT1), (GP_Y, UI_CONTEXT2), (GP_LB, UI_PAGE_LEFT), (GP_RB, UI_PAGE_RIGHT),
    ];
    MAP.iter().filter(|(g, _)| buttons & g != 0).fold(0, |acc, (_, u)| acc | u)
}

/// GameInputSwitchPosition of the D-pad: center 0, then clockwise from up (1) to up-left (8).
pub fn dpad_switch(buttons: u32) -> i32 {
    let up = buttons & GP_UP != 0 && buttons & GP_DOWN == 0;
    let down = buttons & GP_DOWN != 0 && buttons & GP_UP == 0;
    let left = buttons & GP_LEFT != 0 && buttons & GP_RIGHT == 0;
    let right = buttons & GP_RIGHT != 0 && buttons & GP_LEFT == 0;
    match (up, right, down, left) {
        (true, false, _, false) => 1,
        (true, true, _, _) => 2,
        (false, true, false, _) => 3,
        (_, true, true, _) => 4,
        (_, false, true, false) => 5,
        (_, _, true, true) => 6,
        (false, _, false, true) => 7,
        (true, _, _, true) => 8,
        _ => 0,
    }
}

/// Raw controller axes in 0..1 with 0.5 centered: LX, LY, RX, RY, LT, RT (Y grows downward).
pub fn controller_axes(s: &GamepadState) -> [f32; 6] {
    let c = |v: f32| ((v + 1.0) / 2.0).clamp(0.0, 1.0);
    [c(s.left_x), c(-s.left_y), c(s.right_x), c(-s.right_y), s.left_trigger, s.right_trigger]
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::mem::{offset_of, size_of};

    #[test]
    fn struct_layouts_match_header() {
        assert_eq!(size_of::<GamepadState>(), 28);
        assert_eq!(size_of::<KeyState>(), 12);
        assert_eq!(offset_of!(KeyState, virtual_key), 8);
        assert_eq!(offset_of!(KeyState, is_dead_key), 9);
        assert_eq!(size_of::<MouseState>(), 56);
        assert_eq!(offset_of!(MouseState, position_x), 8);
        assert_eq!(offset_of!(MouseState, wheel_y), 48);
        assert_eq!(size_of::<KeyboardInfo>(), 28);
        assert_eq!(size_of::<MouseInfo>(), 12);
        assert_eq!(size_of::<GamepadInfo>(), 56);
        assert_eq!(size_of::<UiNavigationInfo>(), 84);
        assert_eq!(size_of::<ControllerSwitchInfo>(), 12);
        assert_eq!(size_of::<RumbleParams>(), 16);
        assert_eq!(offset_of!(DeviceInfo, revision_number), 4);
        assert_eq!(offset_of!(DeviceInfo, usage), 6);
        assert_eq!(offset_of!(DeviceInfo, hardware_version), 10);
        assert_eq!(offset_of!(DeviceInfo, firmware_version), 18);
        assert_eq!(offset_of!(DeviceInfo, device_id), 26);
        assert_eq!(offset_of!(DeviceInfo, device_root_id), 58);
        assert_eq!(offset_of!(DeviceInfo, device_family), 92);
        assert_eq!(offset_of!(DeviceInfo, supported_input), 96);
        assert_eq!(offset_of!(DeviceInfo, supported_system_buttons), 104);
        assert_eq!(offset_of!(DeviceInfo, container_id), 108);
        assert_eq!(offset_of!(DeviceInfo, display_name), 128);
        assert_eq!(offset_of!(DeviceInfo, pnp_path), 136);
        assert_eq!(offset_of!(DeviceInfo, keyboard_info), 144);
        assert_eq!(offset_of!(DeviceInfo, mouse_info), 152);
        assert_eq!(offset_of!(DeviceInfo, gamepad_info), 184);
        assert_eq!(offset_of!(DeviceInfo, ui_navigation_info), 200);
        assert_eq!(offset_of!(DeviceInfo, controller_axis_count), 208);
        assert_eq!(offset_of!(DeviceInfo, controller_axis_info), 216);
        assert_eq!(offset_of!(DeviceInfo, controller_switch_info), 248);
        assert_eq!(offset_of!(DeviceInfo, force_feedback_motor_info), 264);
        assert_eq!(size_of::<DeviceInfo>(), 272);
    }

    #[test]
    fn guid_text_and_derived_states() {
        assert_eq!(IID_GAMEINPUT.to_string(), "bbaa66d2-837a-40f7-a303-917d500955f4");
        assert_eq!(IID_UNKNOWN.to_string(), "00000000-0000-0000-c000-000000000046");
        assert_eq!(dpad_switch(GP_UP | GP_RIGHT), 2);
        assert_eq!(dpad_switch(GP_LEFT), 7);
        assert_eq!(dpad_switch(GP_UP | GP_DOWN), 0);
        assert_eq!(dpad_switch(GP_DOWN | GP_LEFT), 6);
        assert_eq!(ui_navigation(GP_A | GP_LB), UI_ACCEPT | UI_PAGE_LEFT);
        let s = GamepadState { left_y: 1.0, right_trigger: 0.25, ..Default::default() };
        assert_eq!(controller_axes(&s), [0.5, 0.0, 0.5, 0.5, 0.0, 0.25]);
    }
}
