//! Game controllers from Linux evdev (`/dev/input/event*`), one GameInput device per node.
//!
//! A node is a controller when it has a stick (ABS_X/ABS_Y) and gamepad or joystick buttons
//! and is not a full keyboard. Buttons follow the kernel gamepad layout (BTN_SOUTH is A or
//! Cross); xpad-style drivers report the Xbox X button as BTN_X (= BTN_NORTH), so their
//! north/west codes are swapped back. Nodes are rescanned every second for hot-plug.
//! Keyboard and mouse are not read here: they come from the focused UPP window.
use super::abi::*;
use super::device::{self, Device, PadDesc, Style};
use std::collections::{BTreeMap, BTreeSet};
use std::fs::{File, OpenOptions};
use std::io::{ErrorKind, Read, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::os::unix::io::AsRawFd;
use std::time::{Duration, Instant};

const EV_SYN: u16 = 0;
const EV_KEY: u16 = 1;
const EV_ABS: u16 = 3;
const EV_FF: u16 = 0x15;
const SYN_DROPPED: u16 = 3;
const FF_RUMBLE: u16 = 0x50;

const BTN_TRIGGER: u16 = 0x120;
const BTN_SOUTH: u16 = 0x130;
const BTN_EAST: u16 = 0x131;
const BTN_NORTH: u16 = 0x133;
const BTN_WEST: u16 = 0x134;
const BTN_TL: u16 = 0x136;
const BTN_TR: u16 = 0x137;
const BTN_TL2: u16 = 0x138;
const BTN_TR2: u16 = 0x139;
const BTN_SELECT: u16 = 0x13a;
const BTN_START: u16 = 0x13b;
const BTN_MODE: u16 = 0x13c;
const BTN_THUMBL: u16 = 0x13d;
const BTN_THUMBR: u16 = 0x13e;
const BTN_DPAD_UP: u16 = 0x220;
const BTN_DPAD_DOWN: u16 = 0x221;
const BTN_DPAD_LEFT: u16 = 0x222;
const BTN_DPAD_RIGHT: u16 = 0x223;

const ABS_X: u16 = 0;
const ABS_Y: u16 = 1;
const ABS_Z: u16 = 2;
const ABS_RX: u16 = 3;
const ABS_RY: u16 = 4;
const ABS_RZ: u16 = 5;
const ABS_GAS: u16 = 9;
const ABS_BRAKE: u16 = 10;
const ABS_HAT0X: u16 = 16;
const ABS_HAT0Y: u16 = 17;
const AXES: [u16; 10] = [ABS_X, ABS_Y, ABS_Z, ABS_RX, ABS_RY, ABS_RZ, ABS_GAS, ABS_BRAKE, ABS_HAT0X, ABS_HAT0Y];

/// Where a controller reports its inputs.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Layout {
    /// BTN_TRIGGER.. joystick buttons instead of the gamepad block.
    pub joystick: bool,
    /// BTN_NORTH is the left face button (xpad family).
    pub swap_north_west: bool,
    pub right_stick: (u16, u16),
    pub triggers: Option<(u16, u16)>,
}

#[derive(Clone, Copy, Default, Debug)]
pub struct Axis {
    pub min: i32,
    pub max: i32,
    pub value: i32,
}
impl Axis {
    fn stick(&self) -> f32 {
        let half = (self.max as f64 - self.min as f64) / 2.0;
        if half <= 0.0 { return 0.0; }
        let center = (self.max as f64 + self.min as f64) / 2.0;
        ((self.value as f64 - center) / half).clamp(-1.0, 1.0) as f32
    }
    fn trigger(&self) -> f32 {
        if self.max <= self.min { return 0.0; }
        ((self.value - self.min) as f32 / (self.max - self.min) as f32).clamp(0.0, 1.0)
    }
}

