//! Desktop Win32 and CRT entry points used by PC GDK games on a headless host.
//! Each function reports a plausible single-user Windows 10 system and fails
//! cleanly where the host has no equivalent (clipboard, consoles, crypto stores).
use std::{
    collections::HashMap,
    ffi::CStr,
    ptr,
    sync::{LazyLock, Mutex},
};
use tux_abi::set_last_error;
use tux_kernel::extra::read_utf16;

const SYSTEM: &str = r"C:\Windows\System32";
const BUILD: u32 = 19045;

unsafe fn write_w(out: *mut u16, cap: u32, s: &str) -> u32 {
    let units: Vec<u16> = s.encode_utf16().collect();
    if out.is_null() || cap as usize <= units.len() {
        return units.len() as u32 + 1;
    }
    ptr::copy_nonoverlapping(units.as_ptr(), out, units.len());
    *out.add(units.len()) = 0;
    units.len() as u32
}
unsafe fn write_a(out: *mut u8, cap: u32, s: &str) -> u32 {
    if out.is_null() || cap as usize <= s.len() {
        return s.len() as u32 + 1;
    }
    ptr::copy_nonoverlapping(s.as_ptr(), out, s.len());
    *out.add(s.len()) = 0;
    s.len() as u32
}

unsafe extern "win64" fn system_dir_w(out: *mut u16, cap: u32) -> u32 { write_w(out, cap, SYSTEM) }
unsafe extern "win64" fn system_dir_a(out: *mut u8, cap: u32) -> u32 { write_a(out, cap, SYSTEM) }

