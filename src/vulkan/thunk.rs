//! win64 -> sysv64 thunks for every Vulkan command (generated list in commands.rs).
//! Each thunk calls the host function stored in its HOST slot. Slots are filled by
//! `resolve` before a thunk is handed out, so a thunk never runs with an empty slot.
use std::sync::atomic::{AtomicUsize, Ordering};

/// `const VkAllocationCallbacks*`. Guest callbacks use the Windows convention and
/// cannot be called by the host driver, so the driver always uses its own allocator.
#[repr(transparent)]
#[derive(Clone, Copy)]
pub struct Alloc(#[allow(dead_code)] usize);

pub trait Host {
    type T;
    fn host(self) -> Self::T;
}
macro_rules! same {
    ($($t:ty),*) => { $(impl Host for $t { type T = $t; #[inline(always)] fn host(self) -> $t { self } })* };
}
same!(usize, f32, f64, u16, u8);
impl Host for Alloc {
    type T = usize;
    #[inline(always)]
    fn host(self) -> usize { 0 }
}

pub struct Entry {
    pub name: &'static str,
    pub thunk: *const (),
}
unsafe impl Sync for Entry {}

macro_rules! commands {
    ($($name:ident($($arg:ident: $ty:ty),*);)*) => {
        #[allow(non_camel_case_types, clippy::upper_case_acronyms, dead_code)]
        #[derive(Clone, Copy)]
        enum Id { $($name),* }
        /// Sorted by name; index i belongs to HOST[i].
        pub static TABLE: &[$crate::vulkan::thunk::Entry] = &[
            $($crate::vulkan::thunk::Entry { name: stringify!($name), thunk: $name as *const () }),*
        ];
        pub static HOST: [std::sync::atomic::AtomicUsize; TABLE.len()] =
            [const { std::sync::atomic::AtomicUsize::new(0) }; TABLE.len()];
        $(
            #[allow(non_snake_case, clippy::too_many_arguments)]
            unsafe extern "win64" fn $name($($arg: $ty),*) -> usize {
                use $crate::vulkan::thunk::Host;
                let f: unsafe extern "sysv64" fn($(<$ty as Host>::T),*) -> usize =
                    std::mem::transmute(HOST[Id::$name as usize].load(std::sync::atomic::Ordering::Relaxed));
                f($($arg.host()),*)
            }
        )*
    };
}
pub(crate) use commands;

/// Index of a generated command.
pub fn index(name: &str) -> Option<usize> {
    super::commands::TABLE.binary_search_by(|e| e.name.cmp(name)).ok()
}

/// Stores the host entry point and returns the guest thunk for `name`.
pub fn bind(name: &str, host: usize) -> Option<usize> {
    if host == 0 {
        return None;
    }
    let i = index(name)?;
    super::commands::HOST[i].store(host, Ordering::Relaxed);
    Some(super::commands::TABLE[i].thunk as usize)
}

#[allow(dead_code)]
pub fn slot(name: &str) -> Option<&'static AtomicUsize> { index(name).map(|i| &super::commands::HOST[i]) }

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicU64;

    static SEEN: AtomicU64 = AtomicU64::new(0);
    extern "sysv64" fn depth_bias(cmd: usize, constant: f32, clamp: f32, slope: f32) -> usize {
        SEEN.store(cmd as u64, Ordering::Relaxed);
        (constant * 100.0 + clamp * 10.0 + slope) as usize
    }
    extern "sysv64" fn create(info: usize, alloc: usize, out: usize) -> usize {
        assert_eq!(alloc, 0, "guest allocator must not reach the host");
        unsafe { *(out as *mut usize) = info + 1 };
        0
    }
    extern "sysv64" fn ten(a: usize, b: usize, c: usize, d: usize, e: usize, f: usize, g: usize, h: usize, i: usize, j: usize) -> usize {
        a + 2 * b + 3 * c + 4 * d + 5 * e + 6 * f + 7 * g + 8 * h + 9 * i + 10 * j
    }
    extern "sysv64" fn stipple(_cmd: usize, factor: usize, pattern: u16) -> usize { (factor as u32 as usize) << 16 | pattern as usize }

    #[test]
    fn table_is_sorted_and_complete() {
        let t = super::super::commands::TABLE;
        assert!(t.windows(2).all(|w| w[0].name < w[1].name));
        for name in ["vkCreateInstance", "vkQueuePresentKHR", "vkCmdDraw", "vkCreateWaylandSurfaceKHR"] {
            assert_eq!(index(name).is_some(), name != "vkCreateWaylandSurfaceKHR", "{name}");
        }
        assert!(index("vkCreateWin32SurfaceKHR").is_none() && index("vkGetMemoryWin32HandleKHR").is_none());
    }

    #[test]
    fn thunks_convert_calling_convention() {
        unsafe {
            let f: unsafe extern "win64" fn(usize, f32, f32, f32) -> usize =
                std::mem::transmute(bind("vkCmdSetDepthBias", depth_bias as *const () as usize).unwrap());
            assert_eq!(f(0x55, 1.0, 2.0, 3.0), 123);
            assert_eq!(SEEN.load(Ordering::Relaxed), 0x55);

            let f: unsafe extern "win64" fn(usize, usize, *mut usize) -> u32 =
                std::mem::transmute(bind("vkCreateInstance", create as *const () as usize).unwrap());
            let mut out = 0;
            assert_eq!(f(41, 0xdead, &mut out), 0);
            assert_eq!(out, 42);

            let f: unsafe extern "win64" fn(usize, usize, usize, usize, usize, usize, usize, usize, usize, usize) =
                std::mem::transmute(bind("vkCmdPipelineBarrier", ten as *const () as usize).unwrap());
            let g: unsafe extern "win64" fn(usize, usize, usize, usize, usize, usize, usize, usize, usize, usize) -> usize =
                std::mem::transmute(f);
            assert_eq!(g(1, 1, 1, 1, 1, 1, 1, 1, 1, 1), 55);

            let f: unsafe extern "win64" fn(usize, u32, u16) -> usize =
                std::mem::transmute(bind("vkCmdSetLineStippleKHR", stipple as *const () as usize).unwrap());
            assert_eq!(f(0, 3, 0xabcd), 3 << 16 | 0xabcd);
            assert!(bind("vkCmdDraw", 0).is_none() && bind("vkNoSuchCommand", 1).is_none());
        }
    }
}
