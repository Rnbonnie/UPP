//! Winsock event objects and WSAEventSelect over host sockets.
//! A SOCKET is the Linux descriptor (TuxCity's ws2). A host thread polls the
//! associated sockets and signals their events with Windows semantics:
//! FD_READ/FD_ACCEPT while data or connections are pending, FD_WRITE once after
//! WSAEventSelect and again after a send failed with WSAEWOULDBLOCK, FD_CLOSE once.
//! WSAEnumNetworkEvents reports and clears what was recorded.
use std::{
    collections::HashMap,
    sync::{LazyLock, Mutex, Once},
    time::Duration,
};
use tux_kernel::{kernel32, sync};

const FD_READ: i32 = 0x01;
const FD_WRITE: i32 = 0x02;
const FD_ACCEPT: i32 = 0x08;
const FD_CLOSE: i32 = 0x20;
const WSAEWOULDBLOCK: u32 = 10035;
const SOCKET_ERROR: i32 = -1;

struct Selection {
    event: usize,
    mask: i32,
    /// Recorded but not yet enumerated.
    pending: i32,
    /// FD_WRITE may be reported (initially and after WSAEWOULDBLOCK).
    write_armed: bool,
    closed_reported: bool,
}
static SELECTIONS: LazyLock<Mutex<HashMap<usize, Selection>>> = LazyLock::new(Default::default);
static POLLER: Once = Once::new();

fn poller() {
    loop {
        let fds: Vec<(usize, i32)> = SELECTIONS.lock().unwrap().iter().map(|(s, sel)| (*s, sel.mask)).collect();
        if fds.is_empty() {
            std::thread::sleep(Duration::from_millis(10));
            continue;
        }
        let mut polls: Vec<libc::pollfd> = fds.iter().map(|&(s, mask)| libc::pollfd {
            fd: s as i32,
            events: (if mask & (FD_READ | FD_ACCEPT | FD_CLOSE) != 0 { libc::POLLIN } else { 0 })
                | (if mask & FD_WRITE != 0 { libc::POLLOUT } else { 0 })
                | libc::POLLRDHUP,
            revents: 0,
        }).collect();
        unsafe { libc::poll(polls.as_mut_ptr(), polls.len() as libc::nfds_t, 10) };
        let mut signal = Vec::new();
        {
            let mut sel = SELECTIONS.lock().unwrap();
            for p in &polls {
                let Some(s) = sel.get_mut(&(p.fd as usize)) else { continue };
                let mut new = 0;
                let readable = p.revents & libc::POLLIN != 0;
                if readable && s.mask & FD_READ != 0 { new |= FD_READ; }
                if readable && s.mask & FD_ACCEPT != 0 { new |= FD_ACCEPT; }
                if p.revents & libc::POLLOUT != 0 && s.mask & FD_WRITE != 0 && s.write_armed {
                    new |= FD_WRITE;
                    s.write_armed = false;
                }
                if p.revents & (libc::POLLRDHUP | libc::POLLHUP) != 0 && s.mask & FD_CLOSE != 0 && !s.closed_reported {
                    new |= FD_CLOSE;
                    s.closed_reported = true;
                }
                // Signal only for news; a level condition already pending stays quiet.
                if new & !s.pending != 0 {
                    s.pending |= new;
                    signal.push(s.event);
                }
            }
        }
        for event in signal {
            sync::win_set_event(event);
        }
        // poll() returned at once for armed conditions already pending; avoid spinning.
        std::thread::sleep(Duration::from_millis(1));
    }
}

extern "win64" fn create() -> usize { sync::win_create_event_w(0, 1, 0, 0) }
extern "win64" fn close(event: usize) -> i32 { kernel32::win_close_handle(event) }
extern "win64" fn set(event: usize) -> i32 { sync::win_set_event(event) }
extern "win64" fn reset(event: usize) -> i32 { sync::win_reset_event(event) }
extern "win64" fn wait(count: u32, events: *const usize, all: i32, ms: u32, _alertable: i32) -> u32 {
    sync::win_wait_for_multiple_objects(count, events, all, ms)
}

