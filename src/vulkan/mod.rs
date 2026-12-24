//! vulkan-1.dll for Windows guests, backed by the host Vulkan loader (libvulkan.so.1).
//!
//! Vulkan handles and structures have the same layout for Windows and Linux on x86-64,
//! so most commands only need a calling-convention thunk (thunk.rs, commands.rs).
//! The few commands handled here translate Windows-only parts:
//! * VK_KHR_win32_surface becomes VK_KHR_wayland_surface (or xlib) on the HWND's
//!   native window, and Linux window-system extensions are hidden from the guest;
//! * extensions that pass file descriptors or host callbacks are hidden;
//! * guest allocation callbacks are dropped and debug messenger callbacks are wrapped.
//! DXVK and vkd3d-proton (loader.rs) load this module with LoadLibrary("vulkan-1.dll").
mod commands;
pub mod loader;
pub(crate) mod thread_exit;
mod thunk;
pub mod win32;

use std::{
    collections::HashMap,
    ffi::{c_char, CStr, CString},
    ptr,
    sync::{
        atomic::{AtomicUsize, Ordering},
        LazyLock, Mutex, OnceLock,
    },
};

const VK_SUCCESS: i32 = 0;
const VK_INCOMPLETE: i32 = 5;
const VK_ERROR_INITIALIZATION_FAILED: i32 = -3;
const VK_ERROR_EXTENSION_NOT_PRESENT: i32 = -7;

const STYPE_WAYLAND_SURFACE: u32 = 1_000_006_000;
const STYPE_XLIB_SURFACE: u32 = 1_000_004_000;
const STYPE_DEBUG_REPORT_CALLBACK: u32 = 1_000_011_000;
const STYPE_DEBUG_UTILS_MESSENGER: u32 = 1_000_128_004;

const WIN32_SURFACE: &str = "VK_KHR_win32_surface";
const WAYLAND_SURFACE: &str = "VK_KHR_wayland_surface";
const XLIB_SURFACE: &str = "VK_KHR_xlib_surface";

type Gipa = unsafe extern "sysv64" fn(usize, *const c_char) -> usize;

struct Library {
    handle: usize,
    gipa: Gipa,
}

/// Host Vulkan loader, opened on first use. UPP_VULKAN_LIBRARY overrides the name.
fn library() -> Option<&'static Library> {
    static LIB: OnceLock<Option<Library>> = OnceLock::new();
    LIB.get_or_init(|| unsafe {
        let custom = std::env::var("UPP_VULKAN_LIBRARY").ok();
        let names = custom.iter().map(String::as_str).chain(["libvulkan.so.1", "libvulkan.so"]);
        for name in names {
            let c = CString::new(name).ok()?;
            let handle = libc::dlopen(c.as_ptr(), libc::RTLD_NOW | libc::RTLD_LOCAL);
            if handle.is_null() {
                continue;
            }
            let gipa = libc::dlsym(handle, c"vkGetInstanceProcAddr".as_ptr());
            if !gipa.is_null() {
                return Some(Library { handle: handle as usize, gipa: std::mem::transmute::<*mut libc::c_void, Gipa>(gipa) });
            }
        }
        eprintln!("[upp-vk] host Vulkan loader (libvulkan.so.1) not found");
        None
    })
    .as_ref()
}

/// True when the host has a Vulkan loader, i.e. vulkan-1.dll can be provided.
pub fn available() -> bool { library().is_some() }

/// A live guest instance (the newest). Loader trampolines from it dispatch on any handle.
static INSTANCE: AtomicUsize = AtomicUsize::new(0);
/// All live instances, so INSTANCE can move to another one when it is destroyed.
static INSTANCES: Mutex<Vec<usize>> = Mutex::new(Vec::new());
/// VkSurfaceKHR -> HWND, for Windows-style surface extents.
static SURFACES: LazyLock<Mutex<HashMap<u64, usize>>> = LazyLock::new(Default::default);

/// Host entry point for `name`: instance-level lookup, then the loader's exports.
fn host(name: &CStr) -> usize {
    let Some(lib) = library() else { return 0 };
    let instance = INSTANCE.load(Ordering::Acquire);
    let f = unsafe { (lib.gipa)(instance, name.as_ptr()) };
    if f != 0 { f } else { unsafe { libc::dlsym(lib.handle as *mut _, name.as_ptr()) as usize } }
}
macro_rules! host_fn {
    ($name:literal: fn($($t:ty),*) -> $r:ty) => {{
        let f = host($name);
        (f != 0).then(|| unsafe { std::mem::transmute::<usize, unsafe extern "sysv64" fn($($t),*) -> $r>(f) })
    }};
}

