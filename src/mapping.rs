//! File mappings: CreateFileMapping, OpenFileMapping, MapViewOfFile, UnmapViewOfFile.
//! Pagefile-backed sections are memfds; file-backed ones map a duplicate of the
//! file's descriptor. Views are mmap regions, shared unless copy-on-write.
//! Section handles come from UPP's own range and CloseHandle is wrapped for them.
use std::{
    collections::HashMap,
    os::fd::{AsRawFd, FromRawFd, OwnedFd},
    sync::{Arc, LazyLock, Mutex, Weak},
};
use tux_abi::set_last_error;
use tux_kernel::handles::{get_object, KernelObject};

const INVALID_HANDLE_VALUE: usize = usize::MAX;
const FIRST_HANDLE: usize = 0x7d00_0000;
const GRANULARITY: u64 = 0x10000;

struct Section {
    fd: OwnedFd,
    size: u64,
    writable: bool,
    copy_on_write: bool,
    executable: bool,
}
#[derive(Default)]
struct State {
    handles: HashMap<usize, Arc<Section>>,
    names: HashMap<String, Weak<Section>>,
    views: HashMap<usize, (usize, Arc<Section>)>,
    next: usize,
}
static STATE: LazyLock<Mutex<State>> = LazyLock::new(Default::default);

fn new_handle(st: &mut State, section: Arc<Section>) -> usize {
    let h = FIRST_HANDLE + st.next * 4;
    st.next += 1;
    st.handles.insert(h, section);
    h
}

fn file_fd(handle: usize) -> Option<OwnedFd> {
    let Some(KernelObject::File(file)) = get_object(handle) else { return None };
    let raw = file.lock().unwrap().file.as_raw_fd();
    let dup = unsafe { libc::fcntl(raw, libc::F_DUPFD_CLOEXEC, 3) };
    (dup >= 0).then(|| unsafe { OwnedFd::from_raw_fd(dup) })
}

fn file_size(fd: &OwnedFd) -> u64 {
    let mut st: libc::stat = unsafe { std::mem::zeroed() };
    if unsafe { libc::fstat(fd.as_raw_fd(), &mut st) } == 0 { st.st_size as u64 } else { 0 }
}

fn create(file: usize, protect: u32, size: u64, name: Option<String>) -> usize {
    // PAGE_READONLY 2, READWRITE 4, WRITECOPY 8, EXECUTE_READ 0x20, EXECUTE_READWRITE 0x40, EXECUTE_WRITECOPY 0x80
    let page = protect & 0xff;
    let writable = matches!(page, 4 | 8 | 0x40 | 0x80);
    let copy_on_write = matches!(page, 8 | 0x80);
    let executable = page >= 0x10;
    if !matches!(page, 2 | 4 | 8 | 0x20 | 0x40 | 0x80) {
        set_last_error(87);
        return 0;
    }
    let mut st = STATE.lock().unwrap();
    if let Some(name) = &name {
        if let Some(existing) = st.names.get(name).and_then(Weak::upgrade) {
            let h = new_handle(&mut st, existing);
            set_last_error(183); // ERROR_ALREADY_EXISTS
            return h;
        }
    }
    let (fd, size) = if file == INVALID_HANDLE_VALUE {
        if size == 0 {
            set_last_error(87);
            return 0;
        }
        let fd = unsafe { libc::memfd_create(c"upp-section".as_ptr(), libc::MFD_CLOEXEC) };
        if fd < 0 || unsafe { libc::ftruncate(fd, size as i64) } != 0 {
            set_last_error(8); // ERROR_NOT_ENOUGH_MEMORY
            return 0;
        }
        (unsafe { OwnedFd::from_raw_fd(fd) }, size)
    } else {
        let Some(fd) = file_fd(file) else {
            set_last_error(6);
            return 0;
        };
        let current = file_size(&fd);
        let size = if size == 0 { current } else { size };
        if size == 0 {
            set_last_error(1006); // ERROR_FILE_INVALID: an empty file cannot be mapped
            return 0;
        }
        // Windows grows a file to the section size when the section is writable.
        if size > current {
            if !writable || copy_on_write || unsafe { libc::ftruncate(fd.as_raw_fd(), size as i64) } != 0 {
                set_last_error(8);
                return 0;
            }
        }
        (fd, size)
    };
    let section = Arc::new(Section { fd, size, writable, copy_on_write, executable });
    if let Some(name) = name {
        st.names.insert(name, Arc::downgrade(&section));
    }
    set_last_error(0);
    new_handle(&mut st, section)
}

