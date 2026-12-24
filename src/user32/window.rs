//! Window classes and windows. Top-level windows get a host toplevel (Wayland or X11)
//! whose surface is the client area; the compositor or window manager draws the frame.
//! Lock order: never call a window procedure or the host backend with STATE held.
use super::{backend::Surface, input, queue};
use std::{
    collections::HashMap,
    ffi::CStr,
    sync::{atomic::Ordering, Arc, LazyLock, Mutex},
};
use tux_abi::set_last_error;
use tux_kernel::extra::read_utf16;

pub const WM_CREATE: u32 = 1;
pub const WM_DESTROY: u32 = 2;
pub const WM_MOVE: u32 = 3;
pub const WM_SIZE: u32 = 5;
pub const WM_SETTEXT: u32 = 0xc;
pub const WM_GETTEXT: u32 = 0xd;
pub const WM_GETTEXTLENGTH: u32 = 0xe;
pub const WM_CLOSE: u32 = 0x10;
pub const WM_SHOWWINDOW: u32 = 0x18;
pub const WM_NCCREATE: u32 = 0x81;
pub const WM_NCDESTROY: u32 = 0x82;
const WS_CHILD: u32 = 0x4000_0000;
const WS_VISIBLE: u32 = 0x1000_0000;
const WS_CAPTION: u32 = 0x00c0_0000;
const CS_DBLCLKS: u32 = 8;
const HWND_MESSAGE: usize = -3isize as usize;
const CW_USEDEFAULT: i32 = 0x8000_0000u32 as i32;
const DC_TAG: usize = 0x4000_0000_0000;

pub struct Class {
    name: String,
    atom: u16,
    proc_: usize,
    style: u32,
    wnd_extra: usize,
    instance: usize,
    cursor: usize,
    brush: usize,
    unicode: bool,
}

struct Frame {
    pixels: Vec<u32>,
    width: i32,
    height: i32,
}

struct Window {
    class: Arc<Class>,
    proc_: usize,
    unicode: bool,
    style: u32,
    ex_style: u32,
    parent: usize,
    tid: u32,
    rect: [i32; 4],
    client: (i32, i32),
    text: String,
    user_data: isize,
    id: isize,
    instance: usize,
    extra: Vec<u8>,
    visible: bool,
    enabled: bool,
    paint: bool,
    track_leave: bool,
    fullscreen: bool,
    /// A graphics API presents to the surface; it survives ShowWindow(SW_HIDE).
    external: bool,
    surface: Option<Arc<Surface>>,
    frame: Option<Frame>,
}

#[derive(Default)]
struct State {
    classes: HashMap<String, Arc<Class>>,
    windows: HashMap<usize, Window>,
    next_atom: u16,
    next_hwnd: usize,
}
static STATE: LazyLock<Mutex<State>> = LazyLock::new(Default::default);

fn with<T>(hwnd: usize, f: impl FnOnce(&mut Window) -> T) -> Option<T> {
    STATE.lock().unwrap().windows.get_mut(&hwnd).map(f)
}
fn invalid() -> usize {
    set_last_error(1400); // ERROR_INVALID_WINDOW_HANDLE
    0
}

pub fn exists(hwnd: usize) -> bool { STATE.lock().unwrap().windows.contains_key(&hwnd) }
pub fn owner(hwnd: usize) -> Option<u32> { with(hwnd, |w| w.tid) }
pub fn is_child(parent: usize, mut hwnd: usize) -> bool {
    let st = STATE.lock().unwrap();
    while let Some(w) = st.windows.get(&hwnd) {
        if w.parent == parent { return true; }
        hwnd = w.parent;
    }
    false
}
pub fn wants_double_clicks(hwnd: usize) -> bool { with(hwnd, |w| w.class.style & CS_DBLCLKS != 0).unwrap_or(false) }
pub fn take_leave_tracking(hwnd: usize) -> bool {
    with(hwnd, |w| std::mem::replace(&mut w.track_leave, false)).unwrap_or(false)
}
pub fn paint_pending(tid: u32, filter: impl Fn(usize) -> bool) -> Option<usize> {
    let st = STATE.lock().unwrap();
    st.windows.iter().find(|(h, w)| w.tid == tid && w.visible && w.paint && filter(**h)).map(|(h, _)| *h)
}

/// Frame thickness around the client area: (left, top, right, bottom).
fn nonclient(style: u32, ex: u32, child: bool) -> [i32; 4] {
    if child { return [0; 4]; }
    let mut r = [0i32; 4];
    unsafe { crate::display::adjust(&mut r, style, 0, ex) };
    [-r[0], -r[1], r[2], r[3]]
}
fn top_level(w: &Window) -> bool { w.style & WS_CHILD == 0 && w.parent != HWND_MESSAGE }
fn client_origin(w: &Window) -> (i32, i32) {
    let nc = nonclient(w.style, w.ex_style, !top_level(w));
    (w.rect[0] + nc[0], w.rect[1] + nc[1])
}
pub fn client_to_screen(hwnd: usize, x: i32, y: i32) -> (i32, i32) {
    with(hwnd, |w| { let o = client_origin(w); (o.0 + x, o.1 + y) }).unwrap_or((x, y))
}
pub fn cursor_screen() -> (i32, i32) {
    let (hwnd, x, y) = input::cursor();
    client_to_screen(hwnd, x, y)
}

