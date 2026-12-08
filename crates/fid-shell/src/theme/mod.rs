//! Theme token isolation boundary, runtime token package loader, theme switching, white-label
//! skins, and bounded logo decoding (`VIZ.SHELL.THEME.TOKENS`, `REQ-001`..`REQ-005`).
//!
//! [`map`] is the **only** module inside `crates/fid-shell/src/` permitted to construct concrete
//! [`Rgb8`], [`Rgba`], [`PanelStyle`], [`ViewportPalette`], [`ToolkitVisuals`], or
//! [`StatusCvdPairSpec`] values from loaded design tokens. All other shell modules refer strictly
//! to semantic [`crate::panel::UiStyleToken`] slots and never embed literal colors or durations.

pub mod l10n;
pub mod logo;
pub mod map;
pub mod scale;
pub mod tokens;

pub use l10n::{
    bidi_isolate_for_shaping, Args, Catalog, CatalogEntry, CatalogSet, CatalogUiText, FontFallbackChain,
    KernelFormattedValue, L10nDiagnostic, LanguageSetting, LanguageTag, LocaleRules, LocalizedText, MsgArg,
    ScriptFontTable, TextDirection, UiLabel, UiNumber, UiText, UntrustedText, CATALOG_FORMAT_ID,
    DEFAULT_LOCALE_RELEASE, DIAG_MISSING_MESSAGE, DIAG_SCRIPT_FONTS_FALLBACK, LANGUAGE_SETTING_KEY, MAX_CATALOG_BYTES,
    MAX_CATALOG_DEPTH, MAX_DECIMAL_EXPONENT, MAX_DECIMAL_LITERAL_BYTES, MAX_DECIMAL_SIG_DIGITS, MAX_DIAGNOSTICS,
    MAX_KERNEL_VALUE_BYTES, MAX_LANGUAGE_TAG_BYTES, MAX_LOCALE_ID_BYTES, MAX_MESSAGES, MAX_MINUS_CHARS,
    MAX_SCRIPT_FONTS_BYTES, MIN_DECIMAL_EXPONENT, MIN_LANGUAGE_TAG_BYTES, SCRIPT_FONTS_FORMAT_ID,
};
pub use logo::{
    decode_logo_bytes, decode_logo_file, DecodedLogo, LogoAsset, LogoFormat, MAX_DECOMPRESSED_BYTES, MAX_LOGO_BYTES,
    MAX_LOGO_DIM, MAX_LOGO_PIXELS, MAX_SVG_ATTRS, MAX_SVG_DEPTH, MAX_SVG_ELEMENTS,
};
pub use map::{
    to_toolkit_visuals, DensityMode, ElevationToken, MotionToken, PanelStyle, Rgb8, Rgba, StatusCue, StatusCvdPairSpec,
    ThemeId, ThemeTokens, TokenBundle, TokenName, ToolkitVisuals, TypeToken, ViewportPalette, DESKTOP_MIN_TARGET_PX,
    FLOOR_MIN_TARGET_PX,
};
pub use scale::{
    sanitize_non_negative_px, theme_min_target_logical_px, CameraFitTransition, EffectiveScale, FixedDisplayProbe,
    HeadlessDisplayProbe, LogicalSize, MotionPolicy, OsScaleFactor, PanelScaleContext, PanelTransition, PhysicalSize,
    ReducedMotionSetting, SystemDisplayPrefs, SystemDisplayProbe, TargetSizeViolation, UiScale,
    MAX_CAMERA_FIT_DURATION_MS, MAX_LOGICAL_DIM_PX, MAX_OS_SCALE_FACTOR, MAX_PHYSICAL_DIM_PX, MIN_OS_SCALE_FACTOR,
    MOTION_FEEDBACK_PRESS, MOTION_FEEDBACK_TOAST, MOTION_PANEL_CLOSE, MOTION_PANEL_OPEN,
};
pub use tokens::{
    PackageLockedStatusGuard, RawSkin, Skin, SkinValue, StatusGuardViolation, StatusPaletteGuard, StatusPaletteSlot,
    StatusPaletteSnapshot, ThemeDiagnostic, ThemeRuntime, ThemeSetting, TokenPackage, OVERLAY_STATUS_SKIN_FORMAT,
    SETTINGS_LIST_VALUES_CMD, SETTINGS_RESET_VALUE_CMD, SETTINGS_SET_VALUE_CMD, SHELL_SKIN_FORMAT,
};
