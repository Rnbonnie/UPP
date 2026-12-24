//! SuspendThread, ResumeThread, GetThreadContext and SetThreadContext for running threads.
//! Managed runtimes (.NET Native GC) suspend other threads and inspect their registers.
//! A real-time signal stops the target in its handler, which publishes the ucontext.
//!
//! A thread interrupted inside host code (Rust, libc) may hold a host lock, so it
//! is not parked: the caller receives a register snapshot and the thread runs on.
//! Runtimes only redirect threads stopped in guest code, where parking is safe and
//! SetThreadContext edits take effect when the handler returns.
use std::{
    cell::UnsafeCell,
    collections::HashMap,
    ptr,
    sync::{
        atomic::{AtomicPtr, AtomicU32, Ordering},
        Arc, LazyLock, Mutex, Once, OnceLock,
    },
};
use tux_kernel::{
    handles::{get_object, KernelObject},
    sync::{futex_wait, futex_wake},
};

const RUNNING: u32 = 0;
const PARKED: u32 = 1;
const SNAPSHOT: u32 = 2;

struct Slot {
    count: AtomicU32,
    state: AtomicU32,
    ctx: AtomicPtr<libc::ucontext_t>,
    snap: UnsafeCell<(libc::ucontext_t, libc::_libc_fpstate)>,
}
unsafe impl Sync for Slot {}
unsafe impl Send for Slot {}

/// Handles cached at SuspendThread time. A parked thread may hold the kernel's
/// handle table lock, so later calls must not look the handle up again.
static CACHE: LazyLock<Mutex<HashMap<usize, (u32, Arc<Slot>)>>> = LazyLock::new(Default::default);
static BY_TID: LazyLock<Mutex<HashMap<u32, Arc<Slot>>>> = LazyLock::new(Default::default);
static INSTALL: Once = Once::new();
static HOST: OnceLock<Vec<(usize, usize)>> = OnceLock::new();

fn signal() -> i32 { libc::SIGRTMIN() + 6 }

/// Executable segments of every ELF object loaded into the host process.
fn host_ranges() -> Vec<(usize, usize)> {
    unsafe extern "C" fn each(info: *mut libc::dl_phdr_info, _: usize, out: *mut libc::c_void) -> i32 {
        let out = &mut *(out as *mut Vec<(usize, usize)>);
        let info = &*info;
        for i in 0..info.dlpi_phnum as usize {
            let ph = &*info.dlpi_phdr.add(i);
            if ph.p_type == libc::PT_LOAD && ph.p_flags & libc::PF_X != 0 {
                let start = info.dlpi_addr as usize + ph.p_vaddr as usize;
                out.push((start, start + ph.p_memsz as usize));
            }
        }
        0
    }
    let mut out = Vec::new();
    unsafe { libc::dl_iterate_phdr(Some(each), &mut out as *mut _ as *mut libc::c_void) };
    out
}
fn in_host(rip: usize) -> bool {
    HOST.get().is_some_and(|r| r.iter().any(|&(a, b)| (a..b).contains(&rip)))
}

extern "C" fn on_signal(_: i32, info: *mut libc::siginfo_t, ctx: *mut libc::c_void) {
    unsafe {
        let slot = &*((*info).si_value().sival_ptr as *const Slot);
        let uc = ctx as *mut libc::ucontext_t;
        if in_host((*uc).uc_mcontext.gregs[libc::REG_RIP as usize] as usize) {
            let snap = &mut *slot.snap.get();
            snap.0 = *uc;
            if !(*uc).uc_mcontext.fpregs.is_null() {
                snap.1 = *(*uc).uc_mcontext.fpregs;
                snap.0.uc_mcontext.fpregs = &mut snap.1;
            }
            slot.ctx.store(&mut snap.0, Ordering::Release);
            slot.state.store(SNAPSHOT, Ordering::Release);
            futex_wake(&slot.state, i32::MAX);
            return;
        }
        slot.ctx.store(uc, Ordering::Release);
        slot.state.store(PARKED, Ordering::Release);
        futex_wake(&slot.state, i32::MAX);
        loop {
            let n = slot.count.load(Ordering::Acquire);
            if n == 0 { break; }
            let _ = futex_wait(&slot.count, n, u32::MAX);
        }
        slot.ctx.store(ptr::null_mut(), Ordering::Release);
        slot.state.store(RUNNING, Ordering::Release);
        futex_wake(&slot.state, i32::MAX);
    }
}

