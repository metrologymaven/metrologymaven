//! UI scale factor, interactive target-size floor enforcement, system display preference
//! probing, reduced-motion policy, and deterministic transition steppers
//! (`spec/viz/shell/theme/scale/NODE.md`, `VIZ.SHELL.THEME.SCALE`).
//!
//! This module stays 100% deterministic (`D0`), panic-free, and free of literal colors or
//! hardcoded animation durations (`VIZ.SHELL.THEME.TOKENS` AC-5). Concrete [`std::time::Duration`]
//! values are obtained exclusively from [`MotionToken::normal_duration`] (defined inside
//! [`crate::theme::map`]) or [`std::time::Duration::ZERO`].

use crate::error::ThemeTokenError;
use crate::theme::map::{MotionToken, ThemeId, ThemeTokens, DESKTOP_MIN_TARGET_PX, FLOOR_MIN_TARGET_PX};
use crate::viewport::{CameraState, MAX_VIEWPORT_DIM};
use fid_canon::CValue;
use std::cmp::Ordering;
use std::collections::BTreeMap;
use std::fmt;
use std::hash::{Hash, Hasher};
use std::time::Duration;

/// Minimum finite OS display scale factor accepted by [`OsScaleFactor::new`].
pub const MIN_OS_SCALE_FACTOR: f64 = 0.5;
/// Maximum finite OS display scale factor accepted by [`OsScaleFactor::new`].
pub const MAX_OS_SCALE_FACTOR: f64 = 8.0;
/// Maximum sanitized logical dimension in logical pixels.
pub const MAX_LOGICAL_DIM_PX: f64 = 16_384.0;
/// Maximum physical pixel dimension produced by [`EffectiveScale`].
pub const MAX_PHYSICAL_DIM_PX: u32 = MAX_VIEWPORT_DIM;

/// Standard motion token name for opening a panel (`design/tokens/motion.tokens.json`).
pub const MOTION_PANEL_OPEN: &str = "motion.panel.open";
/// Standard motion token name for closing a panel (`design/tokens/motion.tokens.json`).
pub const MOTION_PANEL_CLOSE: &str = "motion.panel.close";
/// Standard motion token name for button press feedback (`design/tokens/motion.tokens.json`).
pub const MOTION_FEEDBACK_PRESS: &str = "motion.feedback.press";
/// Standard motion token name for toast feedback (`design/tokens/motion.tokens.json`).
pub const MOTION_FEEDBACK_TOAST: &str = "motion.feedback.toast";

/// Upper bound in milliseconds on camera fit-to-view transitions (`VIZ.VIEW.CAMERA.NAV`, `UX.TOKENS.SPACE`).
pub const MAX_CAMERA_FIT_DURATION_MS: u32 = 250;
/// Default non-reduced camera fit-to-view duration when a theme omits `motion.panel.open`.
const DEFAULT_CAMERA_FIT_DURATION_MS: u32 = 200;

/// The four required matrix zoom scales exported by [`crate::export::export_audit_matrix`]
/// (`fid-northstar audit-ui --require-matrix`).
pub const MATRIX_SCALES: [UiScale; 4] = [UiScale::PCT_75, UiScale::PCT_100, UiScale::PCT_150, UiScale::PCT_200];

/// Sanitizes a logical pixel dimension: non-finite or `<= 0.0` (including `-0.0`) maps to `+0.0`,
/// and finite positive values are capped at [`MAX_LOGICAL_DIM_PX`].
pub fn sanitize_non_negative_px(v: f64) -> f64 {
    if !v.is_finite() || v <= 0.0 {
        0.0
    } else {
        v.min(MAX_LOGICAL_DIM_PX)
    }
}

/// Authoritative minimum interactive target size in logical pixels for `tokens`
/// (`REQ-VIZ.SHELL.THEME.SCALE-002`, `AC-4`).
///
/// Always returns at least `tokens.target_min_px` and at least the WCAG/kiosk floor
/// (`44.0 px` on [`ThemeId::Floor`], `24.0 px` on desktop themes).
pub fn theme_min_target_logical_px(tokens: &ThemeTokens) -> f64 {
    let floor = if tokens.id.is_kiosk() { f64::from(FLOOR_MIN_TARGET_PX) } else { f64::from(DESKTOP_MIN_TARGET_PX) };
    let token_min = f64::from(tokens.target_min_px);
    if token_min.is_finite() {
        token_min.max(floor).min(MAX_LOGICAL_DIM_PX)
    } else {
        floor
    }
}

// ------------------------------------------------------------------ UiScale

/// Validated user UI scale percentage (`REQ-VIZ.SHELL.THEME.SCALE-001`, `NODE.md` Design).
///
/// The inner `u8` is strictly restricted to `{75, 100, 125, 150, 175, 200}`.
/// Every allowed factor (`0.75..=2.0` in `0.25` steps) is an exact IEEE-754 dyadic rational.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct UiScale(u8);

impl UiScale {
    /// Registered `CORE.STO.SET` setting key (`REQ-VIZ.SHELL.THEME.SCALE-001`).
    pub const KEY: &'static str = "viz.shell.ui_scale";
    /// All allowed percentage steps in ascending order.
    pub const ALLOWED_PCT: [u8; 6] = [75, 100, 125, 150, 175, 200];

    pub const PCT_75: Self = Self(75);
    pub const PCT_100: Self = Self(100);
    pub const PCT_125: Self = Self(125);
    pub const PCT_150: Self = Self(150);
    pub const PCT_175: Self = Self(175);
    pub const PCT_200: Self = Self(200);

