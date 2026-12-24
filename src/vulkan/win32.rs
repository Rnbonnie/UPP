//! Win32 and CRT functions that DXVK and vkd3d-proton import beyond what UPP already
//! provides. Resolved after the other modules so dedicated implementations win.
//! Display queries describe display.rs's single 1920x1080 monitor at 60 Hz.
use crate::display::{HEIGHT, MONITOR, WIDTH};
use std::sync::atomic::{AtomicU32, Ordering};
use tux_abi::set_last_error;

const ERROR_SUCCESS: i32 = 0;
const ERROR_NOT_SUPPORTED: i32 = 50;
const ERROR_INVALID_PARAMETER: i32 = 87;
const STATUS_NOT_SUPPORTED: u32 = 0xC000_00BB;
const REFRESH: u32 = 60;

// --- user32: monitors and display modes ---------------------------------------------------
/// EnumDisplayMonitors(hdc, clip, MONITORENUMPROC, lparam)
unsafe extern "win64" fn enum_display_monitors(_hdc: usize, _clip: usize, callback: usize, lparam: isize) -> i32 {
    if callback == 0 {
        return 0;
    }
    let f: unsafe extern "win64" fn(usize, usize, *const [i32; 4], isize) -> i32 = std::mem::transmute(callback);
    let rect = [0, 0, WIDTH, HEIGHT];
    f(MONITOR, 0, &rect, lparam);
    1
}

const DEVICE_NAME: &str = r"\\.\DISPLAY1";
fn is_our_device(name: *const u16) -> bool {
    name.is_null() || unsafe { tux_kernel::extra::read_utf16(name) }.eq_ignore_ascii_case(DEVICE_NAME)
}

/// Fills a DEVMODEW (220 bytes plus driver extra) for the monitor's only mode.
unsafe fn fill_devmode(dm: *mut u8) {
    let size = (dm.add(68) as *const u16).read_unaligned();
    let extra = (dm.add(70) as *const u16).read_unaligned();
    let keep = size.max(156) as usize;
    std::ptr::write_bytes(dm, 0, keep.min(220));
    for (i, c) in DEVICE_NAME.encode_utf16().enumerate() {
        (dm.add(i * 2) as *mut u16).write_unaligned(c);
    }
    let put16 = |at: usize, v: u16| (dm.add(at) as *mut u16).write_unaligned(v);
    let put32 = |at: usize, v: u32| (dm.add(at) as *mut u32).write_unaligned(v);
    put16(64, 0x0401); // dmSpecVersion = DM_SPECVERSION
    put16(68, size);
    put16(70, extra);
    // DM_POSITION | DM_DISPLAYORIENTATION | DM_BITSPERPEL | DM_PELSWIDTH | DM_PELSHEIGHT | DM_DISPLAYFLAGS | DM_DISPLAYFREQUENCY
    put32(72, 0x20 | 0x80 | 0x40000 | 0x80000 | 0x100000 | 0x200000 | 0x400000);
    put32(168, 32); // dmBitsPerPel
    put32(172, WIDTH as u32);
    put32(176, HEIGHT as u32);
    if keep >= 188 {
        put32(184, REFRESH); // dmDisplayFrequency
    }
}

/// EnumDisplaySettingsW(device, mode, DEVMODEW*): ENUM_CURRENT_SETTINGS (-1),
/// ENUM_REGISTRY_SETTINGS (-2) and index 0 all describe the single mode.
unsafe extern "win64" fn enum_display_settings_w(device: *const u16, mode: u32, dm: *mut u8) -> i32 {
    if dm.is_null() || !is_our_device(device) || !matches!(mode, 0 | 0xFFFF_FFFF | 0xFFFF_FFFE) {
        return 0;
    }
    fill_devmode(dm);
    1
}
unsafe extern "win64" fn enum_display_settings_ex_w(device: *const u16, mode: u32, dm: *mut u8, _flags: u32) -> i32 {
    enum_display_settings_w(device, mode, dm)
}

