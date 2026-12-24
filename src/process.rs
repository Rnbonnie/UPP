//! Translate Linux CPU accounting into FILETIME units for the current process.
use std::{mem::MaybeUninit, sync::OnceLock};
use tux_kernel::{handles::CURRENT_PROCESS_HANDLE, kernel32::win_get_system_time_as_file_time};

static CREATED: OnceLock<u64> = OnceLock::new();

pub fn start() {
    CREATED.get_or_init(|| {
        let mut time = 0;
        win_get_system_time_as_file_time(&mut time);
        time
    });
}

fn ticks(t: libc::timeval) -> u64 {
    t.tv_sec as u64 * 10_000_000 + t.tv_usec as u64 * 10
}

unsafe extern "win64" fn get_times(
    handle: usize,
    created: *mut u64,
    exit: *mut u64,
    kernel: *mut u64,
    user: *mut u64,
) -> i32 {
    if handle != CURRENT_PROCESS_HANDLE {
        tux_abi::set_last_error(6);
        return 0;
    }
    if [created, exit, kernel, user].iter().any(|p| p.is_null()) {
        tux_abi::set_last_error(87);
        return 0;
    }
    let mut usage = MaybeUninit::uninit();
    if libc::getrusage(libc::RUSAGE_SELF, usage.as_mut_ptr()) != 0 {
        tux_abi::set_last_error(31);
        return 0;
    }
    let usage = usage.assume_init();
    // FILETIME is a pair of DWORDs and requires only four-byte alignment.
    created.write_unaligned(*CREATED.get().expect("guest has started"));
    exit.write_unaligned(0);
    kernel.write_unaligned(ticks(usage.ru_stime));
    user.write_unaligned(ticks(usage.ru_utime));
    1
}

pub fn lookup(dll: &str, name: &str) -> Option<usize> {
    let dll = tux_kernel::registry::normalize_dll_name(dll);
    let system=matches!(dll.as_str(), "kernel32.dll"|"kernelbase.dll");
    match name {
        "WerRegisterRuntimeExceptionModule" if system || dll.starts_with("api-ms-win-core-windowserrorreporting-")=>Some(wer_register as *const () as usize),
        "GetProcessMitigationPolicy" if system || dll.starts_with("api-ms-win-core-processthreads-")=>Some(get_policy as *const () as usize),
        "FormatMessageW" if system || dll.starts_with("api-ms-win-core-localization-")=>Some(format_message as *const () as usize),
        "ResolveLocaleName" if system || dll.starts_with("api-ms-win-core-localization-")=>Some(resolve_locale as *const () as usize),
        "IsValidLocaleName" if system || dll.starts_with("api-ms-win-core-localization-")=>Some(is_valid_locale as *const () as usize),
        "GetModuleHandleExW" if system || dll.starts_with("api-ms-win-core-libraryloader-")=>Some(module_handle as *const () as usize),
        "VirtualAlloc" if system || dll.starts_with("api-ms-win-core-memory-") => Some(virtual_alloc as *const () as usize),
        "VirtualQuery" if system || dll.starts_with("api-ms-win-core-memory-")=>Some(virtual_query as *const () as usize),
        "VirtualFree" if system || dll.starts_with("api-ms-win-core-memory-") => Some(virtual_free as *const () as usize),
        "GetWriteWatch" if system || dll.starts_with("api-ms-win-core-memory-")=>Some(get_write_watch as *const () as usize),
        "ResetWriteWatch" if system || dll.starts_with("api-ms-win-core-memory-")=>Some(reset_write_watch as *const () as usize),
        "GetProcessTimes" if system || dll.starts_with("api-ms-win-core-processthreads-")=>Some(get_times as *const () as usize),
        "IsWow64Process2" if system || dll.starts_with("api-ms-win-core-wow64-")=>Some(is_wow64_process2 as *const () as usize),
        "GetSystemPowerStatus" if system || dll.starts_with("api-ms-win-core-kernel32-legacy-")=>Some(get_power_status as *const () as usize),
        "FlushProcessWriteBuffers" if system || dll.starts_with("api-ms-win-core-processthreads-")=>Some(flush_write_buffers as *const () as usize),
        "DuplicateHandle" if system || dll.starts_with("api-ms-win-core-handle-")=>Some(duplicate as *const () as usize),
        _=>None,
    }
}

