//! Shipped design-token mapping module and single toolkit-visuals boundary
//! (`VIZ.SHELL.THEME.TOKENS` REQ-001, AC-5).
//!
//! This is the **only** module in `crates/fid-shell/src/` permitted to construct concrete [`Rgb8`],
//! [`Rgba`], [`PanelStyle`], [`ViewportPalette`], [`ToolkitVisuals`], or [`StatusCvdPairSpec`]
//! values from loaded design tokens. Zero hardcoded theme hexes, pixel sizes, or durations appear
//! here: every color, spacing, size, typography, motion, elevation, and status cue is loaded from
//! a `fid-design-package@1` directory or the compile-time embedded `design/tokens/**` JSON files.

use crate::error::{ShellError, ThemeTokenError};
use crate::panel::UiStyleToken;
use crate::theme::tokens::TokenPackage;
use fid_canon::CValue;
use std::collections::BTreeMap;
use std::fmt;
use std::path::Path;

/// Minimum hit target enforced by `fid-northstar audit-ui` on desktop themes (`light`/`dark`/`hc`).
pub const DESKTOP_MIN_TARGET_PX: f32 = 24.0;
/// Minimum hit target enforced by `fid-northstar audit-ui` on shop-floor kiosk theme (`floor`).
pub const FLOOR_MIN_TARGET_PX: f32 = 44.0;

/// The four Metrology Maven themes (`UX.TOKENS.COLOR`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ThemeId {
    Light,
    Dark,
    Hc,
    Floor,
}

impl ThemeId {
    /// All four themes in canonical order.
    pub const ALL: [Self; 4] = [Self::Light, Self::Dark, Self::Hc, Self::Floor];

    /// Canonical short theme string accepted by `fid-northstar audit-ui` and `design/tokens/themes/`.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Light => "light",
            Self::Dark => "dark",
            Self::Hc => "hc",
            Self::Floor => "floor",
        }
    }

    /// Canonical setting string used by `viz.shell.theme` (`REQ-VIZ.SHELL.THEME.TOKENS-003`, `AC-1`).
    pub const fn setting_str(self) -> &'static str {
        match self {
            Self::Light => "light",
            Self::Dark => "dark",
            Self::Hc => "high_contrast",
            Self::Floor => "shop_floor",
        }
    }

    /// Theme JSON filename under `tokens/themes/`.
    pub const fn file_name(self) -> &'static str {
        match self {
            Self::Light => "light.json",
            Self::Dark => "dark.json",
            Self::Hc => "hc.json",
            Self::Floor => "floor.json",
        }
    }

    /// Parses canonical short theme keys (`light`, `dark`, `hc`, `floor`).
    pub fn parse_short(s: &str) -> Option<Self> {
        match s {
            "light" => Some(Self::Light),
            "dark" => Some(Self::Dark),
            "hc" => Some(Self::Hc),
            "floor" => Some(Self::Floor),
            _ => None,
        }
    }

    /// Parses concrete `viz.shell.theme` setting values (`light`, `dark`, `high_contrast`, `shop_floor`).
    pub fn parse_setting_theme(s: &str) -> Option<Self> {
        match s {
            "light" => Some(Self::Light),
            "dark" => Some(Self::Dark),
            "high_contrast" => Some(Self::Hc),
            "shop_floor" => Some(Self::Floor),
            _ => None,
        }
    }

    /// Parses any supported theme spelling (`light`, `dark`, `hc`, `high_contrast`, `high-contrast`,
    /// `floor`, `shop_floor`, `shop-floor`).
    pub fn parse_any(s: &str) -> Option<Self> {
        match s {
            "light" => Some(Self::Light),
            "dark" => Some(Self::Dark),
            "hc" | "high_contrast" | "high-contrast" => Some(Self::Hc),
            "floor" | "shop_floor" | "shop-floor" => Some(Self::Floor),
            _ => None,
        }
    }

    /// Whether this theme requires shop-floor kiosk hit targets (`>= 44 px`).
    pub const fn is_kiosk(self) -> bool {
        matches!(self, Self::Floor)
    }
}

/// Validated design-system token name matching `fid_design_pkg::is_valid_name`
/// (`^[a-z][a-z0-9]*(\.[a-z0-9-]+)*$`).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct TokenName(String);

impl TokenName {
    /// Validates and constructs a [`TokenName`].
    pub fn parse(raw: &str) -> Result<Self, ThemeTokenError> {
        if !fid_design_pkg::is_valid_name(raw) {
            return Err(ThemeTokenError::PackageInvalid {
                path: raw.to_string(),
                detail: format!("invalid token name {raw:?}"),
            });
        }
        Ok(Self(raw.to_string()))
    }

    /// Borrowed token name string.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl AsRef<str> for TokenName {
    fn as_ref(&self) -> &str {
        self.as_str()
    }
}

impl fmt::Display for TokenName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// Opaque sRGB 8-bit color resolved strictly from loaded design tokens.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Rgb8 {
    r: u8,
    g: u8,
    b: u8,
}

