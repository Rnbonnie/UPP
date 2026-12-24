//! Package identity supplied by the installed app's exported metadata.
use std::{ptr, sync::OnceLock};

static FULL: OnceLock<Vec<u16>> = OnceLock::new();
static FAMILY: OnceLock<Vec<u16>> = OnceLock::new();
/// Application User Model ID: `PackageFamilyName!ApplicationId`.
static AUMID: OnceLock<Vec<u16>> = OnceLock::new();

pub fn set(full: &str, family: &str) {
    for (key, value) in [(&FULL, full), (&FAMILY, family)] {
        if !value.is_empty() {
            let _ = key.set(value.encode_utf16().chain([0]).collect());
        }
    }
}

unsafe fn read(value: &OnceLock<Vec<u16>>, size: *mut u32, buf: *mut u16) -> u32 {
    if size.is_null() {
        return 87;
    }
    let Some(value) = value.get() else {
        return 15700;
    }; // APPMODEL_ERROR_NO_PACKAGE
    let cap = *size as usize;
    if cap != 0 && buf.is_null() {
        return 87;
    }
    *size = value.len() as u32;
    if cap < value.len() {
        return 122;
    } // ERROR_INSUFFICIENT_BUFFER
    ptr::copy_nonoverlapping(value.as_ptr(), buf, value.len());
    0
}

unsafe extern "win64" fn aumid(size: *mut u32, buf: *mut u16) -> u32 {
    if AUMID.get().is_none() {
        if let (Some(family), Some(app)) = (FAMILY.get(), crate::winrt::APP_ID.get()) {
            let family = String::from_utf16_lossy(&family[..family.len() - 1]);
            let _ = AUMID.set(format!("{family}!{app}").encode_utf16().chain([0]).collect());
        }
    }
    match read(&AUMID, size, buf) {
        15700 => 15703, // APPMODEL_ERROR_NO_APPLICATION
        rc => rc,
    }
}
unsafe extern "win64" fn full(size: *mut u32, buf: *mut u16) -> u32 {
    read(&FULL, size, buf)
}
unsafe extern "win64" fn family(size: *mut u32, buf: *mut u16) -> u32 {
    read(&FAMILY, size, buf)
}
pub fn lookup(dll: &str, name: &str) -> Option<usize> {
    let dll = tux_kernel::registry::normalize_dll_name(dll);
    if !matches!(dll.as_str(), "kernel32.dll" | "kernelbase.dll")
        && !dll.starts_with("api-ms-win-appmodel-runtime-")
    {
        return None;
    }
    match name {
        "GetCurrentPackageFullName" => Some(full as *const () as usize),
        "GetCurrentPackageFamilyName" => Some(family as *const () as usize),
        "GetCurrentApplicationUserModelId" => Some(aumid as *const () as usize),
        _ => None,
    }
}
