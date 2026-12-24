//! Static TLS for DLLs loaded at run time, in every existing thread.
//! Windows gives each running thread a block for a newly loaded module's `.tls` data.
//! TuxCity fills the slot only for the loading thread, so other threads read NULL from
//! their TLS array (vkd3d-proton's d3d12core.dll crashed this way in Minecraft).
//! After LoadLibrary, each other thread reports its TEB from a signal handler (no
//! allocation or locking there) and the loading thread fills the empty slots.
use crate::loader_ctx::ModuleManager;
use std::{
    cell::Cell,
    collections::HashSet,
    fs,
    sync::{
        atomic::{AtomicU32, AtomicUsize, Ordering},
        Mutex, Once,
    },
};
use tux_abi::teb::MAX_STATIC_TLS_MODULES;
use tux_kernel::sync::{futex_wait, futex_wake};

#[derive(Clone, Copy)]
struct Template {
    index: usize,
    data: usize,
    data_len: usize,
    zero_len: usize,
}

static TEMPLATES: Mutex<Vec<Template>> = Mutex::new(Vec::new());
static SEEN: Mutex<Option<HashSet<String>>> = Mutex::new(None);
static LOADED: AtomicUsize = AtomicUsize::new(0);
static INSTALL: Once = Once::new();

struct Reply {
    teb: AtomicUsize,
    done: AtomicU32,
}

fn signal() -> i32 { libc::SIGRTMIN() + 7 }

extern "C" fn report(_: i32, info: *mut libc::siginfo_t, _: *mut libc::c_void) {
    unsafe {
        let reply = &*((*info).si_value().sival_ptr as *const Reply);
        reply.teb.store(tux_abi::current_teb() as usize, Ordering::Release);
        reply.done.store(1, Ordering::Release);
        futex_wake(&reply.done, 1);
    }
}

fn ask_teb(tid: i32) -> Option<usize> {
    INSTALL.call_once(|| unsafe {
        let mut sa: libc::sigaction = std::mem::zeroed();
        sa.sa_sigaction = report as *const () as usize;
        sa.sa_flags = libc::SA_SIGINFO | libc::SA_RESTART;
        libc::sigaction(signal(), &sa, std::ptr::null_mut());
    });
    // Leaked on timeout: a late handler may still write into it.
    let reply = Box::leak(Box::new(Reply { teb: AtomicUsize::new(0), done: AtomicU32::new(0) }));
    unsafe {
        let mut info: libc::siginfo_t = std::mem::zeroed();
        let raw = &mut info as *mut libc::siginfo_t as *mut u8;
        (raw as *mut i32).write(signal());
        (raw.add(8) as *mut i32).write(libc::SI_QUEUE);
        (raw.add(16) as *mut i32).write(libc::getpid());
        (raw.add(20) as *mut u32).write(libc::getuid());
        (raw.add(24) as *mut usize).write(reply as *const Reply as usize);
        if libc::syscall(libc::SYS_rt_tgsigqueueinfo, libc::getpid(), tid, signal(), &info) != 0 {
            return None;
        }
    }
    for _ in 0..20 {
        if reply.done.load(Ordering::Acquire) == 1 {
            let teb = reply.teb.load(Ordering::Acquire);
            drop(unsafe { Box::from_raw(reply as *mut Reply) });
            return (teb != 0).then_some(teb);
        }
        let _ = futex_wait(&reply.done, 0, 5);
    }
    None
}

/// Gives `teb` a block for every registered template whose slot is still empty.
unsafe fn fill(teb: usize, templates: &[Template]) -> usize {
    let array = (*(teb as *const tux_abi::teb::Teb)).tls_pointer as *mut *mut u8;
    if array.is_null() {
        return 0;
    }
    let mut filled = 0;
    for t in templates.iter().filter(|t| t.index < MAX_STATIC_TLS_MODULES) {
        let slot = array.add(t.index);
        if !slot.read_volatile().is_null() {
            continue;
        }
        let mut block = vec![0u8; (t.data_len + t.zero_len).max(16)].into_boxed_slice();
        if t.data != 0 && t.data_len != 0 {
            std::ptr::copy_nonoverlapping(t.data as *const u8, block.as_mut_ptr(), t.data_len);
        }
        slot.write_volatile(Box::into_raw(block) as *mut u8);
        filled += 1;
    }
    filled
}

