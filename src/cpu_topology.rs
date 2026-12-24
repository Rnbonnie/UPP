//! GetLogicalProcessorInformationEx from the Linux CPU topology in sysfs.
//! Engines size job systems from cores, SMT siblings and caches. All CPUs form one
//! processor group and one NUMA node, as on desktop Windows with up to 64 CPUs.
use std::fs;

const CORE: u32 = 0;
const NUMA: u32 = 1;
const CACHE: u32 = 2;
const PACKAGE: u32 = 3;
const GROUP: u32 = 4;
const ALL: u32 = 0xffff;

fn read(path: String) -> Option<String> { fs::read_to_string(path).ok().map(|s| s.trim().to_string()) }

/// "0-3,8" -> bitmask of those CPUs.
fn cpu_list(list: &str) -> u64 {
    let mut mask = 0u64;
    for part in list.split(',').filter(|p| !p.is_empty()) {
        let (a, b) = part.split_once('-').unwrap_or((part, part));
        if let (Ok(a), Ok(b)) = (a.parse::<u32>(), b.parse::<u32>()) {
            for cpu in a..=b.min(63) {
                mask |= 1 << cpu;
            }
        }
    }
    mask
}

#[derive(Debug, PartialEq)]
pub struct Topology {
    online: u64,
    cores: Vec<u64>,
    packages: Vec<u64>,
    /// (level, PROCESSOR_CACHE_TYPE, size, line, ways, mask)
    caches: Vec<(u8, u32, u32, u16, u8, u64)>,
}

pub fn topology() -> Topology {
    let online = read("/sys/devices/system/cpu/online".into()).map_or(1, |l| cpu_list(&l));
    let (mut cores, mut packages, mut caches) = (Vec::new(), Vec::<(i64, u64)>::new(), Vec::new());
    for cpu in (0..64).filter(|c| online & (1 << c) != 0) {
        let base = format!("/sys/devices/system/cpu/cpu{cpu}");
        let siblings = read(format!("{base}/topology/thread_siblings_list")).map_or(1 << cpu, |l| cpu_list(&l)) & online;
        if !cores.contains(&siblings) {
            cores.push(siblings);
        }
        let package: i64 = read(format!("{base}/topology/physical_package_id")).and_then(|s| s.parse().ok()).unwrap_or(0);
        match packages.iter_mut().find(|p| p.0 == package) {
            Some(p) => p.1 |= 1 << cpu,
            None => packages.push((package, 1 << cpu)),
        }
        for index in 0.. {
            let dir = format!("{base}/cache/index{index}");
            let Some(level) = read(format!("{dir}/level")).and_then(|s| s.parse::<u8>().ok()) else { break };
            // PROCESSOR_CACHE_TYPE: CacheUnified 0, CacheInstruction 1, CacheData 2
            let kind = match read(format!("{dir}/type")).as_deref() {
                Some("Instruction") => 1,
                Some("Data") => 2,
                _ => 0,
            };
            let size = read(format!("{dir}/size")).and_then(|s| s.trim_end_matches('K').parse::<u32>().ok()).unwrap_or(0) * 1024;
            let line = read(format!("{dir}/coherency_line_size")).and_then(|s| s.parse().ok()).unwrap_or(64);
            let ways = read(format!("{dir}/ways_of_associativity")).and_then(|s| s.parse().ok()).unwrap_or(8);
            let mask = read(format!("{dir}/shared_cpu_list")).map_or(1 << cpu, |l| cpu_list(&l)) & online;
            let entry = (level, kind, size, line, ways, mask);
            if !caches.contains(&entry) {
                caches.push(entry);
            }
        }
    }
    Topology { online, cores, packages: packages.into_iter().map(|p| p.1).collect(), caches }
}

fn affinity(out: &mut Vec<u8>, mask: u64) {
    out.extend_from_slice(&mask.to_le_bytes()); // KAFFINITY
    out.extend_from_slice(&[0u8; 8]); // Group 0, reserved
}
fn record(out: &mut Vec<u8>, relation: u32, body: Vec<u8>) {
    out.extend_from_slice(&relation.to_le_bytes());
    out.extend_from_slice(&(8 + body.len() as u32).to_le_bytes());
    out.extend(body);
}

