//! MMDevAPI endpoint objects for PC titles (FMOD's WASAPI output in Minecraft).
//!
//! TuxCity's WASAPI renders the stream: its IAudioClient, device clock thread
//! (signals the client's event every 10 ms period) and PulseAudio/ALSA output
//! are reused through `IMMDevice::Activate`. Its enumerator and device were made
//! for one Xbox title, though: they answer every QueryInterface with themselves,
//! so `IMMDevice -> IMMEndpoint::GetDataFlow` lands in `Activate`, and the empty
//! property store lacks `PKEY_AudioEngine_DeviceFormat`, which FMOD reads to pick
//! its speaker mode. These objects replace that surface for `CoCreateInstance`.
use std::sync::{Mutex, OnceLock};
use tux_kernel::kernel32::win_heap_alloc;

type Hr = i32;
const S_OK: Hr = 0;
const E_POINTER: Hr = 0x8000_4003u32 as Hr;
const E_NOINTERFACE: Hr = 0x8000_4002u32 as Hr;
const E_INVALIDARG: Hr = 0x8007_0057u32 as Hr;
const E_NOTFOUND: Hr = 0x8007_0490u32 as Hr; // HRESULT_FROM_WIN32(ERROR_NOT_FOUND)
const CLASS_E_NOAGGREGATION: Hr = 0x8004_0110u32 as Hr;

const CLSID_MMDEVICE_ENUMERATOR: &str = "bcde0395-e52f-467c-8e3d-c4579291692e";
const IID_IUNKNOWN: &str = "00000000-0000-0000-c000-000000000046";
const IID_IMMDEVICE_ENUMERATOR: &str = "a95664d2-9614-4f35-a746-de8db63617e6";
const IID_IMMDEVICE_COLLECTION: &str = "0bd7a1be-7a1a-44db-8397-cc5392387b5e";
const IID_IMMDEVICE: &str = "d666063f-1587-4e43-81f1-b948e807363f";
const IID_IMMENDPOINT: &str = "1be09788-6894-4089-8586-9a2a6c265ac5";
const IID_IPROPERTY_STORE: &str = "886d8eeb-8cf2-4446-8d02-cdba1dbdcf99";

const E_RENDER: u32 = 0;
const E_CAPTURE: u32 = 1;
const DEVICE_STATE_ACTIVE: u32 = 1;

const DEVICE_NAME: &str = "UPP Audio Output";
const DEVICE_ID: &str = "{0.0.0.00000000}.{55505000-0000-4000-8000-617564696f00}";
const ENDPOINT_GUID: &str = "{55505000-0000-4000-8000-617564696f00}";

fn guid(p: usize) -> String {
    if p < 0x10000 {
        return String::new();
    }
    let g = unsafe { &*(p as *const [u8; 16]) };
    format!(
        "{:08x}-{:04x}-{:04x}-{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
        u32::from_le_bytes([g[0], g[1], g[2], g[3]]),
        u16::from_le_bytes([g[4], g[5]]),
        u16::from_le_bytes([g[6], g[7]]),
        g[8],
        g[9],
        g[10],
        g[11],
        g[12],
        g[13],
        g[14],
        g[15]
    )
}

unsafe fn put<T>(p: *mut T, v: T) -> bool {
    if (p as usize) < 0x10000 {
        return false;
    }
    p.write(v);
    true
}

fn log_once(msg: String) {
    static SEEN: Mutex<Vec<String>> = Mutex::new(Vec::new());
    let mut seen = SEEN.lock().unwrap();
    if !seen.contains(&msg) {
        eprintln!("[upp-audio] {msg}");
        seen.push(msg);
    }
}

/// CoTaskMemAlloc-compatible memory (TuxCity's CoTaskMemFree uses the process heap).
fn task_alloc(bytes: usize) -> *mut u8 {
    win_heap_alloc(0, 8 /* HEAP_ZERO_MEMORY */, bytes) as *mut u8
}

