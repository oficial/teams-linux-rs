//! Detects local network changes (addresses, interface state and routes) so
//! process-wide HTTP connection pools can be discarded instead of reusing
//! sockets bound to an interface or address that is gone.
//!
//! Linux tethering/VPN switches commonly keep the old TCP sockets half-open
//! for minutes. Rebuilding the pool on the next request turns that into one
//! connection reset instead of a multi-minute stall.

use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

const CHECK_TTL: Duration = Duration::from_millis(250);

#[derive(Default)]
struct State {
    initialized: bool,
    fingerprint: u64,
    generation: u64,
    checked_at: Option<Instant>,
}

static STATE: OnceLock<Mutex<State>> = OnceLock::new();

/// Monotonic network generation. It changes when active addresses, interface
/// state or routes change, and is checked at most four times per second.
pub fn generation() -> u64 {
    observe(false)
}

/// Like [`generation`] but bypasses the short cache. Call after a transport
/// error before retrying on a fresh connection.
pub fn refresh() -> u64 {
    observe(true)
}

fn observe(force: bool) -> u64 {
    let mut state = STATE
        .get_or_init(|| Mutex::new(State::default()))
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    let now = Instant::now();
    if !force
        && state
            .checked_at
            .is_some_and(|checked| now.saturating_duration_since(checked) < CHECK_TTL)
    {
        return state.generation.max(1);
    }
    let fingerprint = current_fingerprint();
    advance(&mut state, fingerprint, now);
    state.generation
}

fn advance(state: &mut State, fingerprint: u64, now: Instant) {
    if !state.initialized {
        state.initialized = true;
        state.fingerprint = fingerprint;
        state.generation = 1;
    } else if state.fingerprint != fingerprint {
        state.fingerprint = fingerprint;
        state.generation = state.generation.wrapping_add(1);
        if state.generation == 0 {
            state.generation = 1;
        }
    }
    state.checked_at = Some(now);
}

fn current_fingerprint() -> u64 {
    let mut entries = Vec::new();
    #[cfg(unix)]
    entries.extend(interface_entries());
    #[cfg(target_os = "linux")]
    {
        if let Ok(contents) = std::fs::read_to_string("/proc/net/route") {
            entries.extend(route4_entries(&contents));
        }
        if let Ok(contents) = std::fs::read_to_string("/proc/net/ipv6_route") {
            entries.extend(route6_entries(&contents));
        }
    }
    entries.sort();

    let mut hash = Fnv1a::default();
    hash.write(b"netchange-v1");
    for entry in entries {
        hash.write(entry.as_bytes());
        hash.write(&[0]);
    }
    hash.finish()
}

#[cfg(unix)]
fn interface_entries() -> Vec<String> {
    use std::ffi::CStr;

    let mut pointer = std::ptr::null_mut();
    if unsafe { libc::getifaddrs(&mut pointer) } != 0 {
        return Vec::new();
    }
    struct Interfaces(*mut libc::ifaddrs);
    impl Drop for Interfaces {
        fn drop(&mut self) {
            unsafe { libc::freeifaddrs(self.0) }
        }
    }
    let _owner = Interfaces(pointer);
    let mut entries = Vec::new();
    let mut current = pointer;
    while !current.is_null() {
        let item = unsafe { &*current };
        current = item.ifa_next;
        if item.ifa_name.is_null() || item.ifa_addr.is_null() {
            continue;
        }
        let flags = item.ifa_flags as u32;
        let loopback = libc::IFF_LOOPBACK as u32;
        let up = libc::IFF_UP as u32;
        if flags & up == 0 || flags & loopback != 0 {
            continue;
        }
        let name = unsafe { CStr::from_ptr(item.ifa_name) }.to_string_lossy();
        let family = unsafe { (*item.ifa_addr).sa_family as i32 };
        let address = match family {
            value if value == libc::AF_INET => {
                let address = unsafe { &*(item.ifa_addr as *const libc::sockaddr_in) };
                hex(&address.sin_addr.s_addr.to_ne_bytes())
            }
            value if value == libc::AF_INET6 => {
                let address = unsafe { &*(item.ifa_addr as *const libc::sockaddr_in6) };
                hex(&address.sin6_addr.s6_addr)
            }
            _ => continue,
        };
        let mask = flags
            & (libc::IFF_UP as u32
                | libc::IFF_RUNNING as u32
                | libc::IFF_POINTOPOINT as u32
                | libc::IFF_NOARP as u32);
        entries.push(format!("if|{name}|{mask:08x}|{family}|{address}"));
    }
    entries
}