// Within one guest process a duplicate refers to the same kernel object.
// Convert the current-thread pseudo handle to a handle for this specific TID.
unsafe extern "win64" fn duplicate(src_process:usize,src:usize,dst_process:usize,
    out:*mut usize,access:u32,inherit:i32,flags:u32)->i32 {
    use tux_kernel::{handles, threads};
    if src_process!=CURRENT_PROCESS_HANDLE || dst_process!=CURRENT_PROCESS_HANDLE {
        tux_abi::set_last_error(6);
        return 0;
    }
    if out.is_null() || flags & !3 != 0 {
        tux_abi::set_last_error(87);
        return 0;
    }
    let h=if src==handles::CURRENT_THREAD_HANDLE {
        threads::win_open_thread(access,inherit,threads::win_get_current_thread_id())
    } else if let Some(obj)=handles::get_object(src){
        handles::alloc_handle(obj)
    } else {
        tux_abi::set_last_error(6); return 0;
    };
    if flags & 1 != 0 { handles::close_handle(src); }
    *out=h;
    1
}

unsafe extern "win64" fn virtual_query(addr:usize, out:*mut tux_vmm::MemoryBasicInformation, len:usize)->usize {
    use tux_vmm::{MemoryBasicInformation, MEM_COMMIT, MEM_PRIVATE, PAGE_READWRITE};
    let size=std::mem::size_of::<MemoryBasicInformation>();
    let teb=tux_abi::current_teb();
    if !teb.is_null() && !out.is_null() && len>=size {
        let (low,high)=((*teb).stack_limit,(*teb).stack_base);
        if (low..high).contains(&addr){
            out.write_unaligned(MemoryBasicInformation{base_address:low,allocation_base:low,
                allocation_protect:PAGE_READWRITE,region_size:high-low,state:MEM_COMMIT,
                protect:PAGE_READWRITE,mem_type:MEM_PRIVATE,..Default::default()});
            return size;
        }
    }
    if !out.is_null() && len>=size {
        if let Some(base)=tux_abi::lookup_image_base(addr){
            // Image mappings belong to the PE loader, outside VirtualAlloc's heap.
            if let Some((low,high,prot))=image_region(addr){
                out.write_unaligned(MemoryBasicInformation{base_address:low.max(base),allocation_base:base,
                    allocation_protect:tux_vmm::PAGE_EXECUTE_WRITECOPY,region_size:high-low.max(base),state:MEM_COMMIT,
                    protect:prot,mem_type:0x1000000,..Default::default()});
                return size;
            }
        }
    }
    tux_kernel::kernel32::win_virtual_query(addr,out,len)
}

fn image_region(addr:usize)->Option<(usize,usize,u32)>{
    for line in std::fs::read_to_string("/proc/self/maps").ok()?.lines(){
        let mut fields=line.split_whitespace();
        let (lo,hi)=fields.next()?.split_once('-')?;
        let lo=usize::from_str_radix(lo,16).ok()?;
        let hi=usize::from_str_radix(hi,16).ok()?;
        if (lo..hi).contains(&addr){
            let prot=match &fields.next()?[..3] {
                "r-x"=>tux_vmm::PAGE_EXECUTE_READ,
                "rwx"=>tux_vmm::PAGE_EXECUTE_READWRITE,
                "rw-"=>tux_vmm::PAGE_READWRITE,
                "r--"=>tux_vmm::PAGE_READONLY,
                "--x"=>tux_vmm::PAGE_EXECUTE,
                _=>tux_vmm::PAGE_NOACCESS,
            };
            return Some((lo,hi,prot))
        }
    }
    None
}

