//! Application dock tree, window host, panel registration, role layouts, status bar provenance strip, and `panels.json` / `layouts.json` catalogue exports.

pub mod host;
pub mod layout;
pub mod rail;
pub mod statbar;

pub use host::{
    demo_panel_metas, DialogSpec, DockHost, DockSnapshotPlan, DockTree, FloatingWindow, MenuEntry, PanelHost,
    RedockMode, SplitAxis, WindowId, WindowRect, DEMO_PANEL_RESULTS, DEMO_PANEL_TREE, DEMO_PANEL_VIEWPORT,
};
pub use layout::{
    adapt_dock_state, built_in_layouts, export_layouts_json, ApplyLayoutResult, DockState, LayoutCatalog, LayoutId,
    LayoutName, LayoutOrigin, LayoutRecord, LayoutRuntime, LayoutSummary, ListLayoutsResult, MonitorSpec, PlannedApply,
    PlannedSave, PrimaryWindowGeometry, SaveLayoutResult, SavedFloatingWindow, ScreenConfig, ScreenFingerprint,
    BUILTIN_LAYOUT_INSPECTOR, BUILTIN_LAYOUT_PROGRAMMER, BUILTIN_LAYOUT_REVIEWER, DEFAULT_MONITOR_SCALE_BPS,
    LAYOUTS_FORMAT_ID, LAYOUTS_FORMAT_VERSION, MAX_FLOATING_WINDOWS, MAX_LAYOUT_ID_BYTES, MAX_LAYOUT_JSON_BYTES,
    MAX_LAYOUT_JSON_DEPTH, MAX_LAYOUT_NAME_BYTES, MAX_LAYOUT_NAME_CHARS, MAX_LAYOUT_PANELS, MAX_MONITORS,
    MAX_MONITOR_DIM, MAX_MONITOR_SCALE_BPS, MAX_USER_LAYOUTS, MIN_FLOATING_FIT_HEIGHT, MIN_FLOATING_FIT_WIDTH,
    MIN_MONITOR_SCALE_BPS, VIEW_APPLY_LAYOUT_CMD, VIEW_LIST_LAYOUTS_CMD, VIEW_SAVE_LAYOUT_CMD,
};
pub use rail::{
    evaluate as evaluate_rail, RailError, RailFacts, RailSpec, RailStep, StepState, StepStatus, WorkflowRail,
    MAX_RAIL_BYTES, MAX_RAIL_STEPS, RAIL_FORMAT, RAIL_PANEL_ID,
};
pub use statbar::{
    clipboard_digest, is_unattested_kernel_digest, short_digest, wire_digest, AngleStyle, CapabilityTier,
    ClipboardSink, DisplayUnits, JournalHeadEvent, MemoryClipboard, PointRasterPath, PrimitiveCountSnapshot,
    PrimitiveCounts, RecIndicator, RecordingAnnouncement, RenderBackend, RenderInfo, RenderSourceDetail, StatbarField,
    StatusBar, StatusBarLayoutMode, StatusBarVisibility, StatusModel, TransparencyPath, COUNTS_REFRESH_INTERVAL_MS,
    MAX_CLIPBOARD_HISTORY, NO_KERNEL_MANIFEST_HEX, RECORDING_CHIP_MIN_LOGICAL_PX, REGISTRY_SHOW_MANIFEST_CMD,
    SHORT_DIGEST_HEX_LEN, STATBAR_CHROME_ID, STATBAR_PANEL_ID, VIEW_GET_RENDER_INFO_CMD,
};
