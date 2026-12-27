#![forbid(unsafe_code)]

//! Pure-Rust KNP-1 surface texture kernel (`D-071`).
//!
//! Computes deterministic `D0` (`SideEffect::R1`) record-grade surface height parameters in SI
//! metres with zero third-party dependencies (`fid-kci`, `fid-num`, `fid-types` only):
//! - Areal height parameters (`ISO 25178-2:2021`, cl. 4.2): `Sa`, `Sq`, `Sp`, `Sv`, `Sz`, `Ssk`, `Sku`.
//! - 1D profile height parameters (`ISO 21920-2:2021`, cl. 4.2; legacy `ISO 4287:1997`, cl. 4.1-4.2):
//!   `Ra`, `Rq`, `Rp`, `Rv`, `Rt`, `Rz`, `Rzx` (`rz_max_m`), `Rsk`, `Rku`.
//!
//! Every evaluation carries [`InterpretationStatus::Provisional`] (`D-045`, `D-071`) until signed
//! off under gate `H4`, and binds inputs, options, outputs, and citations into a domain-separated
//! canonical SHA-256 digest (`FIDSURF01`, `D-062`).

pub mod areal;
mod dd;
mod detrend;
pub mod error;
mod num_ops;
pub mod profile;

use core::fmt;
use fid_types::{Determinism, SideEffect};

pub use areal::{evaluate_areal, ArealDetrend, ArealEvaluation, ArealOptions};
pub use error::SurfError;
pub use profile::{evaluate_profile, ProfileDetrend, ProfileEvaluation, ProfileOptions};

/// Determinism class guaranteed by all `fid-surf` evaluations (`CONSTITUTION §4`, `D-071`).
pub const SURF_DETERMINISM: Determinism = Determinism::D0;

/// Side-effect class of all `fid-surf` evaluations (`CONSTITUTION §3`, `D-071`).
pub const SURF_SIDE_EFFECT: SideEffect = SideEffect::R1;

/// 9-byte domain-separation tag for canonical `fid-surf` SHA-256 digests (`D-071`).
pub const DIGEST_TAG: &[u8; 9] = b"FIDSURF01";

/// Standard designator and clause citation for areal height parameters (`D-071`).
pub const ISO_25178_2_CITATION: &str = "ISO 25178-2:2021 cl. 4.2";

/// Standard designator and clause citation for 1D profile height parameters (`D-071`).
pub const ISO_21920_2_CITATION: &str = "ISO 21920-2:2021 cl. 4.2 (legacy ISO 4287:1997 cl. 4.1-4.2)";

/// Default maximum non-measured-point (void) fraction permitted (`10%`, `REQ-SURF.AREAL-002`).
pub const DEFAULT_MAX_VOID_FRACTION: f64 = 0.10;

/// Clean-room standards interpretation review status (`D-045`, `D-071`).
///
/// Crate-local KNP-1 enum distinct from `fid_report::fmt::InterpretationStatus` (`AGENTS.md` rule 14).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum InterpretationStatus {
    /// Clean-room mathematical interpretation awaiting formal `H4` metrological sign-off.
    Provisional,
}

impl InterpretationStatus {
    /// Stable lowercase wire label.
    pub const fn as_str(self) -> &'static str {
        match self {
            InterpretationStatus::Provisional => "provisional",
        }
    }
}

impl fmt::Display for InterpretationStatus {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}