/// Commands whose Windows behaviour differs from a plain thunk.
fn special(name: &str) -> Option<usize> {
    let f: *const () = match name {
        "vkGetInstanceProcAddr" => get_instance_proc_addr as _,
        "vkGetDeviceProcAddr" => get_device_proc_addr as _,
        "vkCreateInstance" => create_instance as _,
        "vkDestroyInstance" => destroy_instance as _,
        "vkEnumerateInstanceExtensionProperties" => instance_extensions as _,
        "vkEnumerateDeviceExtensionProperties" => device_extensions as _,
        "vkCreateWin32SurfaceKHR" => create_win32_surface as _,
        "vkGetPhysicalDeviceWin32PresentationSupportKHR" => win32_presentation_support as _,
        "vkDestroySurfaceKHR" => destroy_surface as _,
        "vkGetPhysicalDeviceSurfaceCapabilitiesKHR" => surface_capabilities as _,
        "vkGetPhysicalDeviceSurfaceCapabilities2KHR" => surface_capabilities2 as _,
        "vkCreateDebugUtilsMessengerEXT" => create_debug_messenger as _,
        "vkCreateSwapchainKHR" => create_swapchain as _,
        "vkQueuePresentKHR" => queue_present as _,
        "vkGetPhysicalDeviceCalibrateableTimeDomainsEXT" => time_domains_ext as _,
        "vkGetPhysicalDeviceCalibrateableTimeDomainsKHR" => time_domains_khr as _,
        "vkGetCalibratedTimestampsEXT" => calibrated_timestamps_ext as _,
        "vkGetCalibratedTimestampsKHR" => calibrated_timestamps_khr as _,
        _ => return None,
    };
    Some(f as usize)
}

/// GetProcAddress(vulkan-1.dll, name) and static imports from vulkan-1.dll.
pub fn export(name: &str) -> Option<usize> {
    library()?;
    if let Some(f) = special(name) {
        return Some(f);
    }
    let c = CString::new(name).ok()?;
    thunk::bind(name, host(&c))
}

unsafe fn text<'a>(p: *const c_char) -> Option<&'a str> {
    if p.is_null() { None } else { CStr::from_ptr(p).to_str().ok() }
}

/// UPP_TRACE_VULKAN=1 logs commands the guest asked for but cannot get.
fn traced(name: &str, f: Option<usize>) -> usize {
    static TRACE: LazyLock<bool> = LazyLock::new(|| std::env::var_os("UPP_TRACE_VULKAN").is_some_and(|v| v == "1"));
    if f.is_none() && *TRACE {
        eprintln!("[upp-vk] {name} unavailable");
    }
    f.unwrap_or(0)
}

unsafe extern "win64" fn get_instance_proc_addr(instance: usize, name: *const c_char) -> usize {
    let (Some(lib), Some(s)) = (library(), text(name)) else { return 0 };
    if let Some(f) = special(s) {
        return f;
    }
    traced(s, thunk::bind(s, (lib.gipa)(instance, name)))
}

unsafe extern "win64" fn get_device_proc_addr(device: usize, name: *const c_char) -> usize {
    let Some(s) = text(name) else { return 0 };
    if s == "vkGetDeviceProcAddr" {
        return get_device_proc_addr as *const () as usize;
    }
    let Some(gdpa) = host_fn!(c"vkGetDeviceProcAddr": fn(usize, *const c_char) -> usize) else { return 0 };
    let direct = gdpa(device, name);
    if direct == 0 {
        return traced(s, None);
    }
    if let Some(f) = special(s) {
        return f;
    }
    // Slots are per command, not per device: prefer the loader's dispatching trampoline.
    let lib = library().unwrap();
    let trampoline = (lib.gipa)(INSTANCE.load(Ordering::Acquire), name);
    traced(s, thunk::bind(s, if trampoline != 0 { trampoline } else { direct }))
}

// --- Extensions -----------------------------------------------------------------------
const EXT_SIZE: usize = 260; // VkExtensionProperties: char[256] name + u32 specVersion

