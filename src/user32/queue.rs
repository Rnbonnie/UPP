//! Per-thread message queues. A window's messages go to the thread that created it.
//! Retrieval order follows Windows: sent messages, posted messages, WM_QUIT once the
//! queue is empty, WM_TIMER, then WM_PAINT for invalidated windows.
use super::window;
use std::{
    collections::{HashMap, VecDeque},
    sync::{Arc, Condvar, LazyLock, Mutex},
    time::Duration,
};

pub const WM_PAINT: u32 = 0xf;
pub const WM_QUIT: u32 = 0x12;
pub const WM_TIMER: u32 = 0x113;
const WM_MOUSEMOVE: u32 = 0x200;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Msg {
    pub hwnd: usize,
    pub msg: u32,
    pub w: usize,
    pub l: isize,
    pub time: u32,
    pub pt: (i32, i32),
    /// Character produced by a key press, consumed by TranslateMessage (MSG.lPrivate).
    pub private: u32,
}

struct Reply {
    value: Mutex<Option<isize>>,
    cv: Condvar,
}
struct Sent {
    hwnd: usize,
    msg: u32,
    w: usize,
    l: isize,
    reply: Arc<Reply>,
}
struct Timer {
    hwnd: usize,
    id: usize,
    period: u32,
    due: u32,
    proc_: usize,
}
#[derive(Default)]
struct State {
    posted: VecDeque<Msg>,
    sent: VecDeque<Sent>,
    quit: Option<i32>,
    timers: Vec<Timer>,
}
#[derive(Default)]
pub struct Queue {
    st: Mutex<State>,
    cv: Condvar,
}

static QUEUES: LazyLock<Mutex<HashMap<u32, Arc<Queue>>>> = LazyLock::new(Default::default);

pub fn current_tid() -> u32 { tux_kernel::threads::win_get_current_thread_id() }
pub fn queue_of(tid: u32) -> Arc<Queue> { QUEUES.lock().unwrap().entry(tid).or_default().clone() }

/// Milliseconds since boot, as GetTickCount reports.
pub fn tick() -> u32 {
    let mut ts = libc::timespec { tv_sec: 0, tv_nsec: 0 };
    unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut ts) };
    (ts.tv_sec as u64 * 1000 + ts.tv_nsec as u64 / 1_000_000) as u32
}

fn make(hwnd: usize, msg: u32, w: usize, l: isize, private: u32) -> Msg {
    Msg { hwnd, msg, w, l, time: tick(), pt: window::cursor_screen(), private }
}

fn push(tid: u32, m: Msg, front: bool, coalesce: bool) {
    let q = queue_of(tid);
    let mut st = q.st.lock().unwrap();
    if coalesce {
        if let Some(last) = st.posted.back_mut().filter(|p| p.hwnd == m.hwnd && p.msg == m.msg) {
            *last = m;
            return;
        }
    }
    if front { st.posted.push_front(m) } else { st.posted.push_back(m) }
    q.cv.notify_all();
}
fn owner(hwnd: usize) -> Option<u32> {
    if hwnd == 0 { Some(current_tid()) } else { window::owner(hwnd) }
}

pub fn post(hwnd: usize, msg: u32, w: usize, l: isize) -> bool {
    let Some(tid) = owner(hwnd) else { return false };
    push(tid, make(hwnd, msg, w, l, 0), false, false);
    true
}
/// Pointer motion replaces an unretrieved WM_MOUSEMOVE, as on Windows.
pub fn post_coalesced(hwnd: usize, msg: u32, w: usize, l: isize) {
    if let Some(tid) = owner(hwnd) {
        push(tid, make(hwnd, msg, w, l, 0), false, msg == WM_MOUSEMOVE);
    }
}
pub fn post_key(hwnd: usize, msg: u32, w: usize, l: isize, text: u32) {
    if let Some(tid) = owner(hwnd) {
        push(tid, make(hwnd, msg, w, l, text), false, false);
    }
}
/// TranslateMessage output is retrieved before anything already queued.
pub fn post_front(hwnd: usize, msg: u32, w: usize, l: isize) {
    if let Some(tid) = owner(hwnd) {
        push(tid, make(hwnd, msg, w, l, 0), true, false);
    }
}
pub fn post_thread(tid: u32, msg: u32, w: usize, l: isize) -> bool {
    push(tid, make(0, msg, w, l, 0), false, false);
    true
}
pub fn post_quit(code: i32) {
    let q = queue_of(current_tid());
    q.st.lock().unwrap().quit = Some(code);
    q.cv.notify_all();
}
/// Wakes a thread so it re-checks paint flags.
pub fn wake(tid: u32) { queue_of(tid).cv.notify_all(); }

/// Drops queued messages and timers of a destroyed window.
pub fn purge(tid: u32, hwnd: usize) {
    let q = queue_of(tid);
    let mut st = q.st.lock().unwrap();
    st.posted.retain(|m| m.hwnd != hwnd);
    st.timers.retain(|t| t.hwnd != hwnd);
}

pub fn send(hwnd: usize, msg: u32, w: usize, l: isize) -> isize {
    let Some(tid) = window::owner(hwnd) else {
        tux_abi::set_last_error(1400);
        return 0;
    };
    let me = current_tid();
    if tid == me {
        return window::call(hwnd, msg, w, l);
    }
    let reply = Arc::new(Reply { value: Mutex::new(None), cv: Condvar::new() });
    {
        let q = queue_of(tid);
        q.st.lock().unwrap().sent.push_back(Sent { hwnd, msg, w, l, reply: reply.clone() });
        q.cv.notify_all();
    }
    let mine = queue_of(me);
    loop {
        // Serve messages sent to this thread meanwhile, so two threads never deadlock.
        process_sent(&mine);
        let value = reply.value.lock().unwrap();
        if let Some(v) = *value { return v; }
        let (value, _) = reply.cv.wait_timeout(value, Duration::from_millis(5)).unwrap();
        if let Some(v) = *value { return v; }
    }
}