fn fill_colour(brush: usize) -> u32 {
    // COLOR_xxx + 1 system brushes; anything else draws black like a game's null brush.
    match brush {
        6 => 0xffffff,           // COLOR_WINDOW
        16 => 0xf0f0f0,          // COLOR_BTNFACE
        13 => 0xababab,          // COLOR_APPWORKSPACE
        2 => 0x000000,           // COLOR_BACKGROUND
        _ => 0x000000,
    }
}

pub unsafe fn text_w(p: usize) -> String { if p == 0 { String::new() } else { read_utf16(p as *const u16) } }
pub unsafe fn text_a(p: usize) -> String {
    if p == 0 { String::new() } else { CStr::from_ptr(p as *const i8).to_string_lossy().into_owned() }
}
/// Class names may be atoms (MAKEINTATOM) or strings.
unsafe fn class_key(p: usize, unicode: bool) -> String {
    if p < 0x10000 { return format!("#{p}"); }
    (if unicode { text_w(p) } else { text_a(p) }).to_lowercase()
}
fn find_class(st: &State, key: &str) -> Option<Arc<Class>> {
    st.classes.get(key).cloned().or_else(|| {
        let atom: u16 = key.strip_prefix('#')?.parse().ok()?;
        st.classes.values().find(|c| c.atom == atom).cloned()
    })
}

// --- Classes ----------------------------------------------------------------
/// WNDCLASS and WNDCLASSEX share offsets from lpfnWndProc on; `style_at` differs.
unsafe fn register(wc: *const u8, style_at: usize, unicode: bool) -> u16 {
    if wc.is_null() { set_last_error(87); return 0; }
    let q = |o: usize| (wc.add(o) as *const usize).read_unaligned();
    let d = |o: usize| (wc.add(o) as *const u32).read_unaligned();
    let name_ptr = q(64);
    if name_ptr == 0 { set_last_error(87); return 0; }
    let name = if name_ptr < 0x10000 { format!("#{name_ptr}") } else if unicode { text_w(name_ptr) } else { text_a(name_ptr) };
    let key = name.to_lowercase();
    let mut st = STATE.lock().unwrap();
    if st.classes.contains_key(&key) {
        set_last_error(1410); // ERROR_CLASS_ALREADY_EXISTS
        return 0;
    }
    st.next_atom += 1;
    let atom = 0xc000 + st.next_atom;
    st.classes.insert(key, Arc::new(Class {
        name, atom, proc_: q(8), style: d(style_at), wnd_extra: d(20) as usize,
        instance: q(24), cursor: q(40), brush: q(48), unicode,
    }));
    atom
}
pub unsafe extern "win64" fn register_ex_w(wc: *const u8) -> u16 { register(wc, 4, true) }
pub unsafe extern "win64" fn register_ex_a(wc: *const u8) -> u16 { register(wc, 4, false) }
pub unsafe extern "win64" fn register_w(wc: *const u8) -> u16 { register(wc, 0, true) }
pub unsafe extern "win64" fn register_a(wc: *const u8) -> u16 { register(wc, 0, false) }
unsafe fn unregister(name: usize, unicode: bool) -> i32 {
    let key = class_key(name, unicode);
    let mut st = STATE.lock().unwrap();
    let Some(class) = find_class(&st, &key) else { set_last_error(1411); return 0 };
    if st.windows.values().any(|w| Arc::ptr_eq(&w.class, &class)) { set_last_error(1412); return 0; }
    st.classes.retain(|_, c| !Arc::ptr_eq(c, &class));
    1
}
pub unsafe extern "win64" fn unregister_w(name: usize, _inst: usize) -> i32 { unregister(name, true) }
pub unsafe extern "win64" fn unregister_a(name: usize, _inst: usize) -> i32 { unregister(name, false) }
pub unsafe extern "win64" fn class_info_ex_w(_inst: usize, name: usize, out: *mut u8) -> i32 {
    let key = class_key(name, true);
    let Some(c) = find_class(&STATE.lock().unwrap(), &key) else { set_last_error(1411); return 0 };
    if out.is_null() { set_last_error(87); return 0; }
    let w = |o: usize, v: usize| (out.add(o) as *mut usize).write_unaligned(v);
    (out.add(4) as *mut u32).write_unaligned(c.style);
    w(8, c.proc_);
    (out.add(16) as *mut u32).write_unaligned(0);
    (out.add(20) as *mut u32).write_unaligned(c.wnd_extra as u32);
    w(24, c.instance);
    w(40, c.cursor);
    w(48, c.brush);
    c.atom as i32
}