/// The mode cannot change; requests for the current mode succeed.
unsafe extern "win64" fn change_display_settings_ex_w(device: *const u16, dm: *const u8, _hwnd: usize, _flags: u32, _param: usize) -> i32 {
    const DISP_CHANGE_SUCCESSFUL: i32 = 0;
    const DISP_CHANGE_BADMODE: i32 = -2;
    if !is_our_device(device) {
        return DISP_CHANGE_BADMODE;
    }
    if dm.is_null() {
        return DISP_CHANGE_SUCCESSFUL;
    }
    let fields = (dm.add(72) as *const u32).read_unaligned();
    let get = |at: usize| (dm.add(at) as *const u32).read_unaligned();
    let ok = (fields & 0x80000 == 0 || get(172) == WIDTH as u32) && (fields & 0x100000 == 0 || get(176) == HEIGHT as u32);
    if ok { DISP_CHANGE_SUCCESSFUL } else { DISP_CHANGE_BADMODE }
}

/// No CCD database: DXVK then falls back to GDI device names and EDID-less defaults.
extern "win64" fn display_config_sizes(_flags: u32, paths: *mut u32, modes: *mut u32) -> i32 {
    unsafe {
        if !paths.is_null() { *paths = 0; }
        if !modes.is_null() { *modes = 0; }
    }
    ERROR_NOT_SUPPORTED
}
extern "win64" fn query_display_config(_flags: u32, _np: usize, _p: usize, _nm: usize, _m: usize, _topology: usize) -> i32 { ERROR_NOT_SUPPORTED }
extern "win64" fn display_config_device_info(_header: usize) -> i32 { ERROR_NOT_SUPPORTED }
extern "win64" fn get_menu(_hwnd: usize) -> usize { 0 }

// --- gdi32: D3DKMT (kernel-mode thunks) --------------------------------------------------
/// There is no WDDM kernel driver. DXVK uses these only for shared resources and
/// adapter LUID lookups, and treats failure as "not available".
extern "win64" fn d3dkmt_unsupported(_args: usize) -> u32 { STATUS_NOT_SUPPORTED }

// --- advapi32 ----------------------------------------------------------------------------
static LUID: AtomicU32 = AtomicU32::new(0x1000);
unsafe extern "win64" fn allocate_luid(out: *mut u32) -> i32 {
    if out.is_null() {
        return 0;
    }
    *out = LUID.fetch_add(1, Ordering::Relaxed);
    *out.add(1) = 0;
    1
}
/// Configuration keys never change while the process runs.
extern "win64" fn reg_notify_change(_key: usize, _subtree: i32, _filter: u32, _event: usize, _async: i32) -> i32 { ERROR_SUCCESS }

/// RegOpenKeyA(key, subkey, out) = RegOpenKeyExA(key, subkey, 0, MAXIMUM_ALLOWED, out).
unsafe extern "win64" fn reg_open_key_a(key: usize, subkey: *const i8, out: *mut usize) -> i32 {
    let Some(open) = crate::registry::lookup("advapi32.dll", "RegOpenKeyExA") else { return ERROR_NOT_SUPPORTED };
    let open: unsafe extern "win64" fn(usize, *const i8, u32, u32, *mut usize) -> i32 = std::mem::transmute(open);
    open(key, subkey, 0, 0x0200_0000, out)
}

// --- api-ms-win-core-path (vkd3d-proton finds its config next to the EXE) ------------------
const S_OK: i32 = 0;
const S_FALSE: i32 = 1;
const E_INVALIDARG: i32 = 0x8007_0057u32 as i32;
const E_INSUFFICIENT_BUFFER: i32 = 0x8007_007Au32 as i32;
unsafe fn wlen(p: *const u16) -> usize { (0..).take_while(|&i| *p.add(i) != 0).count() }

/// Drops the last component: "C:\a\b.exe" -> "C:\a", "C:\a" -> "C:\".
unsafe extern "win64" fn path_remove_file_spec(path: *mut u16, cch: usize) -> i32 {
    if path.is_null() || cch == 0 {
        return E_INVALIDARG;
    }
    let s = std::slice::from_raw_parts_mut(path, wlen(path).min(cch));
    let root = if s.len() >= 2 && s[1] == b':' as u16 { if s.get(2) == Some(&(b'\\' as u16)) { 3 } else { 2 } } else { 0 };
    let Some(cut) = s.iter().rposition(|&c| c == b'\\' as u16) else {
        if s.len() > root { *path.add(root) = 0; return S_OK; }
        return S_FALSE;
    };
    let cut = if cut < root { root } else { cut };
    if cut >= s.len() {
        return S_FALSE;
    }
    *path.add(cut) = 0;
    S_OK
}

