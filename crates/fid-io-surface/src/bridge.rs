//! Typed provenance-preserving `C1` delegation bridge from `fid-io-surface` (`services`) to
//! `fid-surf` (`kernel`) (`D-071` Rule 3).
//!
//! Zero ISO 25178-2 / ISO 21920-2 / ISO 4287 parameter arithmetic is computed in this module:
//! 100% of record-grade evaluation delegates directly to [`fid_surf::evaluate_areal`] and
//! [`fid_surf::evaluate_profile`]. Every bridged evaluation binds `RowOrder` (2D), `HeightSign`,
//! ALL active `unverified.*` metadata `(key, UntrustedText)` entries (dynamically matched by
//! `key.starts_with("unverified.")`), the input canonical digest, and the pure `FIDSURF01` kernel
//! digest into a domain-separated `bridged_digest`. Strict entry points fail closed whenever
//! height sign, row order (2D), or any `unverified.*` metadata key is present.

use std::collections::BTreeMap;
use std::fmt;

use fid_io_reg::UntrustedText;
use fid_kci::kci::Sha256;
use fid_surf::{
    evaluate_areal, evaluate_profile, ArealEvaluation, ArealOptions, ProfileEvaluation, ProfileOptions, SurfError,
};
use fid_types::Digest;

use crate::{hash_metadata, HeightSign, Profile1D, RowOrder, SurfaceFormat, SurfaceMap};

/// Domain-separation tag for bridged areal provenance digests (version 1).
const BRIDGE_AREAL_DIGEST_TAG: &[u8] = b"MM-SURFACE-BRIDGE-AREAL-V1\0";
/// Domain-separation tag for bridged 1D profile provenance digests (version 1).
const BRIDGE_PROFILE_DIGEST_TAG: &[u8] = b"MM-SURFACE-BRIDGE-PROFILE-V1\0";

/// Error returned by bridged `fid-io-surface -> fid-surf` evaluation methods (`D-071` Rule 3).
#[derive(Debug, Clone, PartialEq)]
pub enum SurfaceBridgeError {
    /// Error propagated directly from the KNP-1 `fid-surf` kernel.
    Kernel(SurfError),
    /// Strict evaluation refused a surface whose height sign was not verified (`HeightSign::NotRead`).
    UnverifiedHeightSign,
    /// Strict 2D areal evaluation refused a map whose row order was not verified (`RowOrder::FileOrderUnverified`).
    UnverifiedRowOrder,
    /// Strict evaluation refused a surface carrying one or more `unverified.*` metadata caveats.
    UnverifiedMetadata {
        /// Sorted list of all active `unverified.*` metadata keys found on the input.
        keys: Vec<String>,
    },
}

impl SurfaceBridgeError {
    /// Stable snake_case error code.
    pub fn code(&self) -> &'static str {
        match self {
            SurfaceBridgeError::Kernel(e) => e.code(),
            SurfaceBridgeError::UnverifiedHeightSign => "unverified_height_sign",
            SurfaceBridgeError::UnverifiedRowOrder => "unverified_row_order",
            SurfaceBridgeError::UnverifiedMetadata { .. } => "unverified_metadata",
        }
    }
}

impl fmt::Display for SurfaceBridgeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SurfaceBridgeError::Kernel(e) => write!(f, "{e}"),
            SurfaceBridgeError::UnverifiedHeightSign => {
                write!(f, "strict surface evaluation refused input with unverified height sign (HeightSign::NotRead)")
            }
            SurfaceBridgeError::UnverifiedRowOrder => {
                write!(
                    f,
                    "strict areal surface evaluation refused input with unverified row order (RowOrder::FileOrderUnverified)"
                )
            }
            SurfaceBridgeError::UnverifiedMetadata { keys } => {
                write!(f, "strict surface evaluation refused input with unverified metadata keys: {}", keys.join(", "))
            }
        }
    }
}

impl std::error::Error for SurfaceBridgeError {}

impl From<SurfError> for SurfaceBridgeError {
    fn from(err: SurfError) -> Self {
        SurfaceBridgeError::Kernel(err)
    }
}

