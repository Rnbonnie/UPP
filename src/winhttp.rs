//! WinHTTP without a network: every session or request fails with
//! ERROR_WINHTTP_CANNOT_CONNECT, as on a machine that cannot reach the server.
//! libHttpClient (Xbox Live, PlayFab) then reports its calls as failed and titles
//! continue offline. A real HTTPS client is future work.
const ERROR_WINHTTP_CANNOT_CONNECT: u32 = 12029;

fn fail() {
    tux_abi::set_last_error(ERROR_WINHTTP_CANNOT_CONNECT);
}

extern "win64" fn null_handle() -> usize {
    fail();
    0
}
extern "win64" fn false_bool() -> i32 {
    fail();
    0
}
/// WinHttpCloseHandle: nothing was opened.
extern "win64" fn close_handle(_handle: usize) -> i32 { 1 }
/// WinHttpSetStatusCallback: no previous callback.
extern "win64" fn set_status_callback(_handle: usize, _callback: usize, _flags: u32, _reserved: usize) -> usize { 0 }

pub fn lookup(dll: &str, name: &str) -> Option<usize> {
    if tux_kernel::registry::normalize_dll_name(dll) != "winhttp.dll" {
        return None;
    }
    let f: *const () = match name {
        "WinHttpOpen" | "WinHttpConnect" | "WinHttpOpenRequest" | "WinHttpWebSocketCompleteUpgrade" => null_handle as _,
        "WinHttpCloseHandle" => close_handle as _,
        "WinHttpSetStatusCallback" => set_status_callback as _,
        "WinHttpSendRequest" | "WinHttpReceiveResponse" | "WinHttpReadData" | "WinHttpWriteData"
        | "WinHttpQueryDataAvailable" | "WinHttpQueryHeaders" | "WinHttpAddRequestHeaders"
        | "WinHttpSetOption" | "WinHttpQueryOption" | "WinHttpSetTimeouts" | "WinHttpCrackUrl"
        | "WinHttpGetIEProxyConfigForCurrentUser" | "WinHttpGetProxyForUrl" => false_bool as _,
        _ => return None,
    };
    Some(f as usize)
}
