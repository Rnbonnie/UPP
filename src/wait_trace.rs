//! Debug aid: `UPP_TRACE_WAITS=1` records each guest thread's latest blocking wait
//! (function, first argument, timeout, guest return address) and every 10 s lists the
//! threads whose latest wait began more than 5 s ago: what a stalled loader waits on.
use std::{
    collections::HashMap,
    sync::{LazyLock, Mutex, Once},
    time::{Duration, Instant},
};

const WAITS: &[&str] = &[
    "WaitForSingleObject", "WaitForSingleObjectEx", "WaitForMultipleObjects", "WaitForMultipleObjectsEx",
    "SleepConditionVariableSRW", "SleepConditionVariableCS", "WaitOnAddress", "SleepEx",
    "MsgWaitForMultipleObjects", "MsgWaitForMultipleObjectsEx", "GetQueuedCompletionStatus",
    "GetQueuedCompletionStatusEx", "SignalObjectAndWait", "WSAWaitForMultipleEvents",
];

struct Wait {
    name: &'static str,
    arg: usize,
    timeout: u32,
    ret: usize,
    since: Instant,
}
static LATEST: LazyLock<Mutex<HashMap<i32, Wait>>> = LazyLock::new(Default::default);
static START: Once = Once::new();

extern "win64" fn record(id: usize, regs: *const usize) {
    let r = |i: usize| unsafe { *regs.add(i) };
    let name = WAITS[id];
    // Timeout argument: second for most waits, fourth for the multiple-object ones.
    let timeout = match name {
        "WaitForMultipleObjects" | "WaitForMultipleObjectsEx" | "MsgWaitForMultipleObjects"
        | "MsgWaitForMultipleObjectsEx" | "WSAWaitForMultipleEvents" | "GetQueuedCompletionStatus" => r(3),
        "SleepConditionVariableSRW" | "SleepConditionVariableCS" | "SignalObjectAndWait" => r(4),
        "WaitOnAddress" => r(3),
        "SleepEx" => r(6),
        _ => r(5),
    } as u32;
    // For multiple-object waits show the first handle instead of the array pointer.
    let arg = match name {
        "WaitForMultipleObjects" | "WaitForMultipleObjectsEx" | "WSAWaitForMultipleEvents" if r(5) != 0 =>
            unsafe { *(r(5) as *const usize) },
        _ => r(6),
    };
    let tid = unsafe { libc::gettid() };
    LATEST.lock().unwrap().insert(tid, Wait { name, arg, timeout, ret: r(7), since: Instant::now() });
}

fn describe(addr: usize) -> String {
    match tux_abi::lookup_image_base(addr) {
        Some(base) => {
            let path = tux_kernel::handles::lookup_module_path_via_hook(base).unwrap_or_default();
            format!("{}+{:#x}", path.rsplit(['/', '\\']).next().unwrap_or("exe"), addr - base)
        }
        None => format!("{addr:#x}"),
    }
}

fn report() {
    loop {
        std::thread::sleep(Duration::from_secs(10));
        let alive: Vec<i32> = std::fs::read_dir("/proc/self/task").into_iter().flatten().flatten()
            .filter_map(|e| e.file_name().to_str()?.parse().ok()).collect();
        let mut map = LATEST.lock().unwrap();
        map.retain(|tid, _| alive.contains(tid));
        let mut long: Vec<_> = map.iter().filter(|(_, w)| w.since.elapsed() > Duration::from_secs(5)).collect();
        long.sort_by_key(|(_, w)| w.since);
        for (tid, w) in long {
            eprintln!("[upp-wait] tid={tid} {}s in {}({:#x}, timeout={}) from {}",
                      w.since.elapsed().as_secs(), w.name, w.arg,
                      if w.timeout == u32::MAX { "INFINITE".into() } else { w.timeout.to_string() }, describe(w.ret));
        }
    }
}

pub fn wrap(dll: &str, name: &str) -> Option<usize> {
    thread_local!(static INSIDE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) });
    if std::env::var_os("UPP_TRACE_WAITS").is_none() || INSIDE.with(|i| i.get()) {
        return None;
    }
    let id = WAITS.iter().position(|w| *w == name)?;
    // Resolve what the rest of the chain would return.
    INSIDE.with(|i| i.set(true));
    let target = tux_kernel::lookup_export(dll, name);
    INSIDE.with(|i| i.set(false));
    START.call_once(|| { std::thread::spawn(report); });
    crate::ws2_trace::logging_stub(target?, id, record)
}
