//! Mandatory deterministic `D0` kernel certification (`fid-fit`) for every proposed segment.
//!
//! Strictly enforces `CONSTITUTION C1` and `D-049`: RANSAC proposals are never values of record.
//! Every candidate segment is fitted and certified via `fid-fit` (`PlaneLs`, `SphereLs`,
//! `CylinderLs`, `ConeLs`), checked against Occam anti-degeneracy rules and `SegmentParams`
//! geometric bounds (radius / cone half-angle), and re-collected once against the certified
//! `FittedFeature` with re-applied Occam & bounds checks.

use fid_fit::contract::{Fit, FitParams, FitResult, FittedFeature, Method, PointsView};
use fid_fit::ls_cone::ConeLs;
use fid_fit::ls_cyl::CylinderLs;
use fid_fit::ls_lin::PlaneLs;
use fid_fit::ls_rnd::{default_params as rnd_default_params, SphereLs};
use fid_geo_index::PointTree;
use fid_geo_types::PointBuffer;
use fid_num::f;

use crate::error::{RejectedProposal, SegmentError};
use crate::geom::{PrimitiveKind, PrimitiveModel, V3};
use crate::normals::LocalGeometry;
use crate::params::SegmentParams;
use crate::propose::{collect_inliers, largest_connected_component, ProposedSegment};

/// A certified geometric primitive segment extracted from a scan cloud.
#[derive(Debug, Clone, PartialEq)]
pub struct CertifiedSegment {
    /// Certified primitive family (`Plane`, `Sphere`, `Cylinder`, `Cone`).
    pub kind: PrimitiveKind,
    /// Deterministic `D0` `fid-fit` result (canonical `FittedFeature`, per-point residuals,
    /// `ResidualStats`, `FitDiagnostics`, and `AlgorithmId`).
    pub fit: FitResult,
    /// Sorted indices into the original input `points` slice belonging to this segment (matching
    /// the point order of `fit.residuals`).
    pub point_indices: Vec<usize>,
}

/// Outcome of attempting to certify one proposed segment.
pub(crate) enum CertOutcome {
    Certified(Box<CertifiedSegment>),
    Rejected(RejectedProposal),
}

fn clone_indices(src: &[usize]) -> Result<Vec<usize>, SegmentError> {
    let mut out = Vec::new();
    out.try_reserve_exact(src.len()).map_err(|_| SegmentError::AllocationFailed)?;
    out.extend_from_slice(src);
    Ok(out)
}

fn pack_xyz(points: &[V3], indices: &[usize]) -> Result<Vec<f64>, SegmentError> {
    let cap = indices.len().checked_mul(3).ok_or(SegmentError::OutOfRange { field: "xyz_len" })?;
    let mut xyz = Vec::new();
    xyz.try_reserve_exact(cap).map_err(|_| SegmentError::AllocationFailed)?;
    for &i in indices {
        let p = points[i];
        xyz.push(p[0]);
        xyz.push(p[1]);
        xyz.push(p[2]);
    }
    Ok(xyz)
}

fn run_fid_fit(kind: PrimitiveKind, xyz: &[f64], seed: u64) -> Result<FitResult, String> {
    let view = PointsView::new(xyz, None).map_err(|e| format!("{e}"))?;
    let ls_params = FitParams::new(Method::LeastSquares);
    match kind {
        PrimitiveKind::Plane => PlaneLs.fit(&view, &ls_params, None).map_err(|e| format!("{e}")),
        PrimitiveKind::Sphere => SphereLs.fit(&view, &rnd_default_params(), None).map_err(|e| format!("{e}")),
        PrimitiveKind::Cylinder => CylinderLs.fit(&view, &ls_params, Some(seed)).map_err(|e| format!("{e}")),
        PrimitiveKind::Cone => ConeLs.fit(&view, &ls_params, Some(seed)).map_err(|e| format!("{e}")),
    }
}

fn max_abs_residual(fit: &FitResult) -> Option<f64> {
    if !fit.stats.max.is_finite() || !fit.stats.min.is_finite() {
        return None;
    }
    f::total_max(fit.stats.max.abs(), fit.stats.min.abs()).ok()
}

fn fit_within_tolerances(fit: &FitResult, distance_tol: f64, max_certified_residual: f64) -> bool {
    let Some(max_abs) = max_abs_residual(fit) else {
        return false;
    };
    fit.stats.rms.is_finite() && fit.stats.rms <= distance_tol && max_abs <= max_certified_residual
}

/// Checks `SegmentParams` geometric bounds (radius / cone half-angle) on a certified `FittedFeature`.
fn feature_within_bounds(feat: &FittedFeature, params: &SegmentParams) -> bool {
    match *feat {
        FittedFeature::Plane { .. } => true,
        FittedFeature::Sphere { r, .. } | FittedFeature::Cylinder { r, .. } => {
            r.is_finite() && r >= params.min_radius && r <= params.max_radius
        }
        FittedFeature::Cone { half_angle, .. } => {
            half_angle.is_finite()
                && half_angle >= params.min_cone_half_angle_rad
                && half_angle <= params.max_cone_half_angle_rad
        }
        _ => false,
    }
}

fn fit_is_certified(fit: &FitResult, params: &SegmentParams) -> bool {
    fit_within_tolerances(fit, params.distance_tol, params.max_certified_residual)
        && feature_within_bounds(&fit.feature, params)
}

