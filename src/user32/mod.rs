//! USER32 windows and messages backed by Wayland (see window.rs, queue.rs, input.rs).
pub(crate) mod input;
mod queue;
mod backend;
mod window;
mod inject;

#[allow(unused_imports)] // API for graphics backends (Vulkan swapchains)
pub use window::{client_size, cursor_screen, native_window, release_native_window, NativeWindow};
use queue::Msg;
pub use queue::tick;
use std::sync::atomic::Ordering;
use tux_abi::set_last_error;

unsafe fn write_msg(out: *mut u8, m: &Msg) {
    (out as *mut usize).write_unaligned(m.hwnd);
    (out.add(8) as *mut u32).write_unaligned(m.msg);
    (out.add(16) as *mut usize).write_unaligned(m.w);
    (out.add(24) as *mut isize).write_unaligned(m.l);
    (out.add(32) as *mut u32).write_unaligned(m.time);
    (out.add(36) as *mut [i32; 2]).write_unaligned([m.pt.0, m.pt.1]);
    (out.add(44) as *mut u32).write_unaligned(m.private);
}

unsafe extern "win64" fn get_message(out: *mut u8, hwnd: usize, min: u32, max: u32) -> i32 {
    if out.is_null() { set_last_error(87); return -1; }
    if hwnd != 0 && hwnd as isize != -1 && !window::exists(hwnd) { set_last_error(1400); return -1; }
    let m = queue::get(hwnd, min, max, true, true).expect("blocking get returns a message");
    write_msg(out, &m);
    (m.msg != queue::WM_QUIT) as i32
}
unsafe extern "win64" fn peek_message(out: *mut u8, hwnd: usize, min: u32, max: u32, remove: u32) -> i32 {
    if out.is_null() { set_last_error(87); return 0; }
    match queue::get(hwnd, min, max, remove & 1 != 0, false) {
        Some(m) => { write_msg(out, &m); 1 }
        None => 0,
    }
}
unsafe extern "win64" fn dispatch_message(msg: *const u8) -> isize {
    if msg.is_null() { return 0; }
    let hwnd = (msg as *const usize).read_unaligned();
    let id = (msg.add(8) as *const u32).read_unaligned();
    let w = (msg.add(16) as *const usize).read_unaligned();
    let l = (msg.add(24) as *const isize).read_unaligned();
    if id == queue::WM_TIMER && l != 0 {
        // TIMERPROC(hwnd, WM_TIMER, id, time)
        return window::call_proc(l as usize, hwnd, id, w, queue::tick() as isize);
    }
    if hwnd == 0 { return 0; }
    window::call(hwnd, id, w, l)
}
/// Turns key presses into WM_CHAR using the character the keyboard layout produced.
unsafe extern "win64" fn translate_message(msg: *const u8) -> i32 {
    if msg.is_null() { return 0; }
    let hwnd = (msg as *const usize).read_unaligned();
    let id = (msg.add(8) as *const u32).read_unaligned();
    let l = (msg.add(24) as *const isize).read_unaligned();
    let text = (msg.add(44) as *const u32).read_unaligned();
    let char_msg = match id {
        input::WM_KEYDOWN => input::WM_CHAR,
        input::WM_SYSKEYDOWN => input::WM_SYSCHAR,
        input::WM_KEYUP | input::WM_SYSKEYUP => return 1,
        _ => return 0,
    };
    let Some(c) = char::from_u32(text).filter(|_| text != 0) else { return 1 };
    if window::is_unicode(hwnd) {
        let mut units = [0u16; 2];
        // Posted to the front in reverse so a surrogate pair arrives in order.
        for u in c.encode_utf16(&mut units).iter().rev() {
            queue::post_front(hwnd, char_msg, *u as usize, l);
        }
    } else {
        queue::post_front(hwnd, char_msg, if (c as u32) < 0x80 { c as usize } else { b'?' as usize }, l);
    }
    1
}
extern "win64" fn post_message(hwnd: usize, msg: u32, w: usize, l: isize) -> i32 {
    if queue::post(hwnd, msg, w, l) { 1 } else { set_last_error(1400); 0 }
}
extern "win64" fn post_thread_message(tid: u32, msg: u32, w: usize, l: isize) -> i32 { queue::post_thread(tid, msg, w, l) as i32 }
extern "win64" fn send_message(hwnd: usize, msg: u32, w: usize, l: isize) -> isize { queue::send(hwnd, msg, w, l) }
extern "win64" fn post_quit(code: i32) { queue::post_quit(code) }
extern "win64" fn wait_message() -> i32 {
    while !queue::has_input() { queue::wait_input(250); }
    1
}
extern "win64" fn message_time() -> i32 { queue::tick() as i32 }