// --- Creation and destruction -------------------------------------------------
#[allow(clippy::too_many_arguments)]
unsafe fn create(ex: u32, class: usize, title: usize, style: u32, x: i32, y: i32, w: i32, h: i32,
                 parent: usize, menu: usize, instance: usize, param: usize, unicode: bool) -> usize {
    super::inject::start();
    let key = class_key(class, unicode);
    let (hwnd, cls) = {
        let mut st = STATE.lock().unwrap();
        let Some(cls) = find_class(&st, &key) else {
            eprintln!("[upp] CreateWindowEx: unknown class {key:?}");
            set_last_error(1407); // ERROR_CANNOT_FIND_WND_CLASS
            return 0;
        };
        if parent != 0 && parent != HWND_MESSAGE && !st.windows.contains_key(&parent) {
            set_last_error(1400);
            return 0;
        }
        st.next_hwnd += 1;
        let hwnd = 0x0003_0000 + st.next_hwnd * 2;
        let default = x == CW_USEDEFAULT;
        let (x, y) = if default { (100, 100) } else { (x, y) };
        let (w, h) = if w == CW_USEDEFAULT { (1280, 720) } else { (w.max(0), h.max(0)) };
        // Child coordinates are relative to the parent's client area.
        let (ox, oy) = st.windows.get(&parent).map(client_origin).unwrap_or((0, 0));
        let child = style & WS_CHILD != 0 || parent == HWND_MESSAGE;
        let nc = nonclient(style, ex, child);
        let text = if unicode { text_w(title) } else { text_a(title) };
        st.windows.insert(hwnd, Window {
            class: cls.clone(), proc_: cls.proc_, unicode: cls.unicode, style: style & !WS_VISIBLE, ex_style: ex,
            parent: if style & WS_CHILD != 0 || parent == HWND_MESSAGE { parent } else { 0 },
            tid: queue::current_tid(), rect: [ox + x, oy + y, ox + x + w, oy + y + h],
            client: ((w - nc[0] - nc[2]).max(0), (h - nc[1] - nc[3]).max(0)),
            text, user_data: 0, id: if style & WS_CHILD != 0 { menu as isize } else { 0 },
            instance, extra: vec![0; cls.wnd_extra], visible: false, enabled: true, paint: false,
            track_leave: false, fullscreen: false, external: false, surface: None, frame: None,
        });
        (hwnd, cls)
    };
    eprintln!("[upp] CreateWindowEx {:?} {:?} {w}x{h} -> {hwnd:#x}", cls.name, with(hwnd, |w| w.text.clone()).unwrap_or_default());
    // CREATESTRUCT: lpCreateParams, hInstance, hMenu, hwndParent, cy, cx, y, x, style, lpszName, lpszClass, dwExStyle.
    let mut cs = [0u8; 80];
    let put = |cs: &mut [u8; 80], o: usize, v: &[u8]| cs[o..o + v.len()].copy_from_slice(v);
    put(&mut cs, 0, &param.to_le_bytes());
    put(&mut cs, 8, &instance.to_le_bytes());
    put(&mut cs, 16, &menu.to_le_bytes());
    put(&mut cs, 24, &parent.to_le_bytes());
    put(&mut cs, 32, &h.to_le_bytes());
    put(&mut cs, 36, &w.to_le_bytes());
    put(&mut cs, 40, &y.to_le_bytes());
    put(&mut cs, 44, &x.to_le_bytes());
    put(&mut cs, 48, &style.to_le_bytes());
    put(&mut cs, 56, &title.to_le_bytes());
    put(&mut cs, 64, &class.to_le_bytes());
    put(&mut cs, 72, &ex.to_le_bytes());
    let l = cs.as_ptr() as isize;
    if call(hwnd, WM_NCCREATE, 0, l) == 0 || call(hwnd, WM_CREATE, 0, l) == -1 {
        destroy(hwnd);
        return 0;
    }
    let (cw, ch) = with(hwnd, |w| w.client).unwrap_or((0, 0));
    call(hwnd, WM_SIZE, 0, pack(cw, ch));
    let (ox, oy) = with(hwnd, |w| client_origin(w)).unwrap_or((0, 0));
    call(hwnd, WM_MOVE, 0, pack(ox, oy));
    if style & WS_VISIBLE != 0 && exists(hwnd) {
        show(hwnd, 5);
    }
    if exists(hwnd) { hwnd } else { 0 }
}
#[allow(clippy::too_many_arguments)]
pub unsafe extern "win64" fn create_w(ex: u32, class: usize, title: usize, style: u32, x: i32, y: i32, w: i32, h: i32,
                                      parent: usize, menu: usize, inst: usize, param: usize) -> usize {
    create(ex, class, title, style, x, y, w, h, parent, menu, inst, param, true)
}
#[allow(clippy::too_many_arguments)]
pub unsafe extern "win64" fn create_a(ex: u32, class: usize, title: usize, style: u32, x: i32, y: i32, w: i32, h: i32,
                                      parent: usize, menu: usize, inst: usize, param: usize) -> usize {
    create(ex, class, title, style, x, y, w, h, parent, menu, inst, param, false)
}

