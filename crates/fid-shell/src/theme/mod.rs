//! Theme token isolation boundary, runtime token package loader, theme switching, white-label
//! skins, and bounded logo decoding (`VIZ.SHELL.THEME.TOKENS`, `REQ-001`..`REQ-005`).
//!
//! [`map`] is the **only** module inside `crates/fid-shell/src/` permitted to construct concrete
//! [`Rgb8`], [`Rgba`], [`PanelStyle`], [`ViewportPalette`], [`ToolkitVisuals`], or
//! [`StatusCvdPairSpec`] values from loaded design tokens. All other shell modules refer strictly
//! to semantic [`crate::panel::UiStyleToken`] slots and never embed literal colors or durations.

pub mod logo;
pub mod map;
pub mod tokens;

pub use logo::{
    decode_logo_bytes, decode_logo_file, DecodedLogo, LogoAsset, LogoFormat, MAX_DECOMPRESSED_BYTES, MAX_LOGO_BYTES,
    MAX_LOGO_DIM, MAX_LOGO_PIXELS, MAX_SVG_ATTRS, MAX_SVG_DEPTH, MAX_SVG_ELEMENTS,
};
pub use map::{
    to_toolkit_visuals, DensityMode, ElevationToken, MotionToken, PanelStyle, Rgb8, Rgba, StatusCue, StatusCvdPairSpec,
    ThemeId, ThemeTokens, TokenBundle, TokenName, ToolkitVisuals, TypeToken, ViewportPalette, DESKTOP_MIN_TARGET_PX,
    FLOOR_MIN_TARGET_PX,
};
pub use tokens::{
    PackageLockedStatusGuard, RawSkin, Skin, SkinValue, StatusGuardViolation, StatusPaletteGuard, StatusPaletteSlot,
    StatusPaletteSnapshot, ThemeDiagnostic, ThemeRuntime, ThemeSetting, TokenPackage, OVERLAY_STATUS_SKIN_FORMAT,
    SETTINGS_LIST_VALUES_CMD, SETTINGS_SET_VALUE_CMD, SHELL_SKIN_FORMAT,
};
