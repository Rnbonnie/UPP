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
    if name != "GetProcessTimes" {
        return None;
    }
    let dll = tux_kernel::registry::normalize_dll_name(dll);
    (matches!(dll.as_str(), "kernel32.dll" | "kernelbase.dll")
        || dll.starts_with("api-ms-win-core-processthreads-"))
    .then_some(get_times as *const () as usize)
}
