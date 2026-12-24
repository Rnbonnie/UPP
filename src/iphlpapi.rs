//! GetAdaptersAddresses from the host's interfaces (getifaddrs, sysfs, /proc/net/route,
//! /etc/resolv.conf). Network code enumerates adapters before it opens sockets or
//! resolves names; reporting none makes titles treat the machine as offline.
//! Structures follow the x64 IP_ADAPTER_ADDRESSES_LH family from iptypes.h.
use std::{collections::BTreeMap, ffi::CStr, net::IpAddr};

const ERROR_BUFFER_OVERFLOW: u32 = 111;
const ERROR_INVALID_PARAMETER: u32 = 87;
const ERROR_NO_DATA: u32 = 232;
const WIN_AF_INET6: u16 = 23;

const GAA_FLAG_SKIP_UNICAST: u32 = 0x1;
const GAA_FLAG_SKIP_DNS_SERVER: u32 = 0x8;
const GAA_FLAG_INCLUDE_PREFIX: u32 = 0x10;
const GAA_FLAG_SKIP_FRIENDLY_NAME: u32 = 0x20;
const GAA_FLAG_INCLUDE_GATEWAYS: u32 = 0x80;

const ADAPTER_SIZE: usize = 448;
const UNICAST_SIZE: usize = 64;
/// Gateway and DNS server entries: Length, Reserved, Next, SOCKET_ADDRESS.
const ADDRESS_ENTRY_SIZE: usize = 32;
const PREFIX_SIZE: usize = 40;

#[derive(Debug, Default, Clone)]
pub struct Adapter {
    pub name: String,
    pub index: u32,
    pub mac: Vec<u8>,
    pub up: bool,
    pub loopback: bool,
    pub wireless: bool,
    pub mtu: u32,
    pub speed: u64,
    /// (address, prefix length)
    pub addrs: Vec<(IpAddr, u8)>,
    pub gateways: Vec<IpAddr>,
    pub dns: Vec<IpAddr>,
}

fn sysfs(name: &str, file: &str) -> Option<String> {
    std::fs::read_to_string(format!("/sys/class/net/{name}/{file}")).ok().map(|s| s.trim().to_string())
}

fn default_gateways() -> BTreeMap<String, Vec<IpAddr>> {
    let mut map: BTreeMap<String, Vec<IpAddr>> = BTreeMap::new();
    for line in std::fs::read_to_string("/proc/net/route").unwrap_or_default().lines().skip(1) {
        let f: Vec<&str> = line.split_whitespace().collect();
        if f.len() > 2 && f[1] == "00000000" {
            if let Ok(gw) = u32::from_str_radix(f[2], 16) {
                // /proc/net/route prints the address in host (little-endian) order.
                map.entry(f[0].to_string()).or_default().push(IpAddr::from(gw.to_le_bytes()));
            }
        }
    }
    map
}

fn dns_servers() -> Vec<IpAddr> {
    std::fs::read_to_string("/etc/resolv.conf").unwrap_or_default().lines()
        .filter_map(|l| l.trim().strip_prefix("nameserver"))
        .filter_map(|a| a.trim().split('%').next()?.parse().ok())
        .collect()
}