/// The guest sees the package as G:\ and its subdirectories below it.
fn current_dir() -> String {
    use tux_kernel::vfs;
    let cwd = vfs::cwd();
    let root = vfs::resolve_guest_path(r"G:\", false);
    match cwd.strip_prefix(&root) {
        Ok(rel) if !rel.as_os_str().is_empty() => format!(r"G:\{}", rel.to_string_lossy().replace('/', r"\")),
        _ => r"G:\".into(),
    }
}
unsafe extern "win64" fn current_dir_w(cap: u32, out: *mut u16) -> u32 { write_w(out, cap, &current_dir()) }
unsafe extern "win64" fn current_dir_a(cap: u32, out: *mut u8) -> u32 { write_a(out, cap, &current_dir()) }

pub fn full_path(name: &str) -> String {
    let name = name.replace('/', r"\");
    let b = name.as_bytes();
    let joined = if name.starts_with(r"\\") {
        name.clone()
    } else if b.len() >= 2 && b[1] == b':' {
        if b.get(2) == Some(&b'\\') { name.clone() } else { format!(r"{}\{}", &name[..2], &name[2..]) }
    } else if name.starts_with('\\') {
        format!("{}{}", &current_dir()[..2], name)
    } else {
        format!(r"{}\{}", current_dir().trim_end_matches('\\'), name)
    };
    let (head, rest) = if let Some(unc) = joined.strip_prefix(r"\\") {
        (r"\\".to_string(), unc.to_string())
    } else {
        (format!(r"{}\", &joined[..2]), joined[3.min(joined.len())..].to_string())
    };
    let mut parts: Vec<&str> = Vec::new();
    for part in rest.split('\\') {
        match part {
            "" | "." => {}
            ".." => { parts.pop(); }
            p => parts.push(p),
        }
    }
    let mut out = head + &parts.join(r"\");
    if rest.ends_with('\\') && !parts.is_empty() { out.push('\\'); }
    out
}
unsafe extern "win64" fn full_path_w(name: *const u16, cap: u32, out: *mut u16, file: *mut *mut u16) -> u32 {
    if name.is_null() { set_last_error(87); return 0; }
    let path = full_path(&read_utf16(name));
    let n = write_w(out, cap, &path);
    if !file.is_null() {
        *file = if n as usize == path.encode_utf16().count() && !path.ends_with('\\') {
            let last = path.rfind('\\').map_or(0, |i| path[..=i].encode_utf16().count());
            out.add(last)
        } else { ptr::null_mut() };
    }
    n
}
unsafe extern "win64" fn full_path_a(name: *const i8, cap: u32, out: *mut u8, file: *mut *mut u8) -> u32 {
    if name.is_null() { set_last_error(87); return 0; }
    let path = full_path(&CStr::from_ptr(name).to_string_lossy());
    let n = write_a(out, cap, &path);
    if !file.is_null() {
        *file = if n as usize == path.len() && !path.ends_with('\\') {
            out.add(path.rfind('\\').map_or(0, |i| i + 1))
        } else { ptr::null_mut() };
    }
    n
}

unsafe extern "win64" fn exit_code(process: usize, out: *mut u32) -> i32 {
    if out.is_null() { set_last_error(87); return 0; }
    if process != tux_kernel::handles::CURRENT_PROCESS_HANDLE { set_last_error(6); return 0; }
    *out = 259; // STILL_ACTIVE
    1
}

// A single pseudo token. Privilege changes report ERROR_NOT_ALL_ASSIGNED.
const TOKEN: usize = 0x7f00_0001;
unsafe extern "win64" fn open_token(_process: usize, _access: u32, out: *mut usize) -> i32 {
    if out.is_null() { set_last_error(87); return 0; }
    *out = TOKEN;
    1
}
unsafe extern "win64" fn lookup_privilege(_system: *const i8, name: *const i8, luid: *mut [u32; 2]) -> i32 {
    if name.is_null() || luid.is_null() { set_last_error(87); return 0; }
    let id = match CStr::from_ptr(name).to_bytes() {
        b"SeLockMemoryPrivilege" => 4,
        b"SeIncreaseQuotaPrivilege" => 5,
        b"SeDebugPrivilege" => 20,
        b"SeShutdownPrivilege" => 19,
        _ => { set_last_error(1313); return 0; }
    };
    *luid = [id, 0];
    1
}
extern "win64" fn adjust_privileges() -> i32 { set_last_error(1300); 1 }

extern "win64" fn global_alloc(flags: u32, size: usize) -> usize {
    tux_kernel::extra::win_local_alloc(flags & 0x40, size.max(1))
}
extern "win64" fn global_lock(mem: usize) -> usize { if mem == 0 { set_last_error(6); } mem }
extern "win64" fn global_unlock(_mem: usize) -> i32 { set_last_error(0); 0 }
extern "win64" fn debug_break() { eprintln!("[upp] DebugBreak ignored"); }
extern "win64" fn device_io_control() -> i32 { set_last_error(1); 0 }

extern "win64" fn ver_set_condition_mask(mask: u64, kind: u32, cond: u8) -> u64 {
    let cond = u64::from(cond & 7);
    (0..8).filter(|bit| kind & (1 << bit) != 0).fold(mask, |m, bit| m | cond << (bit * 3))
}
fn compare(actual: u32, wanted: u32, cond: u64) -> bool {
    match cond {
        1 => actual == wanted,
        2 => actual > wanted,
        3 => actual >= wanted,
        4 => actual < wanted,
        5 => actual <= wanted,
        6 => actual & wanted == wanted,
        7 => actual & wanted != 0,
        _ => false,
    }
}
/// OSVERSIONINFOEX differs only by the CSD string width; `sp` is its service pack offset.
unsafe fn verify(info: *const u8, kind: u32, mask: u64, sp: usize) -> i32 {
    if info.is_null() || kind == 0 || mask == 0 { set_last_error(87); return 0; }
    let word = |o: usize| (info.add(o) as *const u32).read_unaligned();
    let half = |o: usize| u32::from((info.add(o) as *const u16).read_unaligned());
    let cond = |bit: u32| (mask >> (bit * 3)) & 7;
    let actual = [10, 0, 0, 0];
    let wanted = [word(4), word(8), half(sp), half(sp + 2)];
    let mut ok = true;
    // Major, minor and service pack versions compare as a single tuple.
    if let Some(first) = [1u32, 0, 5, 4].iter().position(|&b| kind & (1 << b) != 0) {
        let c = cond([1u32, 0, 5, 4][first]);
        let pick = |v: [u32; 4]| -> Vec<u32> {
            [1u32, 0, 5, 4].iter().zip(v).filter(|(&b, _)| kind & (1 << b) != 0).map(|(_, x)| x).collect()
        };
        let order = pick(actual).cmp(&pick(wanted));
        let fields = [1u32, 0, 5, 4].iter().filter(|&&b| kind & (1 << b) != 0).count();
        ok &= if fields == 1 {
            compare(actual[first], wanted[first], c)
        } else {
            match c { 1 => order.is_eq(), 2 => order.is_gt(), 3 => order.is_ge(), 4 => order.is_lt(), 5 => order.is_le(), _ => false }
        };
    }
    if kind & 4 != 0 { ok &= compare(BUILD, word(12), cond(2)); }
    if kind & 8 != 0 { ok &= compare(2, word(16), cond(3)); }
    if kind & 0x80 != 0 { ok &= compare(1, u32::from(*info.add(sp + 6)), cond(7)); }
    if kind & 0x40 != 0 { ok &= compare(0x100, half(sp + 4), cond(6)); }
    if ok { 1 } else { set_last_error(1150); 0 }
}
unsafe extern "win64" fn verify_w(info: *const u8, kind: u32, mask: u64) -> i32 { verify(info, kind, mask, 276) }
unsafe extern "win64" fn verify_a(info: *const u8, kind: u32, mask: u64) -> i32 { verify(info, kind, mask, 148) }

unsafe extern "win64" fn time_zone(out: *mut u8) -> u32 {
    if out.is_null() { set_last_error(87); return u32::MAX; }
    ptr::write_bytes(out, 0, 172);
    for (i, c) in "Coordinated Universal Time".encode_utf16().enumerate() {
        (out.add(4) as *mut u16).add(i).write_unaligned(c);
        (out.add(88) as *mut u16).add(i).write_unaligned(c);
    }
    0 // TIME_ZONE_ID_UNKNOWN: UTC without daylight saving
}

// The host queues no APCs, so an alertable wait is an ordinary wait.
extern "win64" fn wait_multiple_ex(count: u32, handles: *const usize, all: i32, ms: u32, _alertable: i32) -> u32 {
    if std::env::var_os("UPP_TRACE_WAIT").is_some() && !handles.is_null() {
        let list = unsafe { std::slice::from_raw_parts(handles, count.min(64) as usize) };
        eprintln!("[upp] WaitForMultipleObjectsEx({list:#x?}, all={all}, ms={ms}) tid={}", tux_kernel::threads::win_get_current_thread_id());
    }
    tux_kernel::sync::win_wait_for_multiple_objects(count, handles, all, ms)
}

// No console is attached to the guest.
extern "win64" fn console_ok() -> i32 { 1 }
extern "win64" fn console_fail() -> i32 { set_last_error(6); 0 }
extern "win64" fn no_window() -> usize { 0 }

// --- CRT ---------------------------------------------------------------
extern "win64" fn signal(_sig: i32, _handler: usize) -> usize { 0 }
unsafe extern "win64" fn zero_long(out: *mut i32) -> i32 {
    if out.is_null() { return 22; }
    *out = 0;
    0
}
struct Tm([i32; 9]);
static LOCALTIME: LazyLock<Mutex<HashMap<u32, Box<Tm>>>> = LazyLock::new(Default::default);
unsafe extern "win64" fn localtime64(t: *const i64) -> *mut i32 {
    let tid = tux_kernel::threads::win_get_current_thread_id();
    let mut map = LOCALTIME.lock().unwrap();
    let tm = map.entry(tid).or_insert_with(|| Box::new(Tm([0; 9])));
    let p = tm.0.as_mut_ptr();
    if tux_crt::time::crt_localtime64_s(p.cast(), t) == 0 { p } else { ptr::null_mut() }
}
extern "win64" fn hypotf(x: f32, y: f32) -> f32 { x.hypot(y) }
extern "win64" fn ldsign(x: f64) -> i32 { if x.is_sign_negative() { 0x8000 } else { 0 } }
extern "win64" fn lround(x: f64) -> i32 { x.round() as i32 }
extern "win64" fn llround(x: f64) -> i64 { x.round() as i64 }
extern "win64" fn nan(_tag: *const i8) -> f64 { f64::NAN }
extern "win64" fn iscntrl(c: i32) -> i32 { (matches!(c, 0..=31 | 127)) as i32 * 0x20 }
extern "win64" fn iswcntrl(c: u16) -> i32 { (matches!(c, 0..=31 | 127..=159)) as i32 * 0x20 }
unsafe extern "win64" fn wcscpy(dst: *mut u16, src: *const u16) -> *mut u16 {
    let mut i = 0;
    loop {
        let c = *src.add(i);
        *dst.add(i) = c;
        if c == 0 { return dst; }
        i += 1;
    }
}
unsafe extern "win64" fn mbstowcs(dst: *mut u16, src: *const i8, n: usize) -> usize {
    if src.is_null() { return usize::MAX; }
    let Ok(s) = CStr::from_ptr(src).to_str() else { return usize::MAX };
    let units: Vec<u16> = s.encode_utf16().collect();
    if dst.is_null() { return units.len(); }
    let count = units.len().min(n);
    ptr::copy_nonoverlapping(units.as_ptr(), dst, count);
    if count < n { *dst.add(count) = 0; }
    count
}
// The guest environment is not inherited from Linux; see environment.rs.
unsafe extern "win64" fn getenv_s(required: *mut usize, buf: *mut u8, n: usize, name: *const i8) -> i32 {
    if required.is_null() || name.is_null() || (buf.is_null() && n != 0) { return 22; }
    *required = 0;
    if n != 0 { *buf = 0; }
    0
}
unsafe extern "win64" fn osfhandle(fd: i32) -> isize {
    match fd {
        0..=2 => tux_kernel::kernel32::win_get_std_handle((-10 - fd) as u32) as isize,
        _ => { tux_crt::runtime::crt_set_errno(libc::EBADF); -1 }
    }
}
unsafe extern "win64" fn write(fd: i32, buf: *const u8, n: u32) -> i32 {
    if !matches!(fd, 1 | 2) || (buf.is_null() && n != 0) {
        tux_crt::runtime::crt_set_errno(libc::EBADF);
        return -1;
    }
    libc::write(fd, buf.cast(), n as usize) as i32
}

// --- USER32 on a single headless display --------------------------------
static FOCUS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
unsafe extern "win64" fn cursor_pos(out: *mut [i32; 2]) -> i32 {
    if out.is_null() { set_last_error(87); return 0; }
    *out = [960, 540];
    1
}
unsafe extern "win64" fn point_identity(hwnd: usize, p: *mut [i32; 2]) -> i32 { (hwnd != 0 && !p.is_null()) as i32 }
extern "win64" fn user_ok() -> i32 { 1 }
extern "win64" fn user_zero() -> usize { 0 }
extern "win64" fn get_dc(_hwnd: usize) -> usize { 0x4000_0001 }
extern "win64" fn get_focus() -> usize { FOCUS.load(std::sync::atomic::Ordering::Relaxed) }
extern "win64" fn set_focus(hwnd: usize) -> usize { FOCUS.swap(hwnd, std::sync::atomic::Ordering::Relaxed) }
unsafe extern "win64" fn input_source(out: *mut [u32; 2]) -> i32 {
    if out.is_null() { set_last_error(87); return 0; }
    *out = [0, 0]; // IMDT_UNAVAILABLE, IMO_UNAVAILABLE
    1
}
unsafe extern "win64" fn pointer_type(_id: u32, out: *mut u32) -> i32 {
    if out.is_null() { set_last_error(87); return 0; }
    *out = 4; // PT_MOUSE
    1
}
extern "win64" fn raw_input_data() -> u32 { set_last_error(6); u32::MAX }
unsafe extern "win64" fn placement(hwnd: usize, out: *mut u32) -> i32 {
    if hwnd == 0 || out.is_null() || *out != 44 { set_last_error(87); return 0; }
    let mut rect = [0i32; 4];
    tux_kernel::extra::win_get_client_rect(hwnd, &mut rect);
    let data = [44u32, 0, 1, u32::MAX, u32::MAX, u32::MAX, u32::MAX];
    ptr::copy_nonoverlapping(data.as_ptr(), out, 7);
    ptr::copy_nonoverlapping(rect.as_ptr().cast(), out.add(7), 4);
    1
}
unsafe extern "win64" fn window_thread(hwnd: usize, pid: *mut u32) -> u32 {
    if hwnd == 0 { set_last_error(1400); return 0; }
    if !pid.is_null() { *pid = tux_kernel::kernel32::win_get_current_process_id(); }
    tux_kernel::threads::win_get_current_thread_id()
}
unsafe extern "win64" fn message_box_w(_hwnd: usize, text: *const u16, title: *const u16, _kind: u32) -> i32 {
    let s = |p: *const u16| if p.is_null() { String::new() } else { read_utf16(p) };
    eprintln!("[upp] MessageBox {:?}: {:?}", s(title), s(text));
    1 // IDOK
}
unsafe extern "win64" fn message_box_a(_hwnd: usize, text: *const i8, title: *const i8, _kind: u32) -> i32 {
    let s = |p: *const i8| if p.is_null() { String::new() } else { CStr::from_ptr(p).to_string_lossy().into_owned() };
    eprintln!("[upp] MessageBox {:?}: {:?}", s(title), s(text));
    1
}
unsafe extern "win64" fn parameters_info(action: u32, uparam: u32, pv: *mut u8, _ini: u32) -> i32 {
    let int = |v: u32| { if !pv.is_null() { (pv as *mut u32).write_unaligned(v); } 1 };
    match action {
        0x30 => { // SPI_GETWORKAREA
            if pv.is_null() { return 0; }
            ptr::copy_nonoverlapping([0i32, 0, 1920, 1040].as_ptr().cast(), pv, 16);
            1
        }
        0x32 | 0x34 | 0x3a => { // FILTERKEYS, TOGGLEKEYS, STICKYKEYS: cbSize then dwFlags
            if pv.is_null() || uparam < 8 { return 0; }
            (pv.add(4) as *mut u32).write_unaligned(0);
            1
        }
        0x33 | 0x35 | 0x3b => 1,
        0x46 | 0x1024 => int(0),      // screen reader, cursor shadow
        0x68 | 0x6c => int(3),        // wheel scroll lines and chars
        0x70 => int(10),              // mouse speed
        0x2016 => int(2),             // keyboard cues
        // SPI_GETxxx UI effects (mouse sonar, click lock, ...) are BOOLs, all off.
        0x1000..=0x1fff if action & 1 == 0 => int(0),
        0x1000..=0x1fff => 1,
        _ => { eprintln!("[upp] SystemParametersInfoW({action:#x}) unsupported"); set_last_error(87); 0 }
    }
}
extern "win64" fn assoc_query() -> u32 { 0x8007_0483 } // HRESULT_FROM_WIN32(ERROR_NO_ASSOCIATION)
extern "win64" fn hresult_ok() -> u32 { 0 }
extern "win64" fn shell_execute() -> i32 { set_last_error(2); 0 }
extern "win64" fn no_adapters() -> u32 { 232 } // ERROR_NO_DATA
extern "win64" fn bool_fail() -> i32 { set_last_error(50); 0 }

fn family(dll: &str, names: &[&str]) -> bool {
    names.iter().any(|n| if n.ends_with('-') { dll.starts_with(n) } else { dll == *n })
}

pub fn lookup(dll: &str, name: &str) -> Option<usize> {
    let dll = tux_kernel::registry::normalize_dll_name(dll);
    let kernel = family(&dll, &["kernel32.dll", "kernelbase.dll", "api-ms-win-core-"]);
    let advapi = family(&dll, &["advapi32.dll", "kernelbase.dll", "api-ms-win-security-", "api-ms-win-core-processthreads-"]);
    let user = family(&dll, &["user32.dll", "api-ms-win-ntuser-", "api-ms-win-rtcore-ntuser-"]);
    let crt = tux_crt::is_crt_dll(&dll);
    let f: *const () = match name {
        "GetSystemDirectoryW" if kernel => system_dir_w as _,
        "GetSystemDirectoryA" if kernel => system_dir_a as _,
        "GetCurrentDirectoryW" if kernel => current_dir_w as _,
        "GetCurrentDirectoryA" if kernel => current_dir_a as _,
        "GetFullPathNameW" if kernel => full_path_w as _,
        "GetFullPathNameA" if kernel => full_path_a as _,
        "GetExitCodeProcess" if kernel => exit_code as _,
        "OpenProcessToken" if advapi => open_token as _,
        "LookupPrivilegeValueA" if advapi => lookup_privilege as _,
        "AdjustTokenPrivileges" if advapi => adjust_privileges as _,
        "GlobalAlloc" if kernel => global_alloc as _,
        "GlobalLock" if kernel => global_lock as _,
        "GlobalUnlock" if kernel => global_unlock as _,
        "DebugBreak" if kernel => debug_break as _,
        "DeviceIoControl" if kernel => device_io_control as _,
        "VerSetConditionMask" if kernel => ver_set_condition_mask as _,
        "VerifyVersionInfoW" if kernel => verify_w as _,
        "VerifyVersionInfoA" if kernel => verify_a as _,
        // TuxCity maps CreateEventExW to CreateEventW, whose parameters differ.
        "CreateEventExW" if kernel => tux_kernel::sync::win_create_event_ex_a as _,
        "WaitForMultipleObjectsEx" if kernel => wait_multiple_ex as _,
        "GetTimeZoneInformation" if kernel => time_zone as _,
        "AllocConsole" | "SetConsoleTitleA" | "SetConsoleTitleW" if kernel => console_ok as _,
        "GetConsoleMode" | "SetConsoleMode" | "ReadConsoleA" | "ReadConsoleW"
        | "GetConsoleScreenBufferInfo" if kernel => console_fail as _,
        "GetConsoleWindow" if kernel => no_window as _,

        "signal" if crt => signal as _,
        "_get_dstbias" | "_get_timezone" if crt => zero_long as _,
        "_localtime64" if crt => localtime64 as _,
        "_hypotf" | "hypotf" if crt => hypotf as _,
        "_ldsign" if crt => ldsign as _,
        "lround" if crt => lround as _,
        "llround" if crt => llround as _,
        "nan" if crt => nan as _,
        "iscntrl" if crt => iscntrl as _,
        "iswcntrl" if crt => iswcntrl as _,
        "wcscpy" if crt => wcscpy as _,
        "mbstowcs" if crt => mbstowcs as _,
        "getenv_s" if crt => getenv_s as _,
        "__stdio_common_vfprintf_s" if crt => tux_crt::lookup_symbol("__stdio_common_vfprintf")? as _,
        "_get_osfhandle" if crt => osfhandle as _,
        "_write" if crt => write as _,

        "GetCursorPos" if user => cursor_pos as _,
        "ClientToScreen" | "ScreenToClient" if user => point_identity as _,
        "ClipCursor" | "OpenClipboard" | "CloseClipboard" | "EmptyClipboard" | "ReleaseDC"
        | "ReleaseCapture" | "TrackMouseEvent" | "RegisterRawInputDevices" if user => user_ok as _,
        "GetClipboardData" | "IsClipboardFormatAvailable" | "SetClipboardData" | "GetMessageExtraInfo"
        | "SetCapture" | "SetCursor" if user => user_zero as _,
        "GetDC" if user => get_dc as _,
        "GetFocus" if user => get_focus as _,
        "SetFocus" if user => set_focus as _,
        "GetCurrentInputMessageSource" if user => input_source as _,
        "GetPointerType" if user => pointer_type as _,
        "GetRawInputData" if user => raw_input_data as _,
        "GetWindowPlacement" if user => placement as _,
        "GetWindowThreadProcessId" if user => window_thread as _,
        "MessageBoxW" if user => message_box_w as _,
        "MessageBoxA" if user => message_box_a as _,
        "SystemParametersInfoW" if user => parameters_info as _,

        "AssocQueryStringW" if dll == "shlwapi.dll" => assoc_query as _,
        "ShellExecuteExW" if dll == "shell32.dll" => shell_execute as _,
        "DwmSetWindowAttribute" if dll == "dwmapi.dll" => hresult_ok as _,
        "WTSRegisterSessionNotification" | "WTSUnRegisterSessionNotification" if dll == "wtsapi32.dll" => user_ok as _,
        "SymInitialize" if dll == "dbghelp.dll" => user_ok as _,
        "SymFromAddr" | "SymGetLineFromAddr64" if dll == "dbghelp.dll" => bool_fail as _,
        "GetAdaptersAddresses" if dll == "iphlpapi.dll" => no_adapters as _,
        _ => return None,
    };
    Some(f as usize)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn version_mask_matches_windows() {
        // IsWindows10OrGreater: major, minor, service pack major with VER_GREATER_EQUAL.
        let m = [2, 1, 0x20].iter().fold(0, |m, &k| ver_set_condition_mask(m, k, 3));
        assert_eq!(m, 3 << 3 | 3 | 3 << 15);
        let mut info = [0u8; 284];
        info[..4].copy_from_slice(&284u32.to_le_bytes());
        info[4] = 10;
        assert_eq!(unsafe { verify_w(info.as_ptr(), 0x23, m) }, 1);
        info[4] = 11;
        assert_eq!(unsafe { verify_w(info.as_ptr(), 0x23, m) }, 0);
        info[4] = 6;
        info[8] = 3;
        assert_eq!(unsafe { verify_w(info.as_ptr(), 0x23, m) }, 1);
    }
}