    /// All six valid [`UiScale`] steps in ascending order.
    pub const ALL: [Self; 6] =
        [Self::PCT_75, Self::PCT_100, Self::PCT_125, Self::PCT_150, Self::PCT_175, Self::PCT_200];

    /// Validates and constructs a [`UiScale`] from a percentage `u8`.
    pub fn new(percent: u8) -> Result<Self, ThemeTokenError> {
        match percent {
            75 => Ok(Self::PCT_75),
            100 => Ok(Self::PCT_100),
            125 => Ok(Self::PCT_125),
            150 => Ok(Self::PCT_150),
            175 => Ok(Self::PCT_175),
            200 => Ok(Self::PCT_200),
            other => Err(ThemeTokenError::SettingError(format!(
                "setting {} value {other} is not in [75, 100, 125, 150, 175, 200]",
                Self::KEY
            ))),
        }
    }

    /// Validates and constructs a [`UiScale`] from a `u16` without truncating wrap-around
    /// (for example `331` is rejected rather than wrapping modulo 256 to `75`).
    pub fn from_u16(percent: u16) -> Result<Self, ThemeTokenError> {
        let pct_u8 = u8::try_from(percent).map_err(|_| {
            ThemeTokenError::SettingError(format!(
                "setting {} value {percent} is not in [75, 100, 125, 150, 175, 200]",
                Self::KEY
            ))
        })?;
        Self::new(pct_u8)
    }

    /// Parses a [`UiScale`] strictly from a canonical JSON integer [`CValue::Num`].
    ///
    /// Rejects `CValue::U64`, `CValue::I64`, strings, booleans, nulls, non-finite floats,
    /// fractional numbers, and any integer outside `{75, 100, 125, 150, 175, 200}` — matching
    /// `fid-store::settings` wire-form validation (`CORE.STO.SET`).
    pub fn from_cvalue(value: &CValue) -> Result<Self, ThemeTokenError> {
        let CValue::Num(n) = value else {
            return Err(ThemeTokenError::SettingError(format!(
                "setting {} must be a JSON integer in [75, 100, 125, 150, 175, 200]",
                Self::KEY
            )));
        };
        if !n.is_finite() || n.fract() != 0.0 {
            return Err(ThemeTokenError::SettingError(format!(
                "setting {} must be a finite integer in [75, 100, 125, 150, 175, 200], got {n}",
                Self::KEY
            )));
        }
        if *n == 75.0 {
            Ok(Self::PCT_75)
        } else if *n == 100.0 {
            Ok(Self::PCT_100)
        } else if *n == 125.0 {
            Ok(Self::PCT_125)
        } else if *n == 150.0 {
            Ok(Self::PCT_150)
        } else if *n == 175.0 {
            Ok(Self::PCT_175)
        } else if *n == 200.0 {
            Ok(Self::PCT_200)
        } else {
            Err(ThemeTokenError::SettingError(format!(
                "setting {} value {n} is not in [75, 100, 125, 150, 175, 200]",
                Self::KEY
            )))
        }
    }

    /// Encodes this scale as wire-form JSON integer [`CValue::Num`] (never `U64`/`I64`).
    pub fn to_cvalue(self) -> CValue {
        CValue::Num(f64::from(self.0))
    }

    /// Scale percentage (`75`, `100`, `125`, `150`, `175`, or `200`).
    pub const fn percent(self) -> u8 {
        self.0
    }

    /// Scale percentage widened to `u16`.
    pub const fn percent_u16(self) -> u16 {
        self.0 as u16
    }

    /// Exact dyadic user scale multiplier in `f64` (`0.75..=2.0`).
    pub const fn factor(self) -> f64 {
        match self.0 {
            75 => 0.75,
            100 => 1.0,
            125 => 1.25,
            150 => 1.5,
            175 => 1.75,
            200 => 2.0,
            _ => 1.0,
        }
    }

    /// Exact dyadic user scale multiplier in `f32` (`0.75..=2.0`).
    pub const fn factor_f32(self) -> f32 {
        match self.0 {
            75 => 0.75,
            100 => 1.0,
            125 => 1.25,
            150 => 1.5,
            175 => 1.75,
            200 => 2.0,
            _ => 1.0,
        }
    }

    /// Advances one 25 % step upward, saturating at [`Self::PCT_200`].
    pub const fn step_up(self) -> Self {
        match self.0 {
            75 => Self::PCT_100,
            100 => Self::PCT_125,
            125 => Self::PCT_150,
            150 => Self::PCT_175,
            _ => Self::PCT_200,
        }
    }

    /// Moves one 25 % step downward, saturating at [`Self::PCT_75`].
    pub const fn step_down(self) -> Self {
        match self.0 {
            200 => Self::PCT_175,
            175 => Self::PCT_150,
            150 => Self::PCT_125,
            125 => Self::PCT_100,
            _ => Self::PCT_75,
        }
    }
}

impl Default for UiScale {
    fn default() -> Self {
        Self::PCT_100
    }
}

impl fmt::Display for UiScale {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}%", self.0)
    }
}

// ------------------------------------------------------------------ OsScaleFactor & Display Probe

/// Validated finite positive OS display DPI scale factor (`[0.5, 8.0]`, e.g. `1.0`, `1.5`, `2.0`).
#[derive(Debug, Clone, Copy)]
pub struct OsScaleFactor(f64);

impl OsScaleFactor {
    pub const ONE: Self = Self(1.0);
    pub const ONE_POINT_FIVE: Self = Self(1.5);
    pub const TWO: Self = Self(2.0);

