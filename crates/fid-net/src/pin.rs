//! Single-shot DNS resolution, SSRF/DNS-rebinding filter and host pinning for HTTPS egress
//! (`spec/core/bus/pol/egress/NODE.md` `REQ-008`, `AC-7`, `D-059` §1.3).

use crate::permits_network;
use fid_bus::policy::egress::{HttpsUrl, NetPermit};
use std::io;
use std::net::{IpAddr, Ipv4Addr, SocketAddr, ToSocketAddrs};

/// Policy governing whether loopback addresses (`127.0.0.1` / `::1`) are permitted.
///
/// Default is `allow_loopback: false` (production fail-closed). Even when `allow_loopback` is
/// `true` (explicit local test mode), loopback is permitted ONLY when the configured URL host
/// is literally `"127.0.0.1"` or `"localhost"`, blocking DNS-rebinding attacks such as
/// `evil.example -> 127.0.0.1`, `127.0.0.2`, or `::ffff:127.0.0.1` (`D-059` §1.3).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct HostPinPolicy {
    pub allow_loopback: bool,
}

/// Unwraps IPv4-mapped IPv6 addresses (`::ffff:a.b.c.d`) to their embedded IPv4 address using
/// stable Rust `segments()` (MSRV `<= 1.89`) so IPv4-mapped IPv6 cannot bypass IPv4 rules.
fn unwrap_ipv4_mapped(ip: IpAddr) -> IpAddr {
    match ip {
        IpAddr::V4(v4) => IpAddr::V4(v4),
        IpAddr::V6(v6) => {
            let [a, b, c, d, e, f, g, h] = v6.segments();
            if a == 0 && b == 0 && c == 0 && d == 0 && e == 0 && f == 0xffff {
                let hi = g.to_be_bytes();
                let lo = h.to_be_bytes();
                IpAddr::V4(Ipv4Addr::new(hi[0], hi[1], lo[0], lo[1]))
            } else {
                IpAddr::V6(v6)
            }
        }
    }
}

fn check_ip(host: &str, raw_ip: IpAddr, policy: HostPinPolicy) -> Result<IpAddr, &'static str> {
    let ip = unwrap_ipv4_mapped(raw_ip);
    match ip {
        IpAddr::V4(v4) => {
            if v4.octets()[0] == 0 {
                return Err("unspecified or this-network IPv4 address (0.0.0.0/8) is forbidden");
            }
            if v4.is_broadcast() {
                return Err("broadcast IPv4 address (255.255.255.255) is forbidden");
            }
            if v4.is_multicast() {
                return Err("multicast IPv4 address (224.0.0.0/4) is forbidden");
            }
            if v4.is_link_local() {
                return Err("link-local IPv4 address (169.254.0.0/16) is forbidden");
            }
            if v4.is_loopback() {
                let allowed_host = host == "127.0.0.1" || host == "localhost";
                if policy.allow_loopback && allowed_host && v4 == Ipv4Addr::LOCALHOST {
                    return Ok(IpAddr::V4(v4));
                }
                return Err("loopback IPv4 address (127.0.0.0/8) is forbidden");
            }
            Ok(IpAddr::V4(v4))
        }
        IpAddr::V6(v6) => {
            if v6.is_unspecified() {
                return Err("unspecified IPv6 address (::) is forbidden");
            }
            if v6.is_multicast() {
                return Err("multicast IPv6 address (ff00::/8) is forbidden");
            }
            if (v6.segments()[0] & 0xffc0) == 0xfe80 {
                return Err("link-local IPv6 address (fe80::/10) is forbidden");
            }
            if v6.is_loopback() {
                let allowed_host = host == "localhost";
                if policy.allow_loopback && allowed_host {
                    return Ok(IpAddr::V6(v6));
                }
                return Err("loopback IPv6 address (::1) is forbidden");
            }
            Ok(IpAddr::V6(v6))
        }
    }
}

/// Validates every resolved `SocketAddr` for `(host, port)` under `policy` and deterministically
/// pins one address, preferring IPv4 (`D-059` §1.3, `REQ-CORE.BUS.POL.EGRESS-008`).
///
/// Fails closed for the entire send if `addrs` is empty, `port == 0`, any address has a
/// mismatched port, or **any** single address in `addrs` is forbidden (blocking mixed-record
/// SSRF answers such as `[169.254.169.254, 93.184.216.34]`).
pub fn validate_and_pin_addrs(
    host: &str,
    port: u16,
    addrs: &[SocketAddr],
    policy: HostPinPolicy,
) -> io::Result<SocketAddr> {
    if port == 0 {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "destination port must be non-zero"));
    }
    if addrs.is_empty() {
        return Err(io::Error::new(io::ErrorKind::AddrNotAvailable, "DNS resolution returned no addresses"));
    }

    let mut first_v4: Option<SocketAddr> = None;
    let mut first_v6: Option<SocketAddr> = None;

    for addr in addrs {
        if addr.port() != port {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "resolved socket port does not match configured destination port",
            ));
        }
        let normalized_ip =
            check_ip(host, addr.ip(), policy).map_err(|why| io::Error::new(io::ErrorKind::PermissionDenied, why))?;
        let pinned = SocketAddr::new(normalized_ip, port);
        match pinned {
            SocketAddr::V4(_) => {
                if first_v4.is_none() {
                    first_v4 = Some(pinned);
                }
            }
            SocketAddr::V6(_) => {
                if first_v6.is_none() {
                    first_v6 = Some(pinned);
                }
            }
        }
    }

    first_v4
        .or(first_v6)
        .ok_or_else(|| io::Error::new(io::ErrorKind::AddrNotAvailable, "DNS resolution returned no usable address"))
}

/// Resolves `url` at most once under `permit`, validates every resolved address against
/// `policy` (fail-closed on any forbidden IP), and pins one `SocketAddr` preferring IPv4.
///
/// Literal IPv4 hosts skip DNS completely and go directly through [`validate_and_pin_addrs`].
pub fn resolve_pinned(permit: &NetPermit<'_>, url: &HttpsUrl, policy: HostPinPolicy) -> io::Result<SocketAddr> {
    if !permits_network(permit.class()) {
        return Err(io::Error::new(io::ErrorKind::PermissionDenied, "permit is not for an X1, I1 or D1 command"));
    }
    let host = url.host();
    let port = url.port();
    if let Ok(v4) = host.parse::<Ipv4Addr>() {
        return validate_and_pin_addrs(host, port, &[SocketAddr::new(IpAddr::V4(v4), port)], policy);
    }
    let resolved: Vec<SocketAddr> = (host, port).to_socket_addrs()?.collect();
    validate_and_pin_addrs(host, port, &resolved, policy)
}