pub fn pack(lo: i32, hi: i32) -> isize { (((hi as u16 as u32) << 16) | lo as u16 as u32) as isize }

pub extern "win64" fn destroy(hwnd: usize) -> i32 {
    if !exists(hwnd) { invalid(); return 0; }
    call(hwnd, WM_DESTROY, 0, 0);
    let children: Vec<usize> = STATE.lock().unwrap().windows.iter().filter(|(_, w)| w.parent == hwnd).map(|(h, _)| *h).collect();
    for child in children { destroy(child); }
    call(hwnd, WM_NCDESTROY, 0, 0);
    let removed = STATE.lock().unwrap().windows.remove(&hwnd);
    if let Some(w) = removed {
        queue::purge(w.tid, hwnd);
        drop(w.surface); // outside STATE: the backend may be dispatching
    }
    let _ = input::FOCUS.compare_exchange(hwnd, 0, Ordering::Relaxed, Ordering::Relaxed);
    let _ = input::CAPTURE.compare_exchange(hwnd, 0, Ordering::Relaxed, Ordering::Relaxed);
    1
}

// --- Window procedures --------------------------------------------------------
type WndProc = unsafe extern "win64" fn(usize, u32, usize, isize) -> isize;

pub fn call(hwnd: usize, msg: u32, w: usize, l: isize) -> isize {
    let Some(proc_) = with(hwnd, |w| w.proc_) else { return 0 };
    if proc_ == 0 { return def_proc(hwnd, msg, w, l, true); }
    unsafe { std::mem::transmute::<usize, WndProc>(proc_)(hwnd, msg, w, l) }
}
pub unsafe extern "win64" fn call_proc(proc_: usize, hwnd: usize, msg: u32, w: usize, l: isize) -> isize {
    if proc_ == 0 { return 0; }
    std::mem::transmute::<usize, WndProc>(proc_)(hwnd, msg, w, l)
}

fn set_text(hwnd: usize, text: String) {
    let surface = with(hwnd, |w| { w.text = text.clone(); w.surface.clone() }).flatten();
    if let Some(s) = surface { s.set_title(&text); }
}

fn def_proc(hwnd: usize, msg: u32, w: usize, l: isize, unicode: bool) -> isize {
    const WM_PAINT: u32 = 0xf;
    const WM_ERASEBKGND: u32 = 0x14;
    const WM_SETCURSOR: u32 = 0x20;
    const WM_MOUSEACTIVATE: u32 = 0x21;
    const WM_NCHITTEST: u32 = 0x84;
    const WM_SYSKEYDOWN: u32 = 0x104;
    const WM_SYSCOMMAND: u32 = 0x112;
    const SC_CLOSE: usize = 0xf060;
    unsafe {
        match msg {
            WM_NCCREATE => {
                let name = (l as *const usize).add(7).read_unaligned();
                if name != 0 { set_text(hwnd, if unicode { text_w(name) } else { text_a(name) }); }
                1
            }
            WM_CLOSE => { destroy(hwnd); 0 }
            WM_SETTEXT => { set_text(hwnd, if unicode { text_w(l as usize) } else { text_a(l as usize) }); 1 }
            WM_GETTEXTLENGTH => with(hwnd, |win| if unicode { win.text.encode_utf16().count() } else { win.text.len() }).unwrap_or(0) as isize,
            WM_GETTEXT => {
                let text = with(hwnd, |win| win.text.clone()).unwrap_or_default();
                if w == 0 || l == 0 { return 0; }
                if unicode {
                    let units: Vec<u16> = text.encode_utf16().take(w - 1).collect();
                    std::ptr::copy_nonoverlapping(units.as_ptr(), l as *mut u16, units.len());
                    *(l as *mut u16).add(units.len()) = 0;
                    units.len() as isize
                } else {
                    let bytes: Vec<u8> = text.bytes().take(w - 1).collect();
                    std::ptr::copy_nonoverlapping(bytes.as_ptr(), l as *mut u8, bytes.len());
                    *(l as *mut u8).add(bytes.len()) = 0;
                    bytes.len() as isize
                }
            }
            WM_PAINT => { with(hwnd, |win| win.paint = false); 0 }
            WM_ERASEBKGND => 1,
            WM_SETCURSOR => 0,
            WM_MOUSEACTIVATE => 1, // MA_ACTIVATE
            WM_NCHITTEST => 1,     // HTCLIENT
            WM_SYSCOMMAND if w & 0xfff0 == SC_CLOSE => queue::send(hwnd, WM_CLOSE, 0, 0),
            WM_SYSKEYDOWN if w == 0x73 => queue::send(hwnd, WM_SYSCOMMAND, SC_CLOSE, 0), // Alt+F4
            _ => 0,
        }
    }
}
pub extern "win64" fn def_proc_w(hwnd: usize, msg: u32, w: usize, l: isize) -> isize { def_proc(hwnd, msg, w, l, true) }
pub extern "win64" fn def_proc_a(hwnd: usize, msg: u32, w: usize, l: isize) -> isize { def_proc(hwnd, msg, w, l, false) }
pub fn is_unicode(hwnd: usize) -> bool { with(hwnd, |w| w.unicode).unwrap_or(true) }

