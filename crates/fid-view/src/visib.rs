//! Which entities a view shows (spec nodes `VIZ.VIEW.VISIB.*`).

/// Rules, filters and layers, and their evaluation (`VIZ.VIEW.VISIB.MODEL`). The types live with
/// the [`ViewState`](crate::state::ViewState) that stores them.
pub mod model {
    pub use fid_view_state::state::{visib::*, VisibilityRule};
}