    /// Validates and constructs an [`OsScaleFactor`], rejecting non-finite, subnormal, or
    /// out-of-range values outside `[MIN_OS_SCALE_FACTOR, MAX_OS_SCALE_FACTOR]`.
    pub fn new(factor: f64) -> Result<Self, ThemeTokenError> {
        if !factor.is_finite()
            || factor.is_subnormal()
            || !(MIN_OS_SCALE_FACTOR..=MAX_OS_SCALE_FACTOR).contains(&factor)
        {
            return Err(ThemeTokenError::SettingError(format!(
                "OS scale factor {factor} must be finite and within [{MIN_OS_SCALE_FACTOR}, {MAX_OS_SCALE_FACTOR}]"
            )));
        }
        Ok(Self(factor))
    }

    /// Scale multiplier as `f64`.
    pub const fn factor(self) -> f64 {
        self.0
    }

    /// Scale multiplier as `f32`.
    pub const fn factor_f32(self) -> f32 {
        self.0 as f32
    }
}

impl Default for OsScaleFactor {
    fn default() -> Self {
        Self::ONE
    }
}

impl PartialEq for OsScaleFactor {
    fn eq(&self, other: &Self) -> bool {
        self.0.to_bits() == other.0.to_bits()
    }
}

impl Eq for OsScaleFactor {}

impl PartialOrd for OsScaleFactor {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for OsScaleFactor {
    fn cmp(&self, other: &Self) -> Ordering {
        self.0.total_cmp(&other.0)
    }
}

impl Hash for OsScaleFactor {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.0.to_bits().hash(state);
    }
}

impl fmt::Display for OsScaleFactor {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}x", self.0)
    }
}

/// Pure deterministic snapshot of platform display scale and reduced-motion preferences (`D0`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SystemDisplayPrefs {
    pub os_scale_factor: OsScaleFactor,
    pub os_reduced_motion: bool,
}

impl SystemDisplayPrefs {
    /// Constructs a [`SystemDisplayPrefs`] snapshot.
    pub const fn new(os_scale_factor: OsScaleFactor, os_reduced_motion: bool) -> Self {
        Self { os_scale_factor, os_reduced_motion }
    }

    /// Deterministic headless baseline (`os_scale_factor = 1.0`, `os_reduced_motion = false`).
    pub const fn headless_default() -> Self {
        Self { os_scale_factor: OsScaleFactor::ONE, os_reduced_motion: false }
    }
}

impl Default for SystemDisplayPrefs {
    fn default() -> Self {
        Self::headless_default()
    }
}

/// Read-only probe supplying OS display scale factor and OS reduced-motion preference (`D0`).
///
/// Platform-specific adapters (`PLAT` / native shell hosts) implement this trait; pure-D0 tests
/// inject [`HeadlessDisplayProbe`] or [`FixedDisplayProbe`].
pub trait SystemDisplayProbe {
    fn display_prefs(&self) -> SystemDisplayPrefs;
}

/// Default headless probe returning `(1.0, false)`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct HeadlessDisplayProbe;

impl SystemDisplayProbe for HeadlessDisplayProbe {
    fn display_prefs(&self) -> SystemDisplayPrefs {
        SystemDisplayPrefs::headless_default()
    }
}

/// Deterministic probe returning fixed [`SystemDisplayPrefs`] (e.g. fake OS factors `1.0`, `1.5`, `2.0`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FixedDisplayProbe {
    prefs: SystemDisplayPrefs,
}

impl FixedDisplayProbe {
    /// Constructs a fixed probe from `prefs`.
    pub const fn new(prefs: SystemDisplayPrefs) -> Self {
        Self { prefs }
    }

    /// Convenience constructor for a fixed OS scale factor and reduced-motion flag.
    pub const fn with_scale_and_motion(os_scale_factor: OsScaleFactor, os_reduced_motion: bool) -> Self {
        Self { prefs: SystemDisplayPrefs::new(os_scale_factor, os_reduced_motion) }
    }
}

impl SystemDisplayProbe for FixedDisplayProbe {
    fn display_prefs(&self) -> SystemDisplayPrefs {
        self.prefs
    }
}

// ------------------------------------------------------------------ LogicalSize, PhysicalSize & EffectiveScale

/// Sanitized non-negative logical pixel dimensions (`0.0..=MAX_LOGICAL_DIM_PX`).
///
/// Inner fields are private and guaranteed finite, non-negative, and normalized (`-0.0 -> +0.0`),
/// so bit-based [`Eq`] and [`Hash`] remain reflexive and consistent with [`crate::panel::UiNode`].
#[derive(Debug, Clone, Copy)]
pub struct LogicalSize {
    width: f64,
    height: f64,
}

impl LogicalSize {
    /// Zero logical dimensions `(0.0, 0.0)`.
    pub const ZERO: Self = Self { width: 0.0, height: 0.0 };

    /// Constructs a sanitized [`LogicalSize`]: non-finite or `<= 0.0` (including `-0.0`) maps to
    /// `+0.0`, and values above [`MAX_LOGICAL_DIM_PX`] are clamped.
    pub fn new(width: f64, height: f64) -> Self {
        Self { width: sanitize_non_negative_px(width), height: sanitize_non_negative_px(height) }
    }

    /// Sanitized logical width in pixels.
    pub const fn width(self) -> f64 {
        self.width
    }

    /// Sanitized logical height in pixels.
    pub const fn height(self) -> f64 {
        self.height
    }

    /// Returns `true` when `min_px` is finite and both width and height are at least `min_px`.
    /// Fails closed (`false`) if `min_px` is `NaN` or infinite.
    pub fn is_at_least(self, min_px: f64) -> bool {
        if !min_px.is_finite() {
            return false;
        }
        let floor = if min_px <= 0.0 { 0.0 } else { min_px };
        self.width >= floor && self.height >= floor
    }
}