pub fn host_adapters() -> Vec<Adapter> {
    let mut by_name: BTreeMap<String, Adapter> = BTreeMap::new();
    unsafe {
        let mut list: *mut libc::ifaddrs = std::ptr::null_mut();
        if libc::getifaddrs(&mut list) != 0 {
            return Vec::new();
        }
        let mut p = list;
        while !p.is_null() {
            let ifa = &*p;
            p = ifa.ifa_next;
            let name = CStr::from_ptr(ifa.ifa_name).to_string_lossy().into_owned();
            let a = by_name.entry(name.clone()).or_insert_with(|| Adapter {
                index: libc::if_nametoindex(ifa.ifa_name),
                name: name.clone(),
                ..Default::default()
            });
            a.up = ifa.ifa_flags & libc::IFF_RUNNING as u32 != 0;
            a.loopback = ifa.ifa_flags & libc::IFF_LOOPBACK as u32 != 0;
            if ifa.ifa_addr.is_null() {
                continue;
            }
            match (*ifa.ifa_addr).sa_family as i32 {
                libc::AF_INET => {
                    let addr = (*(ifa.ifa_addr as *const libc::sockaddr_in)).sin_addr.s_addr;
                    let mask = if ifa.ifa_netmask.is_null() { 0 }
                               else { (*(ifa.ifa_netmask as *const libc::sockaddr_in)).sin_addr.s_addr };
                    a.addrs.push((IpAddr::from(u32::from_be(addr).to_be_bytes()), mask.count_ones() as u8));
                }
                libc::AF_INET6 => {
                    let addr = (*(ifa.ifa_addr as *const libc::sockaddr_in6)).sin6_addr.s6_addr;
                    let mask = if ifa.ifa_netmask.is_null() { [0; 16] }
                               else { (*(ifa.ifa_netmask as *const libc::sockaddr_in6)).sin6_addr.s6_addr };
                    a.addrs.push((IpAddr::from(addr), mask.iter().map(|b| b.count_ones()).sum::<u32>() as u8));
                }
                libc::AF_PACKET => {
                    let ll = &*(ifa.ifa_addr as *const libc::sockaddr_ll);
                    a.mac = ll.sll_addr[..(ll.sll_halen as usize).min(8)].to_vec();
                }
                _ => {}
            }
        }
        libc::freeifaddrs(list);
    }
    let gateways = default_gateways();
    let dns = dns_servers();
    by_name.into_values().map(|mut a| {
        a.mtu = sysfs(&a.name, "mtu").and_then(|s| s.parse().ok()).unwrap_or(1500);
        a.speed = sysfs(&a.name, "speed").and_then(|s| s.parse::<i64>().ok()).filter(|&s| s > 0)
            .map_or(1_000_000_000, |mbps| mbps as u64 * 1_000_000);
        a.wireless = std::path::Path::new(&format!("/sys/class/net/{}/wireless", a.name)).exists();
        a.gateways = gateways.get(&a.name).cloned().unwrap_or_default();
        if !a.loopback {
            a.dns = dns.iter().filter(|d| !d.is_loopback()).cloned().collect();
            // A local stub resolver (systemd-resolved, dnsmasq) still answers.
            if a.dns.is_empty() { a.dns = dns.clone(); }
        }
        a
    }).collect()
}

/// Buffer under construction: pointers are stored as offsets and fixed up on copy.
struct Builder {
    buf: Vec<u8>,
    fixups: Vec<usize>,
}

impl Builder {
    fn alloc(&mut self, size: usize) -> usize {
        while self.buf.len() % 8 != 0 { self.buf.push(0); }
        let at = self.buf.len();
        self.buf.resize(at + size, 0);
        at
    }
    fn u32(&mut self, at: usize, v: u32) { self.buf[at..at + 4].copy_from_slice(&v.to_le_bytes()); }
    fn u64(&mut self, at: usize, v: u64) { self.buf[at..at + 8].copy_from_slice(&v.to_le_bytes()); }
    fn ptr(&mut self, at: usize, target: usize) {
        self.u64(at, target as u64);
        self.fixups.push(at);
    }
    fn bytes(&mut self, data: &[u8]) -> usize {
        let at = self.alloc(data.len());
        self.buf[at..at + data.len()].copy_from_slice(data);
        at
    }
    fn wide(&mut self, s: &str) -> usize {
        let w: Vec<u8> = s.encode_utf16().chain([0]).flat_map(u16::to_le_bytes).collect();
        self.bytes(&w)
    }
    /// Windows SOCKADDR_IN / SOCKADDR_IN6; returns (offset, length).
    fn sockaddr(&mut self, ip: &IpAddr) -> (usize, u32) {
        let mut b = Vec::new();
        match ip {
            IpAddr::V4(v4) => {
                b.extend_from_slice(&2u16.to_le_bytes());
                b.extend_from_slice(&[0, 0]);
                b.extend_from_slice(&v4.octets());
                b.extend_from_slice(&[0; 8]);
            }
            IpAddr::V6(v6) => {
                b.extend_from_slice(&WIN_AF_INET6.to_le_bytes());
                b.extend_from_slice(&[0; 6]); // port, flowinfo
                b.extend_from_slice(&v6.octets());
                b.extend_from_slice(&[0; 4]); // scope id
            }
        }
        (self.bytes(&b), b.len() as u32)
    }
    /// SOCKET_ADDRESS { LPSOCKADDR lpSockaddr; INT iSockaddrLength; }
    fn socket_address(&mut self, at: usize, ip: &IpAddr) {
        let (sa, len) = self.sockaddr(ip);
        self.ptr(at, sa);
        self.u32(at + 8, len);
    }
    /// Points `field` at the first entry and links each entry's Next (offset 8).
    fn chain(&mut self, field: usize, entries: &[usize]) {
        if let Some(&first) = entries.first() {
            self.ptr(field, first);
        }
        for pair in entries.windows(2) {
            self.ptr(pair[0] + 8, pair[1]);
        }
    }
}