fn ext_name(e: &[u8; EXT_SIZE]) -> &str {
    let end = e[..256].iter().position(|&b| b == 0).unwrap_or(256);
    std::str::from_utf8(&e[..end]).unwrap_or("")
}
fn make_ext(name: &str, version: u32) -> [u8; EXT_SIZE] {
    let mut e = [0u8; EXT_SIZE];
    e[..name.len()].copy_from_slice(name.as_bytes());
    e[256..].copy_from_slice(&version.to_le_bytes());
    e
}

/// Instance extensions visible to a Windows guest.
fn guest_instance_extension(name: &str) -> bool {
    !matches!(
        name,
        WAYLAND_SURFACE | XLIB_SURFACE | "VK_KHR_xcb_surface" | "VK_EXT_acquire_xlib_display"
            | "VK_EXT_debug_report" | "VK_LUNARG_direct_driver_loading"
    )
}
/// Device extensions visible to a Windows guest: no POSIX handles or host callbacks.
fn guest_device_extension(name: &str) -> bool {
    !(name.ends_with("_fd")
        || name.starts_with("VK_ANDROID_")
        || matches!(
            name,
            "VK_EXT_external_memory_dma_buf" | "VK_EXT_device_memory_report" | "VK_EXT_physical_device_drm"
                | "VK_EXT_queue_family_foreign" | "VK_EXT_image_drm_format_modifier"
        ))
}

/// Calls a Vulkan enumeration function until the list is complete.
unsafe fn enumerate(mut call: impl FnMut(*mut u32, *mut [u8; EXT_SIZE]) -> i32) -> Result<Vec<[u8; EXT_SIZE]>, i32> {
    loop {
        let mut n = 0u32;
        let r = call(&mut n, ptr::null_mut());
        if r != VK_SUCCESS {
            return Err(r);
        }
        let mut v = vec![[0u8; EXT_SIZE]; n as usize];
        let r = call(&mut n, v.as_mut_ptr());
        if r == VK_SUCCESS {
            v.truncate(n as usize);
            return Ok(v);
        }
        if r != VK_INCOMPLETE {
            return Err(r);
        }
    }
}

/// Standard two-call output for a list the bridge computed.
unsafe fn write_list(list: &[[u8; EXT_SIZE]], count: *mut u32, out: *mut [u8; EXT_SIZE]) -> i32 {
    if count.is_null() {
        return VK_ERROR_INITIALIZATION_FAILED;
    }
    if out.is_null() {
        *count = list.len() as u32;
        return VK_SUCCESS;
    }
    let n = (*count as usize).min(list.len());
    ptr::copy_nonoverlapping(list.as_ptr(), out, n);
    *count = n as u32;
    if n < list.len() { VK_INCOMPLETE } else { VK_SUCCESS }
}

fn host_instance_extensions() -> Result<Vec<[u8; EXT_SIZE]>, i32> {
    let f = host_fn!(c"vkEnumerateInstanceExtensionProperties": fn(*const c_char, *mut u32, *mut [u8; EXT_SIZE]) -> i32)
        .ok_or(VK_ERROR_INITIALIZATION_FAILED)?;
    unsafe { enumerate(|n, p| f(ptr::null(), n, p)) }
}

/// Host extensions -> guest extensions, adding VK_KHR_win32_surface when a window
/// system surface extension exists.
fn guest_instance_extensions(host: &[[u8; EXT_SIZE]]) -> Vec<[u8; EXT_SIZE]> {
    let names: Vec<&str> = host.iter().map(ext_name).collect();
    let mut list: Vec<_> = host.iter().filter(|e| guest_instance_extension(ext_name(e))).copied().collect();
    if names.contains(&WAYLAND_SURFACE) || names.contains(&XLIB_SURFACE) {
        list.push(make_ext(WIN32_SURFACE, 6));
    }
    list
}

unsafe extern "win64" fn instance_extensions(layer: *const c_char, count: *mut u32, out: *mut [u8; EXT_SIZE]) -> i32 {
    if !layer.is_null() {
        let Some(f) = host_fn!(c"vkEnumerateInstanceExtensionProperties": fn(*const c_char, *mut u32, *mut [u8; EXT_SIZE]) -> i32)
        else { return VK_ERROR_INITIALIZATION_FAILED };
        return f(layer, count, out);
    }
    match host_instance_extensions() {
        Ok(host) => write_list(&guest_instance_extensions(&host), count, out),
        Err(r) => r,
    }
}

