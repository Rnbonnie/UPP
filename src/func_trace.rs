//! Debug aid: `UPP_TRACE_FUNCS=ExitProcess,TerminateProcess,...` logs every call to the
//! named imports (any DLL) with the first four arguments and the guest return address.
use std::sync::Mutex;

static NAMES: Mutex<Vec<String>> = Mutex::new(Vec::new());

fn wanted(name: &str) -> bool {
    std::env::var("UPP_TRACE_FUNCS").is_ok_and(|v| v.split(',').any(|n| n.trim() == name))
}

extern "win64" fn log(id: usize, regs: *const usize) {
    let r = |i: usize| unsafe { *regs.add(i) };
    let name = NAMES.lock().unwrap().get(id).cloned().unwrap_or_default();
    let ret = r(7);
    let at = match tux_abi::lookup_image_base(ret) {
        Some(base) => {
            let path = tux_kernel::handles::lookup_module_path_via_hook(base).unwrap_or_default();
            format!("{}+{:#x}", path.rsplit(['/', '\\']).next().unwrap_or("exe"), ret - base)
        }
        None => format!("{ret:#x}"),
    };
    eprintln!("[upp-func] tid={} {name}({:#x}, {:#x}, {:#x}, {:#x}) from {at}",
              unsafe { libc::gettid() }, r(6), r(5), r(4), r(3));
}

pub fn wrap(dll: &str, name: &str) -> Option<usize> {
    thread_local!(static INSIDE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) });
    if INSIDE.with(|i| i.get()) || !wanted(name) {
        return None;
    }
    INSIDE.with(|i| i.set(true));
    let target = tux_kernel::lookup_export(dll, name);
    INSIDE.with(|i| i.set(false));
    let id = {
        let mut names = NAMES.lock().unwrap();
        names.push(format!("{}!{name}", tux_kernel::registry::normalize_dll_name(dll)));
        names.len() - 1
    };
    crate::ws2_trace::logging_stub(target?, id, log)
}
