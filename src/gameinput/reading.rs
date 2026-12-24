//! IGameInputReading (v2) and the reading history behind Get{Current,Next,Previous}Reading.
//!
//! Every state change of a device becomes an immutable, reference-counted reading with a
//! global sequence number. The hub keeps the newest reading of every device (the "current"
//! state, however old) plus a bounded history for walking forward and backward.
use super::abi::*;
use super::device::{self, Device};
use std::collections::VecDeque;
use std::ptr::NonNull;
use std::sync::atomic::{AtomicU32, Ordering};

#[derive(Clone, PartialEq, Debug)]
pub enum Payload {
    Gamepad(GamepadState),
    Keys(Vec<KeyState>),
    Mouse(MouseState),
}

#[repr(C)]
pub struct Reading {
    vtbl: *const usize,
    refs: AtomicU32,
    pub seq: u64,
    pub kind: u32,
    pub timestamp: u64,
    pub device: &'static Device,
    pub payload: Payload,
}

/// Owned reference to a reading (AddRef on clone, Release on drop).
pub struct ReadingRef(NonNull<Reading>);
unsafe impl Send for ReadingRef {}
unsafe impl Sync for ReadingRef {}

impl ReadingRef {
    fn new(seq: u64, device: &'static Device, timestamp: u64, payload: Payload) -> Self {
        let kind = match payload {
            Payload::Gamepad(_) => PAD_KINDS,
            Payload::Keys(_) => KIND_KEYBOARD,
            Payload::Mouse(_) => KIND_MOUSE,
        };
        let r = Box::new(Reading { vtbl: vtable(), refs: AtomicU32::new(1), seq, kind, timestamp, device, payload });
        ReadingRef(NonNull::from(Box::leak(r)))
    }
    /// Hands one reference to the guest.
    pub fn into_raw(self) -> usize {
        let p = self.0.as_ptr() as usize;
        std::mem::forget(self);
        p
    }
    pub fn as_ptr(&self) -> usize { self.0.as_ptr() as usize }
}
impl std::ops::Deref for ReadingRef {
    type Target = Reading;
    fn deref(&self) -> &Reading { unsafe { self.0.as_ref() } }
}
impl Clone for ReadingRef {
    fn clone(&self) -> Self {
        self.refs.fetch_add(1, Ordering::Relaxed);
        ReadingRef(self.0)
    }
}
impl Drop for ReadingRef {
    fn drop(&mut self) { unsafe { release(self.0.as_ptr() as usize) }; }
}

impl Reading {
    /// Whether a reading passes a (kind, device) filter. Kind 0 or device null match anything.
    pub fn matches(&self, kind: u32, device: Option<&Device>) -> bool {
        (kind == 0 || self.kind & kind != 0) && device.is_none_or(|d| std::ptr::eq(d, self.device))
    }
    /// # Safety
    /// `p` is a reading pointer the guest received from this module.
    pub unsafe fn from_ptr<'a>(p: usize) -> Option<&'a Reading> { (p != 0).then(|| &*(p as *const Reading)) }
}

const HISTORY: usize = 1024;

#[derive(Default)]
pub struct Hub {
    seq: u64,
    history: VecDeque<ReadingRef>,
    latest: Vec<ReadingRef>,
}

impl Hub {
    /// Records a new state; returns the reading unless it equals the device's current one.
    pub fn push(&mut self, device: &'static Device, timestamp: u64, payload: Payload) -> Option<ReadingRef> {
        let slot = self.latest.iter().position(|r| std::ptr::eq(r.device, device));
        if slot.is_some_and(|i| self.latest[i].payload == payload) {
            return None;
        }
        self.seq += 1;
        let r = ReadingRef::new(self.seq, device, timestamp, payload);
        match slot {
            Some(i) => self.latest[i] = r.clone(),
            None => self.latest.push(r.clone()),
        }
        if self.history.len() == HISTORY {
            self.history.pop_front();
        }
        self.history.push_back(r.clone());
        Some(r)
    }

    pub fn current(&self, kind: u32, device: Option<&Device>) -> Result<ReadingRef, u32> {
        self.latest
            .iter()
            .filter(|r| r.device.connected() && r.matches(kind, device))
            .max_by_key(|r| r.seq)
            .cloned()
            .ok_or(READING_NOT_FOUND)
    }

