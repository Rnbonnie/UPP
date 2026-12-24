//! In-memory guest registry. Nothing is imported from the Linux host and nothing
//! persists across runs. A few machine keys describe installed system components.
use std::{
    collections::{BTreeMap, HashMap},
    ffi::CStr,
    ptr,
    sync::{atomic::{AtomicUsize, Ordering}, LazyLock, Mutex},
};
use tux_kernel::extra::read_utf16;

const SZ: u32 = 1;
const DWORD: u32 = 4;
const OK: i32 = 0;
const NOT_FOUND: i32 = 2;
const INVALID_HANDLE: i32 = 6;
const MORE_DATA: i32 = 234;
const NO_MORE_ITEMS: i32 = 259;
const INVALID_PARAMETER: i32 = 87;

type Value = (u32, Vec<u8>);
struct Key {
    values: BTreeMap<String, (String, Value)>,
}
struct Hive {
    keys: BTreeMap<String, Key>,
    handles: HashMap<usize, String>,
}

fn sz(s: &str) -> Value {
    (SZ, s.encode_utf16().chain([0]).flat_map(u16::to_le_bytes).collect())
}

static HIVE: LazyLock<Mutex<Hive>> = LazyLock::new(|| {
    let mut hive = Hive { keys: BTreeMap::new(), handles: HashMap::new() };
    let mut set = |path: &str, name: &str, value: Value| {
        let key = hive.keys.entry(path.to_lowercase()).or_insert(Key { values: BTreeMap::new() });
        key.values.insert(name.to_lowercase(), (name.into(), value));
    };
    let nt = r"hklm\software\microsoft\windows nt\currentversion";
    set(nt, "ProductName", sz("Windows 10 Pro"));
    set(nt, "CurrentBuild", sz("19045"));
    set(nt, "CurrentBuildNumber", sz("19045"));
    set(nt, "DisplayVersion", sz("22H2"));
    set(nt, "CurrentMajorVersionNumber", (DWORD, 10u32.to_le_bytes().to_vec()));
    set(nt, "CurrentMinorVersionNumber", (DWORD, 0u32.to_le_bytes().to_vec()));
    set(nt, "UBR", (DWORD, 3803u32.to_le_bytes().to_vec()));
    // GameInput is provided in-process by UPP (see gameinput.rs).
    set(r"hklm\software\microsoft\gameinput", "", sz(""));
    set(r"hklm\software\microsoft\gameinput", "Version", sz("10.1.26100.5644"));
    set(r"hklm\software\microsoft\gameinput", "Path", sz(r"C:\Windows\System32\GameInputRedist.dll"));
    Mutex::new(hive)
});
static NEXT: AtomicUsize = AtomicUsize::new(0x7e10_0000);