fn family_matches(family: u32, ip: &IpAddr) -> bool {
    match family {
        2 => ip.is_ipv4(),
        23 => ip.is_ipv6(),
        _ => true,
    }
}

/// Serializes `adapters` as a chain of IP_ADAPTER_ADDRESSES_LH with offsets from 0;
/// returns the bytes and the offsets that hold pointers.
pub fn serialize(adapters: &[Adapter], family: u32, flags: u32) -> (Vec<u8>, Vec<usize>) {
    let mut b = Builder { buf: Vec::new(), fixups: Vec::new() };
    let heads: Vec<usize> = adapters.iter().map(|_| b.alloc(ADAPTER_SIZE)).collect();
    for (a, &at) in adapters.iter().zip(&heads) {
        let if_type: u32 = if a.loopback { 24 } else if a.wireless { 71 } else { 6 };
        b.u32(at, ADAPTER_SIZE as u32);
        b.u32(at + 4, a.index);
        // AdapterName: a stable GUID string, as Windows names adapters.
        let guid = format!("{{{:08X}-0000-4000-8000-{:012X}}}", a.index,
                           a.name.bytes().fold(0u64, |h, c| (h ^ c as u64).wrapping_mul(0x100000001b3)) & 0xffff_ffff_ffff);
        let name = b.bytes(format!("{guid}\0").as_bytes());
        b.ptr(at + 16, name);
        let addrs: Vec<&(IpAddr, u8)> = a.addrs.iter().filter(|(ip, _)| family_matches(family, ip)).collect();
        if flags & GAA_FLAG_SKIP_UNICAST == 0 {
            let mut list = Vec::new();
            for (ip, prefix) in &addrs {
                let u = b.alloc(UNICAST_SIZE);
                b.u32(u, UNICAST_SIZE as u32);
                b.socket_address(u + 16, ip);
                let manual = ip.is_loopback() || matches!(ip, IpAddr::V6(v6) if v6.segments()[0] & 0xffc0 == 0xfe80);
                b.u32(u + 32, if manual { 1 } else { 3 }); // PrefixOrigin: WellKnown / Dhcp
                b.u32(u + 36, if manual { 2 } else { 3 }); // SuffixOrigin: WellKnown / Dhcp
                b.u32(u + 40, 4); // IpDadStatePreferred
                for off in [44, 48, 52] { b.u32(u + off, u32::MAX); }
                b.buf[u + 56] = *prefix;
                list.push(u);
            }
            b.chain(at + 24, &list);
        }
        if flags & GAA_FLAG_SKIP_DNS_SERVER == 0 {
            let mut list = Vec::new();
            for ip in a.dns.iter().filter(|ip| family_matches(family, ip)) {
                let d = b.alloc(ADDRESS_ENTRY_SIZE);
                b.u32(d, ADDRESS_ENTRY_SIZE as u32);
                b.socket_address(d + 16, ip);
                list.push(d);
            }
            b.chain(at + 48, &list);
        }
        let empty = b.wide("");
        b.ptr(at + 56, empty); // DnsSuffix
        let desc = b.wide(&a.name);
        b.ptr(at + 64, desc);
        let friendly = if flags & GAA_FLAG_SKIP_FRIENDLY_NAME == 0 { b.wide(&a.name) } else { empty };
        b.ptr(at + 72, friendly);
        let mac_len = a.mac.len().min(8);
        b.buf[at + 80..at + 80 + mac_len].copy_from_slice(&a.mac[..mac_len]);
        b.u32(at + 88, mac_len as u32);
        let v4 = a.addrs.iter().any(|(ip, _)| ip.is_ipv4());
        let v6 = a.addrs.iter().any(|(ip, _)| ip.is_ipv6());
        // DdnsEnabled, Dhcpv4Enabled, Ipv4Enabled, Ipv6Enabled
        let adapter_flags = (if a.loopback { 0 } else { 0x1 | 0x4 }) | (if v4 { 0x80 } else { 0 }) | (if v6 { 0x100 } else { 0 });
        b.u32(at + 92, adapter_flags);
        b.u32(at + 96, a.mtu);
        b.u32(at + 100, if_type);
        b.u32(at + 104, if a.up || a.loopback { 1 } else { 2 }); // IfOperStatusUp / Down
        b.u32(at + 108, if v6 { a.index } else { 0 });
        for z in 0..16 { b.u32(at + 112 + z * 4, a.index); }
        if flags & GAA_FLAG_INCLUDE_PREFIX != 0 {
            let mut list = Vec::new();
            for (ip, prefix) in &addrs {
                let network = match ip {
                    IpAddr::V4(v4) => {
                        let mask = if *prefix == 0 { 0 } else { u32::MAX << (32 - *prefix as u32) };
                        IpAddr::from((u32::from(*v4) & mask).to_be_bytes())
                    }
                    IpAddr::V6(v6) => {
                        let mask = if *prefix == 0 { 0 } else { u128::MAX << (128 - *prefix as u32) };
                        IpAddr::from((u128::from(*v6) & mask).to_be_bytes())
                    }
                };
                let p = b.alloc(PREFIX_SIZE);
                b.u32(p, PREFIX_SIZE as u32);
                b.socket_address(p + 16, &network);
                b.u32(p + 32, *prefix as u32);
                list.push(p);
            }
            b.chain(at + 176, &list);
        }
        b.u64(at + 184, a.speed);
        b.u64(at + 192, a.speed);
        if flags & GAA_FLAG_INCLUDE_GATEWAYS != 0 {
            let mut list = Vec::new();
            for ip in a.gateways.iter().filter(|ip| family_matches(family, ip)) {
                let g = b.alloc(ADDRESS_ENTRY_SIZE);
                b.u32(g, ADDRESS_ENTRY_SIZE as u32);
                b.socket_address(g + 16, ip);
                list.push(g);
            }
            b.chain(at + 208, &list);
        }
        let metric = if a.loopback { 75 } else { 25 };
        b.u32(at + 216, metric);
        b.u32(at + 220, metric);
        b.u64(at + 224, ((if_type as u64) << 48) | ((a.index as u64 & 0xff_ffff) << 24)); // NET_LUID
        b.u32(at + 248, 1); // CompartmentId
        b.u32(at + 272, 1); // NET_IF_CONNECTION_DEDICATED
    }
    for pair in heads.windows(2) {
        b.ptr(pair[0] + 8, pair[1]);
    }
    (b.buf, b.fixups)
}