/// Waits for kernel objects or for any message in the thread's queue.
unsafe extern "win64" fn msg_wait_ex(count: u32, handles: *const usize, ms: u32, _mask: u32, flags: u32) -> u32 {
    const WAIT_TIMEOUT: u32 = 0x102;
    let start = queue::tick();
    loop {
        if queue::has_input() { return count; }
        let left = if ms == u32::MAX { u32::MAX } else { ms.saturating_sub(queue::tick().wrapping_sub(start)) };
        let slice = left.min(5);
        if count > 0 {
            let r = tux_kernel::sync::win_wait_for_multiple_objects(count, handles, (flags & 1) as i32, slice);
            if r != WAIT_TIMEOUT { return r; }
        } else {
            queue::wait_input(slice);
        }
        if left == 0 || (ms != u32::MAX && queue::tick().wrapping_sub(start) >= ms) {
            return if queue::has_input() { count } else { WAIT_TIMEOUT };
        }
    }
}
unsafe extern "win64" fn msg_wait(count: u32, handles: *const usize, all: i32, ms: u32, mask: u32) -> u32 {
    msg_wait_ex(count, handles, ms, mask, (all != 0) as u32)
}

extern "win64" fn set_timer(hwnd: usize, id: usize, ms: u32, proc_: usize) -> usize { queue::set_timer(hwnd, id, ms, proc_) }
extern "win64" fn kill_timer(hwnd: usize, id: usize) -> i32 { queue::kill_timer(hwnd, id) as i32 }

