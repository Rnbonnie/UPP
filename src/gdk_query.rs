//! xgameruntime.dll!QueryApiImpl wrapper: completes GDK interfaces the runtime
//! leaves out for a PC title.
//! - XNetworking: GetConnectivityHint reports the host's connectivity (xnetworking.rs).
//! - XSpeechSynthesizer (on the XAccessibility object): Minecraft creates a synthesizer
//!   for its narrator while loading and waits forever when that fails; ours offers one
//!   voice and silent audio.
//! - XGameActivation and XError: registration objects instead of E_NOINTERFACE.
//! - XStore: the PC interface (84 slots) from xstore.rs replaces the console one.
//! - XGameRuntimeIsFeatureAvailable answers true for the features that have an
//!   implementation. TuxCity answers false for everything; Minecraft then takes a
//!   path without users and packages and its loading stops at 39%.
//! Interface GUIDs and vtable slots follow the public GDK headers and the wrappers in
//! xgameruntime.lib (function name -> GUIDs -> slot).
//! `UPP_TRACE_GDK=1` logs every call into the returned objects as
//! `[upp-gdk] tid iid slot args`; map (iid, slot) to names with the lib's wrappers.
use std::{
    ffi::c_void,
    sync::atomic::{AtomicUsize, Ordering},
};

static QUERY_API_IMPL: AtomicUsize = AtomicUsize::new(0);

const S_OK: i32 = 0;
const E_INVALIDARG: i32 = 0x8007_0057_u32 as i32;
const E_POINTER: i32 = 0x8000_4003_u32 as i32;
const E_NOTIMPL: i32 = 0x8000_4001_u32 as i32;

type Guid = [u8; 16];

const fn guid(s: &str) -> Guid {
    // "xxxxxxxx-xxxx-xxxx-xxxx-xxxxxxxxxxxx" in the Windows (little-endian fields) layout.
    const fn hex(c: u8) -> u8 {
        match c {
            b'0'..=b'9' => c - b'0',
            b'a'..=b'f' => c - b'a' + 10,
            _ => c - b'A' + 10,
        }
    }
    let b = s.as_bytes();
    let mut raw = [0u8; 16];
    let (mut i, mut n) = (0, 0);
    while i < b.len() {
        if b[i] == b'-' {
            i += 1;
            continue;
        }
        raw[n] = hex(b[i]) << 4 | hex(b[i + 1]);
        n += 1;
        i += 2;
    }
    [raw[3], raw[2], raw[1], raw[0], raw[5], raw[4], raw[7], raw[6],
     raw[8], raw[9], raw[10], raw[11], raw[12], raw[13], raw[14], raw[15]]
}

const XNETWORKING: Guid = guid("bf2346b2-39af-4658-b5ea-44713c7e83b3");
const XSPEECH: Guid = guid("d722b373-8c4d-4692-9e51-d6ad9b37aa7d");
const XACTIVATION_A: Guid = guid("7f0fe8b8-e075-49ab-9aa7-a1e065489a9e");
const XACTIVATION_B: Guid = guid("2e4f76fe-0fc7-461e-ab4d-a4499434c3cf");
const XERROR: Guid = guid("8ca467f7-22e8-4096-8456-bb8aa13f79d8");
const XSTORE_A: Guid = guid("0dd112ac-7c24-448c-b92b-3960fb5bd30c");
const XSTORE_B: Guid = guid("b09d803c-2414-4a05-82c6-66dfdc9e9a44");
const XFEATURE: Guid = guid("8836fe87-edb9-4fe3-8dad-05f0d2cd5b40");

/// XGameRuntimeFeature values (XGameRuntimeFeature.h) backed by an implementation:
/// XAccessibility 0, XAsync 2, XAsyncProvider 3, XDisplay 4, XGame 5, XGameSave 7,
/// XNetworking 10, XPackage 11, XPersistentLocalStorage 12, XSpeechSynthesizer 13,
/// XStore 14, XSystem 15, XTaskQueue 16, XThread 17, XUser 18, XError 19, XGameEvent 20.
/// Missing: XAppCapture 1, XGameInvite 6, XGameUI 8, XLauncher 9, XGameStreaming 21+.
pub fn feature_available(feature: u32) -> bool {
    matches!(feature, 0 | 2..=5 | 7 | 10..=20)
}
extern "win64" fn is_feature_available(_: usize, feature: u32) -> u8 {
    feature_available(feature) as u8
}