unsafe extern "win64" fn get_adapters_addresses(family: u32, flags: u32, _reserved: usize, out: *mut u8, size: *mut u32) -> u32 {
    if size.is_null() || !matches!(family, 0 | 2 | 23) {
        return ERROR_INVALID_PARAMETER;
    }
    let adapters: Vec<Adapter> = host_adapters().into_iter()
        .filter(|a| family == 0 || a.addrs.iter().any(|(ip, _)| family_matches(family, ip)))
        .collect();
    if std::env::var_os("UPP_TRACE_WS2").is_some() {
        eprintln!("[upp-ws2] GetAdaptersAddresses(family={family}, flags={flags:#x}) -> {} adapters", adapters.len());
    }
    if adapters.is_empty() {
        return ERROR_NO_DATA;
    }
    let (mut data, fixups) = serialize(&adapters, family, flags);
    let cap = *size as usize;
    *size = data.len() as u32;
    if out.is_null() || cap < data.len() {
        return ERROR_BUFFER_OVERFLOW;
    }
    let base = out as u64;
    for at in fixups {
        let off = u64::from_le_bytes(data[at..at + 8].try_into().unwrap());
        data[at..at + 8].copy_from_slice(&(base + off).to_le_bytes());
    }
    std::ptr::copy_nonoverlapping(data.as_ptr(), out, data.len());
    0
}