// --- Visibility, geometry, surfaces --------------------------------------------
fn ensure_surface(hwnd: usize) {
    let Some((title, (cw, ch), fill, full)) = with(hwnd, |w| {
        (top_level(w) && (w.visible || w.external) && w.surface.is_none()).then(|| (w.text.clone(), w.client, fill_colour(w.class.brush), w.fullscreen))
    }).flatten() else { return };
    let Some(surface) = Surface::create(hwnd, &title, cw.max(1), ch.max(1), fill).map(Arc::new) else { return };
    if full { surface.set_fullscreen(true); }
    if with(hwnd, |w| w.external) == Some(true) { surface.set_external(true); }
    let frame = with(hwnd, |w| { w.surface = Some(surface.clone()); w.frame.as_ref().map(|f| (f.pixels.clone(), f.width, f.height)) }).flatten();
    if let Some((pixels, fw, fh)) = frame { surface.present(&pixels, fw, fh); }
}

pub extern "win64" fn show(hwnd: usize, cmd: i32) -> i32 {
    let visible = cmd != 0;
    let Some(was) = with(hwnd, |w| {
        let was = w.visible;
        w.visible = visible;
        if visible { w.style |= WS_VISIBLE; w.paint = true; } else { w.style &= !WS_VISIBLE; }
        was
    }) else { return invalid() as i32 };
    if was != visible {
        call(hwnd, WM_SHOWWINDOW, visible as usize, 0);
    }
    if visible {
        ensure_surface(hwnd);
        // Headless windows never receive a compositor focus event.
        let top = with(hwnd, |w| top_level(w)).unwrap_or(false);
        if top && input::FOCUS.compare_exchange(0, hwnd, Ordering::Relaxed, Ordering::Relaxed).is_ok() {
            call(hwnd, 0x1c, 1, 0); // WM_ACTIVATEAPP
            call(hwnd, 6, 1, 0);    // WM_ACTIVATE
            call(hwnd, 7, 0, 0);    // WM_SETFOCUS
        }
    } else {
        let surface = with(hwnd, |w| if w.external { None } else { w.surface.take() }).flatten();
        drop(surface);
    }
    if let Some(tid) = owner(hwnd) { queue::wake(tid); }
    was as i32
}

/// Applies a new window rectangle, informing the window and the compositor.
fn apply_rect(hwnd: usize, rect: [i32; 4], notify: bool) {
    let Some((old_client, new_client, old_origin, origin, surface, full_change)) = with(hwnd, |w| {
        let old_client = w.client;
        let old_origin = client_origin(w);
        w.rect = rect;
        let nc = nonclient(w.style, w.ex_style, !top_level(w));
        w.client = ((rect[2] - rect[0] - nc[0] - nc[2]).max(0), (rect[3] - rect[1] - nc[1] - nc[3]).max(0));
        // A borderless window covering the monitor is fullscreen.
        let (mw, mh) = (crate::display::WIDTH, crate::display::HEIGHT);
        let full = top_level(w) && w.style & WS_CAPTION != WS_CAPTION && rect[0] <= 0 && rect[1] <= 0 && rect[2] >= mw && rect[3] >= mh;
        let change = (full != w.fullscreen).then_some(full);
        w.fullscreen = full;
        w.paint = true;
        (old_client, w.client, old_origin, client_origin(w), w.surface.clone(), change)
    }) else { return };
    if let Some(s) = &surface {
        if let Some(full) = full_change { s.set_fullscreen(full); }
        if new_client != old_client && full_change != Some(true) { s.resize(new_client.0, new_client.1); }
    }
    if notify && new_client != old_client { queue::send(hwnd, WM_SIZE, 0, pack(new_client.0, new_client.1)); }
    if notify && origin != old_origin { queue::send(hwnd, WM_MOVE, 0, pack(origin.0, origin.1)); }
}

#[allow(clippy::too_many_arguments)]
pub extern "win64" fn set_pos(hwnd: usize, _after: usize, x: i32, y: i32, cx: i32, cy: i32, flags: u32) -> i32 {
    const SWP_NOSIZE: u32 = 1;
    const SWP_NOMOVE: u32 = 2;
    const SWP_SHOWWINDOW: u32 = 0x40;
    const SWP_HIDEWINDOW: u32 = 0x80;
    let Some(r) = with(hwnd, |w| w.rect) else { return invalid() as i32 };
    let (x, y) = if flags & SWP_NOMOVE != 0 { (r[0], r[1]) } else { (x, y) };
    let (cx, cy) = if flags & SWP_NOSIZE != 0 { (r[2] - r[0], r[3] - r[1]) } else { (cx.max(0), cy.max(0)) };
    apply_rect(hwnd, [x, y, x + cx, y + cy], true);
    if flags & SWP_SHOWWINDOW != 0 { show(hwnd, 5); }
    if flags & SWP_HIDEWINDOW != 0 { show(hwnd, 0); }
    1
}
pub extern "win64" fn move_window(hwnd: usize, x: i32, y: i32, w: i32, h: i32, _repaint: i32) -> i32 {
    set_pos(hwnd, 0, x, y, w, h, 4)
}

