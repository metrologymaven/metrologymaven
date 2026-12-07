//! Theme token isolation boundary (`VIZ.SHELL.THEME.TOKENS` AC-5 day-1 architecture).
//!
//! [`map`] is the **only** module inside `crates/fid-shell/src/` permitted to construct concrete
//! [`Rgb8`], [`PanelStyle`], [`ViewportPalette`], or [`StatusCvdPairSpec`] values from loaded
//! design tokens. All other shell modules refer strictly to semantic [`crate::panel::UiStyleToken`]
//! slots and never embed literal colors.

pub mod map;

pub use map::{
    PanelStyle, Rgb8, StatusCue, StatusCvdPairSpec, ThemeId, ThemeTokens, TokenBundle, ViewportPalette,
    DESKTOP_MIN_TARGET_PX, FLOOR_MIN_TARGET_PX,
};