pub fn layout(abs: &BTreeMap<u16, Axis>, joystick: bool, swap_north_west: bool) -> Layout {
    let has = |c| abs.contains_key(&c);
    let (right_stick, triggers) = if has(ABS_RX) && has(ABS_RY) {
        let t = if has(ABS_Z) && has(ABS_RZ) { Some((ABS_Z, ABS_RZ)) } else if has(ABS_BRAKE) || has(ABS_GAS) { Some((ABS_BRAKE, ABS_GAS)) } else { None };
        ((ABS_RX, ABS_RY), t)
    } else {
        // DirectInput-style pads put the right stick on Z/RZ and triggers, if analog, on brake/gas.
        let t = (has(ABS_BRAKE) || has(ABS_GAS)).then_some((ABS_BRAKE, ABS_GAS));
        ((ABS_Z, ABS_RZ), t)
    };
    Layout { joystick, swap_north_west, right_stick, triggers }
}

/// Maps evdev key and axis state to GameInputGamepadState (Y axes point up).
pub fn map(l: &Layout, keys: &BTreeSet<u16>, abs: &BTreeMap<u16, Axis>) -> GamepadState {
    let mut s = GamepadState::default();
    let (north, west) = if l.swap_north_west { (GP_X, GP_Y) } else { (GP_Y, GP_X) };
    let gamepad: [(u16, u32); 14] = [
        (BTN_SOUTH, GP_A), (BTN_EAST, GP_B), (BTN_NORTH, north), (BTN_WEST, west),
        (BTN_TL, GP_LB), (BTN_TR, GP_RB), (BTN_SELECT, GP_VIEW), (BTN_START, GP_MENU),
        (BTN_THUMBL, GP_LS), (BTN_THUMBR, GP_RS),
        (BTN_DPAD_UP, GP_UP), (BTN_DPAD_DOWN, GP_DOWN), (BTN_DPAD_LEFT, GP_LEFT), (BTN_DPAD_RIGHT, GP_RIGHT),
    ];
    // BTN_TRIGGER..BTN_BASE6 in order; 0 marks the digital triggers.
    let joystick: [u32; 12] = [GP_A, GP_B, GP_X, GP_Y, GP_LB, GP_RB, 0, 0, GP_VIEW, GP_MENU, GP_LS, GP_RS];
    for (code, bit) in gamepad {
        if keys.contains(&code) { s.buttons |= bit; }
    }
    let (tl2, tr2) = if l.joystick {
        for (i, bit) in joystick.iter().enumerate() {
            if *bit != 0 && keys.contains(&(BTN_TRIGGER + i as u16)) { s.buttons |= bit; }
        }
        (BTN_TRIGGER + 6, BTN_TRIGGER + 7)
    } else {
        (BTN_TL2, BTN_TR2)
    };
    let axis = |c: u16| abs.get(&c).copied().unwrap_or_default();
    let hx = abs.get(&ABS_HAT0X).map_or(0, |a| a.value);
    let hy = abs.get(&ABS_HAT0Y).map_or(0, |a| a.value);
    if hx < 0 { s.buttons |= GP_LEFT; }
    if hx > 0 { s.buttons |= GP_RIGHT; }
    if hy < 0 { s.buttons |= GP_UP; }
    if hy > 0 { s.buttons |= GP_DOWN; }
    s.left_x = axis(ABS_X).stick();
    s.left_y = -axis(ABS_Y).stick();
    s.right_x = axis(l.right_stick.0).stick();
    s.right_y = -axis(l.right_stick.1).stick();
    if let Some((lt, rt)) = l.triggers {
        s.left_trigger = axis(lt).trigger();
        s.right_trigger = axis(rt).trigger();
    }
    if keys.contains(&tl2) { s.left_trigger = 1.0; }
    if keys.contains(&tr2) { s.right_trigger = 1.0; }
    s
}

