//! Windows.UI.ViewManagement.UISettings for a light theme with the default blue accent.
//! One static object per interface. Every interface's QueryInterface reaches all others.
use super::*;
use std::sync::atomic::{AtomicI64, Ordering};

pub(super) const CLASS: &str = "Windows.UI.ViewManagement.UISettings";

const fn guid(v: u128) -> Guid {
    let b = v.to_be_bytes();
    [b[3], b[2], b[1], b[0], b[5], b[4], b[7], b[6], b[8], b[9], b[10], b[11], b[12], b[13], b[14], b[15]]
}
const IACTIVATION_FACTORY: Guid = guid(0x00000035_0000_0000_c000_000000000046);
const IAGILE_OBJECT: Guid = guid(0x94ea2b94_e9cc_49e0_c0ff_ee64ca8f5b90);
const IUI_SETTINGS: [Guid; 6] = [
    guid(0x85361600_1c63_4627_bcb1_3a89e0bc9c55),
    guid(0xbad82401_2721_44f9_bb91_2bb228be442f),
    guid(0x03021be4_5254_4781_8194_5168f7d06d7b),
    guid(0x52bb3002_919b_4d6b_9b78_8dd66ff4b93b),
    guid(0x5349d588_0cb5_5f05_bd34_706b3231f0bd),
    guid(0xaef19bd7_fe31_5a04_ada4_469aaec6dfa9),
];

#[repr(C)]
struct Obj {
    vtbl: *const *const (),
    name: &'static str,
}
unsafe impl Sync for Obj {}
type P = *const Obj;

unsafe extern "win64" fn query(this: P, iid: *const Guid, out: *mut P) -> Hr {
    if out.is_null() || iid.is_null() {
        return POINTER;
    }
    *out = ptr::null();
    let iid = *iid;
    let factory = ptr::eq(this, &FACTORY);
    *out = if matches!(iid, UNKNOWN | INSPECTABLE | IAGILE_OBJECT) {
        this
    } else if factory && iid == IACTIVATION_FACTORY {
        &FACTORY
    } else if let Some(n) = IUI_SETTINGS.iter().position(|g| *g == iid).filter(|_| !factory) {
        &SETTINGS[n]
    } else {
        eprintln!("[upp] unsupported interface on {}: {:02x?}", (*this).name, iid);
        return NO_INTERFACE;
    };
    0
}
extern "win64" fn add_ref(_: P) -> u32 { 2 }
extern "win64" fn release(_: P) -> u32 { 1 }
unsafe extern "win64" fn iids(this: P, count: *mut u32, out: *mut *mut Guid) -> Hr {
    if out.is_null() || count.is_null() {
        return POINTER;
    }
    let list: &[Guid] = if ptr::eq(this, &FACTORY) { &[IACTIVATION_FACTORY] } else { &IUI_SETTINGS };
    *out = tux_kernel::extra::win_co_task_mem_alloc(16 * list.len()) as *mut Guid;
    if (*out).is_null() {
        *count = 0;
        return 0x8007_000eu32 as Hr;
    }
    ptr::copy_nonoverlapping(list.as_ptr(), *out, list.len());
    *count = list.len() as u32;
    0
}
unsafe extern "win64" fn name(this: P, out: *mut H) -> Hr { string((*this).name, out) }
unsafe extern "win64" fn trust(_: P, out: *mut i32) -> Hr {
    if out.is_null() { return POINTER; }
    *out = 0;
    0
}
macro_rules! base {
    () => { [query as *const (), add_ref as *const (), release as *const (), iids as *const (), name as *const (), trust as *const ()] };
}

unsafe fn put<T>(out: *mut T, v: T) -> Hr {
    if out.is_null() { return POINTER; }
    out.write_unaligned(v);
    0
}
unsafe extern "win64" fn activate(_: P, out: *mut P) -> Hr { put(out, &SETTINGS[0] as P) }

// The settings never change, so handlers are accepted and never invoked.
static TOKEN: AtomicI64 = AtomicI64::new(1);
unsafe extern "win64" fn add_event(_: P, handler: usize, token: *mut i64) -> Hr {
    if handler == 0 { return POINTER; }
    put(token, TOKEN.fetch_add(1, Ordering::Relaxed))
}
extern "win64" fn remove_event(_: P, _: i64) -> Hr { 0 }