impl Rgb8 {
    /// Parses a strictly opaque 7-byte `#rrggbb` hex string.
    pub fn parse_hex(s: &str) -> Result<Self, ShellError> {
        let bytes = s.as_bytes();
        if bytes.len() != 7 || bytes[0] != b'#' {
            return Err(ShellError::Data(format!("expected opaque #rrggbb hex, got {s:?}")));
        }
        let r = parse_hex_byte(bytes[1], bytes[2])?;
        let g = parse_hex_byte(bytes[3], bytes[4])?;
        let b = parse_hex_byte(bytes[5], bytes[6])?;
        Ok(Self { r, g, b })
    }

    /// Red channel (`0..=255`).
    pub const fn r(self) -> u8 {
        self.r
    }

    /// Green channel (`0..=255`).
    pub const fn g(self) -> u8 {
        self.g
    }

    /// Blue channel (`0..=255`).
    pub const fn b(self) -> u8 {
        self.b
    }

    /// Canonical lowercase `#rrggbb` hex representation.
    pub fn to_hex(self) -> String {
        format!("#{:02x}{:02x}{:02x}", self.r, self.g, self.b)
    }

    /// Raw `[r, g, b]` byte triple.
    pub const fn to_array(self) -> [u8; 3] {
        [self.r, self.g, self.b]
    }
}

/// 8-bit sRGB + alpha color (`#rrggbb` -> `a = 255`, `#rrggbbaa` -> explicit `a`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Rgba {
    r: u8,
    g: u8,
    b: u8,
    a: u8,
}

impl Rgba {
    /// Parses a `#rrggbb` (opaque, `a = 255`) or `#rrggbbaa` hex string.
    pub fn parse_hex(s: &str) -> Result<Self, ShellError> {
        let bytes = s.as_bytes();
        if (bytes.len() != 7 && bytes.len() != 9) || bytes[0] != b'#' {
            return Err(ShellError::Data(format!("expected #rrggbb or #rrggbbaa hex, got {s:?}")));
        }
        let r = parse_hex_byte(bytes[1], bytes[2])?;
        let g = parse_hex_byte(bytes[3], bytes[4])?;
        let b = parse_hex_byte(bytes[5], bytes[6])?;
        let a = if bytes.len() == 9 { parse_hex_byte(bytes[7], bytes[8])? } else { 255 };
        Ok(Self { r, g, b, a })
    }

    /// Promotes an opaque [`Rgb8`] to [`Rgba`] with `a = 255`.
    pub const fn from_rgb8(c: Rgb8) -> Self {
        Self { r: c.r, g: c.g, b: c.b, a: 255 }
    }

    /// Returns `Some(Rgb8)` when `self.a == 255`, else `None`.
    pub const fn to_rgb8_opaque(self) -> Option<Rgb8> {
        if self.a == 255 {
            Some(Rgb8 { r: self.r, g: self.g, b: self.b })
        } else {
            None
        }
    }

    /// Extracts the RGB channels, dropping alpha.
    pub const fn to_rgb8(self) -> Rgb8 {
        Rgb8 { r: self.r, g: self.g, b: self.b }
    }

    /// Red channel (`0..=255`).
    pub const fn r(self) -> u8 {
        self.r
    }

    /// Green channel (`0..=255`).
    pub const fn g(self) -> u8 {
        self.g
    }

    /// Blue channel (`0..=255`).
    pub const fn b(self) -> u8 {
        self.b
    }

    /// Alpha channel (`0..=255`).
    pub const fn a(self) -> u8 {
        self.a
    }

    /// Raw `[r, g, b]` triple.
    pub const fn rgb_array(self) -> [u8; 3] {
        [self.r, self.g, self.b]
    }

    /// Raw `[r, g, b, a]` quadruple.
    pub const fn rgba_array(self) -> [u8; 4] {
        [self.r, self.g, self.b, self.a]
    }

    /// Canonical lowercase hex (`#rrggbb` when opaque `a == 255`, else `#rrggbbaa`).
    pub fn to_hex(self) -> String {
        if self.a == 255 {
            format!("#{:02x}{:02x}{:02x}", self.r, self.g, self.b)
        } else {
            format!("#{:02x}{:02x}{:02x}{:02x}", self.r, self.g, self.b, self.a)
        }
    }
}

fn parse_hex_nibble(b: u8) -> Result<u8, ShellError> {
    match b {
        b'0'..=b'9' => Ok(b - b'0'),
        b'a'..=b'f' => Ok(b - b'a' + 10),
        b'A'..=b'F' => Ok(b - b'A' + 10),
        _ => Err(ShellError::Data(format!("invalid hex digit byte 0x{b:02x}"))),
    }
}

fn parse_hex_byte(hi: u8, lo: u8) -> Result<u8, ShellError> {
    Ok((parse_hex_nibble(hi)? << 4) | parse_hex_nibble(lo)?)
}

/// UI spacing density mode (`tokens/density/{comfortable,compact}.json`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum DensityMode {
    #[default]
    Comfortable,
    Compact,
}

impl DensityMode {
    /// Both density modes in canonical order.
    pub const ALL: [Self; 2] = [Self::Comfortable, Self::Compact];

    /// Canonical lowercase wire string (`"comfortable"` or `"compact"`).
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Comfortable => "comfortable",
            Self::Compact => "compact",
        }
    }

    /// Parses `"comfortable"` or `"compact"`.
    pub fn parse(raw: &str) -> Option<Self> {
        match raw {
            "comfortable" => Some(Self::Comfortable),
            "compact" => Some(Self::Compact),
            _ => None,
        }
    }
}