impl Default for LogicalSize {
    fn default() -> Self {
        Self::ZERO
    }
}

impl PartialEq for LogicalSize {
    fn eq(&self, other: &Self) -> bool {
        self.width.to_bits() == other.width.to_bits() && self.height.to_bits() == other.height.to_bits()
    }
}

impl Eq for LogicalSize {}

impl Hash for LogicalSize {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.width.to_bits().hash(state);
        self.height.to_bits().hash(state);
    }
}

/// Exact integer physical pixel dimensions.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct PhysicalSize {
    pub width: u32,
    pub height: u32,
}

impl PhysicalSize {
    /// Constructs a [`PhysicalSize`].
    pub const fn new(width: u32, height: u32) -> Self {
        Self { width, height }
    }
}

/// Effective display scale combining [`OsScaleFactor`] and user [`UiScale`]
/// (`effective_scale = os_factor × user_factor`, `REQ-VIZ.SHELL.THEME.SCALE-001`, `AC-1`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EffectiveScale {
    os: OsScaleFactor,
    user: UiScale,
}

impl EffectiveScale {
    /// Identity scale (`os = 1.0`, `user = 100%`, effective factor `1.0`).
    pub const IDENTITY: Self = Self { os: OsScaleFactor::ONE, user: UiScale::PCT_100 };

    /// Constructs an [`EffectiveScale`] from validated OS and user scale factors.
    pub const fn new(os: OsScaleFactor, user: UiScale) -> Self {
        Self { os, user }
    }

    /// Underlying OS display scale factor.
    pub const fn os_factor(self) -> OsScaleFactor {
        self.os
    }

    /// Underlying user UI scale percentage.
    pub const fn user_scale(self) -> UiScale {
        self.user
    }

    /// Combined scale multiplier `os_factor × user_factor`.
    pub fn factor(self) -> f64 {
        self.os.factor() * self.user.factor()
    }

    /// Converts an unscaled nominal logical pixel length into rounded physical pixels
    /// (`round(logical_px × os_factor × user_factor)`), clamped to `0..=MAX_PHYSICAL_DIM_PX`.
    pub fn logical_to_physical_px(self, logical_px: f64) -> u32 {
        round_to_physical_px(sanitize_non_negative_px(logical_px) * self.factor())
    }

    /// Converts an unscaled nominal [`LogicalSize`] into [`PhysicalSize`] under `os × user`.
    pub fn logical_size_to_physical(self, size: LogicalSize) -> PhysicalSize {
        PhysicalSize {
            width: self.logical_to_physical_px(size.width()),
            height: self.logical_to_physical_px(size.height()),
        }
    }

    /// Scales a nominal non-interactive [`LogicalSize`] by the user factor (`requested × user`).
    pub fn scale_logical_size(self, requested: LogicalSize) -> LogicalSize {
        LogicalSize::new(requested.width() * self.user.factor(), requested.height() * self.user.factor())
    }

    /// Scales an interactive widget's nominal logical size by the user factor while enforcing
    /// `min_target_px` at every scale (`max(max(requested, M) * user, M)`, `REQ-002`, `AC-4`).
    pub fn enforce_interactive_logical_size(self, requested: LogicalSize, min_target_px: f64) -> LogicalSize {
        let floor = sanitize_non_negative_px(min_target_px);
        let user = self.user.factor();
        let w = (requested.width().max(floor) * user).max(floor);
        let h = (requested.height().max(floor) * user).max(floor);
        LogicalSize::new(w, h)
    }

    /// Converts a user-scaled [`LogicalSize`] into [`PhysicalSize`] by applying the OS scale factor.
    pub fn scaled_logical_to_physical(self, scaled_logical: LogicalSize) -> PhysicalSize {
        let os = self.os.factor();
        PhysicalSize {
            width: round_to_physical_px(scaled_logical.width() * os),
            height: round_to_physical_px(scaled_logical.height() * os),
        }
    }

    /// Enforces `min_target_px` in logical pixels and returns both the enforced scaled logical size
    /// and its corresponding physical pixel size (`AC-1`, `REQ-002`, `AC-4`).
    pub fn enforce_interactive_physical_size(
        self,
        requested: LogicalSize,
        min_target_px: f64,
    ) -> (LogicalSize, PhysicalSize) {
        let logical = self.enforce_interactive_logical_size(requested, min_target_px);
        let physical = self.scaled_logical_to_physical(logical);
        (logical, physical)
    }
}

impl Default for EffectiveScale {
    fn default() -> Self {
        Self::IDENTITY
    }
}

fn round_to_physical_px(raw: f64) -> u32 {
    let rounded = raw.round();
    if !rounded.is_finite() || rounded <= 0.0 {
        0
    } else {
        rounded.min(f64::from(MAX_PHYSICAL_DIM_PX)) as u32
    }
}

// ------------------------------------------------------------------ ReducedMotionSetting & MotionPolicy

/// User setting values for `viz.shell.reduced_motion` (`REQ-VIZ.SHELL.THEME.SCALE-003`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ReducedMotionSetting {
    On,
    Off,
    #[default]
    System,
}

impl ReducedMotionSetting {
    /// Registered `CORE.STO.SET` setting key (`REQ-VIZ.SHELL.THEME.SCALE-003`).
    pub const KEY: &'static str = "viz.shell.reduced_motion";
    /// All three valid variants in canonical order.
    pub const ALL: [Self; 3] = [Self::On, Self::Off, Self::System];