// --- objects ---------------------------------------------------------------

#[repr(C)]
struct Object {
    vtable: *const usize,
}
unsafe impl Sync for Object {}

unsafe extern "win64" fn query_interface(this: usize, _iid: *const Guid, out: *mut usize) -> i32 {
    if out.is_null() {
        return E_POINTER;
    }
    *out = this;
    S_OK
}
extern "win64" fn add_ref(_: usize) -> u32 { 1 }
extern "win64" fn release(_: usize) -> u32 { 1 }
extern "win64" fn not_impl(_: usize) -> i32 { E_NOTIMPL }

fn leak_object(slots: &[(usize, usize)]) -> usize {
    leak_object_sized(32, slots)
}

/// An object with an `n`-slot vtable: IUnknown, `slots`, E_NOTIMPL elsewhere.
pub(crate) fn leak_object_sized(n: usize, slots: &[(usize, usize)]) -> usize {
    let mut vt = vec![not_impl as *const () as usize; n];
    vt[0] = query_interface as *const () as usize;
    vt[1] = add_ref as *const () as usize;
    vt[2] = release as *const () as usize;
    for &(i, f) in slots {
        vt[i] = f;
    }
    let vt: &'static [usize] = Vec::leak(vt);
    Box::leak(Box::new(Object { vtable: vt.as_ptr() })) as *mut Object as usize
}

// --- XGameActivation: 3 RegisterForEvent, 4 UnregisterForEvent, 5 AcceptPendingInvite ---
// Activation events (protocol, file, invite) only arrive with a special launch.

unsafe extern "win64" fn activation_register(_: usize, _queue: usize, _ctx: usize, callback: usize, token: *mut u64) -> i32 {
    if callback == 0 || token.is_null() {
        return E_INVALIDARG;
    }
    *token = 1;
    S_OK
}
extern "win64" fn activation_unregister(_: usize, _token: u64, _wait: u8) -> u8 { 1 }
extern "win64" fn activation_accept(_: usize, _uri: usize) -> i32 { S_OK }

// --- XError: 3 Report, 4 SetCallback, 5 SetOptions --------------------------

extern "win64" fn error_report(_: usize, _hr: i32, _message: usize) {}
extern "win64" fn error_set_callback(_: usize, _callback: usize, _context: usize) {}
extern "win64" fn error_set_options(_: usize, _with_debugger: u32, _without: u32) {}

// --- XSpeechSynthesizer slots on the XAccessibility object -------------------
// 8 EnumerateInstalledVoices, 9 Create, 10 CloseHandle, 11 SetDefaultVoice,
// 12 SetCustomVoice, 13 CreateStreamFromText, 14 CloseStreamHandle,
// 15 GetStreamDataSize, 16 GetStreamData, 21 CreateStreamFromSsml.

#[repr(C)]
struct VoiceInformation {
    description: *const u8,
    display_name: *const u8,
    gender: u32,
    voice_id: *const u8,
    language: *const u8,
}

const VOICE_ID: &[u8] = b"upp-default\0";

unsafe extern "win64" fn speech_enumerate(_: usize, context: usize, callback: usize) -> i32 {
    if callback == 0 {
        return E_INVALIDARG;
    }
    let info = VoiceInformation {
        description: b"UPP default voice\0".as_ptr(),
        display_name: b"UPP Voice\0".as_ptr(),
        gender: 0,
        voice_id: VOICE_ID.as_ptr(),
        language: b"en-US\0".as_ptr(),
    };
    let cb: unsafe extern "win64" fn(*const VoiceInformation, usize) -> u8 = std::mem::transmute(callback);
    cb(&info, context);
    S_OK
}