/// Resolved typography scale role (`tokens/type.tokens.json`).
#[derive(Debug, Clone, PartialEq)]
pub struct TypeToken {
    pub font_family: String,
    pub font_size_px: f32,
    pub font_weight: u16,
    pub line_height: f32,
    pub font_feature_settings: Vec<String>,
}

impl TypeToken {
    /// Whether tabular numerals (`"tnum"`) are enabled on this role.
    pub fn tabular_numerals(&self) -> bool {
        self.font_feature_settings.iter().any(|f| f == "tnum")
    }
}

/// Resolved motion token (`tokens/motion.tokens.json`).
#[derive(Debug, Clone, PartialEq)]
pub struct MotionToken {
    pub duration_ms: u32,
    pub reduced_duration_ms: u32,
    pub easing: [f64; 4],
}

impl MotionToken {
    /// Effective duration in milliseconds honoring reduced-motion preference (`VIZ.SHELL.THEME.SCALE`).
    ///
    /// Per `REQ-VIZ.SHELL.THEME.SCALE-003`, when `reduced` is `true`, every animation duration
    /// from motion tokens is unconditionally `0` ms.
    pub const fn effective_duration_ms(&self, reduced: bool) -> u32 {
        if reduced {
            0
        } else {
            self.duration_ms
        }
    }

    /// Standard (non-reduced) animation duration as [`std::time::Duration`].
    ///
    /// Constructed strictly inside `theme::map` so all other `fid-shell` modules stay free of
    /// literal duration constructors (`VIZ.SHELL.THEME.TOKENS` AC-5).
    pub fn normal_duration(&self) -> std::time::Duration {
        std::time::Duration::from_millis(u64::from(self.duration_ms))
    }

    /// Effective animation duration as [`std::time::Duration`], returning
    /// [`std::time::Duration::ZERO`] unconditionally when `reduced` is `true`
    /// (`REQ-VIZ.SHELL.THEME.SCALE-003`).
    pub fn effective_duration(&self, reduced: bool) -> std::time::Duration {
        if reduced {
            std::time::Duration::ZERO
        } else {
            self.normal_duration()
        }
    }
}

/// Resolved elevation level (`tokens/elevation.tokens.json`).
#[derive(Debug, Clone, PartialEq)]
pub struct ElevationToken {
    pub offset_x_px: f32,
    pub offset_y_px: f32,
    pub blur_px: f32,
    pub spread_px: f32,
    pub color: Rgba,
    pub surface_role: Option<String>,
    pub border_role: Option<String>,
}

/// Resolved foreground, background, and optional border colors for one UI element.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PanelStyle {
    pub fg: Rgb8,
    pub bg: Rgb8,
    pub border: Option<Rgb8>,
}

/// Token-derived 3D viewport palette (`clear`, reference grid, and metrology bore accent).
///
/// Constructed exclusively from loaded [`ThemeTokens`] so [`crate::viewport`] contains zero
/// hardcoded RGB bytes or arithmetic color literals.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ViewportPalette {
    pub clear_srgb: [u8; 3],
    pub grid_srgb: [u8; 3],
    pub accent_srgb: [u8; 3],
}

/// Single mapped toolkit visual bundle produced from [`ThemeTokens`] (`REQ-VIZ.SHELL.THEME.TOKENS-001`).
///
/// Isolates every concrete style projection in `theme::map` so shell widgets, panels, and future
/// native adapters consume pre-mapped visuals without embedding literal colors, sizes, or timings.
#[derive(Debug, Clone, PartialEq)]
pub struct ToolkitVisuals {
    pub theme: ThemeId,
    pub density: DensityMode,
    pub window_surface: PanelStyle,
    pub raised_panel: PanelStyle,
    pub sunken_well: PanelStyle,
    pub primary_button: PanelStyle,
    pub primary_button_hover: PanelStyle,
    pub secondary_button: PanelStyle,
    pub input_default: PanelStyle,
    pub input_focused: PanelStyle,
    pub table_header: PanelStyle,
    pub table_selected_row: PanelStyle,
    pub value_measured: PanelStyle,
    pub value_claimed: PanelStyle,
    pub agent_proposal: PanelStyle,
    pub status_conforms: PanelStyle,
    pub status_nonconforms: PanelStyle,
    pub status_indeterminate: PanelStyle,
    pub status_not_decidable: PanelStyle,
    pub status_not_evaluated: PanelStyle,
    pub status_stale: PanelStyle,
    pub focus_ring: Rgba,
    pub link_text: Rgba,
    pub viewport_palette: ViewportPalette,
    pub body_font_size_px: f32,
    pub space_inset_md_px: f32,
    pub space_gap_sm_px: f32,
    pub target_min_px: f32,
}