unsafe extern "win64" fn zero_u32(_: P, out: *mut u32) -> Hr { put(out, 0) }
unsafe extern "win64" fn one_u32(_: P, out: *mut u32) -> Hr { put(out, 1) }
unsafe extern "win64" fn hand(_: P, out: *mut i32) -> Hr { put(out, 1) } // RightHanded
unsafe extern "win64" fn cursor(_: P, out: *mut [f32; 2]) -> Hr { put(out, [32.0, 32.0]) }
unsafe extern "win64" fn scroll(_: P, out: *mut [f32; 2]) -> Hr { put(out, [17.0, 17.0]) }
unsafe extern "win64" fn thumb(_: P, out: *mut [f32; 2]) -> Hr { put(out, [17.0, 8.0]) }
unsafe extern "win64" fn duration(_: P, out: *mut u32) -> Hr { put(out, 5) }
unsafe extern "win64" fn blink(_: P, out: *mut u32) -> Hr { put(out, 530) }
unsafe extern "win64" fn double_click(_: P, out: *mut u32) -> Hr { put(out, 500) }
unsafe extern "win64" fn hover(_: P, out: *mut u32) -> Hr { put(out, 400) }
unsafe extern "win64" fn scale(_: P, out: *mut f64) -> Hr { put(out, 1.0) }

/// Windows.UI.Color is laid out as A, R, G, B.
const fn argb(v: u32) -> [u8; 4] { v.to_be_bytes() }
fn color(kind: i32) -> Option<[u8; 4]> {
    Some(argb(match kind {
        0 => 0xffffffff, // Background
        1 => 0xff000000, // Foreground
        2 => 0xff001a68, // AccentDark3
        3 => 0xff002642,
        4 => 0xff005a9e,
        5 => 0xff0078d4, // Accent
        6 => 0xff429ce3,
        7 => 0xff76b9ed,
        8 => 0xffa6d8ff, // AccentLight3
        _ => return None,
    }))
}
unsafe extern "win64" fn color_value(_: P, kind: i32, out: *mut [u8; 4]) -> Hr {
    match color(kind) {
        Some(c) => put(out, c),
        None => INVALID_ARG,
    }
}
unsafe extern "win64" fn element_color(_: P, element: i32, out: *mut [u8; 4]) -> Hr {
    // UIElementType: text and window frames dark, backgrounds light, highlights accent.
    let c = match element {
        0 | 4 | 6 | 9 | 1000 | 1001 => argb(0xff000000),
        2 | 7 | 8 | 1002 | 1003 => argb(0xffffffff),
        3 | 5 | 1004 | 1005 => argb(0xff0078d4),
        1 => argb(0xff6d6d6d),
        _ => return INVALID_ARG,
    };
    put(out, c)
}

struct Table<const N: usize>([*const (); N]);
unsafe impl<const N: usize> Sync for Table<N> {}

static FACTORY_VTBL: Table<7> = {
    let b = base!();
    Table([b[0], b[1], b[2], b[3], b[4], b[5], activate as *const ()])
};
static FACTORY: Obj = Obj { vtbl: FACTORY_VTBL.0.as_ptr(), name: CLASS };

macro_rules! table {
    ($($f:expr),* $(,)?) => {{
        let b = base!();
        Table([b[0], b[1], b[2], b[3], b[4], b[5], $($f as *const ()),*])
    }};
}
static V1: Table<19> = table!(hand, cursor, scroll, scroll, thumb, duration, one_u32, zero_u32,
    blink, one_u32, double_click, hover, element_color);
static V2: Table<9> = table!(scale, add_event, remove_event);
static V3: Table<9> = table!(color_value, add_event, remove_event);
static V4: Table<9> = table!(one_u32, add_event, remove_event);
static V5: Table<9> = table!(one_u32, add_event, remove_event);
static V6: Table<10> = table!(add_event, remove_event, add_event, remove_event);
static SETTINGS: [Obj; 6] = [
    Obj { vtbl: V1.0.as_ptr(), name: CLASS },
    Obj { vtbl: V2.0.as_ptr(), name: CLASS },
    Obj { vtbl: V3.0.as_ptr(), name: CLASS },
    Obj { vtbl: V4.0.as_ptr(), name: CLASS },
    Obj { vtbl: V5.0.as_ptr(), name: CLASS },
    Obj { vtbl: V6.0.as_ptr(), name: CLASS },
];

pub(super) unsafe fn factory(iid: *const Guid, out: *mut This) -> Hr {
    query(&FACTORY, iid, out.cast())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn guid_layout_matches_windows() {
        assert_eq!(IACTIVATION_FACTORY, [0x35, 0, 0, 0, 0, 0, 0, 0, 0xc0, 0, 0, 0, 0, 0, 0, 0x46]);
        assert_eq!(IAGILE_OBJECT[..4], [0x94, 0x2b, 0xea, 0x94]);
    }
}