fn process_sent(q: &Queue) -> bool {
    let mut any = false;
    loop {
        let Some(s) = q.st.lock().unwrap().sent.pop_front() else { return any };
        any = true;
        let v = window::call(s.hwnd, s.msg, s.w, s.l);
        *s.reply.value.lock().unwrap() = Some(v);
        s.reply.cv.notify_all();
    }
}

fn hwnd_matches(filter: usize, hwnd: usize) -> bool {
    match filter as isize {
        0 => true,
        -1 => hwnd == 0,
        _ => hwnd == filter || window::is_child(filter, hwnd),
    }
}
fn range_matches(min: u32, max: u32, msg: u32) -> bool {
    (min == 0 && max == 0) || (min <= msg && msg <= max)
}

pub fn set_timer(hwnd: usize, id: usize, period: u32, proc_: usize) -> usize {
    let tid = if hwnd == 0 { current_tid() } else {
        let Some(tid) = window::owner(hwnd) else { tux_abi::set_last_error(1400); return 0 };
        tid
    };
    // Thread timers (hwnd 0) receive a fresh identifier.
    static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0x7000);
    let id = if hwnd == 0 { NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed) } else { id };
    let period = period.clamp(10, 0x7fff_ffff);
    let q = queue_of(tid);
    let mut st = q.st.lock().unwrap();
    st.timers.retain(|t| !(t.hwnd == hwnd && t.id == id));
    st.timers.push(Timer { hwnd, id, period, due: tick().wrapping_add(period), proc_ });
    q.cv.notify_all();
    id
}
pub fn kill_timer(hwnd: usize, id: usize) -> bool {
    let tid = if hwnd == 0 { current_tid() } else { window::owner(hwnd).unwrap_or(0) };
    let q = queue_of(tid);
    let mut st = q.st.lock().unwrap();
    let before = st.timers.len();
    st.timers.retain(|t| !(t.hwnd == hwnd && t.id == id));
    st.timers.len() != before
}

/// One retrieval attempt, or a blocking wait when `block` is set.
pub fn get(filter: usize, min: u32, max: u32, remove: bool, block: bool) -> Option<Msg> {
    let tid = current_tid();
    let q = queue_of(tid);
    loop {
        process_sent(&q);
        let now = tick();
        let mut wait = Duration::from_millis(250);
        {
            let mut st = q.st.lock().unwrap();
            if let Some(i) = st.posted.iter().position(|m| hwnd_matches(filter, m.hwnd) && range_matches(min, max, m.msg)) {
                return Some(if remove { st.posted.remove(i).unwrap() } else { st.posted[i] });
            }
            if let Some(code) = st.quit.filter(|_| range_matches(min, max, WM_QUIT)) {
                if remove { st.quit = None; }
                return Some(make(0, WM_QUIT, code as usize, 0, 0));
            }
            if range_matches(min, max, WM_TIMER) {
                for t in st.timers.iter_mut().filter(|t| hwnd_matches(filter, t.hwnd)) {
                    let left = t.due.wrapping_sub(now) as i32;
                    if left <= 0 {
                        if remove { t.due = now.wrapping_add(t.period); }
                        return Some(make(t.hwnd, WM_TIMER, t.id, t.proc_ as isize, 0));
                    }
                    wait = wait.min(Duration::from_millis(left as u64));
                }
            }
        }
        if range_matches(min, max, WM_PAINT) {
            if let Some(hwnd) = window::paint_pending(tid, |h| hwnd_matches(filter, h)) {
                return Some(make(hwnd, WM_PAINT, 0, 0, 0));
            }
        }
        if !block {
            return None;
        }
        let st = q.st.lock().unwrap();
        if st.posted.is_empty() && st.sent.is_empty() && st.quit.is_none() {
            let _ = q.cv.wait_timeout(st, wait).unwrap();
        }
    }
}

/// True when GetMessage would return without blocking.
pub fn has_input() -> bool {
    let tid = current_tid();
    let q = queue_of(tid);
    {
        let st = q.st.lock().unwrap();
        let now = tick();
        if !st.posted.is_empty() || !st.sent.is_empty() || st.quit.is_some()
            || st.timers.iter().any(|t| t.due.wrapping_sub(now) as i32 <= 0)
        {
            return true;
        }
    }
    window::paint_pending(tid, |_| true).is_some()
}

/// Blocks until a message arrives or `ms` elapses (WaitMessage, MsgWaitForMultipleObjects).
pub fn wait_input(ms: u32) {
    let q = queue_of(current_tid());
    process_sent(&q);
    let st = q.st.lock().unwrap();
    if st.posted.is_empty() && st.sent.is_empty() && st.quit.is_none() {
        let _ = q.cv.wait_timeout(st, Duration::from_millis(ms as u64)).unwrap();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn thread_messages_and_quit() {
        assert!(post(0, 0x400, 1, 2));
        assert!(post(0, 0x401, 3, 4));
        post_quit(9);
        // WM_QUIT waits behind posted messages; filters select by range.
        assert_eq!(get(0, 0x401, 0x401, true, false).map(|m| m.w), Some(3));
        assert_eq!(get(0, 0, 0, false, false).map(|m| m.msg), Some(0x400));
        assert_eq!(get(0, 0, 0, true, false).map(|m| m.msg), Some(0x400));
        assert_eq!(get(0, 0, 0, true, true).map(|m| (m.msg, m.w)), Some((WM_QUIT, 9)));
        assert_eq!(get(0, 0, 0, true, false), None);
    }
}
