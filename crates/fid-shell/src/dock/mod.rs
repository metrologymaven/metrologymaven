//! Application dock tree, window host, panel registration, and `panels.json` catalogue export.

pub mod host;

pub use host::{
    demo_panel_metas, DialogSpec, DockHost, DockTree, FloatingWindow, MenuEntry, PanelHost, RedockMode, SplitAxis,
    WindowId, WindowRect, DEMO_PANEL_RESULTS, DEMO_PANEL_TREE, DEMO_PANEL_VIEWPORT,
};