/// Record-grade `fid-surf` areal evaluation paired with machine-readable ingest provenance (`D-071` Rule 3).
#[derive(Debug, Clone, PartialEq)]
pub struct BridgedArealEvaluation {
    /// Source file format that produced the decoded surface map.
    pub format: SurfaceFormat,
    /// Row ordering status propagated from [`SurfaceMap::row_order`].
    pub row_order: RowOrder,
    /// Height polarity status propagated from [`SurfaceMap::sign`].
    pub sign: HeightSign,
    /// All active `unverified.*` metadata entries propagated verbatim from [`SurfaceMap::metadata`].
    pub unverified_caveats: BTreeMap<String, UntrustedText>,
    /// Canonical `D0` digest of the decoded [`SurfaceMap`].
    pub input_digest: Digest,
    /// Pure KNP-1 `FIDSURF01` canonical digest emitted by `fid-surf`.
    pub kernel_digest: Digest,
    /// Domain-separated provenance digest binding `input_digest`, `kernel_digest`, `row_order`,
    /// `sign`, and all canonical `(key, UntrustedText)` `unverified.*` caveats.
    pub bridged_digest: Digest,
    /// Underlying `fid-surf` KNP-1 areal evaluation (`ISO 25178-2:2021`, cl. 4.2).
    pub evaluation: ArealEvaluation,
}

impl BridgedArealEvaluation {
    /// True iff the input carried verified `RowOrder::TopFirst`, `HeightSign::Stated`, and zero
    /// active `unverified.*` caveats.
    pub fn is_verified_input(&self) -> bool {
        self.row_order == RowOrder::TopFirst && self.sign == HeightSign::Stated && self.unverified_caveats.is_empty()
    }

    /// True iff sign-sensitive parameters (`Sp`, `Sv`, `Ssk`) may be inverted because `HeightSign`
    /// was not verified (`HeightSign::NotRead`).
    pub fn sign_sensitive_params_unverified(&self) -> bool {
        self.sign != HeightSign::Stated
    }
}

/// Record-grade `fid-surf` 1D profile evaluation paired with machine-readable ingest provenance (`D-071` Rule 3).
#[derive(Debug, Clone, PartialEq)]
pub struct BridgedProfileEvaluation {
    /// Source file format that produced the decoded 1D profile.
    pub format: SurfaceFormat,
    /// Height polarity status propagated from [`Profile1D::sign`].
    pub sign: HeightSign,
    /// All active `unverified.*` metadata entries propagated verbatim from [`Profile1D::metadata`].
    pub unverified_caveats: BTreeMap<String, UntrustedText>,
    /// Canonical `D0` digest of the decoded [`Profile1D`].
    pub input_digest: Digest,
    /// Pure KNP-1 `FIDSURF01` canonical digest emitted by `fid-surf`.
    pub kernel_digest: Digest,
    /// Domain-separated provenance digest binding `input_digest`, `kernel_digest`, `sign`, and
    /// all canonical `(key, UntrustedText)` `unverified.*` caveats.
    pub bridged_digest: Digest,
    /// Underlying `fid-surf` KNP-1 1D profile evaluation (`ISO 21920-2:2021`, cl. 4.2).
    pub evaluation: ProfileEvaluation,
}

impl BridgedProfileEvaluation {
    /// True iff the input carried verified `HeightSign::Stated` and zero active `unverified.*` caveats.
    pub fn is_verified_input(&self) -> bool {
        self.sign == HeightSign::Stated && self.unverified_caveats.is_empty()
    }

    /// True iff sign-sensitive parameters (`Rp`, `Rv`, `Rsk`) may be inverted because `HeightSign`
    /// was not verified (`HeightSign::NotRead`).
    pub fn sign_sensitive_params_unverified(&self) -> bool {
        self.sign != HeightSign::Stated
    }
}

fn collect_unverified(metadata: &BTreeMap<String, UntrustedText>) -> BTreeMap<String, UntrustedText> {
    metadata.iter().filter(|(k, _)| k.starts_with("unverified.")).map(|(k, v)| (k.clone(), v.clone())).collect()
}

fn compute_bridged_areal_digest(
    input_digest: &Digest,
    kernel_digest: &Digest,
    row_order: RowOrder,
    sign: HeightSign,
    unverified_caveats: &BTreeMap<String, UntrustedText>,
) -> Digest {
    let mut h = Sha256::new();
    h.update(BRIDGE_AREAL_DIGEST_TAG);
    h.update(&input_digest.to_bytes());
    h.update(&kernel_digest.to_bytes());
    h.update(&[row_order.tag(), sign.tag()]);
    hash_metadata(&mut h, unverified_caveats);
    Digest::from_bytes(h.finish())
}