/// Maps resolved [`ThemeTokens`] into concrete toolkit-neutral [`ToolkitVisuals`] inside the single
/// style-mapping boundary (`REQ-VIZ.SHELL.THEME.TOKENS-001`).
pub fn to_toolkit_visuals(tokens: &ThemeTokens) -> ToolkitVisuals {
    let comp_or =
        |comp_key: &str, fallback: Rgb8| -> Rgb8 { tokens.color.get(comp_key).map_or(fallback, |c| c.to_rgb8()) };
    ToolkitVisuals {
        theme: tokens.id,
        density: tokens.density,
        window_surface: tokens.resolve_style(UiStyleToken::TextPrimary, UiStyleToken::SurfaceBase, None),
        raised_panel: tokens.resolve_style(
            UiStyleToken::TextPrimary,
            UiStyleToken::SurfaceRaised,
            Some(UiStyleToken::BorderSubtle),
        ),
        sunken_well: tokens.resolve_style(
            UiStyleToken::TextSecondary,
            UiStyleToken::SurfaceSunken,
            Some(UiStyleToken::BorderSubtle),
        ),
        primary_button: PanelStyle {
            fg: comp_or("comp.button.fg.primary", tokens.brand_on_accent),
            bg: comp_or("comp.button.bg.primary", tokens.brand_accent),
            border: Some(comp_or("comp.button.bg.primary", tokens.brand_accent)),
        },
        primary_button_hover: PanelStyle {
            fg: comp_or("comp.button.fg.primary", tokens.brand_on_accent),
            bg: comp_or("comp.button.bg.primary-hover", tokens.brand_accent_hover),
            border: Some(comp_or("comp.button.bg.primary-hover", tokens.brand_accent_hover)),
        },
        secondary_button: PanelStyle {
            fg: comp_or("comp.button.fg.secondary", tokens.text_primary),
            bg: tokens.surface_base,
            border: Some(comp_or("comp.button.border.secondary", tokens.border_strong)),
        },
        input_default: PanelStyle {
            fg: comp_or("comp.input.fg.default", tokens.text_primary),
            bg: comp_or("comp.input.bg.default", tokens.surface_base),
            border: Some(comp_or("comp.input.border.default", tokens.border_strong)),
        },
        input_focused: PanelStyle {
            fg: comp_or("comp.input.fg.default", tokens.text_primary),
            bg: comp_or("comp.input.bg.default", tokens.surface_base),
            border: Some(comp_or("comp.input.border.focus", tokens.focus_ring)),
        },
        table_header: PanelStyle {
            fg: comp_or("comp.table.fg.header", tokens.text_secondary),
            bg: comp_or("comp.table.bg.header", tokens.surface_sunken),
            border: Some(comp_or("comp.table.border.row", tokens.border_subtle)),
        },
        table_selected_row: PanelStyle {
            fg: tokens.text_primary,
            bg: comp_or("comp.table.bg.selected", tokens.brand_subtle),
            border: Some(comp_or("comp.table.border.row", tokens.border_subtle)),
        },
        value_measured: PanelStyle {
            fg: comp_or("comp.value.fg.measured", tokens.text_value_measured),
            bg: tokens.surface_raised,
            border: Some(tokens.border_subtle),
        },
        value_claimed: PanelStyle {
            fg: comp_or("comp.value.fg.claimed", tokens.text_value_claimed),
            bg: comp_or("comp.value.bg.claimed", tokens.surface_value_claimed),
            border: Some(comp_or("comp.value.border.claimed", tokens.border_value_claimed)),
        },
        agent_proposal: tokens.resolve_style(
            UiStyleToken::AgentText,
            UiStyleToken::AgentSurface,
            Some(UiStyleToken::AgentAccent),
        ),
        status_conforms: tokens.resolve_style(
            UiStyleToken::StatusConforms,
            UiStyleToken::SurfaceRaised,
            Some(UiStyleToken::BorderSubtle),
        ),
        status_nonconforms: tokens.resolve_style(
            UiStyleToken::StatusNonconforms,
            UiStyleToken::SurfaceRaised,
            Some(UiStyleToken::BorderSubtle),
        ),
        status_indeterminate: tokens.resolve_style(
            UiStyleToken::StatusIndeterminate,
            UiStyleToken::SurfaceRaised,
            Some(UiStyleToken::BorderSubtle),
        ),
        status_not_decidable: tokens.resolve_style(
            UiStyleToken::StatusNotDecidable,
            UiStyleToken::SurfaceRaised,
            Some(UiStyleToken::BorderSubtle),
        ),
        status_not_evaluated: tokens.resolve_style(
            UiStyleToken::StatusNotEvaluated,
            UiStyleToken::SurfaceRaised,
            Some(UiStyleToken::BorderSubtle),
        ),
        status_stale: tokens.resolve_style(
            UiStyleToken::StatusStale,
            UiStyleToken::SurfaceRaised,
            Some(UiStyleToken::BorderSubtle),
        ),
        focus_ring: Rgba::from_rgb8(tokens.focus_ring),
        link_text: Rgba::from_rgb8(tokens.text_link),
        viewport_palette: tokens.viewport_palette(),
        body_font_size_px: tokens.body_font_size_px(),
        space_inset_md_px: tokens.space_inset_md_px(),
        space_gap_sm_px: tokens.space_gap_sm_px(),
        target_min_px: tokens.target_min_px,
    }
}

/// Non-color cue loaded from `tokens/status.json` (`P-NOCOLOR`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StatusCue {
    pub key: String,
    pub glyph: String,
    pub text: String,
}

/// Machado (2009) CVD status-pair entry for out-of-process `fid-northstar audit-ui`.
#[derive(Debug, Clone, PartialEq)]
pub struct StatusCvdPairSpec {
    pub id: String,
    pub theme: ThemeId,
    pub a_label: String,
    pub a_hex: String,
    pub a_glyph: String,
    pub a_text: String,
    pub b_label: String,
    pub b_hex: String,
    pub b_glyph: String,
    pub b_text: String,
    pub min_delta_e: f64,
}

