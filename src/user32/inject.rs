//! Debug aid: scripted input for headless tests. `UPP_INJECT="20:move 960 627;21:click;
//! 25:key 28"` feeds events at the given seconds after the first window appears, through
//! the same path as Wayland input. Actions: `move X Y`, `click [button]` (evdev code,
//! default left), `down/up [button]`, `wheel D`, `key CODE` (evdev key code).
use super::{backend as wl, input, window};
use std::time::{Duration, Instant};

fn event(kind: u32, hwnd: usize, a: i32, b: i32, c: i32, code: u32) -> wl::Event {
    wl::Event { kind, window: hwnd as u64, a, b, c, code, utf32: 0, mods: 0 }
}

pub fn start() {
    let Ok(script) = std::env::var("UPP_INJECT") else { return };
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        std::thread::spawn(move || {
            let begin = Instant::now();
            let hwnd = loop {
                if let Some(h) = window::shown_window() { break h; }
                std::thread::sleep(Duration::from_millis(100));
            };
            let (mut x, mut y) = (0, 0);
            for step in script.split(';').map(str::trim).filter(|s| !s.is_empty()) {
                let Some((at, action)) = step.split_once(':') else { continue };
                let at: f64 = at.trim().parse().unwrap_or(0.0);
                if let Some(wait) = Duration::from_secs_f64(at).checked_sub(begin.elapsed()) {
                    std::thread::sleep(wait);
                }
                let args: Vec<&str> = action.split_whitespace().collect();
                let num = |i: usize, default: i32| args.get(i).and_then(|v| v.parse().ok()).unwrap_or(default);
                eprintln!("[upp-inject] {action}");
                let send = |e: wl::Event| input::on_event(&e);
                match args.first().copied() {
                    Some("move") => {
                        (x, y) = (num(1, x), num(2, y));
                        send(event(wl::MOTION, hwnd, x, y, 0, 0));
                    }
                    Some("click") => {
                        let b = num(1, 0x110) as u32;
                        send(event(wl::BUTTON, hwnd, 1, x, y, b));
                        std::thread::sleep(Duration::from_millis(80));
                        send(event(wl::BUTTON, hwnd, 0, x, y, b));
                    }
                    Some(d @ ("down" | "up")) => send(event(wl::BUTTON, hwnd, (d == "down") as i32, x, y, num(1, 0x110) as u32)),
                    Some("wheel") => send(event(wl::WHEEL, hwnd, num(1, -120), 0, 0, 0)),
                    Some("key") => {
                        let code = num(1, 28) as u32;
                        send(event(wl::KEY, hwnd, 1, 0, 0, code));
                        std::thread::sleep(Duration::from_millis(80));
                        send(event(wl::KEY, hwnd, 0, 0, 0, code));
                    }
                    _ => eprintln!("[upp-inject] unknown action {action}"),
                }
            }
        });
    });
}