// A single reservation can contain separately committed or decommitted runs.
// Validate the whole range before committing each run through the VMM.
extern "win64" fn virtual_alloc(addr:usize,size:usize,flags:u32,protect:u32)->usize {
    let rc=virtual_alloc_inner(addr,size,flags,protect);
    if std::env::var_os("UPP_TRACE_VALLOC").is_some() {
        static N:std::sync::atomic::AtomicU64=std::sync::atomic::AtomicU64::new(0);
        let n=N.fetch_add(1,std::sync::atomic::Ordering::Relaxed);
        if rc==0 || n<40 {
            eprintln!("[upp] VirtualAlloc({addr:#x}, {size:#x}, {flags:#x}, {protect:#x}) -> {rc:#x} err={}", tux_abi::get_last_error());
        }
    }
    rc
}
/// VirtualFree. MEM_DECOMMIT may cover any range inside one allocation, including
/// pages that are only reserved and pieces committed separately (V8 shrinks its
/// regions this way); the VMM decommits one region entry at a time, so such ranges
/// are decommitted piece by piece. UPP_TRACE_VALLOC logs failures.
extern "win64" fn virtual_free(addr: usize, size: usize, free_type: u32) -> i32 {
    const MEM_DECOMMIT: u32 = 0x4000;
    const ERROR_INVALID_ADDRESS: u32 = 487;
    let mut rc = tux_kernel::kernel32::win_virtual_free(addr, size, free_type);
    if rc == 0 && free_type == MEM_DECOMMIT && size != 0 {
        rc = decommit_pieces(addr, size) as i32;
        if rc == 0 {
            tux_abi::set_last_error(ERROR_INVALID_ADDRESS);
        }
    }
    if rc == 0 && std::env::var_os("UPP_TRACE_VALLOC").is_some() {
        eprintln!("[upp] VirtualFree({addr:#x}, {size:#x}, {free_type:#x}) failed err={}", tux_abi::get_last_error());
    }
    rc
}

fn decommit_pieces(addr: usize, size: usize) -> bool {
    use tux_vmm::{MemoryBasicInformation, VirtualMemoryManager, MEM_COMMIT, PAGE_SIZE};
    let vmm = VirtualMemoryManager::global();
    let start = addr & !(PAGE_SIZE - 1);
    let end = (addr + size + PAGE_SIZE - 1) & !(PAGE_SIZE - 1);
    // Collect the pieces first: the whole range must belong to one allocation.
    let mut pieces = Vec::new();
    let mut allocation = None;
    let mut p = start;
    while p < end {
        let Some(MemoryBasicInformation { base_address, allocation_base, region_size, state, .. }) = vmm.virtual_query(p) else {
            return false;
        };
        if region_size == 0 || *allocation.get_or_insert(allocation_base) != allocation_base || allocation_base == 0 {
            return false;
        }
        let piece_end = (base_address + region_size).min(end);
        if state == MEM_COMMIT {
            pieces.push((p, piece_end - p));
        }
        p = piece_end;
    }
    pieces.into_iter().all(|(base, len)| vmm.virtual_free(base, len, 0x4000).is_ok())
}

extern "win64" fn virtual_alloc_inner(addr:usize,size:usize,flags:u32,protect:u32)->usize {
    use tux_vmm::{VirtualMemoryManager, MEM_COMMIT,PAGE_SIZE,align_down};
    let vmm=VirtualMemoryManager::global();
    if flags!=MEM_COMMIT || addr==0 || size==0 {
        return tux_kernel::kernel32::win_virtual_alloc(addr,size,flags,protect);
    }
    let base=align_down(addr,PAGE_SIZE);
    let Some(end)=addr.checked_add(size).and_then(|n|n.checked_next_multiple_of(PAGE_SIZE)) else {
        tux_abi::set_last_error(487);
        return 0;
    };
    let mut allocation=None;
    let mut parts=Vec::new();
    let mut cur=base;
    while cur<end {
        let Some(region)=vmm.virtual_query(cur) else {
            tux_abi::set_last_error(487);
            return 0;
        };
        if *allocation.get_or_insert(region.allocation_base)!=region.allocation_base {
            tux_abi::set_last_error(487);
            return 0;
        }
        let next=end.min(region.base_address+region.region_size);
        parts.push((cur,next-cur));
        cur=next;
    }
    for (start,len) in parts {
        if let Err(code)=vmm.virtual_alloc(start,len,flags,protect){
            tux_abi::set_last_error(code);
            return 0;
        }
    }
    base
}

unsafe extern "win64" fn module_handle(flags:u32,name:*const u16,out:*mut usize)->i32{
    if flags & 4 == 0 || out.is_null() {
        return tux_kernel::kernel32::win_get_module_handle_ex_w(flags,name,out);
    }
    *out=tux_abi::lookup_image_base(name as usize).unwrap_or_default();
    if *out==0 {tux_abi::set_last_error(126);return 0;}
    1
}

