//! ExitThread for guest threads. vkd3d-proton ends every worker with
//! FreeLibraryAndExitThread and later waits on the thread handle, so the thread must
//! finish through the kernel's normal path (exit code, handle signalled, FLS callbacks).
//! CreateThread and _beginthreadex start the guest routine from a trampoline that
//! records a setjmp point; ExitThread longjmps back to it. Like Windows, no unwind
//! handlers of the skipped frames run.
use std::cell::Cell;

/// Trampoline context. `buf` is the _JUMP_BUFFER used by upp_intrinsic_setjmp.
#[repr(C, align(16))]
struct Start {
    start: usize,
    param: usize,
    buf: [u8; 256],
    code: u32,
}
const _: () = assert!(std::mem::offset_of!(Start, buf) == 16 && std::mem::offset_of!(Start, code) == 272);

thread_local! {
    static CURRENT: Cell<*mut Start> = const { Cell::new(std::ptr::null_mut()) };
}

std::arch::global_asm!(
    ".globl upp_thread_trampoline",
    "upp_thread_trampoline:",
    "push rbx",
    "sub rsp, 32",
    "mov rbx, rcx",
    "call {enter}",
    "lea rcx, [rbx+16]",
    "xor edx, edx",
    "call upp_intrinsic_setjmp",
    "test eax, eax",
    "jnz 2f",
    "mov rcx, [rbx+8]",
    "call qword ptr [rbx]",
    "mov [rbx+272], eax",
    "2:",
    "mov rcx, rbx",
    "call {leave}",
    "add rsp, 32",
    "pop rbx",
    "ret",
    enter = sym enter,
    leave = sym leave,
);
unsafe extern "win64" {
    fn upp_thread_trampoline(start: *mut Start) -> u32;
}

extern "win64" fn enter(start: *mut Start) { CURRENT.with(|c| c.set(start)) }
unsafe extern "win64" fn leave(start: *mut Start) -> u32 {
    CURRENT.with(|c| c.set(std::ptr::null_mut()));
    Box::from_raw(start).code
}

/// CreateThread(security, stack, start, param, flags, tid) through the trampoline.
pub unsafe extern "win64" fn create_thread(sec: usize, stack: usize, start: usize, param: usize, flags: u32, tid: *mut u32) -> usize {
    let stack = crate::thread_stack::stack_size(stack);
    if start == 0 {
        return tux_kernel::threads::win_create_thread(sec, stack, start, param, flags, tid);
    }
    let ctx = Box::into_raw(Box::new(Start { start, param, buf: [0; 256], code: 0 }));
    let h = tux_kernel::threads::win_create_thread(sec, stack, upp_thread_trampoline as *const () as usize, ctx as usize, flags, tid);
    if h == 0 {
        drop(Box::from_raw(ctx));
    }
    h
}
pub unsafe extern "win64" fn begin_thread_ex(sec: usize, stack: u32, start: usize, param: usize, flags: u32, tid: *mut u32) -> usize {
    create_thread(sec, stack as usize, start, param, flags, tid)
}

/// Ends the calling thread with `code`.
pub unsafe extern "win64" fn exit_thread(code: u32) -> ! {
    let ctx = CURRENT.with(|c| c.get());
    if ctx.is_null() {
        // Not started by CreateThread/_beginthreadex (e.g. the main thread).
        eprintln!("[upp] ExitThread({code}) outside a guest thread; stopping this thread");
        libc::pthread_exit(std::ptr::null_mut());
    }
    (*ctx).code = code;
    super::win32::longjmp_to((*ctx).buf.as_mut_ptr())
}
pub unsafe extern "win64" fn free_library_and_exit_thread(_module: usize, code: u32) -> ! { exit_thread(code) }

#[cfg(test)]
mod tests {
    use super::*;

    unsafe extern "win64" fn worker(param: usize) -> u32 {
        if param == 1 {
            exit_thread(77);
        }
        5
    }

    #[test]
    fn exit_thread_finishes_the_thread() {
        for (param, expected) in [(0usize, 5u32), (1, 77)] {
            unsafe {
                let h = create_thread(0, 0, worker as *const () as usize, param, 0, std::ptr::null_mut());
                assert_ne!(h, 0);
                assert_eq!(tux_kernel::sync::win_wait_for_single_object(h, 5000), 0);
                let mut code = 0u32;
                let get: unsafe extern "win64" fn(usize, *mut u32) -> i32 =
                    std::mem::transmute(tux_kernel::lookup_export("kernel32.dll", "GetExitCodeThread").unwrap());
                assert_eq!(get(h, &mut code), 1);
                assert_eq!(code, expected);
            }
        }
    }
}