/// From the Wayland thread: the compositor chose a client size.
pub fn configured(hwnd: usize, width: i32, height: i32, flags: i32) {
    let changed = with(hwnd, |w| {
        if w.client == (width, height) { return false; }
        let nc = nonclient(w.style, w.ex_style, false);
        w.client = (width, height);
        w.rect[2] = w.rect[0] + nc[0] + width + nc[2];
        w.rect[3] = w.rect[1] + nc[1] + height + nc[3];
        w.paint = true;
        true
    }).unwrap_or(false);
    if changed {
        let kind = if flags & 1 != 0 { 2 } else { 0 }; // SIZE_MAXIMIZED or SIZE_RESTORED
        queue::post(hwnd, WM_SIZE, kind, pack(width, height));
    }
}

pub unsafe extern "win64" fn client_rect(hwnd: usize, out: *mut [i32; 4]) -> i32 {
    if out.is_null() { set_last_error(87); return 0; }
    let Some((cw, ch)) = with(hwnd, |w| w.client) else {
        if hwnd == crate::display::DESKTOP { *out = [0, 0, crate::display::WIDTH, crate::display::HEIGHT]; return 1; }
        return invalid() as i32;
    };
    *out = [0, 0, cw, ch];
    1
}
pub unsafe extern "win64" fn window_rect(hwnd: usize, out: *mut [i32; 4]) -> i32 {
    if out.is_null() { set_last_error(87); return 0; }
    let Some(r) = with(hwnd, |w| w.rect) else {
        if hwnd == crate::display::DESKTOP { *out = [0, 0, crate::display::WIDTH, crate::display::HEIGHT]; return 1; }
        return invalid() as i32;
    };
    *out = r;
    1
}
pub unsafe extern "win64" fn client_to_screen_api(hwnd: usize, p: *mut [i32; 2]) -> i32 {
    if p.is_null() || !exists(hwnd) { return 0; }
    let (x, y) = client_to_screen(hwnd, (*p)[0], (*p)[1]);
    *p = [x, y];
    1
}
pub unsafe extern "win64" fn screen_to_client_api(hwnd: usize, p: *mut [i32; 2]) -> i32 {
    if p.is_null() || !exists(hwnd) { return 0; }
    let (ox, oy) = client_to_screen(hwnd, 0, 0);
    *p = [(*p)[0] - ox, (*p)[1] - oy];
    1
}
pub unsafe extern "win64" fn placement(hwnd: usize, out: *mut u32) -> i32 {
    if out.is_null() || *out != 44 { set_last_error(87); return 0; }
    let Some(rect) = with(hwnd, |w| w.rect) else { return invalid() as i32 };
    let data = [44u32, 0, 1, u32::MAX, u32::MAX, u32::MAX, u32::MAX];
    std::ptr::copy_nonoverlapping(data.as_ptr(), out, 7);
    std::ptr::copy_nonoverlapping(rect.as_ptr().cast(), out.add(7), 4);
    1
}
pub unsafe extern "win64" fn thread_process(hwnd: usize, pid: *mut u32) -> u32 {
    let Some(tid) = owner(hwnd) else { return invalid() as u32 };
    if !pid.is_null() { *pid = tux_kernel::kernel32::win_get_current_process_id(); }
    tid
}