unsafe extern "win64" fn device_extensions(pd: usize, layer: *const c_char, count: *mut u32, out: *mut [u8; EXT_SIZE]) -> i32 {
    let Some(f) = host_fn!(c"vkEnumerateDeviceExtensionProperties": fn(usize, *const c_char, *mut u32, *mut [u8; EXT_SIZE]) -> i32)
    else { return VK_ERROR_INITIALIZATION_FAILED };
    match enumerate(|n, p| f(pd, layer, n, p)) {
        Ok(list) => {
            let list: Vec<_> = list.into_iter().filter(|e| guest_device_extension(ext_name(e))).collect();
            write_list(&list, count, out)
        }
        Err(r) => r,
    }
}

// --- Instance -------------------------------------------------------------------------
/// Removes pNext entries whose callbacks the host cannot call. Returns what to restore.
unsafe fn unlink_callbacks(head: *mut u8) -> Vec<(*mut usize, usize)> {
    let mut undo = Vec::new();
    let mut link = head.add(8) as *mut usize;
    while *link != 0 {
        let node = *link as *mut u8;
        let stype = *(node as *const u32);
        if matches!(stype, STYPE_DEBUG_UTILS_MESSENGER | STYPE_DEBUG_REPORT_CALLBACK) {
            undo.push((link, *link));
            *link = *(node.add(8) as *const usize);
        } else {
            link = node.add(8) as *mut usize;
        }
    }
    undo
}

/// Translates the guest's enabled instance extensions for the host.
fn host_extension_list(guest: &[&str], host: &[&str]) -> Result<Vec<CString>, String> {
    let mut out: Vec<CString> = Vec::new();
    for &name in guest {
        let mapped: Vec<&str> = if name == WIN32_SURFACE {
            [WAYLAND_SURFACE, XLIB_SURFACE].into_iter().filter(|e| host.contains(e)).collect()
        } else {
            vec![name]
        };
        if mapped.is_empty() {
            return Err(name.to_string());
        }
        for m in mapped {
            if !out.iter().any(|c| c.to_bytes() == m.as_bytes()) {
                out.push(CString::new(m).unwrap());
            }
        }
    }
    Ok(out)
}

unsafe extern "win64" fn create_instance(info: *const u8, _alloc: usize, out: *mut usize) -> i32 {
    let Some(create) = host_fn!(c"vkCreateInstance": fn(*const u8, usize, *mut usize) -> i32) else {
        return VK_ERROR_INITIALIZATION_FAILED;
    };
    if info.is_null() {
        return VK_ERROR_INITIALIZATION_FAILED;
    }
    // VkInstanceCreateInfo: enabledExtensionCount @48, ppEnabledExtensionNames @56.
    let mut copy = [0u8; 64];
    ptr::copy_nonoverlapping(info, copy.as_mut_ptr(), 64);
    let n = *(info.add(48) as *const u32) as usize;
    let names = *(info.add(56) as *const *const *const c_char);
    let guest: Vec<&str> = (0..n).filter_map(|i| text(*names.add(i))).collect();
    let host_exts = host_instance_extensions().unwrap_or_default();
    let host_names: Vec<&str> = host_exts.iter().map(ext_name).collect();
    let list = match host_extension_list(&guest, &host_names) {
        Ok(l) => l,
        Err(missing) => {
            eprintln!("[upp-vk] instance extension {missing} has no host equivalent");
            return VK_ERROR_EXTENSION_NOT_PRESENT;
        }
    };
    let ptrs: Vec<*const c_char> = list.iter().map(|c| c.as_ptr()).collect();
    *(copy.as_mut_ptr().add(48) as *mut u32) = ptrs.len() as u32;
    *(copy.as_mut_ptr().add(56) as *mut *const *const c_char) = ptrs.as_ptr();
    let undo = unlink_callbacks(copy.as_mut_ptr());
    let r = create(copy.as_ptr(), 0, out);
    for (link, value) in undo.into_iter().rev() {
        *link = value;
    }
    if r == VK_SUCCESS {
        INSTANCES.lock().unwrap().push(*out);
        INSTANCE.store(*out, Ordering::Release);
    }
    eprintln!("[upp-vk] vkCreateInstance({}) -> {r}", guest.join(" "));
    r
}

unsafe extern "win64" fn destroy_instance(instance: usize, _alloc: usize) {
    let Some(f) = host_fn!(c"vkDestroyInstance": fn(usize, usize) -> ()) else { return };
    {
        let mut live = INSTANCES.lock().unwrap();
        live.retain(|&i| i != instance);
        INSTANCE.store(live.last().copied().unwrap_or(0), Ordering::Release);
    }
    f(instance, 0)
}