extern "win64" fn event_select(socket: usize, event: usize, mask: i32) -> i32 {
    let mut sel = SELECTIONS.lock().unwrap();
    if event == 0 || mask == 0 {
        sel.remove(&socket);
        return 0;
    }
    // WSAEventSelect makes the socket non-blocking.
    unsafe {
        let fl = libc::fcntl(socket as i32, libc::F_GETFL);
        if fl < 0 {
            tux_abi::set_last_error(10038); // WSAENOTSOCK
            return SOCKET_ERROR;
        }
        libc::fcntl(socket as i32, libc::F_SETFL, fl | libc::O_NONBLOCK);
    }
    sel.insert(socket, Selection { event, mask, pending: 0, write_armed: true, closed_reported: false });
    drop(sel);
    POLLER.call_once(|| { std::thread::spawn(poller); });
    0
}

/// WSANETWORKEVENTS { long lNetworkEvents; int iErrorCode[10]; }
unsafe extern "win64" fn enum_events(socket: usize, event: usize, out: *mut i32) -> i32 {
    let pending = SELECTIONS.lock().unwrap().get_mut(&socket).map_or(0, |s| std::mem::take(&mut s.pending));
    if event != 0 {
        sync::win_reset_event(event);
    }
    if !out.is_null() {
        std::ptr::write_bytes(out, 0, 11);
        *out = pending;
    }
    0
}

/// Sends re-arm FD_WRITE when the socket buffer is full, as Windows does.
fn after_send(socket: usize, rc: i32) -> i32 {
    if rc == SOCKET_ERROR && tux_abi::get_last_error() == WSAEWOULDBLOCK {
        if let Some(s) = SELECTIONS.lock().unwrap().get_mut(&socket) {
            s.write_armed = true;
        }
    }
    rc
}
extern "win64" fn send(s: usize, buf: *const u8, len: i32, flags: i32) -> i32 {
    after_send(s, tux_kernel::ws2::win_send(s, buf, len, flags))
}
extern "win64" fn sendto(s: usize, buf: *const u8, len: i32, flags: i32, to: *const u8, tolen: i32) -> i32 {
    after_send(s, tux_kernel::ws2::win_sendto(s, buf, len, flags, to, tolen))
}
extern "win64" fn closesocket(s: usize) -> i32 {
    SELECTIONS.lock().unwrap().remove(&s);
    tux_kernel::ws2::win_closesocket(s)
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
        "send" | "#19" => send as _,
        "sendto" | "#20" => sendto as _,
        "closesocket" | "#3" => closesocket as _,
        _ => return None,
    };
    Some(f as usize)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn udp_socket_signals_write_once_and_read_on_data() {
        unsafe {
            let a = libc::socket(libc::AF_INET, libc::SOCK_DGRAM, 0);
            let b = libc::socket(libc::AF_INET, libc::SOCK_DGRAM, 0);
            let mut addr: libc::sockaddr_in = std::mem::zeroed();
            addr.sin_family = libc::AF_INET as u16;
            addr.sin_addr.s_addr = u32::from_be_bytes([127, 0, 0, 1]).to_be();
            assert_eq!(libc::bind(a, (&addr as *const libc::sockaddr_in).cast(), 16), 0);
            let mut len = 16u32;
            libc::getsockname(a, (&mut addr as *mut libc::sockaddr_in).cast(), &mut len);
            let ev = create();
            assert_eq!(event_select(a as usize, ev, FD_READ | FD_WRITE | FD_CLOSE), 0);
            let mut out = [0i32; 11];
            // FD_WRITE arrives once: a UDP socket is writable at once.
            assert_eq!(wait(1, &ev, 0, 2000, 0), 0);
            enum_events(a as usize, ev, out.as_mut_ptr());
            assert_eq!(out[0], FD_WRITE);
            assert_ne!(wait(1, &ev, 0, 100, 0), 0, "FD_WRITE is not repeated");
            // Data makes it readable.
            libc::sendto(b, b"hi".as_ptr().cast(), 2, 0, (&addr as *const libc::sockaddr_in).cast(), 16);
            assert_eq!(wait(1, &ev, 0, 2000, 0), 0);
            enum_events(a as usize, ev, out.as_mut_ptr());
            assert_eq!(out[0], FD_READ);
            let mut buf = [0u8; 4];
            assert_eq!(libc::recv(a, buf.as_mut_ptr().cast(), 4, 0), 2);
            assert_eq!(event_select(a as usize, 0, 0), 0);
            libc::close(a);
            libc::close(b);
            close(ev);
        }
    }
}