fn compute_bridged_profile_digest(
    input_digest: &Digest,
    kernel_digest: &Digest,
    sign: HeightSign,
    unverified_caveats: &BTreeMap<String, UntrustedText>,
) -> Digest {
    let mut h = Sha256::new();
    h.update(BRIDGE_PROFILE_DIGEST_TAG);
    h.update(&input_digest.to_bytes());
    h.update(&kernel_digest.to_bytes());
    h.update(&[sign.tag()]);
    hash_metadata(&mut h, unverified_caveats);
    Digest::from_bytes(h.finish())
}

impl SurfaceMap {
    /// Delegates areal ISO 25178-2 height evaluation to `fid-surf` (`kernel`) and wraps the result
    /// in [`BridgedArealEvaluation`] carrying full typed runtime provenance (`D-071` Rule 3).
    pub fn evaluate_areal_with_provenance(
        &self,
        options: &ArealOptions,
    ) -> Result<BridgedArealEvaluation, SurfaceBridgeError> {
        let evaluation =
            evaluate_areal(self.nx as usize, self.ny as usize, self.dx_m, self.dy_m, &self.heights_m, options)?;
        let unverified_caveats = collect_unverified(&self.metadata);
        let input_digest = self.canonical_digest();
        let kernel_digest = evaluation.canonical_digest;
        let bridged_digest =
            compute_bridged_areal_digest(&input_digest, &kernel_digest, self.row_order, self.sign, &unverified_caveats);
        Ok(BridgedArealEvaluation {
            format: self.format,
            row_order: self.row_order,
            sign: self.sign,
            unverified_caveats,
            input_digest,
            kernel_digest,
            bridged_digest,
            evaluation,
        })
    }

    /// Evaluates areal ISO 25178-2 height parameters via `fid-surf` (`kernel`), failing closed on
    /// `HeightSign::NotRead`, `RowOrder::FileOrderUnverified`, OR any active `unverified.*`
    /// metadata key (`D-071` Rule 3).
    pub fn evaluate_areal_strict(&self, options: &ArealOptions) -> Result<ArealEvaluation, SurfaceBridgeError> {
        if self.sign != HeightSign::Stated {
            return Err(SurfaceBridgeError::UnverifiedHeightSign);
        }
        if self.row_order != RowOrder::TopFirst {
            return Err(SurfaceBridgeError::UnverifiedRowOrder);
        }
        let keys: Vec<String> = self.metadata.keys().filter(|k| k.starts_with("unverified.")).cloned().collect();
        if !keys.is_empty() {
            return Err(SurfaceBridgeError::UnverifiedMetadata { keys });
        }
        Ok(evaluate_areal(self.nx as usize, self.ny as usize, self.dx_m, self.dy_m, &self.heights_m, options)?)
    }
}

impl Profile1D {
    /// Delegates 1D ISO 21920-2 / legacy ISO 4287 profile evaluation to `fid-surf` (`kernel`) and
    /// wraps the result in [`BridgedProfileEvaluation`] carrying full typed runtime provenance (`D-071` Rule 3).
    pub fn evaluate_profile_with_provenance(
        &self,
        options: &ProfileOptions,
    ) -> Result<BridgedProfileEvaluation, SurfaceBridgeError> {
        let evaluation = evaluate_profile(self.dx_m, &self.heights_m, options)?;
        let unverified_caveats = collect_unverified(&self.metadata);
        let input_digest = self.canonical_digest();
        let kernel_digest = evaluation.canonical_digest;
        let bridged_digest =
            compute_bridged_profile_digest(&input_digest, &kernel_digest, self.sign, &unverified_caveats);
        Ok(BridgedProfileEvaluation {
            format: self.format,
            sign: self.sign,
            unverified_caveats,
            input_digest,
            kernel_digest,
            bridged_digest,
            evaluation,
        })
    }

    /// Evaluates 1D ISO 21920-2 / legacy ISO 4287 profile parameters via `fid-surf` (`kernel`),
    /// failing closed on `HeightSign::NotRead` OR any active `unverified.*` metadata key (`D-071` Rule 3).
    pub fn evaluate_profile_strict(&self, options: &ProfileOptions) -> Result<ProfileEvaluation, SurfaceBridgeError> {
        if self.sign != HeightSign::Stated {
            return Err(SurfaceBridgeError::UnverifiedHeightSign);
        }
        let keys: Vec<String> = self.metadata.keys().filter(|k| k.starts_with("unverified.")).cloned().collect();
        if !keys.is_empty() {
            return Err(SurfaceBridgeError::UnverifiedMetadata { keys });
        }
        Ok(evaluate_profile(self.dx_m, &self.heights_m, options)?)
    }
}