    /// Canonical lowercase wire string (`"on"`, `"off"`, or `"system"`).
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::On => "on",
            Self::Off => "off",
            Self::System => "system",
        }
    }

    /// Parses `"on"`, `"off"`, or `"system"`.
    pub fn parse(raw: &str) -> Result<Self, ThemeTokenError> {
        match raw {
            "on" => Ok(Self::On),
            "off" => Ok(Self::Off),
            "system" => Ok(Self::System),
            other => Err(ThemeTokenError::SettingError(format!(
                "invalid {} value {other:?}; expected on, off, or system",
                Self::KEY
            ))),
        }
    }

    /// Parses strictly from a canonical JSON string [`CValue::Str`].
    pub fn from_cvalue(value: &CValue) -> Result<Self, ThemeTokenError> {
        let CValue::Str(raw) = value else {
            return Err(ThemeTokenError::SettingError(format!(
                "setting {} value must be a JSON string (on, off, or system)",
                Self::KEY
            )));
        };
        Self::parse(raw)
    }

    /// Encodes as canonical JSON [`CValue::Str`].
    pub fn to_cvalue(self) -> CValue {
        CValue::Str(self.as_str().to_string())
    }

    /// Resolves this setting with the OS reduced-motion preference into a [`MotionPolicy`].
    pub const fn resolve(self, os_reduced_motion: bool) -> MotionPolicy {
        let reduced = match self {
            Self::On => true,
            Self::Off => false,
            Self::System => os_reduced_motion,
        };
        MotionPolicy { reduced }
    }
}

impl fmt::Display for ReducedMotionSetting {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Effective reduced-motion policy passed as plain data to animation consumers
/// (camera controller, dock host, palette; `NODE.md` Design, `REQ-003`, `AC-3`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct MotionPolicy {
    pub reduced: bool,
}

impl MotionPolicy {
    /// Reduced motion active: every animation duration from motion tokens is `0` ms.
    pub const REDUCED: Self = Self { reduced: true };
    /// Standard motion active: animations use each motion token's normal duration.
    pub const STANDARD: Self = Self { reduced: false };

    /// Constructs a [`MotionPolicy`].
    pub const fn new(reduced: bool) -> Self {
        Self { reduced }
    }

    /// Whether reduced motion is effectively enabled.
    pub const fn is_reduced(self) -> bool {
        self.reduced
    }

    /// Effective duration in milliseconds for `token`.
    ///
    /// Guarantees unconditional `0` whenever `self.reduced == true` (`REQ-VIZ.SHELL.THEME.SCALE-003`),
    /// even if an external package supplied a malformed non-zero `reduced_duration_ms`.
    pub const fn duration_ms(self, token: &MotionToken) -> u32 {
        if self.reduced {
            0
        } else {
            token.duration_ms
        }
    }

    /// Effective duration as [`Duration`], returning [`Duration::ZERO`] unconditionally when
    /// `self.reduced == true` and delegating to [`MotionToken::normal_duration`] otherwise.
    pub fn duration(self, token: &MotionToken) -> Duration {
        if self.reduced {
            Duration::ZERO
        } else {
            token.normal_duration()
        }
    }

    /// Resolves the effective duration in milliseconds for named motion token `token_name`.
    pub fn token_duration_ms(self, tokens: &ThemeTokens, token_name: &str) -> Option<u32> {
        tokens.motion.get(token_name).map(|t| self.duration_ms(t))
    }

    /// Resolves every motion token in `tokens` into a deterministic `BTreeMap` of effective
    /// durations in milliseconds (`0` across all entries when `self.reduced == true`).
    pub fn resolve_all_durations_ms(self, tokens: &ThemeTokens) -> BTreeMap<String, u32> {
        let mut out = BTreeMap::new();
        for (name, tok) in &tokens.motion {
            out.insert(name.clone(), self.duration_ms(tok));
        }
        out
    }

    /// Canonical RFC 8785 [`CValue`] snapshot (`{"reduced": bool}`).
    pub fn to_cvalue(self) -> CValue {
        let mut m = BTreeMap::new();
        m.insert("reduced".to_string(), CValue::Bool(self.reduced));
        CValue::Obj(m)
    }
}

// ------------------------------------------------------------------ PanelScaleContext & TargetSizeViolation

/// Active theme, scale, target-size floor, and motion context passed to [`crate::panel::PanelUi`]
/// (`REQ-VIZ.SHELL.THEME.SCALE-002`, `AC-1`, `AC-4`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PanelScaleContext {
    pub theme: ThemeId,
    pub effective_scale: EffectiveScale,
    pub min_target_logical_px: f64,
    pub body_font_size_px: f64,
    pub space_inset_md_px: f64,
    pub space_gap_sm_px: f64,
    pub motion: MotionPolicy,
}

impl PanelScaleContext {
    /// Builds a [`PanelScaleContext`] directly from resolved [`ThemeTokens`], [`EffectiveScale`],
    /// and [`MotionPolicy`].
    pub fn from_tokens(tokens: &ThemeTokens, effective_scale: EffectiveScale, motion: MotionPolicy) -> Self {
        Self {
            theme: tokens.id,
            effective_scale,
            min_target_logical_px: theme_min_target_logical_px(tokens),
            body_font_size_px: sanitize_non_negative_px(f64::from(tokens.body_font_size_px())),
            space_inset_md_px: sanitize_non_negative_px(f64::from(tokens.space_inset_md_px())),
            space_gap_sm_px: sanitize_non_negative_px(f64::from(tokens.space_gap_sm_px())),
            motion,
        }
    }

    /// Enforces `self.min_target_logical_px` for an interactive widget and computes both its
    /// logical and physical sizes (`REQ-002`, `AC-1`, `AC-4`).
    pub fn enforce_interactive_size(self, requested: LogicalSize) -> (LogicalSize, PhysicalSize) {
        self.effective_scale.enforce_interactive_physical_size(requested, self.min_target_logical_px)
    }

