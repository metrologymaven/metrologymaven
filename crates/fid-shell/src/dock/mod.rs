//! Application dock tree, window host, panel registration, status bar provenance strip, and `panels.json` catalogue export.

pub mod host;
pub mod statbar;

pub use host::{
    demo_panel_metas, DialogSpec, DockHost, DockTree, FloatingWindow, MenuEntry, PanelHost, RedockMode, SplitAxis,
    WindowId, WindowRect, DEMO_PANEL_RESULTS, DEMO_PANEL_TREE, DEMO_PANEL_VIEWPORT,
};
pub use statbar::{
    clipboard_digest, is_unattested_kernel_digest, short_digest, wire_digest, AngleStyle, CapabilityTier,
    ClipboardSink, DisplayUnits, JournalHeadEvent, MemoryClipboard, PointRasterPath, PrimitiveCountSnapshot,
    PrimitiveCounts, RecIndicator, RecordingAnnouncement, RenderBackend, RenderInfo, RenderSourceDetail, StatbarField,
    StatusBar, StatusBarLayoutMode, StatusBarVisibility, StatusModel, TransparencyPath, COUNTS_REFRESH_INTERVAL_MS,
    MAX_CLIPBOARD_HISTORY, NO_KERNEL_MANIFEST_HEX, RECORDING_CHIP_MIN_LOGICAL_PX, REGISTRY_SHOW_MANIFEST_CMD,
    SHORT_DIGEST_HEX_LEN, STATBAR_CHROME_ID, STATBAR_PANEL_ID, VIEW_GET_RENDER_INFO_CMD,
};