/// Runs Occam anti-degeneracy checks (`PlaneLs` before curved primitives; `CylinderLs` before
/// `ConeLs`, each strictly obeying both residual tolerances and `SegmentParams` bounds), falling
/// back to fitting `kind` directly.
fn fit_with_occam(
    kind: PrimitiveKind,
    xyz: &[f64],
    params: &SegmentParams,
    seed: u64,
) -> Result<(PrimitiveKind, FitResult), String> {
    // 1) Never certify a curved primitive on a flat planar patch if `PlaneLs` already explains
    //    the exact same inliers within tolerances.
    if kind != PrimitiveKind::Plane && params.enabled.planes {
        if let Ok(plane_fit) = run_fid_fit(PrimitiveKind::Plane, xyz, seed) {
            if fit_is_certified(&plane_fit, params) {
                return Ok((PrimitiveKind::Plane, plane_fit));
            }
        }
    }
    // 2) Never certify a Cone on a cylindrical patch if `CylinderLs` already explains it within
    //    both residual tolerances and `[min_radius, max_radius]`.
    if kind == PrimitiveKind::Cone && params.enabled.cylinders {
        if let Ok(cyl_fit) = run_fid_fit(PrimitiveKind::Cylinder, xyz, seed) {
            if fit_is_certified(&cyl_fit, params) {
                return Ok((PrimitiveKind::Cylinder, cyl_fit));
            }
        }
    }
    let fit = run_fid_fit(kind, xyz, seed)?;
    Ok((kind, fit))
}

fn describe_rejection(fit: &FitResult, params: &SegmentParams) -> (&'static str, String) {
    if !fit_within_tolerances(fit, params.distance_tol, params.max_certified_residual) {
        let max_abs = max_abs_residual(fit).unwrap_or(f64::NAN);
        (
            "residual_exceeded",
            format!(
                "rms={:.3e} m, max_abs={:.3e} m exceeded tolerances ({:.3e} m, {:.3e} m)",
                fit.stats.rms, max_abs, params.distance_tol, params.max_certified_residual
            ),
        )
    } else {
        let detail = match fit.feature {
            FittedFeature::Sphere { r, .. } | FittedFeature::Cylinder { r, .. } => {
                format!("certified radius {r:.3e} m outside [{:.3e}, {:.3e}] m", params.min_radius, params.max_radius)
            }
            FittedFeature::Cone { half_angle, .. } => format!(
                "certified cone half-angle {half_angle:.3e} rad outside [{:.3e}, {:.3e}] rad",
                params.min_cone_half_angle_rad, params.max_cone_half_angle_rad
            ),
            _ => "certified feature outside configured bounds".to_owned(),
        };
        ("bounds_exceeded", detail)
    }
}

/// Certifies a proposed segment through `fid-fit`, applying Occam anti-degeneracy checks,
/// `SegmentParams` geometric bounds enforcement, and one post-fit inlier re-collection +
/// re-certification pass.
#[allow(clippy::too_many_arguments)]
pub(crate) fn certify_proposal(
    proposal: &ProposedSegment,
    points: &[V3],
    geom: &[LocalGeometry],
    unassigned: &[usize],
    tree: &PointTree,
    buf: &PointBuffer,
    params: &SegmentParams,
    seed: u64,
    round: usize,
) -> Result<CertOutcome, SegmentError> {
    let init_kind = proposal.model.kind();
    let indices = clone_indices(&proposal.inliers)?;

    if indices.len() < params.min_segment_points || indices.len() < init_kind.min_fit_points() {
        return Ok(CertOutcome::Rejected(RejectedProposal {
            round,
            primitive: init_kind.slug(),
            proposed_inliers: indices.len(),
            reason: "too_few_inliers",
            detail: "fewer inliers than minimum required for certification".to_owned(),
        }));
    }

    let xyz0 = pack_xyz(points, &indices)?;
    let (kind, fit1) = match fit_with_occam(init_kind, &xyz0, params, seed) {
        Ok(pair) => pair,
        Err(detail) => {
            return Ok(CertOutcome::Rejected(RejectedProposal {
                round,
                primitive: init_kind.slug(),
                proposed_inliers: indices.len(),
                reason: "fit_failed",
                detail,
            }));
        }
    };

    // Re-collect inliers against the certified `FittedFeature` to recover boundary/near-seed
    // points missed by the minimal RANSAC sample, then re-certify once with full Occam + bounds
    // verification.
    let cos_normal_tol = f::cos(params.normal_tol_rad).map_err(SegmentError::Numeric)?;
    if let Some(cert_model) = PrimitiveModel::from_fitted(&fit1.feature)? {
        let (mut refined, _) =
            collect_inliers(&cert_model, points, geom, unassigned, params.distance_tol, cos_normal_tol)?;
        if let Some(conn_r) = params.connectivity_radius {
            refined = largest_connected_component(&refined, points, tree, buf, conn_r)?;
        }
        if refined.len() >= params.min_segment_points && refined.len() >= kind.min_fit_points() && refined != indices {
            let xyz_ref = pack_xyz(points, &refined)?;
            if let Ok((kind2, fit2)) = fit_with_occam(kind, &xyz_ref, params, seed) {
                if fit_is_certified(&fit2, params) {
                    return Ok(CertOutcome::Certified(Box::new(CertifiedSegment {
                        kind: kind2,
                        fit: fit2,
                        point_indices: refined,
                    })));
                }
            }
        }
    }

    if !fit_is_certified(&fit1, params) {
        let (reason, detail) = describe_rejection(&fit1, params);
        return Ok(CertOutcome::Rejected(RejectedProposal {
            round,
            primitive: kind.slug(),
            proposed_inliers: indices.len(),
            reason,
            detail,
        }));
    }

    Ok(CertOutcome::Certified(Box::new(CertifiedSegment { kind, fit: fit1, point_indices: indices })))
}