pub fn lookup(dll: &str, name: &str) -> Option<usize> {
    (tux_kernel::registry::normalize_dll_name(dll) == "iphlpapi.dll" && name == "GetAdaptersAddresses")
        .then_some(get_adapters_addresses as *const () as usize)
}

#[cfg(test)]
mod tests {
    use super::*;

    unsafe fn rd32(p: *const u8, off: usize) -> u32 { (p.add(off) as *const u32).read_unaligned() }
    unsafe fn rdp(p: *const u8, off: usize) -> *const u8 { (p.add(off) as *const usize).read_unaligned() as *const u8 }

    #[test]
    fn layout_follows_iptypes() {
        let eth = Adapter {
            name: "eth0".into(), index: 2, mac: vec![1, 2, 3, 4, 5, 6], up: true, mtu: 1500, speed: 1_000_000_000,
            addrs: vec![("192.168.1.5".parse().unwrap(), 24), ("fe80::1".parse().unwrap(), 64)],
            gateways: vec!["192.168.1.1".parse().unwrap()], dns: vec!["1.1.1.1".parse().unwrap()],
            ..Default::default()
        };
        let lo = Adapter { name: "lo".into(), index: 1, loopback: true, up: true, mtu: 65536,
                           addrs: vec![("127.0.0.1".parse().unwrap(), 8)], ..Default::default() };
        let (mut data, fixups) = serialize(&[eth, lo], 0, GAA_FLAG_INCLUDE_PREFIX | GAA_FLAG_INCLUDE_GATEWAYS);
        let base = data.as_ptr() as u64;
        for at in fixups {
            let off = u64::from_le_bytes(data[at..at + 8].try_into().unwrap());
            data[at..at + 8].copy_from_slice(&(base + off).to_le_bytes());
        }
        unsafe {
            let a = data.as_ptr();
            assert_eq!(rd32(a, 0), 448);
            assert_eq!(rd32(a, 4), 2);
            assert_eq!(rd32(a, 100), 6); // IF_TYPE_ETHERNET_CSMACD
            assert_eq!(rd32(a, 104), 1); // up
            assert_eq!(&data[80..86], &[1, 2, 3, 4, 5, 6]);
            assert_eq!(CStr::from_ptr(rdp(a, 16).cast()).to_str().unwrap().len(), 38);
            // First unicast: 192.168.1.5/24 as SOCKADDR_IN.
            let u = rdp(a, 24);
            assert_eq!(rd32(u, 0), 64);
            let sa = rdp(u, 16);
            assert_eq!(rd32(u, 24), 16);
            assert_eq!(std::slice::from_raw_parts(sa, 8), &[2, 0, 0, 0, 192, 168, 1, 5]);
            assert_eq!(*u.add(56), 24);
            // Second unicast is IPv6 with AF_INET6 = 23.
            let u2 = rdp(u, 8);
            assert_eq!(rd32(u2, 24), 28);
            assert_eq!(*rdp(u2, 16), 23);
            assert!(rdp(u2, 8).is_null());
            // Gateway and DNS server.
            assert_eq!(std::slice::from_raw_parts(rdp(rdp(a, 208), 16).add(4), 4), &[192, 168, 1, 1]);
            assert_eq!(std::slice::from_raw_parts(rdp(rdp(a, 48), 16).add(4), 4), &[1, 1, 1, 1]);
            // Prefix 192.168.1.0/24.
            let p = rdp(a, 176);
            assert_eq!(std::slice::from_raw_parts(rdp(p, 16).add(4), 4), &[192, 168, 1, 0]);
            assert_eq!(rd32(p, 32), 24);
            // Friendly name and the loopback adapter next.
            assert_eq!(*(rdp(a, 72) as *const u16), b'e' as u16);
            let lo = rdp(a, 8);
            assert_eq!(rd32(lo, 100), 24);
            assert!(rdp(lo, 8).is_null());
        }
        assert!(!host_adapters().is_empty());
    }
}