    /// Scales a non-interactive widget without inflating it to the interactive target-size floor.
    pub fn scale_non_interactive_size(self, requested: LogicalSize) -> (LogicalSize, PhysicalSize) {
        let logical = self.effective_scale.scale_logical_size(requested);
        let physical = self.effective_scale.scaled_logical_to_physical(logical);
        (logical, physical)
    }
}

impl Default for PanelScaleContext {
    fn default() -> Self {
        Self {
            theme: ThemeId::Light,
            effective_scale: EffectiveScale::IDENTITY,
            min_target_logical_px: f64::from(DESKTOP_MIN_TARGET_PX),
            body_font_size_px: 14.0,
            space_inset_md_px: 12.0,
            space_gap_sm_px: 8.0,
            motion: MotionPolicy::STANDARD,
        }
    }
}

/// Diagnostic violation reported when an interactive [`crate::panel::UiNode`] falls below the
/// active theme's minimum interactive target size (`REQ-002`, `AC-4`, `VIZ.SHELL.THEME.CHECK`).
#[derive(Debug, Clone, PartialEq)]
pub struct TargetSizeViolation {
    pub widget_id: String,
    pub logical_size: LogicalSize,
    pub min_target_logical_px: f64,
}

// ------------------------------------------------------------------ Deterministic AC-3 Transition Steppers

/// Deterministic frame-stepped panel open/close transition driven by motion tokens and
/// [`MotionPolicy`] (`REQ-VIZ.SHELL.THEME.SCALE-003`, `AC-3`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PanelTransition {
    elapsed_ms: f64,
    duration_ms: u32,
    completed: bool,
}

impl PanelTransition {
    /// Creates a transition for named motion token `token_name` under `policy`.
    pub fn from_token(tokens: &ThemeTokens, token_name: &str, policy: MotionPolicy) -> Option<Self> {
        let duration_ms = policy.token_duration_ms(tokens, token_name)?;
        Some(Self { elapsed_ms: 0.0, duration_ms, completed: false })
    }

    /// Creates a panel-open transition using [`MOTION_PANEL_OPEN`].
    pub fn panel_open(tokens: &ThemeTokens, policy: MotionPolicy) -> Option<Self> {
        Self::from_token(tokens, MOTION_PANEL_OPEN, policy)
    }

    /// Creates a panel-close transition using [`MOTION_PANEL_CLOSE`].
    pub fn panel_close(tokens: &ThemeTokens, policy: MotionPolicy) -> Option<Self> {
        Self::from_token(tokens, MOTION_PANEL_CLOSE, policy)
    }

    /// Effective transition duration in milliseconds (`0` under [`MotionPolicy::REDUCED`]).
    pub const fn duration_ms(&self) -> u32 {
        self.duration_ms
    }

    /// Advances the transition by `dt_ms` milliseconds, returning `true` when complete.
    ///
    /// Ignores non-finite or negative `dt_ms` fail-closed. When `duration_ms == 0`
    /// (reduced motion on), completes on the very first valid frame (`AC-3`).
    pub fn step(&mut self, dt_ms: f64) -> bool {
        if !dt_ms.is_finite() || dt_ms < 0.0 {
            return self.completed;
        }
        if self.completed {
            return true;
        }
        if self.duration_ms == 0 {
            self.completed = true;
            return true;
        }
        let dur = f64::from(self.duration_ms);
        self.elapsed_ms = (self.elapsed_ms + dt_ms).min(dur);
        if self.elapsed_ms >= dur {
            self.completed = true;
        }
        self.completed
    }

    /// Normalized progress in `[0.0, 1.0]`.
    pub fn progress(&self) -> f64 {
        if self.completed {
            1.0
        } else if self.duration_ms == 0 {
            0.0
        } else {
            (self.elapsed_ms / f64::from(self.duration_ms)).clamp(0.0, 1.0)
        }
    }

    /// Whether the transition has reached completion.
    pub const fn is_complete(&self) -> bool {
        self.completed
    }
}

/// Deterministic frame-stepped camera fit-to-view transition driven by [`MotionPolicy`]
/// (`REQ-VIZ.SHELL.THEME.SCALE-003`, `AC-3`).
///
/// Mirrors `VIZ.VIEW.CAMERA.NAV`'s `<= 250 ms` transition cap and completes on the very next
/// frame whenever `policy.reduced == true`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CameraFitTransition {
    start: CameraState,
    end: CameraState,
    current: CameraState,
    elapsed_ms: f64,
    duration_ms: u32,
    completed: bool,
}

impl CameraFitTransition {
    /// Creates a fit-to-view transition from `start` to `end` honoring `policy` and capping
    /// non-reduced durations at [`MAX_CAMERA_FIT_DURATION_MS`] (`250 ms`).
    pub fn new(start: CameraState, end: CameraState, duration_ms: u32, policy: MotionPolicy) -> Self {
        let eff_ms = if policy.reduced { 0 } else { duration_ms.min(MAX_CAMERA_FIT_DURATION_MS) };
        Self { start, end, current: start, elapsed_ms: 0.0, duration_ms: eff_ms, completed: false }
    }

    /// Creates a fit-to-view transition using `tokens`'s [`MOTION_PANEL_OPEN`] duration
    /// (or `200 ms` fallback if absent), forced to `0 ms` when `policy.reduced == true`.
    pub fn from_tokens(start: CameraState, end: CameraState, tokens: &ThemeTokens, policy: MotionPolicy) -> Self {
        let base_ms = policy.token_duration_ms(tokens, MOTION_PANEL_OPEN).unwrap_or(DEFAULT_CAMERA_FIT_DURATION_MS);
        Self::new(start, end, base_ms, policy)
    }

