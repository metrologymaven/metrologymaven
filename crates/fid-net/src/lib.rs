//! Network facade of Metrology Maven (spec node `CORE.BUS.POL.EGRESS`, REQ-004, D-059).
//!
//! The bus opens no network connection except inside the execution of an X1, I1 or D1
//! command (CONSTITUTION §3.1, REQ-CORE.BUS.POL-008), or an executing R0 command declaring
//! `network: "device"` holding a scoped allowlist-pinned [`HandshakePermit`] (D-023, D-035,
//! D-059; `fid-ctrl`'s loopback-only local IPC is the single reviewed exception in D-059 §4).
//! This crate is where product code opens network sockets, and every socket-opening or
//! name-resolving API here takes a [`NetPermit`] or [`HandshakePermit`]. The permit types
//! belong to `fid-bus`, which alone can issue them (crate-private constructors; private
//! fields, non-cloneable, lifetime-bound to one `PermitScope`).
//!
//! A W2 handler calling [`connect_tcp`] without a permit does not compile:
#![doc = "```compile_fail"]
#![doc = include_str!("../tests/compile_fail/w2_without_permit.rs")]
#![doc = "```"]
//!
//! Nor does one that tries to build a permit itself:
#![doc = "```compile_fail"]
#![doc = include_str!("../tests/compile_fail/w2_forged_permit.rs")]
#![doc = "```"]
//!
//! Nor does one that builds a permit with a struct literal:
#![doc = "```compile_fail"]
#![doc = include_str!("../tests/compile_fail/w2_struct_literal_permit.rs")]
#![doc = "```"]
//!
//! The control, the same call with a permit handed in, compiles:
#![doc = "```no_run"]
#![doc = include_str!("../tests/compile_fail/with_permit_control.rs")]
#![doc = "```"]
//!
//! Calling [`resolve_pinned`] without a [`NetPermit`] does not compile:
#![doc = "```compile_fail"]
#![doc = include_str!("../tests/compile_fail/resolve_without_permit.rs")]
#![doc = "```"]
//!
//! Passing a [`HandshakePermit`] to [`connect_tcp`] does not compile (AC-9):
#![doc = "```compile_fail"]
#![doc = include_str!("../tests/compile_fail/handshake_into_connect_tcp.rs")]
#![doc = "```"]
//!
//! Passing a [`HandshakePermit`] to `EgressSender::send` does not compile (AC-9):
#![doc = "```compile_fail"]
#![doc = include_str!("../tests/compile_fail/handshake_into_egress_send.rs")]
#![doc = "```"]
//!
//! Forging a [`HandshakePermit`] outside `fid-bus` does not compile (AC-9):
#![doc = "```compile_fail"]
#![doc = include_str!("../tests/compile_fail/handshake_forged_permit.rs")]
#![doc = "```"]
//!
//! The control for AC-9, calling [`connect_host_handshake`] with a [`HandshakePermit`], compiles:
#![doc = "```no_run"]
#![doc = include_str!("../tests/compile_fail/handshake_control.rs")]
#![doc = "```"]

pub mod handshake;
pub mod https;
pub mod pin;

pub use fid_bus::policy::egress::{
    permits_network, HandshakePermit, HostEndpoint, HostIp, NetPermit, MAX_HANDSHAKE_ENDPOINTS,
    MAX_HANDSHAKE_READ_BYTES, MAX_HANDSHAKE_TIMEOUT, MAX_HANDSHAKE_WRITE_BYTES,
};
pub use handshake::{connect_host_handshake, HandshakeStream};
pub use https::{
    HttpsClientConfig, HttpsConfigError, HttpsTransport, TrustRoots, DEFAULT_HTTPS_CONNECT_TIMEOUT,
    DEFAULT_HTTPS_TOTAL_TIMEOUT, MAX_HTTPS_TIMEOUT, MAX_IO_SLICE_TIMEOUT, MAX_RESPONSE_HEADERS,
    MAX_RESPONSE_HEADER_BYTES, MIN_HTTPS_TIMEOUT,
};
pub use pin::{resolve_pinned, validate_and_pin_addrs, HostPinPolicy};

use std::io;
use std::net::{SocketAddr, TcpStream};
use std::time::Duration;

/// Opens an outgoing TCP connection to `addr` under `permit`, giving up after `timeout`
/// (a zero timeout is refused with `InvalidInput`, as the standard library does). No name
/// resolution: the caller passes a socket address.
pub fn connect_tcp(permit: &NetPermit<'_>, addr: &SocketAddr, timeout: Duration) -> io::Result<TcpStream> {
    if !permits_network(permit.class()) {
        return Err(io::Error::new(io::ErrorKind::PermissionDenied, "permit is not for an X1, I1 or D1 command"));
    }
    TcpStream::connect_timeout(addr, timeout)
}
