//! Metrology Maven native desktop studio host library (`D-070`).
//!
//! Composes `fid-shell` (`DockHost`, `ElementTreePanel`, `ResultsPanel`, `PaletteIndex`/
//! `CommandPalette`, `ThemeRuntime`, `PackageLockedStatusGuard`, 4 WCAG/APCA themes × 6 UI scales,
//! built-in layouts, headless panel renderer, `audit-ui` matrix exporter), `DesktopViewportHost`
//! (`ExternalViewportSurface` + persistent `fid-render` Studio GGX / OKLab SSAO + `fid-render-oracle`
//! deterministic CPU fallback), multi-format STL/OBJ/PLY/LAS/E57/STEP-AP242-PMI/glTF/GLB/OFF
//! geometry ingest, deterministic `D0` metrology evaluation (`fid-fit`, `fid-gps`, `fid-num`,
//! `fid-kdec`, `fid-pmi-plan`), and `fid-pkg` Result Package generation & offline verification.
//!
//! Strictly `#![forbid(unsafe_code)]`, Rust `1.89` MSRV, zero advisory ignores, zero `unwrap`/`expect`/`panic`.

#![forbid(unsafe_code)]

pub mod cli;
pub mod error;
pub mod ingest;
pub mod session;
pub mod viewport;
pub mod window;

pub use cli::{dispatch_cli, run_cli, run_repl};
pub use error::DesktopError;
pub use ingest::{
    demo_aerospace_bracket, import_geometry_bytes, import_geometry_file, GeometryFormat, ImportedGeometry,
    MAX_IMPORT_BYTES, MAX_IMPORT_POINTS,
};
pub use session::{verify_package_bytes, DesktopSession, EvaluatedChar, InspectionOutput, ShellFrameOutput};
pub use viewport::{
    build_scene, build_view_state, encode_rgba_png, render_viewport, DesktopViewportHost, LiveFrame, ViewPreset,
    ViewportRenderConfig, ViewportRenderOutput,
};
pub use window::{
    pack_rgba_to_xrgb, run_headless_window_smoke, run_native_window, OrbitCamera, WindowAction, WindowConfig,
    WindowRunSummary, WindowSessionState, WindowSmokeReport,
};