fn spread(templates: &[Template]) {
    let me = unsafe { libc::gettid() };
    let Ok(tasks) = fs::read_dir("/proc/self/task") else { return };
    let mut threads = 0;
    for tid in tasks.flatten().filter_map(|e| e.file_name().to_str()?.parse::<i32>().ok()) {
        if tid == me {
            continue;
        }
        // Host-only threads (Wayland, audio) have no TEB and are skipped.
        if let Some(teb) = ask_teb(tid) {
            if unsafe { fill(teb, templates) } > 0 {
                threads += 1;
            }
        }
    }
    if threads > 0 && std::env::var_os("UPP_TRACE_TLS").is_some() {
        eprintln!("[upp] static TLS of {} module(s) added to {threads} running thread(s)", templates.len());
    }
}

/// Registers the TLS templates of `module` and its import dependencies, then fills
/// the slots of every other thread. Cheap when nothing new was loaded.
pub fn after_load(module: usize) {
    let Some(mgr) = ModuleManager::global() else { return };
    let count = mgr.loaded_count();
    if module == 0 || LOADED.swap(count, Ordering::AcqRel) == count {
        return;
    }
    let Some(path) = tux_kernel::handles::lookup_module_path_via_hook(module) else { return };
    let Some(first) = path.rsplit(['/', '\\']).next().map(tux_kernel::registry::normalize_dll_name) else { return };
    let mut new = Vec::new();
    {
        let mut seen = SEEN.lock().unwrap();
        let seen = seen.get_or_insert_with(HashSet::new);
        let mut queue = vec![first];
        while let Some(name) = queue.pop() {
            if !seen.insert(name.clone()) {
                continue;
            }
            // Only already-mapped modules: imports are resolved at load time, so this
            // never loads anything new. HLE DLLs have no companion file and are skipped.
            let Some(m) = mgr.get_or_load_companion(&name) else { continue };
            if let Some(tls) = &m.image.static_tls {
                let index = unsafe { (tls.index_va as *const u32).read_unaligned() } as usize;
                new.push(Template { index, data: tls.raw_data_va, data_len: tls.raw_data_len, zero_len: tls.zero_fill_len });
            }
            if let Ok(pe) = fs::read(&m.path).ok().as_deref().map(tux_pe::PeFile::parse).transpose() {
                if let Some(pe) = pe {
                    queue.extend(pe.imports.iter().map(|d| tux_kernel::registry::normalize_dll_name(&d.dll_name)));
                }
            }
        }
    }
    if new.is_empty() {
        return;
    }
    let mut templates = TEMPLATES.lock().unwrap();
    templates.extend(new);
    spread(&templates);
}

thread_local!(static INSIDE: Cell<bool> = const { Cell::new(false) });
static NEXT: [AtomicUsize; 4] = [const { AtomicUsize::new(0) }; 4];

fn next(slot: usize) -> usize { NEXT[slot].load(Ordering::Acquire) }
unsafe extern "win64" fn load_w(name: usize) -> usize {
    let h = std::mem::transmute::<usize, unsafe extern "win64" fn(usize) -> usize>(next(0))(name);
    after_load(h);
    h
}
unsafe extern "win64" fn load_a(name: usize) -> usize {
    let h = std::mem::transmute::<usize, unsafe extern "win64" fn(usize) -> usize>(next(1))(name);
    after_load(h);
    h
}
unsafe extern "win64" fn load_ex_w(name: usize, file: usize, flags: u32) -> usize {
    let h = std::mem::transmute::<usize, unsafe extern "win64" fn(usize, usize, u32) -> usize>(next(2))(name, file, flags);
    after_load(h);
    h
}
unsafe extern "win64" fn load_ex_a(name: usize, file: usize, flags: u32) -> usize {
    let h = std::mem::transmute::<usize, unsafe extern "win64" fn(usize, usize, u32) -> usize>(next(3))(name, file, flags);
    after_load(h);
    h
}

/// Wraps LoadLibrary around whatever the rest of the resolver chain provides.
pub fn lookup(dll: &str, name: &str) -> Option<usize> {
    let (slot, wrapper) = match name {
        "LoadLibraryW" => (0, load_w as *const () as usize),
        "LoadLibraryA" => (1, load_a as *const () as usize),
        "LoadLibraryExW" => (2, load_ex_w as *const () as usize),
        "LoadLibraryExA" => (3, load_ex_a as *const () as usize),
        _ => return None,
    };
    if INSIDE.with(|i| i.get()) {
        return None;
    }
    INSIDE.with(|i| i.set(true));
    let target = tux_kernel::lookup_export(dll, name);
    INSIDE.with(|i| i.set(false));
    NEXT[slot].store(target?, Ordering::Release);
    Some(wrapper)
}
