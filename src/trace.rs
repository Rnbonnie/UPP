//! No ETW controller is available on Linux. Report unavailable tracing to callers.
use tux_kernel::registry::normalize_dll_name;

const ERROR_NOT_SUPPORTED: u32 = 50;
unsafe extern "win64" fn register_guids(
    _callback: usize,
    _context: usize,
    _control: usize,
    _count: u32,
    _guids: usize,
    _image: usize,
    _resource: usize,
    handle: *mut u64,
) -> u32 {
    if !handle.is_null() {
        *handle = 0;
    }
    ERROR_NOT_SUPPORTED
}

unsafe extern "win64" fn register(
    _provider: usize,
    _callback: usize,
    _context: usize,
    handle: *mut u64,
) -> u32 {
    if !handle.is_null() {
        *handle = 0;
    }
    ERROR_NOT_SUPPORTED
}
extern "win64" fn unregister(_handle: u64) -> u32 {
    6
} // ERROR_INVALID_HANDLE

pub fn lookup(dll: &str, symbol: &str) -> Option<usize> {
    let dll = normalize_dll_name(dll);
    if dll != "advapi32.dll" && !dll.starts_with("api-ms-win-eventing-") {
        return None;
    }
    match symbol {
        "RegisterTraceGuidsW" | "RegisterTraceGuidsA" => Some(register_guids as *const () as usize),
        "EventRegister" => Some(register as *const () as usize),
        "EventUnregister" | "UnregisterTraceGuids" => Some(unregister as *const () as usize),
        _ => None,
    }
}