unsafe fn name_w(p: *const u16) -> Option<String> { (!p.is_null()).then(|| tux_kernel::extra::read_utf16(p)) }
unsafe fn name_a(p: *const i8) -> Option<String> {
    (!p.is_null()).then(|| std::ffi::CStr::from_ptr(p).to_string_lossy().into_owned())
}
fn size64(high: u32, low: u32) -> u64 { (high as u64) << 32 | low as u64 }

unsafe extern "win64" fn create_w(file: usize, _sa: usize, protect: u32, high: u32, low: u32, name: *const u16) -> usize {
    create(file, protect, size64(high, low), name_w(name))
}
unsafe extern "win64" fn create_a(file: usize, _sa: usize, protect: u32, high: u32, low: u32, name: *const i8) -> usize {
    create(file, protect, size64(high, low), name_a(name))
}
unsafe extern "win64" fn create_from_app(file: usize, _sa: usize, protect: u32, size: u64, name: *const u16) -> usize {
    create(file, protect, size, name_w(name))
}

fn open_named(name: Option<String>) -> usize {
    let mut st = STATE.lock().unwrap();
    match name.and_then(|n| st.names.get(&n).and_then(Weak::upgrade)) {
        Some(section) => new_handle(&mut st, section),
        None => {
            set_last_error(2);
            0
        }
    }
}
unsafe extern "win64" fn open_w(_access: u32, _inherit: i32, name: *const u16) -> usize { open_named(name_w(name)) }
unsafe extern "win64" fn open_a(_access: u32, _inherit: i32, name: *const i8) -> usize { open_named(name_a(name)) }

fn map(handle: usize, access: u32, offset: u64, bytes: usize, base: usize) -> usize {
    // FILE_MAP_COPY 1, WRITE 2, READ 4, ALL_ACCESS 0xf001f, EXECUTE 0x20
    let Some(section) = STATE.lock().unwrap().handles.get(&handle).cloned() else {
        set_last_error(6);
        return 0;
    };
    if offset % GRANULARITY != 0 || offset >= section.size {
        set_last_error(1132); // ERROR_MAPPED_ALIGNMENT
        return 0;
    }
    let len = if bytes == 0 { (section.size - offset) as usize } else { bytes };
    if offset + len as u64 > section.size {
        set_last_error(8);
        return 0;
    }
    let write = access & 2 != 0 || access == 0xf001f;
    let copy = access & 1 != 0 && access != 0xf001f || section.copy_on_write;
    if write && !section.writable {
        set_last_error(5);
        return 0;
    }
    let mut prot = libc::PROT_READ;
    if write || copy { prot |= libc::PROT_WRITE; }
    if access & 0x20 != 0 && section.executable { prot |= libc::PROT_EXEC; }
    let mut flags = if copy { libc::MAP_PRIVATE } else { libc::MAP_SHARED };
    if base != 0 { flags |= libc::MAP_FIXED_NOREPLACE; }
    let p = unsafe { libc::mmap(base as *mut _, len, prot, flags, section.fd.as_raw_fd(), offset as i64) };
    if p == libc::MAP_FAILED || (base != 0 && p as usize != base) {
        set_last_error(if base != 0 { 487 } else { 8 });
        return 0;
    }
    STATE.lock().unwrap().views.insert(p as usize, (len, section));
    p as usize
}
extern "win64" fn map_view(handle: usize, access: u32, high: u32, low: u32, bytes: usize) -> usize {
    map(handle, access, size64(high, low), bytes, 0)
}
extern "win64" fn map_view_ex(handle: usize, access: u32, high: u32, low: u32, bytes: usize, base: usize) -> usize {
    map(handle, access, size64(high, low), bytes, base)
}
extern "win64" fn map_view_from_app(handle: usize, access: u32, offset: u64, bytes: usize) -> usize {
    map(handle, access, offset, bytes, 0)
}

extern "win64" fn unmap(addr: usize) -> i32 {
    let Some((len, _)) = STATE.lock().unwrap().views.remove(&addr) else {
        set_last_error(487); // ERROR_INVALID_ADDRESS
        return 0;
    };
    unsafe { libc::munmap(addr as *mut _, len) };
    1
}
extern "win64" fn unmap_ex(addr: usize, _flags: u32) -> i32 { unmap(addr) }
extern "win64" fn flush(addr: usize, bytes: usize) -> i32 {
    let st = STATE.lock().unwrap();
    let Some((&start, &(len, _))) = st.views.iter().find(|(s, (l, _))| (**s..**s + *l).contains(&addr)) else {
        set_last_error(487);
        return 0;
    };
    let page = addr & !0xfff;
    let end = if bytes == 0 { start + len } else { (addr + bytes).min(start + len) };
    (unsafe { libc::msync(page as *mut _, end - page, libc::MS_SYNC) } == 0) as i32
}