/// Joins two paths with one backslash; an absolute second path replaces the first.
unsafe extern "win64" fn path_combine_ex(out: *mut u16, cch: usize, a: *const u16, b: *const u16, _flags: u32) -> i32 {
    if out.is_null() || cch == 0 {
        return E_INVALIDARG;
    }
    let part = |p: *const u16| if p.is_null() { Vec::new() } else { std::slice::from_raw_parts(p, wlen(p)).to_vec() };
    let (a, b) = (part(a), part(b));
    let absolute = b.first() == Some(&(b'\\' as u16)) || b.get(1) == Some(&(b':' as u16));
    let mut r = if absolute || a.is_empty() { b } else if b.is_empty() { a } else {
        let mut r = a;
        if r.last() != Some(&(b'\\' as u16)) { r.push(b'\\' as u16); }
        r.extend(b.iter().skip_while(|&&c| c == b'\\' as u16));
        r
    };
    if r.len() >= cch {
        *out = 0;
        return E_INSUFFICIENT_BUFFER;
    }
    r.push(0);
    std::ptr::copy(r.as_ptr(), out, r.len());
    S_OK
}

// --- ntdll ------------------------------------------------------------------------------
/// DXVK skips swap chain teardown while the process is exiting.
extern "win64" fn dll_shutdown_in_progress() -> u8 { 0 }

// --- kernel32 ----------------------------------------------------------------------------
fn cpu_mask() -> usize {
    let n = std::thread::available_parallelism().map_or(1, |n| n.get());
    if n >= 64 { usize::MAX } else { (1usize << n) - 1 }
}
unsafe extern "win64" fn process_affinity(_process: usize, mask: *mut usize, system: *mut usize) -> i32 {
    if mask.is_null() || system.is_null() {
        set_last_error(ERROR_INVALID_PARAMETER as u32);
        return 0;
    }
    *mask = cpu_mask();
    *system = cpu_mask();
    1
}
extern "win64" fn set_process_affinity(_process: usize, mask: usize) -> i32 { (mask & cpu_mask() != 0) as i32 }

/// vkd3d-proton writes its shader cache to a temporary file and renames it.
unsafe fn wide_of(s: *const i8) -> Vec<u16> {
    std::ffi::CStr::from_ptr(s).to_string_lossy().encode_utf16().chain([0]).collect()
}
unsafe extern "win64" fn move_file_a(from: *const i8, to: *const i8) -> i32 {
    if from.is_null() || to.is_null() {
        set_last_error(ERROR_INVALID_PARAMETER as u32);
        return 0;
    }
    let to_w = wide_of(to);
    let target = tux_kernel::vfs::resolve_guest_path(&String::from_utf16_lossy(&to_w[..to_w.len() - 1]), false);
    if target.exists() {
        set_last_error(183); // ERROR_ALREADY_EXISTS
        return 0;
    }
    tux_kernel::extra::win_move_file_ex_w(wide_of(from).as_ptr(), to_w.as_ptr(), 0)
}
/// ReplaceFileA(replaced, replacement, backup, flags, exclude, reserved): rename over.
unsafe extern "win64" fn replace_file_a(replaced: *const i8, replacement: *const i8, backup: *const i8, _flags: u32, _a: usize, _b: usize) -> i32 {
    if replaced.is_null() || replacement.is_null() || !backup.is_null() {
        set_last_error(ERROR_INVALID_PARAMETER as u32);
        return 0;
    }
    tux_kernel::extra::win_move_file_ex_w(wide_of(replacement).as_ptr(), wide_of(replaced).as_ptr(), 1)
}