/// Resolved semantic color palette, component colors, spacing, sizes, typography, motion, and
/// elevation tokens for one active theme and density (`VIZ.SHELL.THEME.TOKENS`).
#[derive(Debug, Clone, PartialEq)]
pub struct ThemeTokens {
    pub id: ThemeId,
    pub density: DensityMode,
    pub agent_accent: Rgb8,
    pub agent_surface: Rgb8,
    pub agent_text: Rgb8,
    pub surface_base: Rgb8,
    pub surface_raised: Rgb8,
    pub surface_sunken: Rgb8,
    pub surface_inverse: Rgb8,
    pub surface_value_claimed: Rgb8,
    pub text_primary: Rgb8,
    pub text_secondary: Rgb8,
    pub text_muted: Rgb8,
    pub text_inverse: Rgb8,
    pub text_link: Rgb8,
    pub text_value_claimed: Rgb8,
    pub text_value_measured: Rgb8,
    pub status_conforms: Rgb8,
    pub status_indeterminate: Rgb8,
    pub status_nonconforms: Rgb8,
    pub status_not_decidable: Rgb8,
    pub status_stale: Rgb8,
    pub status_not_evaluated: Rgb8,
    pub brand_accent: Rgb8,
    pub brand_accent_hover: Rgb8,
    pub brand_on_accent: Rgb8,
    pub brand_subtle: Rgb8,
    pub focus_ring: Rgb8,
    pub border_strong: Rgb8,
    pub border_subtle: Rgb8,
    pub border_value_claimed: Rgb8,
    pub target_min_px: f32,
    /// Legacy opaque semantic color map retained for M14a compatibility.
    pub all_bindings: BTreeMap<String, Rgb8>,
    /// All resolved semantic (`sem.*`) and component (`comp.*`) color tokens.
    pub color: BTreeMap<String, Rgba>,
    /// All resolved spacing tokens (`prim.space.*` and `sem.space.*` for active density) in logical px.
    pub space: BTreeMap<String, f32>,
    /// All resolved size tokens (`size.target.min`, etc.) in logical px for active theme & density.
    pub size: BTreeMap<String, f32>,
    /// All resolved typography roles (`type.<role>`, stripped of trailing `.<theme>`).
    pub type_scale: BTreeMap<String, TypeToken>,
    /// All resolved motion groups (`motion.<group>.<name>`).
    pub motion: BTreeMap<String, MotionToken>,
    /// All resolved elevation levels (`elev.<n>`).
    pub elevation: BTreeMap<String, ElevationToken>,
}

impl ThemeTokens {
    /// Resolves any of the 29 semantic [`UiStyleToken`] slots to its loaded sRGB color.
    pub const fn color_of(&self, token: UiStyleToken) -> Rgb8 {
        match token {
            UiStyleToken::AgentAccent => self.agent_accent,
            UiStyleToken::AgentSurface => self.agent_surface,
            UiStyleToken::AgentText => self.agent_text,
            UiStyleToken::BorderStrong => self.border_strong,
            UiStyleToken::BorderSubtle => self.border_subtle,
            UiStyleToken::BorderValueClaimed => self.border_value_claimed,
            UiStyleToken::BrandAccent => self.brand_accent,
            UiStyleToken::BrandAccentHover => self.brand_accent_hover,
            UiStyleToken::BrandOnAccent => self.brand_on_accent,
            UiStyleToken::BrandSubtle => self.brand_subtle,
            UiStyleToken::FocusRing => self.focus_ring,
            UiStyleToken::StatusConforms => self.status_conforms,
            UiStyleToken::StatusIndeterminate => self.status_indeterminate,
            UiStyleToken::StatusNonconforms => self.status_nonconforms,
            UiStyleToken::StatusNotDecidable => self.status_not_decidable,
            UiStyleToken::StatusNotEvaluated => self.status_not_evaluated,
            UiStyleToken::StatusStale => self.status_stale,
            UiStyleToken::SurfaceBase => self.surface_base,
            UiStyleToken::SurfaceInverse => self.surface_inverse,
            UiStyleToken::SurfaceRaised => self.surface_raised,
            UiStyleToken::SurfaceSunken => self.surface_sunken,
            UiStyleToken::SurfaceValueClaimed => self.surface_value_claimed,
            UiStyleToken::TextInverse => self.text_inverse,
            UiStyleToken::TextLink => self.text_link,
            UiStyleToken::TextMuted => self.text_muted,
            UiStyleToken::TextPrimary => self.text_primary,
            UiStyleToken::TextSecondary => self.text_secondary,
            UiStyleToken::TextValueClaimed => self.text_value_claimed,
            UiStyleToken::TextValueMeasured => self.text_value_measured,
        }
    }

    /// Looks up any resolved semantic or component color token by dotted name.
    pub fn rgba_of(&self, name: &str) -> Option<Rgba> {
        self.color.get(name).copied()
    }

    /// Resolves a foreground/background/border token triple into a concrete [`PanelStyle`].
    pub const fn resolve_style(&self, fg: UiStyleToken, bg: UiStyleToken, border: Option<UiStyleToken>) -> PanelStyle {
        PanelStyle {
            fg: self.color_of(fg),
            bg: self.color_of(bg),
            border: match border {
                Some(b) => Some(self.color_of(b)),
                None => None,
            },
        }
    }