// Limit resolution to the English locale supported by the guest's NLS APIs.
unsafe extern "win64" fn resolve_locale(input:*const u16,out:*mut u16,cap:i32)->i32{
    if cap<0 || (cap>0 && out.is_null()){tux_abi::set_last_error(87);return 0;}
    let lang=if input.is_null(){"en-US".to_string()}else{tux_kernel::extra::read_utf16(input)};
    let locale=match lang.to_ascii_lowercase().as_str(){
        "en"|"en-us"|"!x-sys-default-locale"=>"en-US",
        _=>"",
    };
    let n=locale.len() as i32+1;
    if cap==0{return n;}
    if cap<n {tux_abi::set_last_error(122); return 0;}
    for (i,c) in locale.encode_utf16().chain([0]).enumerate(){*out.add(i)=c;}
    n
}

unsafe extern "win64" fn is_valid_locale(input:*const u16)->i32{
    if input.is_null(){return 0;}
    let lang=tux_kernel::extra::read_utf16(input);
    i32::from(matches!(lang.to_ascii_lowercase().as_str(),"en"|"en-us"|"en-gb"|""))
}

// FORMAT_MESSAGE_FROM_SYSTEM, with optional LocalAlloc-owned result.
unsafe extern "win64" fn format_message(flags:u32,_source:usize,code:u32,_language:u32,buf:*mut u16,size:u32,_args:usize)->u32 {
    if buf.is_null() || flags&0x1000==0 || flags&0x400!=0 {tux_abi::set_last_error(87);return 0;}
    let message=match code{
        0x80040154=>"Class not registered",
        0x80004002=>"No such interface supported",
        0x80004001=>"Not implemented",
        0x80070057|87=>"The parameter is incorrect.",
        2=>"The system cannot find the file specified.",
        5=>"Access is denied.",
        _=>{tux_abi::set_last_error(317);return 0;}
    };
    let mut text:Vec<_>=message.encode_utf16().collect();
    if flags&255==0{text.extend([13,10]);}
    let len=text.len() as u32;
    text.push(0);
    let out=if flags&0x100!=0{
        let p=tux_kernel::extra::win_local_alloc(0,2*size.max(len+1) as usize) as *mut u16;
        buf.cast::<*mut u16>().write_unaligned(p);
        if p.is_null(){tux_abi::set_last_error(8);return 0;}
        p
    }else{
        if size<=len{tux_abi::set_last_error(122);return 0;}
        buf
    };
    std::ptr::copy_nonoverlapping(text.as_ptr(),out,text.len());
    len
}

// WER is an optional system service. No exception handler is registered.
extern "win64" fn wer_register(_:usize,_:usize)->i32{0x80004001u32 as i32}

extern "win64" fn flush_write_buffers() {
    std::sync::atomic::fence(std::sync::atomic::Ordering::SeqCst);
}

unsafe extern "win64" fn is_wow64_process2(
    handle: usize,
    process_machine: *mut u16,
    native_machine: *mut u16,
) -> i32 {
    if handle != CURRENT_PROCESS_HANDLE {
        tux_abi::set_last_error(6);
        return 0;
    }
    if process_machine.is_null() {
        tux_abi::set_last_error(87);
        return 0;
    }
    *process_machine = 0; // IMAGE_FILE_MACHINE_UNKNOWN (native 64-bit process)
    if !native_machine.is_null() {
        *native_machine = 0x8664; // IMAGE_FILE_MACHINE_AMD64
    }
    1
}

// Conservative 4 KiB expansion of tux-vmm's 64 KiB write-watch tracking.
unsafe extern "win64" fn get_write_watch(
    flags: u32,
    base: usize,
    size: usize,
    addresses: *mut usize,
    count: *mut usize,
    granularity: *mut u32,
) -> u32 {
    use tux_vmm::{write_watch::WriteWatch, PAGE_SIZE};
    if addresses.is_null() || count.is_null() || granularity.is_null() || size == 0 {
        tux_abi::set_last_error(87);
        return u32::MAX;
    }
    let start = base & !(PAGE_SIZE - 1);
    let Some(end) = base.checked_add(size).map(|n| (n + PAGE_SIZE - 1) & !(PAGE_SIZE - 1)) else {
        tux_abi::set_last_error(487);
        return u32::MAX;
    };
    let cap = *count;
    let reset = flags & 1 != 0; // WRITE_WATCH_FLAG_RESET
    let mut written = 0usize;
    if let Some(ww) = WriteWatch::global() {
        let mut dirty_64k = Vec::new();
        ww.query_dirty_64k(start as u64, end as u64, reset, &mut dirty_64k, cap.max(1));
        for block in dirty_64k {
            let mut p = (block as usize).max(start);
            let b_end = ((block as usize) + 65536).min(end);
            while p < b_end && written < cap {
                *addresses.add(written) = p;
                written += 1;
                p += PAGE_SIZE;
            }
        }
    }
    *count = written;
    *granularity = PAGE_SIZE as u32;
    0
}

