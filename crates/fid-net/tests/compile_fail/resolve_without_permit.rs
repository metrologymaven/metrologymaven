// AC-5 / REQ-008 (CORE.BUS.POL.EGRESS): fid_net::resolve_pinned requires a NetPermit;
// calling it without one fails to compile.
use fid_bus::policy::egress::HttpsUrl;
use fid_net::HostPinPolicy;

fn resolve_without_permit(url: &HttpsUrl) {
    let _ = fid_net::resolve_pinned(url, HostPinPolicy::default());
}

fn main() {
    let _ = resolve_without_permit;
}