// --- CRT (UCRT "C" locale: one byte per character) ----------------------------------------
const EILSEQ_RESULT: usize = usize::MAX;
unsafe extern "win64" fn wcrtomb(out: *mut u8, wc: u16, _state: usize) -> usize {
    if out.is_null() {
        return 1;
    }
    if wc > 0xFF {
        return EILSEQ_RESULT;
    }
    *out = wc as u8;
    1
}
unsafe extern "win64" fn mbrtowc(out: *mut u16, s: *const u8, n: usize, _state: usize) -> usize {
    if s.is_null() {
        return 0;
    }
    if n == 0 {
        return usize::MAX - 1; // (size_t)-2: incomplete
    }
    if !out.is_null() {
        *out = *s as u16;
    }
    (*s != 0) as usize
}
unsafe extern "win64" fn mbrlen(s: *const u8, n: usize, state: usize) -> usize { mbrtowc(std::ptr::null_mut(), s, n, state) }
unsafe extern "win64" fn mbsrtowcs(dst: *mut u16, src: *mut *const u8, len: usize, _state: usize) -> usize {
    if src.is_null() || (*src).is_null() {
        return EILSEQ_RESULT;
    }
    let s = *src;
    let mut i = 0;
    while dst.is_null() || i < len {
        let b = *s.add(i);
        if !dst.is_null() {
            *dst.add(i) = b as u16;
        }
        if b == 0 {
            if !dst.is_null() {
                *src = std::ptr::null();
            }
            return i;
        }
        i += 1;
    }
    *src = s.add(i);
    i
}
extern "win64" fn towlower(c: u32) -> u32 { char::from_u32(c).map_or(c, |ch| if ch.is_uppercase() { ch.to_lowercase().next().unwrap() as u32 } else { c }) }
extern "win64" fn towupper(c: u32) -> u32 { char::from_u32(c).map_or(c, |ch| if ch.is_lowercase() { ch.to_uppercase().next().unwrap() as u32 } else { c }) }
unsafe extern "win64" fn wcsstr(hay: *const u16, needle: *const u16) -> *const u16 {
    let len = |p: *const u16| (0..).take_while(|&i| *p.add(i) != 0).count();
    let (h, n) = (len(hay), len(needle));
    let (hs, ns) = (std::slice::from_raw_parts(hay, h), std::slice::from_raw_parts(needle, n));
    if n == 0 {
        return hay;
    }
    hs.windows(n).position(|w| w == ns).map_or(std::ptr::null(), |i| hay.add(i))
}
/// wctype_t values are the UCRT ctype masks.
unsafe extern "win64" fn wctype(name: *const i8) -> u16 {
    if name.is_null() {
        return 0;
    }
    match std::ffi::CStr::from_ptr(name).to_bytes() {
        b"upper" => 0x1,
        b"lower" => 0x2,
        b"digit" => 0x4,
        b"space" => 0x8,
        b"punct" => 0x10,
        b"cntrl" => 0x20,
        b"blank" => 0x40,
        b"xdigit" => 0x80,
        b"alpha" => 0x103,
        b"alnum" => 0x107,
        b"graph" => 0x117,
        b"print" => 0x157,
        _ => 0,
    }
}
extern "win64" fn iswctype(c: u16, mask: u16) -> i32 {
    let Some(ch) = char::from_u32(c as u32) else { return 0 };
    let mut m = 0u16;
    if ch.is_uppercase() { m |= 0x1; }
    if ch.is_lowercase() { m |= 0x2; }
    if ch.is_ascii_digit() { m |= 0x4; }
    if ch.is_whitespace() { m |= 0x8; }
    if ch.is_ascii_punctuation() { m |= 0x10; }
    if ch.is_control() { m |= 0x20; }
    if ch == ' ' || ch == '\t' { m |= 0x40; }
    if ch.is_ascii_hexdigit() { m |= 0x80; }
    if ch.is_alphabetic() { m |= 0x100; }
    (m & mask) as i32
}
/// "C" locale collation is plain code-unit order, so the transform is a copy.
unsafe extern "win64" fn strxfrm(dst: *mut u8, src: *const u8, n: usize) -> usize {
    let len = libc::strlen(src as *const i8);
    if !dst.is_null() && len < n {
        std::ptr::copy_nonoverlapping(src, dst, len + 1);
    }
    len
}
unsafe extern "win64" fn wcsxfrm(dst: *mut u16, src: *const u16, n: usize) -> usize {
    let len = (0..).take_while(|&i| *src.add(i) != 0).count();
    if !dst.is_null() && len < n {
        std::ptr::copy_nonoverlapping(src, dst, len + 1);
    }
    len
}
unsafe extern "win64" fn strcoll(a: *const i8, b: *const i8) -> i32 { libc::strcmp(a, b) }
unsafe extern "win64" fn assert_a(expr: *const i8, file: *const i8, line: u32) {
    let s = |p: *const i8| if p.is_null() { String::new() } else { std::ffi::CStr::from_ptr(p).to_string_lossy().into_owned() };
    eprintln!("[upp] guest assertion failed: {} ({}:{line})", s(expr), s(file));
    libc::abort();
}
unsafe extern "win64" fn assert_w(expr: *const u16, file: *const u16, line: u32) {
    let s = |p: *const u16| if p.is_null() { String::new() } else { tux_kernel::extra::read_utf16(p) };
    eprintln!("[upp] guest assertion failed: {} ({}:{line})", s(expr), s(file));
    libc::abort();
}