fn task_wstr(s: &str) -> usize {
    let w: Vec<u16> = s.encode_utf16().chain([0]).collect();
    let p = task_alloc(w.len() * 2);
    if !p.is_null() {
        unsafe { std::ptr::copy_nonoverlapping(w.as_ptr(), p.cast(), w.len()) };
    }
    p as usize
}

// The endpoint objects live for the whole process, so reference counts are nominal.
extern "win64" fn add_ref(_this: usize) -> u32 {
    1
}

/// Leak `[vtbl, extra]`: the interface pointer plus one word of per-object data.
fn object(vtbl: &'static [usize], extra: usize) -> usize {
    Box::into_raw(Box::new([vtbl.as_ptr() as usize, extra])) as usize
}

macro_rules! vtbl {
    ($($f:expr),* $(,)?) => {{
        static V: OnceLock<Vec<usize>> = OnceLock::new();
        V.get_or_init(|| vec![$($f as *const () as usize),*]).as_slice()
    }};
}

/// QueryInterface for objects exposing one interface besides IUnknown.
unsafe fn qi_single(this: usize, riid: usize, own: &str, ppv: *mut usize) -> Hr {
    if !put(ppv, 0) {
        return E_POINTER;
    }
    let iid = guid(riid);
    if iid == IID_IUNKNOWN || iid == own {
        *ppv = this;
        return S_OK;
    }
    log_once(format!("QueryInterface({iid}) on {own} -> E_NOINTERFACE"));
    E_NOINTERFACE
}

// ---------------------------------------------------------------------------
// Mix format: what TuxCity's IAudioClient::GetMixFormat reports (48 kHz stereo float).
// ---------------------------------------------------------------------------

const MIX_RATE: u32 = 48_000;
const MIX_CHANNELS: u16 = 2;

fn mix_format() -> [u8; 40] {
    let block = MIX_CHANNELS * 4;
    let mut b = [0u8; 40];
    b[0..2].copy_from_slice(&0xFFFEu16.to_le_bytes()); // WAVE_FORMAT_EXTENSIBLE
    b[2..4].copy_from_slice(&MIX_CHANNELS.to_le_bytes());
    b[4..8].copy_from_slice(&MIX_RATE.to_le_bytes());
    b[8..12].copy_from_slice(&(MIX_RATE * u32::from(block)).to_le_bytes());
    b[12..14].copy_from_slice(&block.to_le_bytes());
    b[14..16].copy_from_slice(&32u16.to_le_bytes());
    b[16..18].copy_from_slice(&22u16.to_le_bytes()); // cbSize
    b[18..20].copy_from_slice(&32u16.to_le_bytes()); // wValidBitsPerSample
    b[20..24].copy_from_slice(&3u32.to_le_bytes()); // SPEAKER_FRONT_LEFT | SPEAKER_FRONT_RIGHT
                                                    // KSDATAFORMAT_SUBTYPE_IEEE_FLOAT
    b[24..40].copy_from_slice(&[
        3, 0, 0, 0, 0, 0, 0x10, 0, 0x80, 0, 0, 0xaa, 0, 0x38, 0x9b, 0x71,
    ]);
    b
}

// ---------------------------------------------------------------------------
// IPropertyStore (read-only endpoint properties)
// ---------------------------------------------------------------------------

const PKEY_DEVICE: &str = "a45c254e-df1c-4efd-8020-67d146a850e0";
const PKEY_DEVICE_INTERFACE: &str = "026e516e-b814-414b-83cd-856d6fef4822";
const PKEY_AUDIO_ENGINE: &str = "f19f064d-082c-4e27-bc73-6882a1bb8e4c";
const PKEY_AUDIO_ENGINE_OEM: &str = "e4870e26-3cc5-4cd2-ba46-ca0a9a70ed04";
const PKEY_AUDIO_ENDPOINT: &str = "1da5d803-d492-4edd-8c23-e0c0ffee7f0e";

