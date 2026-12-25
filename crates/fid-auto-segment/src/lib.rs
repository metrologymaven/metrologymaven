//! Automatic multi-primitive scan feature segmentation proposer with mandatory `fid-fit` `D0`
//! certification (Wave 7.2, `layer: kernel`, KNP-1).
//!
//! # Architecture (`CONSTITUTION C1` & `D-049`)
//! - **Proposer (`normals` + `propose`):** Estimates local PCA normals & surface variation via
//!   `fid-geo-index` k-d tree and `fid_num::la::sym_eig`, then draws minimal subsets for Planes
//!   (3-pt), Spheres (2-pt+normals), Cylinders (2-pt+normals), and Cones (3-pt+normals) using
//!   Philox4x32-10 (`fid-num`) with scale-invariant local-neighborhood seeding, normal alignment,
//!   in-loop connected-component separation, and Occam parsimony.
//! - **Certifier (`certify`):** Proposed parameters NEVER become values of record. Every segment
//!   is fitted and certified by `fid-fit` (`PlaneLs`, `SphereLs`, `CylinderLs`, `ConeLs`),
//!   subjected to Occam anti-degeneracy and `SegmentParams` geometric bounds verification, and
//!   re-collected once against the certified `FittedFeature`. Uncertifiable proposals are
//!   recorded in [`SegmentationReport::rejected`].
//! - **Determinism & Safety:** Zero `unsafe`, zero panics, zero `HashMap`/`HashSet`, zero
//!   third-party dependencies, single-threaded bit-exact `D2` reproducibility on `(points, params,
//!   seed)` with a domain-tagged `FIDSEG01` SHA-256 canonical digest.

mod certify;
pub mod error;
pub mod geom;
mod normals;
pub mod params;
mod propose;

use fid_fit::contract::encode;
use fid_geo_index::{PointTree, COORD_LIMIT};
use fid_geo_types::PointBuffer;
use fid_kci::kci::Sha256;
use fid_types::{Determinism, Digest, SideEffect};

pub use certify::CertifiedSegment;
pub use error::{RejectedProposal, SegmentError};
pub use geom::{PrimitiveKind, PrimitiveModel, V3};
pub use normals::{LocalGeometry, NORMAL_GAP_MIN};
pub use params::{EnabledPrimitives, SegmentParams, MAX_RANSAC_ITERATIONS, MAX_SEGMENTS_LIMIT};
pub use propose::{propose_stream_id, PROPOSE_STREAM_NAME};

use certify::{certify_proposal, CertOutcome};
use geom::{finite3, norm3_scaled};
use normals::estimate_local_geometry;
use params::validate_params;
use propose::propose_best_segment;

/// Determinism class of [`segment`]: seeded Philox proposer feeding `D0` `fid-fit` certifier.
pub const SEGMENT_DETERMINISM: Determinism = Determinism::D2;
/// Side-effect class of [`segment`]: pure read (R1).
pub const SEGMENT_SIDE_EFFECT: SideEffect = SideEffect::R1;
/// Domain tag for the canonical segmentation SHA-256 digest.
pub const DIGEST_TAG: &[u8; 8] = b"FIDSEG01";
/// Tolerance for caller-supplied unit normal lengths.
const CALLER_NORMAL_TOL: f64 = 1e-4;

/// Complete certified output of [`segment`].
#[derive(Debug, Clone, PartialEq)]
pub struct SegmentationReport {
    /// Seed recorded for deterministic D2 replay.
    pub seed: u64,
    /// Total input points.
    pub total_points: usize,
    /// Certified primitives extracted in extraction order.
    pub segments: Vec<CertifiedSegment>,
    /// Sorted indices of points not assigned to any certified primitive (outliers / freeform).
    pub unassigned: Vec<usize>,
    /// Proposed segments rejected by `fid-fit` certification (never silently dropped).
    pub rejected: Vec<RejectedProposal>,
    /// Domain-tagged `FIDSEG01` SHA-256 digest of all certified `fid-fit` results (features,
    /// residuals, stats, diagnostics, algorithm IDs), point assignments, unassigned indices, and
    /// rejection audit metadata.
    pub digest: Digest,
}

impl SegmentationReport {
    /// Fraction of input points assigned to a certified primitive, in `[0, 1]`.
    pub fn assigned_fraction(&self) -> f64 {
        if self.total_points == 0 {
            0.0
        } else {
            let assigned = self.total_points.saturating_sub(self.unassigned.len());
            (assigned as f64) / (self.total_points as f64)
        }
    }
}

fn compute_report_digest(
    seed: u64,
    total_points: usize,
    segments: &[CertifiedSegment],
    unassigned: &[usize],
    rejected: &[RejectedProposal],
) -> Result<Digest, SegmentError> {
    let mut h = Sha256::new();
    h.update(DIGEST_TAG);
    h.update(&seed.to_le_bytes());
    h.update(&(total_points as u64).to_le_bytes());
    h.update(&(segments.len() as u64).to_le_bytes());
    for seg in segments {
        let fit_bytes = encode(&seg.fit).map_err(|_| SegmentError::AllocationFailed)?;
        h.update(&(fit_bytes.len() as u64).to_le_bytes());
        h.update(&fit_bytes);
        h.update(&(seg.point_indices.len() as u64).to_le_bytes());
        for &idx in &seg.point_indices {
            h.update(&(idx as u64).to_le_bytes());
        }
    }
    h.update(&(unassigned.len() as u64).to_le_bytes());
    for &idx in unassigned {
        h.update(&(idx as u64).to_le_bytes());
    }
    h.update(&(rejected.len() as u64).to_le_bytes());
    for rej in rejected {
        h.update(&(rej.round as u64).to_le_bytes());
        h.update(&(rej.primitive.len() as u64).to_le_bytes());
        h.update(rej.primitive.as_bytes());
        h.update(&(rej.proposed_inliers as u64).to_le_bytes());
        h.update(&(rej.reason.len() as u64).to_le_bytes());
        h.update(rej.reason.as_bytes());
    }
    Ok(Digest::from_bytes(h.finish()))
}

