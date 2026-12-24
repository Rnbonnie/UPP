//! Converts Wayland input into Win32 messages and tracks key and button state.
//! Virtual keys follow key positions, as Windows layouts do for letters and digits;
//! characters come from the active xkb layout.
use super::{backend as wl, queue, window};
use std::sync::{
    atomic::{AtomicI64, AtomicU8, AtomicUsize, Ordering},
    Mutex,
};

pub const WM_KEYDOWN: u32 = 0x100;
pub const WM_KEYUP: u32 = 0x101;
pub const WM_CHAR: u32 = 0x102;
pub const WM_SYSKEYDOWN: u32 = 0x104;
pub const WM_SYSKEYUP: u32 = 0x105;
pub const WM_SYSCHAR: u32 = 0x106;
const WM_MOUSEMOVE: u32 = 0x200;
const WM_MOUSEWHEEL: u32 = 0x20a;
const WM_MOUSEHWHEEL: u32 = 0x20e;
const WM_MOUSELEAVE: u32 = 0x2a3;

static KEYS: [AtomicU8; 256] = [const { AtomicU8::new(0) }; 256];
static CURSOR: Mutex<(usize, i32, i32)> = Mutex::new((0, 0, 0));
static LAST_CLICK: Mutex<(u32, u32, i32, i32)> = Mutex::new((0, 0, 0, 0));
pub static FOCUS: AtomicUsize = AtomicUsize::new(0);
pub static CAPTURE: AtomicUsize = AtomicUsize::new(0);
/// Pointer motion in pixels within one window and wheel in WHEEL_DELTA units, summed since start.
static MOTION: [AtomicI64; 4] = [const { AtomicI64::new(0) }; 4];

/// Accumulated (motion x, motion y, wheel x, wheel y) for raw-input style consumers.
pub fn mouse_totals() -> [i64; 4] { std::array::from_fn(|i| MOTION[i].load(Ordering::Relaxed)) }

/// GetKeyState bits: 0x80 down, 0x01 toggled.
pub fn key_state(vk: u8) -> u8 { KEYS[vk as usize].load(Ordering::Relaxed) }
pub fn keyboard_state() -> [u8; 256] { std::array::from_fn(|i| KEYS[i].load(Ordering::Relaxed)) }
fn set_down(vk: u8, down: bool) {
    let k = &KEYS[vk as usize];
    if down { k.fetch_or(0x80, Ordering::Relaxed); } else { k.fetch_and(!0x80, Ordering::Relaxed); }
}
fn set_toggle(vk: u8, on: bool) {
    let k = &KEYS[vk as usize];
    if on { k.fetch_or(1, Ordering::Relaxed); } else { k.fetch_and(!1, Ordering::Relaxed); }
}
/// Window that last saw the pointer, and its client coordinates.
pub fn cursor() -> (usize, i32, i32) { *CURSOR.lock().unwrap() }

const LETTERS: &[(u32, u8)] = &[
    (16, b'Q'), (17, b'W'), (18, b'E'), (19, b'R'), (20, b'T'), (21, b'Y'), (22, b'U'), (23, b'I'),
    (24, b'O'), (25, b'P'), (30, b'A'), (31, b'S'), (32, b'D'), (33, b'F'), (34, b'G'), (35, b'H'),
    (36, b'J'), (37, b'K'), (38, b'L'), (44, b'Z'), (45, b'X'), (46, b'C'), (47, b'V'), (48, b'B'),
    (49, b'N'), (50, b'M'),
];