    /// Derives the 3D viewport's token-backed [`ViewportPalette`] with zero hardcoded literals.
    pub const fn viewport_palette(&self) -> ViewportPalette {
        ViewportPalette {
            clear_srgb: self.surface_sunken.to_array(),
            grid_srgb: self.border_subtle.to_array(),
            accent_srgb: self.brand_accent.to_array(),
        }
    }

    /// Produces the single mapped [`ToolkitVisuals`] bundle for this theme (`REQ-001`).
    pub fn to_toolkit_visuals(&self) -> ToolkitVisuals {
        to_toolkit_visuals(self)
    }

    /// Body font size in logical pixels loaded from `type.body.<theme>` (`REQ-001`).
    pub fn body_font_size_px(&self) -> f32 {
        self.type_scale.get("type.body").or_else(|| self.type_scale.values().next()).map_or(0.0, |t| t.font_size_px)
    }

    /// Medium inset padding in logical pixels loaded from `sem.space.inset.md` (`REQ-001`).
    pub fn space_inset_md_px(&self) -> f32 {
        self.space.get("sem.space.inset.md").copied().unwrap_or(0.0)
    }

    /// Small control gap in logical pixels loaded from `sem.space.gap.sm` (`REQ-001`).
    pub fn space_gap_sm_px(&self) -> f32 {
        self.space.get("sem.space.gap.sm").copied().unwrap_or(0.0)
    }

    /// Resolved motion duration in milliseconds for `name`, honoring `reduced` motion preference.
    pub fn motion_duration_ms(&self, name: &str, reduced: bool) -> Option<u32> {
        self.motion.get(name).map(|m| m.effective_duration_ms(reduced))
    }

    /// Effective minimum interactive hit target at `scale_pct` (`75..=200`), honoring both
    /// the active theme's `target_min_px` (`REQ-VIZ.SHELL.THEME.SCALE-002`) and
    /// `fid-northstar audit-ui`'s kiosk 44 px / desktop 24 px floors.
    pub fn effective_target_min_px(&self, scale_pct: u16) -> f32 {
        let scale = f32::from(scale_pct) / 100.0;
        let scaled = (self.target_min_px * scale).round();
        let floor = if self.id.is_kiosk() { FLOOR_MIN_TARGET_PX } else { DESKTOP_MIN_TARGET_PX };
        let min_logical = self.target_min_px.max(floor);
        scaled.max(min_logical)
    }

    /// Minimum WCAG contrast ratio required by `fid-northstar audit-ui` for text probes on this theme.
    pub const fn text_min_wcag(&self) -> f64 {
        match self.id {
            ThemeId::Hc => 7.0,
            ThemeId::Light | ThemeId::Dark | ThemeId::Floor => 4.5,
        }
    }

    /// APCA `|Lc|` floor for body-text probes (`>= 75.0 Lc` across all 4 themes; North Star
    /// `p2.tokens.min_apca_lc_text`).
    pub const fn text_min_apca_lc(&self) -> f64 {
        75.0
    }

    /// APCA `|Lc|` floor for status-label probes, drawn in a `sem.status.*` colour next to the
    /// state's glyph (D-061; North Star `p2.tokens.min_apca_lc_status`). High contrast keeps 75,
    /// the mandatory text floor of `fid-northstar audit-ui` for that theme.
    pub const fn status_min_apca_lc(&self) -> f64 {
        match self.id {
            ThemeId::Hc => 75.0,
            ThemeId::Light | ThemeId::Dark | ThemeId::Floor => 60.0,
        }
    }