// --- Surfaces -------------------------------------------------------------------------
/// vkCreateWin32SurfaceKHR on the host window behind the HWND.
unsafe extern "win64" fn create_win32_surface(instance: usize, info: *const u8, _alloc: usize, out: *mut u64) -> i32 {
    if info.is_null() || out.is_null() {
        return VK_ERROR_INITIALIZATION_FAILED;
    }
    let hwnd = *(info.add(32) as *const usize); // VkWin32SurfaceCreateInfoKHR::hwnd
    let r = match crate::user32::native_window(hwnd) {
        Some(crate::user32::NativeWindow::Wayland { display, surface }) => {
            let Some(f) = host_fn!(c"vkCreateWaylandSurfaceKHR": fn(usize, *const u8, usize, *mut u64) -> i32)
            else { return VK_ERROR_EXTENSION_NOT_PRESENT };
            let ci = native_create_info(STYPE_WAYLAND_SURFACE, display, surface as u64);
            f(instance, ci.as_ptr().cast(), 0, out)
        }
        Some(crate::user32::NativeWindow::X11 { display, window }) => {
            let Some(f) = host_fn!(c"vkCreateXlibSurfaceKHR": fn(usize, *const u8, usize, *mut u64) -> i32)
            else { return VK_ERROR_EXTENSION_NOT_PRESENT };
            let ci = native_create_info(STYPE_XLIB_SURFACE, display, window);
            f(instance, ci.as_ptr().cast(), 0, out)
        }
        None => {
            eprintln!("[upp-vk] window {hwnd:#x} has no native surface (headless or invalid)");
            return VK_ERROR_INITIALIZATION_FAILED;
        }
    };
    if r == VK_SUCCESS {
        SURFACES.lock().unwrap().insert(*out, hwnd);
    }
    eprintln!("[upp-vk] vkCreateWin32SurfaceKHR(hwnd={hwnd:#x}) -> {r}");
    r
}

/// VkWaylandSurfaceCreateInfoKHR and VkXlibSurfaceCreateInfoKHR share one layout:
/// sType, pNext, flags, then display and surface/window.
fn native_create_info(stype: u32, display: usize, window: u64) -> [u64; 5] {
    [stype as u64, 0, 0, display as u64, window]
}

unsafe extern "win64" fn destroy_surface(instance: usize, surface: u64, _alloc: usize) {
    SURFACES.lock().unwrap().remove(&surface);
    if let Some(f) = host_fn!(c"vkDestroySurfaceKHR": fn(usize, u64, usize) -> ()) {
        f(instance, surface, 0)
    }
}

/// Every queue family of a presenting device can present to UPP windows.
extern "win64" fn win32_presentation_support(_pd: usize, _queue_family: u32) -> u32 { 1 }

// Calibrated timestamps. Windows titles and vkd3d-proton's frame pacing ask for
// VK_TIME_DOMAIN_QUERY_PERFORMANCE_COUNTER, which Linux drivers lack. QueryPerformanceCounter
// here is CLOCK_MONOTONIC in nanoseconds (frequency 10^9), so that domain is
// CLOCK_MONOTONIC under another name.
const DOMAIN_CLOCK_MONOTONIC: u32 = 1;
const DOMAIN_QPC: u32 = 3;

type TimeDomainsFn = unsafe extern "sysv64" fn(usize, *mut u32, *mut u32) -> i32;
type TimestampsFn = unsafe extern "sysv64" fn(usize, u32, *const u8, *mut u64, *mut u64) -> i32;

unsafe fn time_domains(f: Option<TimeDomainsFn>, pd: usize, count: *mut u32, out: *mut u32) -> i32 {
    let Some(f) = f else { return -7 }; // VK_ERROR_EXTENSION_NOT_PRESENT
    if count.is_null() {
        return -1;
    }
    let mut n = 0u32;
    let r = f(pd, &mut n, std::ptr::null_mut());
    if r < 0 {
        return r;
    }
    let mut domains = vec![0u32; n as usize];
    let r = f(pd, &mut n, domains.as_mut_ptr());
    if r < 0 {
        return r;
    }
    domains.truncate(n as usize);
    if domains.contains(&DOMAIN_CLOCK_MONOTONIC) && !domains.contains(&DOMAIN_QPC) {
        domains.push(DOMAIN_QPC);
    }
    if out.is_null() {
        *count = domains.len() as u32;
        return 0;
    }
    let take = (*count as usize).min(domains.len());
    std::ptr::copy_nonoverlapping(domains.as_ptr(), out, take);
    *count = take as u32;
    if take < domains.len() { VK_INCOMPLETE } else { 0 }
}
unsafe extern "win64" fn time_domains_ext(pd: usize, count: *mut u32, out: *mut u32) -> i32 {
    time_domains(host_fn!(c"vkGetPhysicalDeviceCalibrateableTimeDomainsEXT": fn(usize, *mut u32, *mut u32) -> i32), pd, count, out)
}
unsafe extern "win64" fn time_domains_khr(pd: usize, count: *mut u32, out: *mut u32) -> i32 {
    time_domains(host_fn!(c"vkGetPhysicalDeviceCalibrateableTimeDomainsKHR": fn(usize, *mut u32, *mut u32) -> i32), pd, count, out)
}