/// (virtual key, set-1 scan code with 0x100 for E0-extended keys) for an evdev key code.
pub fn translate(code: u32, numlock: bool) -> Option<(u8, u16)> {
    if let Some(&(_, vk)) = LETTERS.iter().find(|(c, _)| *c == code) {
        return Some((vk, code as u16));
    }
    let keypad_nav = |vk_num: u8, vk_nav: u8| Some((if numlock { vk_num } else { vk_nav }, code as u16));
    let ext = |vk: u8, scan: u16| Some((vk, 0x100 | scan));
    match code {
        1 => Some((0x1b, 1)),
        2..=10 => Some((b'1' + (code - 2) as u8, code as u16)),
        11 => Some((b'0', 11)),
        12 => Some((0xbd, 12)), 13 => Some((0xbb, 13)), 14 => Some((0x08, 14)), 15 => Some((0x09, 15)),
        26 => Some((0xdb, 26)), 27 => Some((0xdd, 27)), 28 => Some((0x0d, 28)), 29 => Some((0xa2, 29)),
        39 => Some((0xba, 39)), 40 => Some((0xde, 40)), 41 => Some((0xc0, 41)), 42 => Some((0xa0, 42)),
        43 => Some((0xdc, 43)), 51 => Some((0xbc, 51)), 52 => Some((0xbe, 52)), 53 => Some((0xbf, 53)),
        54 => Some((0xa1, 54)), 55 => Some((0x6a, 55)), 56 => Some((0xa4, 56)), 57 => Some((0x20, 57)),
        58 => Some((0x14, 58)),
        59..=68 => Some((0x70 + (code - 59) as u8, code as u16)),
        69 => Some((0x90, 0x145)), 70 => Some((0x91, 70)),
        71 => keypad_nav(0x67, 0x24), 72 => keypad_nav(0x68, 0x26), 73 => keypad_nav(0x69, 0x21),
        74 => Some((0x6d, 74)),
        75 => keypad_nav(0x64, 0x25), 76 => keypad_nav(0x65, 0x0c), 77 => keypad_nav(0x66, 0x27),
        78 => Some((0x6b, 78)),
        79 => keypad_nav(0x61, 0x23), 80 => keypad_nav(0x62, 0x28), 81 => keypad_nav(0x63, 0x22),
        82 => keypad_nav(0x60, 0x2d), 83 => keypad_nav(0x6e, 0x2e),
        86 => Some((0xe2, 86)), 87 => Some((0x7a, 87)), 88 => Some((0x7b, 88)),
        96 => ext(0x0d, 0x1c), 97 => ext(0xa3, 0x1d), 98 => ext(0x6f, 0x35), 99 => ext(0x2c, 0x37),
        100 => ext(0xa5, 0x38), 102 => ext(0x24, 0x47), 103 => ext(0x26, 0x48), 104 => ext(0x21, 0x49),
        105 => ext(0x25, 0x4b), 106 => ext(0x27, 0x4d), 107 => ext(0x23, 0x4f), 108 => ext(0x28, 0x50),
        109 => ext(0x22, 0x51), 110 => ext(0x2d, 0x52), 111 => ext(0x2e, 0x53), 119 => Some((0x13, 0x45)),
        125 => ext(0x5b, 0x5b), 126 => ext(0x5c, 0x5c), 127 => ext(0x5d, 0x5d),
        183..=194 => Some((0x7c + (code - 183) as u8, 0)),
        _ => None,
    }
}

/// Messages carry the generic key for Shift, Ctrl and Alt; state tracks both sides.
fn generic(vk: u8) -> u8 {
    match vk { 0xa0 | 0xa1 => 0x10, 0xa2 | 0xa3 => 0x11, 0xa4 | 0xa5 => 0x12, v => v }
}
fn update_modifier(vk: u8, down: bool) {
    set_down(vk, down);
    if let Some(pair) = match vk { 0xa0 | 0xa1 => Some((0xa0, 0xa1)), 0xa2 | 0xa3 => Some((0xa2, 0xa3)), 0xa4 | 0xa5 => Some((0xa4, 0xa5)), _ => None } {
        let any = key_state(pair.0) & 0x80 != 0 || key_state(pair.1) & 0x80 != 0;
        set_down(generic(vk), any);
    }
}

pub fn mouse_keys() -> usize {
    let mut mk = 0;
    for (vk, bit) in [(1u8, 1usize), (2, 2), (0x10, 4), (0x11, 8), (4, 0x10), (5, 0x20), (6, 0x40)] {
        if key_state(vk) & 0x80 != 0 { mk |= bit; }
    }
    mk
}
fn point(x: i32, y: i32) -> isize { (((y as u16 as u32) << 16) | x as u16 as u32) as i32 as isize }

fn target(hwnd: usize) -> usize {
    match CAPTURE.load(Ordering::Relaxed) { 0 => hwnd, captured => captured }
}

/// Runs on the Wayland dispatch thread. It only updates state and posts messages.
pub extern "C" fn on_event(e: *const wl::Event) {
    let e = unsafe { &*e };
    let hwnd = e.window as usize;
    if std::env::var_os("UPP_TRACE_INPUT").is_some() && e.kind != wl::CONFIGURE {
        eprintln!("[upp-input] kind={} hwnd={hwnd:#x} a={} b={} c={} code={:#x} exists={}",
                  e.kind, e.a, e.b, e.c, e.code, window::exists(hwnd));
    }
    if !window::exists(hwnd) {
        return;
    }
    set_toggle(0x14, e.mods & wl::MOD_CAPS != 0);
    set_toggle(0x90, e.mods & wl::MOD_NUM != 0);
    match e.kind {
        wl::CONFIGURE => window::configured(hwnd, e.a, e.b, e.c),
        wl::CLOSE => { queue::post(hwnd, window::WM_CLOSE, 0, 0); }
        wl::FOCUS => focus(hwnd, e.a != 0),
        wl::MOTION => {
            let (last, x, y) = std::mem::replace(&mut *CURSOR.lock().unwrap(), (hwnd, e.a, e.b));
            if last == hwnd {
                MOTION[0].fetch_add((e.a - x) as i64, Ordering::Relaxed);
                MOTION[1].fetch_add((e.b - y) as i64, Ordering::Relaxed);
            }
            queue::post_coalesced(target(hwnd), WM_MOUSEMOVE, mouse_keys(), point(e.a, e.b));
        }
        wl::LEAVE => {
            if window::take_leave_tracking(hwnd) {
                queue::post(hwnd, WM_MOUSELEAVE, 0, 0);
            }
        }
        wl::BUTTON => button(hwnd, e.code, e.a != 0, e.b, e.c),
        wl::WHEEL => {
            MOTION[2].fetch_add(e.b as i64, Ordering::Relaxed);
            MOTION[3].fetch_add(e.a as i64, Ordering::Relaxed);
            let (_, x, y) = cursor();
            let (sx, sy) = window::client_to_screen(hwnd, x, y);
            for (delta, msg) in [(e.a, WM_MOUSEWHEEL), (e.b, WM_MOUSEHWHEEL)] {
                if delta != 0 {
                    queue::post(target(hwnd), msg, ((delta as u16 as usize) << 16) | mouse_keys(), point(sx, sy));
                }
            }
        }
        wl::KEY => key(hwnd, e),
        _ => {}
    }
}