// setjmp/longjmp on the x64 _JUMP_BUFFER layout: Frame, Rbx, Rsp, Rbp, Rsi, Rdi,
// R12-R15, Rip, MxCsr, FpCsr, Xmm6-Xmm15. winpthreads (inside mingw builds of DXVK)
// wraps every thread start in setjmp so pthread_exit can longjmp out. longjmp only
// restores registers; it runs no unwind handlers, which matches that use.
std::arch::global_asm!(
    ".globl upp_intrinsic_setjmp",
    "upp_intrinsic_setjmp:",
    "mov [rcx], rdx",
    "mov [rcx+8], rbx",
    "lea rax, [rsp+8]",
    "mov [rcx+16], rax",
    "mov [rcx+24], rbp",
    "mov [rcx+32], rsi",
    "mov [rcx+40], rdi",
    "mov [rcx+48], r12",
    "mov [rcx+56], r13",
    "mov [rcx+64], r14",
    "mov [rcx+72], r15",
    "mov rax, [rsp]",
    "mov [rcx+80], rax",
    "stmxcsr [rcx+88]",
    "fnstcw [rcx+92]",
    "movdqu [rcx+96], xmm6",
    "movdqu [rcx+112], xmm7",
    "movdqu [rcx+128], xmm8",
    "movdqu [rcx+144], xmm9",
    "movdqu [rcx+160], xmm10",
    "movdqu [rcx+176], xmm11",
    "movdqu [rcx+192], xmm12",
    "movdqu [rcx+208], xmm13",
    "movdqu [rcx+224], xmm14",
    "movdqu [rcx+240], xmm15",
    "xor eax, eax",
    "ret",
    ".globl upp_longjmp",
    "upp_longjmp:",
    "mov eax, edx",
    "test eax, eax",
    "jnz 2f",
    "mov eax, 1",
    "2:",
    "mov rbx, [rcx+8]",
    "mov rbp, [rcx+24]",
    "mov rsi, [rcx+32]",
    "mov rdi, [rcx+40]",
    "mov r12, [rcx+48]",
    "mov r13, [rcx+56]",
    "mov r14, [rcx+64]",
    "mov r15, [rcx+72]",
    "ldmxcsr [rcx+88]",
    "fldcw [rcx+92]",
    "movdqu xmm6, [rcx+96]",
    "movdqu xmm7, [rcx+112]",
    "movdqu xmm8, [rcx+128]",
    "movdqu xmm9, [rcx+144]",
    "movdqu xmm10, [rcx+160]",
    "movdqu xmm11, [rcx+176]",
    "movdqu xmm12, [rcx+192]",
    "movdqu xmm13, [rcx+208]",
    "movdqu xmm14, [rcx+224]",
    "movdqu xmm15, [rcx+240]",
    "mov rsp, [rcx+16]",
    "jmp qword ptr [rcx+80]",
);
unsafe extern "win64" {
    fn upp_intrinsic_setjmp(buf: *mut u8, frame: usize) -> i32;
    fn upp_longjmp(buf: *mut u8, value: i32) -> !;
}

/// Returns 1 from the setjmp that filled `buf`.
pub(super) unsafe fn longjmp_to(buf: *mut u8) -> ! { upp_longjmp(buf, 1) }