// --- Focus, capture, cursor and keyboard ----------------------------------------
extern "win64" fn get_focus() -> usize { input::FOCUS.load(Ordering::Relaxed) }
extern "win64" fn set_focus(hwnd: usize) -> usize {
    if hwnd != 0 && !window::exists(hwnd) { set_last_error(1400); return 0; }
    let old = input::FOCUS.swap(hwnd, Ordering::Relaxed);
    if old != hwnd {
        if old != 0 && window::exists(old) { queue::send(old, 8, hwnd, 0); }
        if hwnd != 0 { queue::send(hwnd, 7, old, 0); }
    }
    old
}
extern "win64" fn set_foreground(hwnd: usize) -> i32 { window::exists(hwnd) as i32 }
extern "win64" fn get_capture() -> usize { input::CAPTURE.load(Ordering::Relaxed) }
extern "win64" fn set_capture(hwnd: usize) -> usize { input::CAPTURE.swap(hwnd, Ordering::Relaxed) }
extern "win64" fn release_capture() -> i32 { input::CAPTURE.store(0, Ordering::Relaxed); 1 }
unsafe extern "win64" fn track_mouse(tme: *const u8) -> i32 {
    if tme.is_null() { set_last_error(87); return 0; }
    let flags = (tme.add(4) as *const u32).read_unaligned();
    let hwnd = (tme.add(8) as *const usize).read_unaligned();
    if flags & 2 != 0 && flags & 0x8000_0000 == 0 { window::track_leave(hwnd); } // TME_LEAVE without TME_CANCEL
    1
}
unsafe extern "win64" fn cursor_pos(out: *mut [i32; 2]) -> i32 {
    if out.is_null() { set_last_error(87); return 0; }
    let (x, y) = window::cursor_screen();
    *out = [x, y];
    1
}
/// The display counter of ShowCursor: the pointer is hidden while it is negative.
extern "win64" fn show_cursor(show: i32) -> i32 {
    static COUNT: std::sync::atomic::AtomicI32 = std::sync::atomic::AtomicI32::new(0);
    let delta = if show != 0 { 1 } else { -1 };
    let count = COUNT.fetch_add(delta, Ordering::Relaxed) + delta;
    if (count >= 0) != (count - delta >= 0) {
        backend::show_cursor(count >= 0);
    }
    count
}
// Wayland clients cannot move the pointer.
extern "win64" fn set_cursor_pos(_x: i32, _y: i32) -> i32 { 1 }
extern "win64" fn key_state(vk: i32) -> i16 {
    let s = input::key_state(vk as u8);
    (((s & 0x80) as u16) << 8 | (s & 1) as u16) as i16
}
extern "win64" fn async_key_state(vk: i32) -> i16 { (((input::key_state(vk as u8) & 0x80) as u16) << 8) as i16 }
unsafe extern "win64" fn keyboard_state(out: *mut [u8; 256]) -> i32 {
    if out.is_null() { set_last_error(87); return 0; }
    *out = input::keyboard_state();
    1
}
/// MAPVK_VK_TO_VSC (0), VSC_TO_VK (1), VK_TO_CHAR (2), VSC_TO_VK_EX (3), VK_TO_VSC_EX (4).
extern "win64" fn map_virtual_key(code: u32, kind: u32) -> u32 {
    let scan_of = |vk: u32| (1..=255).find_map(|c| input::translate(c, true).filter(|(v, _)| *v as u32 == vk).map(|(_, s)| s as u32));
    let vk_of = |scan: u32| (1..=255).find_map(|c| input::translate(c, true).filter(|(_, s)| (*s as u32 & 0xff) == scan & 0xff).map(|(v, _)| v as u32));
    let collapse = |vk: u32| match vk { 0xa0 | 0xa1 => 0x10, 0xa2 | 0xa3 => 0x11, 0xa4 | 0xa5 => 0x12, v => v };
    match kind {
        0 => scan_of(match code { 0x10 => 0xa0, 0x11 => 0xa2, 0x12 => 0xa4, v => v }).map_or(0, |s| s & 0xff),
        4 => scan_of(match code { 0x10 => 0xa0, 0x11 => 0xa2, 0x12 => 0xa4, v => v }).map_or(0, |s| if s & 0x100 != 0 { 0xe000 | (s & 0xff) } else { s }),
        1 => vk_of(code).map_or(0, collapse),
        3 => vk_of(code).unwrap_or(0),
        2 => match code { 0x30..=0x39 | 0x41..=0x5a | 0x20 => code, 0x0d => 0x0d, 0x08 => 0x08, 0x09 => 0x09, _ => 0 },
        _ => 0,
    }
}

