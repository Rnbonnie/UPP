//! FFI to native/upp_wl.c. Without a Wayland session every window stays headless.
use std::{ffi::CString, sync::OnceLock};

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
unsafe extern "C" {
    fn upp_wl_connect(cb: extern "C" fn(*const Event)) -> i32;
    fn upp_wl_create(id: u64, title: *const i8, w: i32, h: i32, fill: u32) -> *mut Native;
    fn upp_wl_set_title(w: *mut Native, title: *const i8);
    fn upp_wl_set_fullscreen(w: *mut Native, on: i32);
    fn upp_wl_resize(w: *mut Native, width: i32, height: i32);
    fn upp_wl_present(w: *mut Native, pixels: *const u32, width: i32, height: i32, stride: i32);
    #[allow(dead_code)]
    fn upp_wl_native(w: *mut Native, display: *mut usize, surface: *mut usize);
    fn upp_wl_set_external(w: *mut Native, on: i32);
    fn upp_wl_destroy(w: *mut Native);
}

/// A toplevel owned by one HWND.
pub struct Surface(*mut Native);
unsafe impl Send for Surface {}
unsafe impl Sync for Surface {}

static CONNECTED: OnceLock<bool> = OnceLock::new();

fn connected() -> bool {
    *CONNECTED.get_or_init(|| {
        if std::env::var_os("WAYLAND_DISPLAY").is_none() || std::env::var_os("UPP_HEADLESS").is_some_and(|v| !v.is_empty()) {
            return false;
        }
        let rc = unsafe { upp_wl_connect(super::input::on_event) };
        if rc != 0 {
            eprintln!("[upp] Wayland unavailable ({rc}); windows stay headless");
        }
        rc == 0
    })
}

fn text(s: &str) -> CString {
    CString::new(s.replace('\0', "")).unwrap_or_default()
}

impl Surface {
    /// (wl_display, wl_surface) pointers.
    #[allow(dead_code)]
    pub fn native(&self) -> (usize, usize) {
        let (mut d, mut s) = (0, 0);
        unsafe { upp_wl_native(self.0, &mut d, &mut s) };
        (d, s)
    }
    pub fn set_external(&self, on: bool) { unsafe { upp_wl_set_external(self.0, on as i32) } }
    pub fn create(hwnd: usize, title: &str, width: i32, height: i32, fill: u32) -> Option<Surface> {
        if !connected() {
            return None;
        }
        let title = text(title);
        let native = unsafe { upp_wl_create(hwnd as u64, title.as_ptr(), width, height, fill) };
        (!native.is_null()).then(|| {
            eprintln!("[upp] Wayland window {hwnd:#x} {width}x{height}");
            Surface(native)
        })
    }
    pub fn set_title(&self, title: &str) {
        let title = text(title);
        unsafe { upp_wl_set_title(self.0, title.as_ptr()) }
    }
    pub fn set_fullscreen(&self, on: bool) { unsafe { upp_wl_set_fullscreen(self.0, on as i32) } }
    pub fn resize(&self, width: i32, height: i32) { unsafe { upp_wl_resize(self.0, width, height) } }
    pub fn present(&self, pixels: &[u32], width: i32, height: i32) {
        if pixels.len() >= (width.max(0) * height.max(0)) as usize {
            unsafe { upp_wl_present(self.0, pixels.as_ptr(), width, height, width * 4) }
        }
    }
}
impl Drop for Surface {
    fn drop(&mut self) { unsafe { upp_wl_destroy(self.0) } }
}