    fn oldest(&self) -> u64 { self.history.front().map_or(self.seq + 1, |r| r.seq) }

    pub fn next(&self, reference: &Reading, kind: u32, device: Option<&Device>) -> Result<ReadingRef, u32> {
        // Sequence numbers are contiguous, so a gap before the oldest kept one means loss.
        if reference.seq + 1 < self.oldest() {
            return Err(REFERENCE_READING_TOO_OLD);
        }
        self.history
            .iter()
            .find(|r| r.seq > reference.seq && r.matches(kind, device))
            .cloned()
            .ok_or(READING_NOT_FOUND)
    }

    pub fn previous(&self, reference: &Reading, kind: u32, device: Option<&Device>) -> Result<ReadingRef, u32> {
        if reference.seq < self.oldest() {
            return Err(REFERENCE_READING_TOO_OLD);
        }
        self.history
            .iter()
            .rev()
            .find(|r| r.seq < reference.seq && r.matches(kind, device))
            .cloned()
            .ok_or(READING_NOT_FOUND)
    }
}

// --- COM ---------------------------------------------------------------------------

fn vtable() -> *const usize {
    static V: std::sync::LazyLock<[usize; 21]> = std::sync::LazyLock::new(|| {
        [
            query as *const () as usize,
            add_ref as *const () as usize,
            release as *const () as usize,
            get_input_kind as *const () as usize,
            get_timestamp as *const () as usize,
            get_device as *const () as usize,
            axis_count as *const () as usize,
            axis_state as *const () as usize,
            button_count as *const () as usize,
            button_state as *const () as usize,
            switch_count as *const () as usize,
            switch_state as *const () as usize,
            key_count as *const () as usize,
            key_state as *const () as usize,
            mouse_state as *const () as usize,
            no_state as *const () as usize, // GetSensorsState
            no_state as *const () as usize, // GetArcadeStickState
            no_state as *const () as usize, // GetFlightStickState
            gamepad_state as *const () as usize,
            no_state as *const () as usize, // GetRacingWheelState
            ui_navigation_state as *const () as usize,
        ]
    });
    V.as_ptr()
}

unsafe fn this<'a>(p: usize) -> &'a Reading { &*(p as *const Reading) }
fn pad(r: &Reading) -> Option<&GamepadState> {
    match &r.payload {
        Payload::Gamepad(s) => Some(s),
        _ => None,
    }
}