    /// Effective transition duration in milliseconds (`0` under [`MotionPolicy::REDUCED`]).
    pub const fn duration_ms(&self) -> u32 {
        self.duration_ms
    }

    /// Current interpolated camera state.
    pub const fn current(&self) -> CameraState {
        self.current
    }

    /// Target final camera state.
    pub const fn target(&self) -> CameraState {
        self.end
    }

    /// Whether the fit-to-view transition has completed.
    pub const fn is_complete(&self) -> bool {
        self.completed
    }

    /// Normalized progress in `[0.0, 1.0]`.
    pub fn progress(&self) -> f64 {
        if self.completed {
            1.0
        } else if self.duration_ms == 0 {
            0.0
        } else {
            (self.elapsed_ms / f64::from(self.duration_ms)).clamp(0.0, 1.0)
        }
    }

    /// Advances the camera transition by `dt_ms` milliseconds, returning `true` when complete.
    ///
    /// Ignores non-finite or negative `dt_ms` fail-closed. Under [`MotionPolicy::REDUCED`],
    /// snaps to exact `end` on the very first valid frame (`AC-3`).
    pub fn step(&mut self, dt_ms: f64) -> bool {
        if !dt_ms.is_finite() || dt_ms < 0.0 {
            return self.completed;
        }
        if self.completed {
            return true;
        }
        if self.duration_ms == 0 {
            self.current = self.end;
            self.completed = true;
            return true;
        }
        let dur = f64::from(self.duration_ms);
        self.elapsed_ms = (self.elapsed_ms + dt_ms).min(dur);
        if self.elapsed_ms >= dur {
            self.current = self.end;
            self.completed = true;
            true
        } else {
            let t = (self.elapsed_ms / dur).clamp(0.0, 1.0);
            self.current = lerp_camera(self.start, self.end, t);
            false
        }
    }
}

fn lerp_f64(a: f64, b: f64, t: f64) -> f64 {
    a + (b - a) * t
}

fn lerp_vec3(a: [f64; 3], b: [f64; 3], t: f64) -> [f64; 3] {
    [lerp_f64(a[0], b[0], t), lerp_f64(a[1], b[1], t), lerp_f64(a[2], b[2], t)]
}

