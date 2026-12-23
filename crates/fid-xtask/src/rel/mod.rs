//! Release tasks (spec nodes `ECO.REL.PROC` and `ECO.REL.SIGN`).

pub mod channel;
pub mod custody;
pub mod gates;
pub mod keys;
pub mod notes;
pub mod ossign;
pub mod pkg;
pub mod pkg_linux;
pub mod pkg_mac;
pub mod pkg_win;
pub mod pkgplan;
pub mod reg;
pub mod runbook;
pub mod same;
pub mod sbom;
pub mod sign;
pub mod sums;
pub mod version;

/// Every `cargo xtask rel <subcommand>` the binary dispatches. `runbook-check` requires the
/// `tool` of every `available` runbook step to name one of these; a test checks that each
/// appears in the binary's usage text.
pub const SUBCOMMANDS: [&str; 28] = [
    "version-check",
    "version-compare",
    "sums",
    "runbook-check",
    "runbook-render",
    "sbom",
    "keys-check",
    "notes",
    "gate",
    "pkg-linux",
    "pkg-win",
    "pkg-mac",
    "notices-check",
    "promote-check",
    "manifest",
    "feed",
    "reg-check",
    "pkg-plan",
    "pkg-gate",
    "sign",
    "sign-check",
    "same",
    "os-check",
    "os-readiness",
    "presign-digest",
    "custody-check",
    "approvers-check",
    "approval-record",
];