/// VkCalibratedTimestampInfoKHR: sType, pNext, timeDomain at offset 16; 24 bytes.
unsafe fn calibrated_timestamps(f: Option<TimestampsFn>, device: usize, count: u32, infos: *const u8,
                                stamps: *mut u64, deviation: *mut u64) -> i32 {
    let Some(f) = f else { return -7 };
    if infos.is_null() {
        return f(device, count, infos, stamps, deviation);
    }
    let mut copy = std::slice::from_raw_parts(infos, 24 * count as usize).to_vec();
    for info in copy.chunks_mut(24) {
        if u32::from_le_bytes(info[16..20].try_into().unwrap()) == DOMAIN_QPC {
            info[16..20].copy_from_slice(&DOMAIN_CLOCK_MONOTONIC.to_le_bytes());
        }
    }
    f(device, count, copy.as_ptr(), stamps, deviation)
}
unsafe extern "win64" fn calibrated_timestamps_ext(device: usize, count: u32, infos: *const u8, stamps: *mut u64, deviation: *mut u64) -> i32 {
    calibrated_timestamps(host_fn!(c"vkGetCalibratedTimestampsEXT": fn(usize, u32, *const u8, *mut u64, *mut u64) -> i32),
                          device, count, infos, stamps, deviation)
}
unsafe extern "win64" fn calibrated_timestamps_khr(device: usize, count: u32, infos: *const u8, stamps: *mut u64, deviation: *mut u64) -> i32 {
    calibrated_timestamps(host_fn!(c"vkGetCalibratedTimestampsKHR": fn(usize, u32, *const u8, *mut u64, *mut u64) -> i32),
                          device, count, infos, stamps, deviation)
}

/// Wayland leaves currentExtent undefined (0xFFFFFFFF); Windows reports the client size.
unsafe fn windows_extent(surface: u64, caps: *mut u32) {
    if *caps.add(2) != u32::MAX {
        return;
    }
    let Some(hwnd) = SURFACES.lock().unwrap().get(&surface).copied() else { return };
    let Some((w, h)) = crate::user32::client_size(hwnd) else { return };
    // minImageExtent @16, maxImageExtent @24
    *caps.add(2) = (w.max(0) as u32).clamp(*caps.add(4), *caps.add(6));
    *caps.add(3) = (h.max(0) as u32).clamp(*caps.add(5), *caps.add(7));
}

unsafe extern "win64" fn surface_capabilities(pd: usize, surface: u64, caps: *mut u32) -> i32 {
    let Some(f) = host_fn!(c"vkGetPhysicalDeviceSurfaceCapabilitiesKHR": fn(usize, u64, *mut u32) -> i32)
    else { return VK_ERROR_INITIALIZATION_FAILED };
    let r = f(pd, surface, caps);
    if r == VK_SUCCESS {
        windows_extent(surface, caps);
    }
    r
}

unsafe extern "win64" fn surface_capabilities2(pd: usize, info: *const u8, caps: *mut u8) -> i32 {
    let Some(f) = host_fn!(c"vkGetPhysicalDeviceSurfaceCapabilities2KHR": fn(usize, *const u8, *mut u8) -> i32)
    else { return VK_ERROR_INITIALIZATION_FAILED };
    let r = f(pd, info, caps);
    if r == VK_SUCCESS && !info.is_null() {
        // VkPhysicalDeviceSurfaceInfo2KHR::surface @16, VkSurfaceCapabilities2KHR::surfaceCapabilities @16
        windows_extent(*(info.add(16) as *const u64), caps.add(16) as *mut u32);
    }
    r
}

