//! `fid-spike-gpui` — Metrology Maven `D-055` / `D-057` GPUI toolkit gate spike (`VIZ.SHELL.SPKGPUI`).
//!
//! Throwaway `viewer`-layer spike crate (never linked by product crates, never depending on
//! `fid-spike-ui` or `fid-northstar`) proving:
//! - **AC-1:** [`ExternalViewportSurface`] over `fid-render` with dirty-keyed caching
//!   (`render_3d_passes == 0` over 100 UI-only scroll/filter frames, `interactive_readbacks == 0`).
//! - **AC-2:** Self-contained `fixtures/viz/tree-10k` (C6 `UntrustedText`) and
//!   `fixtures/viz/char-table-100k` (exact `Dec`, `"0.0500"` verbatim, frozen columns, keyboard-only).
//! - **AC-3:** Cross-platform headless GPUI AccessKit tree (`window.debug_a11y_tree_json()` +
//!   `accesskit::TreeUpdate`) exposing `Tree`, `TreeItem`, `Table`, `RowHeader`, `ColumnHeader`, `Cell`.
//! - **AC-4:** 4 themes × 4 scales RGBA8 + layout + AccessKit + Machado CVD artifact export
//!   audited out-of-process by `fid-northstar audit-ui --require-matrix`.
//! - **AC-5:** Clean `cargo deny check` & `fid-xtask::deny_scope` isolation + `REPORT-GPUI.md`.

#![forbid(unsafe_code)]

pub mod error;
pub mod export;
pub mod gpui_view;
pub mod headless_platform;
pub mod panel;
pub mod software_renderer;
pub mod table100k;
pub mod text_raster;
pub mod theme;
pub mod tree10k;
pub mod viewport;

pub use error::GpuiSpikeError;
pub use panel::PanelUi;
pub use viewport::{
    CameraState, ExternalViewportSurface, FidRenderViewport, PresentedFrame, ProbeOutcome, ViewportKey, ViewportMetrics,
};