fn install() {
    INSTALL.call_once(|| unsafe {
        let _ = HOST.set(host_ranges());
        let mut sa: libc::sigaction = std::mem::zeroed();
        sa.sa_sigaction = on_signal as *const () as usize;
        sa.sa_flags = libc::SA_SIGINFO | libc::SA_RESTART;
        libc::sigaction(signal(), &sa, ptr::null_mut());
    });
}

fn cached(handle: usize) -> Option<(u32, Arc<Slot>)> {
    CACHE.lock().unwrap().get(&handle).cloned()
}

/// A started thread other than the caller. Not-yet-started and current threads
/// keep TuxCity's counter semantics.
fn lookup_target(handle: usize) -> Option<(u32, Arc<Slot>)> {
    if let Some(hit) = cached(handle) { return Some(hit); }
    let Some(KernelObject::Thread(state)) = get_object(handle) else { return None };
    let tid = state.tid.load(Ordering::Acquire);
    let me = unsafe { libc::gettid() } as u32;
    if tid == 0 || tid == me || state.finished.load(Ordering::Acquire) != 0 { return None; }
    let slot = BY_TID.lock().unwrap().entry(tid).or_insert_with(|| Arc::new(Slot {
        count: AtomicU32::new(0),
        state: AtomicU32::new(RUNNING),
        ctx: AtomicPtr::new(ptr::null_mut()),
        snap: UnsafeCell::new(unsafe { std::mem::zeroed() }),
    })).clone();
    CACHE.lock().unwrap().insert(handle, (tid, slot.clone()));
    Some((tid, slot))
}

fn send(tid: u32, slot: &Arc<Slot>) -> bool {
    unsafe {
        let mut info: libc::siginfo_t = std::mem::zeroed();
        let raw = &mut info as *mut libc::siginfo_t as *mut u8;
        (raw as *mut i32).write(signal());
        (raw.add(8) as *mut i32).write(libc::SI_QUEUE);
        (raw.add(16) as *mut i32).write(libc::getpid());
        (raw.add(20) as *mut u32).write(libc::getuid());
        (raw.add(24) as *mut usize).write(Arc::as_ptr(slot) as usize);
        libc::syscall(libc::SYS_rt_tgsigqueueinfo, libc::getpid(), tid as i32, signal(), &info) == 0
    }
}

static SUSPENDS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

extern "win64" fn suspend(handle: usize) -> u32 {
    if std::env::var_os("UPP_TRACE_SUSPEND").is_some() {
        let n = SUSPENDS.fetch_add(1, Ordering::Relaxed) + 1;
        if n.is_power_of_two() || n % 1000 == 0 {
            eprintln!("[upp] SuspendThread #{n} at {} ms", crate::user32::tick());
        }
    }
    let Some((tid, slot)) = lookup_target(handle) else {
        return tux_kernel::threads::win_suspend_thread(handle);
    };
    install();
    let previous = slot.count.fetch_add(1, Ordering::AcqRel);
    if previous == 0 {
        if !send(tid, &slot) {
            slot.count.fetch_sub(1, Ordering::AcqRel);
            CACHE.lock().unwrap().remove(&handle);
            tux_abi::set_last_error(5);
            return u32::MAX;
        }
        while slot.state.load(Ordering::Acquire) == RUNNING {
            let _ = futex_wait(&slot.state, RUNNING, 100);
        }
    }
    previous
}

extern "win64" fn resume(handle: usize) -> u32 {
    let Some((_, slot)) = cached(handle) else {
        return tux_kernel::threads::win_resume_thread(handle);
    };
    let mut n = slot.count.load(Ordering::Acquire);
    while n != 0 {
        match slot.count.compare_exchange(n, n - 1, Ordering::AcqRel, Ordering::Acquire) {
            Ok(_) => {
                if n == 1 {
                    if slot.state.load(Ordering::Acquire) == SNAPSHOT {
                        slot.ctx.store(ptr::null_mut(), Ordering::Release);
                        slot.state.store(RUNNING, Ordering::Release);
                    }
                    futex_wake(&slot.count, i32::MAX);
                    // Return only after the handler has left, so a following
                    // SuspendThread always delivers a fresh signal.
                    while slot.state.load(Ordering::Acquire) == PARKED {
                        let _ = futex_wait(&slot.state, PARKED, 100);
                    }
                }
                return n;
            }
            Err(now) => n = now,
        }
    }
    0
}

