//! Configuration parameters and fail-closed validation for automatic scan segmentation.

use core::f64::consts::{FRAC_PI_2, PI};

use fid_geo_index::COORD_LIMIT;

use crate::error::SegmentError;

/// Maximum accepted RANSAC iterations per round.
pub const MAX_RANSAC_ITERATIONS: u64 = 200_000;
/// Maximum accepted segments extracted in one call.
pub const MAX_SEGMENTS_LIMIT: usize = 256;

/// Which primitive families the proposer may generate and certify.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EnabledPrimitives {
    pub planes: bool,
    pub spheres: bool,
    pub cylinders: bool,
    pub cones: bool,
}

impl Default for EnabledPrimitives {
    fn default() -> Self {
        Self { planes: true, spheres: true, cylinders: true, cones: true }
    }
}

/// Parameters controlling [`crate::segment`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SegmentParams {
    /// Maximum orthogonal point-to-surface inlier distance, metres (default `5e-4`, i.e. 0.5 mm).
    pub distance_tol: f64,
    /// Maximum allowed `max_abs` residual after `fid-fit` certification, metres (default `1e-3`).
    pub max_certified_residual: f64,
    /// Maximum angular deviation between local normal and model normal, radians (default 15 deg).
    pub normal_tol_rad: f64,
    /// k-nearest neighbors used for local PCA normal estimation (default `16`, range `6..=64`).
    pub k_neighbors: usize,
    /// Minimum points required to form a segment (default `25`, must be `>= 6`).
    pub min_segment_points: usize,
    /// Maximum number of segments to extract (default `32`, range `1..=256`).
    pub max_segments: usize,
    /// Fixed Philox-seeded RANSAC draws per extraction round (default `1_500`).
    pub ransac_iterations: u64,
    /// Minimum accepted sphere/cylinder radius, metres (default `1e-4`).
    pub min_radius: f64,
    /// Maximum accepted sphere/cylinder radius, metres (default `10.0`).
    pub max_radius: f64,
    /// Minimum accepted cone half-angle, radians (default 5 degrees).
    pub min_cone_half_angle_rad: f64,
    /// Maximum accepted cone half-angle, radians (default 80 degrees).
    pub max_cone_half_angle_rad: f64,
    /// Optional Euclidean BFS connectivity radius (metres) used to keep only the largest
    /// spatially connected inlier component per segment (separates coplanar pads and removes
    /// distant phantom intersections of infinite primitives).
    pub connectivity_radius: Option<f64>,
    /// Enabled primitive families (default: Plane, Sphere, Cylinder, Cone).
    pub enabled: EnabledPrimitives,
}

impl Default for SegmentParams {
    fn default() -> Self {
        Self {
            distance_tol: 5e-4,
            max_certified_residual: 1e-3,
            normal_tol_rad: 15.0 * (PI / 180.0),
            k_neighbors: 16,
            min_segment_points: 25,
            max_segments: 32,
            ransac_iterations: 1_500,
            min_radius: 1e-4,
            max_radius: 10.0,
            min_cone_half_angle_rad: 5.0 * (PI / 180.0),
            max_cone_half_angle_rad: 80.0 * (PI / 180.0),
            connectivity_radius: None,
            enabled: EnabledPrimitives::default(),
        }
    }
}

/// Validates all [`SegmentParams`] fields fail-closed.
pub fn validate_params(params: &SegmentParams) -> Result<(), SegmentError> {
    if !params.distance_tol.is_finite() || params.distance_tol <= 0.0 || params.distance_tol > COORD_LIMIT {
        return Err(SegmentError::InvalidParams {
            field: "distance_tol",
            detail: "must be finite and in (0, COORD_LIMIT]",
        });
    }
    if !params.max_certified_residual.is_finite() || params.max_certified_residual < params.distance_tol {
        return Err(SegmentError::InvalidParams {
            field: "max_certified_residual",
            detail: "must be finite and >= distance_tol",
        });
    }
    if !params.normal_tol_rad.is_finite() || !(0.0..=PI).contains(&params.normal_tol_rad) {
        return Err(SegmentError::InvalidParams { field: "normal_tol_rad", detail: "must be in [0, pi]" });
    }
    if params.k_neighbors < 6 || params.k_neighbors > 64 {
        return Err(SegmentError::InvalidParams { field: "k_neighbors", detail: "must be in 6..=64" });
    }
    if params.min_segment_points < 6 {
        return Err(SegmentError::InvalidParams { field: "min_segment_points", detail: "must be >= 6" });
    }
    if params.max_segments == 0 || params.max_segments > MAX_SEGMENTS_LIMIT {
        return Err(SegmentError::InvalidParams { field: "max_segments", detail: "must be in 1..=256" });
    }
    if params.ransac_iterations == 0 || params.ransac_iterations > MAX_RANSAC_ITERATIONS {
        return Err(SegmentError::InvalidParams { field: "ransac_iterations", detail: "must be in 1..=200000" });
    }
    if !params.min_radius.is_finite() || params.min_radius <= 0.0 {
        return Err(SegmentError::InvalidParams { field: "min_radius", detail: "must be finite and > 0" });
    }
    if !params.max_radius.is_finite() || params.max_radius <= params.min_radius {
        return Err(SegmentError::InvalidParams { field: "max_radius", detail: "must be finite and > min_radius" });
    }
    if !params.min_cone_half_angle_rad.is_finite()
        || !params.max_cone_half_angle_rad.is_finite()
        || params.min_cone_half_angle_rad <= 0.0
        || params.max_cone_half_angle_rad <= params.min_cone_half_angle_rad
        || params.max_cone_half_angle_rad >= FRAC_PI_2
    {
        return Err(SegmentError::InvalidParams {
            field: "cone_half_angle",
            detail: "must satisfy 0 < min < max < pi/2",
        });
    }
    if let Some(r) = params.connectivity_radius {
        if !r.is_finite() || r <= 0.0 || r > COORD_LIMIT {
            return Err(SegmentError::InvalidParams {
                field: "connectivity_radius",
                detail: "must be finite and in (0, COORD_LIMIT]",
            });
        }
    }
    if !(params.enabled.planes || params.enabled.spheres || params.enabled.cylinders || params.enabled.cones) {
        return Err(SegmentError::InvalidParams { field: "enabled", detail: "at least one primitive must be enabled" });
    }
    Ok(())
}
