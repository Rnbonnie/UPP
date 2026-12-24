//! Startup snapshot of the x64 loader lists, shared by every Windows thread.
use std::{collections::BTreeSet, fs, mem::size_of, path::Path};
use tux_kernel::handles::lookup_module_path_via_hook;
use tux_pe::LoadedImage;

#[repr(C)]
#[derive(Default, Copy, Clone)]
struct Links {
    next: usize,
    prev: usize,
}

#[repr(C)]
struct LoaderData {
    size: u32,
    initialized: u32,
    handle: usize,
    lists: [Links; 3],
    reserved: [usize; 3],
}

#[repr(C)]
struct Unicode {
    len: u16,
    capacity: u16,
    buf: *const u16,
}

impl Unicode {
    fn new(name: &str) -> Self {
        let buf: Vec<_> = name.encode_utf16().take(32766).chain([0]).collect();
        Self {
            len: ((buf.len() - 1) * 2) as u16,
            capacity: (buf.len() * 2) as u16,
            buf: Box::leak(buf.into_boxed_slice()).as_ptr(),
        }
    }
}

#[repr(C)]
struct Entry {
    links: [Links; 3],
    base: usize,
    entry: usize,
    image_size: u32,
    full_name: Unicode,
    base_name: Unicode,
    reserved: [usize; 32],
}

fn entry(path: &Path, base: usize, start: usize, size: u32) -> Entry {
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    Entry {
        links: [Links::default(); 3],
        base,
        entry: start,
        image_size: size,
        full_name: Unicode::new(&format!(r"G:\{name}")),
        base_name: Unicode::new(&name),
        reserved: [0; 32],
    }
}

pub fn install(exe: &Path, img: &LoadedImage) -> Result<(),Box<dyn std::error::Error>> {

    // The PE manager exposes a base->path lookup. Collect only registered guest
    // mappings, never Linux shared objects or unreferenced DLLs from the folder.
    let mut entries = vec![entry(exe, img.base, img.entry_point, img.size as u32)];
    let mut seen = BTreeSet::new();
    if let Ok(maps) = fs::read_to_string("/proc/self/maps") {
        for line in maps.lines() {
            let Some((addr, _)) = line.split_once('-') else {
                continue;
            };
            let Ok(addr) = usize::from_str_radix(addr, 16) else {
                continue;
            };
            let Some(base) = tux_abi::lookup_image_base(addr) else {
                continue;
            };
            if base == img.base || !seen.insert(base) {
                continue;
            }
            if let Some(path) = lookup_module_path_via_hook(base) {
                if let Some(module) = crate::loader_ctx::ModuleManager::global().and_then(|m| {
                    m.get_or_load_companion(&tux_kernel::registry::normalize_dll_name(&path))
                }) {
                    entries.push(entry(
                        Path::new(&path),
                        base,
                        module.image.entry_point,
                        module.image.size as u32,
                    ));

                }
            }
        }
    }
    // Address stability is required until process exit.
    let data = Box::leak(Box::new(LoaderData {
        size: size_of::<LoaderData>() as u32,
        initialized: 1,
        handle: 0,
        lists: [Links::default(); 3],
        reserved: [0; 3],
    }));
    let entries = Box::leak(entries.into_boxed_slice());
    for (i, head) in data.lists.iter_mut().enumerate() {
        let mut chain = vec![head as *mut Links];
        for e in entries.iter_mut().skip(usize::from(i == 2)) {
            chain.push(&mut e.links[i]);
        }
        let count = chain.len();
        for (idx, node) in chain.iter().enumerate() {
            // All pointers refer to disjoint list fields in the allocations above.
            unsafe {
                node.write(Links {
                    next: chain[(idx + 1) % count] as usize,
                    prev: chain[(idx + count - 1) % count] as usize,
                })
            };
        }
    }
    // The main TEB/PEB has been initialized and no guest thread is running yet.
    unsafe {
        (*tux_abi::teb::global_peb()).ldr = data as *mut LoaderData as usize;
    }
    Ok(())
}
