//! Which local IPv4 interface the LAN page is allowed to use.
//!
//! The page must never listen on `0.0.0.0` (every interface at once, including
//! loopback and VPN tunnels) and never on IPv6: it is a single-LAN convenience,
//! so it binds exactly the address of the interface that reaches the local
//! network, and keeps that interface's prefix length for the same-subnet check
//! applied to every incoming connection.

use std::net::{Ipv4Addr, UdpSocket};

/// The IPv4 address the page listens on, plus its on-link prefix.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LanInterface {
    pub ip: Ipv4Addr,
    pub prefix_len: u8,
}

impl LanInterface {
    /// `192.168.1.0/24`, for logs and error messages.
    pub fn subnet_label(&self) -> String {
        let mask = prefix_mask(self.prefix_len);
        let base = Ipv4Addr::from(u32::from(self.ip) & mask);
        format!("{base}/{}", self.prefix_len.clamp(1, 32))
    }
}

/// Bit mask of `prefix_len` leading ones (0..=32).
fn prefix_mask(prefix_len: u8) -> u32 {
    let prefix_len = prefix_len.min(32);
    if prefix_len == 0 {
        0
    } else {
        u32::MAX << (32 - prefix_len)
    }
}

/// Whether `peer` shares the subnet `base/prefix_len`.
///
/// This is the only thing standing between "a device on this Wi-Fi" and "any
/// device whose packets reach this port", so both sides are masked and compared
/// as integers; a mismatched prefix simply never matches.
///
/// A `/0` prefix would mask both sides to zero and make every peer match, so it
/// is rejected outright — even if a hand-built [`LanInterface`] or a corrupt
/// adapter mask ever produced one, the boundary stays closed.
pub fn same_subnet(peer: Ipv4Addr, base: Ipv4Addr, prefix_len: u8) -> bool {
    if prefix_len == 0 {
        return false;
    }
    let mask = prefix_mask(prefix_len);
    u32::from(peer) & mask == u32::from(base) & mask
}

/// True when `mask` is a valid contiguous IPv4 netmask (e.g. `255.255.255.0`).
///
/// Rejects the zero mask (`0.0.0.0` → a `/0` that would match the internet) and
/// non-contiguous masks (e.g. `255.255.0.255`), whose `count_ones()` would
/// silently produce a *different* contiguous prefix and misroute the subnet
/// check. A valid mask has exactly one run of leading ones, so its host-bit
/// part (`!mask`) plus one is a power of two.
// Only the Windows adapter walk calls this; the gate keeps `-D warnings` from
// reporting it as dead code on the other platforms, where only the tests use it.
#[cfg(any(windows, test))]
fn is_valid_netmask(mask: Ipv4Addr) -> bool {
    let bits = u32::from(mask);
    bits != 0 && (!bits).wrapping_add(1).is_power_of_two()
}

/// Whether `ip` may host the page at all.
///
/// Loopback (the panel itself), unspecified, multicast and public addresses are
/// rejected: the page is an in-network convenience, not a second server on the
/// internet. `100.64.0.0/10` is included because it is the shared address space
/// used by carrier NAT and some mesh VPNs, where the peers really are "local".
pub fn is_lan_ipv4(ip: Ipv4Addr) -> bool {
    !ip.is_loopback()
        && !ip.is_unspecified()
        && !ip.is_broadcast()
        && !ip.is_multicast()
        && (ip.is_private() || ip.is_link_local() || is_shared(ip))
}

/// RFC 6598 shared address space (`100.64.0.0/10`).
fn is_shared(ip: Ipv4Addr) -> bool {
    let octets = ip.octets();
    octets[0] == 100 && (64..128).contains(&octets[1])
}

/// Discovers the interface the LAN page binds to.
///
/// Prefers a real adapter with an on-link route (a gateway), because machines
/// commonly carry several private addresses — Hyper-V, Docker and VPN adapters
/// are all `172.x`/`10.x` and would otherwise be picked first. Returns `None`
/// when no usable IPv4 address exists, which is the honest answer for an
/// offline machine (the settings screen then says why it cannot be enabled).
pub fn discover() -> Option<LanInterface> {
    #[cfg(windows)]
    if let Some(found) = from_windows_adapters() {
        return Some(found);
    }
    from_route_probe()
}

/// Address of the interface that would carry outbound traffic.
///
/// A UDP `connect` only selects a route; no packet leaves the machine, so this
/// works offline and without any extra dependency. The prefix is assumed to be
/// the home/small-office standard `/24` on platforms where it cannot be read
/// portably: an assumption that only ever makes the subnet check *stricter*
/// than reality, which is the safe direction for a security boundary.
#[cfg_attr(windows, allow(dead_code))]
fn from_route_probe() -> Option<LanInterface> {
    for target in ["8.8.8.8:80", "192.168.1.1:80", "10.0.0.1:80"] {
        let Ok(socket) = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)) else {
            continue;
        };
        if socket.connect(target).is_err() {
            continue;
        }
        let Ok(local) = socket.local_addr() else {
            continue;
        };
        let std::net::IpAddr::V4(ip) = local.ip() else {
            continue;
        };
        if is_lan_ipv4(ip) {
            return Some(LanInterface { ip, prefix_len: 24 });
        }
    }
    None
}