/// (fmtid, pid) pairs answered by `GetValue`, in `GetAt` order.
const PROPERTIES: [(&str, u32); 8] = [
    (PKEY_DEVICE, 14),          // Device_FriendlyName
    (PKEY_DEVICE, 2),           // Device_DeviceDesc
    (PKEY_DEVICE_INTERFACE, 2), // DeviceInterface_FriendlyName
    (PKEY_AUDIO_ENGINE, 0),     // AudioEngine_DeviceFormat
    (PKEY_AUDIO_ENGINE_OEM, 3), // AudioEngine_OEMFormat
    (PKEY_AUDIO_ENDPOINT, 0),   // AudioEndpoint_FormFactor
    (PKEY_AUDIO_ENDPOINT, 3),   // AudioEndpoint_PhysicalSpeakers
    (PKEY_AUDIO_ENDPOINT, 4),   // AudioEndpoint_GUID
];

const VT_UI4: u16 = 19;
const VT_LPWSTR: u16 = 31;
const VT_BLOB: u16 = 65;

unsafe extern "win64" fn ps_qi(this: usize, riid: usize, ppv: *mut usize) -> Hr {
    qi_single(this, riid, IID_IPROPERTY_STORE, ppv)
}
unsafe extern "win64" fn ps_get_count(_this: usize, n: *mut u32) -> Hr {
    if put(n, PROPERTIES.len() as u32) {
        S_OK
    } else {
        E_POINTER
    }
}
unsafe extern "win64" fn ps_get_at(_this: usize, i: u32, key: *mut u8) -> Hr {
    let Some(&(fmtid, pid)) = PROPERTIES.get(i as usize) else {
        return E_INVALIDARG;
    };
    if (key as usize) < 0x10000 {
        return E_POINTER;
    }
    // Parse the canonical GUID text back into its little-endian layout.
    let hex: Vec<u8> = fmtid
        .split('-')
        .flat_map(|part| {
            (0..part.len())
                .step_by(2)
                .map(move |j| u8::from_str_radix(&part[j..j + 2], 16).unwrap())
        })
        .collect();
    let mut g = [0u8; 16];
    g[..4].copy_from_slice(&[hex[3], hex[2], hex[1], hex[0]]);
    g[4..6].copy_from_slice(&[hex[5], hex[4]]);
    g[6..8].copy_from_slice(&[hex[7], hex[6]]);
    g[8..].copy_from_slice(&hex[8..]);
    std::ptr::copy_nonoverlapping(g.as_ptr(), key, 16);
    (key.add(16) as *mut u32).write_unaligned(pid);
    S_OK
}
unsafe extern "win64" fn ps_get_value(_this: usize, key: usize, pv: *mut u8) -> Hr {
    if (pv as usize) < 0x10000 || key < 0x10000 {
        return E_POINTER;
    }
    std::ptr::write_bytes(pv, 0, 24); // VT_EMPTY: unknown keys are not an error
    let (fmtid, pid) = (guid(key), *((key + 16) as *const u32));
    let set_str = |s: &str| {
        *(pv as *mut u16) = VT_LPWSTR;
        *(pv.add(8) as *mut usize) = task_wstr(s);
    };
    let set_u32 = |v: u32| {
        *(pv as *mut u16) = VT_UI4;
        *(pv.add(8) as *mut u32) = v;
    };
    match (fmtid.as_str(), pid) {
        (PKEY_DEVICE, 14 | 2) | (PKEY_DEVICE_INTERFACE, 2) => set_str(DEVICE_NAME),
        (PKEY_AUDIO_ENGINE, 0) | (PKEY_AUDIO_ENGINE_OEM, 3) => {
            let fmt = mix_format();
            let blob = task_alloc(fmt.len());
            if blob.is_null() {
                return E_POINTER;
            }
            std::ptr::copy_nonoverlapping(fmt.as_ptr(), blob, fmt.len());
            *(pv as *mut u16) = VT_BLOB;
            *(pv.add(8) as *mut u32) = fmt.len() as u32;
            *(pv.add(16) as *mut usize) = blob as usize;
        }
        (PKEY_AUDIO_ENDPOINT, 0) => set_u32(1), // Speakers
        (PKEY_AUDIO_ENDPOINT, 3) => set_u32(3), // KSAUDIO_SPEAKER_STEREO
        (PKEY_AUDIO_ENDPOINT, 4) => set_str(ENDPOINT_GUID),
        _ => log_once(format!(
            "IPropertyStore::GetValue({fmtid},{pid}) -> VT_EMPTY"
        )),
    }
    S_OK
}
extern "win64" fn ps_read_only(_this: usize) -> Hr {
    0x8003_0005u32 as Hr // STG_E_ACCESSDENIED
}