    /// Serializes resolved tokens into deterministic D0 canonical JSON [`CValue`] (`AC-1`).
    pub fn to_cvalue(&self) -> CValue {
        let mut color_obj = BTreeMap::new();
        for (k, v) in &self.color {
            color_obj.insert(k.clone(), CValue::Str(v.to_hex()));
        }

        let mut space_obj = BTreeMap::new();
        for (k, v) in &self.space {
            space_obj.insert(k.clone(), CValue::Num(f32_to_clean_f64(*v)));
        }

        let mut size_obj = BTreeMap::new();
        for (k, v) in &self.size {
            size_obj.insert(k.clone(), CValue::Num(f32_to_clean_f64(*v)));
        }

        let mut type_obj = BTreeMap::new();
        for (k, t) in &self.type_scale {
            let mut m = BTreeMap::new();
            m.insert("font_family".to_string(), CValue::Str(t.font_family.clone()));
            m.insert(
                "font_feature_settings".to_string(),
                CValue::Arr(t.font_feature_settings.iter().cloned().map(CValue::Str).collect()),
            );
            m.insert("font_size_px".to_string(), CValue::Num(f32_to_clean_f64(t.font_size_px)));
            m.insert("font_weight".to_string(), CValue::Num(f64::from(t.font_weight)));
            m.insert("line_height".to_string(), CValue::Num(f32_to_clean_f64(t.line_height)));
            type_obj.insert(k.clone(), CValue::Obj(m));
        }

        let mut motion_obj = BTreeMap::new();
        for (k, mt) in &self.motion {
            let mut m = BTreeMap::new();
            m.insert("duration_ms".to_string(), CValue::Num(f64::from(mt.duration_ms)));
            m.insert(
                "easing".to_string(),
                CValue::Arr(mt.easing.iter().map(|&e| CValue::Num(normalize_f64(e))).collect()),
            );
            m.insert("reduced_duration_ms".to_string(), CValue::Num(f64::from(mt.reduced_duration_ms)));
            motion_obj.insert(k.clone(), CValue::Obj(m));
        }

        let mut elev_obj = BTreeMap::new();
        for (k, el) in &self.elevation {
            let mut m = BTreeMap::new();
            m.insert("blur_px".to_string(), CValue::Num(f32_to_clean_f64(el.blur_px)));
            if let Some(border) = &el.border_role {
                m.insert("border_role".to_string(), CValue::Str(border.clone()));
            }
            m.insert("color".to_string(), CValue::Str(el.color.to_hex()));
            m.insert("offset_x_px".to_string(), CValue::Num(f32_to_clean_f64(el.offset_x_px)));
            m.insert("offset_y_px".to_string(), CValue::Num(f32_to_clean_f64(el.offset_y_px)));
            m.insert("spread_px".to_string(), CValue::Num(f32_to_clean_f64(el.spread_px)));
            if let Some(surface) = &el.surface_role {
                m.insert("surface_role".to_string(), CValue::Str(surface.clone()));
            }
            elev_obj.insert(k.clone(), CValue::Obj(m));
        }

        let mut root = BTreeMap::new();
        root.insert("color".to_string(), CValue::Obj(color_obj));
        root.insert("density".to_string(), CValue::Str(self.density.as_str().to_string()));
        root.insert("elevation".to_string(), CValue::Obj(elev_obj));
        root.insert("motion".to_string(), CValue::Obj(motion_obj));
        root.insert("size".to_string(), CValue::Obj(size_obj));
        root.insert("space".to_string(), CValue::Obj(space_obj));
        root.insert("theme".to_string(), CValue::Str(self.id.setting_str().to_string()));
        root.insert("theme_short".to_string(), CValue::Str(self.id.as_str().to_string()));
        root.insert("type_scale".to_string(), CValue::Obj(type_obj));
        CValue::Obj(root)
    }

    /// Serializes resolved tokens as RFC 8785 canonical JSON bytes (`D0`, `AC-1`).
    pub fn canonical_bytes(&self) -> Result<Vec<u8>, ShellError> {
        Ok(fid_canon::to_canonical_bytes(&self.to_cvalue())?)
    }
}

pub(crate) fn f32_to_clean_f64(v: f32) -> f64 {
    if v == 0.0 {
        return 0.0;
    }
    format!("{v}").parse::<f64>().unwrap_or_else(|_| f64::from(v))
}

fn normalize_f64(v: f64) -> f64 {
    if v == 0.0 {
        0.0
    } else {
        v
    }
}

/// Complete resolved token bundle across all four themes plus status cues and CVD pairs.
#[derive(Debug, Clone)]
pub struct TokenBundle {
    pub themes: BTreeMap<ThemeId, ThemeTokens>,
    pub status_cues: BTreeMap<String, StatusCue>,
    pub status_pairs: Vec<StatusCvdPairSpec>,
}

impl TokenBundle {
    /// Loads and resolves all tokens from `<repo_root>/design/tokens` (or any tokens directory).
    pub fn load_from_dir(tokens_dir: &Path) -> Result<Self, ShellError> {
        let pkg = TokenPackage::load_tokens_dir(tokens_dir)?;
        Ok(pkg.to_bundle(DensityMode::Comfortable))
    }

    /// Retrieves resolved tokens for `theme`.
    pub fn theme(&self, theme: ThemeId) -> Result<&ThemeTokens, ShellError> {
        self.themes.get(&theme).ok_or_else(|| ShellError::Data(format!("theme {} not loaded", theme.as_str())))
    }
}

/// Compile-time embedded UX token files from `design/tokens/**` used strictly for
/// [`TokenPackage::bundled`] fallback (`REQ-VIZ.SHELL.THEME.TOKENS-002`, `AC-4`).
///
/// Zero hardcoded color, spacing, size, type, or motion literals exist in Rust source.
pub(crate) struct BundledTokenFiles {
    pub dtcg_files: &'static [(&'static str, &'static str)],
    pub themes: &'static [(ThemeId, &'static str)],
    pub density_comfortable: &'static str,
    pub density_compact: &'static str,
    pub brand_tier: &'static str,
    pub status: &'static str,
    pub fonts: &'static str,
    pub palette_catalogue: &'static str,
    pub palette_default: (&'static str, &'static str),
    pub elevation_raw: &'static str,
}