fn focus(hwnd: usize, on: bool) {
    const WM_SETFOCUS: u32 = 7;
    const WM_KILLFOCUS: u32 = 8;
    const WM_ACTIVATE: u32 = 6;
    const WM_ACTIVATEAPP: u32 = 0x1c;
    if on {
        // A window shown headless-first may already hold focus.
        if FOCUS.swap(hwnd, Ordering::Relaxed) == hwnd { return; }
        queue::post(hwnd, WM_ACTIVATEAPP, 1, 0);
        queue::post(hwnd, WM_ACTIVATE, 1, 0);
        queue::post(hwnd, WM_SETFOCUS, 0, 0);
    } else {
        // Keys released while unfocused never reach us.
        for k in &KEYS { k.fetch_and(1, Ordering::Relaxed); }
        let _ = FOCUS.compare_exchange(hwnd, 0, Ordering::Relaxed, Ordering::Relaxed);
        queue::post(hwnd, WM_KILLFOCUS, 0, 0);
        queue::post(hwnd, WM_ACTIVATE, 0, 0);
        queue::post(hwnd, WM_ACTIVATEAPP, 0, 0);
    }
}

fn button(hwnd: usize, code: u32, down: bool, x: i32, y: i32) {
    // evdev BTN_LEFT.. BTN_EXTRA -> (vk, WM_xBUTTONDOWN, XBUTTON number)
    let (vk, base, xbutton) = match code {
        0x110 => (1u8, 0x201u32, 0usize),
        0x111 => (2, 0x204, 0),
        0x112 => (4, 0x207, 0),
        0x113 => (5, 0x20b, 1),
        0x114 => (6, 0x20b, 2),
        _ => return,
    };
    set_down(vk, down);
    let now = queue::tick();
    let mut msg = if down { base } else { base + 1 };
    if down && window::wants_double_clicks(hwnd) {
        let mut last = LAST_CLICK.lock().unwrap();
        let (time, prev, lx, ly) = *last;
        if prev == code && now.wrapping_sub(time) <= 500 && (x - lx).abs() <= 4 && (y - ly).abs() <= 4 {
            msg = base + 2;
            *last = (0, 0, 0, 0);
        } else {
            *last = (now, code, x, y);
        }
    }
    queue::post(target(hwnd), msg, (xbutton << 16) | mouse_keys(), point(x, y));
}

fn key(hwnd: usize, e: &wl::Event) {
    let down = e.a != 0;
    let repeat = e.b != 0;
    let Some((vk, scan)) = translate(e.code, e.mods & wl::MOD_NUM != 0) else { return };
    let was_down = key_state(vk) & 0x80 != 0;
    if repeat && !was_down { return; }
    update_modifier(vk, down);
    let alt = key_state(0x12) & 0x80 != 0;
    let ctrl = key_state(0x11) & 0x80 != 0;
    // Alt combinations (and F10) are system keys, unless Ctrl is held (AltGr).
    let system = (alt && !ctrl) || vk == 0x79 || (generic(vk) == 0x12 && !ctrl);
    let msg = match (down, system) {
        (true, false) => WM_KEYDOWN,
        (true, true) => WM_SYSKEYDOWN,
        (false, false) => WM_KEYUP,
        (false, true) => WM_SYSKEYUP,
    };
    let mut l = 1 | (((scan & 0xff) as usize) << 16) | (((scan >> 8) as usize & 1) << 24);
    if alt { l |= 1 << 29; }
    if was_down || !down { l |= 1 << 30; }
    if !down { l |= 1 << 31; }
    // TranslateMessage reads the character back from MSG.lPrivate.
    let text = if down { e.utf32 } else { 0 };
    let to = match FOCUS.load(Ordering::Relaxed) { 0 => hwnd, focused => focused };
    queue::post_key(to, msg, generic(vk) as usize, l as isize, text);
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn keys_follow_windows_codes() {
        assert_eq!(translate(30, true), Some((b'A', 30)));
        assert_eq!(translate(2, true), Some((b'1', 2)));
        assert_eq!(translate(103, true), Some((0x26, 0x148)));
        assert_eq!(translate(71, true), Some((0x67, 71)));
        assert_eq!(translate(71, false), Some((0x24, 71)));
        assert_eq!(generic(0xa3), 0x11);
        assert_eq!(point(-1, 2), 0x0002_ffff);
    }
}
