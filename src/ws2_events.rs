//! Winsock event objects (WSACreateEvent, WSAEventSelect, ...) on kernel events.
//! WSAEventSelect records nothing: sockets never signal their events, so callers that
//! poll with WSAWaitForMultipleEvents simply time out. Enough for titles that set up
//! networking during startup; real socket readiness still needs a ws2_32 backend.
use tux_kernel::{kernel32, sync};

extern "win64" fn create() -> usize { sync::win_create_event_w(0, 1, 0, 0) }
extern "win64" fn close(event: usize) -> i32 { kernel32::win_close_handle(event) }
extern "win64" fn set(event: usize) -> i32 { sync::win_set_event(event) }
extern "win64" fn reset(event: usize) -> i32 { sync::win_reset_event(event) }
extern "win64" fn wait(count: u32, events: *const usize, all: i32, ms: u32, _alertable: i32) -> u32 {
    sync::win_wait_for_multiple_objects(count, events, all, ms)
}
extern "win64" fn event_select(_socket: usize, _event: usize, _mask: i32) -> i32 { 0 }
/// WSANETWORKEVENTS { long lNetworkEvents; int iErrorCode[10]; }: nothing happened.
unsafe extern "win64" fn enum_events(_socket: usize, event: usize, out: *mut u8) -> i32 {
    if event != 0 {
        sync::win_reset_event(event);
    }
    if !out.is_null() {
        std::ptr::write_bytes(out, 0, 44);
    }
    0
}

pub fn lookup(dll: &str, name: &str) -> Option<usize> {
    if tux_kernel::registry::normalize_dll_name(dll) != "ws2_32.dll" {
        return None;
    }
    let f: *const () = match name {
        "WSACreateEvent" => create as _,
        "WSACloseEvent" => close as _,
        "WSASetEvent" => set as _,
        "WSAResetEvent" => reset as _,
        "WSAWaitForMultipleEvents" => wait as _,
        "WSAEventSelect" => event_select as _,
        "WSAEnumNetworkEvents" => enum_events as _,
        _ => return None,
    };
    Some(f as usize)
}