// --- Window data --------------------------------------------------------------
fn get_long(hwnd: usize, index: i32, size: usize) -> isize {
    with(hwnd, |w| match index {
        -4 => w.proc_ as isize,
        -6 => w.instance as isize,
        -8 => w.parent as isize,
        -12 => w.id,
        -16 => (w.style | if w.visible { WS_VISIBLE } else { 0 }) as i32 as isize,
        -20 => w.ex_style as i32 as isize,
        -21 => w.user_data,
        i if i >= 0 && i as usize + size <= w.extra.len() => {
            let b = &w.extra[i as usize..i as usize + size];
            if size == 8 { isize::from_le_bytes(b.try_into().unwrap()) } else { i32::from_le_bytes(b.try_into().unwrap()) as isize }
        }
        _ => { set_last_error(1413); 0 }
    }).unwrap_or_else(|| invalid() as isize)
}
fn set_long(hwnd: usize, index: i32, value: isize, size: usize) -> isize {
    let value = if size == 4 { value as i32 as isize } else { value };
    let r = with(hwnd, |w| match index {
        -4 => std::mem::replace(&mut w.proc_, value as usize) as isize,
        -6 => std::mem::replace(&mut w.instance, value as usize) as isize,
        -12 => std::mem::replace(&mut w.id, value),
        -16 => {
            w.visible = value as u32 & WS_VISIBLE != 0;
            std::mem::replace(&mut w.style, value as u32 & !WS_VISIBLE) as i32 as isize
        }
        -20 => std::mem::replace(&mut w.ex_style, value as u32) as i32 as isize,
        -21 => std::mem::replace(&mut w.user_data, value),
        i if i >= 0 && i as usize + size <= w.extra.len() => {
            let range = i as usize..i as usize + size;
            let old = if size == 8 { isize::from_le_bytes(w.extra[range.clone()].try_into().unwrap()) }
                      else { i32::from_le_bytes(w.extra[range.clone()].try_into().unwrap()) as isize };
            w.extra[range].copy_from_slice(&value.to_le_bytes()[..size]);
            old
        }
        _ => { set_last_error(1413); 0 }
    });
    r.unwrap_or_else(|| invalid() as isize)
}
pub extern "win64" fn get_long_ptr(hwnd: usize, index: i32) -> isize { get_long(hwnd, index, 8) }
pub extern "win64" fn set_long_ptr(hwnd: usize, index: i32, value: isize) -> isize { set_long(hwnd, index, value, 8) }
pub extern "win64" fn get_long32(hwnd: usize, index: i32) -> i32 { get_long(hwnd, index, 4) as i32 }
pub extern "win64" fn set_long32(hwnd: usize, index: i32, value: i32) -> i32 { set_long(hwnd, index, value as isize, 4) as i32 }

pub extern "win64" fn is_window(hwnd: usize) -> i32 { exists(hwnd) as i32 }
pub extern "win64" fn is_visible(hwnd: usize) -> i32 { with(hwnd, |w| w.visible).unwrap_or(false) as i32 }
pub extern "win64" fn is_enabled(hwnd: usize) -> i32 { with(hwnd, |w| w.enabled).unwrap_or(false) as i32 }
pub extern "win64" fn enable(hwnd: usize, on: i32) -> i32 { with(hwnd, |w| !std::mem::replace(&mut w.enabled, on != 0)).unwrap_or(false) as i32 }
pub extern "win64" fn parent_of(hwnd: usize) -> usize { with(hwnd, |w| w.parent).unwrap_or(0) }
pub extern "win64" fn is_child_api(parent: usize, hwnd: usize) -> i32 { is_child(parent, hwnd) as i32 }
pub extern "win64" fn is_zoomed(hwnd: usize) -> i32 { with(hwnd, |w| w.fullscreen).unwrap_or(false) as i32 }
pub extern "win64" fn is_iconic(_hwnd: usize) -> i32 { 0 }
pub fn track_leave(hwnd: usize) -> bool { with(hwnd, |w| w.track_leave = true).is_some() }

pub unsafe extern "win64" fn get_text_w(hwnd: usize, buf: *mut u16, max: i32) -> i32 {
    queue::send(hwnd, WM_GETTEXT, max.max(0) as usize, buf as isize) as i32
}
pub extern "win64" fn get_text_length_w(hwnd: usize) -> i32 { queue::send(hwnd, WM_GETTEXTLENGTH, 0, 0) as i32 }
pub extern "win64" fn set_text_w(hwnd: usize, text: *const u16) -> i32 { queue::send(hwnd, WM_SETTEXT, 0, text as isize) as i32 }
pub extern "win64" fn set_text_a(hwnd: usize, text: *const i8) -> i32 {
    // An ANSI caller on a Unicode window: convert before sending.
    if is_unicode(hwnd) {
        let wide: Vec<u16> = unsafe { text_a(text as usize) }.encode_utf16().chain([0]).collect();
        return queue::send(hwnd, WM_SETTEXT, 0, wide.as_ptr() as isize) as i32;
    }
    queue::send(hwnd, WM_SETTEXT, 0, text as isize) as i32
}

// --- Painting -----------------------------------------------------------------
pub extern "win64" fn invalidate(hwnd: usize, _rect: usize, _erase: i32) -> i32 {
    if hwnd == 0 { return 1; }
    match with(hwnd, |w| { w.paint = true; w.tid }) {
        Some(tid) => { queue::wake(tid); 1 }
        None => invalid() as i32,
    }
}
pub extern "win64" fn validate(hwnd: usize, _rect: usize) -> i32 { with(hwnd, |w| w.paint = false).is_some() as i32 }
pub extern "win64" fn update(hwnd: usize) -> i32 {
    if with(hwnd, |w| w.paint && w.visible) == Some(true) { queue::send(hwnd, queue::WM_PAINT, 0, 0); }
    exists(hwnd) as i32
}
pub extern "win64" fn get_dc(hwnd: usize) -> usize { hwnd | DC_TAG }
pub extern "win64" fn release_dc(_hwnd: usize, _hdc: usize) -> i32 { 1 }
pub unsafe extern "win64" fn begin_paint(hwnd: usize, ps: *mut u8) -> usize {
    let Some((cw, ch)) = with(hwnd, |w| { w.paint = false; w.client }) else { return invalid() };
    if !ps.is_null() {
        std::ptr::write_bytes(ps, 0, 72);
        (ps as *mut usize).write_unaligned(get_dc(hwnd));
        (ps.add(12) as *mut [i32; 4]).write_unaligned([0, 0, cw, ch]);
    }
    get_dc(hwnd)
}
pub extern "win64" fn end_paint(_hwnd: usize, _ps: usize) -> i32 { 1 }

