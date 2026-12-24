//! Debug aid: `UPP_TRACE_WS2=1` logs every Winsock call (by name or ordinal) with its
//! first four arguments. Imports resolve to a stub that saves the argument registers,
//! calls the logger and jumps to the real function with the stack untouched.
use std::{cell::Cell, sync::Mutex};

static NAMES: Mutex<Vec<String>> = Mutex::new(Vec::new());
thread_local!(static INSIDE: Cell<bool> = const { Cell::new(false) });

/// Winsock 2 ordinals used by titles that import by number.
fn ordinal_name(name: &str) -> &str {
    match name {
        "#1" => "accept", "#2" => "bind", "#3" => "closesocket", "#4" => "connect",
        "#5" => "getpeername", "#6" => "getsockname", "#7" => "getsockopt", "#10" => "ioctlsocket",
        "#13" => "listen", "#16" => "recv", "#17" => "recvfrom", "#18" => "select", "#19" => "send",
        "#20" => "sendto", "#21" => "setsockopt", "#22" => "shutdown", "#23" => "socket",
        "#52" => "gethostbyname", "#57" => "gethostname", "#111" => "WSAGetLastError",
        "#115" => "WSAStartup", "#116" => "WSACleanup", "#151" => "__WSAFDIsSet",
        other => other,
    }
}

extern "win64" fn log(id: usize, regs: *const usize) {
    // Saved below the stub's frame: r11, r10, rax, r9, r8, rdx, rcx.
    let r = |i: usize| unsafe { *regs.add(i) };
    let name = NAMES.lock().unwrap().get(id).cloned().unwrap_or_default();
    eprintln!("[upp-ws2] tid={} {name}({:#x}, {:#x}, {:#x}, {:#x})",
              unsafe { libc::gettid() }, r(6), r(5), r(4), r(3));
}

pub fn wrap(dll: &str, name: &str) -> Option<usize> {
    if std::env::var_os("UPP_TRACE_WS2").is_none() || INSIDE.with(|i| i.get())
        || tux_kernel::registry::normalize_dll_name(dll) != "ws2_32.dll" {
        return None;
    }
    INSIDE.with(|i| i.set(true));
    let target = tux_kernel::lookup_export(dll, name);
    INSIDE.with(|i| i.set(false));
    let target = target?;
    let id = {
        let mut names = NAMES.lock().unwrap();
        names.push(ordinal_name(name).to_string());
        names.len() - 1
    };
    logging_stub(target, id, log)
}

/// A stub that calls `hook(id, regs)` and then jumps to `target` with arguments and
/// stack untouched. `regs` points at the saved r11, r10, rax, r9, r8, rdx, rcx,
/// followed by the caller's return address (`regs[7]`) and its stack arguments.
pub fn logging_stub(target: usize, id: usize, hook: extern "win64" fn(usize, *const usize)) -> Option<usize> {
    let mut c: Vec<u8> = Vec::new();
    // push rcx, rdx, r8, r9, rax, r10, r11; sub rsp, 32
    c.extend_from_slice(&[0x51, 0x52, 0x41, 0x50, 0x41, 0x51, 0x50, 0x41, 0x52, 0x41, 0x53, 0x48, 0x83, 0xec, 0x20]);
    c.extend_from_slice(&[0x48, 0xb9]); // mov rcx, id
    c.extend_from_slice(&(id as u64).to_le_bytes());
    c.extend_from_slice(&[0x48, 0x8d, 0x54, 0x24, 0x20]); // lea rdx, [rsp+32]
    c.extend_from_slice(&[0x48, 0xb8]); // mov rax, log
    c.extend_from_slice(&(hook as *const () as u64).to_le_bytes());
    c.extend_from_slice(&[0xff, 0xd0]); // call rax
    // add rsp, 32; pop r11, r10, rax, r9, r8, rdx, rcx; jmp [rip+0]
    c.extend_from_slice(&[0x48, 0x83, 0xc4, 0x20, 0x41, 0x5b, 0x41, 0x5a, 0x58, 0x41, 0x59, 0x41, 0x58, 0x5a, 0x59]);
    c.extend_from_slice(&[0xff, 0x25, 0, 0, 0, 0]);
    c.extend_from_slice(&(target as u64).to_le_bytes());
    unsafe {
        let stub = crate::call_trace::alloc_stub(c.len())?;
        std::ptr::copy_nonoverlapping(c.as_ptr(), stub, c.len());
        Some(stub as usize)
    }
}