pub(crate) const BUNDLED_TOKEN_FILES: BundledTokenFiles = BundledTokenFiles {
    dtcg_files: &[
        (
            "tokens/primitive/color.tokens.json",
            include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/../../design/tokens/primitive/color.tokens.json")),
        ),
        (
            "tokens/semantic/color.tokens.json",
            include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/../../design/tokens/semantic/color.tokens.json")),
        ),
        (
            "tokens/component/button.tokens.json",
            include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/../../design/tokens/component/button.tokens.json")),
        ),
        (
            "tokens/component/input.tokens.json",
            include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/../../design/tokens/component/input.tokens.json")),
        ),
        (
            "tokens/component/table.tokens.json",
            include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/../../design/tokens/component/table.tokens.json")),
        ),
        (
            "tokens/component/value.tokens.json",
            include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/../../design/tokens/component/value.tokens.json")),
        ),
        (
            "tokens/space.tokens.json",
            include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/../../design/tokens/space.tokens.json")),
        ),
        (
            "tokens/size.tokens.json",
            include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/../../design/tokens/size.tokens.json")),
        ),
        (
            "tokens/type.tokens.json",
            include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/../../design/tokens/type.tokens.json")),
        ),
        (
            "tokens/motion.tokens.json",
            include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/../../design/tokens/motion.tokens.json")),
        ),
        (
            "tokens/elevation.tokens.json",
            include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/../../design/tokens/elevation.tokens.json")),
        ),
    ],
    themes: &[
        (ThemeId::Light, include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/../../design/tokens/themes/light.json"))),
        (ThemeId::Dark, include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/../../design/tokens/themes/dark.json"))),
        (ThemeId::Hc, include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/../../design/tokens/themes/hc.json"))),
        (ThemeId::Floor, include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/../../design/tokens/themes/floor.json"))),
    ],
    density_comfortable: include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../design/tokens/density/comfortable.json"
    )),
    density_compact: include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/../../design/tokens/density/compact.json")),
    brand_tier: include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/../../design/tokens/brand-tier.json")),
    status: include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/../../design/tokens/status.json")),
    fonts: include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/../../design/tokens/fonts.json")),
    palette_catalogue: include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../design/tokens/palettes/catalogue.json"
    )),
    palette_default: (
        "pal.step.cvd@1",
        include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/../../design/tokens/palettes/pal.step.cvd@1.json")),
    ),
    elevation_raw: include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/../../design/tokens/elevation.tokens.json")),
};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rgb8_and_rgba_parse_hex_validate_strictly() -> Result<(), ShellError> {
        let c = Rgb8::parse_hex("#1c1d1f")?;
        assert_eq!(c.to_hex(), "#1c1d1f");
        assert_eq!(c.to_array(), [0x1c, 0x1d, 0x1f]);
        for bad in ["#1c1d1fff", "1c1d1f", "#fff", "#gggggg", ""] {
            assert!(Rgb8::parse_hex(bad).is_err(), "expected error for {bad:?}");
        }

        let opaque = Rgba::parse_hex("#1c1d1f")?;
        assert_eq!(opaque.a(), 255);
        assert_eq!(opaque.to_hex(), "#1c1d1f");
        assert_eq!(opaque.to_rgb8_opaque(), Some(c));

        let semi = Rgba::parse_hex("#0000001f")?;
        assert_eq!(semi.rgba_array(), [0, 0, 0, 0x1f]);
        assert_eq!(semi.to_hex(), "#0000001f");
        assert_eq!(semi.to_rgb8_opaque(), None);
        for bad in ["#12345", "#1234567", "#123456789", "000000", ""] {
            assert!(Rgba::parse_hex(bad).is_err(), "expected Rgba error for {bad:?}");
        }
        Ok(())
    }

    #[test]
    fn theme_id_setting_round_trip_and_aliases() {
        for id in ThemeId::ALL {
            assert_eq!(ThemeId::parse_short(id.as_str()), Some(id));
            assert_eq!(ThemeId::parse_setting_theme(id.setting_str()), Some(id));
            assert_eq!(ThemeId::parse_any(id.as_str()), Some(id));
            assert_eq!(ThemeId::parse_any(id.setting_str()), Some(id));
        }
        assert_eq!(ThemeId::parse_any("high-contrast"), Some(ThemeId::Hc));
        assert_eq!(ThemeId::parse_any("shop-floor"), Some(ThemeId::Floor));
        assert_eq!(ThemeId::parse_setting_theme("hc"), None);
        assert_eq!(ThemeId::parse_setting_theme("system"), None);
    }

    #[test]
    fn loads_repo_tokens_and_derives_viewport_palette_and_visuals() -> Result<(), ShellError> {
        let repo_root = Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .and_then(Path::parent)
            .ok_or_else(|| ShellError::Io("repo root".into()))?;
        let bundle = TokenBundle::load_from_dir(&repo_root.join("design/tokens"))?;
        assert_eq!(bundle.status_pairs.len(), 8);
        let floor = bundle.theme(ThemeId::Floor)?;
        assert!(floor.effective_target_min_px(75) >= 44.0);
        assert_eq!(floor.body_font_size_px(), 18.0);
        let light = bundle.theme(ThemeId::Light)?;
        assert!(light.effective_target_min_px(75) >= 24.0);
        assert_eq!(light.body_font_size_px(), 14.0);
        assert_eq!(light.space_inset_md_px(), 12.0);
        assert_eq!(light.space_gap_sm_px(), 8.0);
        assert_eq!(light.motion_duration_ms("motion.panel.open", false), Some(200));
        assert_eq!(light.motion_duration_ms("motion.panel.open", true), Some(0));
        assert_eq!(light.color.len(), 47); // 29 semantic + 18 component
        assert_eq!(light.type_scale.len(), 10);
        assert_eq!(light.elevation.len(), 3);
        let visuals = to_toolkit_visuals(light);
        assert_eq!(visuals.viewport_palette, light.viewport_palette());
        assert_ne!(visuals.viewport_palette.clear_srgb, visuals.viewport_palette.accent_srgb);
        Ok(())
    }
}