fn property_store() -> usize {
    static P: OnceLock<usize> = OnceLock::new();
    *P.get_or_init(|| {
        let v = vtbl!(
            ps_qi,
            add_ref,
            add_ref,
            ps_get_count,
            ps_get_at,
            ps_get_value,
            ps_read_only,
            ps_read_only
        );
        object(v, 0)
    })
}

// ---------------------------------------------------------------------------
// IMMDevice + IMMEndpoint (one object, IMMEndpoint at offset 8)
// ---------------------------------------------------------------------------

/// TuxCity's render endpoint, whose `Activate` creates the IAudioClient that plays.
fn tux_device() -> usize {
    static D: OnceLock<usize> = OnceLock::new();
    *D.get_or_init(|| unsafe {
        let mut en = 0usize;
        let mut dev = 0usize;
        tux_kernel::wasapi::co_create_instance(
            CLSID_MMDEVICE_ENUMERATOR,
            &mut en as *mut _ as usize,
        );
        let get_default: extern "win64" fn(usize, u32, u32, *mut usize) -> Hr =
            std::mem::transmute(*(*(en as *const *const usize)).add(4));
        get_default(en, E_RENDER, 0, &mut dev);
        dev
    })
}

unsafe extern "win64" fn dev_qi(this: usize, riid: usize, ppv: *mut usize) -> Hr {
    if !put(ppv, 0) {
        return E_POINTER;
    }
    match guid(riid).as_str() {
        IID_IUNKNOWN | IID_IMMDEVICE => *ppv = this,
        IID_IMMENDPOINT => *ppv = this + 8,
        iid => {
            log_once(format!("IMMDevice::QueryInterface({iid}) -> E_NOINTERFACE"));
            return E_NOINTERFACE;
        }
    }
    S_OK
}
unsafe extern "win64" fn dev_activate(
    _this: usize,
    riid: usize,
    ctx: u32,
    params: usize,
    ppv: *mut usize,
) -> Hr {
    if !put(ppv, 0) {
        return E_POINTER;
    }
    let dev = tux_device();
    let activate: extern "win64" fn(usize, usize, u32, usize, *mut usize) -> Hr =
        std::mem::transmute(*(*(dev as *const *const usize)).add(3));
    let hr = activate(dev, riid, ctx, params, ppv);
    log_once(format!("IMMDevice::Activate({}) -> {hr:#x}", guid(riid)));
    hr
}
unsafe extern "win64" fn dev_open_property_store(_this: usize, _access: u32, pp: *mut usize) -> Hr {
    if put(pp, property_store()) {
        S_OK
    } else {
        E_POINTER
    }
}
unsafe extern "win64" fn dev_get_id(_this: usize, pp: *mut usize) -> Hr {
    if put(pp, task_wstr(DEVICE_ID)) {
        S_OK
    } else {
        E_POINTER
    }
}
unsafe extern "win64" fn dev_get_state(_this: usize, st: *mut u32) -> Hr {
    if put(st, DEVICE_STATE_ACTIVE) {
        S_OK
    } else {
        E_POINTER
    }
}
unsafe extern "win64" fn ep_qi(this: usize, riid: usize, ppv: *mut usize) -> Hr {
    dev_qi(this - 8, riid, ppv)
}
unsafe extern "win64" fn ep_get_data_flow(_this: usize, flow: *mut u32) -> Hr {
    if put(flow, E_RENDER) {
        S_OK
    } else {
        E_POINTER
    }
}