/// Section handles are UPP's; every other handle goes to TuxCity.
extern "win64" fn close_handle(handle: usize) -> i32 {
    if (FIRST_HANDLE..FIRST_HANDLE + 0x0100_0000).contains(&handle) {
        if STATE.lock().unwrap().handles.remove(&handle).is_some() {
            return 1;
        }
    }
    tux_kernel::kernel32::win_close_handle(handle)
}

pub fn lookup(dll: &str, name: &str) -> Option<usize> {
    let dll = tux_kernel::registry::normalize_dll_name(dll);
    let kernel = matches!(dll.as_str(), "kernel32.dll" | "kernelbase.dll") || dll.starts_with("api-ms-win-core-");
    if !kernel {
        return None;
    }
    let f: *const () = match name {
        "CreateFileMappingW" => create_w as _,
        "CreateFileMappingA" => create_a as _,
        "CreateFileMappingFromApp" => create_from_app as _,
        "OpenFileMappingW" => open_w as _,
        "OpenFileMappingA" => open_a as _,
        "MapViewOfFile" => map_view as _,
        "MapViewOfFileEx" => map_view_ex as _,
        "MapViewOfFileFromApp" => map_view_from_app as _,
        "UnmapViewOfFile" => unmap as _,
        "UnmapViewOfFileEx" => unmap_ex as _,
        "FlushViewOfFile" => flush as _,
        "CloseHandle" => close_handle as _,
        _ => return None,
    };
    Some(f as usize)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn named_sections_share_memory_and_close() {
        let name: Vec<u16> = "Local\\UppTest".encode_utf16().chain([0]).collect();
        unsafe {
            let a = create_w(INVALID_HANDLE_VALUE, 0, 4, 0, 0x20000, name.as_ptr());
            assert_ne!(a, 0);
            // The same name opens the existing section (ERROR_ALREADY_EXISTS on Windows).
            let b = create_w(INVALID_HANDLE_VALUE, 0, 4, 0, 0x20000, name.as_ptr());
            let c = open_w(0xf001f, 0, name.as_ptr());
            let (va, vb, vc) = (map_view(a, 2, 0, 0, 0), map_view(b, 4, 0, 0, 0), map_view(c, 0xf001f, 0, 0x10000, 0x1000));
            assert!(va != 0 && vb != 0 && vc != 0);
            *(va as *mut u32).add(0x4000) = 0xdead_beef;
            assert_eq!(*(vb as *const u32).add(0x4000), 0xdead_beef);
            assert_eq!(*(vc as *const u32), 0xdead_beef);
            assert_eq!(unmap(vc), 1);
            assert_eq!(map_view(a, 2, 0, 0x8000, 0), 0); // offset not 64 KiB aligned
            assert_eq!(unmap(va), 1);
            assert_eq!(unmap(va), 0);
            assert_eq!(unmap(vb), 1);
            for h in [a, b, c] {
                assert_eq!(close_handle(h), 1);
            }
            assert_eq!(open_w(4, 0, name.as_ptr()), 0);
        }
    }

    #[test]
    fn file_backed_read_only_view() {
        use std::io::Write;
        let path = std::env::temp_dir().join(format!("upp-map-{}", std::process::id()));
        std::fs::File::create(&path).unwrap().write_all(b"mapped file contents").unwrap();
        let file = std::fs::File::open(&path).unwrap();
        let handle = tux_kernel::handles::alloc_handle(KernelObject::File(Arc::new(Mutex::new(
            tux_kernel::handles::FileState { file, path: path.clone() },
        ))));
        unsafe {
            let section = create_a(handle, 0, 2, 0, 0, std::ptr::null());
            assert_ne!(section, 0);
            assert_eq!(map_view(section, 2, 0, 0, 0), 0); // write access on a read-only section
            let view = map_view(section, 4, 0, 0, 0);
            assert_eq!(std::slice::from_raw_parts(view as *const u8, 20), b"mapped file contents");
            assert_eq!(unmap(view), 1);
            assert_eq!(close_handle(section), 1);
        }
        assert_eq!(close_handle(handle), 1);
        std::fs::remove_file(path).unwrap();
    }
}
