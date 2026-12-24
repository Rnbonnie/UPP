//! Keyboard and mouse readings from the focused UPP window (user32 input state).
//! Wayland delivers input only to the window under focus, so nothing leaks from other apps.
use super::abi::*;
use crate::user32::input;

/// GameInput scan code (0xE0xx for extended keys) of a virtual key, using the position map
/// user32 builds messages with.
/// Keypad navigation keys (Num Lock off) only fill gaps, so arrows keep their E0 codes.
fn scan_code(vk: u8) -> u32 {
    static TABLE: std::sync::LazyLock<[u32; 256]> = std::sync::LazyLock::new(|| {
        let mut t = [0u32; 256];
        for numlock in [true, false] {
            for code in 1..=255u32 {
                if let Some((vk, s)) = input::translate(code, numlock) {
                    if t[vk as usize] == 0 && s != 0 {
                        t[vk as usize] = if s & 0x100 != 0 { 0xe000 | (s as u32 & 0xff) } else { s as u32 };
                    }
                }
            }
        }
        t
    });
    TABLE[vk as usize]
}

/// Character an unshifted key produces on a US layout; 0 when there is none.
fn code_point(vk: u8) -> u32 {
    match vk {
        b'A'..=b'Z' => (vk + 32) as u32,
        b'0'..=b'9' | b' ' => vk as u32,
        0x0d => '\r' as u32,
        0x09 => '\t' as u32,
        0x08 => 8,
        0x1b => 0x1b,
        0x60..=0x69 => (b'0' + vk - 0x60) as u32,
        0xba => ';' as u32,
        0xbb => '=' as u32,
        0xbc => ',' as u32,
        0xbd => '-' as u32,
        0xbe => '.' as u32,
        0xbf => '/' as u32,
        0xc0 => '`' as u32,
        0xdb => '[' as u32,
        0xdc => '\\' as u32,
        0xdd => ']' as u32,
        0xde => '\'' as u32,
        _ => 0,
    }
}

/// Mouse buttons and the generic Shift/Ctrl/Alt keys are not keyboard keys here.
fn is_key(vk: u8) -> bool { !matches!(vk, 0 | 1 | 2 | 4 | 5 | 6 | 0x10 | 0x11 | 0x12) }

pub fn keys_from(state: &[u8; 256]) -> Vec<KeyState> {
    (0..=255u8)
        .filter(|&vk| state[vk as usize] & 0x80 != 0 && is_key(vk))
        .map(|vk| KeyState { scan_code: scan_code(vk), code_point: code_point(vk), virtual_key: vk, is_dead_key: false })
        .collect()
}

pub fn keys() -> Vec<KeyState> { keys_from(&input::keyboard_state()) }

pub fn mouse() -> MouseState {
    let mut buttons = 0;
    for (vk, bit) in [(1u8, MOUSE_LEFT), (2, MOUSE_RIGHT), (4, MOUSE_MIDDLE), (5, MOUSE_BUTTON4), (6, MOUSE_BUTTON5)] {
        if input::key_state(vk) & 0x80 != 0 {
            buttons |= bit;
        }
    }
    let [x, y, wheel_x, wheel_y] = input::mouse_totals();
    // On PC the absolute position is the cursor in screen coordinates; titles map it
    // into their window with ScreenToClient (Minecraft does every frame). A console
    // mouse reports relative motion only, and without the absolute position the
    // title's UI cursor never follows the pointer.
    let (hwnd, _, _) = input::cursor();
    let (abs_x, abs_y) = crate::user32::cursor_screen();
    MouseState {
        buttons,
        positions: MOUSE_RELATIVE_POSITION | if hwnd != 0 { MOUSE_ABSOLUTE_POSITION } else { 0 },
        position_x: x,
        position_y: y,
        absolute_x: abs_x as i64,
        absolute_y: abs_y as i64,
        wheel_x,
        wheel_y,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pressed_keys_carry_scan_codes() {
        let mut state = [0u8; 256];
        for vk in [b'W', 0xa0, 0x26, 0x10, 0x01, 0x14] {
            state[vk as usize] = 0x80;
        }
        state[0x90] = 1; // toggled only
        let keys = keys_from(&state);
        let vks: Vec<u8> = keys.iter().map(|k| k.virtual_key).collect();
        assert_eq!(vks, [0x14, 0x26, b'W', 0xa0]);
        assert_eq!(keys[2], KeyState { scan_code: 0x11, code_point: 'w' as u32, virtual_key: b'W', is_dead_key: false });
        assert_eq!(keys[1].scan_code, 0xe048); // Up arrow is extended
        assert_eq!(keys[3].scan_code, 0x2a);
    }
}