/// NtDelayExecution(alertable, interval): negative = relative 100 ns units, positive =
/// absolute FILETIME. vkd3d-proton uses it for frame pacing.
unsafe extern "win64" fn delay_execution(_alertable: u8, interval: *const i64) -> u32 {
    if interval.is_null() {
        return 0xC000_000D; // STATUS_INVALID_PARAMETER
    }
    let v = *interval;
    let hundred_ns = if v < 0 {
        v.unsigned_abs()
    } else {
        let unix = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default();
        let now = (unix.as_nanos() / 100) as u64 + 116_444_736_000_000_000;
        (v as u64).saturating_sub(now)
    };
    if hundred_ns == 0 {
        std::thread::yield_now();
    } else {
        std::thread::sleep(std::time::Duration::from_nanos(hundred_ns.saturating_mul(100)));
    }
    0
}

pub fn lookup(dll: &str, name: &str) -> Option<usize> {
    let dll = tux_kernel::registry::normalize_dll_name(dll);
    let f: *const () = match dll.as_str() {
        "user32.dll" => match name {
            "EnumDisplayMonitors" => enum_display_monitors as _,
            "EnumDisplaySettingsW" => enum_display_settings_w as _,
            "EnumDisplaySettingsExW" => enum_display_settings_ex_w as _,
            "ChangeDisplaySettingsExW" => change_display_settings_ex_w as _,
            "GetDisplayConfigBufferSizes" => display_config_sizes as _,
            "QueryDisplayConfig" => query_display_config as _,
            "DisplayConfigGetDeviceInfo" => display_config_device_info as _,
            "GetMenu" => get_menu as _,
            _ => return None,
        },
        "gdi32.dll" if name.starts_with("D3DKMT") => d3dkmt_unsupported as _,
        "ntdll.dll" => match name {
            "RtlDllShutdownInProgress" => dll_shutdown_in_progress as _,
            "NtDelayExecution" => delay_execution as _,
            _ => return None,
        },
        d if d.starts_with("api-ms-win-core-path-") => match name {
            "PathCchRemoveFileSpec" => path_remove_file_spec as _,
            "PathCchCombineEx" => path_combine_ex as _,
            _ => return None,
        },
        "advapi32.dll" => match name {
            "AllocateLocallyUniqueId" => allocate_luid as _,
            "RegNotifyChangeKeyValue" => reg_notify_change as _,
            "RegOpenKeyA" => reg_open_key_a as _,
            _ => return None,
        },
        "kernel32.dll" | "kernelbase.dll" => match name {
            "GetProcessAffinityMask" => process_affinity as _,
            "SetProcessAffinityMask" => set_process_affinity as _,
            "CreateThread" => super::thread_exit::create_thread as _,
            "ExitThread" => super::thread_exit::exit_thread as _,
            "FreeLibraryAndExitThread" => super::thread_exit::free_library_and_exit_thread as _,
            "MoveFileA" => move_file_a as _,
            "ReplaceFileA" => replace_file_a as _,
            _ => return None,
        },
        d if tux_crt::is_crt_dll(d) => match name {
            "wcrtomb" => wcrtomb as _,
            "mbrtowc" => mbrtowc as _,
            "mbrlen" => mbrlen as _,
            "mbsrtowcs" => mbsrtowcs as _,
            "towlower" => towlower as _,
            "towupper" => towupper as _,
            "wcsstr" => wcsstr as _,
            "strcoll" => strcoll as _,
            "__intrinsic_setjmp" | "_setjmp" | "__intrinsic_setjmpex" | "_setjmpex" => upp_intrinsic_setjmp as _,
            "longjmp" => upp_longjmp as _,
            "_beginthreadex" => super::thread_exit::begin_thread_ex as _,
            "_endthreadex" => super::thread_exit::exit_thread as _,
            "wctype" => wctype as _,
            "iswctype" => iswctype as _,
            "strxfrm" => strxfrm as _,
            "wcsxfrm" => wcsxfrm as _,
            "_assert" => assert_a as _,
            "_wassert" => assert_w as _,
            _ => return None,
        },
        _ => return None,
    };
    Some(f as usize)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn display_mode_matches_monitor() {
        let mut dm = [0u8; 220];
        dm[68..70].copy_from_slice(&220u16.to_le_bytes());
        unsafe {
            assert_eq!(enum_display_settings_w(std::ptr::null(), 0xFFFF_FFFF, dm.as_mut_ptr()), 1);
            assert_eq!(enum_display_settings_w(std::ptr::null(), 1, dm.as_mut_ptr()), 0);
            assert_eq!(change_display_settings_ex_w(std::ptr::null(), dm.as_ptr(), 0, 0, 0), 0);
        }
        let u32_at = |at: usize| u32::from_le_bytes(dm[at..at + 4].try_into().unwrap());
        assert_eq!((u32_at(172), u32_at(176), u32_at(184)), (WIDTH as u32, HEIGHT as u32, REFRESH));
        assert_eq!(u16::from_le_bytes([dm[0], dm[1]]), b'\\' as u16);
    }

    #[test]
    fn path_helpers() {
        let w = |s: &str| s.encode_utf16().chain([0]).collect::<Vec<u16>>();
        let text = |v: &[u16]| String::from_utf16_lossy(&v[..v.iter().position(|&c| c == 0).unwrap()]);
        unsafe {
            let mut p = w(r"G:\Minecraft.Windows.exe");
            assert_eq!(path_remove_file_spec(p.as_mut_ptr(), p.len()), S_OK);
            assert_eq!(text(&p), r"G:\");
            assert_eq!(path_remove_file_spec(p.as_mut_ptr(), p.len()), S_FALSE);
            let mut p = w(r"C:\a\b\c.dll");
            path_remove_file_spec(p.as_mut_ptr(), p.len());
            assert_eq!(text(&p), r"C:\a\b");
            let mut out = [0u16; 32];
            assert_eq!(path_combine_ex(out.as_mut_ptr(), 32, w(r"C:\a").as_ptr(), w("x.conf").as_ptr(), 0), S_OK);
            assert_eq!(text(&out), r"C:\a\x.conf");
            assert_eq!(path_combine_ex(out.as_mut_ptr(), 32, w(r"C:\a\").as_ptr(), w(r"D:\y").as_ptr(), 0), S_OK);
            assert_eq!(text(&out), r"D:\y");
            assert_eq!(path_combine_ex(out.as_mut_ptr(), 4, w(r"C:\a").as_ptr(), w("long").as_ptr(), 0), E_INSUFFICIENT_BUFFER);
        }
    }

    #[test]
    fn setjmp_longjmp_round_trip() {
        static mut BUF: [u8; 256] = [0; 256];
        static mut STEPS: u32 = 0;
        #[inline(never)]
        unsafe extern "win64" fn jump() -> ! { upp_longjmp(std::ptr::addr_of_mut!(BUF).cast(), 0) }
        unsafe {
            let buf = std::ptr::addr_of_mut!(BUF).cast::<u8>();
            let r = std::hint::black_box(upp_intrinsic_setjmp(buf, 0));
            STEPS += 1;
            if r == 0 {
                jump();
            }
            assert_eq!((r, STEPS), (1, 2), "longjmp(buf, 0) returns 1 from setjmp");
        }
    }

    #[test]
    fn c_locale_conversions() {
        unsafe {
            let mut b = 0u8;
            assert_eq!(wcrtomb(&mut b, b'x' as u16, 0), 1);
            assert_eq!(b, b'x');
            assert_eq!(wcrtomb(&mut b, 0x424, 0), usize::MAX);
            let text = b"hi\0";
            let mut src = text.as_ptr();
            assert_eq!(mbsrtowcs(std::ptr::null_mut(), &mut src, 0, 0), 2);
            let mut out = [0u16; 4];
            assert_eq!(mbsrtowcs(out.as_mut_ptr(), &mut src, 4, 0), 2);
            assert!(src.is_null() && out[..3] == [b'h' as u16, b'i' as u16, 0]);
            let hay: Vec<u16> = "d3d11.dll".encode_utf16().chain([0]).collect();
            let needle: Vec<u16> = "11".encode_utf16().chain([0]).collect();
            assert_eq!(wcsstr(hay.as_ptr(), needle.as_ptr()), hay.as_ptr().add(3));
        }
        unsafe {
            assert_ne!(iswctype(b'7' as u16, wctype(c"digit".as_ptr())), 0);
            assert_eq!(iswctype(b'x' as u16, wctype(c"upper".as_ptr())), 0);
            assert_ne!(iswctype(0x416, wctype(c"alpha".as_ptr())), 0);
        }
        assert_eq!((towupper('ж' as u32), towlower('A' as u32)), ('Ж' as u32, 'a' as u32));
    }
}