fn device() -> usize {
    static D: OnceLock<usize> = OnceLock::new();
    *D.get_or_init(|| {
        let dev = vtbl!(
            dev_qi,
            add_ref,
            add_ref,
            dev_activate,
            dev_open_property_store,
            dev_get_id,
            dev_get_state
        );
        let ep = vtbl!(ep_qi, add_ref, add_ref, ep_get_data_flow);
        object(dev, ep.as_ptr() as usize)
    })
}

// ---------------------------------------------------------------------------
// IMMDeviceCollection / IMMDeviceEnumerator
// ---------------------------------------------------------------------------

unsafe extern "win64" fn coll_qi(this: usize, riid: usize, ppv: *mut usize) -> Hr {
    qi_single(this, riid, IID_IMMDEVICE_COLLECTION, ppv)
}
unsafe extern "win64" fn coll_get_count(this: usize, n: *mut u32) -> Hr {
    if put(n, *((this + 8) as *const u32)) {
        S_OK
    } else {
        E_POINTER
    }
}
unsafe extern "win64" fn coll_item(this: usize, i: u32, pp: *mut usize) -> Hr {
    if !put(pp, 0) {
        return E_POINTER;
    }
    if i >= *((this + 8) as *const u32) {
        return E_INVALIDARG;
    }
    *pp = device();
    S_OK
}

fn collection(count: u32) -> usize {
    static C: OnceLock<[usize; 2]> = OnceLock::new();
    C.get_or_init(|| {
        let v = vtbl!(coll_qi, add_ref, add_ref, coll_get_count, coll_item);
        [object(v, 0), object(v, 1)]
    })[count as usize]
}

unsafe extern "win64" fn en_qi(this: usize, riid: usize, ppv: *mut usize) -> Hr {
    qi_single(this, riid, IID_IMMDEVICE_ENUMERATOR, ppv)
}
unsafe extern "win64" fn en_enum_audio_endpoints(
    _this: usize,
    flow: u32,
    mask: u32,
    pp: *mut usize,
) -> Hr {
    if flow > 2 || mask == 0 || mask > 0xf {
        return E_INVALIDARG;
    }
    // One active render endpoint; no capture devices.
    let render = flow != E_CAPTURE && mask & DEVICE_STATE_ACTIVE != 0;
    if put(pp, collection(render as u32)) {
        S_OK
    } else {
        E_POINTER
    }
}
unsafe extern "win64" fn en_get_default_audio_endpoint(
    _this: usize,
    flow: u32,
    role: u32,
    pp: *mut usize,
) -> Hr {
    if !put(pp, 0) {
        return E_POINTER;
    }
    log_once(format!("GetDefaultAudioEndpoint(flow={flow}, role={role})"));
    if flow != E_RENDER || role > 2 {
        return if flow == E_CAPTURE {
            E_NOTFOUND
        } else {
            E_INVALIDARG
        };
    }
    *pp = device();
    S_OK
}
unsafe extern "win64" fn en_get_device(_this: usize, id: *const u16, pp: *mut usize) -> Hr {
    if !put(pp, 0) || id.is_null() {
        return E_POINTER;
    }
    let len = (0..).take_while(|&i| *id.add(i) != 0).count();
    if String::from_utf16_lossy(std::slice::from_raw_parts(id, len)) != DEVICE_ID {
        return E_NOTFOUND;
    }
    *pp = device();
    S_OK
}
unsafe extern "win64" fn en_notification(_this: usize, client: usize) -> Hr {
    // No hot-plug: the single endpoint never changes, so callbacks never fire.
    if client == 0 {
        E_POINTER
    } else {
        S_OK
    }
}

fn enumerator() -> usize {
    static E: OnceLock<usize> = OnceLock::new();
    *E.get_or_init(|| {
        let v = vtbl!(
            en_qi,
            add_ref,
            add_ref,
            en_enum_audio_endpoints,
            en_get_default_audio_endpoint,
            en_get_device,
            en_notification,
            en_notification,
        );
        object(v, 0)
    })
}

