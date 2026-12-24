//! Thread stack sizes as on Windows. CreateThread's dwStackSize is the initial commit
//! unless STACK_SIZE_PARAM_IS_A_RESERVATION is set; the reservation comes from the
//! executable's SizeOfStackReserve (1 MiB by default). The VMM's threads take the
//! value literally, so FMOD's 64 KiB worker overflowed its stack (a silent SIGSEGV
//! on the guard page). Host code also runs on guest stacks, so every thread gets
//! at least the executable's reservation.
use std::sync::atomic::{AtomicUsize, Ordering};

static MIN_STACK: AtomicUsize = AtomicUsize::new(1 << 20);

/// Records the executable's SizeOfStackReserve.
pub fn set_reserve(reserve: usize) {
    MIN_STACK.store(reserve.clamp(1 << 20, 64 << 20), Ordering::Relaxed);
}

pub fn stack_size(requested: usize) -> usize {
    requested.max(MIN_STACK.load(Ordering::Relaxed))
}

pub fn lookup(dll: &str, name: &str) -> Option<usize> {
    let dll = tux_kernel::registry::normalize_dll_name(dll);
    let f: *const () = match name {
        // vulkan::thread_exit starts the thread (ExitThread support) and sizes the stack.
        "CreateThread" if matches!(dll.as_str(), "kernel32.dll" | "kernelbase.dll")
            || dll.starts_with("api-ms-win-core-processthreads-") => crate::vulkan::thread_exit::create_thread as _,
        "_beginthreadex" if tux_crt::is_crt_dll(&dll) => crate::vulkan::thread_exit::begin_thread_ex as _,
        _ => return None,
    };
    Some(f as usize)
}

#[cfg(test)]
mod tests {
    #[test]
    fn small_requests_get_the_reservation() {
        assert_eq!(super::stack_size(0x10000), 1 << 20);
        assert_eq!(super::stack_size(8 << 20), 8 << 20);
    }
}