// --- Swapchains (logged: they show how far a title's renderer got) ------------------------
unsafe extern "win64" fn create_swapchain(device: usize, info: *const u8, _alloc: usize, out: *mut u64) -> i32 {
    let Some(f) = host_fn!(c"vkCreateSwapchainKHR": fn(usize, *const u8, usize, *mut u64) -> i32)
    else { return VK_ERROR_INITIALIZATION_FAILED };
    let r = f(device, info, 0, out);
    if !info.is_null() {
        let at = |o: usize| *(info.add(o) as *const u32);
        eprintln!(
            "[upp-vk] vkCreateSwapchainKHR {}x{} format={} images={} present_mode={} -> {r}",
            at(44), at(48), at(36), at(32), at(88)
        );
    }
    r
}

static PRESENTS: AtomicUsize = AtomicUsize::new(0);
unsafe extern "win64" fn queue_present(queue: usize, info: *const u8) -> i32 {
    let Some(f) = host_fn!(c"vkQueuePresentKHR": fn(usize, *const u8) -> i32) else { return VK_ERROR_INITIALIZATION_FAILED };
    let r = f(queue, info);
    let n = PRESENTS.fetch_add(1, Ordering::Relaxed) + 1;
    if n.is_power_of_two() && (n == 1 || n >= 64) || (r < 0) {
        eprintln!("[upp-vk] vkQueuePresentKHR #{n} -> {r}");
    }
    r
}

// --- Debug messengers -----------------------------------------------------------------
/// Guest PFN_vkDebugUtilsMessengerCallbackEXT and its user data.
struct Messenger {
    callback: usize,
    user: usize,
}

unsafe extern "sysv64" fn messenger_trampoline(severity: u32, types: u32, data: usize, user: *const Messenger) -> u32 {
    let m = &*user;
    let f: unsafe extern "win64" fn(u32, u32, usize, usize) -> u32 = std::mem::transmute(m.callback);
    f(severity, types, data, m.user)
}