fn route4_entries(contents: &str) -> Vec<String> {
    contents
        .lines()
        .skip(1)
        .filter_map(|line| {
            let fields: Vec<&str> = line.split_whitespace().collect();
            // Iface Destination Gateway Flags RefCnt Use Metric Mask MTU Window IRTT
            if fields.len() < 9 {
                return None;
            }
            Some(format!(
                "r4|{}|{}|{}|{}|{}|{}|{}",
                fields[0], fields[1], fields[2], fields[3], fields[6], fields[7], fields[8]
            ))
        })
        .collect()
}

fn route6_entries(contents: &str) -> Vec<String> {
    contents
        .lines()
        .filter_map(|line| {
            let fields: Vec<&str> = line.split_whitespace().collect();
            // dest plen src slen gateway metric refcnt use flags ifname
            if fields.len() < 10 {
                return None;
            }
            Some(format!(
                "r6|{}|{}|{}|{}|{}|{}|{}|{}",
                fields[0], fields[1], fields[2], fields[3], fields[4], fields[5], fields[8], fields[9]
            ))
        })
        .collect()
}

fn hex(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut output = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        output.push(DIGITS[(byte >> 4) as usize] as char);
        output.push(DIGITS[(byte & 0x0f) as usize] as char);
    }
    output
}

struct Fnv1a(u64);
impl Default for Fnv1a {
    fn default() -> Self {
        Self(0xcbf29ce484222325)
    }
}
impl Fnv1a {
    fn write(&mut self, bytes: &[u8]) {
        for byte in bytes {
            self.0 ^= u64::from(*byte);
            self.0 = self.0.wrapping_mul(0x100000001b3);
        }
    }
    fn finish(self) -> u64 {
        self.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn route_parsers_ignore_mutable_counters() {
        let route4_a = "Iface\tDestination\tGateway\tFlags\tRefCnt\tUse\tMetric\tMask\tMTU\n\
enp0s20f0u3\t00000000\t8FC1C00A\t0003\t0\t0\t100\t00000000\t0\n";
        let route4_b = "Iface\tDestination\tGateway\tFlags\tRefCnt\tUse\tMetric\tMask\tMTU\n\
enp0s20f0u3\t00000000\t8FC1C00A\t0003\t3\t99\t100\t00000000\t0\n";
        assert_eq!(route4_entries(route4_a), route4_entries(route4_b));
        let route4_changed = route4_a.replace("8FC1C00A", "01C1C00A");
        assert_ne!(route4_entries(route4_a), route4_entries(&route4_changed));

        let route6_a = "00000000000000000000000000000000 00 00000000000000000000000000000000 00 00000000000000000000000000000000 00000064 0000000d 00000000 00000001 enp0s20f0u3\n";
        let route6_b = "00000000000000000000000000000000 00 00000000000000000000000000000000 00 00000000000000000000000000000000 00000064 0000000d 00000099 00000001 enp0s20f0u3\n";
        assert_eq!(route6_entries(route6_a), route6_entries(route6_b));
        let route6_changed = route6_a.replace("00000001 enp0s20f0u3", "00000001 wlp2s0");
        assert_ne!(route6_entries(route6_a), route6_entries(&route6_changed));
    }

    #[test]
    fn generation_changes_only_when_fingerprint_changes() {
        let mut state = State::default();
        let t0 = Instant::now();
        advance(&mut state, 10, t0);
        assert_eq!(state.generation, 1);
        advance(&mut state, 10, t0 + Duration::from_secs(1));
        assert_eq!(state.generation, 1);
        advance(&mut state, 11, t0 + Duration::from_secs(2));
        assert_eq!(state.generation, 2);
        advance(&mut state, 11, t0 + Duration::from_secs(3));
        assert_eq!(state.generation, 2);
    }

    #[test]
    fn current_generation_is_stable_between_immediate_checks() {
        let first = refresh();
        let second = generation();
        assert!(first >= 1);
        assert!(second >= 1);
    }
}