fn ioc(dir: u64, nr: u64, len: u64) -> u64 { (dir << 30) | (len << 16) | (0x45 << 8) | nr }
fn ioc_read(nr: u64, len: usize) -> u64 { ioc(2, nr, len as u64) }
unsafe fn ioctl<T>(fd: i32, req: u64, arg: *mut T) -> bool { libc::ioctl(fd, req as _, arg) >= 0 }
fn bits(fd: i32, ev: u16, buf: &mut [u8]) -> bool { unsafe { ioctl(fd, ioc_read(0x20 + ev as u64, buf.len()), buf.as_mut_ptr()) } }
fn bit(buf: &[u8], n: u16) -> bool { buf.get(n as usize / 8).is_some_and(|b| b & (1 << (n % 8)) != 0) }
fn string(fd: i32, nr: u64) -> String {
    let mut buf = [0u8; 256];
    if !unsafe { ioctl(fd, ioc_read(nr, buf.len()), buf.as_mut_ptr()) } { return String::new(); }
    let end = buf.iter().position(|&b| b == 0).unwrap_or(buf.len());
    String::from_utf8_lossy(&buf[..end]).into_owned()
}
fn abs_info(fd: i32, code: u16) -> Option<Axis> {
    let mut ai = [0i32; 6];
    unsafe { ioctl(fd, ioc_read(0x40 + code as u64, 24), ai.as_mut_ptr()) }.then_some(Axis { value: ai[0], min: ai[1], max: ai[2] })
}

/// Force feedback through an uploaded FF_RUMBLE effect.
pub struct Rumble {
    file: File,
    effect: i16,
}
impl Rumble {
    pub fn set(&mut self, low: f32, high: f32) {
        let fd = self.file.as_raw_fd();
        let mag = |v: f32| (v.clamp(0.0, 1.0) * 65535.0) as u16;
        let (strong, weak) = (mag(low), mag(high));
        if strong != 0 || weak != 0 {
            // struct ff_effect: type, id, direction, trigger, replay (length 0 = until stopped), union at 16.
            let mut e = [0u8; 48];
            e[0..2].copy_from_slice(&FF_RUMBLE.to_ne_bytes());
            e[2..4].copy_from_slice(&self.effect.to_ne_bytes());
            e[16..18].copy_from_slice(&strong.to_ne_bytes());
            e[18..20].copy_from_slice(&weak.to_ne_bytes());
            if !unsafe { ioctl(fd, ioc(1, 0x80, 48), e.as_mut_ptr()) } {
                return;
            }
            self.effect = i16::from_ne_bytes([e[2], e[3]]);
        }
        if self.effect < 0 { return; }
        let mut ev = [0u8; 24];
        ev[16..18].copy_from_slice(&EV_FF.to_ne_bytes());
        ev[18..20].copy_from_slice(&self.effect.to_ne_bytes());
        ev[20..24].copy_from_slice(&((strong != 0 || weak != 0) as i32).to_ne_bytes());
        let _ = self.file.write_all(&ev);
    }
}

struct Node {
    path: String,
    file: File,
    device: &'static Device,
    layout: Layout,
    keys: BTreeSet<u16>,
    abs: BTreeMap<u16, Axis>,
}