/// Draws a DIB into the window's client image and shows it (GDI StretchDIBits).
/// Supports 32 and 24 bits per pixel, uncompressed, with nearest-neighbour scaling.
#[allow(clippy::too_many_arguments)]
pub unsafe extern "win64" fn stretch_dibits(hdc: usize, dx: i32, dy: i32, dw: i32, dh: i32, sx: i32, sy: i32,
                                            sw: i32, sh: i32, bits: *const u8, info: *const u8, _usage: u32, _rop: u32) -> i32 {
    let hwnd = hdc & !DC_TAG;
    if bits.is_null() || info.is_null() || hdc & DC_TAG == 0 { return 0; }
    let width = (info.add(4) as *const i32).read_unaligned();
    let height = (info.add(8) as *const i32).read_unaligned();
    let bpp = (info.add(14) as *const u16).read_unaligned();
    let compression = (info.add(16) as *const u32).read_unaligned();
    if !matches!(bpp, 24 | 32) || !matches!(compression, 0 | 3) || width <= 0 || height == 0 || sw <= 0 || sh <= 0 {
        return 0;
    }
    let rows = height.abs();
    let stride = ((width as usize * bpp as usize / 8) + 3) & !3;
    let src = |x: i32, y: i32| -> u32 {
        let row = if height > 0 { rows - 1 - y } else { y };
        let p = bits.add(row as usize * stride + x as usize * (bpp as usize / 8));
        (*p as u32) | (*p.add(1) as u32) << 8 | (*p.add(2) as u32) << 16
    };
    let Some(surface) = with(hwnd, |w| {
        let (cw, ch) = w.client;
        let frame = w.frame.get_or_insert_with(|| Frame { pixels: Vec::new(), width: 0, height: 0 });
        if (frame.width, frame.height) != (cw, ch) {
            frame.pixels = vec![fill_colour(w.class.brush); (cw.max(0) * ch.max(0)) as usize];
            frame.width = cw;
            frame.height = ch;
        }
        for y in dy.max(0)..(dy + dh.abs()).min(ch) {
            for x in dx.max(0)..(dx + dw.abs()).min(cw) {
                let ux = sx + (x - dx) * sw / dw.abs().max(1);
                let uy = sy + (y - dy) * sh / dh.abs().max(1);
                if (0..width).contains(&ux) && (0..rows).contains(&uy) {
                    frame.pixels[(y * cw + x) as usize] = src(ux, uy);
                }
            }
        }
        w.surface.clone().map(|s| (s, frame.pixels.clone(), cw, ch))
    }) else { return 0 };
    if let Some((s, pixels, cw, ch)) = surface { s.present(&pixels, cw, ch); }
    sh
}
#[allow(clippy::too_many_arguments)]
pub unsafe extern "win64" fn set_dibits_to_device(hdc: usize, dx: i32, dy: i32, w: u32, h: u32, sx: i32, sy: i32,
                                                  _start: u32, _lines: u32, bits: *const u8, info: *const u8, usage: u32) -> i32 {
    stretch_dibits(hdc, dx, dy, w as i32, h as i32, sx, sy, w as i32, h as i32, bits, info, usage, 0xcc0020)
}

// --- Native handles for graphics APIs -------------------------------------------
/// Host window behind an HWND, for vkCreateWaylandSurfaceKHR / vkCreateXlibSurfaceKHR.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum NativeWindow {
    Wayland { display: usize, surface: usize },
    X11 { display: usize, window: u64 },
}

/// Hands the window's surface to a swapchain. UPP then stops drawing into it, and
/// the surface exists from now on even while the window is hidden. None when headless.
#[allow(dead_code)]
pub fn native_window(hwnd: usize) -> Option<NativeWindow> {
    with(hwnd, |w| w.external = true)?;
    ensure_surface(hwnd);
    let surface = with(hwnd, |w| w.surface.clone()).flatten()?;
    surface.set_external(true);
    Some(surface.native())
}
/// Gives the surface back to UPP's own drawing (StretchDIBits, background fill).
#[allow(dead_code)]
pub fn release_native_window(hwnd: usize) {
    if let Some(s) = with(hwnd, |w| { w.external = false; w.surface.clone() }).flatten() {
        s.set_external(false);
    }
}
/// A window that has a surface on screen, for injected test input.
pub fn shown_window() -> Option<usize> {
    STATE.lock().unwrap().windows.iter().find(|(_, w)| w.surface.is_some()).map(|(h, _)| *h)
}
/// Current client area size in pixels.
#[allow(dead_code)]
pub fn client_size(hwnd: usize) -> Option<(i32, i32)> { with(hwnd, |w| w.client) }
