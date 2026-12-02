//! Toolkit-neutral panel UI facade (`D-055` §2, `VIZ.SHELL.SPKGPUI`).
//!
//! Domain panel states (element tree, characteristic table, and future shell panels) implement
//! [`PanelUi`] independently of GPUI so switching or upgrading the toolkit touches only the
//! shell adapter layer.

/// Toolkit-neutral prototype facade for domain panels hosted inside `VIZ.SHELL`.
pub trait PanelUi {
    /// Stable machine identifier for the panel (e.g. `"element-tree"`, `"char-table"`).
    fn panel_id(&self) -> &'static str;

    /// Human-readable title for the panel header and accessibility container label.
    fn title(&self) -> &'static str;

    /// Total number of currently visible rows or items in the panel.
    fn visible_count(&self) -> usize;

    /// Total backing item or row count before filtering/collapsing.
    fn total_count(&self) -> usize;

    /// Accessible summary of the currently focused item, if any.
    fn focus_summary(&self) -> Option<String>;

    /// Accessible summary of the active selection state.
    fn selection_summary(&self) -> String;
}
