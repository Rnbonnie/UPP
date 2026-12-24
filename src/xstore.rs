//! XStore for PC titles, offline. The PC interface has 84 vtable slots; TuxCity's
//! console object has 48, and Minecraft's XStoreRegisterGameLicenseChanged (slot 66)
//! read past its end. The game counts as owned with a full license: UPP runs packages
//! exported from the user's own Windows installation, and nothing can be verified
//! offline. Product queries return no products; purchase and download UI fail.
//! Slots and structures follow XStore.h and the wrappers in xgameruntime.lib.
use std::{collections::HashMap, sync::Mutex};

use game_runtime::xasync;

const S_OK: i32 = 0;
const E_INVALIDARG: i32 = 0x8007_0057_u32 as i32;
const E_NOTIMPL: i32 = 0x8000_4001_u32 as i32;
const E_NOT_SUFFICIENT_BUFFER: i32 = 0x8007_007a_u32 as i32;

/// Strings produced by *Async calls, read back with *ResultSize/*Result.
static STRINGS: Mutex<Option<HashMap<usize, Vec<u8>>>> = Mutex::new(None);

fn store_id() -> String {
    let config = std::fs::read_dir(".").into_iter().flatten().flatten()
        .find(|e| e.file_name().to_string_lossy().eq_ignore_ascii_case("MicrosoftGame.config"))
        .and_then(|e| std::fs::read_to_string(e.path()).ok())
        .unwrap_or_default();
    config.split("<StoreId>").nth(1).and_then(|s| s.split('<').next())
        .map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
        .unwrap_or_else(|| "0000000000000".into())
}

/// XStoreGameLicense (104 bytes): skuStoreId[18], isActive, isTrialOwnedByThisUser,
/// isDiscLicense, isTrial, trialTimeRemainingInSeconds, trialUniqueId[64], expirationDate.
pub fn game_license() -> [u8; 104] {
    let mut l = [0u8; 104];
    let sku = format!("{}/0010", store_id());
    let n = sku.len().min(17);
    l[..n].copy_from_slice(&sku.as_bytes()[..n]);
    l[18] = 1; // isActive
    l
}

extern "win64" fn create_context(_: usize, _user: usize, out: *mut usize) -> i32 {
    if out.is_null() {
        return E_INVALIDARG;
    }
    unsafe { *out = Box::into_raw(Box::new(0x5354_4f52u64)) as usize };
    S_OK
}
extern "win64" fn close_context(_: usize, handle: usize) {
    if handle != 0 {
        unsafe { drop(Box::from_raw(handle as *mut u64)) };
    }
}

/// Completes `block` with `hr` and the given bytes.
fn complete(block: usize, hr: i32, bytes: Vec<u8>) -> i32 {
    if block == 0 {
        return E_INVALIDARG;
    }
    xasync::host_begin(block, hr, bytes)
}
fn result_into(block: usize, out: *mut u8, len: usize) -> i32 {
    if out.is_null() {
        return E_INVALIDARG;
    }
    xasync::host_get_result(block, unsafe { std::slice::from_raw_parts_mut(out, len) })
}

// Products: queries hold no products.
fn new_query() -> Vec<u8> {
    (Box::into_raw(Box::new(0u64)) as usize).to_le_bytes().to_vec()
}
extern "win64" fn products_async_4(_: usize, _ctx: usize, _kind: u32, _max: u32, block: usize) -> i32 {
    complete(block, S_OK, new_query())
}
extern "win64" fn products_async_2(_: usize, _ctx: usize, block: usize) -> i32 {
    complete(block, S_OK, new_query())
}
extern "win64" fn products_async_3(_: usize, _ctx: usize, _id: usize, block: usize) -> i32 {
    complete(block, S_OK, new_query())
}
unsafe extern "win64" fn query_products_async(_: usize, _ctx: usize, _kind: u32, _ids: usize, _n: usize,
                                              _filters: usize, _nf: usize, block: usize) -> i32 {
    complete(block, S_OK, new_query())
}
extern "win64" fn products_result(_: usize, block: usize, out: *mut usize) -> i32 {
    result_into(block, out.cast(), 8)
}
extern "win64" fn enumerate_products(_: usize, query: usize, _ctx: usize, _cb: usize) -> i32 {
    if query == 0 { E_INVALIDARG } else { S_OK }
}
extern "win64" fn has_more_pages(_: usize, _query: usize) -> u8 { 0 }
extern "win64" fn close_query(_: usize, query: usize) {
    if query != 0 {
        unsafe { drop(Box::from_raw(query as *mut u64)) };
    }
}

