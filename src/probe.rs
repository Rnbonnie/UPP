//! Debug aid: `UPP_PROBE=0x140123456,0x14...` sets one-shot breakpoints at guest
//! addresses. A hit logs the thread, the address and the return address on the stack,
//! restores the original byte and resumes at the same instruction. Entries may also
//! name an export of a module loaded at startup: `libHttpClient.dll!HCInitialize`.
use std::{
    collections::HashMap,
    sync::{LazyLock, Mutex},
};

static ORIGINAL: LazyLock<Mutex<HashMap<usize, u8>>> = LazyLock::new(Default::default);

fn describe(addr: usize) -> String {
    match tux_abi::lookup_image_base(addr) {
        Some(base) => {
            let path = tux_kernel::handles::lookup_module_path_via_hook(base).unwrap_or_default();
            format!("{}+{:#x}", path.rsplit(['/', '\\']).next().unwrap_or("exe"), addr - base)
        }
        None => format!("{addr:#x}"),
    }
}

unsafe fn write_byte(addr: usize, value: u8) -> bool {
    let page = addr & !0xfff;
    if libc::mprotect(page as *mut _, 0x2000, libc::PROT_READ | libc::PROT_WRITE | libc::PROT_EXEC) != 0 {
        return false;
    }
    (addr as *mut u8).write_volatile(value);
    true
}

extern "C" fn on_trap(_: i32, _: *mut libc::siginfo_t, ctx: *mut libc::c_void) {
    unsafe {
        let gregs = &mut (*(ctx as *mut libc::ucontext_t)).uc_mcontext.gregs;
        let addr = gregs[libc::REG_RIP as usize] as usize - 1; // after int3
        let Some(byte) = ORIGINAL.lock().unwrap().remove(&addr) else { return };
        write_byte(addr, byte);
        gregs[libc::REG_RIP as usize] = addr as i64;
        let rsp = gregs[libc::REG_RSP as usize] as usize;
        let ret = (rsp as *const usize).read();
        // UPP_PROBE_PEEK=0x... shows a guest u32 at each hit.
        let peek = std::env::var("UPP_PROBE_PEEK").ok()
            .and_then(|a| usize::from_str_radix(a.trim_start_matches("0x"), 16).ok())
            .map(|a| format!(" [{a:#x}]={}", (a as *const u32).read_volatile()))
            .unwrap_or_default();
        eprintln!("[upp-probe] hit {} ({addr:#x}) tid={} return={} rcx={:#x} rdx={:#x}{peek}",
                  describe(addr), libc::gettid(), describe(ret),
                  gregs[libc::REG_RCX as usize], gregs[libc::REG_RDX as usize]);
    }
}

/// `dll!Export` of a loaded module, through the guest's GetModuleHandleA/GetProcAddress.
fn resolve(dll: &str, export: &str) -> Option<usize> {
    type GetModule = unsafe extern "win64" fn(*const u8) -> usize;
    type GetProc = unsafe extern "win64" fn(usize, *const u8) -> usize;
    let module: GetModule = unsafe { std::mem::transmute(tux_kernel::lookup_export("kernel32.dll", "GetModuleHandleA")?) };
    let proc_: GetProc = unsafe { std::mem::transmute(tux_kernel::lookup_export("kernel32.dll", "GetProcAddress")?) };
    let dll = std::ffi::CString::new(dll).ok()?;
    let export = std::ffi::CString::new(export).ok()?;
    let base = unsafe { module(dll.as_ptr().cast()) };
    if base == 0 {
        return None;
    }
    Some(unsafe { proc_(base, export.as_ptr().cast()) }).filter(|&a| a != 0)
}

/// Arms the probes; call once the executable is mapped.
pub fn arm() {
    let Ok(list) = std::env::var("UPP_PROBE") else { return };
    unsafe {
        let mut sa: libc::sigaction = std::mem::zeroed();
        sa.sa_sigaction = on_trap as *const () as usize;
        sa.sa_flags = libc::SA_SIGINFO;
        libc::sigaction(libc::SIGTRAP, &sa, std::ptr::null_mut());
    }
    for item in list.split(',').map(str::trim).filter(|s| !s.is_empty()) {
        let addr = match item.split_once('!') {
            Some((dll, export)) => resolve(dll, export),
            None => usize::from_str_radix(item.trim_start_matches("0x"), 16).ok(),
        };
        let Some(addr) = addr else {
            eprintln!("[upp-probe] cannot resolve {item}");
            continue;
        };
        let original = unsafe { (addr as *const u8).read_volatile() };
        if unsafe { write_byte(addr, 0xcc) } {
            ORIGINAL.lock().unwrap().insert(addr, original);
            eprintln!("[upp-probe] armed {addr:#x}");
        }
    }
}