pub fn lookup(dll: &str, name: &str) -> Option<usize> {
    let dll = tux_kernel::registry::normalize_dll_name(dll);
    if dll == "gdi32.dll" {
        let f: *const () = match name {
            "StretchDIBits" => window::stretch_dibits as _,
            "SetDIBitsToDevice" => window::set_dibits_to_device as _,
            _ => return None,
        };
        return Some(f as usize);
    }
    if dll != "user32.dll" && !dll.starts_with("api-ms-win-ntuser-") && !dll.starts_with("api-ms-win-rtcore-ntuser-") {
        return None;
    }
    let f: *const () = match name {
        "RegisterClassExW" => window::register_ex_w as _,
        "RegisterClassExA" => window::register_ex_a as _,
        "RegisterClassW" => window::register_w as _,
        "RegisterClassA" => window::register_a as _,
        "UnregisterClassW" => window::unregister_w as _,
        "UnregisterClassA" => window::unregister_a as _,
        "GetClassInfoExW" => window::class_info_ex_w as _,
        "CreateWindowExW" => window::create_w as _,
        "CreateWindowExA" => window::create_a as _,
        "DestroyWindow" => window::destroy as _,
        "DefWindowProcW" => window::def_proc_w as _,
        "DefWindowProcA" => window::def_proc_a as _,
        "CallWindowProcW" | "CallWindowProcA" => window::call_proc as _,
        "ShowWindow" => window::show as _,
        "SetWindowPos" => window::set_pos as _,
        "MoveWindow" => window::move_window as _,
        "GetClientRect" => window::client_rect as _,
        "GetWindowRect" => window::window_rect as _,
        "ClientToScreen" => window::client_to_screen_api as _,
        "ScreenToClient" => window::screen_to_client_api as _,
        "GetWindowPlacement" => window::placement as _,
        "GetWindowThreadProcessId" => window::thread_process as _,
        "GetWindowLongPtrW" | "GetWindowLongPtrA" => window::get_long_ptr as _,
        "SetWindowLongPtrW" | "SetWindowLongPtrA" => window::set_long_ptr as _,
        "GetWindowLongW" | "GetWindowLongA" => window::get_long32 as _,
        "SetWindowLongW" | "SetWindowLongA" => window::set_long32 as _,
        "IsWindow" => window::is_window as _,
        "IsWindowVisible" => window::is_visible as _,
        "IsWindowEnabled" => window::is_enabled as _,
        "EnableWindow" => window::enable as _,
        "GetParent" => window::parent_of as _,
        "IsChild" => window::is_child_api as _,
        "IsZoomed" => window::is_zoomed as _,
        "IsIconic" => window::is_iconic as _,
        "GetWindowTextW" => window::get_text_w as _,
        "GetWindowTextLengthW" => window::get_text_length_w as _,
        "SetWindowTextW" => window::set_text_w as _,
        "SetWindowTextA" => window::set_text_a as _,
        "InvalidateRect" => window::invalidate as _,
        "ValidateRect" => window::validate as _,
        "UpdateWindow" => window::update as _,
        "GetDC" => window::get_dc as _,
        "ReleaseDC" => window::release_dc as _,
        "BeginPaint" => window::begin_paint as _,
        "EndPaint" => window::end_paint as _,
        "GetMessageW" | "GetMessageA" => get_message as _,
        "PeekMessageW" | "PeekMessageA" => peek_message as _,
        "DispatchMessageW" | "DispatchMessageA" => dispatch_message as _,
        "TranslateMessage" => translate_message as _,
        "PostMessageW" | "PostMessageA" => post_message as _,
        "PostThreadMessageW" | "PostThreadMessageA" => post_thread_message as _,
        "SendMessageW" | "SendMessageA" => send_message as _,
        "PostQuitMessage" => post_quit as _,
        "WaitMessage" => wait_message as _,
        "GetMessageTime" => message_time as _,
        "MsgWaitForMultipleObjects" => msg_wait as _,
        "MsgWaitForMultipleObjectsEx" => msg_wait_ex as _,
        "SetTimer" => set_timer as _,
        "KillTimer" => kill_timer as _,
        "GetFocus" => get_focus as _,
        "SetFocus" => set_focus as _,
        "GetActiveWindow" | "GetForegroundWindow" => get_focus as _,
        "SetActiveWindow" => set_focus as _,
        "SetForegroundWindow" => set_foreground as _,
        "GetCapture" => get_capture as _,
        "SetCapture" => set_capture as _,
        "ReleaseCapture" => release_capture as _,
        "TrackMouseEvent" => track_mouse as _,
        "GetCursorPos" => cursor_pos as _,
        "SetCursorPos" => set_cursor_pos as _,
        "ShowCursor" => show_cursor as _,
        "GetKeyState" => key_state as _,
        "GetAsyncKeyState" => async_key_state as _,
        "GetKeyboardState" => keyboard_state as _,
        "MapVirtualKeyW" | "MapVirtualKeyA" => map_virtual_key as _,
        _ => return None,
    };
    Some(f as usize)
}

#[cfg(test)]
mod tests {
    use super::*;