/// Automatically segments `points` into certified geometric primitives (`Plane`, `Sphere`,
/// `Cylinder`, `Cone`) using a Philox-seeded RANSAC proposer followed by mandatory `D0` `fid-fit`
/// certification.
pub fn segment(
    points: &[V3],
    normals: Option<&[V3]>,
    params: &SegmentParams,
    seed: u64,
) -> Result<SegmentationReport, SegmentError> {
    validate_params(params)?;
    let n = points.len();
    if n == 0 {
        return Err(SegmentError::EmptyInput);
    }
    if u32::try_from(n).is_err() {
        return Err(SegmentError::OutOfRange { field: "points.len" });
    }
    if n < params.min_segment_points {
        return Err(SegmentError::TooFewPoints { count: n, min_required: params.min_segment_points });
    }

    let mut xs = Vec::new();
    let mut ys = Vec::new();
    let mut zs = Vec::new();
    xs.try_reserve_exact(n).map_err(|_| SegmentError::AllocationFailed)?;
    ys.try_reserve_exact(n).map_err(|_| SegmentError::AllocationFailed)?;
    zs.try_reserve_exact(n).map_err(|_| SegmentError::AllocationFailed)?;
    for &p in points {
        if !finite3(p) {
            return Err(SegmentError::NanInput { field: "points" });
        }
        if p[0].abs() > COORD_LIMIT || p[1].abs() > COORD_LIMIT || p[2].abs() > COORD_LIMIT {
            return Err(SegmentError::OutOfRange { field: "points" });
        }
        xs.push(p[0]);
        ys.push(p[1]);
        zs.push(p[2]);
    }

    let normalized_normals: Option<Vec<V3>> = match normals {
        None => None,
        Some(ns) => {
            if ns.len() != n {
                return Err(SegmentError::InvalidNormals { index: ns.len(), detail: "length mismatch with points" });
            }
            let mut unit_ns = Vec::new();
            unit_ns.try_reserve_exact(n).map_err(|_| SegmentError::AllocationFailed)?;
            for (i, &nv) in ns.iter().enumerate() {
                if !finite3(nv) {
                    return Err(SegmentError::NanInput { field: "normals" });
                }
                let Ok(len) = norm3_scaled(nv) else {
                    return Err(SegmentError::InvalidNormals { index: i, detail: "normal is not unit length" });
                };
                if !len.is_finite() || (len - 1.0).abs() > CALLER_NORMAL_TOL {
                    return Err(SegmentError::InvalidNormals { index: i, detail: "normal is not unit length" });
                }
                let u = [nv[0] / len, nv[1] / len, nv[2] / len];
                if !finite3(u) {
                    return Err(SegmentError::InvalidNormals { index: i, detail: "normal is not unit length" });
                }
                unit_ns.push(u);
            }
            Some(unit_ns)
        }
    };

    let buf = PointBuffer { x: xs, y: ys, z: zs };
    let tree = PointTree::build(&buf, 1).map_err(SegmentError::Index)?;
    let geom = estimate_local_geometry(points, normalized_normals.as_deref(), &tree, &buf, params.k_neighbors)?;

    let mut unassigned: Vec<usize> = Vec::new();
    unassigned.try_reserve_exact(n).map_err(|_| SegmentError::AllocationFailed)?;
    unassigned.extend(0..n);

    let mut unassigned_mask: Vec<bool> = Vec::new();
    unassigned_mask.try_reserve_exact(n).map_err(|_| SegmentError::AllocationFailed)?;
    unassigned_mask.resize(n, true);

    let mut segments: Vec<CertifiedSegment> = Vec::new();
    let mut rejected: Vec<RejectedProposal> = Vec::new();

    // Allow a small bounded number of consecutive rejected rounds before halting.
    let mut consecutive_rejects = 0usize;
    let max_consecutive_rejects = 3usize;
    let mut round = 0usize;
    let max_total_rounds = params.max_segments.saturating_mul(2).saturating_add(4);

    while segments.len() < params.max_segments
        && unassigned.len() >= params.min_segment_points
        && round < max_total_rounds
    {
        let prop_opt =
            propose_best_segment(points, &geom, &unassigned, &unassigned_mask, &tree, &buf, params, seed, round)?;
        let Some(prop) = prop_opt else {
            break;
        };

        let cert_seed = seed.wrapping_add((round as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15));
        match certify_proposal(&prop, points, &geom, &unassigned, &tree, &buf, params, cert_seed, round)? {
            CertOutcome::Certified(seg) => {
                consecutive_rejects = 0;
                for &idx in &seg.point_indices {
                    unassigned_mask[idx] = false;
                }
                unassigned.retain(|&idx| unassigned_mask[idx]);
                segments.try_reserve(1).map_err(|_| SegmentError::AllocationFailed)?;
                segments.push(*seg);
            }
            CertOutcome::Rejected(rej) => {
                rejected.try_reserve(1).map_err(|_| SegmentError::AllocationFailed)?;
                rejected.push(rej);
                consecutive_rejects += 1;
                if consecutive_rejects >= max_consecutive_rejects {
                    break;
                }
            }
        }
        round += 1;
    }

    let digest = compute_report_digest(seed, n, &segments, &unassigned, &rejected)?;
    Ok(SegmentationReport { seed, total_points: n, segments, unassigned, rejected, digest })
}
