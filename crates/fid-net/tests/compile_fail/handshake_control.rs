// Control for AC-9 compile_fail cases (CORE.BUS.POL.EGRESS): an R0 network=device step
// handed a HandshakePermit compiles cleanly with fid_net::connect_host_handshake.
use fid_net::{connect_host_handshake, HandshakePermit, HostEndpoint, HostIp};
use std::time::Duration;

fn run_handshake(permit: &HandshakePermit<'_>) {
    if let Ok(target) = HostEndpoint::new(HostIp::V4([127, 0, 0, 1]), 5000) {
        let _stream = connect_host_handshake(permit, target, Duration::from_secs(1));
    }
}

fn main() {
    let _ = run_handshake;
}
