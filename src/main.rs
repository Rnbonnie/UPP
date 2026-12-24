//! One trusted native AppX executable per Linux process. No AppContainer isolation.
mod audio;
mod bcrypt;
mod cpu_topology;
mod crt;
mod display;
mod func_trace;
mod function_tables;
mod gdk_query;
mod iphlpapi;
mod probe;
mod random;
mod registry;
mod sampler;
mod suspend;
mod environment;
mod files;
mod gameinput;
mod folders;
#[path = "process.rs"]
mod guest_process;
mod loader_data;
mod mapping;
mod oleaut;
mod package;
mod call_trace;
mod throw_trace;
mod thread_stack;
mod tls_sync;
mod trace;
mod user32;
mod vccorlib;
mod vulkan;
mod ws2_events;
mod win32;
mod wait_trace;
mod winhttp;
mod winrt;
mod ws2_trace;
mod xnetworking;
mod xstore;

// Reuse TuxCity's CLI-only ModuleManager without changing the Xbox project.
// Its one tux_gdk call is an export resolver. Supply the PC implementation here.
extern crate self as tux_gdk;
#[rustfmt::skip]
#[path = "../../furry_femboy/linux/crates/tux-cli/src/loader_ctx.rs"]
mod loader_ctx;
use loader_ctx::ModuleManager;
use tux_abi::{StubManager, StubMode};
use tux_kernel::registry::normalize_dll_name;

use std::{env, fs, path::PathBuf, process};
use tux_abi::{init_main_teb, install_signal_handlers, register_main_static_tls, register_pdata};
use tux_kernel::{handles, lookup_export};
use tux_pe::{ImportSymbol, LoadedImage, PeFile};

static XGR_INIT_IMPL: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

unsafe extern "win64" fn xgr_init_wrapper(a: usize, b: usize, c: usize, d: usize) -> i32 {
    // Real Windows GDK initializes an MTA for XTaskQueue/background runtime work.
    winrt::ensure_mta();
    let f: unsafe extern "win64" fn(usize, usize, usize, usize) -> i32 =
        std::mem::transmute(XGR_INIT_IMPL.load(std::sync::atomic::Ordering::Acquire));
    f(a, b, c, d)
}

pub fn lookup_gdk_export(dll: &str, name: &str) -> Option<usize> {
    if let Some(stub) = func_trace::wrap(dll, name) {
        return Some(stub);
    }
    if let Some(stub) = wait_trace::wrap(dll, name) {
        return Some(stub);
    }
    if let Some(stub) = ws2_trace::wrap(dll, name) {
        return Some(stub);
    }
    if let Some(stub) = call_trace::wrap(dll, name) {
        return Some(stub);
    }
    if normalize_dll_name(dll) == "xgameruntime.dll" {
        let addr = game_runtime::lookup_gdk_export(dll, name)?;
        if name == "QueryApiImpl" {
            return Some(gdk_query::wrap_query_api_impl(addr));
        }
        if matches!(name, "InitializeApiImpl" | "InitializeApiImplEx" | "InitializeApiImplEx2") {
            XGR_INIT_IMPL.store(addr, std::sync::atomic::Ordering::Release);
            return Some(xgr_init_wrapper as *const () as usize);
        }
        return Some(addr);
    }
    if let Some(addr) = crt::lookup(dll, name) {
        return Some(addr);
    }
    tls_sync::lookup(dll, name)
        .or_else(|| throw_trace::lookup(dll, name))
        .or_else(|| user32::lookup(dll, name))
        .or_else(|| bcrypt::lookup(dll, name))
        .or_else(|| mapping::lookup(dll, name))
        .or_else(|| cpu_topology::lookup(dll, name))
        .or_else(|| iphlpapi::lookup(dll, name))
        .or_else(|| function_tables::lookup(dll, name))
        .or_else(|| thread_stack::lookup(dll, name))
        .or_else(|| winhttp::lookup(dll, name))
        .or_else(|| files::kernel_lookup(dll, name))
        .or_else(|| suspend::lookup(dll, name))
        .or_else(|| vulkan::loader::lookup(dll, name))
        .or_else(|| gameinput::lookup(dll, name))
        .or_else(|| winrt::lookup(dll, name))
        .or_else(|| oleaut::lookup(dll, name))
        .or_else(|| audio::lookup(dll, name))
        .or_else(|| vccorlib::lookup(dll, name))
        .or_else(|| display::lookup(dll,name))
        .or_else(|| random::lookup(dll,name))
        .or_else(|| environment::lookup(dll, name))
        .or_else(|| registry::lookup(dll, name))
        .or_else(|| folders::lookup(dll,name))
        .or_else(|| trace::lookup(dll, name))
        .or_else(|| guest_process::lookup(dll, name))
        .or_else(|| package::lookup(dll, name))
        .or_else(|| win32::lookup(dll, name))
        .or_else(|| vulkan::win32::lookup(dll, name))
        .or_else(|| ws2_events::lookup(dll, name))
}

