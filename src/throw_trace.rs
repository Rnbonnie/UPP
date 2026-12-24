//! Debug aid: `UPP_TRACE_THROW=1` counts .NET Native managed throws per call site.
//! Imports of mrt100_app.dll!RhpThrowEx/RhpRethrow resolve to a trampoline that
//! records the return address and tail-jumps to the runtime with all registers intact.
use std::{
    collections::HashMap,
    sync::{
        atomic::{AtomicU64, AtomicUsize, Ordering},
        LazyLock, Mutex,
    },
};

#[no_mangle]
static UPP_THROW_TARGET: AtomicUsize = AtomicUsize::new(0);
#[no_mangle]
static UPP_RETHROW_TARGET: AtomicUsize = AtomicUsize::new(0);

// Entry: rsp % 16 == 8. Seven pushes and 32 bytes of shadow space realign it.
macro_rules! trampoline {
    ($name:literal, $target:literal) => {
        concat!(
            ".globl ", $name, "\n", $name, ":\n",
            "push rcx\npush rdx\npush r8\npush r9\npush rax\npush r10\npush r11\n",
            "sub rsp, 32\n",
            "mov rcx, [rsp + 88]\n", // return address: the throw site
            "call upp_throw_record\n",
            "add rsp, 32\n",
            "pop r11\npop r10\npop rax\npop r9\npop r8\npop rdx\npop rcx\n",
            "jmp qword ptr [rip + ", $target, "]\n"
        )
    };
}
std::arch::global_asm!(
    trampoline!("upp_throw_hook", "UPP_THROW_TARGET"),
    trampoline!("upp_rethrow_hook", "UPP_RETHROW_TARGET"),
);
unsafe extern "C" {
    fn upp_throw_hook();
    fn upp_rethrow_hook();
}

static TOTAL: AtomicU64 = AtomicU64::new(0);
static SITES: LazyLock<Mutex<HashMap<usize, u64>>> = LazyLock::new(Default::default);

fn describe(addr: usize) -> String {
    match tux_abi::lookup_image_base(addr) {
        Some(base) => {
            let path = tux_kernel::handles::lookup_module_path_via_hook(base).unwrap_or_default();
            format!("{}+{:#x}", path.rsplit(['/', '\\']).next().unwrap_or("exe"), addr - base)
        }
        None => format!("{addr:#x}"),
    }
}

#[no_mangle]
extern "win64" fn upp_throw_record(site: usize) {
    let n = TOTAL.fetch_add(1, Ordering::Relaxed) + 1;
    let mut sites = SITES.lock().unwrap();
    *sites.entry(site).or_default() += 1;
    if n.is_power_of_two() || n % 5000 == 0 {
        let mut top: Vec<_> = sites.iter().map(|(s, c)| (*c, *s)).collect();
        top.sort_unstable_by(|a, b| b.cmp(a));
        let list: Vec<String> = top.iter().take(5).map(|(c, s)| format!("{} x{c}", describe(*s))).collect();
        eprintln!("[upp] managed throw #{n}: {}", list.join(", "));
    }
}

/// Wraps the runtime's throw helpers when tracing is on.
pub fn lookup(dll: &str, name: &str) -> Option<usize> {
    if !matches!(name, "RhpThrowEx" | "RhpRethrow") || std::env::var_os("UPP_TRACE_THROW").is_none() {
        return None;
    }
    if tux_kernel::registry::normalize_dll_name(dll) != "mrt100_app.dll" {
        return None;
    }
    let mgr = crate::loader_ctx::ModuleManager::global()?;
    let module = mgr.get_or_load_companion("mrt100_app.dll")?;
    let sym = tux_pe::ImportSymbol::Name { hint: 0, name: name.into() };
    let Some(tux_pe::ResolvedExport::Address(real)) = module.image.lookup_export(&sym) else { return None };
    let (target, hook) = if name == "RhpThrowEx" {
        (&UPP_THROW_TARGET, upp_throw_hook as *const () as usize)
    } else {
        (&UPP_RETHROW_TARGET, upp_rethrow_hook as *const () as usize)
    };
    target.store(real, Ordering::Release);
    Some(hook)
}