// Offsets in the x64 CONTEXT structure.
const FLAGS: usize = 0x30;
const MXCSR: usize = 0x34;
const SEGS: usize = 0x38;
const EFLAGS: usize = 0x44;
const RAX: usize = 0x78;
const RIP: usize = 0xf8;
const FLTSAVE: usize = 0x100;
const CONTROL: u32 = 1;
const INTEGER: u32 = 2;
const SEGMENTS: u32 = 4;
const FLOATING: u32 = 8;

/// Windows integer register order (Rax..R15) as glibc gregs indices.
fn integer_regs() -> [usize; 16] {
    use libc::*;
    [REG_RAX, REG_RCX, REG_RDX, REG_RBX, REG_RSP, REG_RBP, REG_RSI, REG_RDI,
     REG_R8, REG_R9, REG_R10, REG_R11, REG_R12, REG_R13, REG_R14, REG_R15].map(|r| r as usize)
}

fn stopped_context(handle: usize, writable: bool) -> Option<*mut libc::ucontext_t> {
    let (_, slot) = cached(handle)?;
    if writable && slot.state.load(Ordering::Acquire) != PARKED { return None; }
    let ctx = slot.ctx.load(Ordering::Acquire);
    (!ctx.is_null()).then_some(ctx)
}

unsafe extern "win64" fn get_context(handle: usize, out: *mut u8) -> i32 {
    if out.is_null() { tux_abi::set_last_error(998); return 0; }
    let Some(uc) = stopped_context(handle, false) else {
        tux_abi::set_last_error(5);
        return 0;
    };
    let flags = (out.add(FLAGS) as *const u32).read_unaligned() & 0xff;
    let g = &(*uc).uc_mcontext.gregs;
    let w = |off: usize, v: u64| (out.add(off) as *mut u64).write_unaligned(v);
    if flags & CONTROL != 0 {
        w(RIP, g[libc::REG_RIP as usize] as u64);
        w(RAX + 4 * 8, g[libc::REG_RSP as usize] as u64);
        w(RAX + 5 * 8, g[libc::REG_RBP as usize] as u64);
        (out.add(EFLAGS) as *mut u32).write_unaligned(g[libc::REG_EFL as usize] as u32);
        (out.add(SEGS) as *mut u16).write_unaligned(0x33);
        (out.add(SEGS + 10) as *mut u16).write_unaligned(0x2b);
    }
    if flags & INTEGER != 0 {
        for (i, r) in integer_regs().into_iter().enumerate() {
            if i != 4 && i != 5 { w(RAX + i * 8, g[r] as u64); }
        }
    }
    if flags & SEGMENTS != 0 {
        for (i, v) in [0x2bu16, 0x2b, 0x53, 0x2b].into_iter().enumerate() {
            (out.add(SEGS + 2 + i * 2) as *mut u16).write_unaligned(v);
        }
    }
    let fp = (*uc).uc_mcontext.fpregs;
    if flags & FLOATING != 0 && !fp.is_null() {
        // glibc's _libc_fpstate is the 512-byte FXSAVE image Windows stores in FltSave.
        ptr::copy_nonoverlapping(fp as *const u8, out.add(FLTSAVE), 512);
        (out.add(MXCSR) as *mut u32).write_unaligned((*fp).mxcsr);
    }
    1
}

unsafe extern "win64" fn set_context(handle: usize, ctx: *const u8) -> i32 {
    if ctx.is_null() { tux_abi::set_last_error(998); return 0; }
    let Some(uc) = stopped_context(handle, true) else {
        tux_abi::set_last_error(5);
        return 0;
    };
    let flags = (ctx.add(FLAGS) as *const u32).read_unaligned() & 0xff;
    let g = &mut (*uc).uc_mcontext.gregs;
    let r = |off: usize| (ctx.add(off) as *const u64).read_unaligned() as i64;
    if flags & CONTROL != 0 {
        g[libc::REG_RIP as usize] = r(RIP);
        g[libc::REG_RSP as usize] = r(RAX + 4 * 8);
        g[libc::REG_RBP as usize] = r(RAX + 5 * 8);
        // Only user-modifiable flags: CF PF AF ZF SF TF DF OF.
        let user = 0xdd5i64;
        let wanted = (ctx.add(EFLAGS) as *const u32).read_unaligned() as i64;
        g[libc::REG_EFL as usize] = (g[libc::REG_EFL as usize] & !user) | (wanted & user);
    }
    if flags & INTEGER != 0 {
        for (i, reg) in integer_regs().into_iter().enumerate() {
            if i != 4 && i != 5 { g[reg] = r(RAX + i * 8); }
        }
    }
    let fp = (*uc).uc_mcontext.fpregs;
    if flags & FLOATING != 0 && !fp.is_null() {
        ptr::copy_nonoverlapping(ctx.add(FLTSAVE), fp as *mut u8, 512);
    }
    1
}

