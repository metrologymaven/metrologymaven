//! Metrology Maven platform support (spec node `PLAT`). Layer `tool` in `layers.toml`.
//!
//! - [`matrix`]: the support matrix schema, validator and tier lookup (`PLAT.MATRIX.FILE`),
//!   re-exported from crate `fid-platform-core` (below the tool layer, for `PLAT.DOCTOR.LOOKUP`).
//! - [`hw_profile`]: the hardware profile file schema and validator (`PLAT.HW.PROFILE`),
//!   re-exported from crate `fid-platform-core`.
//! - [`bench_schema`]: the benchmark suite manifest and result document schemas, their
//!   validators and the result JSON Schema export (`PLAT.HW.SCHEMA`).
//! - [`ci`]: the platform CI job list and its release gate (`PLAT.MATRIX.CI`).
//! - [`kiosk_display`]: the reference kiosk display file, its validator and derived pixel
//!   density (`PLAT.DEPLOY.KIOSK.DISPLAY`).
//! - [`gpu_policy`]: the GPU backend policy and known-bad driver list files, their validators
//!   and the known-bad lookup (`PLAT.GPU.POLICY`), re-exported from crate `fid-gpu-policy`
//!   (below the tool layer), plus the support-matrix cross-check.
//! - [`peruser_layout`]: the per-user install layout and allowed write locations file, its
//!   validator, template expansion and the write check (`PLAT.DEPLOY.NOADMIN.LAYOUT`).
//! - [`install_manifest`]: the offline bundle listing and install manifest formats, their
//!   readers, writers and JSON Schema export, and the bundle check
//!   (`PLAT.DEPLOY.OFFLINE.BUNDLE`), re-exported from crate `fid-install`.
//! - [`page`]: the generated support matrix page and its `--check` comparison
//!   (`PLAT.MATRIX.PAGE`).
//! - [`os_eol`]: OS end-of-support list, 90-day warning and demotion check
//!   (`PLAT.MATRIX.POLICY.EOL`).
//! - [`matrix_policy`]: Tier 1 rolling window and two-RC promotion checks
//!   (`PLAT.MATRIX.POLICY.ROWS`).

pub mod bench_compare;
pub mod bench_schema;
pub mod ci;
pub mod gpu_policy;
pub mod kiosk_display;
pub mod matrix_policy;
pub mod os_eol;
pub mod page;
pub mod peruser_layout;
pub mod plat_hw_suite;
pub mod ref_machines;

pub use fid_install::install_manifest;
pub use fid_platform_core::{hw_profile, matrix};
