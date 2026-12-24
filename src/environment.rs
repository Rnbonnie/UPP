//! A small guest environment. Never pass the Linux process's credentials to a PE.
use std::{ffi::CStr, ptr, slice};

fn value(name: &str) -> Option<&'static str> {
    match name.to_ascii_uppercase().as_str() {
        "APPDATA"=>Some(crate::folders::ROAMING),
        "LOCALAPPDATA"=>Some(crate::folders::LOCAL),
        "USERPROFILE"=>Some(crate::folders::PROFILE),
        "SYSTEMROOT" | "WINDIR" => Some(r"C:\Windows"),
        "SYSTEMDRIVE" => Some("C:"),
        "TEMP" | "TMP" => Some(crate::folders::TEMP.trim_end_matches('\\')),
        "OS" => Some("Windows_NT"),
        "PROCESSOR_ARCHITECTURE" => Some("AMD64"),
        _ => None,
    }
}

unsafe fn copy<T: Copy + Default>(value: Option<&[T]>, buf: *mut T, size: u32) -> u32 {
    let Some(value) = value else {
        tux_abi::set_last_error(203); // ERROR_ENVVAR_NOT_FOUND
        return 0;
    };
    let n = value.len();
    if size as usize <= n {
        return (n + 1) as u32;
    }
    if buf.is_null() {
        tux_abi::set_last_error(87);
        return 0;
    }
    ptr::copy_nonoverlapping(value.as_ptr(), buf, n);
    *buf.add(n) = T::default();
    n as u32
}

unsafe extern "win64" fn get_a(name: *const i8, buf: *mut u8, size: u32) -> u32 {
    if name.is_null() {
        tux_abi::set_last_error(87);
        return 0;
    }
    let v = CStr::from_ptr(name).to_str().ok().and_then(value);
    copy(v.map(str::as_bytes), buf, size)
}
unsafe extern "win64" fn get_w(name: *const u16, buf: *mut u16, size: u32) -> u32 {
    if name.is_null() {
        tux_abi::set_last_error(87);
        return 0;
    }
    let mut len = 0;
    while len < 32767 && *name.add(len) != 0 {
        len += 1;
    }
    let key = String::from_utf16_lossy(slice::from_raw_parts(name, len));
    let v = value(&key).map(|s| s.encode_utf16().collect::<Vec<_>>());
    copy(v.as_deref(), buf, size)
}
// The headless host has no legacy input method editor.
extern "win64" fn disable_legacy_ime()->i32{1}

pub fn lookup(dll: &str, symbol: &str) -> Option<usize> {
    if dll.eq_ignore_ascii_case("imm32.dll") && symbol=="ImmDisableLegacyIME"{return Some(disable_legacy_ime as *const () as usize);}
    let dll = tux_kernel::registry::normalize_dll_name(dll);
    if !matches!(dll.as_str(), "kernel32.dll" | "kernelbase.dll")
        && !dll.starts_with("api-ms-win-core-processenvironment-")
    {
        return None;
    }
    match symbol {
        "GetEnvironmentVariableA" => Some(get_a as *const () as usize),
        "GetEnvironmentVariableW" => Some(get_w as *const () as usize),
        _ => None,
    }
}
