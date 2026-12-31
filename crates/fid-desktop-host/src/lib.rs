//! Metrology Maven native desktop studio host library (`D-070`, `D-073` Wave 3).
//!
//! Composes `fid-shell`, persistent `DesktopViewportHost` (`fid-render` Studio GGX / OKLab SSAO +
//! `fid-render-oracle` CPU fallback), real `D0` Scan-to-CAD alignment & signed deviation
//! (`fid-align-solve`, `fid-scan-cmp`, `fid-geo-dist`, `fid-geo-index`), Championship antialiased
//! Geist HUD (`hud`), multi-format STL/OBJ/PLY/LAS/E57/STEP-AP242-PMI/glTF/GLB/OFF/XYZ/CSV
//! geometry ingest, deterministic `D0` metrology evaluation (`fid-fit`, `fid-gps`, `fid-num`,
//! `fid-kdec`, `fid-pmi-plan`), and `fid-pkg` Result Package generation & offline verification.
//!
//! Strictly `#![forbid(unsafe_code)]`, Rust `1.89` MSRV, zero advisory ignores, zero `unwrap`/`expect`/`panic`.

#![forbid(unsafe_code)]

pub mod cli;
pub mod compare;
pub mod error;
pub mod hud;
pub mod ingest;
pub mod session;
pub mod share_html;
pub mod viewport;
pub mod window;

pub use cli::{dispatch_cli, run_cli, run_repl};
pub use compare::{
    assign_compare_roles, build_stepped_housing_sample, classify_deviation, compare_scan_to_cad,
    compare_scan_to_cad_with_options, deterministic_sample_indices, is_clipped_by_planes, signed_dev_srgb,
    srgb8_to_linear, srgb_to_linear_rgb, step_tolerance_um, suggest_matching_units, tol_um_to_m, unit_to_metres,
    validate_tol_um, CompareOptions, CompareStage, ComparisonSummary, DevZone, EvaluatedPoint, ScanComparison,
    VerdictKind, DEFAULT_TOL_UM, MAX_COMPARE_POINTS, MAX_PARTIAL_SCALE_RATIO, MAX_TOL_UM, MIN_COMPARE_POINTS,
    MIN_TOL_UM, TOLERANCE_STEPS_UM,
};
pub use error::DesktopError;
pub use hud::{
    championship_tokens, paint_championship_hud, paint_championship_hud_from_raw, pick_compare_point, project_point_3d,
    ChampionshipTokens, HudClickAction, HudHitbox, HudPaintOutput, HudRenderInput, PendingUnitsView, Rect,
};
pub use ingest::{
    demo_aerospace_bracket, import_geometry_bytes, import_geometry_bytes_with_explicit_unit, import_geometry_file,
    weld_triangles_1nm, GeometryFormat, ImportedGeometry, IndexedMesh, MAX_IMPORT_BYTES, MAX_IMPORT_POINTS,
};
pub use session::{verify_package_bytes, DesktopSession, EvaluatedChar, InspectionOutput, ShellFrameOutput};
pub use share_html::{
    build_comparison_share_html, build_single_share_html, ShareHtmlOutput, MAX_SHARE_PTS, MAX_SHARE_TRIS,
};
pub use viewport::{
    build_comparison_scene, build_comparison_scene_scaled, build_scene, build_view_state, encode_rgba_png,
    render_viewport, DesktopViewportHost, LiveFrame, ViewPreset, ViewportRenderConfig, ViewportRenderOutput,
};
pub use window::{
    pack_rgba_to_xrgb, run_headless_window_smoke, run_headless_window_smoke_with_html, run_native_window, OrbitCamera,
    WindowAction, WindowConfig, WindowRunSummary, WindowSessionState, WindowSmokeReport, WorkerCompletion,
};