/// SYSTEM_LOGICAL_PROCESSOR_INFORMATION_EX records for `relation`.
pub fn records(t: &Topology, relation: u32) -> Vec<u8> {
    let mut out = Vec::new();
    let want = |r: u32| relation == ALL || relation == r;
    if want(CORE) {
        for &mask in &t.cores {
            let mut b = vec![u8::from(mask.count_ones() > 1), 0]; // LTP_PC_SMT, EfficiencyClass
            b.extend_from_slice(&[0; 20]);
            b.extend_from_slice(&1u16.to_le_bytes()); // GroupCount
            affinity(&mut b, mask);
            record(&mut out, CORE, b);
        }
    }
    if want(NUMA) {
        let mut b = 0u32.to_le_bytes().to_vec(); // NodeNumber
        b.extend_from_slice(&[0; 18]);
        b.extend_from_slice(&1u16.to_le_bytes());
        affinity(&mut b, t.online);
        record(&mut out, NUMA, b);
    }
    if want(CACHE) {
        for &(level, kind, size, line, ways, mask) in &t.caches {
            let mut b = vec![level, ways];
            b.extend_from_slice(&line.to_le_bytes());
            b.extend_from_slice(&size.to_le_bytes());
            b.extend_from_slice(&kind.to_le_bytes());
            b.extend_from_slice(&[0; 18]);
            b.extend_from_slice(&1u16.to_le_bytes());
            affinity(&mut b, mask);
            record(&mut out, CACHE, b);
        }
    }
    if want(PACKAGE) {
        for &mask in &t.packages {
            let mut b = vec![0u8, 0];
            b.extend_from_slice(&[0; 20]);
            b.extend_from_slice(&1u16.to_le_bytes());
            affinity(&mut b, mask);
            record(&mut out, PACKAGE, b);
        }
    }
    if want(GROUP) {
        let count = t.online.count_ones() as u8;
        let mut b = 1u16.to_le_bytes().to_vec(); // MaximumGroupCount
        b.extend_from_slice(&1u16.to_le_bytes()); // ActiveGroupCount
        b.extend_from_slice(&[0; 20]);
        b.extend_from_slice(&[count, count]);
        b.extend_from_slice(&[0; 38]);
        b.extend_from_slice(&t.online.to_le_bytes());
        record(&mut out, GROUP, b);
    }
    out
}

unsafe extern "win64" fn get_info_ex(relation: u32, buffer: *mut u8, length: *mut u32) -> i32 {
    if length.is_null() || !matches!(relation, CORE | NUMA | CACHE | PACKAGE | GROUP | ALL) {
        tux_abi::set_last_error(87);
        return 0;
    }
    let data = records(&topology(), relation);
    let cap = *length as usize;
    *length = data.len() as u32;
    if buffer.is_null() || cap < data.len() {
        tux_abi::set_last_error(122); // ERROR_INSUFFICIENT_BUFFER
        return 0;
    }
    std::ptr::copy_nonoverlapping(data.as_ptr(), buffer, data.len());
    1
}

pub fn lookup(dll: &str, name: &str) -> Option<usize> {
    let dll = tux_kernel::registry::normalize_dll_name(dll);
    let kernel = matches!(dll.as_str(), "kernel32.dll" | "kernelbase.dll") || dll.starts_with("api-ms-win-core-sysinfo-");
    (kernel && name == "GetLogicalProcessorInformationEx").then_some(get_info_ex as *const () as usize)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn records_have_windows_sizes() {
        let t = Topology { online: 0b1111, cores: vec![0b0011, 0b1100], packages: vec![0b1111],
                           caches: vec![(1, 2, 32768, 64, 8, 0b0011), (3, 0, 32 << 20, 64, 16, 0b1111)] };
        let all = records(&t, ALL);
        // Sizes from the Windows SDK: core 48, NUMA 48, cache 56, package 48, group 80.
        assert_eq!(all.len(), 2 * 48 + 48 + 2 * 56 + 48 + 80);
        let cores = records(&t, CORE);
        assert_eq!(u32::from_le_bytes(cores[4..8].try_into().unwrap()), 48);
        assert_eq!(cores[8], 1); // LTP_PC_SMT
        assert_eq!(u64::from_le_bytes(cores[32..40].try_into().unwrap()), 0b0011);
        let cache = records(&t, CACHE);
        assert_eq!((cache[8], cache[9]), (1, 8));
        assert_eq!(u32::from_le_bytes(cache[12..16].try_into().unwrap()), 32768);
        assert_eq!(u32::from_le_bytes(cache[16..20].try_into().unwrap()), 2); // CacheData
        assert_eq!(cpu_list("0-2,5"), 0b100111);
        let real = topology();
        assert!(real.online != 0 && !real.cores.is_empty());
    }
}