// Licenses.
extern "win64" fn game_license_async(_: usize, _ctx: usize, block: usize) -> i32 {
    complete(block, S_OK, game_license().to_vec())
}
extern "win64" fn game_license_result(_: usize, block: usize, out: *mut u8) -> i32 {
    result_into(block, out, 104)
}
extern "win64" fn addon_licenses_async(_: usize, _ctx: usize, block: usize) -> i32 {
    complete(block, S_OK, 0u32.to_le_bytes().to_vec())
}
extern "win64" fn addon_count(_: usize, block: usize, count: *mut u32) -> i32 {
    result_into(block, count.cast(), 4)
}
extern "win64" fn addon_result(_: usize, _block: usize, _count: u32, _out: usize) -> i32 { S_OK }
extern "win64" fn is_license_valid(_: usize, _license: usize) -> u8 { 1 }

// String results: license token, collections id, purchase id. Offline they are empty.
fn string_async(block: usize, value: &str) -> i32 {
    STRINGS.lock().unwrap().get_or_insert_with(HashMap::new)
        .insert(block, value.bytes().chain([0]).collect());
    complete(block, S_OK, Vec::new())
}
unsafe extern "win64" fn token_async(_: usize, _ctx: usize, _ids: usize, _n: usize, _dev: usize, block: usize) -> i32 {
    string_async(block, "")
}
extern "win64" fn id_async(_: usize, _ctx: usize, _ticket: usize, _publisher: usize, block: usize) -> i32 {
    string_async(block, "")
}
unsafe extern "win64" fn string_size(_: usize, block: usize, size: *mut usize) -> i32 {
    if size.is_null() {
        return E_INVALIDARG;
    }
    let mut status = [0u8; 0];
    let hr = xasync::host_get_result(block, &mut status);
    if hr < 0 {
        return hr;
    }
    *size = STRINGS.lock().unwrap().as_ref().and_then(|m| m.get(&block)).map_or(1, Vec::len);
    S_OK
}
unsafe extern "win64" fn string_result(_: usize, block: usize, size: usize, out: *mut u8) -> i32 {
    let value = STRINGS.lock().unwrap().as_mut().and_then(|m| m.remove(&block)).unwrap_or_else(|| vec![0]);
    if out.is_null() || size < value.len() {
        return E_NOT_SUFFICIENT_BUFFER;
    }
    std::ptr::copy_nonoverlapping(value.as_ptr(), out, value.len());
    S_OK
}

// Change notifications: licenses never change offline.
unsafe extern "win64" fn register(_: usize, _handle: usize, _queue: usize, _ctx: usize, cb: usize, token: *mut u64) -> i32 {
    if cb == 0 || token.is_null() {
        return E_INVALIDARG;
    }
    *token = 1;
    S_OK
}
extern "win64" fn unregister(_: usize, _handle: usize, _token: u64, _wait: u8) -> u8 { 1 }

/// Every other slot: an asynchronous UI or download request that cannot succeed.
extern "win64" fn unavailable(_: usize) -> i32 { E_NOTIMPL }

pub fn object() -> usize {
    static OBJECT: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
    *OBJECT.get_or_init(|| {
        let f = |p: *const ()| p as usize;
        let mut slots: Vec<(usize, usize)> = (3..84).map(|i| (i, f(unavailable as _))).collect();
        slots.extend([
            (3, f(create_context as _)), (4, f(close_context as _)),
            (5, f(products_async_4 as _)), (6, f(products_result as _)),
            (7, f(query_products_async as _)), (8, f(products_result as _)),
            (9, f(products_async_4 as _)), (10, f(products_result as _)),
            (11, f(products_async_2 as _)), (12, f(products_result as _)),
            (13, f(products_async_3 as _)), (14, f(products_result as _)),
            (15, f(enumerate_products as _)), (16, f(has_more_pages as _)), (19, f(close_query as _)),
            (22, f(is_license_valid as _)),
            (28, f(game_license_async as _)), (29, f(game_license_result as _)),
            (30, f(addon_licenses_async as _)), (31, f(addon_count as _)), (32, f(addon_result as _)),
            (37, f(id_async as _)), (38, f(string_size as _)), (39, f(string_result as _)),
            (40, f(id_async as _)), (41, f(string_size as _)), (42, f(string_result as _)),
            (43, f(token_async as _)), (44, f(string_size as _)), (45, f(string_result as _)),
            (66, f(register as _)), (67, f(unregister as _)),
            (68, f(register as _)), (69, f(unregister as _)),
        ]);
        crate::gdk_query::leak_object_sized(84, &slots)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn license_is_full_and_active() {
        let l = game_license();
        assert_eq!(l[18], 1); // isActive
        assert_eq!(l[21], 0); // not a trial
        assert!(l[..18].contains(&b'/'));
        assert_eq!(l[17], 0); // terminated
    }
}