/// IPv4 adapters with their masks, from `GetAdaptersInfo`.
///
/// `GetAdaptersAddresses` would report the prefix length directly, but its
/// struct graph (sockaddr unions, linked prefixes) is far more code to get
/// right than parsing the two dotted-quad strings this older API returns.
#[cfg(windows)]
fn from_windows_adapters() -> Option<LanInterface> {
    use windows::Win32::NetworkManagement::IpHelper::{GetAdaptersInfo, IP_ADAPTER_INFO};

    // 15 KiB is the size the API documentation suggests as a starting point.
    let mut size: u32 = 15 * 1024;
    for _ in 0..3 {
        // `Vec<usize>` keeps the buffer aligned for the structs it is cast to.
        let words = (size as usize).div_ceil(std::mem::size_of::<usize>());
        let mut buffer = vec![0usize; words];
        // SAFETY: `buffer` is a live, pointer-aligned allocation of `size`
        // bytes reported by `size`; Win32 writes at most that many bytes and
        // returns ERROR_BUFFER_OVERFLOW with the required size otherwise.
        let status = unsafe { GetAdaptersInfo(Some(buffer.as_mut_ptr().cast()), &mut size) };
        // ERROR_BUFFER_OVERFLOW: `size` now holds the required buffer length.
        if status == 111 {
            continue;
        }
        if status != 0 {
            return None;
        }
        return pick_adapter(buffer.as_ptr().cast::<IP_ADAPTER_INFO>());
    }
    None
}

/// Picks the best adapter from a `GetAdaptersInfo` chain: a LAN address that
/// also has a gateway wins, because that is the interface with a route out.
#[cfg(windows)]
fn pick_adapter(
    head: *const windows::Win32::NetworkManagement::IpHelper::IP_ADAPTER_INFO,
) -> Option<LanInterface> {
    use windows::Win32::NetworkManagement::IpHelper::IP_ADDR_STRING;

    let mut best: Option<(LanInterface, bool)> = None;
    let mut adapter = head;
    while !adapter.is_null() {
        // SAFETY: the loop condition checked `adapter` is non-null; it points
        // into the buffer owned by the caller's stack frame (or the chain's
        // Next links), which outlives this borrow.
        let current = unsafe { &*adapter };
        let gateway = c_string(&current.GatewayList.IpAddress.String);
        let routed = !gateway.is_empty() && gateway != "0.0.0.0";
        let mut node: *const IP_ADDR_STRING = std::ptr::addr_of!(current.IpAddressList);
        while !node.is_null() {
            // SAFETY: the loop condition checked `node` is non-null; it is the
            // adapter's IpAddressList node or a Next link in that same buffer.
            let entry = unsafe { &*node };
            if let (Ok(ip), Ok(mask)) = (
                c_string(&entry.IpAddress.String).parse::<Ipv4Addr>(),
                c_string(&entry.IpMask.String).parse::<Ipv4Addr>(),
            ) && is_lan_ipv4(ip)
                && is_valid_netmask(mask)
            {
                let candidate = LanInterface {
                    ip,
                    prefix_len: u32::from(mask).count_ones() as u8,
                };
                let better = match best {
                    None => true,
                    Some((_, best_routed)) => routed && !best_routed,
                };
                if better {
                    best = Some((candidate, routed));
                }
            }
            node = entry.Next;
        }
        adapter = current.Next;
    }
    best.map(|(interface, _)| interface)
}