fn lerp_camera(start: CameraState, end: CameraState, t: f64) -> CameraState {
    let raw_up = lerp_vec3(start.up, end.up, t);
    let norm_sq = raw_up[0] * raw_up[0] + raw_up[1] * raw_up[1] + raw_up[2] * raw_up[2];
    let up = if norm_sq.is_finite() && norm_sq > 1e-18 {
        let inv = norm_sq.sqrt().recip();
        [raw_up[0] * inv, raw_up[1] * inv, raw_up[2] * inv]
    } else {
        end.up
    };
    CameraState {
        eye: lerp_vec3(start.eye, end.eye, t),
        target: lerp_vec3(start.target, end.target, t),
        up,
        fov_y_rad: lerp_f64(start.fov_y_rad, end.fov_y_rad, t),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::{DensityMode, TokenPackage};

    #[test]
    fn ui_scale_validates_all_allowed_steps_and_rejects_wrap_or_non_num_cvalues() -> Result<(), ThemeTokenError> {
        assert_eq!(UiScale::default(), UiScale::PCT_100);
        let expected_factors = [0.75, 1.0, 1.25, 1.5, 1.75, 2.0];
        for ((&pct, &scale), &factor) in
            UiScale::ALLOWED_PCT.iter().zip(UiScale::ALL.iter()).zip(expected_factors.iter())
        {
            assert_eq!(UiScale::new(pct)?, scale);
            assert_eq!(UiScale::from_u16(u16::from(pct))?, scale);
            assert_eq!(scale.percent(), pct);
            assert_eq!(scale.percent_u16(), u16::from(pct));
            assert_eq!(scale.factor(), factor);
            assert_eq!(scale.factor_f32(), factor as f32);
            let cv = scale.to_cvalue();
            assert_eq!(cv, CValue::Num(f64::from(pct)));
            assert_eq!(UiScale::from_cvalue(&cv)?, scale);
        }

        // Prevent u16 -> u8 truncation wrap-around (331 % 256 == 75, 356 % 256 == 100).
        assert!(UiScale::from_u16(331).is_err());
        assert!(UiScale::from_u16(356).is_err());
        assert!(UiScale::from_u16(0).is_err());
        assert!(UiScale::new(110).is_err());

        for bad in [
            CValue::Num(0.0),
            CValue::Num(74.0),
            CValue::Num(110.0),
            CValue::Num(100.5),
            CValue::Num(-75.0),
            CValue::Num(f64::NAN),
            CValue::Num(f64::INFINITY),
            CValue::Num(f64::NEG_INFINITY),
            CValue::U64(100),
            CValue::I64(100),
            CValue::Str("100".to_string()),
            CValue::Bool(true),
            CValue::Null,
        ] {
            assert!(UiScale::from_cvalue(&bad).is_err(), "expected rejection for {bad:?}");
        }

        assert_eq!(UiScale::PCT_75.step_down(), UiScale::PCT_75);
        assert_eq!(UiScale::PCT_75.step_up(), UiScale::PCT_100);
        assert_eq!(UiScale::PCT_200.step_up(), UiScale::PCT_200);
        assert_eq!(UiScale::PCT_200.step_down(), UiScale::PCT_175);
        Ok(())
    }

    #[test]
    fn os_scale_factor_and_logical_size_sanitize_and_preserve_eq() -> Result<(), ThemeTokenError> {
        assert_eq!(OsScaleFactor::default(), OsScaleFactor::ONE);
        assert!(OsScaleFactor::new(0.5).is_ok());
        assert!(OsScaleFactor::new(8.0).is_ok());
        assert!(OsScaleFactor::ONE < OsScaleFactor::ONE_POINT_FIVE);
        assert!(OsScaleFactor::ONE_POINT_FIVE < OsScaleFactor::TWO);

        for bad in [0.0, -0.0, -1.0, 0.49, 8.01, f64::NAN, f64::INFINITY, f64::NEG_INFINITY, f64::MIN_POSITIVE / 2.0] {
            assert!(OsScaleFactor::new(bad).is_err(), "expected OsScaleFactor rejection for {bad:?}");
        }

        let neg_zero = LogicalSize::new(-0.0, -5.0);
        assert_eq!(neg_zero, LogicalSize::ZERO);
        assert_eq!(neg_zero.width().to_bits(), 0.0_f64.to_bits());
        assert_eq!(LogicalSize::new(f64::NAN, f64::INFINITY), LogicalSize::ZERO);
        let huge = LogicalSize::new(1e9, 1e9);
        assert_eq!(huge.width(), MAX_LOGICAL_DIM_PX);
        assert_eq!(huge.height(), MAX_LOGICAL_DIM_PX);
        assert!(LogicalSize::new(48.0, 48.0).is_at_least(48.0));
        assert!(!LogicalSize::new(47.99, 48.0).is_at_least(48.0));
        assert!(!LogicalSize::new(48.0, 48.0).is_at_least(f64::NAN));
        assert!(!LogicalSize::new(48.0, 48.0).is_at_least(f64::INFINITY));
        Ok(())
    }

    #[test]
    fn reduced_motion_policy_and_transitions_honor_zero_duration_and_guard_bad_dt() -> Result<(), ThemeTokenError> {
        assert_eq!(ReducedMotionSetting::default(), ReducedMotionSetting::System);
        assert_eq!(ReducedMotionSetting::On.resolve(false), MotionPolicy::REDUCED);
        assert_eq!(ReducedMotionSetting::On.resolve(true), MotionPolicy::REDUCED);
        assert_eq!(ReducedMotionSetting::Off.resolve(false), MotionPolicy::STANDARD);
        assert_eq!(ReducedMotionSetting::Off.resolve(true), MotionPolicy::STANDARD);
        assert_eq!(ReducedMotionSetting::System.resolve(false), MotionPolicy::STANDARD);
        assert_eq!(ReducedMotionSetting::System.resolve(true), MotionPolicy::REDUCED);

        // Even a malformed token with non-zero reduced_duration_ms is forced to 0 under REDUCED.
        let malformed = MotionToken { duration_ms: 200, reduced_duration_ms: 95, easing: [0.0, 0.0, 0.2, 1.0] };
        assert_eq!(MotionPolicy::REDUCED.duration_ms(&malformed), 0);
        assert_eq!(MotionPolicy::REDUCED.duration(&malformed), Duration::ZERO);
        assert_eq!(MotionPolicy::STANDARD.duration_ms(&malformed), 200);
        assert_eq!(MotionPolicy::STANDARD.duration(&malformed).as_millis(), 200);

        let pkg = TokenPackage::try_bundled()?;
        let Some(light) = pkg.resolve_theme(ThemeId::Light, DensityMode::Comfortable) else {
            return Err(ThemeTokenError::PackageInvalid {
                path: "bundled".to_string(),
                detail: "missing bundled light theme".to_string(),
            });
        };

        let all_reduced = MotionPolicy::REDUCED.resolve_all_durations_ms(light);
        assert_eq!(all_reduced.len(), 4);
        assert!(all_reduced.values().all(|&ms| ms == 0));

        // PanelTransition ignores invalid dt_ms and completes on next valid frame when reduced.
        let Some(mut p_red) = PanelTransition::panel_open(light, MotionPolicy::REDUCED) else {
            return Err(ThemeTokenError::SettingError("missing motion.panel.open".to_string()));
        };
        assert_eq!(p_red.duration_ms(), 0);
        assert!(!p_red.step(-16.0));
        assert!(!p_red.step(f64::NAN));
        assert!(!p_red.step(f64::INFINITY));
        assert!(!p_red.is_complete());
        assert!(p_red.step(16.0));
        assert!(p_red.is_complete());
        assert_eq!(p_red.progress(), 1.0);

        // CameraFitTransition under REDUCED completes on next frame; STANDARD takes multiple frames.
        let start = CameraState::default();
        let end = CameraState { eye: [10.0, 20.0, 30.0], target: [1.0, 2.0, 3.0], up: [0.0, 1.0, 0.0], fov_y_rad: 0.6 };
        let mut cam_red = CameraFitTransition::from_tokens(start, end, light, MotionPolicy::REDUCED);
        assert_eq!(cam_red.duration_ms(), 0);
        assert!(!cam_red.step(-1.0));
        assert!(!cam_red.step(f64::NAN));
        assert!(cam_red.step(16.0));
        assert!(cam_red.is_complete());
        assert_eq!(cam_red.current(), end);

        let mut cam_std = CameraFitTransition::from_tokens(start, end, light, MotionPolicy::STANDARD);
        assert_eq!(cam_std.duration_ms(), 200);
        assert!(!cam_std.step(16.0));
        assert!(!cam_std.is_complete());
        assert!(cam_std.progress() > 0.0 && cam_std.progress() < 1.0);
        assert!(cam_std.step(200.0));
        assert!(cam_std.is_complete());
        assert_eq!(cam_std.current(), end);
        Ok(())
    }
}