unsafe extern "win64" fn speech_create(_: usize, out: *mut usize) -> i32 {
    if out.is_null() {
        return E_POINTER;
    }
    *out = Box::into_raw(Box::new(0u64)) as usize;
    S_OK
}
unsafe extern "win64" fn speech_close(_: usize, handle: usize) -> i32 {
    if handle != 0 {
        drop(Box::from_raw(handle as *mut u64));
    }
    S_OK
}
extern "win64" fn speech_set_default(_: usize, handle: usize) -> i32 {
    if handle == 0 { E_INVALIDARG } else { S_OK }
}
extern "win64" fn speech_set_custom(_: usize, handle: usize, voice: usize) -> i32 {
    if handle == 0 || voice == 0 { E_INVALIDARG } else { S_OK }
}

/// RIFF/WAVE, 16 kHz mono 16-bit PCM, with `ms` of silence.
pub fn silent_wav(ms: u32) -> Vec<u8> {
    let rate = 16_000u32;
    let data_len = rate * 2 * ms / 1000;
    let mut w = Vec::with_capacity(44 + data_len as usize);
    w.extend_from_slice(b"RIFF");
    w.extend_from_slice(&(36 + data_len).to_le_bytes());
    w.extend_from_slice(b"WAVEfmt ");
    w.extend_from_slice(&16u32.to_le_bytes());
    w.extend_from_slice(&1u16.to_le_bytes()); // PCM
    w.extend_from_slice(&1u16.to_le_bytes()); // mono
    w.extend_from_slice(&rate.to_le_bytes());
    w.extend_from_slice(&(rate * 2).to_le_bytes());
    w.extend_from_slice(&2u16.to_le_bytes());
    w.extend_from_slice(&16u16.to_le_bytes());
    w.extend_from_slice(b"data");
    w.extend_from_slice(&data_len.to_le_bytes());
    w.resize(44 + data_len as usize, 0);
    w
}

unsafe extern "win64" fn speech_stream(_: usize, handle: usize, text: usize, out: *mut usize) -> i32 {
    if handle == 0 || text == 0 || out.is_null() {
        return E_INVALIDARG;
    }
    *out = Box::into_raw(Box::new(silent_wav(100))) as usize;
    S_OK
}
unsafe extern "win64" fn speech_close_stream(_: usize, stream: usize) -> i32 {
    if stream != 0 {
        drop(Box::from_raw(stream as *mut Vec<u8>));
    }
    S_OK
}
unsafe extern "win64" fn speech_stream_size(_: usize, stream: usize, size: *mut usize) -> i32 {
    if stream == 0 || size.is_null() {
        return E_INVALIDARG;
    }
    *size = (*(stream as *const Vec<u8>)).len();
    S_OK
}
unsafe extern "win64" fn speech_stream_data(_: usize, stream: usize, cap: usize, buf: *mut c_void, used: *mut usize) -> i32 {
    if stream == 0 || buf.is_null() {
        return E_INVALIDARG;
    }
    let data = &*(stream as *const Vec<u8>);
    if cap < data.len() {
        return 0x8007_007a_u32 as i32; // E_NOT_SUFFICIENT_BUFFER
    }
    std::ptr::copy_nonoverlapping(data.as_ptr(), buf.cast(), data.len());
    if !used.is_null() {
        *used = data.len();
    }
    S_OK
}

fn patch(object: usize, slots: &[(usize, usize)]) {
    unsafe {
        // The runtime's objects carry a private, writable vtable.
        let vtable = *(object as *const *mut usize);
        for &(i, f) in slots {
            *vtable.add(i) = f;
        }
    }
}

fn f(p: *const ()) -> usize { p as usize }

