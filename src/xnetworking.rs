//! XNetworkingGetConnectivityHint from the host's network state.
//! TuxCity models an offline console (level None). Minecraft then never starts its
//! network stack (no WSAStartup) and its loading waits for it at 39%; Windows reports
//! the real connectivity, so a PC title sees what the Linux host has.
//! `UPP_NETWORK=none|local|internet` overrides the detected level. gdk_query.rs puts
//! `connectivity_hint` into slot 15 of the runtime's XNetworking object.
/// XNetworkingConnectivityLevelHint: None 1, LocalAccess 2, InternetAccess 3.
pub fn level() -> u32 {
    match std::env::var("UPP_NETWORK").ok().as_deref() {
        Some("none") => return 1,
        Some("local") => return 2,
        Some("internet") => return 3,
        _ => {}
    }
    let routes = std::fs::read_to_string("/proc/net/route").unwrap_or_default();
    let mut local = false;
    for line in routes.lines().skip(1) {
        let f: Vec<&str> = line.split_whitespace().collect();
        if f.len() < 2 || f[0] == "lo" {
            continue;
        }
        if f[1] == "00000000" {
            return 3; // a default route
        }
        local = true;
    }
    if local { 2 } else { 1 }
}

#[repr(C)]
pub struct ConnectivityHint {
    level: u32,
    cost: u32,
    iana_interface_type: u32,
    network_initialized: u8,
    approaching_data_limit: u8,
    over_data_limit: u8,
    roaming: u8,
}

pub unsafe extern "win64" fn connectivity_hint(_this: usize, hint: *mut ConnectivityHint) -> i32 {
    if hint.is_null() {
        return 0x8007_0057u32 as i32;
    }
    // Cost Unrestricted (1), interface type 6 (ethernet), stack initialized.
    hint.write_unaligned(ConnectivityHint {
        level: level(),
        cost: 1,
        iana_interface_type: 6,
        network_initialized: 1,
        approaching_data_limit: 0,
        over_data_limit: 0,
        roaming: 0,
    });
    0
}
