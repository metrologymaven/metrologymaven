#![forbid(unsafe_code)]

//! Industrial X-Ray Computed Tomography (CT) volumetric metrology kernel (`fid-ct-voxel`,
//! `kernel` layer, KNP-1, `D0`).
//!
//! Pure Rust, `f64` SI metres, zero `unsafe`, zero panics, zero third-party dependencies,
//! bit-identical across x86-64, ARM64, and `wasm32`:
//!
//! - [`grid`]: [`VoxelGrid`] anisotropic 3D attenuation volume with exact trilinear and $C^1$
//!   tricubic Catmull-Rom continuous field + analytical gradient evaluation and `D0` FIPS 180-4
//!   SHA-256 content digests.
//! - [`threshold`]: deterministic Otsu and VDI/VDE 2630 global ISO-50 modal thresholding plus
//!   local-gradient safeguarded Newton-Raphson / bisection sub-voxel surface refinement.
//! - [`marching_cubes`]: watertight, manifold, outward-oriented **Kuhn 6-Tetrahedra Marching
//!   Tetrahedra** isosurface extraction into certified [`fid_geo_types::Mesh`] (`closed == true`,
//!   `oriented == true`, zero boundary / non-manifold edges) with optional sub-voxel projection.
//! - [`wall_thickness`]: volumetric inward ray-cast wall thickness metrology with opposite-wall
//!   Newton/bisection root finding and deterministic percentile statistics.
//! - [`porosity`]: iterative (non-recursive) 6-/26-connected exterior air classification and
//!   enclosed internal void/porosity cataloguing with equivalent spherical diameter, weighted
//!   centroid, AABB, exposed area, and Wadell sphericity.

pub mod error;
pub mod grid;
pub mod marching_cubes;
pub mod porosity;
pub mod threshold;
pub mod wall_thickness;

pub use error::CtVoxelError;
pub use grid::{InterpolationMode, VoxelGrid, DEFAULT_MAX_VOXELS, DIGEST_TAG, DIGEST_VERSION};
pub use marching_cubes::{extract_isosurface_mesh, IsosurfaceOptions, IsosurfaceResult, DEFAULT_MAX_VERTICES};
pub use porosity::{analyse_porosity, Connectivity, PoreSpec, PorosityOptions, PorosityReport};
pub use threshold::{
    iso50_threshold, iso50_threshold_with_bins, otsu_threshold, refine_surface_point, Iso50Result, RefinedSurfacePoint,
    SubvoxelConfig, DEFAULT_HISTOGRAM_BINS, MAX_HISTOGRAM_BINS,
};
pub use wall_thickness::{
    measure_mesh_wall_thickness, measure_points_wall_thickness, WallThicknessOptions, WallThicknessReport,
};