fn resolve(dll: &str, sym: &ImportSymbol) -> Option<usize> {
    match sym {
        ImportSymbol::Name { name, .. } => lookup_export(dll, name),
        ImportSymbol::Ordinal(n) => lookup_export(dll, &format!("#{n}")),
    }
}

fn host() -> Result<i32, Box<dyn std::error::Error>> {
    let args: Vec<_> = env::args().skip(1).collect();
    let [mode, exe, app_id, identity @ ..] = &args[..] else {
        return Err("usage: upp-host inspect|run|run-pc EXE APP_ID [FULL_NAME FAMILY_NAME]".into());
    };
    if !matches!(mode.as_str(), "inspect" | "run" | "run-pc") {
        return Err("expected inspect or run".into());
    }
    let path = fs::canonicalize(exe)?;
    let bytes = fs::read(&path)?;
    let pe = PeFile::parse(&bytes)?;
    let app_container = pe.dll_characteristics & 0x1000 != 0;
    println!(
        "PE x64   AppContainer={app_container}   entry RVA={:#x}",
        pe.entry_point_rva
    );
    // Reuse the kernel's resolver for both the IAT and GetProcAddress.
    let folder = path.parent().unwrap();
    // Framework packages from the package graph, resolved by the `upp` launcher.
    let mut package_graph = vec![folder.to_path_buf()];
    for dir in env::split_paths(&env::var_os("UPP_DEPENDENCIES").unwrap_or_default()) {
        if dir.as_os_str().is_empty() {
            continue;
        }
        let dir = fs::canonicalize(&dir)?;
        if !dir.is_dir() {
            return Err(format!("dependency is not a folder: {}", dir.display()).into());
        }
        package_graph.push(dir);
    }
    let data = env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .unwrap_or(PathBuf::from(env::var_os("HOME").ok_or("missing HOME")?).join(".local/share"));
    // DXVK / vkd3d-proton come after the package graph's own DLLs, then the guest's
    // C:\Windows\System32 for system-wide redistributables such as the VC++ runtime.
    let system32 = data.join("upp/c_drive/Windows/System32");
    let dirs = [package_graph.clone(), vulkan::loader::search_dirs(), vec![system32]].concat();
    let mgr = ModuleManager::init_global(
        dirs,
        // UPP_LENIENT_STUBS=1 logs missing functions and returns 0, to list several per run.
        StubManager::new(if env::var_os("UPP_LENIENT_STUBS").is_some() { StubMode::WarnAndReturnZero } else { StubMode::StrictExit }),
        false,
    );
    let mut dll_count = 0;
    let mut total = 0;
    let mut missing = 0;
    for desc in pe.imports.iter().chain(&pe.delay_imports) {
        let mut unresolved = Vec::new();
        let companion = std::cell::OnceCell::new();
        for entry in &desc.entries {
            total += 1;
            if resolve(&desc.dll_name, &entry.symbol).is_none() {
                let parsed = companion.get_or_init(|| {
                    let path = mgr.find_companion_dll(&normalize_dll_name(&desc.dll_name))?;
                    let path = path.canonicalize().ok()?;
                    if !package_graph.iter().any(|dir| path.starts_with(dir)) {
                        return None;
                    }
                    PeFile::parse(&fs::read(path).ok()?).ok()
                });
                if parsed.as_ref().is_some_and(|pe| match &entry.symbol {
                    ImportSymbol::Name { name, .. } => pe.exports_by_name.contains_key(name),
                    ImportSymbol::Ordinal(n) => pe.exports_by_ordinal.contains_key(n),
                }) {
                    dll_count += 1;
                    continue;
                }
                unresolved.push(match &entry.symbol {
                    ImportSymbol::Name { name, .. } => name.clone(),
                    ImportSymbol::Ordinal(n) => format!("#{n}"),
                });
            }
        }
        missing += unresolved.len();
        if mode == "inspect" || !unresolved.is_empty() {
            println!(
                "{}  {}/{}  {}",
                desc.dll_name,
                desc.entries.len() - unresolved.len(),
                desc.entries.len(),
                unresolved.join(" ")
            );
        }
    }
    println!(
        "UPP imports: {}/{} resolved, {missing} missing ({dll_count} from local DLLs)",
        total - missing,
        total
    );
    if mode == "inspect" {
        return Ok(0);
    }
    if missing != 0 && mode == "run" {
        return Err("unresolved imports; entry point skipped".into());
    }
    if pe.entry_point_rva == 0 || pe.entry_point_rva >= pe.size_of_image {
        return Err("invalid entry point".into());
    }
    match identity {
        [full, family] => package::set(full, family),
        [] => (),
        _ => return Err("expected full name and family name".into()),
    }
    guest_process::start();
    winrt::APP_ID.set(app_id.clone()).unwrap();
    winrt::manifest::load_from_folders(&package_graph);
    tux_kernel::vfs::configure_vfs(path.parent().unwrap(), &data.join("upp"));
    gameinput::install_placeholders();
    let _ = tux_vmm::VirtualMemoryManager::global();
    let img = LoadedImage::map(&pe, &bytes, |dll, sym| mgr.resolve_import(dll, sym))?;
    if let Some(tls) = &img.static_tls {
        img.write_tls_index(register_main_static_tls(
            tls.raw_data_va,
            tls.raw_data_len,
            tls.zero_fill_len,
        ));
    }
    tux_kernel::configure_runtime(img.base, exe, &format!("\"{exe}\""), false);
    register_pdata(img.base, img.size, img.pdata_entries.clone());
    init_main_teb(img.base, handles::PROCESS_HEAP_HANDLE).map_err(|n| format!("TEB: {n}"))?;
    install_signal_handlers().map_err(|_| "signal handlers failed")?;
    tux_abi::set_write_watch_fault_handler(
        tux_vmm::soft_write_watch::soft_write_watch_fault_handler,
    );
    tux_vmm::write_watch::enable_software_fallback();
    // PE code runs with this user's permissions. Never called during inspection.
    loader_data::install(&path, &img)?;
    mgr.initialize_pending_dlls();
    eprintln!("[upp] {} DLLs loaded, entering EXE", mgr.loaded_count());
    sampler::start();
    probe::arm();
    unsafe {
        // SizeOfStackReserve from the mapped headers: the default thread stack.
        let base = img.base as *const u8;
        let pe = (base.add(0x3c) as *const u32).read_unaligned() as usize;
        thread_stack::set_reserve((base.add(pe + 24 + 72) as *const u64).read_unaligned() as usize);
        img.run_tls_callbacks(1);
        let entry: unsafe extern "win64" fn() -> i32 = std::mem::transmute(img.entry_point);
        Ok(entry())
    }
}

fn main() {
    match host() {
        Ok(rc) => {
            if rc != 0 {
                eprintln!("[upp] entry point returned {rc:#x} ({rc})");
            }
            process::exit(rc)
        }
        Err(e) => {
            eprintln!("upp-host: {e}");
            process::exit(1);
        }
    }
}