fn root(key: usize) -> Option<&'static str> {
    Some(match key as u32 {
        0x8000_0000 => "hkcr",
        0x8000_0001 => "hkcu",
        0x8000_0002 => "hklm",
        0x8000_0003 => "hku",
        _ => return None,
    })
}
fn base(hive: &Hive, key: usize) -> Option<String> {
    root(key).map(str::to_string).or_else(|| hive.handles.get(&key).cloned())
}
fn join(base: &str, sub: &str) -> String {
    let sub = sub.trim_matches('\\').to_lowercase();
    // 64-bit processes never see the WOW6432Node redirection.
    let sub = sub.replace(r"\wow6432node", "");
    if sub.is_empty() { base.into() } else { format!(r"{base}\{sub}") }
}
fn exists(hive: &Hive, path: &str) -> bool {
    root_only(path) || hive.keys.keys().any(|k| k == path || k.starts_with(&format!(r"{path}\")))
}
fn root_only(path: &str) -> bool { !path.contains('\\') }

unsafe fn text_w(p: *const u16) -> String { if p.is_null() { String::new() } else { read_utf16(p) } }
unsafe fn text_a(p: *const i8) -> String {
    if p.is_null() { String::new() } else { CStr::from_ptr(p).to_string_lossy().into_owned() }
}

fn open(key: usize, sub: &str, create: bool, out: *mut usize) -> i32 {
    if out.is_null() { return INVALID_PARAMETER; }
    let mut hive = HIVE.lock().unwrap();
    let Some(base) = base(&hive, key) else { return INVALID_HANDLE };
    let path = join(&base, sub);
    if !exists(&hive, &path) {
        if !create {
            if std::env::var_os("UPP_TRACE_REGISTRY").is_some() { eprintln!("[upp] registry: no key {path}"); }
            unsafe { *out = 0 };
            return NOT_FOUND;
        }
        hive.keys.insert(path.clone(), Key { values: BTreeMap::new() });
    }
    let h = NEXT.fetch_add(4, Ordering::Relaxed);
    hive.handles.insert(h, path);
    unsafe { *out = h };
    OK
}
unsafe extern "win64" fn open_w(key: usize, sub: *const u16, _opt: u32, _access: u32, out: *mut usize) -> i32 { open(key, &text_w(sub), false, out) }
unsafe extern "win64" fn open_a(key: usize, sub: *const i8, _opt: u32, _access: u32, out: *mut usize) -> i32 { open(key, &text_a(sub), false, out) }
unsafe extern "win64" fn open_old_w(key: usize, sub: *const u16, out: *mut usize) -> i32 { open(key, &text_w(sub), false, out) }
unsafe extern "win64" fn create_w(key: usize, sub: *const u16, _r: u32, _c: usize, _o: u32, _a: u32, _s: usize, out: *mut usize, disp: *mut u32) -> i32 {
    let rc = open(key, &text_w(sub), true, out);
    if rc == OK && !disp.is_null() { *disp = 2; }
    rc
}
unsafe extern "win64" fn create_a(key: usize, sub: *const i8, _r: u32, _c: usize, _o: u32, _a: u32, _s: usize, out: *mut usize, disp: *mut u32) -> i32 {
    let rc = open(key, &text_a(sub), true, out);
    if rc == OK && !disp.is_null() { *disp = 2; }
    rc
}
extern "win64" fn close(key: usize) -> i32 {
    if root(key).is_some() { return OK; }
    if HIVE.lock().unwrap().handles.remove(&key).is_some() { OK } else { INVALID_HANDLE }
}

fn lookup_value(key: usize, sub: &str, name: &str) -> Result<Value, i32> {
    let hive = HIVE.lock().unwrap();
    let base = base(&hive, key).ok_or(INVALID_HANDLE)?;
    let path = join(&base, sub);
    let found = hive.keys.get(&path).and_then(|k| k.values.get(&name.to_lowercase())).map(|v| v.1.clone());
    if found.is_none() && std::env::var_os("UPP_TRACE_REGISTRY").is_some() {
        eprintln!("[upp] registry: no value {path}\\{name}");
    }
    found.ok_or(NOT_FOUND)
}
/// ANSI callers receive REG_SZ data converted from UTF-16.
fn narrow((kind, data): Value) -> Value {
    if !matches!(kind, 1 | 2 | 7) { return (kind, data); }
    let units: Vec<u16> = data.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
    (kind, String::from_utf16_lossy(&units).into_bytes())
}
unsafe fn deliver(value: Value, kind: *mut u32, data: *mut u8, size: *mut u32) -> i32 {
    if !kind.is_null() { *kind = value.0; }
    if size.is_null() { return if data.is_null() { OK } else { INVALID_PARAMETER }; }
    let need = value.1.len() as u32;
    let cap = *size;
    *size = need;
    if data.is_null() { return OK; }
    if cap < need { return MORE_DATA; }
    ptr::copy_nonoverlapping(value.1.as_ptr(), data, value.1.len());
    OK
}
unsafe extern "win64" fn query_w(key: usize, name: *const u16, _r: usize, kind: *mut u32, data: *mut u8, size: *mut u32) -> i32 {
    match lookup_value(key, "", &text_w(name)) { Ok(v) => deliver(v, kind, data, size), Err(e) => e }
}
unsafe extern "win64" fn query_a(key: usize, name: *const i8, _r: usize, kind: *mut u32, data: *mut u8, size: *mut u32) -> i32 {
    match lookup_value(key, "", &text_a(name)) { Ok(v) => deliver(narrow(v), kind, data, size), Err(e) => e }
}
/// RRF_RT_* masks: REG_SZ=2, REG_EXPAND_SZ=4, REG_BINARY=8, REG_DWORD=0x10, REG_MULTI_SZ=0x20, REG_QWORD=0x40.
fn allowed(kind: u32, flags: u32) -> bool {
    let bit = match kind { 1 => 2, 2 => 4, 3 => 8, 4 => 0x10, 7 => 0x20, 11 => 0x40, 0 => 1, _ => 0 };
    flags & 0xffff == 0xffff || flags & bit != 0
}
unsafe extern "win64" fn get_w(key: usize, sub: *const u16, name: *const u16, flags: u32, kind: *mut u32, data: *mut u8, size: *mut u32) -> i32 {
    match lookup_value(key, &text_w(sub), &text_w(name)) {
        Ok(v) if allowed(v.0, flags) => deliver(v, kind, data, size),
        Ok(_) => 1630, // ERROR_UNSUPPORTED_TYPE
        Err(e) => e,
    }
}
unsafe extern "win64" fn get_a(key: usize, sub: *const i8, name: *const i8, flags: u32, kind: *mut u32, data: *mut u8, size: *mut u32) -> i32 {
    match lookup_value(key, &text_a(sub), &text_a(name)) {
        Ok(v) if allowed(v.0, flags) => deliver(narrow(v), kind, data, size),
        Ok(_) => 1630,
        Err(e) => e,
    }
}
fn store(key: usize, name: String, value: Value) -> i32 {
    let mut hive = HIVE.lock().unwrap();
    let Some(path) = base(&hive, key) else { return INVALID_HANDLE };
    let entry = hive.keys.entry(path).or_insert(Key { values: BTreeMap::new() });
    entry.values.insert(name.to_lowercase(), (name, value));
    OK
}
unsafe extern "win64" fn set_w(key: usize, name: *const u16, _r: u32, kind: u32, data: *const u8, size: u32) -> i32 {
    if data.is_null() && size != 0 { return INVALID_PARAMETER; }
    let bytes = if size == 0 { Vec::new() } else { std::slice::from_raw_parts(data, size as usize).to_vec() };
    store(key, text_w(name), (kind, bytes))
}
unsafe extern "win64" fn set_a(key: usize, name: *const i8, _r: u32, kind: u32, data: *const u8, size: u32) -> i32 {
    if data.is_null() && size != 0 { return INVALID_PARAMETER; }
    let mut bytes = if size == 0 { Vec::new() } else { std::slice::from_raw_parts(data, size as usize).to_vec() };
    if matches!(kind, 1 | 2 | 7) {
        bytes = String::from_utf8_lossy(&bytes).encode_utf16().flat_map(u16::to_le_bytes).collect();
    }
    store(key, text_a(name), (kind, bytes))
}
unsafe extern "win64" fn delete_value_w(key: usize, name: *const u16) -> i32 {
    let mut hive = HIVE.lock().unwrap();
    let Some(path) = base(&hive, key) else { return INVALID_HANDLE };
    let removed = hive.keys.get_mut(&path).and_then(|k| k.values.remove(&text_w(name).to_lowercase()));
    if removed.is_some() { OK } else { NOT_FOUND }
}
/// Immediate subkey names in sorted order.
unsafe extern "win64" fn enum_key_w(key: usize, index: u32, name: *mut u16, len: *mut u32, _r: usize, _c: usize, _cl: usize, _t: usize) -> i32 {
    if name.is_null() || len.is_null() { return INVALID_PARAMETER; }
    let hive = HIVE.lock().unwrap();
    let Some(path) = base(&hive, key) else { return INVALID_HANDLE };
    let prefix = format!(r"{path}\");
    let mut names: Vec<&str> = hive.keys.keys()
        .filter_map(|k| k.strip_prefix(&prefix)).map(|rest| rest.split('\\').next().unwrap()).collect();
    names.dedup();
    let Some(found) = names.get(index as usize) else { return NO_MORE_ITEMS };
    let units: Vec<u16> = found.encode_utf16().collect();
    if *len as usize <= units.len() { return MORE_DATA; }
    ptr::copy_nonoverlapping(units.as_ptr(), name, units.len());
    *name.add(units.len()) = 0;
    *len = units.len() as u32;
    OK
}

pub fn lookup(dll: &str, name: &str) -> Option<usize> {
    let dll = tux_kernel::registry::normalize_dll_name(dll);
    if !matches!(dll.as_str(), "advapi32.dll" | "kernelbase.dll") && !dll.starts_with("api-ms-win-core-registry-") {
        return None;
    }
    let f: *const () = match name {
        "RegOpenKeyExW" => open_w as _,
        "RegOpenKeyExA" => open_a as _,
        "RegOpenKeyW" => open_old_w as _,
        "RegCreateKeyExW" => create_w as _,
        "RegCreateKeyExA" => create_a as _,
        "RegCloseKey" => close as _,
        "RegQueryValueExW" => query_w as _,
        "RegQueryValueExA" => query_a as _,
        "RegGetValueW" => get_w as _,
        "RegGetValueA" => get_a as _,
        "RegSetValueExW" => set_w as _,
        "RegSetValueExA" => set_a as _,
        "RegDeleteValueW" => delete_value_w as _,
        "RegEnumKeyExW" => enum_key_w as _,
        _ => return None,
    };
    Some(f as usize)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn round_trip_values() {
        let mut key = 0;
        assert_eq!(open(0x8000_0002, r"SOFTWARE\Microsoft\Windows NT\CurrentVersion", false, &mut key), OK);
        let (mut kind, mut size) = (0, 0);
        let name: Vec<u16> = "CurrentBuild".encode_utf16().chain([0]).collect();
        unsafe {
            assert_eq!(query_w(key, name.as_ptr(), 0, &mut kind, ptr::null_mut(), &mut size), OK);
            assert_eq!((kind, size), (SZ, 12));
            let mut buf = [0u8; 4];
            size = 4;
            assert_eq!(query_w(key, name.as_ptr(), 0, &mut kind, buf.as_mut_ptr(), &mut size), MORE_DATA);
        }
        assert_eq!(close(key), OK);
        assert_eq!(open(0x8000_0001, r"Software\UPP\Missing", false, &mut key), NOT_FOUND);
        assert_eq!(open(0x8000_0001, r"Software\UPP", true, &mut key), OK);
        let v = [7u8, 0, 0, 0];
        let name: Vec<u16> = "N".encode_utf16().chain([0]).collect();
        unsafe { assert_eq!(set_w(key, name.as_ptr(), 0, DWORD, v.as_ptr(), 4), OK) };
        assert_eq!(lookup_value(0x8000_0001, r"software\upp", "n"), Ok((DWORD, v.to_vec())));
    }
}