unsafe extern "win64" fn create_debug_messenger(instance: usize, info: *const u8, _alloc: usize, out: *mut u64) -> i32 {
    let Some(f) = host_fn!(c"vkCreateDebugUtilsMessengerEXT": fn(usize, *const u8, usize, *mut u64) -> i32)
    else { return VK_ERROR_EXTENSION_NOT_PRESENT };
    if info.is_null() {
        return VK_ERROR_INITIALIZATION_FAILED;
    }
    // VkDebugUtilsMessengerCreateInfoEXT: pfnUserCallback @32, pUserData @40.
    let mut copy = [0usize; 6];
    ptr::copy_nonoverlapping(info as *const usize, copy.as_mut_ptr(), 6);
    copy[1] = 0;
    // Messengers live as long as the process; the context is small.
    let ctx = Box::leak(Box::new(Messenger { callback: copy[4], user: copy[5] }));
    copy[4] = messenger_trampoline as *const () as usize;
    copy[5] = ctx as *const Messenger as usize;
    f(instance, copy.as_ptr() as *const u8, 0, out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn instance_extensions_swap_window_systems() {
        let host = [make_ext("VK_KHR_surface", 25), make_ext(WAYLAND_SURFACE, 6), make_ext("VK_EXT_debug_report", 10),
                    make_ext("VK_EXT_debug_utils", 2)];
        let names: Vec<String> = guest_instance_extensions(&host).iter().map(|e| ext_name(e).to_string()).collect();
        assert_eq!(names, ["VK_KHR_surface", "VK_EXT_debug_utils", WIN32_SURFACE]);
        assert!(guest_instance_extensions(&host[..1]).iter().all(|e| ext_name(e) != WIN32_SURFACE));

        let hostn = ["VK_KHR_surface", WAYLAND_SURFACE, XLIB_SURFACE];
        let mapped = host_extension_list(&["VK_KHR_surface", WIN32_SURFACE], &hostn).unwrap();
        let mapped: Vec<_> = mapped.iter().map(|c| c.to_str().unwrap()).collect();
        assert_eq!(mapped, ["VK_KHR_surface", WAYLAND_SURFACE, XLIB_SURFACE]);
        assert_eq!(host_extension_list(&[WIN32_SURFACE], &["VK_KHR_surface"]).unwrap_err(), WIN32_SURFACE);
    }

    #[test]
    fn device_extensions_hide_posix_handles() {
        for hidden in ["VK_KHR_external_memory_fd", "VK_KHR_external_semaphore_fd", "VK_EXT_external_memory_dma_buf",
                       "VK_EXT_device_memory_report"] {
            assert!(!guest_device_extension(hidden), "{hidden}");
        }
        for shown in ["VK_KHR_swapchain", "VK_KHR_external_memory", "VK_EXT_robustness2"] {
            assert!(guest_device_extension(shown), "{shown}");
        }
    }

    #[test]
    fn list_output_follows_two_call_idiom() {
        let list = [make_ext("A", 1), make_ext("B", 2)];
        let mut n = 0;
        unsafe {
            assert_eq!(write_list(&list, &mut n, ptr::null_mut()), VK_SUCCESS);
            assert_eq!(n, 2);
            let mut out = [[0u8; EXT_SIZE]; 2];
            n = 1;
            assert_eq!(write_list(&list, &mut n, out.as_mut_ptr()), VK_INCOMPLETE);
            assert_eq!((n, ext_name(&out[0])), (1, "A"));
        }
    }

    #[test]
    fn debug_callbacks_are_unlinked_and_restored() {
        let mut messenger = [0u8; 48];
        messenger[..4].copy_from_slice(&STYPE_DEBUG_UTILS_MESSENGER.to_le_bytes());
        let mut other = [0u8; 16];
        other[..4].copy_from_slice(&7u32.to_le_bytes());
        other[8..16].copy_from_slice(&(messenger.as_ptr() as usize).to_le_bytes());
        let mut head = [0u8; 64];
        head[8..16].copy_from_slice(&(other.as_ptr() as usize).to_le_bytes());
        unsafe {
            let undo = unlink_callbacks(head.as_mut_ptr());
            assert_eq!(usize::from_le_bytes(other[8..16].try_into().unwrap()), 0);
            for (link, value) in undo {
                *link = value;
            }
        }
        assert_eq!(usize::from_le_bytes(other[8..16].try_into().unwrap()), messenger.as_ptr() as usize);
    }

    /// Runs against the host loader when one exists; instance creation needs no GPU.
    #[test]
    fn host_instance_round_trip() {
        if !available() {
            return;
        }
        unsafe {
            let gipa: unsafe extern "win64" fn(usize, *const c_char) -> usize =
                std::mem::transmute(export("vkGetInstanceProcAddr").unwrap());
            let enum_ext: unsafe extern "win64" fn(*const c_char, *mut u32, *mut [u8; EXT_SIZE]) -> i32 =
                std::mem::transmute(gipa(0, c"vkEnumerateInstanceExtensionProperties".as_ptr()));
            let mut n = 0;
            assert_eq!(enum_ext(ptr::null(), &mut n, ptr::null_mut()), VK_SUCCESS);
            let mut list = vec![[0u8; EXT_SIZE]; n as usize];
            assert_eq!(enum_ext(ptr::null(), &mut n, list.as_mut_ptr()), VK_SUCCESS);
            assert!(list.iter().all(|e| ext_name(e) != WAYLAND_SURFACE));
            let version: unsafe extern "win64" fn(*mut u32) -> i32 =
                std::mem::transmute(gipa(0, c"vkEnumerateInstanceVersion".as_ptr()));
            let mut v = 0;
            assert_eq!(version(&mut v), VK_SUCCESS);
            assert!(v >= 1 << 22);
            // VkInstanceCreateInfo without extensions.
            let mut info = [0u64; 8];
            info[0] = 1;
            let create: unsafe extern "win64" fn(*const u64, usize, *mut usize) -> i32 =
                std::mem::transmute(gipa(0, c"vkCreateInstance".as_ptr()));
            let mut instance = 0;
            if create(info.as_ptr(), 0, &mut instance) != VK_SUCCESS {
                return; // no ICD on this machine
            }
            let enum_pd: unsafe extern "win64" fn(usize, *mut u32, *mut usize) -> i32 =
                std::mem::transmute(gipa(instance, c"vkEnumeratePhysicalDevices".as_ptr()));
            let mut count = 0;
            assert_eq!(enum_pd(instance, &mut count, ptr::null_mut()), VK_SUCCESS);
            assert_eq!(gipa(instance, c"vkGetMemoryWin32HandleKHR".as_ptr()), 0);
            let destroy: unsafe extern "win64" fn(usize, usize) = std::mem::transmute(gipa(instance, c"vkDestroyInstance".as_ptr()));
            destroy(instance, 0);
        }
    }
}
