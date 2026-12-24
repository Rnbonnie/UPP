//! Host window backends (native/upp_wl.c, native/upp_x11.c), chosen once per process:
//! Wayland when a compositor is reachable, else X11 when DISPLAY is set, else headless.
//! `UPP_BACKEND=wayland|x11|headless` (or `UPP_HEADLESS=1`) overrides the choice.
use std::{ffi::CString, path::Path, sync::OnceLock};

#[repr(C)]
pub struct Event {
    pub kind: u32,
    pub window: u64,
    pub a: i32,
    pub b: i32,
    pub c: i32,
    pub code: u32,
    pub utf32: u32,
    pub mods: u32,
}
pub const CONFIGURE: u32 = 1;
pub const CLOSE: u32 = 2;
pub const FOCUS: u32 = 3;
pub const MOTION: u32 = 4;
pub const BUTTON: u32 = 5;
pub const WHEEL: u32 = 6;
pub const KEY: u32 = 7;
pub const LEAVE: u32 = 8;
pub const MOD_CAPS: u32 = 8;
pub const MOD_NUM: u32 = 16;

#[repr(C)]
pub struct Native {
    _private: [u8; 0],
}
type Callback = extern "C" fn(*const Event);
unsafe extern "C" {
    fn upp_wl_connect(cb: Callback) -> i32;
    fn upp_wl_create(id: u64, title: *const i8, w: i32, h: i32, fill: u32) -> *mut Native;
    fn upp_wl_set_title(w: *mut Native, title: *const i8);
    fn upp_wl_set_fullscreen(w: *mut Native, on: i32);
    fn upp_wl_resize(w: *mut Native, width: i32, height: i32);
    fn upp_wl_present(w: *mut Native, pixels: *const u32, width: i32, height: i32, stride: i32);
    fn upp_wl_show_cursor(show: i32);
    fn upp_wl_native(w: *mut Native, display: *mut usize, surface: *mut usize);
    fn upp_wl_set_external(w: *mut Native, on: i32);
    fn upp_wl_destroy(w: *mut Native);

    fn upp_x11_connect(cb: Callback) -> i32;
    fn upp_x11_create(id: u64, title: *const i8, w: i32, h: i32, fill: u32) -> *mut Native;
    fn upp_x11_set_title(w: *mut Native, title: *const i8);
    fn upp_x11_set_fullscreen(w: *mut Native, on: i32);
    fn upp_x11_resize(w: *mut Native, width: i32, height: i32);
    fn upp_x11_present(w: *mut Native, pixels: *const u32, width: i32, height: i32, stride: i32);
    fn upp_x11_show_cursor(show: i32);
    fn upp_x11_native(w: *mut Native, display: *mut usize, window: *mut u64);
    fn upp_x11_set_external(w: *mut Native, on: i32);
    fn upp_x11_destroy(w: *mut Native);
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Kind {
    Wayland,
    X11,
    Headless,
}

fn wayland_reachable() -> bool {
    if std::env::var_os("WAYLAND_SOCKET").is_some() {
        return true;
    }
    let runtime = std::env::var_os("XDG_RUNTIME_DIR");
    match std::env::var_os("WAYLAND_DISPLAY") {
        Some(name) => Path::new(&name).is_absolute() || runtime.is_some(),
        // libwayland falls back to $XDG_RUNTIME_DIR/wayland-0.
        None => runtime.is_some_and(|r| Path::new(&r).join("wayland-0").exists()),
    }
}

/// The preference order for this environment, given UPP_BACKEND and UPP_HEADLESS.
pub fn candidates(env: impl Fn(&str) -> Option<String>, wayland: bool) -> Vec<Kind> {
    if env("UPP_HEADLESS").is_some_and(|v| !v.is_empty()) {
        return vec![];
    }
    let x11 = env("DISPLAY").is_some_and(|v| !v.is_empty());
    match env("UPP_BACKEND").unwrap_or_default().to_ascii_lowercase().as_str() {
        "wayland" => vec![Kind::Wayland],
        "x11" => vec![Kind::X11],
        "headless" | "none" => vec![],
        _ => [(wayland, Kind::Wayland), (x11, Kind::X11)].into_iter().filter(|c| c.0).map(|c| c.1).collect(),
    }
}

static KIND: OnceLock<Kind> = OnceLock::new();

pub fn kind() -> Kind {
    *KIND.get_or_init(|| {
        for candidate in candidates(|k| std::env::var(k).ok(), wayland_reachable()) {
            let rc = unsafe {
                match candidate {
                    Kind::Wayland => upp_wl_connect(super::input::on_event),
                    Kind::X11 => upp_x11_connect(super::input::on_event),
                    Kind::Headless => unreachable!(),
                }
            };
            if rc == 0 {
                return candidate;
            }
            eprintln!("[upp] {candidate:?} unavailable ({rc})");
        }
        eprintln!("[upp] no display server; windows stay headless");
        Kind::Headless
    })
}

fn text(s: &str) -> CString {
    CString::new(s.replace('\0', "")).unwrap_or_default()
}

/// Pointer visibility over guest windows.
pub fn show_cursor(show: bool) {
    match KIND.get() {
        Some(Kind::Wayland) => unsafe { upp_wl_show_cursor(show as i32) },
        Some(Kind::X11) => unsafe { upp_x11_show_cursor(show as i32) },
        _ => {}
    }
}

/// A host toplevel owned by one HWND.
pub struct Surface {
    kind: Kind,
    native: *mut Native,
}
unsafe impl Send for Surface {}
unsafe impl Sync for Surface {}

macro_rules! dispatch {
    ($self:ident, $wl:ident, $x11:ident $(, $arg:expr)*) => {
        unsafe {
            match $self.kind {
                Kind::Wayland => $wl($self.native $(, $arg)*),
                _ => $x11($self.native $(, $arg)*),
            }
        }
    };
}

impl Surface {
    pub fn create(hwnd: usize, title: &str, width: i32, height: i32, fill: u32) -> Option<Surface> {
        let kind = kind();
        let title = text(title);
        let native = unsafe {
            match kind {
                Kind::Wayland => upp_wl_create(hwnd as u64, title.as_ptr(), width, height, fill),
                Kind::X11 => upp_x11_create(hwnd as u64, title.as_ptr(), width, height, fill),
                Kind::Headless => return None,
            }
        };
        (!native.is_null()).then(|| {
            eprintln!("[upp] {kind:?} window {hwnd:#x} {width}x{height}");
            Surface { kind, native }
        })
    }
    /// The host handles a Vulkan surface needs.
    pub fn native(&self) -> super::window::NativeWindow {
        use super::window::NativeWindow;
        let mut display = 0;
        unsafe {
            if self.kind == Kind::Wayland {
                let mut surface = 0;
                upp_wl_native(self.native, &mut display, &mut surface);
                NativeWindow::Wayland { display, surface }
            } else {
                let mut window = 0;
                upp_x11_native(self.native, &mut display, &mut window);
                NativeWindow::X11 { display, window }
            }
        }
    }
    pub fn set_external(&self, on: bool) { dispatch!(self, upp_wl_set_external, upp_x11_set_external, on as i32) }
    pub fn set_title(&self, title: &str) {
        let title = text(title);
        dispatch!(self, upp_wl_set_title, upp_x11_set_title, title.as_ptr())
    }
    pub fn set_fullscreen(&self, on: bool) { dispatch!(self, upp_wl_set_fullscreen, upp_x11_set_fullscreen, on as i32) }
    pub fn resize(&self, width: i32, height: i32) { dispatch!(self, upp_wl_resize, upp_x11_resize, width, height) }
    pub fn present(&self, pixels: &[u32], width: i32, height: i32) {
        if pixels.len() >= (width.max(0) * height.max(0)) as usize {
            dispatch!(self, upp_wl_present, upp_x11_present, pixels.as_ptr(), width, height, width * 4)
        }
    }
}
impl Drop for Surface {
    fn drop(&mut self) { dispatch!(self, upp_wl_destroy, upp_x11_destroy) }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn backend_preference() {
        let env = |pairs: &'static [(&'static str, &'static str)]| move |k: &str| pairs.iter().find(|p| p.0 == k).map(|p| p.1.to_string());
        assert_eq!(candidates(env(&[("DISPLAY", ":0")]), true), [Kind::Wayland, Kind::X11]);
        assert_eq!(candidates(env(&[("DISPLAY", ":0")]), false), [Kind::X11]);
        assert_eq!(candidates(env(&[]), false), []);
        assert_eq!(candidates(env(&[("DISPLAY", ":0"), ("UPP_BACKEND", "X11")]), true), [Kind::X11]);
        assert_eq!(candidates(env(&[("UPP_HEADLESS", "1")]), true), []);
        assert_eq!(candidates(env(&[("UPP_HEADLESS", ""), ("UPP_BACKEND", "headless")]), true), []);
    }
}