unsafe extern "win64" fn query(p: usize, iid: *const Guid, out: *mut usize) -> u32 {
    if out.is_null() { return E_POINTER; }
    match Guid::read(iid) {
        Some(g) if g == IID_UNKNOWN || g == IID_READING => {
            add_ref(p);
            *out = p;
            S_OK
        }
        _ => {
            *out = 0;
            E_NOINTERFACE
        }
    }
}
unsafe extern "win64" fn add_ref(p: usize) -> u32 { this(p).refs.fetch_add(1, Ordering::Relaxed) + 1 }
unsafe extern "win64" fn release(p: usize) -> u32 {
    let r = this(p);
    let mut cur = r.refs.load(Ordering::Acquire);
    loop {
        if cur == 0 {
            super::trace(|| format!("IGameInputReading {p:#x} released too often"));
            return 0;
        }
        match r.refs.compare_exchange_weak(cur, cur - 1, Ordering::AcqRel, Ordering::Acquire) {
            Ok(_) => break,
            Err(now) => cur = now,
        }
    }
    if cur == 1 {
        drop(Box::from_raw(p as *mut Reading));
    }
    cur - 1
}
unsafe extern "win64" fn get_input_kind(p: usize) -> u32 { this(p).kind }
unsafe extern "win64" fn get_timestamp(p: usize) -> u64 { this(p).timestamp }
unsafe extern "win64" fn get_device(p: usize, out: *mut usize) {
    if out.is_null() { return; }
    let d = this(p).device;
    device::add_ref(d.ptr());
    *out = d.ptr();
}
unsafe extern "win64" fn axis_count(p: usize) -> u32 { if pad(this(p)).is_some() { 6 } else { 0 } }
unsafe extern "win64" fn axis_state(p: usize, count: u32, out: *mut f32) -> u32 {
    let Some(s) = pad(this(p)) else { return 0 };
    let axes = controller_axes(s);
    let n = (count as usize).min(axes.len());
    if !out.is_null() { std::ptr::copy_nonoverlapping(axes.as_ptr(), out, n); }
    n as u32
}
unsafe extern "win64" fn button_count(p: usize) -> u32 { if pad(this(p)).is_some() { GP_BUTTON_COUNT as u32 } else { 0 } }
unsafe extern "win64" fn button_state(p: usize, count: u32, out: *mut bool) -> u32 {
    let Some(s) = pad(this(p)) else { return 0 };
    let n = (count as usize).min(GP_BUTTON_COUNT);
    for (i, bit) in device::BUTTON_ORDER.iter().take(if out.is_null() { 0 } else { n }).enumerate() {
        *out.add(i) = s.buttons & bit != 0;
    }
    n as u32
}
unsafe extern "win64" fn switch_count(p: usize) -> u32 { pad(this(p)).is_some() as u32 }
unsafe extern "win64" fn switch_state(p: usize, count: u32, out: *mut i32) -> u32 {
    let Some(s) = pad(this(p)) else { return 0 };
    if count == 0 || out.is_null() { return 0; }
    *out = dpad_switch(s.buttons);
    1
}
unsafe extern "win64" fn key_count(p: usize) -> u32 {
    match &this(p).payload {
        Payload::Keys(k) => k.len() as u32,
        _ => 0,
    }
}
unsafe extern "win64" fn key_state(p: usize, count: u32, out: *mut KeyState) -> u32 {
    let Payload::Keys(keys) = &this(p).payload else { return 0 };
    let n = (count as usize).min(keys.len());
    if !out.is_null() { std::ptr::copy_nonoverlapping(keys.as_ptr(), out, n); }
    n as u32
}
unsafe extern "win64" fn mouse_state(p: usize, out: *mut MouseState) -> bool {
    let Payload::Mouse(m) = &this(p).payload else { return false };
    if out.is_null() { return false; }
    out.write_unaligned(*m);
    true
}
extern "win64" fn no_state(_: usize, _out: usize) -> bool { false }
unsafe extern "win64" fn gamepad_state(p: usize, out: *mut GamepadState) -> bool {
    let Some(s) = pad(this(p)) else { return false };
    if out.is_null() { return false; }
    out.write_unaligned(*s);
    true
}
unsafe extern "win64" fn ui_navigation_state(p: usize, out: *mut u32) -> bool {
    let Some(s) = pad(this(p)) else { return false };
    if out.is_null() { return false; }
    *out = ui_navigation(s.buttons);
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pad_state(buttons: u32) -> Payload { Payload::Gamepad(GamepadState { buttons, ..Default::default() }) }

    #[test]
    fn current_next_previous_follow_device_history() {
        let mut hub = Hub::default();
        let mouse = device::mouse();
        let kbd = device::keyboard();
        assert_eq!(hub.current(KIND_MOUSE, None).err(), Some(READING_NOT_FOUND));
        let m1 = hub.push(mouse, 10, Payload::Mouse(MouseState::default())).unwrap();
        let k1 = hub.push(kbd, 11, Payload::Keys(vec![])).unwrap();
        // Unchanged state makes no new reading.
        assert!(hub.push(mouse, 12, Payload::Mouse(MouseState::default())).is_none());
        let moved = MouseState { position_x: 5, positions: MOUSE_RELATIVE_POSITION, ..Default::default() };
        let m2 = hub.push(mouse, 13, Payload::Mouse(moved)).unwrap();

        assert_eq!(hub.current(KIND_MOUSE, None).unwrap().seq, m2.seq);
        assert_eq!(hub.current(KIND_KEYBOARD | KIND_MOUSE, Some(kbd)).unwrap().seq, k1.seq);
        assert_eq!(hub.current(0, None).unwrap().seq, m2.seq);
        assert_eq!(hub.next(&m1, KIND_MOUSE, None).unwrap().seq, m2.seq);
        assert_eq!(hub.next(&m1, 0, None).unwrap().seq, k1.seq);
        assert_eq!(hub.next(&m2, KIND_MOUSE, None).err(), Some(READING_NOT_FOUND));
        assert_eq!(hub.previous(&m2, KIND_MOUSE, Some(mouse)).unwrap().seq, m1.seq);
        assert_eq!(hub.previous(&m1, 0, None).err(), Some(READING_NOT_FOUND));
        assert_eq!(hub.current(KIND_GAMEPAD, None).err(), Some(READING_NOT_FOUND));
        assert_eq!(m2.timestamp, 13);
        assert_eq!(m2.kind, KIND_MOUSE);
    }

    #[test]
    fn old_references_are_reported() {
        let mut hub = Hub::default();
        let pad = device::gamepad(&device::PadDesc {
            name: "pad".into(), vendor: 0x045e, product: 0x02ea, version: 0, key: "test:hist".into(),
            style: device::Style::Xbox, rumble: false, guide: false,
        });
        let first = hub.push(pad, 0, pad_state(0)).unwrap();
        for i in 1..=HISTORY as u32 + 1 {
            hub.push(pad, i as u64, pad_state(i)).unwrap();
        }
        assert_eq!(hub.next(&first, KIND_GAMEPAD, None).err(), Some(REFERENCE_READING_TOO_OLD));
        let cur = hub.current(KIND_GAMEPAD, Some(pad)).unwrap();
        assert_eq!(cur.kind, PAD_KINDS);
        pad.status.store(0, Ordering::Release);
        assert_eq!(hub.current(KIND_GAMEPAD, None).err(), Some(READING_NOT_FOUND));
        pad.status.store(STATUS_CONNECTED, Ordering::Release);
    }

    #[test]
    fn com_reading_reports_state_and_counts_references() {
        let mut hub = Hub::default();
        let pad = device::gamepad(&device::PadDesc {
            name: "pad".into(), vendor: 1, product: 2, version: 0, key: "test:com".into(),
            style: device::Style::Generic, rumble: false, guide: false,
        });
        let state = GamepadState { buttons: GP_A | GP_UP, left_x: -1.0, right_trigger: 1.0, ..Default::default() };
        let r = hub.push(pad, 77, Payload::Gamepad(state)).unwrap();
        let p = r.clone().into_raw();
        unsafe {
            assert_eq!(get_input_kind(p), PAD_KINDS);
            assert_eq!(get_timestamp(p), 77);
            let mut out = GamepadState::default();
            assert!(gamepad_state(p, &mut out));
            assert_eq!(out, state);
            let mut buttons = [false; 14];
            assert_eq!(button_state(p, 14, buttons.as_mut_ptr()), 14);
            assert!(buttons[2] && buttons[6] && !buttons[3]);
            let mut sw = 0;
            assert_eq!(switch_state(p, 1, &mut sw), 1);
            assert_eq!(sw, 1);
            let mut axes = [0f32; 6];
            assert_eq!(axis_state(p, 6, axes.as_mut_ptr()), 6);
            assert_eq!(axes[0], 0.0);
            let mut ui = 0;
            assert!(ui_navigation_state(p, &mut ui));
            assert_eq!(ui, UI_ACCEPT | UI_UP);
            assert!(!mouse_state(p, &mut MouseState::default()));
            assert_eq!(key_count(p), 0);
            let mut dev = 0;
            get_device(p, &mut dev);
            assert_eq!(dev, pad.ptr());
            // hub history + hub latest + `r` + guest reference
            assert_eq!(r.refs.load(Ordering::Relaxed), 4);
            assert_eq!(release(p), 3);
        }
        let keys = vec![KeyState { scan_code: 0x1e, code_point: 'a' as u32, virtual_key: b'A', is_dead_key: false }];
        let k = hub.push(device::keyboard(), 1, Payload::Keys(keys.clone())).unwrap();
        unsafe {
            assert_eq!(key_count(k.as_ptr()), 1);
            let mut out = [KeyState::default(); 4];
            assert_eq!(key_state(k.as_ptr(), 4, out.as_mut_ptr()), 1);
            assert_eq!(out[0], keys[0]);
            assert!(!gamepad_state(k.as_ptr(), &mut GamepadState::default()));
        }
    }
}
