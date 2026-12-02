// AC-9 (CORE.BUS.POL.EGRESS): a HandshakePermit cannot be passed to EgressSender::send;
// this fails to compile.
use fid_bus::handler::HandlerCtx;
use fid_bus::policy::egress::{Cleared, Destinations, EgressSender, HandshakePermit};

fn misuse(
    sender: &EgressSender<'_>,
    cleared: Cleared,
    current: &Destinations,
    permit: &HandshakePermit<'_>,
    ctx: &HandlerCtx,
) {
    let _ = sender.send(cleared, current, permit, ctx);
}

fn main() {
    let _ = misuse;
}
