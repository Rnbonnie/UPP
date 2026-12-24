//! Makes vulkan-1.dll loadable and points d3d11/dxgi/d3d12 at DXVK and vkd3d-proton.
//!
//! LoadLibrary/GetProcAddress/GetModuleHandle/FreeLibrary are wrapped here and
//! delegate everything except vulkan-1.dll to the next implementation in the chain
//! (gameinput.rs today, the kernel otherwise). The Windows builds of DXVK and
//! vkd3d-proton are ordinary PE DLLs: the module manager maps them from the extra
//! search directories returned by `search_dirs` (see tools/fetch-dxvk.sh).
use std::{
    ffi::CStr,
    path::PathBuf,
    sync::{
        atomic::{AtomicBool, Ordering},
        LazyLock,
    },
};
use tux_kernel::registry::normalize_dll_name;

/// Synthetic HMODULE for vulkan-1.dll, outside every mapped image.
pub const MODULE: usize = 0x7ffe_00f2_0000;
static LOADED: AtomicBool = AtomicBool::new(false);

fn is_vulkan(name: &str) -> bool { normalize_dll_name(name) == "vulkan-1.dll" }

/// Directories searched after the package folder for d3d11.dll, dxgi.dll, d3d12.dll...
/// UPP_DXVK_DIR / UPP_VKD3D_DIR override the defaults; UPP_D3D=0 disables both and
/// UPP_D3D12=0 hides d3d12.dll, so titles that probe D3D12 first fall back to D3D11.
pub fn search_dirs() -> Vec<PathBuf> {
    if matches!(std::env::var("UPP_D3D").as_deref(), Ok("0" | "off")) {
        return Vec::new();
    }
    let cache = std::env::var_os("XDG_CACHE_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".cache")))
        .map(|c| c.join("upp"));
    let dir = |var: &str, name: &str| {
        std::env::var_os(var).map(PathBuf::from).or_else(|| cache.as_ref().map(|c| c.join(name).join("x64")))
    };
    let mut dirs = vec![dir("UPP_DXVK_DIR", "dxvk")];
    if !matches!(std::env::var("UPP_D3D12").as_deref(), Ok("0" | "off")) {
        dirs.push(dir("UPP_VKD3D_DIR", "vkd3d-proton"));
    }
    dirs.into_iter().flatten().filter(|d| d.is_dir()).collect()
}

/// Next LoadLibrary* / GetProcAddress / FreeLibrary in the chain.
struct Next {
    load_w: usize,
    load_a: usize,
    load_ex_w: usize,
    load_ex_a: usize,
    proc_address: usize,
    free: usize,
}
static NEXT: LazyLock<Next> = LazyLock::new(|| {
    use tux_kernel::{extra, kernel32};
    let next = |name: &str, default: usize| crate::gameinput::lookup("kernel32.dll", name).unwrap_or(default);
    Next {
        load_w: next("LoadLibraryW", extra::win_load_library_w as *const () as usize),
        load_a: next("LoadLibraryA", extra::win_load_library_a as *const () as usize),
        load_ex_w: next("LoadLibraryExW", extra::win_load_library_ex_w as *const () as usize),
        load_ex_a: next("LoadLibraryExA", extra::win_load_library_ex_a as *const () as usize),
        proc_address: next("GetProcAddress", kernel32::win_get_proc_address as *const () as usize),
        free: next("FreeLibrary", extra::win_free_library as *const () as usize),
    }
});

fn vulkan_module() -> usize {
    if super::available() {
        LOADED.store(true, Ordering::Relaxed);
        MODULE
    } else {
        tux_abi::set_last_error(126); // ERROR_MOD_NOT_FOUND
        0
    }
}
unsafe fn wide(name: *const u16) -> Option<String> { (!name.is_null()).then(|| tux_kernel::extra::read_utf16(name)) }
unsafe fn narrow(name: *const i8) -> Option<String> { (!name.is_null()).then(|| CStr::from_ptr(name).to_string_lossy().into_owned()) }

unsafe extern "win64" fn load_w(name: *const u16) -> usize {
    if wide(name).is_some_and(|n| is_vulkan(&n)) { return vulkan_module(); }
    std::mem::transmute::<usize, unsafe extern "win64" fn(*const u16) -> usize>(NEXT.load_w)(name)
}
unsafe extern "win64" fn load_a(name: *const i8) -> usize {
    if narrow(name).is_some_and(|n| is_vulkan(&n)) { return vulkan_module(); }
    std::mem::transmute::<usize, unsafe extern "win64" fn(*const i8) -> usize>(NEXT.load_a)(name)
}
unsafe extern "win64" fn load_ex_w(name: *const u16, file: usize, flags: u32) -> usize {
    if wide(name).is_some_and(|n| is_vulkan(&n)) { return vulkan_module(); }
    std::mem::transmute::<usize, unsafe extern "win64" fn(*const u16, usize, u32) -> usize>(NEXT.load_ex_w)(name, file, flags)
}
unsafe extern "win64" fn load_ex_a(name: *const i8, file: usize, flags: u32) -> usize {
    if narrow(name).is_some_and(|n| is_vulkan(&n)) { return vulkan_module(); }
    std::mem::transmute::<usize, unsafe extern "win64" fn(*const i8, usize, u32) -> usize>(NEXT.load_ex_a)(name, file, flags)
}
unsafe extern "win64" fn proc_address(module: usize, name: usize) -> usize {
    if crate::call_trace::enabled() && name >= 0x10000 {
        eprintln!("[upp] GetProcAddress({module:#x}, {:?})", CStr::from_ptr(name as *const i8));
    }
    if module != MODULE {
        return std::mem::transmute::<usize, unsafe extern "win64" fn(usize, usize) -> usize>(NEXT.proc_address)(module, name);
    }
    let symbol = (name >= 0x10000).then(|| CStr::from_ptr(name as *const i8).to_str().ok()).flatten();
    match symbol.and_then(super::export) {
        Some(f) => f,
        None => {
            tux_abi::set_last_error(127); // ERROR_PROC_NOT_FOUND
            0
        }
    }
}
unsafe extern "win64" fn free(module: usize) -> i32 {
    if module == MODULE { return 1; }
    std::mem::transmute::<usize, unsafe extern "win64" fn(usize) -> i32>(NEXT.free)(module)
}
unsafe extern "win64" fn module_handle_w(name: *const u16) -> usize {
    if LOADED.load(Ordering::Relaxed) && wide(name).is_some_and(|n| is_vulkan(&n)) { return MODULE; }
    tux_kernel::kernel32::win_get_module_handle_w(name)
}
unsafe extern "win64" fn module_handle_a(name: *const i8) -> usize {
    if LOADED.load(Ordering::Relaxed) && narrow(name).is_some_and(|n| is_vulkan(&n)) { return MODULE; }
    tux_kernel::kernel32::win_get_module_handle_a(name)
}

// --- Environment for DXVK / vkd3d-proton ------------------------------------------------
/// Guest folder for vkd3d-proton's shader cache (also created on the host side).
const VKD3D_CACHE: &str = r"C:\Users\Player\AppData\Local\UPP\vkd3d-proton";

/// The guest environment is synthetic (environment.rs). DXVK_* and VKD3D_* variables are
/// configuration, not credentials, so they pass through from the host. Defaults keep
/// both libraries from writing logs or caches into the package folder.
fn graphics_variable(name: &str) -> Option<String> {
    let upper = name.to_ascii_uppercase();
    if !upper.starts_with("DXVK_") && !upper.starts_with("VKD3D_") {
        return None;
    }
    if let Some(v) = std::env::var_os(&upper) {
        return Some(v.to_string_lossy().into_owned());
    }
    match upper.as_str() {
        "DXVK_LOG_PATH" => Some("none".into()),
        "VKD3D_SHADER_CACHE_PATH" => {
            let _ = std::fs::create_dir_all(tux_kernel::vfs::resolve_guest_path(VKD3D_CACHE, false));
            Some(VKD3D_CACHE.into())
        }
        _ => None,
    }
}
static NEXT_ENV: LazyLock<(usize, usize)> = LazyLock::new(|| {
    let next = |name| crate::environment::lookup("kernel32.dll", name).expect("environment.rs provides it");
    (next("GetEnvironmentVariableA"), next("GetEnvironmentVariableW"))
});
/// Standard GetEnvironmentVariable result for a value we provide.
unsafe fn env_result<T: Copy>(value: &[T], zero: T, buf: *mut T, size: u32) -> u32 {
    if (size as usize) <= value.len() || buf.is_null() {
        return value.len() as u32 + 1;
    }
    std::ptr::copy_nonoverlapping(value.as_ptr(), buf, value.len());
    *buf.add(value.len()) = zero;
    value.len() as u32
}
unsafe extern "win64" fn env_a(name: *const i8, buf: *mut u8, size: u32) -> u32 {
    if let Some(v) = narrow(name).and_then(|n| graphics_variable(&n)) {
        return env_result(v.as_bytes(), 0, buf, size);
    }
    std::mem::transmute::<usize, unsafe extern "win64" fn(*const i8, *mut u8, u32) -> u32>(NEXT_ENV.0)(name, buf, size)
}
unsafe extern "win64" fn env_w(name: *const u16, buf: *mut u16, size: u32) -> u32 {
    if let Some(v) = wide(name).and_then(|n| graphics_variable(&n)) {
        return env_result(&v.encode_utf16().collect::<Vec<_>>(), 0, buf, size);
    }
    std::mem::transmute::<usize, unsafe extern "win64" fn(*const u16, *mut u16, u32) -> u32>(NEXT_ENV.1)(name, buf, size)
}

/// Loader entry points. Must come before gameinput::lookup and environment::lookup
/// in the resolver chain.
pub fn lookup(dll: &str, name: &str) -> Option<usize> {
    let dll = normalize_dll_name(dll);
    if dll == "vulkan-1.dll" {
        return super::export(name);
    }
    if matches!(dll.as_str(), "kernel32.dll" | "kernelbase.dll") || dll.starts_with("api-ms-win-core-processenvironment-") {
        match name {
            "GetEnvironmentVariableA" => return Some(env_a as *const () as usize),
            "GetEnvironmentVariableW" => return Some(env_w as *const () as usize),
            _ => {}
        }
    }
    if !matches!(dll.as_str(), "kernel32.dll" | "kernelbase.dll") && !dll.starts_with("api-ms-win-core-libraryloader-") {
        return None;
    }
    let f: *const () = match name {
        "LoadLibraryW" => load_w as _,
        "LoadLibraryA" => load_a as _,
        "LoadLibraryExW" => load_ex_w as _,
        "LoadLibraryExA" => load_ex_a as _,
        "GetProcAddress" => proc_address as _,
        "FreeLibrary" => free as _,
        "GetModuleHandleW" => module_handle_w as _,
        "GetModuleHandleA" => module_handle_a as _,
        _ => return None,
    };
    Some(f as usize)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vulkan_dll_names() {
        for n in ["vulkan-1.dll", "VULKAN-1", r"C:\Windows\System32\Vulkan-1.DLL"] {
            assert!(is_vulkan(n), "{n}");
        }
        assert!(!is_vulkan("vulkan.dll") && !is_vulkan("winevulkan.dll"));
    }

    #[test]
    fn graphics_environment() {
        assert_eq!(graphics_variable("PATH"), None);
        assert_eq!(graphics_variable("dxvk_log_path").as_deref(), Some(std::env::var("DXVK_LOG_PATH").as_deref().unwrap_or("none")));
        unsafe {
            let mut buf = [0u8; 16];
            let n = env_a(c"OS".as_ptr(), buf.as_mut_ptr(), 16);
            assert_eq!(&buf[..n as usize], b"Windows_NT");
            let mut small = [0u8; 2];
            if std::env::var_os("DXVK_LOG_PATH").is_none() {
                assert_eq!(env_a(c"DXVK_LOG_PATH".as_ptr(), small.as_mut_ptr(), 2), 5);
            }
        }
    }

    #[test]
    fn other_modules_reach_the_next_loader() {
        unsafe {
            let name: Vec<u16> = "upp-no-such-module.dll".encode_utf16().chain([0]).collect();
            assert_eq!(load_w(name.as_ptr()), 0);
            if super::super::available() {
                let v: Vec<u16> = "vulkan-1.dll".encode_utf16().chain([0]).collect();
                assert_eq!(load_ex_w(v.as_ptr(), 0, 0), MODULE);
                assert_eq!(module_handle_w(v.as_ptr()), MODULE);
                assert_ne!(proc_address(MODULE, c"vkGetInstanceProcAddr".as_ptr() as usize), 0);
                assert_eq!(proc_address(MODULE, c"vkCreateWaylandSurfaceKHR".as_ptr() as usize), 0);
                assert_eq!(free(MODULE), 1);
            }
        }
    }
}