unsafe extern "win64" fn query_api_impl(provider: *const Guid, iid: *const Guid, out: *mut usize) -> i32 {
    let real: unsafe extern "win64" fn(*const Guid, *const Guid, *mut usize) -> i32 =
        std::mem::transmute(QUERY_API_IMPL.load(Ordering::Acquire));
    let hr = real(provider, iid, out);
    if provider.is_null() || iid.is_null() || out.is_null() {
        return hr;
    }
    let (p, i) = (*provider, *iid);
    let pair = |a: Guid, b: Guid| (p == a && i == b) || (p == b && i == a);
    if pair(XSTORE_A, XSTORE_B) {
        *out = crate::xstore::object();
        return {
            trace_object(*out, &XSTORE_B);
            S_OK
        };
    }
    let traced = |hr: i32, out: *mut usize| {
        if hr >= 0 && *out != 0 {
            trace_object(*out, &i);
        }
        hr
    };
    if hr >= 0 && *out != 0 {
        if i == XNETWORKING {
            patch(*out, &[(15, f(crate::xnetworking::connectivity_hint as _))]);
        } else if i == XFEATURE {
            patch(*out, &[(3, f(is_feature_available as _))]);
        } else if i == XSPEECH {
            patch(*out, &[
                (8, f(speech_enumerate as _)), (9, f(speech_create as _)), (10, f(speech_close as _)),
                (11, f(speech_set_default as _)), (12, f(speech_set_custom as _)),
                (13, f(speech_stream as _)), (14, f(speech_close_stream as _)),
                (15, f(speech_stream_size as _)), (16, f(speech_stream_data as _)),
                (21, f(speech_stream as _)),
            ]);
        }
        return traced(hr, out);
    }
    use std::sync::OnceLock;
    static ACTIVATION: OnceLock<usize> = OnceLock::new();
    static ERROR: OnceLock<usize> = OnceLock::new();
    let object = if pair(XACTIVATION_A, XACTIVATION_B) {
        *ACTIVATION.get_or_init(|| leak_object(&[
            (3, f(activation_register as _)), (4, f(activation_unregister as _)), (5, f(activation_accept as _)),
        ]))
    } else if p == XERROR && i == XERROR {
        *ERROR.get_or_init(|| leak_object(&[
            (3, f(error_report as _)), (4, f(error_set_callback as _)), (5, f(error_set_options as _)),
        ]))
    } else {
        return hr;
    };
    *out = object;
    traced(S_OK, out)
}

/// Highest vtable slot of each interface, from the GDK's wrappers; bounds the tracing
/// patch so it never writes past a runtime object's vtable.
fn max_slot(iid: &Guid) -> usize {
    const TABLE: &[(&str, usize)] = &[
        ("01acd177-91f9-4763-a38e-ccbb55ce32e0", 49), ("073b7dcb-1fcf-4030-94be-e3c9eb623428", 30),
        ("bf2346b2-39af-4658-b5ea-44713c7e83b3", 20), ("d722b373-8c4d-4692-9e51-d6ad9b37aa7d", 21),
        ("1bfff3af-f14a-40a3-8e35-9ada906593f9", 32), ("2549f142-6419-4a06-97b5-931aab7c2f34", 5),
        ("1861cf2e-e18b-4834-a9f5-b4a4e6efb4cf", 8), ("b884675d-b738-4a9c-815d-9a9a1e0c6c9b", 3),
        ("8836fe87-edb9-4fe3-8dad-05f0d2cd5b40", 3), ("0cc6a956-e7e1-4fdf-9341-9d5da649ebc8", 10),
        ("cef4fac0-7676-4a94-a119-4c43f9eb5b74", 3), ("b09d803c-2414-4a05-82c6-66dfdc9e9a44", 83),
        ("2e4f76fe-0fc7-461e-ab4d-a4499434c3cf", 5), ("8ca467f7-22e8-4096-8456-bb8aa13f79d8", 5),
        ("41a4e10c-5a7e-41d9-8c37-37bde62a07d6", 8), ("0b9d556e-ab70-43f4-baa0-9999ac4cb040", 41),
        ("2d42fea5-e71d-4b76-97cd-c50afbb3ae5d", 72), ("35f07670-706e-4bfb-9476-090798c5ebf3", 4),
        ("0651aae2-4012-4077-bf84-8b9097090e2c", 7), ("eb9bf948-18dc-4d82-bbcc-40e0a809c4c0", 38),
        ("704c3f58-e629-4cc2-b197-30511b996fe2", 32),
    ];
    // TuxCity's objects have 48 slots, its XStore2 80; our XStore has 84.
    let cap = if *iid == guid("2d42fea5-e71d-4b76-97cd-c50afbb3ae5d") { 79 }
              else if *iid == XSTORE_B { 83 } else { 47 };
    TABLE.iter().find(|(g, _)| guid(g) == *iid).map_or(0, |&(_, n)| n.min(cap))
}

