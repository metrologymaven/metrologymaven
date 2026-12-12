//! Bounded read-only R0 driver-host handshake socket API (`D-023`, `D-035`, `D-059` §3,
//! `REQ-CORE.BUS.POL.EGRESS-010`, `AC-9`).

use fid_bus::policy::egress::{
    HandshakePermit, HostEndpoint, HostIp, MAX_HANDSHAKE_READ_BYTES, MAX_HANDSHAKE_TIMEOUT, MAX_HANDSHAKE_WRITE_BYTES,
};
use std::io::{self, Read, Write};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, Shutdown, SocketAddr, TcpStream};
use std::time::{Duration, Instant};

fn endpoint_to_socket_addr(endpoint: HostEndpoint) -> SocketAddr {
    let ip = match endpoint.ip() {
        HostIp::V4(octets) => IpAddr::V4(Ipv4Addr::from(octets)),
        HostIp::V6(octets) => IpAddr::V6(Ipv6Addr::from(octets)),
    };
    SocketAddr::new(ip, endpoint.port())
}

/// A TCP stream for one bounded read-only driver-host handshake (`D-059` §3).
///
/// Enforces hard per-handshake limits on every read and write:
/// - timeout clamped to [`MAX_HANDSHAKE_TIMEOUT`] (5 s),
/// - write budget capped at [`MAX_HANDSHAKE_WRITE_BYTES`] (4 KiB),
/// - read budget capped at [`MAX_HANDSHAKE_READ_BYTES`] (64 KiB; fails closed on overflow).
#[derive(Debug)]
pub struct HandshakeStream {
    inner: TcpStream,
    write_rem: usize,
    read_rem: usize,
    read_overflowed: bool,
    deadline: Instant,
}

impl HandshakeStream {
    /// Remaining write budget, in bytes.
    pub fn write_remaining(&self) -> usize {
        self.write_rem
    }

    /// Remaining read budget, in bytes.
    pub fn read_remaining(&self) -> usize {
        self.read_rem
    }

    /// Peer socket address of the connected driver host.
    pub fn peer_addr(&self) -> io::Result<SocketAddr> {
        self.inner.peer_addr()
    }

    fn remaining_timeout(&self) -> io::Result<Duration> {
        let rem = self.deadline.saturating_duration_since(Instant::now());
        if rem.is_zero() {
            return Err(io::Error::new(io::ErrorKind::TimedOut, "driver-host handshake deadline exceeded"));
        }
        Ok(rem)
    }
}

impl Write for HandshakeStream {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let rem = self.remaining_timeout()?;
        self.inner.set_write_timeout(Some(rem))?;
        if buf.is_empty() {
            return Ok(0);
        }
        if buf.len() > self.write_rem {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                format!("driver-host handshake write cap ({MAX_HANDSHAKE_WRITE_BYTES} bytes) exceeded"),
            ));
        }
        let n = self.inner.write(buf)?;
        self.write_rem = self.write_rem.saturating_sub(n);
        Ok(n)
    }

    fn flush(&mut self) -> io::Result<()> {
        let rem = self.remaining_timeout()?;
        self.inner.set_write_timeout(Some(rem))?;
        self.inner.flush()
    }
}

impl Read for HandshakeStream {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.read_overflowed {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("driver-host handshake read cap ({MAX_HANDSHAKE_READ_BYTES} bytes) exceeded"),
            ));
        }
        let rem = self.remaining_timeout()?;
        self.inner.set_read_timeout(Some(rem))?;
        if buf.is_empty() {
            return Ok(0);
        }
        if self.read_rem == 0 {
            let mut probe = [0u8; 1];
            match self.inner.read(&mut probe)? {
                0 => return Ok(0),
                _ => {
                    self.read_overflowed = true;
                    let _ = self.inner.shutdown(Shutdown::Both);
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        format!("driver-host handshake read cap ({MAX_HANDSHAKE_READ_BYTES} bytes) exceeded"),
                    ));
                }
            }
        }
        let max = buf.len().min(self.read_rem);
        let n = self.inner.read(&mut buf[..max])?;
        self.read_rem = self.read_rem.saturating_sub(n);
        Ok(n)
    }
}

/// Opens a bounded read-only driver-host handshake TCP connection to `target` under `permit`
/// (`REQ-CORE.BUS.POL.EGRESS-010`, `D-059` §3).
///
/// - Refuses `timeout.is_zero()` with `InvalidInput`.
/// - Verifies `permit.allows(target)` **before** opening any socket, failing closed with
///   `PermissionDenied` for any endpoint not in the allowlist.
/// - Clamps `timeout` to [`MAX_HANDSHAKE_TIMEOUT`] (5 s).
/// - Connects directly to the configured IP/port with zero DNS resolution.
pub fn connect_host_handshake(
    permit: &HandshakePermit<'_>,
    target: HostEndpoint,
    timeout: Duration,
) -> io::Result<HandshakeStream> {
    if timeout.is_zero() {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "handshake timeout must be non-zero"));
    }
    if !permit.allows(target) {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "target endpoint is not in HandshakePermit allowlist",
        ));
    }
    let bounded = timeout.min(MAX_HANDSHAKE_TIMEOUT);
    let deadline = Instant::now() + bounded;
    let addr = endpoint_to_socket_addr(target);
    let inner = TcpStream::connect_timeout(&addr, bounded)?;
    let _ = inner.set_nodelay(true);
    let rem = deadline.saturating_duration_since(Instant::now());
    if rem.is_zero() {
        return Err(io::Error::new(io::ErrorKind::TimedOut, "driver-host handshake deadline exceeded"));
    }
    inner.set_read_timeout(Some(rem))?;
    inner.set_write_timeout(Some(rem))?;
    Ok(HandshakeStream {
        inner,
        write_rem: MAX_HANDSHAKE_WRITE_BYTES,
        read_rem: MAX_HANDSHAKE_READ_BYTES,
        read_overflowed: false,
        deadline,
    })
}
