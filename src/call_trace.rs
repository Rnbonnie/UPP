//! Debug aid: `UPP_TRACE_CALLS=1` counts guest calls into every host (HLE) export and
//! prints the busiest ones every few seconds. Each resolved import gets a stub:
//!   movabs rax, &counter; lock inc qword [rax]; jmp [rip]; dq target
//! rax is scratch on entry in the Win64 convention, so arguments pass through untouched.
use std::{
    cell::Cell,
    sync::{
        atomic::{AtomicU64, Ordering},
        Mutex, Once,
    },
    time::Duration,
};

struct Entry {
    name: String,
    count: &'static AtomicU64,
}
static ENTRIES: Mutex<Vec<Entry>> = Mutex::new(Vec::new());
static mut PAGE: (usize, usize) = (0, 0); // next free byte, end
static START: Once = Once::new();
thread_local!(static INSIDE: Cell<bool> = const { Cell::new(false) });

pub fn enabled() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("UPP_TRACE_CALLS").is_some())
}

/// Executable memory for stubs; safe to call from any thread.
pub unsafe fn alloc_stub(size: usize) -> Option<*mut u8> {
    static LOCK: Mutex<()> = Mutex::new(());
    let _guard = LOCK.lock().unwrap();
    if PAGE.0 + size > PAGE.1 {
        let len = 1 << 20;
        let p = libc::mmap(std::ptr::null_mut(), len, libc::PROT_READ | libc::PROT_WRITE | libc::PROT_EXEC,
                           libc::MAP_PRIVATE | libc::MAP_ANONYMOUS, -1, 0);
        if p == libc::MAP_FAILED { return None; }
        PAGE = (p as usize, p as usize + len);
    }
    let at = PAGE.0 as *mut u8;
    PAGE.0 += size;
    Some(at)
}

fn report() {
    loop {
        std::thread::sleep(Duration::from_secs(5));
        let entries = ENTRIES.lock().unwrap();
        let mut top: Vec<(u64, &str)> = entries.iter().map(|e| (e.count.swap(0, Ordering::Relaxed), e.name.as_str())).collect();
        top.sort_unstable_by(|a, b| b.0.cmp(&a.0));
        let list: Vec<String> = top.iter().take(200).filter(|t| t.0 > 0).map(|(c, n)| format!("{n} x{c}")).collect();
        eprintln!("[upp-calls] last 5 s: {}", if list.is_empty() { "none".into() } else { list.join(", ") });
    }
}

/// Wraps the host export another resolver would return for `dll!name`.
pub fn wrap(dll: &str, name: &str) -> Option<usize> {
    if !enabled() || INSIDE.with(|i| i.get()) {
        return None;
    }
    INSIDE.with(|i| i.set(true));
    let target = tux_kernel::lookup_export(dll, name);
    INSIDE.with(|i| i.set(false));
    let target = target?;
    START.call_once(|| { std::thread::spawn(report); });
    let count: &'static AtomicU64 = Box::leak(Box::new(AtomicU64::new(0)));
    let mut code = Vec::with_capacity(32);
    code.extend_from_slice(&[0x48, 0xb8]);
    code.extend_from_slice(&(count as *const AtomicU64 as u64).to_le_bytes());
    code.extend_from_slice(&[0xf0, 0x48, 0xff, 0x00]); // lock inc qword [rax]
    code.extend_from_slice(&[0xff, 0x25, 0, 0, 0, 0]); // jmp [rip+0]
    code.extend_from_slice(&(target as u64).to_le_bytes());
    let mut entries = ENTRIES.lock().unwrap();
    let stub = unsafe { alloc_stub(code.len())? };
    unsafe { std::ptr::copy_nonoverlapping(code.as_ptr(), stub, code.len()) };
    entries.push(Entry { name: format!("{}!{name}", tux_kernel::registry::normalize_dll_name(dll)), count });
    Some(stub as usize)
}
