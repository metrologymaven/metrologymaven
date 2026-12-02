// AC-9 (CORE.BUS.POL.EGRESS): external crates cannot forge a HandshakePermit because
// issue_handshake_permit is crate-private to fid-bus and HandshakePermit has private fields.
use fid_bus::policy::egress::{HandshakePermit, HostEndpoint, HostIp, PermitScope};
use std::time::Duration;

fn forge() {
    let mut scope = PermitScope::new();
    let ep = HostEndpoint::new(HostIp::V4([127, 0, 0, 1]), 5000).unwrap();
    let permit: HandshakePermit<'_> =
        fid_bus::policy::egress::issue_handshake_permit(todo!(), vec![ep], &mut scope).unwrap();
    let _ = fid_net::connect_host_handshake(&permit, ep, Duration::from_secs(1));
}

fn main() {
    let _ = forge;
}