    unsafe fn next(filter: usize) -> [u8; 48] {
        let mut m = [0u8; 48];
        assert_eq!(peek_message(m.as_mut_ptr(), filter, 0, 0, 1), 1, "message expected");
        m
    }
    fn field<T: Copy>(m: &[u8; 48], at: usize) -> T { unsafe { (m.as_ptr().add(at) as *const T).read_unaligned() } }

    #[test]
    fn wayland_input_becomes_window_messages() {
        let name: Vec<u16> = "UppInputTest".encode_utf16().chain([0]).collect();
        let mut wc = [0u8; 80];
        wc[..4].copy_from_slice(&80u32.to_le_bytes());
        wc[8..16].copy_from_slice(&(window::def_proc_w as *const () as usize).to_le_bytes());
        wc[64..72].copy_from_slice(&(name.as_ptr() as usize).to_le_bytes());
        unsafe {
            assert_ne!(window::register_ex_w(wc.as_ptr()), 0);
            // WS_CHILD-free, invisible: no Wayland surface is created.
            let hwnd = window::create_w(0, name.as_ptr() as usize, 0, 0, 0, 0, 300, 200, 0, 0, 0, 0);
            assert_ne!(hwnd, 0);
            while peek_message([0u8; 48].as_mut_ptr(), hwnd, 0, 0, 1) == 1 {}
            let event = |kind, a, b, c, code, utf32| backend::Event { kind, window: hwnd as u64, a, b, c, code, utf32, mods: 0 };

            // Key "Ф" on the A key: VK 'A', scan 30, character U+0424 after TranslateMessage.
            input::on_event(&event(backend::KEY, 1, 0, 0, 30, 0x424));
            let m = next(hwnd);
            assert_eq!((field::<u32>(&m, 8), field::<usize>(&m, 16)), (input::WM_KEYDOWN, b'A' as usize));
            assert_eq!(field::<isize>(&m, 24), 1 | 30 << 16);
            assert_eq!(key_state(b'A' as i32) as u16 & 0x8000, 0x8000);
            assert_eq!(translate_message(m.as_ptr()), 1);
            let c = next(hwnd);
            assert_eq!((field::<u32>(&c, 8), field::<usize>(&c, 16)), (input::WM_CHAR, 0x424));
            input::on_event(&event(backend::KEY, 0, 0, 0, 30, 0));
            let up = next(hwnd);
            assert_eq!(field::<u32>(&up, 8), input::WM_KEYUP);
            assert_eq!(field::<isize>(&up, 24) as u32 >> 30, 3);

            // Left button at (12, 34) with double-click detection.
            input::on_event(&event(backend::MOTION, 12, 34, 0, 0, 0));
            assert_eq!(field::<u32>(&next(hwnd), 8), 0x200);
            for expected in [0x201u32, 0x202, 0x203] {
                input::on_event(&event(backend::BUTTON, (expected != 0x202) as i32, 12, 34, 0x110, 0));
                let b = next(hwnd);
                assert_eq!(field::<u32>(&b, 8), if expected == 0x203 { 0x201 } else { expected });
                assert_eq!(field::<isize>(&b, 24), 34 << 16 | 12);
            }
            input::on_event(&event(backend::WHEEL, -120, 0, 0, 0, 0));
            let w = next(hwnd);
            assert_eq!((field::<u32>(&w, 8), (field::<usize>(&w, 16) >> 16) as u16 as i16), (0x20a, -120));

            input::on_event(&event(backend::CONFIGURE, 400, 250, 0, 0, 0));
            let s = next(hwnd);
            assert_eq!((field::<u32>(&s, 8), field::<isize>(&s, 24)), (window::WM_SIZE, 250 << 16 | 400));
            let mut rect = [0i32; 4];
            window::client_rect(hwnd, &mut rect);
            assert_eq!(rect, [0, 0, 400, 250]);

            input::on_event(&event(backend::CLOSE, 0, 0, 0, 0, 0));
            let close = next(hwnd);
            assert_eq!(field::<u32>(&close, 8), window::WM_CLOSE);
            dispatch_message(close.as_ptr()); // DefWindowProc destroys the window
            assert_eq!(window::is_window(hwnd), 0);
        }
    }
}