pub enum Event {
    Connected(&'static Device),
    Disconnected(&'static Device),
    State(&'static Device, GamepadState),
    Guide(&'static Device, bool),
}

#[derive(Default)]
pub struct Pads {
    nodes: Vec<Node>,
    ignored: BTreeSet<String>,
    denied: BTreeMap<String, u32>,
    known: Vec<&'static Device>,
    last_scan: Option<Instant>,
    warned: bool,
}

fn driver(path: &str) -> String {
    let name = path.rsplit('/').next().unwrap_or_default();
    std::fs::read_link(format!("/sys/class/input/{name}/device/device/driver"))
        .ok()
        .and_then(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()))
        .unwrap_or_default()
}

impl Pads {
    fn open(&mut self, path: &str) -> Result<Option<Node>, std::io::Error> {
        let flags = libc::O_NONBLOCK | libc::O_CLOEXEC;
        let file = match OpenOptions::new().read(true).write(true).custom_flags(flags).open(path) {
            Ok(f) => f,
            Err(_) => OpenOptions::new().read(true).custom_flags(flags).open(path)?,
        };
        let fd = file.as_raw_fd();
        let (mut ev, mut key, mut abs, mut ff) = ([0u8; 8], [0u8; 96], [0u8; 8], [0u8; 16]);
        if !bits(fd, 0, &mut ev) {
            return Ok(None);
        }
        bits(fd, EV_KEY, &mut key);
        bits(fd, EV_ABS, &mut abs);
        let keyboard = [1u16, 28, 30, 57].iter().all(|&k| bit(&key, k));
        let gamepad = bit(&key, BTN_SOUTH);
        let joystick = !gamepad && bit(&key, BTN_TRIGGER);
        if !bit(&ev, EV_KEY) || !bit(&ev, EV_ABS) || !bit(&abs, ABS_X) || !bit(&abs, ABS_Y) || keyboard || !(gamepad || joystick) {
            return Ok(None);
        }
        let axes: BTreeMap<u16, Axis> = AXES.iter().filter(|&&c| bit(&abs, c)).filter_map(|&c| Some((c, abs_info(fd, c)?))).collect();
        let mut id = [0u16; 4]; // bustype, vendor, product, version
        unsafe { ioctl(fd, ioc_read(0x02, 8), id.as_mut_ptr()) };
        let name = string(fd, 0x06);
        let unique = Some(string(fd, 0x08)).filter(|s| !s.is_empty()).unwrap_or_else(|| string(fd, 0x07));
        let driver = driver(path);
        let style = if id[1] == 0x054c {
            Style::PlayStation
        } else if id[1] == 0x045e || driver == "xpad" || driver.starts_with("xone") || name.contains("X-Box") || name.contains("Xbox") {
            Style::Xbox
        } else {
            Style::Generic
        };
        let swap = match std::env::var("UPP_GAMEINPUT_SWAP_XY").ok().as_deref() {
            Some("1") => true,
            Some("0") => false,
            _ => style == Style::Xbox && gamepad,
        };
        let rumble = bit(&ev, EV_FF) && bits(fd, EV_FF, &mut ff) && bit(&ff, FF_RUMBLE);
        let desc = PadDesc {
            key: format!("{:04x}:{:04x}:{unique}:{name}", id[1], id[2]),
            name,
            vendor: id[1],
            product: id[2],
            version: id[3],
            style,
            rumble,
            guide: bit(&key, BTN_MODE),
        };
        let device = match self.known.iter().find(|d| d.key == desc.key && !d.connected()) {
            Some(d) => {
                d.status.store(STATUS_CONNECTED, std::sync::atomic::Ordering::Release);
                *d
            }
            None => {
                let d = device::gamepad(&desc);
                self.known.push(d);
                d
            }
        };
        let writable = file.try_clone().ok().filter(|_| rumble);
        *device.rumble.lock().unwrap() = writable.map(|file| Rumble { file, effect: -1 });
        eprintln!("[upp] GameInput: controller {path} \"{}\" {:04x}:{:04x} ({style:?}, driver {driver:?}{})",
            desc.name, desc.vendor, desc.product, if rumble { ", rumble" } else { "" });
        let mut node = Node { path: path.into(), file, device, layout: layout(&axes, joystick, swap), keys: BTreeSet::new(), abs: axes };
        node.resync();
        Ok(Some(node))
    }

    fn rescan(&mut self, events: &mut Vec<Event>) {
        let Ok(dir) = std::fs::read_dir("/dev/input") else { return };
        let mut paths: Vec<String> = dir
            .filter_map(|e| e.ok())
            .map(|e| e.path().to_string_lossy().into_owned())
            .filter(|p| p.rsplit('/').next().is_some_and(|n| n.starts_with("event")))
            .collect();
        paths.sort();
        self.ignored.retain(|p| paths.contains(p));
        self.denied.retain(|p, _| paths.contains(p));
        for p in paths {
            if self.ignored.contains(&p) || self.nodes.iter().any(|n| n.path == p) {
                continue;
            }
            match self.open(&p) {
                Ok(Some(n)) => {
                    events.push(Event::Connected(n.device));
                    events.push(Event::State(n.device, n.state()));
                    self.nodes.push(n);
                }
                Ok(None) => { self.ignored.insert(p); }
                Err(e) if e.kind() == ErrorKind::PermissionDenied => {
                    // udev may grant access (uaccess) shortly after the node appears.
                    let tries = self.denied.entry(p.clone()).or_insert(0);
                    *tries += 1;
                    if *tries >= 5 {
                        self.denied.remove(&p);
                        self.ignored.insert(p.clone());
                        if !self.warned {
                            self.warned = true;
                            eprintln!("[upp] GameInput: нет доступа к {p} ({e}); геймпады недоступны. \
                                       Добавьте пользователя в группу input или включите uaccess.");
                        }
                    }
                }
                Err(_) => { self.ignored.insert(p); }
            }
        }
    }

    /// Waits up to `timeout` for controller input and reports what changed.
    pub fn poll(&mut self, timeout: Duration) -> Vec<Event> {
        let mut events = Vec::new();
        if self.last_scan.is_none_or(|t| t.elapsed() >= Duration::from_secs(1)) {
            self.last_scan = Some(Instant::now());
            self.rescan(&mut events);
        }
        if !events.is_empty() {
            return events;
        }
        let mut fds: Vec<libc::pollfd> = self.nodes.iter().map(|n| libc::pollfd { fd: n.file.as_raw_fd(), events: libc::POLLIN, revents: 0 }).collect();
        if fds.is_empty() {
            std::thread::sleep(timeout);
            return events;
        }
        let ready = unsafe { libc::poll(fds.as_mut_ptr(), fds.len() as _, timeout.as_millis() as i32) };
        if ready <= 0 {
            return events;
        }
        let mut i = 0;
        while i < self.nodes.len() {
            let n = &mut self.nodes[i];
            if fds[i].revents == 0 {
                i += 1;
                continue;
            }
            let guide = n.keys.contains(&BTN_MODE);
            let before = n.state();
            if !n.pump() {
                fds.remove(i);
                let n = self.nodes.remove(i);
                eprintln!("[upp] GameInput: controller {} disconnected", n.path);
                n.device.status.store(0, std::sync::atomic::Ordering::Release);
                *n.device.rumble.lock().unwrap() = None;
                events.push(Event::Disconnected(n.device));
                continue;
            }
            let after = n.state();
            if after != before {
                events.push(Event::State(n.device, after));
            }
            if n.keys.contains(&BTN_MODE) != guide {
                events.push(Event::Guide(n.device, !guide));
            }
            i += 1;
        }
        events
    }
}

impl Node {
    fn state(&self) -> GamepadState { map(&self.layout, &self.keys, &self.abs) }

    /// Reloads key and axis state after the kernel dropped events.
    fn resync(&mut self) {
        let fd = self.file.as_raw_fd();
        let mut key = [0u8; 96];
        if unsafe { ioctl(fd, ioc_read(0x18, key.len()), key.as_mut_ptr()) } {
            self.keys = (0..768u16).filter(|&k| bit(&key, k)).collect();
        }
        for (code, axis) in self.abs.iter_mut() {
            if let Some(a) = abs_info(fd, *code) { *axis = a; }
        }
    }

    /// Applies pending events. False once the device is gone.
    fn pump(&mut self) -> bool {
        let mut buf = [0u8; 24 * 64];
        loop {
            match self.file.read(&mut buf) {
                Ok(0) => return true,
                Ok(n) => {
                    let mut dropped = false;
                    for ev in buf[..n].chunks_exact(24) {
                        let ty = u16::from_ne_bytes([ev[16], ev[17]]);
                        let code = u16::from_ne_bytes([ev[18], ev[19]]);
                        let value = i32::from_ne_bytes([ev[20], ev[21], ev[22], ev[23]]);
                        match ty {
                            EV_KEY if value != 0 => { self.keys.insert(code); }
                            EV_KEY => { self.keys.remove(&code); }
                            EV_ABS => {
                                if let Some(a) = self.abs.get_mut(&code) { a.value = value; }
                            }
                            EV_SYN if code == SYN_DROPPED => dropped = true,
                            _ => {}
                        }
                    }
                    if dropped { self.resync(); }
                }
                Err(e) if e.kind() == ErrorKind::WouldBlock => return true,
                Err(e) if e.kind() == ErrorKind::Interrupted => continue,
                Err(_) => return false,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn axes(list: &[(u16, i32, i32, i32)]) -> BTreeMap<u16, Axis> {
        list.iter().map(|&(c, min, max, value)| (c, Axis { min, max, value })).collect()
    }

    #[test]
    fn xbox_layout_maps_sticks_triggers_and_swapped_face_buttons() {
        let abs = axes(&[
            (ABS_X, -32768, 32767, 32767), (ABS_Y, -32768, 32767, -32768),
            (ABS_RX, -32768, 32767, 0), (ABS_RY, -32768, 32767, 32767),
            (ABS_Z, 0, 1023, 1023), (ABS_RZ, 0, 1023, 0), (ABS_HAT0X, -1, 1, -1), (ABS_HAT0Y, -1, 1, 1),
        ]);
        let l = layout(&abs, false, true);
        assert_eq!(l.right_stick, (ABS_RX, ABS_RY));
        let keys = [BTN_SOUTH, BTN_NORTH, BTN_START, BTN_TR].into_iter().collect();
        let s = map(&l, &keys, &abs);
        assert_eq!(s.buttons, GP_A | GP_X | GP_MENU | GP_RB | GP_LEFT | GP_DOWN);
        assert_eq!((s.left_x, s.left_y), (1.0, 1.0));
        assert_eq!(s.right_y, -1.0);
        assert!(s.right_x.abs() < 0.001);
        assert_eq!((s.left_trigger, s.right_trigger), (1.0, 0.0));
    }

    #[test]
    fn playstation_and_generic_layouts() {
        let abs = axes(&[(ABS_X, 0, 255, 128), (ABS_Y, 0, 255, 0), (ABS_RX, 0, 255, 255), (ABS_RY, 0, 255, 128), (ABS_Z, 0, 255, 51), (ABS_RZ, 0, 255, 255)]);
        let ps = layout(&abs, false, false);
        let keys = [BTN_NORTH, BTN_WEST, BTN_DPAD_UP, BTN_SELECT].into_iter().collect();
        let s = map(&ps, &keys, &abs);
        assert_eq!(s.buttons, GP_Y | GP_X | GP_UP | GP_VIEW);
        assert_eq!((s.left_y, s.right_x, s.right_trigger), (1.0, 1.0, 1.0));
        assert!((s.left_trigger - 0.2).abs() < 0.001);

        // DirectInput-style: right stick on Z/RZ, digital triggers as joystick buttons 7 and 8.
        let abs = axes(&[(ABS_X, 0, 255, 0), (ABS_Y, 0, 255, 127), (ABS_Z, 0, 255, 255), (ABS_RZ, 0, 255, 0)]);
        let g = layout(&abs, true, false);
        assert_eq!((g.right_stick, g.triggers), ((ABS_Z, ABS_RZ), None));
        let keys = [BTN_TRIGGER, BTN_TRIGGER + 7, BTN_TRIGGER + 9].into_iter().collect();
        let s = map(&g, &keys, &abs);
        assert_eq!(s.buttons, GP_A | GP_MENU);
        assert_eq!((s.left_x, s.right_x, s.right_y, s.right_trigger), (-1.0, 1.0, 1.0, 1.0));
    }
}