/// A NUL-terminated `char[16]` from the IP helper API, as a `&str`.
#[cfg(windows)]
fn c_string(bytes: &[i8]) -> &str {
    let len = bytes
        .iter()
        .position(|byte| *byte == 0)
        .unwrap_or(bytes.len());
    // SAFETY: `bytes` is a live `[i8]` borrowed from Win32's buffer and `len`
    // is at most its length (stopped at the first NUL); the byte view is valid
    // for the lifetime of that borrow.
    let slice = unsafe { std::slice::from_raw_parts(bytes.as_ptr().cast::<u8>(), len) };
    std::str::from_utf8(slice).unwrap_or("")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn same_subnet_masks_both_sides() {
        let base = Ipv4Addr::new(192, 168, 1, 5);
        assert!(same_subnet(Ipv4Addr::new(192, 168, 1, 200), base, 24));
        assert!(!same_subnet(Ipv4Addr::new(192, 168, 2, 200), base, 24));
        assert!(same_subnet(Ipv4Addr::new(192, 168, 2, 200), base, 16));
        // A /32 only ever matches itself.
        assert!(same_subnet(base, base, 32));
        assert!(!same_subnet(Ipv4Addr::new(192, 168, 1, 6), base, 32));
    }

    #[test]
    fn the_subnet_label_names_the_network() {
        let interface = LanInterface {
            ip: Ipv4Addr::new(192, 168, 1, 5),
            prefix_len: 24,
        };
        assert_eq!(interface.subnet_label(), "192.168.1.0/24");
        let wide = LanInterface {
            ip: Ipv4Addr::new(10, 4, 3, 2),
            prefix_len: 8,
        };
        assert_eq!(wide.subnet_label(), "10.0.0.0/8");
    }

    #[test]
    fn only_private_and_shared_ranges_can_host_the_page() {
        assert!(is_lan_ipv4(Ipv4Addr::new(192, 168, 1, 5)));
        assert!(is_lan_ipv4(Ipv4Addr::new(10, 0, 0, 7)));
        assert!(is_lan_ipv4(Ipv4Addr::new(172, 16, 5, 9)));
        assert!(is_lan_ipv4(Ipv4Addr::new(100, 64, 0, 9)));
        assert!(!is_lan_ipv4(Ipv4Addr::new(127, 0, 0, 1)));
        assert!(!is_lan_ipv4(Ipv4Addr::UNSPECIFIED));
        assert!(!is_lan_ipv4(Ipv4Addr::new(8, 8, 8, 8)));
        assert!(!is_lan_ipv4(Ipv4Addr::new(224, 0, 0, 1)));
    }

    #[test]
    fn a_zero_prefix_matches_everything_and_is_never_produced() {
        // Guard rail: `discover` never returns a /0, and the label clamps it so
        // a hand-built value cannot print a network that claims the internet.
        let interface = LanInterface {
            ip: Ipv4Addr::new(192, 168, 1, 5),
            prefix_len: 0,
        };
        assert_eq!(interface.subnet_label(), "0.0.0.0/1");
        // 即使有人手工构造出 /0，子网判定也必须直接拒绝：掩码为 0 时任何地址
        // 都「同网段」，等于把局域网页面暴露给所有能连到这个端口的设备。
        assert!(!same_subnet(
            Ipv4Addr::new(192, 168, 1, 200),
            interface.ip,
            0
        ));
    }

    #[test]
    fn subnet_matching_clamps_out_of_range_prefixes() {
        let base = Ipv4Addr::new(192, 168, 1, 5);
        // A prefix longer than 32 is clamped to /32, so only the exact host matches.
        assert!(same_subnet(base, base, 33));
        assert!(!same_subnet(Ipv4Addr::new(192, 168, 1, 6), base, 33));
        let interface = LanInterface {
            ip: Ipv4Addr::new(192, 168, 1, 5),
            prefix_len: 33,
        };
        assert_eq!(interface.subnet_label(), "192.168.1.5/32");
    }

    #[test]
    fn lan_range_boundaries_are_strict() {
        // 172.16.0.0/12 numeric edges.
        assert!(is_lan_ipv4(Ipv4Addr::new(172, 16, 0, 0)));
        assert!(is_lan_ipv4(Ipv4Addr::new(172, 31, 255, 255)));
        assert!(!is_lan_ipv4(Ipv4Addr::new(172, 15, 255, 255)));
        assert!(!is_lan_ipv4(Ipv4Addr::new(172, 32, 0, 0)));
        // RFC 6598 100.64.0.0/10 numeric edges.
        assert!(is_lan_ipv4(Ipv4Addr::new(100, 64, 0, 0)));
        assert!(is_lan_ipv4(Ipv4Addr::new(100, 127, 255, 255)));
        assert!(!is_lan_ipv4(Ipv4Addr::new(100, 63, 255, 255)));
        assert!(!is_lan_ipv4(Ipv4Addr::new(100, 128, 0, 0)));
        // Link-local is allowed; broadcast is not.
        assert!(is_lan_ipv4(Ipv4Addr::new(169, 254, 1, 1)));
        assert!(!is_lan_ipv4(Ipv4Addr::BROADCAST));
    }

    #[test]
    fn only_contiguous_non_zero_netmasks_are_accepted() {
        assert!(is_valid_netmask(Ipv4Addr::new(255, 255, 255, 0)));
        assert!(is_valid_netmask(Ipv4Addr::new(255, 255, 0, 0)));
        assert!(is_valid_netmask(Ipv4Addr::new(255, 255, 255, 255)));
        // 零掩码就是 /0，会把互联网算成同网段。
        assert!(!is_valid_netmask(Ipv4Addr::UNSPECIFIED));
        // 非连续掩码（255.255.0.255）的 count_ones 会得出另一个前缀，必须拒绝。
        assert!(!is_valid_netmask(Ipv4Addr::new(255, 255, 0, 255)));
        assert!(!is_valid_netmask(Ipv4Addr::new(255, 0, 255, 0)));
    }
}