static TRACE_IIDS: std::sync::Mutex<Vec<(Guid, usize)>> = std::sync::Mutex::new(Vec::new());

extern "win64" fn trace_call(id: usize, regs: *const usize) {
    let r = |i: usize| unsafe { *regs.add(i) };
    let (iid, slot) = TRACE_IIDS.lock().unwrap()[id];
    let g = format!("{:02x}{:02x}{:02x}{:02x}", iid[3], iid[2], iid[1], iid[0]);
    eprintln!("[upp-gdk] tid={} {g} slot {slot} ({:#x}, {:#x}, {:#x}) ret={:#x}",
              unsafe { libc::gettid() }, r(5), r(4), r(3), r(7));
}

fn trace_object(object: usize, iid: &Guid) {
    use std::{collections::HashSet, sync::Mutex};
    static DONE: Mutex<Option<HashSet<usize>>> = Mutex::new(None);
    if std::env::var_os("UPP_TRACE_GDK").is_none() {
        return;
    }
    let max = max_slot(iid);
    unsafe {
        let vtable = *(object as *const *mut usize);
        if !DONE.lock().unwrap().get_or_insert_with(HashSet::new).insert(vtable as usize) {
            return;
        }
        for slot in 3..=max {
            let id = {
                let mut ids = TRACE_IIDS.lock().unwrap();
                ids.push((*iid, slot));
                ids.len() - 1
            };
            if let Some(stub) = crate::ws2_trace::logging_stub(*vtable.add(slot), id, trace_call) {
                *vtable.add(slot) = stub;
            }
        }
    }
}

/// Wraps xgameruntime.dll!QueryApiImpl; `real` is the runtime's export.
pub fn wrap_query_api_impl(real: usize) -> usize {
    QUERY_API_IMPL.store(real, Ordering::Release);
    query_api_impl as *const () as usize
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn guid_layout_matches_windows() {
        // bf2346b2-39af-4658-b5ea-44713c7e83b3
        assert_eq!(XNETWORKING, [0xb2, 0x46, 0x23, 0xbf, 0xaf, 0x39, 0x58, 0x46,
                                 0xb5, 0xea, 0x44, 0x71, 0x3c, 0x7e, 0x83, 0xb3]);
    }

    #[test]
    fn features_with_an_implementation_are_available() {
        assert!(feature_available(18) && feature_available(11) && feature_available(2) && feature_available(15));
        assert!(!feature_available(1) && !feature_available(8) && !feature_available(21));
    }

    #[test]
    fn speech_stream_is_a_wav() {
        unsafe {
            let mut synth = 0;
            assert_eq!(speech_create(0, &mut synth), S_OK);
            let mut stream = 0;
            assert_eq!(speech_stream(0, synth, b"hi\0".as_ptr() as usize, &mut stream), S_OK);
            let mut size = 0;
            assert_eq!(speech_stream_size(0, stream, &mut size), S_OK);
            let mut buf = vec![0u8; size];
            let mut used = 0;
            assert_eq!(speech_stream_data(0, stream, size, buf.as_mut_ptr().cast(), &mut used), S_OK);
            assert_eq!((&buf[..4], &buf[8..12], used), (&b"RIFF"[..], &b"WAVE"[..], size));
            assert_eq!(speech_close_stream(0, stream), S_OK);
            assert_eq!(speech_close(0, synth), S_OK);
        }
    }
}