pub fn lookup(dll: &str, name: &str) -> Option<usize> {
    let dll = tux_kernel::registry::normalize_dll_name(dll);
    if !matches!(dll.as_str(), "kernel32.dll" | "kernelbase.dll") && !dll.starts_with("api-ms-win-core-processthreads-") {
        return None;
    }
    let f: *const () = match name {
        "SuspendThread" => suspend as _,
        "ResumeThread" => resume as _,
        "GetThreadContext" => get_context as _,
        "SetThreadContext" => set_context as _,
        _ => return None,
    };
    Some(f as usize)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicU64;

    fn handle_for(tid: u32) -> usize {
        tux_kernel::handles::alloc_handle(KernelObject::Thread(Arc::new(tux_kernel::handles::ThreadState {
            tid: AtomicU32::new(tid),
            suspend_count: AtomicU32::new(0),
            priority: Default::default(),
            finished: AtomicU32::new(0),
            exit_code: AtomicU32::new(259),
        })))
    }
    fn context() -> Vec<u8> {
        let mut ctx = vec![0u8; 0x4d0];
        ctx[FLAGS..FLAGS + 4].copy_from_slice(&(0x10_0000u32 | CONTROL | INTEGER | FLOATING).to_le_bytes());
        ctx
    }

    #[test]
    fn guest_code_parks_and_host_code_snapshots() {
        // Guest stand-in outside every ELF image: loop until *rdi != 0, then return.
        let code: [u8; 9] = [0x48, 0x8b, 0x07, 0x48, 0x85, 0xc0, 0x74, 0xf8, 0xc3];
        let page = unsafe {
            let p = libc::mmap(ptr::null_mut(), 4096, libc::PROT_READ | libc::PROT_WRITE | libc::PROT_EXEC,
                libc::MAP_PRIVATE | libc::MAP_ANONYMOUS, -1, 0) as *mut u8;
            ptr::copy_nonoverlapping(code.as_ptr(), p, code.len());
            p as usize
        };
        static STOP: AtomicU64 = AtomicU64::new(0);
        let (tx, rx) = std::sync::mpsc::channel();
        let worker = std::thread::spawn(move || {
            tx.send(unsafe { libc::gettid() } as u32).unwrap();
            let f: extern "C" fn(*const AtomicU64) = unsafe { std::mem::transmute(page) };
            f(&STOP);
        });
        let h = handle_for(rx.recv().unwrap());
        std::thread::sleep(std::time::Duration::from_millis(50));
        assert_eq!(suspend(h), 0);
        assert_eq!(suspend(h), 1);
        let mut ctx = context();
        assert_eq!(unsafe { get_context(h, ctx.as_mut_ptr()) }, 1);
        let rip = u64::from_le_bytes(ctx[RIP..RIP + 8].try_into().unwrap()) as usize;
        assert!((page..page + 9).contains(&rip), "{rip:#x}");
        assert_eq!(unsafe { set_context(h, ctx.as_ptr()) }, 1);
        assert_eq!(resume(h), 2);
        assert_eq!(resume(h), 1);
        assert_eq!(unsafe { get_context(h, ctx.as_mut_ptr()) }, 0);
        STOP.store(1, Ordering::Relaxed);
        worker.join().unwrap();
    }

    #[test]
    fn host_code_is_never_parked() {
        let (tx, rx) = std::sync::mpsc::channel();
        let (stop_tx, stop_rx) = std::sync::mpsc::channel::<()>();
        let worker = std::thread::spawn(move || {
            tx.send(unsafe { libc::gettid() } as u32).unwrap();
            stop_rx.recv().unwrap();
        });
        let h = handle_for(rx.recv().unwrap());
        assert_eq!(suspend(h), 0);
        let mut ctx = context();
        assert_eq!(unsafe { get_context(h, ctx.as_mut_ptr()) }, 1);
        assert_eq!(unsafe { set_context(h, ctx.as_ptr()) }, 0);
        // The thread keeps running while "suspended" in host code.
        stop_tx.send(()).unwrap();
        worker.join().unwrap();
        assert_eq!(resume(h), 1);
    }
}
