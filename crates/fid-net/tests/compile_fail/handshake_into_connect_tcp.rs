// AC-9 (CORE.BUS.POL.EGRESS): a HandshakePermit (issued only to R0 network=device commands)
// cannot be passed to fid_net::connect_tcp; this fails to compile.
use fid_bus::policy::egress::HandshakePermit;
use std::net::SocketAddr;
use std::time::Duration;

fn misuse(permit: &HandshakePermit<'_>, addr: &SocketAddr) {
    let _stream = fid_net::connect_tcp(permit, addr, Duration::from_secs(1));
}

fn main() {
    let _ = misuse;
}
