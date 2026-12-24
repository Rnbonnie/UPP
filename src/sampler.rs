//! Debug aid: `UPP_SAMPLE=<seconds>` prints where the guest main thread is executing,
//! once per interval. Each line shows RIP and return addresses found on the stack
//! as module+offset, which locates hangs and spin loops without a debugger.
use std::{sync::atomic::{AtomicI32, Ordering}, thread, time::Duration};

static MAIN: AtomicI32 = AtomicI32::new(0);

fn describe(addr: usize) -> Option<String> {
    let base = tux_abi::lookup_image_base(addr)?;
    let path = tux_kernel::handles::lookup_module_path_via_hook(base);
    let name = path.as_deref().and_then(|p| p.rsplit(['/', '\\']).next()).unwrap_or("exe");
    Some(format!("{name}+{:#x}", addr - base))
}

extern "C" fn on_signal(_: i32, _: *mut libc::siginfo_t, ctx: *mut libc::c_void) {
    unsafe {
        let gregs = &(*(ctx as *const libc::ucontext_t)).uc_mcontext.gregs;
        let rip = gregs[libc::REG_RIP as usize] as usize;
        let rsp = gregs[libc::REG_RSP as usize] as usize;
        let teb = tux_abi::current_teb();
        if teb.is_null() {
            return; // host-only thread
        }
        let mut line = format!("[upp-sample] tid={} rip={rip:#x} {}", libc::gettid(), describe(rip).unwrap_or_default());
        let top = if teb.is_null() { rsp + 0x2000 } else { (*teb).stack_base.min(rsp + 0x4000) };
        let mut found = 0;
        let mut p = rsp;
        while p + 8 <= top && found < 16 {
            if let Some(d) = describe(*(p as *const usize)) {
                line += &format!(" | {d}");
                found += 1;
            }
            p += 8;
        }
        eprintln!("{line}");
    }
}

pub fn start() {
    let Some(secs) = std::env::var("UPP_SAMPLE").ok().and_then(|s| s.parse::<f64>().ok()) else { return };
    MAIN.store(unsafe { libc::gettid() }, Ordering::Relaxed);
    unsafe {
        let mut sa: libc::sigaction = std::mem::zeroed();
        sa.sa_sigaction = on_signal as *const () as usize;
        sa.sa_flags = libc::SA_SIGINFO | libc::SA_RESTART;
        libc::sigaction(libc::SIGUSR2, &sa, std::ptr::null_mut());
    }
    // UPP_SAMPLE_ALL=1 samples every guest thread, otherwise only the main one.
    let all = std::env::var_os("UPP_SAMPLE_ALL").is_some();
    thread::spawn(move || loop {
        thread::sleep(Duration::from_secs_f64(secs));
        let tids: Vec<i32> = if all {
            std::fs::read_dir("/proc/self/task").into_iter().flatten().flatten()
                .filter_map(|e| e.file_name().to_str()?.parse().ok()).collect()
        } else {
            vec![MAIN.load(Ordering::Relaxed)]
        };
        for tid in tids {
            unsafe { libc::syscall(libc::SYS_tgkill, libc::getpid(), tid, libc::SIGUSR2) };
            thread::sleep(Duration::from_millis(2));
        }
    });
}