extern "win64" fn reset_write_watch(base: usize, size: usize) -> u32 {
    use tux_vmm::{write_watch::WriteWatch, PAGE_SIZE};
    if size == 0 {
        tux_abi::set_last_error(87);
        return u32::MAX;
    }
    let start = base & !(PAGE_SIZE - 1);
    let Some(end) = base.checked_add(size).map(|n| (n + PAGE_SIZE - 1) & !(PAGE_SIZE - 1)) else {
        tux_abi::set_last_error(487);
        return u32::MAX;
    };
    if let Some(ww) = WriteWatch::global() {
        let mut tmp = Vec::new();
        ww.query_dirty_64k(start as u64, end as u64, true, &mut tmp, 1024);
    }
    0
}

unsafe extern "win64" fn get_policy(handle:usize,policy:u32,buf:*mut u32,len:usize)->i32{
    if handle!=CURRENT_PROCESS_HANDLE {tux_abi::set_last_error(6);return 0;}
    // ProcessControlFlowGuardPolicy. The PE host has no CFG implementation.
    if policy!=7 || len!=4 || buf.is_null(){tux_abi::set_last_error(87);return 0;}
    buf.write_unaligned(0);
    1
}


#[repr(C)]
struct SystemPowerStatus {
    ac_line_status: u8,
    battery_flag: u8,
    battery_life_percent: u8,
    system_status_flag: u8,
    battery_life_time: u32,
    battery_full_life_time: u32,
}

unsafe extern "win64" fn get_power_status(out: *mut SystemPowerStatus) -> i32 {
    if out.is_null() {
        tux_abi::set_last_error(87);
        return 0;
    }
    let mut ac = 1u8; // Online default for desktops
    let mut percent = 255u8; // Unknown
    let mut flag = 128u8; // No system battery
    if let Ok(rd) = std::fs::read_dir("/sys/class/power_supply") {
        for entry in rd.flatten() {
            let dir = entry.path();
            let kind = std::fs::read_to_string(dir.join("type")).unwrap_or_default();
            match kind.trim() {
                "Mains" => {
                    if let Ok(v) = std::fs::read_to_string(dir.join("online")) {
                        ac = u8::from(v.trim() == "1");
                    }
                }
                "Battery" => {
                    if let Ok(v) = std::fs::read_to_string(dir.join("capacity")) {
                        if let Ok(n) = v.trim().parse::<u8>() {
                            percent = n.min(100);
                            flag = if percent > 66 { 1 } else if percent < 33 { 2 } else { 0 };
                        }
                    }
                }
                _ => {}
            }
        }
    }
    out.write_unaligned(SystemPowerStatus {
        ac_line_status: ac,
        battery_flag: flag,
        battery_life_percent: percent,
        system_status_flag: 0,
        battery_life_time: u32::MAX,
        battery_full_life_time: u32::MAX,
    });
    1
}

#[cfg(test)]
mod decommit_tests {
    use super::*;

    #[test]
    fn decommit_spans_separately_committed_pieces() {
        use tux_vmm::{VirtualMemoryManager, MEM_COMMIT, MEM_RESERVE, PAGE_READWRITE, PAGE_SIZE};
        let vmm = VirtualMemoryManager::global();
        let base = vmm.virtual_alloc(0, 4 * PAGE_SIZE, MEM_RESERVE, PAGE_READWRITE).unwrap();
        vmm.virtual_alloc(base, PAGE_SIZE, MEM_COMMIT, PAGE_READWRITE).unwrap();
        vmm.virtual_alloc(base + 2 * PAGE_SIZE, PAGE_SIZE, MEM_COMMIT, PAGE_READWRITE).unwrap();
        // Windows accepts this: one allocation, committed and reserved pieces mixed.
        assert_eq!(virtual_free(base, 4 * PAGE_SIZE, 0x4000), 1);
        assert_ne!(vmm.virtual_query(base).unwrap().state, MEM_COMMIT);
        assert_ne!(vmm.virtual_query(base + 2 * PAGE_SIZE).unwrap().state, MEM_COMMIT);
        // A range leaving the allocation still fails.
        assert_eq!(virtual_free(base, 8 * PAGE_SIZE, 0x4000), 0);
    }
}