unsafe extern "win64" fn co_create_instance(
    clsid: usize,
    outer: usize,
    ctx: u32,
    riid: usize,
    ppv: *mut usize,
) -> Hr {
    if guid(clsid) != CLSID_MMDEVICE_ENUMERATOR {
        return tux_kernel::extra::win_co_create_instance(clsid, outer, ctx, riid, ppv);
    }
    if outer != 0 {
        return CLASS_E_NOAGGREGATION;
    }
    let hr = en_qi(enumerator(), riid, ppv);
    log_once(format!("CoCreateInstance(MMDeviceEnumerator) -> {hr:#x}"));
    hr
}

pub fn lookup(dll: &str, name: &str) -> Option<usize> {
    let dll = tux_kernel::registry::normalize_dll_name(dll);
    let com = matches!(dll.as_str(), "ole32.dll" | "combase.dll")
        || dll.starts_with("api-ms-win-core-com-");
    (com && name == "CoCreateInstance").then_some(co_create_instance as *const () as usize)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn property_keys_round_trip() {
        for (i, &(fmtid, pid)) in PROPERTIES.iter().enumerate() {
            let mut key = [0u8; 20];
            assert_eq!(unsafe { ps_get_at(0, i as u32, key.as_mut_ptr()) }, S_OK);
            assert_eq!(guid(key.as_ptr() as usize), fmtid);
            assert_eq!(u32::from_le_bytes(key[16..].try_into().unwrap()), pid);
        }
        assert_eq!(
            unsafe { ps_get_at(0, PROPERTIES.len() as u32, [0u8; 20].as_mut_ptr()) },
            E_INVALIDARG
        );
    }

    #[test]
    fn endpoint_interfaces_are_distinct() {
        let (dev, mut out) = (device(), 0usize);
        let ep_iid: [u8; 16] = [
            0x88, 0x97, 0xe0, 0x1b, 0x94, 0x68, 0x89, 0x40, 0x85, 0x86, 0x9a, 0x2a, 0x6c, 0x26,
            0x5a, 0xc5,
        ];
        assert_eq!(guid(ep_iid.as_ptr() as usize), IID_IMMENDPOINT);
        unsafe {
            assert_eq!(dev_qi(dev, ep_iid.as_ptr() as usize, &mut out), S_OK);
            assert_eq!(out, dev + 8);
            let mut flow = 9u32;
            let vtbl = *(out as *const *const usize);
            let get_flow: unsafe extern "win64" fn(usize, *mut u32) -> Hr =
                std::mem::transmute(*vtbl.add(3));
            assert_eq!(get_flow(out, &mut flow), S_OK);
            assert_eq!(flow, E_RENDER);
            let unknown = [0xffu8; 16];
            assert_eq!(
                dev_qi(dev, unknown.as_ptr() as usize, &mut out),
                E_NOINTERFACE
            );
            assert_eq!(out, 0);
        }
    }

    #[test]
    fn capture_has_no_endpoints() {
        let mut out = 1usize;
        let mut n = 7u32;
        unsafe {
            assert_eq!(
                en_get_default_audio_endpoint(0, E_CAPTURE, 0, &mut out),
                E_NOTFOUND
            );
            assert_eq!(out, 0);
            assert_eq!(
                en_enum_audio_endpoints(0, E_CAPTURE, DEVICE_STATE_ACTIVE, &mut out),
                S_OK
            );
            coll_get_count(out, &mut n);
            assert_eq!(n, 0);
            assert_eq!(
                en_enum_audio_endpoints(0, E_RENDER, DEVICE_STATE_ACTIVE, &mut out),
                S_OK
            );
            coll_get_count(out, &mut n);
            assert_eq!(n, 1);
            assert_eq!(coll_item(out, 0, &mut out), S_OK);
            assert_eq!(out, device());
        }
    }
}
