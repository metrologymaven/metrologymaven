//! Runtime design-system token package loader, theme switching via `viz.shell.theme`,
//! white-label brand-tier skin validation, and `VIZ.OVERLAY.STATUS` palette guard contract
//! (`VIZ.SHELL.THEME.TOKENS`, `REQ-001`..`REQ-005`).
//!
//! This module contains **zero** literal color values, **zero** `Duration::from_*` calls, and
//! **zero** shipped dependencies on `[core]` crates other than `fid-bus-api` (`lint-allowlist.toml`).

use crate::bus::ShellBus;
use crate::error::ThemeTokenError;
use crate::theme::l10n::{CatalogSet, CatalogUiText, FontFallbackChain, LanguageSetting, LanguageTag, ScriptFontTable};
use crate::theme::logo::{decode_logo_bytes, decode_logo_file, LogoAsset, MAX_LOGO_BYTES};
use crate::theme::map::{
    to_toolkit_visuals, DensityMode, ElevationToken, MotionToken, Rgb8, Rgba, StatusCue, StatusCvdPairSpec, ThemeId,
    ThemeTokens, TokenBundle, TokenName, ToolkitVisuals, TypeToken, ViewportPalette, BUNDLED_TOKEN_FILES,
};
use crate::theme::scale::{
    EffectiveScale, MotionPolicy, OsScaleFactor, PanelScaleContext, PanelTransition, ReducedMotionSetting,
    SystemDisplayProbe, UiScale,
};
use fid_canon::CValue;
use fid_design_pkg::{
    tokens as dtcg, Code, Package, FORMAT_ID, MAX_ALIAS_DEPTH, MAX_FILE_BYTES, MAX_JSON_DEPTH, TOKEN_FORMAT_ID,
};
use fid_surface::{Envelope, Outcome};
use fid_types::CommandId;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::fs::{self, File};
use std::io::Read as _;
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, OnceLock};

/// Maximum JSON size accepted for a skin manifest (`256 KiB`).
pub const MAX_SKIN_BYTES: usize = 256 * 1024;
/// Maximum JSON nesting depth accepted for a skin manifest.
pub const MAX_SKIN_DEPTH: usize = 16;
/// Skin manifest format identifier for `fid-shell`.
pub const SHELL_SKIN_FORMAT: &str = "fid-shell-skin@1";
/// Overlay status-skin format identifier (rejected with `SkinRejected` if loaded as a shell skin).
pub const OVERLAY_STATUS_SKIN_FORMAT: &str = "status-skin@1";
/// Settings query command ID (`CORE.STO.SET`, `R0`).
pub const SETTINGS_LIST_VALUES_CMD: &str = "settings.list_values@1";
/// Settings mutation command ID (`CORE.STO.SET`, `W2`).
pub const SETTINGS_SET_VALUE_CMD: &str = "settings.set_value@1";
/// Settings reset command ID (`CORE.STO.SET`, `W2`).
pub const SETTINGS_RESET_VALUE_CMD: &str = "settings.reset_value@1";
/// Maximum number of token names allowed in `tokens/brand-tier.json` (`REQ-UX.TOKENS.COLOR-005`).
pub const MAX_BRAND_TIER_TOKENS: usize = 12;
/// The sole non-`sem.brand.*` token allowed in `tokens/brand-tier.json` (`REQ-UX.TOKENS.COLOR-005`).
const BRAND_TIER_DISPLAY_FONT_TOKEN: &str = "type.family.display";

const REQUIRED_SEMANTIC_COLORS: [&str; 29] = [
    "sem.agent.accent",
    "sem.agent.surface",
    "sem.agent.text",
    "sem.border.strong",
    "sem.border.subtle",
    "sem.border.value.claimed",
    "sem.brand.accent",
    "sem.brand.accent-hover",
    "sem.brand.on-accent",
    "sem.brand.subtle",
    "sem.focus.ring",
    "sem.status.conforms",
    "sem.status.indeterminate",
    "sem.status.nonconforms",
    "sem.status.not-decidable",
    "sem.status.not-evaluated",
    "sem.status.stale",
    "sem.surface.base",
    "sem.surface.inverse",
    "sem.surface.raised",
    "sem.surface.sunken",
    "sem.surface.value.claimed",
    "sem.text.inverse",
    "sem.text.link",
    "sem.text.muted",
    "sem.text.primary",
    "sem.text.secondary",
    "sem.text.value.claimed",
    "sem.text.value.measured",
];

const REQUIRED_SEMANTIC_SPACE: [&str; 11] = [
    "sem.space.gap.lg",
    "sem.space.gap.md",
    "sem.space.gap.sm",
    "sem.space.gap.xs",
    "sem.space.inset.lg",
    "sem.space.inset.md",
    "sem.space.inset.sm",
    "sem.space.inset.xs",
    "sem.space.stack.lg",
    "sem.space.stack.md",
    "sem.space.stack.sm",
];

// ------------------------------------------------------------------ status palette guard contract

/// The 8 locked status and out-of-tolerance slots guarded by `VIZ.OVERLAY.STATUS` (`REQ-004`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum StatusPaletteSlot {
    Conforms,
    Nonconforms,
    Indeterminate,
    NotDecidable,
    NotEvaluated,
    Stale,
    UnderTolerance,
    OverTolerance,
}

impl StatusPaletteSlot {
    /// All 8 slots in `fid-overlay::status::Slot::ALL` order.
    pub const ALL: [Self; 8] = [
        Self::Conforms,
        Self::Nonconforms,
        Self::Indeterminate,
        Self::NotDecidable,
        Self::NotEvaluated,
        Self::Stale,
        Self::UnderTolerance,
        Self::OverTolerance,
    ];

    /// Canonical semantic/tolerance token name reported in `SkinRejected`.
    pub const fn token_name(self) -> &'static str {
        match self {
            Self::Conforms => "sem.status.conforms",
            Self::Nonconforms => "sem.status.nonconforms",
            Self::Indeterminate => "sem.status.indeterminate",
            Self::NotDecidable => "sem.status.not-decidable",
            Self::NotEvaluated => "sem.status.not-evaluated",
            Self::Stale => "sem.status.stale",
            Self::UnderTolerance => "under-tolerance",
            Self::OverTolerance => "over-tolerance",
        }
    }

    /// Key in `tokens/status.json` `themes.<theme>`, if this slot is one of the 6 status states.
    pub const fn status_json_key(self) -> Option<&'static str> {
        match self {
            Self::Conforms => Some("conforms"),
            Self::Nonconforms => Some("nonconforms"),
            Self::Indeterminate => Some("indeterminate"),
            Self::NotDecidable => Some("not-decidable"),
            Self::NotEvaluated => Some("not-evaluated"),
            Self::Stale => Some("stale"),
            Self::UnderTolerance | Self::OverTolerance => None,
        }
    }

    /// Maps any skin token key spelling (`sem.status.*`, `status.*`, bare status key, or
    /// tolerance key) to its [`StatusPaletteSlot`].
    pub fn parse_skin_key(raw: &str) -> Option<Self> {
        match raw {
            "sem.status.conforms" | "status.conforms" | "conforms" => Some(Self::Conforms),
            "sem.status.nonconforms" | "status.nonconforms" | "nonconforms" => Some(Self::Nonconforms),
            "sem.status.indeterminate" | "status.indeterminate" | "indeterminate" => Some(Self::Indeterminate),
            "sem.status.not-decidable" | "status.not-decidable" | "not-decidable" => Some(Self::NotDecidable),
            "sem.status.not-evaluated" | "status.not-evaluated" | "not-evaluated" => Some(Self::NotEvaluated),
            "sem.status.stale" | "status.stale" | "stale" => Some(Self::Stale),
            "under-tolerance" | "pal.under-tolerance" | "sem.data.under-tolerance" | "under" => {
                Some(Self::UnderTolerance)
            }
            "over-tolerance" | "pal.over-tolerance" | "sem.data.over-tolerance" | "over" => Some(Self::OverTolerance),
            _ => None,
        }
    }
}

/// Complete 4-theme × 8-slot status and out-of-tolerance palette snapshot passed across the
/// [`StatusPaletteGuard`] boundary (pure data; zero dependency on `fid-overlay`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct StatusPaletteSnapshot {
    pub colors: BTreeMap<(ThemeId, StatusPaletteSlot), Rgb8>,
}

impl StatusPaletteSnapshot {
    /// Looks up the opaque color for `(theme, slot)`.
    pub fn get(&self, theme: ThemeId, slot: StatusPaletteSlot) -> Option<Rgb8> {
        self.colors.get(&(theme, slot)).copied()
    }
}

/// One locked-palette guard violation naming the offending theme, slot, and semantic token.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct StatusGuardViolation {
    pub theme: ThemeId,
    pub slot: StatusPaletteSlot,
    pub token_name: String,
    pub reason: String,
}

/// Decoupled `VIZ.OVERLAY.STATUS` guard boundary (`REQ-VIZ.SHELL.THEME.TOKENS-004`).
///
/// - In `fid-view-cmd`: `OverlayStatusPaletteGuard` delegates directly to
///   `fid_overlay::status::Palette::apply` and `Palette::violation` (full CIEDE2000 + Machado 2009
///   Protanopia/Deuteranopia/Tritanopia guard).
/// - In `fid-shell` standalone: [`PackageLockedStatusGuard`] validates candidate palettes against
///   the loaded package's locked `status.json` + data-palette out-of-tolerance colors with zero
///   hardcoded hex literals.
pub trait StatusPaletteGuard {
    fn validate_merged_palette(&self, candidate: &StatusPaletteSnapshot) -> Result<(), Vec<StatusGuardViolation>>;
}

/// Fail-closed status palette guard backed by the loaded package's locked `status.json` and
/// tolerance colors (zero hardcoded hexes in `fid-shell`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PackageLockedStatusGuard {
    locked: StatusPaletteSnapshot,
}

impl PackageLockedStatusGuard {
    /// Constructs a guard locked to `locked`.
    pub fn new(locked: StatusPaletteSnapshot) -> Self {
        Self { locked }
    }

    /// Reference to the locked baseline snapshot.
    pub fn locked_snapshot(&self) -> &StatusPaletteSnapshot {
        &self.locked
    }
}

impl StatusPaletteGuard for PackageLockedStatusGuard {
    fn validate_merged_palette(&self, candidate: &StatusPaletteSnapshot) -> Result<(), Vec<StatusGuardViolation>> {
        let mut violations = Vec::new();
        for theme in ThemeId::ALL {
            for slot in StatusPaletteSlot::ALL {
                let expected = self.locked.get(theme, slot);
                let actual = candidate.get(theme, slot);
                match (expected, actual) {
                    (Some(exp), Some(act)) if exp == act => {}
                    (Some(exp), Some(act)) => violations.push(StatusGuardViolation {
                        theme,
                        slot,
                        token_name: slot.token_name().to_string(),
                        reason: format!(
                            "theme {} locked slot {} changed from {} to {}",
                            theme.setting_str(),
                            slot.token_name(),
                            exp.to_hex(),
                            act.to_hex()
                        ),
                    }),
                    (Some(_), None) => violations.push(StatusGuardViolation {
                        theme,
                        slot,
                        token_name: slot.token_name().to_string(),
                        reason: format!("theme {} missing locked slot {}", theme.setting_str(), slot.token_name()),
                    }),
                    (None, Some(_)) => violations.push(StatusGuardViolation {
                        theme,
                        slot,
                        token_name: slot.token_name().to_string(),
                        reason: format!(
                            "theme {} unexpected status/tolerance override for {}",
                            theme.setting_str(),
                            slot.token_name()
                        ),
                    }),
                    (None, None) => {}
                }
            }
        }
        if violations.is_empty() {
            Ok(())
        } else {
            Err(violations)
        }
    }
}

// ------------------------------------------------------------------ diagnostics & settings

/// Non-fatal fallback or deprecation diagnostic recorded by [`ThemeRuntime`] (`REQ-002`, `AC-4`).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct ThemeDiagnostic {
    pub code: String,
    pub subject: String,
    pub detail: String,
}

impl ThemeDiagnostic {
    /// Constructs a new [`ThemeDiagnostic`].
    pub fn new(code: impl Into<String>, subject: impl Into<String>, detail: impl Into<String>) -> Self {
        Self { code: code.into(), subject: subject.into(), detail: detail.into() }
    }

    /// Canonical JSON representation for structured logs.
    pub fn to_cvalue(&self) -> CValue {
        let mut m = BTreeMap::new();
        m.insert("code".to_string(), CValue::Str(self.code.clone()));
        m.insert("detail".to_string(), CValue::Str(self.detail.clone()));
        m.insert("subject".to_string(), CValue::Str(self.subject.clone()));
        CValue::Obj(m)
    }
}

impl fmt::Display for ThemeDiagnostic {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} [{}]: {}", self.code, self.subject, self.detail)
    }
}

/// Active theme preference stored in setting `viz.shell.theme` (`REQ-VIZ.SHELL.THEME.TOKENS-003`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ThemeSetting {
    Light,
    Dark,
    HighContrast,
    ShopFloor,
    #[default]
    System,
}

impl ThemeSetting {
    /// Registered setting key (`CORE.STO.SET`).
    pub const KEY: &'static str = "viz.shell.theme";

    /// All five valid setting values in schema declaration order.
    pub const ALL: [Self; 5] = [Self::Light, Self::Dark, Self::HighContrast, Self::ShopFloor, Self::System];

    /// Canonical wire string accepted by `viz.shell.theme`'s schema.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Light => "light",
            Self::Dark => "dark",
            Self::HighContrast => "high_contrast",
            Self::ShopFloor => "shop_floor",
            Self::System => "system",
        }
    }

    /// Strict parser accepting ONLY the five normative `viz.shell.theme` values.
    pub fn parse(raw: &str) -> Result<Self, ThemeTokenError> {
        match raw {
            "light" => Ok(Self::Light),
            "dark" => Ok(Self::Dark),
            "high_contrast" => Ok(Self::HighContrast),
            "shop_floor" => Ok(Self::ShopFloor),
            "system" => Ok(Self::System),
            _ => Err(ThemeTokenError::SettingError(format!(
                "invalid value {raw:?} for {}; expected light|dark|high_contrast|shop_floor|system",
                Self::KEY
            ))),
        }
    }

    /// Deterministically resolves this setting against an injected OS preference (`D0`).
    pub const fn resolve(self, os_preference: ThemeId) -> ThemeId {
        match self {
            Self::Light => ThemeId::Light,
            Self::Dark => ThemeId::Dark,
            Self::HighContrast => ThemeId::Hc,
            Self::ShopFloor => ThemeId::Floor,
            Self::System => os_preference,
        }
    }
}

impl fmt::Display for ThemeSetting {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

// ------------------------------------------------------------------ token package

/// Loaded and pre-resolved design-system token package across all 4 themes and density modes (`D0`).
#[derive(Debug, Clone, PartialEq)]
pub struct TokenPackage {
    version: Option<String>,
    themes: BTreeMap<(ThemeId, DensityMode), ThemeTokens>,
    brand_tier: BTreeSet<String>,
    component_aliases: BTreeMap<String, String>,
    status_snapshot: StatusPaletteSnapshot,
    status_cues: BTreeMap<String, StatusCue>,
    status_pairs: Vec<StatusCvdPairSpec>,
}

impl TokenPackage {
    /// Loads and validates a complete `fid-design-package@1` directory via `fid-design-pkg::Package::load`
    /// plus companion theme, density, brand-tier, status, and palette JSONs (`REQ-001`, `REQ-002`).
    pub fn load_from_dir(pkg_root: &Path) -> Result<(Self, Vec<ThemeDiagnostic>), ThemeTokenError> {
        let root_str = pkg_root.display().to_string();
        let meta = fs::symlink_metadata(pkg_root).map_err(|e| ThemeTokenError::PackageInvalid {
            path: root_str.clone(),
            detail: format!("cannot access package dir: {e}"),
        })?;
        if meta.file_type().is_symlink() {
            return Err(ThemeTokenError::PackageInvalid {
                path: root_str,
                detail: "symbolic links are not allowed for package root".to_string(),
            });
        }
        if !meta.is_dir() {
            return Err(ThemeTokenError::PackageInvalid {
                path: root_str,
                detail: "package root must be a directory".to_string(),
            });
        }

        let pkg = Package::load(pkg_root)
            .map_err(|e| ThemeTokenError::PackageInvalid { path: root_str.clone(), detail: e.to_string() })?;

        // Prioritize security/structural findings over cascading AliasUnresolved findings
        // (e.g. a symlinked `.tokens.json` file causes skipped tokens -> names.json + alias cascades).
        if let Some(sym) =
            pkg.findings.iter().find(|f| f.code != Code::AliasUnresolved && f.detail.contains("symbolic link"))
        {
            return Err(ThemeTokenError::PackageInvalid { path: root_str, detail: format!("{sym}") });
        }
        if let Some(bad) = pkg.findings.iter().find(|f| {
            f.code != Code::AliasUnresolved && f.detail != "names.json lists a token that no token file defines"
        }) {
            return Err(ThemeTokenError::PackageInvalid { path: root_str, detail: format!("{bad}") });
        }
        if let Some(bad) = pkg.findings.iter().find(|f| f.code != Code::AliasUnresolved) {
            return Err(ThemeTokenError::PackageInvalid { path: root_str, detail: format!("{bad}") });
        }

        if let Some(alias_finding) = select_primary_alias_finding(&pkg) {
            let alias = extract_alias_from_finding(&pkg, alias_finding);
            return Err(ThemeTokenError::UnresolvedAlias {
                theme: "package".to_string(),
                token: alias_finding.subject.clone(),
                alias,
            });
        }

        let manifest = pkg.manifest.as_ref().ok_or_else(|| ThemeTokenError::PackageInvalid {
            path: root_str.clone(),
            detail: "missing validated package.toml manifest".to_string(),
        })?;
        if manifest.format != FORMAT_ID {
            return Err(ThemeTokenError::PackageInvalid {
                path: root_str,
                detail: format!("unsupported package format {:?}; expected {FORMAT_ID:?}", manifest.format),
            });
        }
        if manifest.token_format != TOKEN_FORMAT_ID {
            return Err(ThemeTokenError::PackageInvalid {
                path: root_str,
                detail: format!("unsupported token_format {:?}; expected {TOKEN_FORMAT_ID:?}", manifest.token_format),
            });
        }

        let mut diagnostics = Vec::new();
        for (name, dep) in &pkg.deprecations {
            if let Some(repl) = &dep.replacement {
                diagnostics.push(ThemeDiagnostic::new(
                    "DeprecatedToken",
                    name.clone(),
                    format!("{name} is deprecated since {}; use {repl}", dep.since),
                ));
            }
        }

        let tokens_dir = pkg_root.join("tokens");
        let companions = CompanionJsonSet::load_from_dir(pkg_root, &tokens_dir)?;
        let built = build_token_package(
            Some(manifest.version.to_string()),
            &pkg.tokens,
            &pkg.deprecations,
            &companions,
            &mut diagnostics,
        )?;
        Ok((built, diagnostics))
    }

    /// Loads a raw `<repo>/design/tokens/` directory without requiring `package.toml`/`names.json`
    /// (used by `TokenBundle::load_from_dir` and `fid-shell-export`).
    pub fn load_tokens_dir(tokens_dir: &Path) -> Result<Self, ThemeTokenError> {
        let meta = fs::symlink_metadata(tokens_dir).map_err(|e| ThemeTokenError::PackageInvalid {
            path: tokens_dir.display().to_string(),
            detail: format!("cannot access tokens dir: {e}"),
        })?;
        if meta.file_type().is_symlink() || !meta.is_dir() {
            return Err(ThemeTokenError::PackageInvalid {
                path: tokens_dir.display().to_string(),
                detail: "tokens path must be a real directory (not a symlink)".to_string(),
            });
        }

        let mut raw_tokens = BTreeMap::new();
        let mut dtcg_paths = Vec::new();
        collect_tokens_json_files(tokens_dir, tokens_dir, 0, &mut dtcg_paths)?;
        dtcg_paths.sort();

        for (rel, full_path) in dtcg_paths {
            let val = read_json_bounded(tokens_dir, &full_path)?;
            let mut collected = Vec::new();
            let mut findings = Vec::new();
            dtcg::collect(&rel, &val, &mut collected, &mut findings);
            if let Some(f) = findings.first() {
                return Err(ThemeTokenError::PackageInvalid { path: rel, detail: f.to_string() });
            }
            for t in collected {
                raw_tokens.insert(t.name.clone(), t);
            }
        }

        let companions = CompanionJsonSet::load_from_dir(tokens_dir, tokens_dir)?;
        let mut diagnostics = Vec::new();
        build_token_package(None, &raw_tokens, &BTreeMap::new(), &companions, &mut diagnostics)
    }

    /// Parses the compile-time embedded `design/tokens/**` fallback package with full validation.
    pub fn try_bundled() -> Result<Self, ThemeTokenError> {
        let mut raw_tokens = BTreeMap::new();
        for (rel, text) in BUNDLED_TOKEN_FILES.dtcg_files {
            let val = fid_canon::parse_with_limits(text.as_bytes(), MAX_FILE_BYTES, MAX_JSON_DEPTH).map_err(|e| {
                ThemeTokenError::PackageInvalid { path: (*rel).to_string(), detail: format!("bundled JSON error: {e}") }
            })?;
            let mut collected = Vec::new();
            let mut findings = Vec::new();
            dtcg::collect(rel, &val, &mut collected, &mut findings);
            if let Some(f) = findings.first() {
                return Err(ThemeTokenError::PackageInvalid { path: (*rel).to_string(), detail: f.to_string() });
            }
            for t in collected {
                raw_tokens.insert(t.name.clone(), t);
            }
        }

        let companions = CompanionJsonSet::from_bundled()?;
        let mut diagnostics = Vec::new();
        build_token_package(Some("bundled".to_string()), &raw_tokens, &BTreeMap::new(), &companions, &mut diagnostics)
    }

    /// Returns the cached compile-time embedded fallback package (`REQ-002`, `AC-4`).
    pub fn bundled() -> Self {
        static CACHE: OnceLock<TokenPackage> = OnceLock::new();
        CACHE
            .get_or_init(|| {
                Self::try_bundled().unwrap_or_else(|_| TokenPackage {
                    version: Some("bundled-empty".to_string()),
                    themes: BTreeMap::new(),
                    brand_tier: BTreeSet::new(),
                    component_aliases: BTreeMap::new(),
                    status_snapshot: StatusPaletteSnapshot::default(),
                    status_cues: BTreeMap::new(),
                    status_pairs: Vec::new(),
                })
            })
            .clone()
    }

    /// Package semver string, if loaded from a `fid-design-package@1` manifest.
    pub fn version(&self) -> Option<&str> {
        self.version.as_deref()
    }

    /// Brand-tier token allowlist loaded from `tokens/brand-tier.json`.
    pub fn brand_tier(&self) -> &BTreeSet<String> {
        &self.brand_tier
    }

    /// Locked 4-theme × 8-slot status and out-of-tolerance snapshot loaded from this package.
    pub fn status_snapshot(&self) -> &StatusPaletteSnapshot {
        &self.status_snapshot
    }

    /// Builds a [`PackageLockedStatusGuard`] locked to this package's status/tolerance colors.
    pub fn locked_status_guard(&self) -> PackageLockedStatusGuard {
        PackageLockedStatusGuard::new(self.status_snapshot.clone())
    }

    /// Non-color `P-NOCOLOR` status cues from `tokens/status.json`.
    pub fn status_cues(&self) -> &BTreeMap<String, StatusCue> {
        &self.status_cues
    }

    /// Machado (2009) CVD status pairs derived from `tokens/status.json`.
    pub fn status_pairs(&self) -> &[StatusCvdPairSpec] {
        &self.status_pairs
    }

    /// O(1) lookup of pre-resolved tokens for `(theme, density)`.
    pub fn resolve_theme(&self, theme: ThemeId, density: DensityMode) -> Option<&ThemeTokens> {
        self.themes.get(&(theme, density)).or_else(|| self.themes.get(&(theme, DensityMode::Comfortable)))
    }

    /// Returns all 4 themes for `density` (falling back to `Comfortable` if `Compact` was omitted).
    pub fn themes_for_density(&self, density: DensityMode) -> BTreeMap<ThemeId, ThemeTokens> {
        let mut out = BTreeMap::new();
        for id in ThemeId::ALL {
            if let Some(tok) = self.resolve_theme(id, density) {
                out.insert(id, tok.clone());
            }
        }
        out
    }

    /// Converts this package into a legacy [`TokenBundle`] for the specified `density`.
    pub fn to_bundle(&self, density: DensityMode) -> TokenBundle {
        TokenBundle {
            themes: self.themes_for_density(density),
            status_cues: self.status_cues.clone(),
            status_pairs: self.status_pairs.clone(),
        }
    }
}

// ------------------------------------------------------------------ white-label skins

/// Validated brand-tier token override value (`REQ-VIZ.SHELL.THEME.TOKENS-004`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SkinValue {
    Color(Rgba),
    FontFamily(String),
}

/// Unvalidated skin input loaded from disk or JSON prior to brand-tier, guard, and logo validation.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RawSkin {
    pub name: Option<String>,
    pub source: String,
    pub global_tokens: BTreeMap<String, String>,
    pub per_theme_tokens: BTreeMap<ThemeId, BTreeMap<String, String>>,
    pub logo_files: BTreeMap<String, PathBuf>,
    pub inline_logos: BTreeMap<String, Vec<u8>>,
}

impl RawSkin {
    /// Loads a skin from either a skin directory (`<dir>/skin.json` + logo assets) or a single JSON
    /// file (`fid-shell-skin@1` or `status-skin@1`).
    ///
    /// Rejects symlinks, path traversal outside the skin root, oversized manifests (`> 256 KiB`),
    /// and duplicate JSON keys.
    pub fn load_from_path(path: &Path) -> Result<Self, ThemeTokenError> {
        let path_str = path.display().to_string();
        let meta = fs::symlink_metadata(path).map_err(|e| ThemeTokenError::PackageInvalid {
            path: path_str.clone(),
            detail: format!("cannot inspect skin path: {e}"),
        })?;
        if meta.file_type().is_symlink() {
            return Err(ThemeTokenError::InvalidAsset {
                asset: path_str,
                detail: "symbolic links are not allowed for skin roots".to_string(),
            });
        }

        let (json_path, base_dir) = if meta.is_dir() {
            (path.join("skin.json"), Some(path))
        } else if meta.is_file() {
            (path.to_path_buf(), Some(skin_file_base_dir(path)))
        } else {
            return Err(ThemeTokenError::PackageInvalid {
                path: path_str,
                detail: "skin path must be a directory or JSON file".to_string(),
            });
        };

        let json_meta = fs::symlink_metadata(&json_path).map_err(|e| ThemeTokenError::PackageInvalid {
            path: json_path.display().to_string(),
            detail: format!("cannot inspect skin JSON: {e}"),
        })?;
        if json_meta.file_type().is_symlink() || !json_meta.is_file() {
            return Err(ThemeTokenError::InvalidAsset {
                asset: json_path.display().to_string(),
                detail: "skin JSON must be a regular file (not a symlink)".to_string(),
            });
        }

        let file = File::open(&json_path).map_err(|e| ThemeTokenError::PackageInvalid {
            path: json_path.display().to_string(),
            detail: format!("cannot open skin JSON: {e}"),
        })?;
        let mut bytes = Vec::new();
        let cap = (MAX_SKIN_BYTES as u64).saturating_add(1);
        file.take(cap).read_to_end(&mut bytes).map_err(|e| ThemeTokenError::PackageInvalid {
            path: json_path.display().to_string(),
            detail: format!("failed reading skin JSON: {e}"),
        })?;
        if bytes.len() > MAX_SKIN_BYTES {
            return Err(ThemeTokenError::PackageInvalid {
                path: json_path.display().to_string(),
                detail: format!("skin manifest exceeds {MAX_SKIN_BYTES} byte limit"),
            });
        }

        Self::parse_json(&bytes, base_dir, &json_path.display().to_string())
    }

    /// Parses a skin JSON document (`fid-shell-skin@1` or `status-skin@1`) with strict size/depth caps.
    pub fn parse_json(bytes: &[u8], asset_base_dir: Option<&Path>, source: &str) -> Result<Self, ThemeTokenError> {
        if bytes.len() > MAX_SKIN_BYTES {
            return Err(ThemeTokenError::PackageInvalid {
                path: source.to_string(),
                detail: format!("skin JSON exceeds {MAX_SKIN_BYTES} byte limit"),
            });
        }
        let val = fid_canon::parse_with_limits(bytes, MAX_SKIN_BYTES, MAX_SKIN_DEPTH).map_err(|e| {
            ThemeTokenError::PackageInvalid { path: source.to_string(), detail: format!("invalid skin JSON: {e}") }
        })?;
        let CValue::Obj(root) = val else {
            return Err(ThemeTokenError::PackageInvalid {
                path: source.to_string(),
                detail: "skin JSON root must be an object".to_string(),
            });
        };

        let format_str = match root.get("format") {
            Some(CValue::Str(s)) => s.as_str(),
            _ => {
                return Err(ThemeTokenError::PackageInvalid {
                    path: source.to_string(),
                    detail: "skin JSON missing string `format` field".to_string(),
                });
            }
        };

        let mut skin = RawSkin { source: source.to_string(), ..RawSkin::default() };

        if format_str == OVERLAY_STATUS_SKIN_FORMAT {
            let Some(CValue::Obj(themes)) = root.get("themes") else {
                return Err(ThemeTokenError::PackageInvalid {
                    path: source.to_string(),
                    detail: "status-skin@1 must contain a `themes` object".to_string(),
                });
            };
            if themes.is_empty() {
                return Err(ThemeTokenError::PackageInvalid {
                    path: source.to_string(),
                    detail: "status-skin@1 `themes` object must contain at least one theme".to_string(),
                });
            }
            for (t_key, t_val) in themes {
                let theme_id = ThemeId::parse_any(t_key).ok_or_else(|| ThemeTokenError::PackageInvalid {
                    path: source.to_string(),
                    detail: format!("unknown theme key {t_key:?} in status-skin@1"),
                })?;
                let CValue::Obj(slots) = t_val else {
                    return Err(ThemeTokenError::PackageInvalid {
                        path: source.to_string(),
                        detail: format!("theme {t_key:?} entry must be an object"),
                    });
                };
                if slots.is_empty() {
                    return Err(ThemeTokenError::PackageInvalid {
                        path: source.to_string(),
                        detail: format!("theme {t_key:?} in status-skin@1 must contain at least one slot"),
                    });
                }
                let entry = skin.per_theme_tokens.entry(theme_id).or_default();
                for (slot_key, raw_val) in slots {
                    let slot =
                        StatusPaletteSlot::parse_skin_key(slot_key).ok_or_else(|| ThemeTokenError::PackageInvalid {
                            path: source.to_string(),
                            detail: format!("unknown status/tolerance slot {slot_key:?} in status-skin@1"),
                        })?;
                    let s = value_as_skin_string(raw_val, source, slot_key)?;
                    entry.insert(slot.token_name().to_string(), s);
                }
            }
            return Ok(skin);
        }

        if format_str != SHELL_SKIN_FORMAT {
            return Err(ThemeTokenError::PackageInvalid {
                path: source.to_string(),
                detail: format!("unsupported skin format {format_str:?}; expected {SHELL_SKIN_FORMAT:?}"),
            });
        }

        for key in root.keys() {
            if !matches!(
                key.as_str(),
                "format"
                    | "name"
                    | "tokens"
                    | "brand"
                    | "themes"
                    | "logos"
                    | "status"
                    | "tolerance"
                    | "data"
                    | "palettes"
            ) {
                return Err(ThemeTokenError::PackageInvalid {
                    path: source.to_string(),
                    detail: format!("unexpected top-level key {key:?} in skin"),
                });
            }
        }

        if let Some(name_val) = root.get("name") {
            match name_val {
                CValue::Str(s) => skin.name = Some(s.clone()),
                _ => {
                    return Err(ThemeTokenError::PackageInvalid {
                        path: source.to_string(),
                        detail: "skin `name` must be a string".to_string(),
                    });
                }
            }
        }

        for section in ["tokens", "brand"] {
            if let Some(val) = root.get(section) {
                let CValue::Obj(map) = val else {
                    return Err(ThemeTokenError::PackageInvalid {
                        path: source.to_string(),
                        detail: format!("skin `{section}` must be an object"),
                    });
                };
                for (tok, v) in map {
                    let s = value_as_skin_string(v, source, tok)?;
                    if skin.global_tokens.insert(tok.clone(), s).is_some() {
                        return Err(ThemeTokenError::PackageInvalid {
                            path: source.to_string(),
                            detail: format!("duplicate token override {tok:?} across `tokens` and `brand`"),
                        });
                    }
                }
            }
        }

        // Capture any attempted overrides in protected top-level sections so apply_skin rejects with SkinRejected.
        for (section, prefix) in
            [("status", "sem.status."), ("tolerance", ""), ("data", "sem.data."), ("palettes", "pal.")]
        {
            if let Some(val) = root.get(section) {
                let CValue::Obj(map) = val else {
                    return Err(ThemeTokenError::PackageInvalid {
                        path: source.to_string(),
                        detail: format!("skin `{section}` must be an object"),
                    });
                };
                for (k, v) in map {
                    let canonical = if let Some(slot) = StatusPaletteSlot::parse_skin_key(k) {
                        slot.token_name().to_string()
                    } else if prefix.is_empty() || k.starts_with(prefix) {
                        k.clone()
                    } else {
                        format!("{prefix}{k}")
                    };
                    let s = value_as_skin_string(v, source, k)?;
                    skin.global_tokens.insert(canonical, s);
                }
            }
        }

        if let Some(themes_val) = root.get("themes") {
            let CValue::Obj(themes_map) = themes_val else {
                return Err(ThemeTokenError::PackageInvalid {
                    path: source.to_string(),
                    detail: "skin `themes` must be an object".to_string(),
                });
            };
            for (t_key, t_val) in themes_map {
                let theme_id = ThemeId::parse_any(t_key).ok_or_else(|| ThemeTokenError::PackageInvalid {
                    path: source.to_string(),
                    detail: format!("unknown theme key {t_key:?} in skin"),
                })?;
                let CValue::Obj(tok_map) = t_val else {
                    return Err(ThemeTokenError::PackageInvalid {
                        path: source.to_string(),
                        detail: format!("skin themes.{t_key} must be an object"),
                    });
                };
                let entry = skin.per_theme_tokens.entry(theme_id).or_default();
                for (tok, v) in tok_map {
                    let s = value_as_skin_string(v, source, tok)?;
                    entry.insert(tok.clone(), s);
                }
            }
        }

        if let Some(logos_val) = root.get("logos") {
            let CValue::Obj(logos_map) = logos_val else {
                return Err(ThemeTokenError::PackageInvalid {
                    path: source.to_string(),
                    detail: "skin `logos` must be an object".to_string(),
                });
            };
            let base = asset_base_dir.ok_or_else(|| ThemeTokenError::InvalidAsset {
                asset: source.to_string(),
                detail: "skin references logo file paths but has no base directory".to_string(),
            })?;
            for (logo_name, rel_val) in logos_map {
                let CValue::Str(rel_path) = rel_val else {
                    return Err(ThemeTokenError::InvalidAsset {
                        asset: logo_name.clone(),
                        detail: "logo entry must be a relative path string".to_string(),
                    });
                };
                let resolved = resolve_contained_asset_path(base, rel_path, logo_name)?;
                skin.logo_files.insert(logo_name.clone(), resolved);
            }
        }

        Ok(skin)
    }

    /// Attaches an in-memory logo payload for testing or embedded skins.
    pub fn with_inline_logo(mut self, name: impl Into<String>, bytes: Vec<u8>) -> Self {
        self.inline_logos.insert(name.into(), bytes);
        self
    }
}

/// Validated white-label skin limited strictly to brand-tier tokens and bounded decoded logos
/// (`REQ-VIZ.SHELL.THEME.TOKENS-004`, `REQ-VIZ.SHELL.THEME.TOKENS-005`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Skin {
    pub name: Option<String>,
    pub brand: BTreeMap<TokenName, SkinValue>,
    pub per_theme_brand: BTreeMap<ThemeId, BTreeMap<TokenName, SkinValue>>,
    pub logos: BTreeMap<String, LogoAsset>,
}

// ------------------------------------------------------------------ ThemeRuntime

/// Live runtime theme, UI scale, reduced-motion, language, and skin state machine driven strictly
/// through `viz.shell.theme`, `viz.shell.ui_scale`, `viz.shell.reduced_motion`,
/// `viz.shell.language`, and `ShellBus` (`VIZ.SHELL.THEME.TOKENS` `REQ-002`..`REQ-004`,
/// `VIZ.SHELL.THEME.SCALE` `REQ-001`..`REQ-004`, `VIZ.SHELL.THEME.L10N` `REQ-004`).
///
/// Setting commits update active state and monotonic epochs immediately (within 1 frame) without
/// mutating `DockHost`, camera state, or `ViewportCacheState`. Changes to `viz.shell.theme`,
/// `viz.shell.ui_scale`, `viz.shell.reduced_motion`, and `viz.shell.language` go **exclusively**
/// through `settings.set_value@1` (zero direct bypass setters).
#[derive(Debug, Clone)]
pub struct ThemeRuntime {
    package: TokenPackage,
    using_bundled_fallback: bool,
    diagnostics: Vec<ThemeDiagnostic>,
    setting: ThemeSetting,
    os_preference: ThemeId,
    density: DensityMode,
    active_skin: Option<Skin>,
    resolved_themes: BTreeMap<ThemeId, ThemeTokens>,
    theme_epoch: u64,
    ui_scale: UiScale,
    os_scale_factor: OsScaleFactor,
    reduced_motion_setting: ReducedMotionSetting,
    os_reduced_motion: bool,
    scale_epoch: u64,
    motion_epoch: u64,
    language_setting: LanguageSetting,
    os_language: LanguageTag,
    l10n_epoch: u64,
    render_epoch: u64,
}

impl ThemeRuntime {
    /// Loads `pkg_root` as a `fid-design-package@1` package; if `pkg_root` is `None` or loading /
    /// alias resolution fails for any reason, falls back cleanly to [`TokenPackage::bundled`] and
    /// records a [`ThemeDiagnostic`] naming the exact problem or unresolved alias (`REQ-002`, `AC-4`).
    pub fn load_or_fallback(pkg_root: Option<&Path>, setting: ThemeSetting, os_preference: ThemeId) -> Self {
        match pkg_root {
            Some(root) => match TokenPackage::load_from_dir(root) {
                Ok((package, diagnostics)) => Self::new_inner(package, false, diagnostics, setting, os_preference),
                Err(err) => {
                    let diag = diagnostic_from_load_error(&err);
                    Self::new_inner(TokenPackage::bundled(), true, vec![diag], setting, os_preference)
                }
            },
            None => {
                let diag = ThemeDiagnostic::new(
                    "PackageInvalid",
                    "package",
                    "no external token package path configured; using bundled package",
                );
                Self::new_inner(TokenPackage::bundled(), true, vec![diag], setting, os_preference)
            }
        }
    }

    /// Creates a [`ThemeRuntime`] directly from an already-loaded [`TokenPackage`].
    pub fn from_package(package: TokenPackage, setting: ThemeSetting, os_preference: ThemeId) -> Self {
        Self::new_inner(package, false, Vec::new(), setting, os_preference)
    }

    fn new_inner(
        package: TokenPackage,
        using_bundled_fallback: bool,
        diagnostics: Vec<ThemeDiagnostic>,
        setting: ThemeSetting,
        os_preference: ThemeId,
    ) -> Self {
        let density = DensityMode::Comfortable;
        let resolved_themes = package.themes_for_density(density);
        Self {
            package,
            using_bundled_fallback,
            diagnostics,
            setting,
            os_preference,
            density,
            active_skin: None,
            resolved_themes,
            theme_epoch: 1,
            ui_scale: UiScale::default(),
            os_scale_factor: OsScaleFactor::default(),
            reduced_motion_setting: ReducedMotionSetting::default(),
            os_reduced_motion: false,
            scale_epoch: 1,
            motion_epoch: 1,
            language_setting: LanguageSetting::default(),
            os_language: LanguageTag::english(),
            l10n_epoch: 1,
            render_epoch: 1,
        }
    }

    fn query_settings_rows(bus: &mut ShellBus, prefix: &str) -> Result<Vec<CValue>, ThemeTokenError> {
        let cmd = CommandId::parse(SETTINGS_LIST_VALUES_CMD)
            .map_err(|e| ThemeTokenError::SettingError(format!("invalid command id: {e}")))?;
        let mut params = BTreeMap::new();
        params.insert("prefix".to_string(), CValue::Str(prefix.to_string()));
        let env = bus
            .query(cmd, CValue::Obj(params))
            .map_err(|e| ThemeTokenError::SettingError(format!("bus query failed: {e}")))?;
        if env.outcome != Outcome::Computed {
            return Err(ThemeTokenError::SettingError(format!(
                "settings.list_values@1 returned {:?}: {:?}",
                env.outcome, env.error
            )));
        }
        let Some(CValue::Arr(rows)) = env.result else {
            return Err(ThemeTokenError::SettingError(
                "settings.list_values@1 did not return an array result".to_string(),
            ));
        };
        Ok(rows)
    }

    fn query_single_setting_value(bus: &mut ShellBus, key: &str) -> Result<CValue, ThemeTokenError> {
        let rows = Self::query_settings_rows(bus, key)?;
        for row in rows {
            if let CValue::Obj(obj) = row {
                if obj.get("key") == Some(&CValue::Str(key.to_string())) {
                    let Some(val) = obj.get("value") else {
                        return Err(ThemeTokenError::SettingError(
                            "settings.list_values@1 row missing `value`".to_string(),
                        ));
                    };
                    return Ok(val.clone());
                }
            }
        }
        Err(ThemeTokenError::SettingError(format!("setting {key} not found in settings.list_values@1 result")))
    }

    /// Reads `viz.shell.theme` strictly via `ShellBus::query("settings.list_values@1", ...)` (`R0`),
    /// updating the active theme within 1 frame if the effective setting changed (`REQ-003`).
    pub fn sync_from_bus(&mut self, bus: &mut ShellBus) -> Result<bool, ThemeTokenError> {
        let val = Self::query_single_setting_value(bus, ThemeSetting::KEY)?;
        self.apply_committed_setting(ThemeSetting::KEY, &val)
    }

    /// Reads `viz.shell.ui_scale` strictly via `ShellBus::query("settings.list_values@1", ...)` (`R0`),
    /// updating [`Self::ui_scale`] and [`Self::scale_epoch`] within 1 frame if changed
    /// (`REQ-VIZ.SHELL.THEME.SCALE-001`).
    pub fn sync_scale_from_bus(&mut self, bus: &mut ShellBus) -> Result<bool, ThemeTokenError> {
        let val = Self::query_single_setting_value(bus, UiScale::KEY)?;
        self.apply_committed_setting(UiScale::KEY, &val)
    }

    /// Reads `viz.shell.reduced_motion` strictly via `ShellBus::query("settings.list_values@1", ...)` (`R0`),
    /// updating [`Self::reduced_motion_setting`] and [`Self::motion_epoch`] within 1 frame if changed
    /// (`REQ-VIZ.SHELL.THEME.SCALE-003`).
    pub fn sync_reduced_motion_from_bus(&mut self, bus: &mut ShellBus) -> Result<bool, ThemeTokenError> {
        let val = Self::query_single_setting_value(bus, ReducedMotionSetting::KEY)?;
        self.apply_committed_setting(ReducedMotionSetting::KEY, &val)
    }

    /// Reads `viz.shell.language` strictly via `ShellBus::query("settings.list_values@1", ...)` (`R0`),
    /// updating [`Self::language_setting`] and [`Self::l10n_epoch`] within 1 frame if changed
    /// (`REQ-VIZ.SHELL.THEME.L10N-004`).
    pub fn sync_language_from_bus(&mut self, bus: &mut ShellBus) -> Result<bool, ThemeTokenError> {
        let val = Self::query_single_setting_value(bus, LanguageSetting::KEY)?;
        self.apply_committed_setting(LanguageSetting::KEY, &val)
    }

    /// Transactionally reads all present `viz.shell.*` settings (`viz.shell.theme`,
    /// `viz.shell.ui_scale`, `viz.shell.reduced_motion`, `viz.shell.language`) via
    /// `settings.list_values@1` (`R0`).
    ///
    /// Parses and validates every present setting **before** mutating `self`; on any malformed
    /// row or bus error, all active settings and epochs remain 100% unchanged. Bumps each changed
    /// domain epoch and `render_epoch` at most once per call.
    pub fn sync_all_settings_from_bus(&mut self, bus: &mut ShellBus) -> Result<bool, ThemeTokenError> {
        let rows = Self::query_settings_rows(bus, "viz.shell.")?;
        let mut next_theme: Option<ThemeSetting> = None;
        let mut next_scale: Option<UiScale> = None;
        let mut next_motion: Option<ReducedMotionSetting> = None;
        let mut next_language: Option<LanguageSetting> = None;

        for row in rows {
            if let CValue::Obj(obj) = row {
                let Some(CValue::Str(key)) = obj.get("key") else {
                    continue;
                };
                match key.as_str() {
                    ThemeSetting::KEY => {
                        let Some(val) = obj.get("value") else {
                            return Err(ThemeTokenError::SettingError(format!(
                                "settings.list_values@1 row for {} missing `value`",
                                ThemeSetting::KEY
                            )));
                        };
                        let CValue::Str(raw) = val else {
                            return Err(ThemeTokenError::SettingError(format!(
                                "setting {} value must be a JSON string",
                                ThemeSetting::KEY
                            )));
                        };
                        next_theme = Some(ThemeSetting::parse(raw)?);
                    }
                    UiScale::KEY => {
                        let Some(val) = obj.get("value") else {
                            return Err(ThemeTokenError::SettingError(format!(
                                "settings.list_values@1 row for {} missing `value`",
                                UiScale::KEY
                            )));
                        };
                        next_scale = Some(UiScale::from_cvalue(val)?);
                    }
                    ReducedMotionSetting::KEY => {
                        let Some(val) = obj.get("value") else {
                            return Err(ThemeTokenError::SettingError(format!(
                                "settings.list_values@1 row for {} missing `value`",
                                ReducedMotionSetting::KEY
                            )));
                        };
                        next_motion = Some(ReducedMotionSetting::from_cvalue(val)?);
                    }
                    LanguageSetting::KEY => {
                        let Some(val) = obj.get("value") else {
                            return Err(ThemeTokenError::SettingError(format!(
                                "settings.list_values@1 row for {} missing `value`",
                                LanguageSetting::KEY
                            )));
                        };
                        let parsed = LanguageSetting::from_cvalue(val)
                            .map_err(|e| ThemeTokenError::SettingError(e.to_string()))?;
                        next_language = Some(parsed);
                    }
                    _ => {}
                }
            }
        }

        let mut theme_changed = false;
        let mut scale_changed = false;
        let mut motion_changed = false;
        let mut l10n_changed = false;

        if let Some(parsed) = next_theme {
            let prev_theme = self.active_theme();
            let setting_changed = self.setting != parsed;
            self.setting = parsed;
            if setting_changed || self.active_theme() != prev_theme {
                self.theme_epoch = self.theme_epoch.saturating_add(1);
                theme_changed = true;
            }
        }
        if let Some(parsed) = next_scale {
            if self.ui_scale != parsed {
                self.ui_scale = parsed;
                self.scale_epoch = self.scale_epoch.saturating_add(1);
                scale_changed = true;
            }
        }
        if let Some(parsed) = next_motion {
            let prev_policy = self.motion_policy();
            let setting_changed = self.reduced_motion_setting != parsed;
            self.reduced_motion_setting = parsed;
            if setting_changed || self.motion_policy() != prev_policy {
                self.motion_epoch = self.motion_epoch.saturating_add(1);
                motion_changed = true;
            }
        }
        if let Some(parsed) = next_language {
            let prev_lang = self.active_language();
            let setting_changed = self.language_setting != parsed;
            self.language_setting = parsed;
            if setting_changed || self.active_language() != prev_lang {
                self.l10n_epoch = self.l10n_epoch.saturating_add(1);
                l10n_changed = true;
            }
        }

        let any_changed = theme_changed || scale_changed || motion_changed || l10n_changed;
        if any_changed {
            self.render_epoch = self.render_epoch.saturating_add(1);
        }
        Ok(any_changed)
    }

    /// Changes `viz.shell.theme` **exclusively** through `ShellBus::submit("settings.set_value@1", ...)`
    /// (`W2`, `REQ-003`, `AC-1`).
    ///
    /// When the bus commits the command (`Outcome::Committed`), reconciles the active theme
    /// against the effective resolved value via [`Self::sync_from_bus`] (`settings.list_values@1`,
    /// `R0`) so `CORE.STO.SET` scope precedence (`project > user > machine > default`) is always
    /// honored. Writing a shadowed lower-precedence scope (for example `"machine"` while `"user"`
    /// is set) commits to that scope without changing the active theme or incrementing
    /// `theme_epoch`. If the bus refuses (for example an agent policy refusal or disallowed
    /// scope), the active theme and `theme_epoch` remain unchanged.
    pub fn set_theme_via_bus(
        &mut self,
        bus: &mut ShellBus,
        scope: &str,
        setting: ThemeSetting,
    ) -> Result<Envelope, ThemeTokenError> {
        let cmd = CommandId::parse(SETTINGS_SET_VALUE_CMD)
            .map_err(|e| ThemeTokenError::SettingError(format!("invalid command id: {e}")))?;
        let mut params = BTreeMap::new();
        params.insert("key".to_string(), CValue::Str(ThemeSetting::KEY.to_string()));
        params.insert("scope".to_string(), CValue::Str(scope.to_string()));
        params.insert("value".to_string(), CValue::Str(setting.as_str().to_string()));

        let env = bus.submit(cmd, CValue::Obj(params));
        if env.outcome == Outcome::Committed {
            let _ = self.sync_from_bus(bus)?;
        }
        Ok(env)
    }

    /// Changes `viz.shell.ui_scale` **exclusively** through `ShellBus::submit("settings.set_value@1", ...)`
    /// (`W2`, `REQ-VIZ.SHELL.THEME.SCALE-001`, `REQ-VIZ.SHELL.THEME.SCALE-004`).
    ///
    /// Encodes `scale` as wire-form JSON integer [`CValue::Num`] and reconciles via
    /// [`Self::sync_scale_from_bus`] on `Outcome::Committed` so `User > Machine` scope precedence
    /// never drifts or bumps `scale_epoch` spuriously on shadowed writes.
    pub fn set_ui_scale_via_bus(
        &mut self,
        bus: &mut ShellBus,
        scope: &str,
        scale: UiScale,
    ) -> Result<Envelope, ThemeTokenError> {
        let cmd = CommandId::parse(SETTINGS_SET_VALUE_CMD)
            .map_err(|e| ThemeTokenError::SettingError(format!("invalid command id: {e}")))?;
        let mut params = BTreeMap::new();
        params.insert("key".to_string(), CValue::Str(UiScale::KEY.to_string()));
        params.insert("scope".to_string(), CValue::Str(scope.to_string()));
        params.insert("value".to_string(), scale.to_cvalue());

        let env = bus.submit(cmd, CValue::Obj(params));
        if env.outcome == Outcome::Committed {
            let _ = self.sync_scale_from_bus(bus)?;
        }
        Ok(env)
    }

    /// Changes `viz.shell.reduced_motion` **exclusively** through
    /// `ShellBus::submit("settings.set_value@1", ...)` (`W2`, `REQ-VIZ.SHELL.THEME.SCALE-003`,
    /// `REQ-VIZ.SHELL.THEME.SCALE-004`).
    ///
    /// Reconciles via [`Self::sync_reduced_motion_from_bus`] on `Outcome::Committed` so
    /// `User > Machine` scope precedence is always respected without spurious epoch bumps.
    pub fn set_reduced_motion_via_bus(
        &mut self,
        bus: &mut ShellBus,
        scope: &str,
        setting: ReducedMotionSetting,
    ) -> Result<Envelope, ThemeTokenError> {
        let cmd = CommandId::parse(SETTINGS_SET_VALUE_CMD)
            .map_err(|e| ThemeTokenError::SettingError(format!("invalid command id: {e}")))?;
        let mut params = BTreeMap::new();
        params.insert("key".to_string(), CValue::Str(ReducedMotionSetting::KEY.to_string()));
        params.insert("scope".to_string(), CValue::Str(scope.to_string()));
        params.insert("value".to_string(), setting.to_cvalue());

        let env = bus.submit(cmd, CValue::Obj(params));
        if env.outcome == Outcome::Committed {
            let _ = self.sync_reduced_motion_from_bus(bus)?;
        }
        Ok(env)
    }

    /// Changes `viz.shell.language` **exclusively** through
    /// `ShellBus::submit("settings.set_value@1", ...)` (`W2`, `REQ-VIZ.SHELL.THEME.L10N-004`, `AC-5`).
    ///
    /// Reconciles via [`Self::sync_language_from_bus`] on `Outcome::Committed` so `User > Machine`
    /// scope precedence is respected without bumping `l10n_epoch` or `render_epoch` on shadowed writes.
    pub fn set_language_via_bus(
        &mut self,
        bus: &mut ShellBus,
        scope: &str,
        setting: LanguageSetting,
    ) -> Result<Envelope, ThemeTokenError> {
        let cmd = CommandId::parse(SETTINGS_SET_VALUE_CMD)
            .map_err(|e| ThemeTokenError::SettingError(format!("invalid command id: {e}")))?;
        let mut params = BTreeMap::new();
        params.insert("key".to_string(), CValue::Str(LanguageSetting::KEY.to_string()));
        params.insert("scope".to_string(), CValue::Str(scope.to_string()));
        params.insert("value".to_string(), setting.to_cvalue());

        let env = bus.submit(cmd, CValue::Obj(params));
        if env.outcome == Outcome::Committed {
            let _ = self.sync_language_from_bus(bus)?;
        }
        Ok(env)
    }

    /// Applies an already-committed setting event (`settings.set_value@1`) for `viz.shell.theme`,
    /// `viz.shell.ui_scale`, `viz.shell.reduced_motion`, or `viz.shell.language` within 1 frame.
    pub fn apply_committed_setting(&mut self, key: &str, value: &CValue) -> Result<bool, ThemeTokenError> {
        match key {
            ThemeSetting::KEY => {
                let CValue::Str(raw) = value else {
                    return Err(ThemeTokenError::SettingError(format!(
                        "setting {} value must be a JSON string",
                        ThemeSetting::KEY
                    )));
                };
                let parsed = ThemeSetting::parse(raw)?;
                let prev_theme = self.active_theme();
                let changed = self.setting != parsed;
                self.setting = parsed;
                if changed || self.active_theme() != prev_theme {
                    self.theme_epoch = self.theme_epoch.saturating_add(1);
                    self.render_epoch = self.render_epoch.saturating_add(1);
                    Ok(true)
                } else {
                    Ok(false)
                }
            }
            UiScale::KEY => {
                let parsed = UiScale::from_cvalue(value)?;
                if self.ui_scale != parsed {
                    self.ui_scale = parsed;
                    self.scale_epoch = self.scale_epoch.saturating_add(1);
                    self.render_epoch = self.render_epoch.saturating_add(1);
                    Ok(true)
                } else {
                    Ok(false)
                }
            }
            ReducedMotionSetting::KEY => {
                let parsed = ReducedMotionSetting::from_cvalue(value)?;
                let prev_policy = self.motion_policy();
                let changed = self.reduced_motion_setting != parsed;
                self.reduced_motion_setting = parsed;
                if changed || self.motion_policy() != prev_policy {
                    self.motion_epoch = self.motion_epoch.saturating_add(1);
                    self.render_epoch = self.render_epoch.saturating_add(1);
                    Ok(true)
                } else {
                    Ok(false)
                }
            }
            LanguageSetting::KEY => {
                let parsed =
                    LanguageSetting::from_cvalue(value).map_err(|e| ThemeTokenError::SettingError(e.to_string()))?;
                let prev_lang = self.active_language();
                let changed = self.language_setting != parsed;
                self.language_setting = parsed;
                if changed || self.active_language() != prev_lang {
                    self.l10n_epoch = self.l10n_epoch.saturating_add(1);
                    self.render_epoch = self.render_epoch.saturating_add(1);
                    Ok(true)
                } else {
                    Ok(false)
                }
            }
            _ => Ok(false),
        }
    }

    /// Updates the injected OS theme preference used when `viz.shell.theme == "system"`.
    pub fn set_os_preference(&mut self, os_preference: ThemeId) -> bool {
        let prev = self.active_theme();
        self.os_preference = os_preference;
        if self.active_theme() != prev {
            self.theme_epoch = self.theme_epoch.saturating_add(1);
            self.render_epoch = self.render_epoch.saturating_add(1);
            true
        } else {
            false
        }
    }

    /// Updates the injected OS language tag used when `viz.shell.language == "system"`.
    pub fn set_os_language(&mut self, os_language: LanguageTag) -> bool {
        let prev = self.active_language();
        self.os_language = os_language;
        if self.active_language() != prev {
            self.l10n_epoch = self.l10n_epoch.saturating_add(1);
            self.render_epoch = self.render_epoch.saturating_add(1);
            true
        } else {
            false
        }
    }

    /// Updates the injected OS display scale factor (e.g. from window DPI change events).
    pub fn set_os_scale_factor(&mut self, os_scale_factor: OsScaleFactor) -> bool {
        if self.os_scale_factor != os_scale_factor {
            self.os_scale_factor = os_scale_factor;
            self.scale_epoch = self.scale_epoch.saturating_add(1);
            self.render_epoch = self.render_epoch.saturating_add(1);
            true
        } else {
            false
        }
    }

    /// Updates the injected OS reduced-motion preference used when
    /// `viz.shell.reduced_motion == "system"`.
    pub fn set_os_reduced_motion(&mut self, os_reduced_motion: bool) -> bool {
        let prev = self.motion_policy();
        self.os_reduced_motion = os_reduced_motion;
        if self.motion_policy() != prev {
            self.motion_epoch = self.motion_epoch.saturating_add(1);
            self.render_epoch = self.render_epoch.saturating_add(1);
            true
        } else {
            false
        }
    }

    /// Refreshes OS display scale factor and OS reduced-motion preference atomically from `probe`.
    pub fn refresh_display_prefs_from_probe(&mut self, probe: &dyn SystemDisplayProbe) -> bool {
        let prefs = probe.display_prefs();
        let scale_changed = self.os_scale_factor != prefs.os_scale_factor;
        let prev_motion = self.motion_policy();
        self.os_scale_factor = prefs.os_scale_factor;
        self.os_reduced_motion = prefs.os_reduced_motion;
        let motion_changed = self.motion_policy() != prev_motion;
        if scale_changed {
            self.scale_epoch = self.scale_epoch.saturating_add(1);
        }
        if motion_changed {
            self.motion_epoch = self.motion_epoch.saturating_add(1);
        }
        if scale_changed || motion_changed {
            self.render_epoch = self.render_epoch.saturating_add(1);
            true
        } else {
            false
        }
    }

    /// Switches spacing density (`comfortable` / `compact`), preserving any active brand skin.
    pub fn set_density(&mut self, density: DensityMode) {
        if self.density == density {
            return;
        }
        self.density = density;
        let mut next = self.package.themes_for_density(density);
        if let Some(skin) = &self.active_skin {
            apply_validated_skin_to_themes(&self.package, skin, &mut next);
        }
        self.resolved_themes = next;
        self.theme_epoch = self.theme_epoch.saturating_add(1);
        self.render_epoch = self.render_epoch.saturating_add(1);
    }

    /// Transactionally validates and applies a white-label skin limited strictly to brand-tier
    /// tokens and bounded logo assets (`<= 1 MiB`), passing the merged status/tolerance palette
    /// through `guard` (`REQ-004`, `REQ-005`, `AC-2`, `AC-3`).
    ///
    /// On ANY error (`SkinRejected`, `AssetTooLarge`, `InvalidAsset`, `PackageInvalid`), `self`
    /// (resolved tokens, active skin, and `theme_epoch`) stays **100% unchanged**.
    pub fn apply_skin(&mut self, raw: &RawSkin, guard: &dyn StatusPaletteGuard) -> Result<(), ThemeTokenError> {
        let mut offending = BTreeSet::new();

        // 1. Strict brand-tier allowlist check across global and per-theme overrides.
        for tok in raw.global_tokens.keys() {
            if !self.package.brand_tier.contains(tok) || is_protected_non_brand_token(tok) {
                let reported =
                    StatusPaletteSlot::parse_skin_key(tok).map_or_else(|| tok.clone(), |s| s.token_name().to_string());
                offending.insert(reported);
            }
        }
        for tok_map in raw.per_theme_tokens.values() {
            for tok in tok_map.keys() {
                if !self.package.brand_tier.contains(tok) || is_protected_non_brand_token(tok) {
                    let reported = StatusPaletteSlot::parse_skin_key(tok)
                        .map_or_else(|| tok.clone(), |s| s.token_name().to_string());
                    offending.insert(reported);
                }
            }
        }

        // 2. Build candidate status/tolerance snapshot and ALWAYS invoke the VIZ.OVERLAY.STATUS guard.
        let mut candidate_snapshot = self.package.status_snapshot.clone();
        for (tok, val) in &raw.global_tokens {
            if let Some(slot) = StatusPaletteSlot::parse_skin_key(tok) {
                if let Ok(rgba) = Rgba::parse_hex(val) {
                    for t in ThemeId::ALL {
                        candidate_snapshot.colors.insert((t, slot), rgba.to_rgb8());
                    }
                }
            }
        }
        for (theme_id, tok_map) in &raw.per_theme_tokens {
            for (tok, val) in tok_map {
                if let Some(slot) = StatusPaletteSlot::parse_skin_key(tok) {
                    if let Ok(rgba) = Rgba::parse_hex(val) {
                        candidate_snapshot.colors.insert((*theme_id, slot), rgba.to_rgb8());
                    }
                }
            }
        }

        if let Err(violations) = guard.validate_merged_palette(&candidate_snapshot) {
            for v in violations {
                offending.insert(v.token_name);
            }
        }

        if !offending.is_empty() {
            let tokens: Vec<String> = offending.into_iter().collect();
            return Err(ThemeTokenError::SkinRejected {
                detail: format!(
                    "skin {:?} attempted to modify protected or non-brand token(s): {}",
                    raw.source,
                    tokens.join(", ")
                ),
                tokens,
            });
        }

        // 3. Validate & decode all logo assets (<= 1 MiB, bounded PNG/SVG decoder).
        let mut decoded_logos = BTreeMap::new();
        for (logo_name, path) in &raw.logo_files {
            let asset = decode_logo_file(path, logo_name)?;
            decoded_logos.insert(logo_name.clone(), asset);
        }
        for (logo_name, bytes) in &raw.inline_logos {
            if bytes.len() > MAX_LOGO_BYTES {
                return Err(ThemeTokenError::AssetTooLarge {
                    asset: logo_name.clone(),
                    bytes: bytes.len(),
                    limit: MAX_LOGO_BYTES,
                });
            }
            let decoded = decode_logo_bytes(bytes, logo_name)?;
            let format = decoded.format();
            decoded_logos.insert(
                logo_name.clone(),
                LogoAsset { name: logo_name.clone(), format, bytes_len: bytes.len(), decoded },
            );
        }

        // 4. Parse brand-tier override values strictly before touching live state.
        let mut global_brand = BTreeMap::new();
        for (tok, raw_val) in &raw.global_tokens {
            let name = TokenName::parse(tok)?;
            let parsed = parse_brand_override_value(tok, raw_val, &raw.source)?;
            global_brand.insert(name, parsed);
        }

        let mut per_theme_brand: BTreeMap<ThemeId, BTreeMap<TokenName, SkinValue>> = BTreeMap::new();
        for (theme_id, tok_map) in &raw.per_theme_tokens {
            let mut parsed_map = BTreeMap::new();
            for (tok, raw_val) in tok_map {
                let name = TokenName::parse(tok)?;
                let parsed = parse_brand_override_value(tok, raw_val, &raw.source)?;
                parsed_map.insert(name, parsed);
            }
            if !parsed_map.is_empty() {
                per_theme_brand.insert(*theme_id, parsed_map);
            }
        }

        let validated_skin =
            Skin { name: raw.name.clone(), brand: global_brand, per_theme_brand, logos: decoded_logos };

        // 5. Stage cloned theme map, apply brand-tier overrides & re-resolve aliasing comp.* tokens.
        let base_themes = self.package.themes_for_density(self.density);
        let mut next_themes = base_themes.clone();
        apply_validated_skin_to_themes(&self.package, &validated_skin, &mut next_themes);

        // 6. Verify defense-in-depth: ZERO status/non-brand color or type-scale tokens changed,
        //    and the 4 typed `ThemeTokens` brand fields stay synced with `color` and `all_bindings`.
        for theme_id in ThemeId::ALL {
            if let (Some(before), Some(after)) = (base_themes.get(&theme_id), next_themes.get(&theme_id)) {
                for (tok, before_color) in &before.color {
                    if tok.starts_with("sem.")
                        && !self.package.brand_tier.contains(tok)
                        && after.color.get(tok) != Some(before_color)
                    {
                        return Err(ThemeTokenError::SkinRejected {
                            tokens: vec![tok.clone()],
                            detail: format!("internal guard refused mutation of non-brand token {tok}"),
                        });
                    }
                }
                if after.type_scale.len() != before.type_scale.len() {
                    return Err(ThemeTokenError::SkinRejected {
                        tokens: vec![BRAND_TIER_DISPLAY_FONT_TOKEN.to_string()],
                        detail: "internal guard detected unexpected typography role count change".to_string(),
                    });
                }
                for (role, before_role) in &before.type_scale {
                    let allowed_display =
                        role == BRAND_TIER_DISPLAY_FONT_TOKEN && self.package.brand_tier.contains(role);
                    if !allowed_display && after.type_scale.get(role) != Some(before_role) {
                        return Err(ThemeTokenError::SkinRejected {
                            tokens: vec![role.clone()],
                            detail: format!("internal guard refused mutation of non-brand typography role {role}"),
                        });
                    }
                }
                for (brand_key, field_rgb) in [
                    ("sem.brand.accent", after.brand_accent),
                    ("sem.brand.accent-hover", after.brand_accent_hover),
                    ("sem.brand.on-accent", after.brand_on_accent),
                    ("sem.brand.subtle", after.brand_subtle),
                ] {
                    let map_rgb = after.color.get(brand_key).copied().map(Rgba::to_rgb8);
                    let binding_rgb = after.all_bindings.get(brand_key).copied();
                    if map_rgb != Some(field_rgb) || binding_rgb != Some(field_rgb) {
                        return Err(ThemeTokenError::SkinRejected {
                            tokens: vec![brand_key.to_string()],
                            detail: format!("internal guard detected typed-field desync for {brand_key}"),
                        });
                    }
                }
            }
        }

        // 7. Atomic swap + 1-frame repaint epoch increment.
        self.resolved_themes = next_themes;
        self.active_skin = Some(validated_skin);
        self.theme_epoch = self.theme_epoch.saturating_add(1);
        self.render_epoch = self.render_epoch.saturating_add(1);
        Ok(())
    }

    /// Removes the active white-label skin and restores the base loaded package tokens.
    pub fn clear_skin(&mut self) {
        if self.active_skin.is_some() {
            self.active_skin = None;
            self.resolved_themes = self.package.themes_for_density(self.density);
            self.theme_epoch = self.theme_epoch.saturating_add(1);
            self.render_epoch = self.render_epoch.saturating_add(1);
        }
    }

    /// Current `viz.shell.theme` setting.
    pub const fn setting(&self) -> ThemeSetting {
        self.setting
    }

    /// Current injected OS theme preference (used when `setting() == ThemeSetting::System`).
    pub const fn os_preference(&self) -> ThemeId {
        self.os_preference
    }

    /// Current spacing density mode.
    pub const fn density(&self) -> DensityMode {
        self.density
    }

    /// Resolved active [`ThemeId`].
    pub const fn active_theme(&self) -> ThemeId {
        self.setting.resolve(self.os_preference)
    }

    /// Resolved [`ThemeTokens`] for the active theme.
    pub fn active_tokens(&self) -> Option<&ThemeTokens> {
        self.resolved_themes.get(&self.active_theme())
    }

    /// Resolved [`ThemeTokens`] for any specific [`ThemeId`].
    pub fn tokens_for(&self, theme: ThemeId) -> Option<&ThemeTokens> {
        self.resolved_themes.get(&theme)
    }

    /// Token-derived 3D viewport palette for the active theme.
    pub fn viewport_palette(&self) -> Option<ViewportPalette> {
        self.active_tokens().map(ThemeTokens::viewport_palette)
    }

    /// Single mapped [`ToolkitVisuals`] bundle for the active theme (`REQ-001`).
    pub fn visuals(&self) -> Option<ToolkitVisuals> {
        self.active_tokens().map(to_toolkit_visuals)
    }

    /// Monotonically increasing epoch bumped on every committed theme, density, or skin change.
    pub const fn theme_epoch(&self) -> u64 {
        self.theme_epoch
    }

    /// Current `viz.shell.ui_scale` setting (`REQ-VIZ.SHELL.THEME.SCALE-001`).
    pub const fn ui_scale(&self) -> UiScale {
        self.ui_scale
    }

    /// Current OS display scale factor (`AC-1`).
    pub const fn os_scale_factor(&self) -> OsScaleFactor {
        self.os_scale_factor
    }

    /// Effective combined display scale (`os_scale_factor × ui_scale`, `AC-1`).
    pub const fn effective_scale(&self) -> EffectiveScale {
        EffectiveScale::new(self.os_scale_factor, self.ui_scale)
    }

    /// Current `viz.shell.reduced_motion` setting (`REQ-VIZ.SHELL.THEME.SCALE-003`).
    pub const fn reduced_motion_setting(&self) -> ReducedMotionSetting {
        self.reduced_motion_setting
    }

    /// Current OS reduced-motion preference (`REQ-VIZ.SHELL.THEME.SCALE-003`).
    pub const fn os_reduced_motion(&self) -> bool {
        self.os_reduced_motion
    }

    /// Effective [`MotionPolicy`] published to animation consumers (`REQ-003`, `AC-3`).
    pub const fn motion_policy(&self) -> MotionPolicy {
        self.reduced_motion_setting.resolve(self.os_reduced_motion)
    }

    /// Monotonically increasing epoch bumped on every committed UI scale or OS scale change.
    pub const fn scale_epoch(&self) -> u64 {
        self.scale_epoch
    }

    /// Monotonically increasing epoch bumped on every effective reduced-motion change.
    pub const fn motion_epoch(&self) -> u64 {
        self.motion_epoch
    }

    /// Current `viz.shell.language` setting (`REQ-VIZ.SHELL.THEME.L10N-004`).
    pub fn language_setting(&self) -> &LanguageSetting {
        &self.language_setting
    }

    /// Current injected OS language tag (used when `viz.shell.language == "system"`).
    pub fn os_language(&self) -> &LanguageTag {
        &self.os_language
    }

    /// Effective resolved BCP 47 [`LanguageTag`] for the active frame (`REQ-004`, `AC-5`).
    pub fn active_language(&self) -> LanguageTag {
        self.language_setting.resolve(&self.os_language)
    }

    /// Monotonically increasing epoch bumped on every effective UI language change.
    pub const fn l10n_epoch(&self) -> u64 {
        self.l10n_epoch
    }

    /// Builds a fresh cached [`CatalogUiText`] for the active language and script font table
    /// (`REQ-VIZ.SHELL.THEME.L10N-004`, `AC-5`).
    pub fn ui_text(&self, catalogs: Arc<CatalogSet>, fonts: ScriptFontTable) -> Arc<CatalogUiText> {
        Arc::new(CatalogUiText::new(catalogs, self.active_language(), fonts))
    }

    /// Resolves the active per-language [`FontFallbackChain`] from `fonts` (`REQ-004`, `AC-5`).
    pub fn font_fallback_chain(&self, fonts: &ScriptFontTable) -> FontFallbackChain {
        fonts.resolve(&self.active_language()).0
    }

    /// Unified monotonically increasing render epoch bumped on any theme, scale, motion, or language change.
    pub const fn render_epoch(&self) -> u64 {
        self.render_epoch
    }

    /// Constructs the active [`PanelScaleContext`] for [`crate::panel::PanelUi`] rendering.
    pub fn panel_scale_context(&self) -> Option<PanelScaleContext> {
        self.active_tokens()
            .map(|tok| PanelScaleContext::from_tokens(tok, self.effective_scale(), self.motion_policy()))
    }

    /// Resolves the effective animation duration in milliseconds for `token_name` under the active
    /// theme and [`MotionPolicy`] (`0` whenever reduced motion is effectively on).
    pub fn motion_duration_ms(&self, token_name: &str) -> Option<u32> {
        self.active_tokens().and_then(|tok| self.motion_policy().token_duration_ms(tok, token_name))
    }

    /// Creates a panel-open [`PanelTransition`] using the active theme and [`MotionPolicy`] (`AC-3`).
    pub fn open_panel_transition(&self) -> Option<PanelTransition> {
        self.active_tokens().and_then(|tok| PanelTransition::panel_open(tok, self.motion_policy()))
    }

    /// Creates a panel-close [`PanelTransition`] using the active theme and [`MotionPolicy`].
    pub fn close_panel_transition(&self) -> Option<PanelTransition> {
        self.active_tokens().and_then(|tok| PanelTransition::panel_close(tok, self.motion_policy()))
    }

    /// Whether the runtime fell back to the bundled UX token package (`REQ-002`, `AC-4`).
    pub const fn is_fallback(&self) -> bool {
        self.using_bundled_fallback
    }

    /// Recorded fallback and deprecation diagnostics.
    pub fn diagnostics(&self) -> &[ThemeDiagnostic] {
        &self.diagnostics
    }

    /// Currently active validated white-label skin, if any.
    pub fn active_skin(&self) -> Option<&Skin> {
        self.active_skin.as_ref()
    }

    /// Decoded logo assets of the currently active skin (empty if no skin is applied).
    pub fn logos(&self) -> Option<&BTreeMap<String, LogoAsset>> {
        self.active_skin.as_ref().map(|s| &s.logos)
    }

    /// Underlying loaded [`TokenPackage`].
    pub fn package(&self) -> &TokenPackage {
        &self.package
    }

    /// Locked 4-theme × 8-slot status/tolerance palette snapshot of the loaded package.
    pub fn status_snapshot(&self) -> &StatusPaletteSnapshot {
        self.package.status_snapshot()
    }
}

// ------------------------------------------------------------------ internal loading & resolution helpers

fn diagnostic_from_load_error(err: &ThemeTokenError) -> ThemeDiagnostic {
    match err {
        ThemeTokenError::PackageInvalid { path, detail } => ThemeDiagnostic::new("PackageInvalid", path, detail),
        ThemeTokenError::UnresolvedAlias { theme, token, alias } => ThemeDiagnostic::new(
            "UnresolvedAlias",
            alias.clone(),
            format!("theme {theme} token {token} failed to resolve alias {alias}"),
        ),
        other => ThemeDiagnostic::new(other.code(), "package", other.to_string()),
    }
}

fn select_primary_alias_finding(pkg: &Package) -> Option<&fid_design_pkg::Finding> {
    // Prefer the token that directly holds the missing target alias (e.g. `sem.brand.accent`
    // rather than an alphabetically earlier `comp.button.bg.primary` consumer).
    let direct = pkg.findings.iter().find(|f| {
        f.code == Code::AliasUnresolved
            && f.detail.trim().strip_suffix(" is not a token").is_some_and(|target| {
                pkg.tokens
                    .get(&f.subject)
                    .is_some_and(|tok| tok.alias() == Some(target) || tok.nested_refs.iter().any(|r| r == target))
            })
    });
    direct.or_else(|| pkg.findings.iter().find(|f| f.code == Code::AliasUnresolved))
}

fn extract_alias_from_finding(pkg: &Package, finding: &fid_design_pkg::Finding) -> String {
    let detail = finding.detail.trim();
    if let Some(target) = detail.strip_suffix(" is not a token") {
        if !target.is_empty() {
            return format!("{{{target}}}");
        }
    }
    if let Some(target) = detail.strip_prefix("alias cycle through ") {
        if !target.is_empty() {
            return format!("{{{target}}} (cycle)");
        }
    }
    if !detail.is_empty() {
        return detail.to_string();
    }
    if let Some(tok) = pkg.tokens.get(&finding.subject) {
        if let Some(target) = tok.alias() {
            return format!("{{{target}}}");
        }
        if let Some(first_nested) = tok.nested_refs.first() {
            return format!("{{{first_nested}}}");
        }
    }
    finding.subject.clone()
}

fn is_protected_non_brand_token(name: &str) -> bool {
    if StatusPaletteSlot::parse_skin_key(name).is_some() {
        return true;
    }
    name.starts_with("sem.status.")
        || name.starts_with("status.")
        || name.starts_with("sem.data.")
        || name.starts_with("data.")
        || name.starts_with("pal.")
        || matches!(name, "out-of-tolerance" | "under-tolerance" | "over-tolerance" | "under" | "over")
}

fn value_as_skin_string(val: &CValue, source: &str, key: &str) -> Result<String, ThemeTokenError> {
    match val {
        CValue::Str(s) => Ok(s.clone()),
        _ => Err(ThemeTokenError::PackageInvalid {
            path: source.to_string(),
            detail: format!("skin value for {key:?} must be a string"),
        }),
    }
}

fn parse_brand_override_value(tok: &str, raw_val: &str, source: &str) -> Result<SkinValue, ThemeTokenError> {
    if tok == BRAND_TIER_DISPLAY_FONT_TOKEN {
        let trimmed = raw_val.trim();
        if trimmed.is_empty() || trimmed.len() > 128 || trimmed.chars().any(fid_types::text::is_forbidden_char) {
            return Err(ThemeTokenError::PackageInvalid {
                path: source.to_string(),
                detail: format!("invalid font-family override for {tok}"),
            });
        }
        return Ok(SkinValue::FontFamily(trimmed.to_string()));
    }
    let rgba = Rgba::parse_hex(raw_val).map_err(|e| ThemeTokenError::PackageInvalid {
        path: source.to_string(),
        detail: format!("invalid color override for {tok}: {e}"),
    })?;
    Ok(SkinValue::Color(rgba))
}

fn skin_file_base_dir(path: &Path) -> &Path {
    match path.parent() {
        Some(p) if !p.as_os_str().is_empty() => p,
        _ => Path::new("."),
    }
}

fn resolve_contained_asset_path(base_dir: &Path, rel: &str, asset_name: &str) -> Result<PathBuf, ThemeTokenError> {
    if rel.is_empty() {
        return Err(ThemeTokenError::InvalidAsset {
            asset: asset_name.to_string(),
            detail: "logo path must not be empty".to_string(),
        });
    }
    let rel_path = Path::new(rel);
    if rel_path.is_absolute() {
        return Err(ThemeTokenError::InvalidAsset {
            asset: asset_name.to_string(),
            detail: "logo path must be relative to the skin directory".to_string(),
        });
    }
    let effective_base = if base_dir.as_os_str().is_empty() { Path::new(".") } else { base_dir };
    let mut cur = effective_base.to_path_buf();
    for comp in rel_path.components() {
        match comp {
            Component::Normal(seg) => {
                cur.push(seg);
                let meta = fs::symlink_metadata(&cur).map_err(|e| ThemeTokenError::InvalidAsset {
                    asset: asset_name.to_string(),
                    detail: format!("logo path component unreadable ({}): {e}", cur.display()),
                })?;
                if meta.file_type().is_symlink() {
                    return Err(ThemeTokenError::InvalidAsset {
                        asset: asset_name.to_string(),
                        detail: "symbolic links are not allowed along logo asset paths".to_string(),
                    });
                }
            }
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                return Err(ThemeTokenError::InvalidAsset {
                    asset: asset_name.to_string(),
                    detail: format!("logo path {rel:?} escapes skin directory"),
                });
            }
        }
    }
    let canon_base = fs::canonicalize(effective_base).map_err(|e| ThemeTokenError::InvalidAsset {
        asset: asset_name.to_string(),
        detail: format!("cannot canonicalize skin base dir: {e}"),
    })?;
    let canon_target = fs::canonicalize(&cur).map_err(|e| ThemeTokenError::InvalidAsset {
        asset: asset_name.to_string(),
        detail: format!("cannot canonicalize logo path: {e}"),
    })?;
    if !canon_target.starts_with(&canon_base) {
        return Err(ThemeTokenError::InvalidAsset {
            asset: asset_name.to_string(),
            detail: format!("logo path {rel:?} resolves outside skin directory"),
        });
    }
    Ok(canon_target)
}

fn check_no_symlinks_under(root: &Path, target: &Path) -> Result<(), ThemeTokenError> {
    let rel = target.strip_prefix(root).unwrap_or(target);
    let mut cur = root.to_path_buf();
    for comp in rel.components() {
        if let Component::Normal(seg) = comp {
            cur.push(seg);
            let meta = fs::symlink_metadata(&cur).map_err(|e| ThemeTokenError::PackageInvalid {
                path: cur.display().to_string(),
                detail: format!("cannot inspect file: {e}"),
            })?;
            if meta.file_type().is_symlink() {
                return Err(ThemeTokenError::PackageInvalid {
                    path: cur.display().to_string(),
                    detail: "symbolic links are not allowed in token packages".to_string(),
                });
            }
        }
    }
    Ok(())
}

fn optional_file_present(root: &Path, target: &Path) -> Result<bool, ThemeTokenError> {
    let rel = target.strip_prefix(root).unwrap_or(target);
    let segs: Vec<_> = rel
        .components()
        .filter_map(|c| match c {
            Component::Normal(s) => Some(s),
            _ => None,
        })
        .collect();
    let mut cur = root.to_path_buf();
    for (idx, seg) in segs.iter().enumerate() {
        cur.push(seg);
        let is_last = idx + 1 == segs.len();
        match fs::symlink_metadata(&cur) {
            Ok(meta) => {
                if meta.file_type().is_symlink() {
                    return Err(ThemeTokenError::PackageInvalid {
                        path: cur.display().to_string(),
                        detail: "symbolic links are not allowed in token packages".to_string(),
                    });
                }
                if is_last && !meta.is_file() {
                    return Err(ThemeTokenError::PackageInvalid {
                        path: cur.display().to_string(),
                        detail: "optional package entry must be a regular file".to_string(),
                    });
                }
                if !is_last && !meta.is_dir() {
                    return Err(ThemeTokenError::PackageInvalid {
                        path: cur.display().to_string(),
                        detail: "package path component must be a directory".to_string(),
                    });
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(false),
            Err(e) => {
                return Err(ThemeTokenError::PackageInvalid {
                    path: cur.display().to_string(),
                    detail: format!("cannot inspect optional file: {e}"),
                });
            }
        }
    }
    Ok(true)
}

fn read_json_bounded(root: &Path, path: &Path) -> Result<CValue, ThemeTokenError> {
    check_no_symlinks_under(root, path)?;
    let path_str = path.display().to_string();
    let file = File::open(path)
        .map_err(|e| ThemeTokenError::PackageInvalid { path: path_str.clone(), detail: format!("cannot open: {e}") })?;
    let cap = (MAX_FILE_BYTES as u64).saturating_add(1);
    let mut buf = Vec::new();
    file.take(cap)
        .read_to_end(&mut buf)
        .map_err(|e| ThemeTokenError::PackageInvalid { path: path_str.clone(), detail: format!("cannot read: {e}") })?;
    if buf.len() > MAX_FILE_BYTES {
        return Err(ThemeTokenError::PackageInvalid {
            path: path_str,
            detail: format!("file exceeds {MAX_FILE_BYTES} byte limit"),
        });
    }
    fid_canon::parse_with_limits(&buf, MAX_FILE_BYTES, MAX_JSON_DEPTH).map_err(|e| ThemeTokenError::PackageInvalid {
        path: path.display().to_string(),
        detail: format!("invalid JSON: {e}"),
    })
}

fn collect_tokens_json_files(
    root: &Path,
    dir: &Path,
    depth: usize,
    out: &mut Vec<(String, PathBuf)>,
) -> Result<(), ThemeTokenError> {
    if depth > fid_design_pkg::MAX_DIR_DEPTH {
        return Err(ThemeTokenError::PackageInvalid {
            path: dir.display().to_string(),
            detail: "tokens directory exceeds maximum nesting depth".to_string(),
        });
    }
    let mut entries = Vec::new();
    for entry in fs::read_dir(dir).map_err(|e| ThemeTokenError::PackageInvalid {
        path: dir.display().to_string(),
        detail: format!("cannot read dir: {e}"),
    })? {
        let entry = entry.map_err(|e| ThemeTokenError::PackageInvalid {
            path: dir.display().to_string(),
            detail: format!("dir entry error: {e}"),
        })?;
        entries.push(entry.path());
    }
    entries.sort();
    for path in entries {
        let meta = fs::symlink_metadata(&path).map_err(|e| ThemeTokenError::PackageInvalid {
            path: path.display().to_string(),
            detail: format!("cannot stat path: {e}"),
        })?;
        if meta.file_type().is_symlink() {
            return Err(ThemeTokenError::PackageInvalid {
                path: path.display().to_string(),
                detail: "symbolic links are not allowed in token packages".to_string(),
            });
        }
        if meta.is_dir() {
            collect_tokens_json_files(root, &path, depth + 1, out)?;
        } else if path.file_name().and_then(|s| s.to_str()).is_some_and(|n| n.ends_with(".tokens.json")) {
            let rel = path
                .strip_prefix(root)
                .map(|p| format!("tokens/{}", p.to_string_lossy().replace('\\', "/")))
                .unwrap_or_else(|_| path.display().to_string());
            out.push((rel, path));
        }
    }
    Ok(())
}

struct CompanionJsonSet {
    themes: BTreeMap<ThemeId, CValue>,
    densities: BTreeMap<DensityMode, CValue>,
    brand_tier: CValue,
    status: CValue,
    elevation_raw: Option<CValue>,
    tolerance_under_over: Option<(Rgb8, Rgb8)>,
}

impl CompanionJsonSet {
    fn load_from_dir(root: &Path, tokens_dir: &Path) -> Result<Self, ThemeTokenError> {
        let mut themes = BTreeMap::new();
        for theme_id in ThemeId::ALL {
            let p = tokens_dir.join("themes").join(theme_id.file_name());
            themes.insert(theme_id, read_json_bounded(root, &p)?);
        }

        let mut densities = BTreeMap::new();
        let comfortable_path = tokens_dir.join("density/comfortable.json");
        densities.insert(DensityMode::Comfortable, read_json_bounded(root, &comfortable_path)?);
        let compact_path = tokens_dir.join("density/compact.json");
        if optional_file_present(root, &compact_path)? {
            densities.insert(DensityMode::Compact, read_json_bounded(root, &compact_path)?);
        }

        let brand_tier = read_json_bounded(root, &tokens_dir.join("brand-tier.json"))?;
        let status = read_json_bounded(root, &tokens_dir.join("status.json"))?;

        let elev_path = tokens_dir.join("elevation.tokens.json");
        let elevation_raw =
            if optional_file_present(root, &elev_path)? { Some(read_json_bounded(root, &elev_path)?) } else { None };

        // Optional fonts.json structural check if present.
        let fonts_path = tokens_dir.join("fonts.json");
        if optional_file_present(root, &fonts_path)? {
            let fonts_val = read_json_bounded(root, &fonts_path)?;
            validate_fonts_json(&fonts_val, &fonts_path.display().to_string())?;
        }

        // Optional palettes/catalogue.json -> read locked under/over tolerance colors.
        let cat_path = tokens_dir.join("palettes/catalogue.json");
        let tolerance_under_over = if optional_file_present(root, &cat_path)? {
            let cat_val = read_json_bounded(root, &cat_path)?;
            let default_pal = parse_palette_catalogue_default(&cat_val, &cat_path.display().to_string())?;
            let pal_path = tokens_dir.join("palettes").join(format!("{default_pal}.json"));
            let pal_val = read_json_bounded(root, &pal_path)?;
            Some(parse_palette_under_over(&pal_val, &pal_path.display().to_string())?)
        } else {
            None
        };

        Ok(Self { themes, densities, brand_tier, status, elevation_raw, tolerance_under_over })
    }

    fn from_bundled() -> Result<Self, ThemeTokenError> {
        let parse = |label: &str, text: &str| -> Result<CValue, ThemeTokenError> {
            fid_canon::parse_with_limits(text.as_bytes(), MAX_FILE_BYTES, MAX_JSON_DEPTH).map_err(|e| {
                ThemeTokenError::PackageInvalid { path: label.to_string(), detail: format!("bundled JSON error: {e}") }
            })
        };

        let mut themes = BTreeMap::new();
        for (id, text) in BUNDLED_TOKEN_FILES.themes {
            themes.insert(*id, parse(id.file_name(), text)?);
        }

        let mut densities = BTreeMap::new();
        densities.insert(
            DensityMode::Comfortable,
            parse("density/comfortable.json", BUNDLED_TOKEN_FILES.density_comfortable)?,
        );
        densities.insert(DensityMode::Compact, parse("density/compact.json", BUNDLED_TOKEN_FILES.density_compact)?);

        let brand_tier = parse("brand-tier.json", BUNDLED_TOKEN_FILES.brand_tier)?;
        let status = parse("status.json", BUNDLED_TOKEN_FILES.status)?;
        let fonts = parse("fonts.json", BUNDLED_TOKEN_FILES.fonts)?;
        validate_fonts_json(&fonts, "fonts.json")?;
        let cat = parse("palettes/catalogue.json", BUNDLED_TOKEN_FILES.palette_catalogue)?;
        let _default_id = parse_palette_catalogue_default(&cat, "palettes/catalogue.json")?;
        let pal = parse(BUNDLED_TOKEN_FILES.palette_default.0, BUNDLED_TOKEN_FILES.palette_default.1)?;
        let tolerance_under_over = Some(parse_palette_under_over(&pal, BUNDLED_TOKEN_FILES.palette_default.0)?);
        let elevation_raw = Some(parse("elevation.tokens.json", BUNDLED_TOKEN_FILES.elevation_raw)?);

        Ok(Self { themes, densities, brand_tier, status, elevation_raw, tolerance_under_over })
    }
}

fn validate_fonts_json(val: &CValue, path: &str) -> Result<(), ThemeTokenError> {
    let obj = as_obj(val, path)?;
    if obj.get("format") != Some(&CValue::Str("font-list@1".to_string())) {
        return Err(ThemeTokenError::PackageInvalid {
            path: path.to_string(),
            detail: "fonts.json format must be \"font-list@1\"".to_string(),
        });
    }
    Ok(())
}

fn parse_palette_catalogue_default(val: &CValue, path: &str) -> Result<String, ThemeTokenError> {
    let obj = as_obj(val, path)?;
    if obj.get("format") != Some(&CValue::Str("palette-catalogue@1".to_string())) {
        return Err(ThemeTokenError::PackageInvalid {
            path: path.to_string(),
            detail: "catalogue.json format must be \"palette-catalogue@1\"".to_string(),
        });
    }
    let default_name = as_str(
        obj.get("default").ok_or_else(|| ThemeTokenError::PackageInvalid {
            path: path.to_string(),
            detail: "catalogue.json missing `default`".to_string(),
        })?,
        path,
        "default",
    )?;
    if default_name.contains('/') || default_name.contains('\\') || default_name.contains("..") {
        return Err(ThemeTokenError::PackageInvalid {
            path: path.to_string(),
            detail: "invalid palette identifier in catalogue.json".to_string(),
        });
    }
    Ok(default_name.to_string())
}

fn parse_palette_under_over(val: &CValue, path: &str) -> Result<(Rgb8, Rgb8), ThemeTokenError> {
    let obj = as_obj(val, path)?;
    let under_s = as_str(
        obj.get("under").ok_or_else(|| ThemeTokenError::PackageInvalid {
            path: path.to_string(),
            detail: "palette missing `under` tolerance color".to_string(),
        })?,
        path,
        "under",
    )?;
    let over_s = as_str(
        obj.get("over").ok_or_else(|| ThemeTokenError::PackageInvalid {
            path: path.to_string(),
            detail: "palette missing `over` tolerance color".to_string(),
        })?,
        path,
        "over",
    )?;
    let under = Rgb8::parse_hex(under_s).map_err(|e| ThemeTokenError::PackageInvalid {
        path: path.to_string(),
        detail: format!("invalid `under` hex color: {e}"),
    })?;
    let over = Rgb8::parse_hex(over_s).map_err(|e| ThemeTokenError::PackageInvalid {
        path: path.to_string(),
        detail: format!("invalid `over` hex color: {e}"),
    })?;
    Ok((under, over))
}

fn as_obj<'a>(val: &'a CValue, path: &str) -> Result<&'a BTreeMap<String, CValue>, ThemeTokenError> {
    match val {
        CValue::Obj(m) => Ok(m),
        _ => {
            Err(ThemeTokenError::PackageInvalid { path: path.to_string(), detail: "expected JSON object".to_string() })
        }
    }
}

fn as_str<'a>(val: &'a CValue, path: &str, ctx: &str) -> Result<&'a str, ThemeTokenError> {
    match val {
        CValue::Str(s) => Ok(s.as_str()),
        _ => Err(ThemeTokenError::PackageInvalid {
            path: path.to_string(),
            detail: format!("expected string for {ctx}"),
        }),
    }
}

fn parse_brand_tier(val: &CValue) -> Result<BTreeSet<String>, ThemeTokenError> {
    let obj = as_obj(val, "brand-tier.json")?;
    if obj.get("format") != Some(&CValue::Str("fid-design-brand-tier@1".to_string())) {
        return Err(ThemeTokenError::PackageInvalid {
            path: "brand-tier.json".to_string(),
            detail: "brand-tier.json format must be \"fid-design-brand-tier@1\"".to_string(),
        });
    }
    let Some(CValue::Arr(items)) = obj.get("tokens") else {
        return Err(ThemeTokenError::PackageInvalid {
            path: "brand-tier.json".to_string(),
            detail: "brand-tier.json missing `tokens` array".to_string(),
        });
    };
    if items.len() > MAX_BRAND_TIER_TOKENS {
        return Err(ThemeTokenError::PackageInvalid {
            path: "brand-tier.json".to_string(),
            detail: format!(
                "brand-tier.json lists {} tokens; at most {MAX_BRAND_TIER_TOKENS} allowed (REQ-UX.TOKENS.COLOR-005)",
                items.len()
            ),
        });
    }
    let mut out = BTreeSet::new();
    for item in items {
        let name = as_str(item, "brand-tier.json", "tokens[]")?;
        // Retain explicit protected-token rejection first (defense-in-depth + clear diagnostic).
        if is_protected_non_brand_token(name) {
            return Err(ThemeTokenError::PackageInvalid {
                path: "brand-tier.json".to_string(),
                detail: format!("protected status/tolerance/data-palette token {name:?} cannot be in brand tier"),
            });
        }
        if !fid_design_pkg::is_valid_name(name) {
            return Err(ThemeTokenError::PackageInvalid {
                path: "brand-tier.json".to_string(),
                detail: format!("invalid token name {name:?} in brand-tier.json"),
            });
        }
        if !(name.starts_with("sem.brand.") || name == BRAND_TIER_DISPLAY_FONT_TOKEN) {
            return Err(ThemeTokenError::PackageInvalid {
                path: "brand-tier.json".to_string(),
                detail: format!(
                    "token {name:?} is outside sem.brand.* and {BRAND_TIER_DISPLAY_FONT_TOKEN} (REQ-UX.TOKENS.COLOR-005)"
                ),
            });
        }
        if !out.insert(name.to_string()) {
            return Err(ThemeTokenError::PackageInvalid {
                path: "brand-tier.json".to_string(),
                detail: format!("duplicate token {name:?} in brand-tier.json"),
            });
        }
    }
    Ok(out)
}

struct ParsedDensity {
    bindings: BTreeMap<String, String>,
    target_min: BTreeMap<ThemeId, f32>,
}

fn parse_density(val: &CValue, mode: DensityMode) -> Result<ParsedDensity, ThemeTokenError> {
    let label = format!("density/{}.json", mode.as_str());
    let obj = as_obj(val, &label)?;
    if obj.get("format") != Some(&CValue::Str("fid-design-density@1".to_string())) {
        return Err(ThemeTokenError::PackageInvalid {
            path: label,
            detail: "density file format must be \"fid-design-density@1\"".to_string(),
        });
    }
    if obj.get("density") != Some(&CValue::Str(mode.as_str().to_string())) {
        return Err(ThemeTokenError::PackageInvalid {
            path: label,
            detail: format!("density file `density` must equal {:?}", mode.as_str()),
        });
    }
    let bindings_obj = as_obj(
        obj.get("bindings").ok_or_else(|| ThemeTokenError::PackageInvalid {
            path: label.clone(),
            detail: "density file missing `bindings`".to_string(),
        })?,
        &label,
    )?;
    let mut bindings = BTreeMap::new();
    for (k, v) in bindings_obj {
        if !k.starts_with("sem.space.") {
            return Err(ThemeTokenError::PackageInvalid {
                path: label.clone(),
                detail: format!("density file binding {k:?} must be under sem.space.*"),
            });
        }
        bindings.insert(k.clone(), as_str(v, &label, k)?.to_string());
    }
    for req in REQUIRED_SEMANTIC_SPACE {
        if !bindings.contains_key(req) {
            return Err(ThemeTokenError::PackageInvalid {
                path: label.clone(),
                detail: format!("density file missing required semantic spacing binding {req}"),
            });
        }
    }

    let targets_obj = as_obj(
        obj.get("target_min").ok_or_else(|| ThemeTokenError::PackageInvalid {
            path: label.clone(),
            detail: "density file missing `target_min`".to_string(),
        })?,
        &label,
    )?;
    let mut target_min = BTreeMap::new();
    for theme_id in ThemeId::ALL {
        let raw = as_str(
            targets_obj.get(theme_id.as_str()).ok_or_else(|| ThemeTokenError::PackageInvalid {
                path: label.clone(),
                detail: format!("density target_min missing theme {}", theme_id.as_str()),
            })?,
            &label,
            theme_id.as_str(),
        )?;
        let px = parse_dimension_px(raw, &label, theme_id.as_str(), DimensionBounds::Positive)?;
        if !px.is_finite() || px <= 0.0 || px > 512.0 {
            return Err(ThemeTokenError::PackageInvalid {
                path: label,
                detail: format!("target_min.{} must be in (0, 512] px, got {raw:?}", theme_id.as_str()),
            });
        }
        target_min.insert(theme_id, px);
    }

    Ok(ParsedDensity { bindings, target_min })
}

struct ParsedStatus {
    cues: BTreeMap<String, StatusCue>,
    pairs: Vec<StatusCvdPairSpec>,
    snapshot: StatusPaletteSnapshot,
}

fn parse_status(val: &CValue, under_over: Option<(Rgb8, Rgb8)>) -> Result<ParsedStatus, ThemeTokenError> {
    let label = "status.json";
    let obj = as_obj(val, label)?;
    if obj.get("format") != Some(&CValue::Str("status-palette@1".to_string())) {
        return Err(ThemeTokenError::PackageInvalid {
            path: label.to_string(),
            detail: "status.json format must be \"status-palette@1\"".to_string(),
        });
    }

    let cues_obj = as_obj(
        obj.get("cues").ok_or_else(|| ThemeTokenError::PackageInvalid {
            path: label.to_string(),
            detail: "status.json missing `cues`".to_string(),
        })?,
        label,
    )?;
    let mut cues = BTreeMap::new();
    for (key, cval) in cues_obj {
        let cobj = as_obj(cval, label)?;
        let glyph = as_str(
            cobj.get("glyph").ok_or_else(|| ThemeTokenError::PackageInvalid {
                path: label.to_string(),
                detail: format!("cue {key} missing `glyph`"),
            })?,
            label,
            "glyph",
        )?
        .to_string();
        let text = as_str(
            cobj.get("text").ok_or_else(|| ThemeTokenError::PackageInvalid {
                path: label.to_string(),
                detail: format!("cue {key} missing `text`"),
            })?,
            label,
            "text",
        )?
        .to_string();
        cues.insert(key.clone(), StatusCue { key: key.clone(), glyph, text });
    }

    let themes_obj = as_obj(
        obj.get("themes").ok_or_else(|| ThemeTokenError::PackageInvalid {
            path: label.to_string(),
            detail: "status.json missing `themes`".to_string(),
        })?,
        label,
    )?;

    let mut snapshot = StatusPaletteSnapshot::default();
    let mut pairs = Vec::new();
    let conforms_cue = cues.get("conforms").ok_or_else(|| ThemeTokenError::PackageInvalid {
        path: label.to_string(),
        detail: "status.json missing `conforms` cue".to_string(),
    })?;
    let nonconforms_cue = cues.get("nonconforms").ok_or_else(|| ThemeTokenError::PackageInvalid {
        path: label.to_string(),
        detail: "status.json missing `nonconforms` cue".to_string(),
    })?;
    let stale_cue = cues.get("stale").ok_or_else(|| ThemeTokenError::PackageInvalid {
        path: label.to_string(),
        detail: "status.json missing `stale` cue".to_string(),
    })?;

    for theme_id in ThemeId::ALL {
        let tname = theme_id.as_str();
        let tmap = as_obj(
            themes_obj.get(tname).ok_or_else(|| ThemeTokenError::PackageInvalid {
                path: label.to_string(),
                detail: format!("status.json missing theme {tname}"),
            })?,
            label,
        )?;
        for slot in StatusPaletteSlot::ALL {
            if let Some(json_key) = slot.status_json_key() {
                let hex = as_str(
                    tmap.get(json_key).ok_or_else(|| ThemeTokenError::PackageInvalid {
                        path: label.to_string(),
                        detail: format!("status.json theme {tname} missing {json_key}"),
                    })?,
                    label,
                    json_key,
                )?;
                let rgb = Rgb8::parse_hex(hex).map_err(|e| ThemeTokenError::PackageInvalid {
                    path: label.to_string(),
                    detail: format!("status.json {tname}.{json_key}: {e}"),
                })?;
                snapshot.colors.insert((theme_id, slot), rgb);
            }
        }
        if let Some((under, over)) = under_over {
            snapshot.colors.insert((theme_id, StatusPaletteSlot::UnderTolerance), under);
            snapshot.colors.insert((theme_id, StatusPaletteSlot::OverTolerance), over);
        }

        let conforms_hex = snapshot.get(theme_id, StatusPaletteSlot::Conforms).map(Rgb8::to_hex).unwrap_or_default();
        let nonconforms_hex =
            snapshot.get(theme_id, StatusPaletteSlot::Nonconforms).map(Rgb8::to_hex).unwrap_or_default();
        let stale_hex = snapshot.get(theme_id, StatusPaletteSlot::Stale).map(Rgb8::to_hex).unwrap_or_default();

        pairs.push(StatusCvdPairSpec {
            id: format!("{tname}-conforms-vs-nonconforms"),
            theme: theme_id,
            a_label: "conforms".to_string(),
            a_hex: conforms_hex.clone(),
            a_glyph: conforms_cue.glyph.clone(),
            a_text: conforms_cue.text.clone(),
            b_label: "nonconforms".to_string(),
            b_hex: nonconforms_hex,
            b_glyph: nonconforms_cue.glyph.clone(),
            b_text: nonconforms_cue.text.clone(),
            min_delta_e: 35.0,
        });
        pairs.push(StatusCvdPairSpec {
            id: format!("{tname}-conforms-vs-stale"),
            theme: theme_id,
            a_label: "conforms".to_string(),
            a_hex: conforms_hex,
            a_glyph: conforms_cue.glyph.clone(),
            a_text: conforms_cue.text.clone(),
            b_label: "stale".to_string(),
            b_hex: stale_hex,
            b_glyph: stale_cue.glyph.clone(),
            b_text: stale_cue.text.clone(),
            min_delta_e: 35.0,
        });
    }

    Ok(ParsedStatus { cues, pairs, snapshot })
}

fn parse_theme_bindings(val: &CValue, theme_id: ThemeId) -> Result<BTreeMap<String, String>, ThemeTokenError> {
    let label = format!("themes/{}", theme_id.file_name());
    let obj = as_obj(val, &label)?;
    if obj.get("format") != Some(&CValue::Str("fid-design-theme@1".to_string())) {
        return Err(ThemeTokenError::PackageInvalid {
            path: label,
            detail: "theme file format must be \"fid-design-theme@1\"".to_string(),
        });
    }
    if obj.get("theme") != Some(&CValue::Str(theme_id.as_str().to_string())) {
        return Err(ThemeTokenError::PackageInvalid {
            path: label,
            detail: format!("theme file `theme` must equal {:?}", theme_id.as_str()),
        });
    }
    let bindings_obj = as_obj(
        obj.get("bindings").ok_or_else(|| ThemeTokenError::PackageInvalid {
            path: label.clone(),
            detail: "theme file missing `bindings`".to_string(),
        })?,
        &label,
    )?;
    let mut out = BTreeMap::new();
    for (k, v) in bindings_obj {
        if !(k.starts_with("sem.") && !k.starts_with("sem.space.")) {
            return Err(ThemeTokenError::PackageInvalid {
                path: label.clone(),
                detail: format!("theme file binding {k:?} must be a semantic color token under sem.*"),
            });
        }
        out.insert(k.clone(), as_str(v, &label, k)?.to_string());
    }
    for req in REQUIRED_SEMANTIC_COLORS {
        if !out.contains_key(req) {
            return Err(ThemeTokenError::UnresolvedAlias {
                theme: theme_id.setting_str().to_string(),
                token: req.to_string(),
                alias: format!("missing required semantic color binding {req} in {label}"),
            });
        }
    }
    Ok(out)
}

fn extract_elevation_roles(val: &CValue) -> BTreeMap<String, (Option<String>, Option<String>)> {
    let mut out = BTreeMap::new();
    let Some(CValue::Obj(elev_group)) = (match val {
        CValue::Obj(top) => top.get("elev"),
        _ => None,
    }) else {
        return out;
    };
    for (level, node) in elev_group {
        if level.starts_with('$') {
            continue;
        }
        let CValue::Obj(obj) = node else {
            continue;
        };
        let roles = obj
            .get("$extensions")
            .and_then(|e| match e {
                CValue::Obj(m) => m.get("org.metrologymaven.elevation"),
                _ => None,
            })
            .and_then(|e| match e {
                CValue::Obj(m) => Some(m),
                _ => None,
            });
        if let Some(m) = roles {
            let surface = m.get("surface").and_then(|v| match v {
                CValue::Str(s) => Some(s.clone()),
                _ => None,
            });
            let border = m.get("border").and_then(|v| match v {
                CValue::Str(s) => Some(s.clone()),
                _ => None,
            });
            out.insert(format!("elev.{level}"), (surface, border));
        }
    }
    out
}

fn resolve_cvalue_alias<'a>(
    theme_label: &str,
    origin_token: &str,
    initial: &'a CValue,
    table: &'a BTreeMap<String, CValue>,
    deprecations: &BTreeMap<String, fid_design_pkg::Deprecation>,
    diagnostics: &mut Vec<ThemeDiagnostic>,
) -> Result<&'a CValue, ThemeTokenError> {
    let mut current_val = initial;
    let mut seen = BTreeSet::new();
    seen.insert(origin_token.to_string());

    for _ in 0..=MAX_ALIAS_DEPTH {
        let CValue::Str(s) = current_val else {
            return Ok(current_val);
        };
        let Some(target) = dtcg::parse_alias(s) else {
            return Ok(current_val);
        };
        let mut next_name = target.to_string();
        if let Some(dep) = deprecations.get(&next_name) {
            if let Some(repl) = &dep.replacement {
                diagnostics.push(ThemeDiagnostic::new(
                    "DeprecatedToken",
                    next_name.clone(),
                    format!("{next_name} is deprecated; redirected to {repl}"),
                ));
                next_name = repl.clone();
            }
        }
        if !seen.insert(next_name.clone()) {
            return Err(ThemeTokenError::UnresolvedAlias {
                theme: theme_label.to_string(),
                token: origin_token.to_string(),
                alias: format!("{{{target}}} (cycle)"),
            });
        }
        current_val = table.get(&next_name).ok_or_else(|| ThemeTokenError::UnresolvedAlias {
            theme: theme_label.to_string(),
            token: origin_token.to_string(),
            alias: format!("{{{target}}}"),
        })?;
    }

    Err(ThemeTokenError::UnresolvedAlias {
        theme: theme_label.to_string(),
        token: origin_token.to_string(),
        alias: format!("exceeded max alias depth {MAX_ALIAS_DEPTH}"),
    })
}

#[derive(Clone, Copy)]
enum DimensionBounds {
    /// Any finite signed length (e.g. shadow `offsetX`, `offsetY`, `spread`).
    Signed,
    /// Any finite length `>= 0.0` (e.g. `prim.space.*`, `sem.space.*`, shadow `blur`).
    NonNegative,
    /// Any finite length `> 0.0` (e.g. `size.*`, `type.*.fontSize`, `target_min`).
    Positive,
}

fn parse_dimension_px(raw: &str, path: &str, ctx: &str, bounds: DimensionBounds) -> Result<f32, ThemeTokenError> {
    let (num_str, factor) = if let Some(n) = raw.strip_suffix("px") {
        (n, 1.0_f32)
    } else if let Some(n) = raw.strip_suffix("pt") {
        // CSS reference pixel conversion: 1 pt = 4/3 px.
        (n, 4.0_f32 / 3.0_f32)
    } else {
        return Err(ThemeTokenError::PackageInvalid {
            path: path.to_string(),
            detail: format!("dimension {ctx} must end in `px` or `pt`, got {raw:?}"),
        });
    };
    let val: f32 = num_str.parse().map_err(|_| ThemeTokenError::PackageInvalid {
        path: path.to_string(),
        detail: format!("invalid numeric dimension for {ctx}: {raw:?}"),
    })?;
    let px = val * factor;
    if !val.is_finite() || !px.is_finite() {
        return Err(ThemeTokenError::PackageInvalid {
            path: path.to_string(),
            detail: format!("non-finite dimension for {ctx}: {raw:?}"),
        });
    }
    match bounds {
        DimensionBounds::Signed => {}
        DimensionBounds::NonNegative if px < 0.0 => {
            return Err(ThemeTokenError::PackageInvalid {
                path: path.to_string(),
                detail: format!("dimension {ctx} must be non-negative, got {raw:?}"),
            });
        }
        DimensionBounds::Positive if px <= 0.0 => {
            return Err(ThemeTokenError::PackageInvalid {
                path: path.to_string(),
                detail: format!("dimension {ctx} must be positive, got {raw:?}"),
            });
        }
        _ => {}
    }
    Ok(if px == 0.0 { 0.0 } else { px })
}

fn parse_duration_ms(raw: &str, path: &str, ctx: &str) -> Result<u32, ThemeTokenError> {
    let num_str = raw.strip_suffix("ms").ok_or_else(|| ThemeTokenError::PackageInvalid {
        path: path.to_string(),
        detail: format!("duration {ctx} must end in `ms`, got {raw:?}"),
    })?;
    let val: f64 = num_str.parse().map_err(|_| ThemeTokenError::PackageInvalid {
        path: path.to_string(),
        detail: format!("invalid duration for {ctx}: {raw:?}"),
    })?;
    if !val.is_finite() || val < 0.0 || val > f64::from(u32::MAX) {
        return Err(ThemeTokenError::PackageInvalid {
            path: path.to_string(),
            detail: format!("out-of-range duration for {ctx}: {raw:?}"),
        });
    }
    Ok(val.round() as u32)
}

fn parse_f64_num(val: &CValue, path: &str, ctx: &str) -> Result<f64, ThemeTokenError> {
    match val {
        CValue::Num(n) if n.is_finite() => Ok(*n),
        CValue::I64(i) => Ok(*i as f64),
        CValue::U64(u) => Ok(*u as f64),
        _ => Err(ThemeTokenError::PackageInvalid {
            path: path.to_string(),
            detail: format!("expected finite number for {ctx}"),
        }),
    }
}

fn build_token_package(
    version: Option<String>,
    dtcg_tokens: &BTreeMap<String, dtcg::Token>,
    deprecations: &BTreeMap<String, fid_design_pkg::Deprecation>,
    companions: &CompanionJsonSet,
    diagnostics: &mut Vec<ThemeDiagnostic>,
) -> Result<TokenPackage, ThemeTokenError> {
    let brand_tier = parse_brand_tier(&companions.brand_tier)?;
    let parsed_status = parse_status(&companions.status, companions.tolerance_under_over)?;
    let elev_roles = companions.elevation_raw.as_ref().map(extract_elevation_roles).unwrap_or_default();

    let mut parsed_densities = BTreeMap::new();
    for (mode, val) in &companions.densities {
        parsed_densities.insert(*mode, parse_density(val, *mode)?);
    }

    let mut theme_bindings = BTreeMap::new();
    for theme_id in ThemeId::ALL {
        let val = companions.themes.get(&theme_id).ok_or_else(|| ThemeTokenError::PackageInvalid {
            path: format!("themes/{}", theme_id.file_name()),
            detail: "missing theme JSON".to_string(),
        })?;
        theme_bindings.insert(theme_id, parse_theme_bindings(val, theme_id)?);
    }

    // Record raw component aliases (`comp.* -> {target}`) so skin brand overrides re-resolve cleanly.
    let mut component_aliases = BTreeMap::new();
    for (name, tok) in dtcg_tokens {
        if name.starts_with("comp.") {
            if let Some(target) = tok.alias() {
                component_aliases.insert(name.clone(), target.to_string());
            }
        }
    }

    let declared_sem_colors: BTreeSet<&str> = dtcg_tokens
        .keys()
        .map(String::as_str)
        .filter(|k| k.starts_with("sem.") && !k.starts_with("sem.space."))
        .collect();
    let declared_sem_spaces: BTreeSet<&str> =
        dtcg_tokens.keys().map(String::as_str).filter(|k| k.starts_with("sem.space.")).collect();

    for b in &brand_tier {
        if b != BRAND_TIER_DISPLAY_FONT_TOKEN && !declared_sem_colors.contains(b.as_str()) {
            return Err(ThemeTokenError::PackageInvalid {
                path: "brand-tier.json".to_string(),
                detail: format!("brand-tier token {b:?} is not defined in this token package"),
            });
        }
    }

    let mut resolved_themes = BTreeMap::new();

    for (&density_mode, density) in &parsed_densities {
        for theme_id in ThemeId::ALL {
            let theme_label = theme_id.setting_str();
            // Strip ALL `sem.*` defaults from DTCG files so missing theme/density bindings fail closed.
            let mut value_table: BTreeMap<String, CValue> = dtcg_tokens
                .iter()
                .filter(|(k, _)| !k.starts_with("sem."))
                .map(|(k, t)| (k.clone(), t.value.clone()))
                .collect();

            // Overlay active theme semantic color bindings (requiring every declared semantic color).
            let bindings = theme_bindings.get(&theme_id).ok_or_else(|| ThemeTokenError::PackageInvalid {
                path: format!("themes/{}", theme_id.file_name()),
                detail: "missing parsed theme bindings".to_string(),
            })?;
            for declared in &declared_sem_colors {
                if !bindings.contains_key(*declared) {
                    return Err(ThemeTokenError::UnresolvedAlias {
                        theme: theme_label.to_string(),
                        token: (*declared).to_string(),
                        alias: format!("missing semantic color binding {declared} in themes/{}", theme_id.file_name()),
                    });
                }
            }
            for (sem_key, raw_ref) in bindings {
                value_table.insert(sem_key.clone(), CValue::Str(raw_ref.clone()));
            }

            // Overlay active density semantic spacing bindings (requiring every declared semantic space).
            for declared in &declared_sem_spaces {
                if !density.bindings.contains_key(*declared) {
                    return Err(ThemeTokenError::PackageInvalid {
                        path: format!("density/{}.json", density_mode.as_str()),
                        detail: format!("density file missing semantic spacing binding {declared}"),
                    });
                }
            }
            for (space_key, raw_ref) in &density.bindings {
                value_table.insert(space_key.clone(), CValue::Str(raw_ref.clone()));
            }

            // 1. Resolve all `sem.*` color tokens first, then `comp.*` consumers.
            let mut color_map = BTreeMap::new();
            let mut all_bindings = BTreeMap::new();
            let sem_color_names: BTreeSet<String> =
                value_table.keys().filter(|k| k.starts_with("sem.") && !k.starts_with("sem.space.")).cloned().collect();
            let comp_color_names: BTreeSet<String> =
                value_table.keys().filter(|k| k.starts_with("comp.")).cloned().collect();

            for tok_name in sem_color_names.iter().chain(comp_color_names.iter()) {
                if let Some(raw_val) = value_table.get(tok_name) {
                    let resolved_val =
                        resolve_cvalue_alias(theme_label, tok_name, raw_val, &value_table, deprecations, diagnostics)?;
                    let hex_str = as_str(resolved_val, theme_label, tok_name)?;
                    let rgba = Rgba::parse_hex(hex_str).map_err(|e| ThemeTokenError::PackageInvalid {
                        path: theme_label.to_string(),
                        detail: format!("invalid resolved color for {tok_name}: {e}"),
                    })?;
                    color_map.insert(tok_name.clone(), rgba);
                    if tok_name.starts_with("sem.") {
                        all_bindings.insert(tok_name.clone(), rgba.to_rgb8());
                    }
                }
            }

            // Verify all 29 required semantic color tokens exist.
            for req in REQUIRED_SEMANTIC_COLORS {
                if !color_map.contains_key(req) {
                    return Err(ThemeTokenError::UnresolvedAlias {
                        theme: theme_label.to_string(),
                        token: req.to_string(),
                        alias: format!("missing required semantic color binding {req}"),
                    });
                }
            }

            // Verify semantic status colors match `tokens/status.json` for this theme.
            for slot in StatusPaletteSlot::ALL {
                if slot.status_json_key().is_some() {
                    let tok_name = slot.token_name();
                    let expected = parsed_status.snapshot.get(theme_id, slot);
                    let actual = color_map.get(tok_name).map(|c| c.to_rgb8());
                    if expected != actual {
                        return Err(ThemeTokenError::PackageInvalid {
                            path: format!("themes/{}", theme_id.file_name()),
                            detail: format!(
                                "{tok_name} disagrees with tokens/status.json for theme {}",
                                theme_id.as_str()
                            ),
                        });
                    }
                }
            }

            // 2. Resolve spacing tokens (`prim.space.*` and `sem.space.*`).
            let mut space_map = BTreeMap::new();
            let space_names: BTreeSet<String> = value_table
                .keys()
                .filter(|k| k.starts_with("prim.space.") || k.starts_with("sem.space."))
                .cloned()
                .collect();
            for tok_name in &space_names {
                if let Some(raw_val) = value_table.get(tok_name) {
                    let resolved_val =
                        resolve_cvalue_alias(theme_label, tok_name, raw_val, &value_table, deprecations, diagnostics)?;
                    let dim_str = as_str(resolved_val, theme_label, tok_name)?;
                    let px = parse_dimension_px(dim_str, theme_label, tok_name, DimensionBounds::NonNegative)?;
                    space_map.insert(tok_name.clone(), px);
                }
            }
            for req_space in REQUIRED_SEMANTIC_SPACE {
                if !space_map.contains_key(req_space) {
                    return Err(ThemeTokenError::PackageInvalid {
                        path: theme_label.to_string(),
                        detail: format!("missing required spacing token {req_space}"),
                    });
                }
            }

            // 3. Resolve size tokens (`size.*` + active density/theme `size.target.min`).
            let mut size_map = BTreeMap::new();
            for (tok_name, raw_val) in &value_table {
                if tok_name.starts_with("size.") {
                    let resolved_val =
                        resolve_cvalue_alias(theme_label, tok_name, raw_val, &value_table, deprecations, diagnostics)?;
                    let dim_str = as_str(resolved_val, theme_label, tok_name)?;
                    let px = parse_dimension_px(dim_str, theme_label, tok_name, DimensionBounds::Positive)?;
                    size_map.insert(tok_name.clone(), px);
                }
            }
            let target_min_px =
                density.target_min.get(&theme_id).copied().ok_or_else(|| ThemeTokenError::PackageInvalid {
                    path: format!("density/{}.json", density_mode.as_str()),
                    detail: format!("missing target_min for theme {}", theme_id.as_str()),
                })?;
            size_map.insert("size.target.min".to_string(), target_min_px);

            // 4. Resolve typography tokens (`type.<role>.<theme>` -> `type.<role>`).
            let suffix = format!(".{}", theme_id.as_str());
            let mut type_scale = BTreeMap::new();
            for (tok_name, raw_val) in &value_table {
                if let Some(role_name) = tok_name.strip_suffix(&suffix).filter(|r| r.starts_with("type.")) {
                    let resolved_val =
                        resolve_cvalue_alias(theme_label, tok_name, raw_val, &value_table, deprecations, diagnostics)?;
                    let tobj = as_obj(resolved_val, tok_name)?;
                    let font_family = as_str(
                        tobj.get("fontFamily").ok_or_else(|| ThemeTokenError::PackageInvalid {
                            path: tok_name.clone(),
                            detail: "typography token missing `fontFamily`".to_string(),
                        })?,
                        tok_name,
                        "fontFamily",
                    )?
                    .to_string();
                    let font_size_str = as_str(
                        tobj.get("fontSize").ok_or_else(|| ThemeTokenError::PackageInvalid {
                            path: tok_name.clone(),
                            detail: "typography token missing `fontSize`".to_string(),
                        })?,
                        tok_name,
                        "fontSize",
                    )?;
                    let font_size_px =
                        parse_dimension_px(font_size_str, tok_name, "fontSize", DimensionBounds::Positive)?;
                    let fw_f64 = parse_f64_num(
                        tobj.get("fontWeight").ok_or_else(|| ThemeTokenError::PackageInvalid {
                            path: tok_name.clone(),
                            detail: "typography token missing `fontWeight`".to_string(),
                        })?,
                        tok_name,
                        "fontWeight",
                    )?;
                    if !(1.0..=1000.0).contains(&fw_f64) {
                        return Err(ThemeTokenError::PackageInvalid {
                            path: tok_name.clone(),
                            detail: format!("fontWeight {fw_f64} out of 1..=1000"),
                        });
                    }
                    let font_weight = fw_f64.round() as u16;
                    let lh_f64 = parse_f64_num(
                        tobj.get("lineHeight").ok_or_else(|| ThemeTokenError::PackageInvalid {
                            path: tok_name.clone(),
                            detail: "typography token missing `lineHeight`".to_string(),
                        })?,
                        tok_name,
                        "lineHeight",
                    )?;
                    if lh_f64 <= 0.0 || lh_f64 > 10.0 {
                        return Err(ThemeTokenError::PackageInvalid {
                            path: tok_name.clone(),
                            detail: format!("lineHeight {lh_f64} out of (0, 10]"),
                        });
                    }
                    let mut font_feature_settings = Vec::new();
                    if let Some(ffs) = tobj.get("fontFeatureSettings") {
                        let CValue::Arr(arr) = ffs else {
                            return Err(ThemeTokenError::PackageInvalid {
                                path: tok_name.clone(),
                                detail: "fontFeatureSettings must be an array of strings".to_string(),
                            });
                        };
                        for item in arr {
                            font_feature_settings.push(as_str(item, tok_name, "fontFeatureSettings[]")?.to_string());
                        }
                    }
                    type_scale.insert(
                        role_name.to_string(),
                        TypeToken {
                            font_family,
                            font_size_px,
                            font_weight,
                            line_height: lh_f64 as f32,
                            font_feature_settings,
                        },
                    );
                }
            }
            if !type_scale.contains_key("type.body") {
                return Err(ThemeTokenError::PackageInvalid {
                    path: theme_label.to_string(),
                    detail: format!("missing required typography role type.body.{}", theme_id.as_str()),
                });
            }
            if brand_tier.contains(BRAND_TIER_DISPLAY_FONT_TOKEN)
                && !type_scale.contains_key(BRAND_TIER_DISPLAY_FONT_TOKEN)
            {
                return Err(ThemeTokenError::PackageInvalid {
                    path: "brand-tier.json".to_string(),
                    detail: format!(
                        "brand-tier token {BRAND_TIER_DISPLAY_FONT_TOKEN:?} is not defined for theme {}",
                        theme_id.as_str()
                    ),
                });
            }

            // 5. Resolve motion groups (`motion.<group>.<name>.{duration,easing,reduced-duration}`).
            let mut motion_groups = BTreeSet::new();
            for tok_name in value_table.keys() {
                if let Some(group) = tok_name.strip_suffix(".duration").filter(|g| g.starts_with("motion.")) {
                    motion_groups.insert(group.to_string());
                }
            }
            let mut motion_map = BTreeMap::new();
            for group in motion_groups {
                let dur_key = format!("{group}.duration");
                let red_key = format!("{group}.reduced-duration");
                let ease_key = format!("{group}.easing");

                let dur_raw = value_table.get(&dur_key).ok_or_else(|| ThemeTokenError::PackageInvalid {
                    path: dur_key.clone(),
                    detail: "missing motion duration".to_string(),
                })?;
                let dur_res =
                    resolve_cvalue_alias(theme_label, &dur_key, dur_raw, &value_table, deprecations, diagnostics)?;
                let duration_ms = parse_duration_ms(as_str(dur_res, &dur_key, "duration")?, &dur_key, "duration")?;

                let red_raw = value_table.get(&red_key).ok_or_else(|| ThemeTokenError::PackageInvalid {
                    path: red_key.clone(),
                    detail: "missing motion reduced-duration".to_string(),
                })?;
                let red_res =
                    resolve_cvalue_alias(theme_label, &red_key, red_raw, &value_table, deprecations, diagnostics)?;
                let reduced_duration_ms =
                    parse_duration_ms(as_str(red_res, &red_key, "reduced-duration")?, &red_key, "reduced-duration")?;

                let ease_raw = value_table.get(&ease_key).ok_or_else(|| ThemeTokenError::PackageInvalid {
                    path: ease_key.clone(),
                    detail: "missing motion easing".to_string(),
                })?;
                let ease_res =
                    resolve_cvalue_alias(theme_label, &ease_key, ease_raw, &value_table, deprecations, diagnostics)?;
                let CValue::Arr(ease_arr) = ease_res else {
                    return Err(ThemeTokenError::PackageInvalid {
                        path: ease_key,
                        detail: "motion easing must be a 4-element array".to_string(),
                    });
                };
                if ease_arr.len() != 4 {
                    return Err(ThemeTokenError::PackageInvalid {
                        path: ease_key,
                        detail: "motion easing must have exactly 4 cubicBezier control numbers".to_string(),
                    });
                }
                let easing = [
                    parse_f64_num(&ease_arr[0], &ease_key, "easing[0]")?,
                    parse_f64_num(&ease_arr[1], &ease_key, "easing[1]")?,
                    parse_f64_num(&ease_arr[2], &ease_key, "easing[2]")?,
                    parse_f64_num(&ease_arr[3], &ease_key, "easing[3]")?,
                ];
                motion_map.insert(group, MotionToken { duration_ms, reduced_duration_ms, easing });
            }

            // 6. Resolve elevation levels (`elev.<n>`).
            let mut elevation_map = BTreeMap::new();
            for (tok_name, raw_val) in &value_table {
                if tok_name.starts_with("elev.") {
                    let resolved_val =
                        resolve_cvalue_alias(theme_label, tok_name, raw_val, &value_table, deprecations, diagnostics)?;
                    let eobj = as_obj(resolved_val, tok_name)?;
                    let resolve_dim_field = |field: &str,
                                             bounds: DimensionBounds,
                                             diags: &mut Vec<ThemeDiagnostic>|
                     -> Result<f32, ThemeTokenError> {
                        let fv = eobj.get(field).ok_or_else(|| ThemeTokenError::PackageInvalid {
                            path: tok_name.clone(),
                            detail: format!("elevation token missing `{field}`"),
                        })?;
                        let rv = resolve_cvalue_alias(theme_label, tok_name, fv, &value_table, deprecations, diags)?;
                        parse_dimension_px(as_str(rv, tok_name, field)?, tok_name, field, bounds)
                    };
                    let offset_x_px = resolve_dim_field("offsetX", DimensionBounds::Signed, diagnostics)?;
                    let offset_y_px = resolve_dim_field("offsetY", DimensionBounds::Signed, diagnostics)?;
                    let blur_px = resolve_dim_field("blur", DimensionBounds::NonNegative, diagnostics)?;
                    let spread_px = resolve_dim_field("spread", DimensionBounds::Signed, diagnostics)?;
                    let color_raw = eobj.get("color").ok_or_else(|| ThemeTokenError::PackageInvalid {
                        path: tok_name.clone(),
                        detail: "elevation token missing `color`".to_string(),
                    })?;
                    let color_res = resolve_cvalue_alias(
                        theme_label,
                        tok_name,
                        color_raw,
                        &value_table,
                        deprecations,
                        diagnostics,
                    )?;
                    let color = Rgba::parse_hex(as_str(color_res, tok_name, "color")?).map_err(|e| {
                        ThemeTokenError::PackageInvalid {
                            path: tok_name.clone(),
                            detail: format!("invalid elevation shadow color: {e}"),
                        }
                    })?;
                    let (surface_role, border_role) = elev_roles.get(tok_name).cloned().unwrap_or((None, None));
                    elevation_map.insert(
                        tok_name.clone(),
                        ElevationToken {
                            offset_x_px,
                            offset_y_px,
                            blur_px,
                            spread_px,
                            color,
                            surface_role,
                            border_role,
                        },
                    );
                }
            }

            let rgb_of = |key: &str| -> Result<Rgb8, ThemeTokenError> {
                color_map.get(key).map(|c| c.to_rgb8()).ok_or_else(|| ThemeTokenError::UnresolvedAlias {
                    theme: theme_label.to_string(),
                    token: key.to_string(),
                    alias: format!("missing {key}"),
                })
            };

            let tokens = ThemeTokens {
                id: theme_id,
                density: density_mode,
                agent_accent: rgb_of("sem.agent.accent")?,
                agent_surface: rgb_of("sem.agent.surface")?,
                agent_text: rgb_of("sem.agent.text")?,
                surface_base: rgb_of("sem.surface.base")?,
                surface_raised: rgb_of("sem.surface.raised")?,
                surface_sunken: rgb_of("sem.surface.sunken")?,
                surface_inverse: rgb_of("sem.surface.inverse")?,
                surface_value_claimed: rgb_of("sem.surface.value.claimed")?,
                text_primary: rgb_of("sem.text.primary")?,
                text_secondary: rgb_of("sem.text.secondary")?,
                text_muted: rgb_of("sem.text.muted")?,
                text_inverse: rgb_of("sem.text.inverse")?,
                text_link: rgb_of("sem.text.link")?,
                text_value_claimed: rgb_of("sem.text.value.claimed")?,
                text_value_measured: rgb_of("sem.text.value.measured")?,
                status_conforms: rgb_of("sem.status.conforms")?,
                status_indeterminate: rgb_of("sem.status.indeterminate")?,
                status_nonconforms: rgb_of("sem.status.nonconforms")?,
                status_not_decidable: rgb_of("sem.status.not-decidable")?,
                status_stale: rgb_of("sem.status.stale")?,
                status_not_evaluated: rgb_of("sem.status.not-evaluated")?,
                brand_accent: rgb_of("sem.brand.accent")?,
                brand_accent_hover: rgb_of("sem.brand.accent-hover")?,
                brand_on_accent: rgb_of("sem.brand.on-accent")?,
                brand_subtle: rgb_of("sem.brand.subtle")?,
                focus_ring: rgb_of("sem.focus.ring")?,
                border_strong: rgb_of("sem.border.strong")?,
                border_subtle: rgb_of("sem.border.subtle")?,
                border_value_claimed: rgb_of("sem.border.value.claimed")?,
                target_min_px,
                all_bindings,
                color: color_map,
                space: space_map,
                size: size_map,
                type_scale,
                motion: motion_map,
                elevation: elevation_map,
            };

            resolved_themes.insert((theme_id, density_mode), tokens);
        }
    }

    Ok(TokenPackage {
        version,
        themes: resolved_themes,
        brand_tier,
        component_aliases,
        status_snapshot: parsed_status.snapshot,
        status_cues: parsed_status.cues,
        status_pairs: parsed_status.pairs,
    })
}

fn apply_validated_skin_to_themes(pkg: &TokenPackage, skin: &Skin, themes: &mut BTreeMap<ThemeId, ThemeTokens>) {
    for (theme_id, tokens) in themes.iter_mut() {
        for (name, val) in &skin.brand {
            apply_single_brand_override(tokens, name.as_str(), val);
        }
        if let Some(theme_overrides) = skin.per_theme_brand.get(theme_id) {
            for (name, val) in theme_overrides {
                apply_single_brand_override(tokens, name.as_str(), val);
            }
        }
        // Re-resolve any `comp.*` aliases that transitively point to overridden brand tokens.
        for (comp_name, target) in &pkg.component_aliases {
            if let Some(resolved) = follow_component_alias(comp_name, target, &pkg.component_aliases, &tokens.color) {
                tokens.color.insert(comp_name.clone(), resolved);
            }
        }
    }
}

fn follow_component_alias(
    origin: &str,
    first_target: &str,
    comp_aliases: &BTreeMap<String, String>,
    colors: &BTreeMap<String, Rgba>,
) -> Option<Rgba> {
    let mut cur = first_target;
    let mut seen = BTreeSet::new();
    seen.insert(origin);
    for _ in 0..=MAX_ALIAS_DEPTH {
        if !seen.insert(cur) {
            return None;
        }
        if let Some(next) = comp_aliases.get(cur) {
            cur = next.as_str();
            continue;
        }
        return colors.get(cur).copied();
    }
    None
}

fn apply_single_brand_override(tokens: &mut ThemeTokens, name: &str, val: &SkinValue) {
    match val {
        SkinValue::Color(rgba) if name.starts_with("sem.brand.") => {
            tokens.color.insert(name.to_string(), *rgba);
            let rgb = rgba.to_rgb8();
            tokens.all_bindings.insert(name.to_string(), rgb);
            match name {
                "sem.brand.accent" => tokens.brand_accent = rgb,
                "sem.brand.accent-hover" => tokens.brand_accent_hover = rgb,
                "sem.brand.on-accent" => tokens.brand_on_accent = rgb,
                "sem.brand.subtle" => tokens.brand_subtle = rgb,
                _ => {}
            }
        }
        SkinValue::FontFamily(family) if name == BRAND_TIER_DISPLAY_FONT_TOKEN => {
            if let Some(entry) = tokens.type_scale.get_mut(BRAND_TIER_DISPLAY_FONT_TOKEN) {
                entry.font_family = family.clone();
            }
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bundled_package_parses_cleanly_with_all_themes_and_densities() -> Result<(), ThemeTokenError> {
        let pkg = TokenPackage::try_bundled()?;
        for theme in ThemeId::ALL {
            let comf = pkg.resolve_theme(theme, DensityMode::Comfortable);
            assert!(comf.is_some(), "missing comfortable theme {}", theme.as_str());
            let comp = pkg.resolve_theme(theme, DensityMode::Compact);
            assert!(comp.is_some(), "missing compact theme {}", theme.as_str());
            if let (Some(cf), Some(cp)) = (comf, comp) {
                assert_eq!(cf.color.len(), 47);
                assert_eq!(cf.type_scale.len(), 10);
                assert_eq!(cf.motion.len(), 4);
                assert_eq!(cf.elevation.len(), 3);
                assert!(cf.target_min_px >= cp.target_min_px);
            }
        }
        assert_eq!(pkg.brand_tier().len(), 4);
        assert_eq!(pkg.status_snapshot().colors.len(), 32);
        Ok(())
    }

    #[test]
    fn theme_setting_parses_exact_five_values_and_resolves_system() -> Result<(), ThemeTokenError> {
        assert_eq!(ThemeSetting::default(), ThemeSetting::System);
        assert_eq!(ThemeSetting::parse("light")?.resolve(ThemeId::Dark), ThemeId::Light);
        assert_eq!(ThemeSetting::parse("dark")?.resolve(ThemeId::Light), ThemeId::Dark);
        assert_eq!(ThemeSetting::parse("high_contrast")?.resolve(ThemeId::Light), ThemeId::Hc);
        assert_eq!(ThemeSetting::parse("shop_floor")?.resolve(ThemeId::Light), ThemeId::Floor);
        assert_eq!(ThemeSetting::parse("system")?.resolve(ThemeId::Dark), ThemeId::Dark);
        assert_eq!(ThemeSetting::parse("system")?.resolve(ThemeId::Hc), ThemeId::Hc);
        for bad in ["hc", "floor", "high-contrast", "shop-floor", "", "auto"] {
            assert!(matches!(ThemeSetting::parse(bad), Err(ThemeTokenError::SettingError(_))));
        }
        Ok(())
    }

    #[test]
    fn density_targets_reject_non_finite_and_out_of_range_values() -> Result<(), ThemeTokenError> {
        let make_val = |raw: &str| -> CValue {
            let mut bindings = BTreeMap::new();
            for key in REQUIRED_SEMANTIC_SPACE {
                bindings.insert(key.to_string(), CValue::Str("{prim.space.2}".to_string()));
            }
            let mut targets = BTreeMap::new();
            targets.insert("light".to_string(), CValue::Str(raw.to_string()));
            targets.insert("dark".to_string(), CValue::Str("32px".to_string()));
            targets.insert("hc".to_string(), CValue::Str("32px".to_string()));
            targets.insert("floor".to_string(), CValue::Str("48px".to_string()));
            let mut root = BTreeMap::new();
            root.insert("format".to_string(), CValue::Str("fid-design-density@1".to_string()));
            root.insert("density".to_string(), CValue::Str("comfortable".to_string()));
            root.insert("bindings".to_string(), CValue::Obj(bindings));
            root.insert("target_min".to_string(), CValue::Obj(targets));
            CValue::Obj(root)
        };

        let ok = parse_density(&make_val("44px"), DensityMode::Comfortable)?;
        assert_eq!(ok.target_min.get(&ThemeId::Light), Some(&44.0));
        let ok_max = parse_density(&make_val("512px"), DensityMode::Comfortable)?;
        assert_eq!(ok_max.target_min.get(&ThemeId::Light), Some(&512.0));

        for bad in ["NaNpx", "infpx", "-infpx", "-5px", "0px", "512.5px", "44", "3.4e38pt"] {
            assert!(
                parse_density(&make_val(bad), DensityMode::Comfortable).is_err(),
                "expected density parse error for {bad:?}"
            );
        }
        Ok(())
    }

    #[test]
    fn parse_dimension_px_checks_post_scale_finiteness_and_sign_bounds() -> Result<(), ThemeTokenError> {
        for bounds in [DimensionBounds::Signed, DimensionBounds::NonNegative, DimensionBounds::Positive] {
            for overflow in ["3.4e38pt", "3.0e38pt", "-3.4e38pt", "NaNpt", "infpt", "-infpt"] {
                assert!(
                    parse_dimension_px(overflow, "test", "dim", bounds).is_err(),
                    "expected post-scale non-finite error for {overflow:?}"
                );
            }
        }
        assert_eq!(parse_dimension_px("12pt", "test", "dim", DimensionBounds::Positive)?, 16.0);
        assert_eq!(parse_dimension_px("-2px", "test", "dim", DimensionBounds::Signed)?, -2.0);
        assert_eq!(parse_dimension_px("0px", "test", "dim", DimensionBounds::Signed)?, 0.0);
        assert_eq!(parse_dimension_px("0px", "test", "dim", DimensionBounds::NonNegative)?, 0.0);
        assert!(parse_dimension_px("-0.5px", "test", "dim", DimensionBounds::NonNegative).is_err());
        assert!(parse_dimension_px("0px", "test", "dim", DimensionBounds::Positive).is_err());
        assert!(parse_dimension_px("-1px", "test", "dim", DimensionBounds::Positive).is_err());
        assert_eq!(parse_dimension_px("1px", "test", "dim", DimensionBounds::Positive)?, 1.0);
        Ok(())
    }

    #[test]
    fn parse_brand_tier_enforces_req_ux_tokens_color_005_bounds_and_allowlist() -> Result<(), ThemeTokenError> {
        let make_doc = |names: &[&str]| -> CValue {
            let mut root = BTreeMap::new();
            root.insert("format".to_string(), CValue::Str("fid-design-brand-tier@1".to_string()));
            root.insert(
                "tokens".to_string(),
                CValue::Arr(names.iter().map(|s| CValue::Str((*s).to_string())).collect()),
            );
            CValue::Obj(root)
        };

        let twelve = [
            "sem.brand.t0",
            "sem.brand.t1",
            "sem.brand.t2",
            "sem.brand.t3",
            "sem.brand.t4",
            "sem.brand.t5",
            "sem.brand.t6",
            "sem.brand.t7",
            "sem.brand.t8",
            "sem.brand.t9",
            "sem.brand.t10",
            "type.family.display",
        ];
        let parsed = parse_brand_tier(&make_doc(&twelve))?;
        assert_eq!(parsed.len(), MAX_BRAND_TIER_TOKENS);

        let thirteen = [
            "sem.brand.t0",
            "sem.brand.t1",
            "sem.brand.t2",
            "sem.brand.t3",
            "sem.brand.t4",
            "sem.brand.t5",
            "sem.brand.t6",
            "sem.brand.t7",
            "sem.brand.t8",
            "sem.brand.t9",
            "sem.brand.t10",
            "sem.brand.t11",
            "sem.brand.t12",
        ];
        assert!(parse_brand_tier(&make_doc(&thirteen)).is_err());
        assert!(parse_brand_tier(&make_doc(&["sem.brand.accent", "sem.brand.accent"])).is_err());

        for non_brand in ["sem.surface.base", "sem.focus.ring", "sem.text.value.claimed", "type.body"] {
            assert!(
                parse_brand_tier(&make_doc(&[non_brand])).is_err(),
                "expected non-brand token {non_brand:?} to be rejected"
            );
        }
        for protected in ["sem.status.nonconforms", "pal.step.cvd", "sem.data.series.0", "under-tolerance"] {
            let err = parse_brand_tier(&make_doc(&[protected]));
            assert!(err.is_err(), "expected protected token {protected:?} to be rejected");
            if let Err(ThemeTokenError::PackageInvalid { detail, .. }) = err {
                assert!(detail.contains("protected"), "expected protected diagnostic for {protected:?}, got {detail}");
            }
        }
        Ok(())
    }

    #[test]
    fn apply_single_brand_override_keeps_typed_fields_and_display_font_synced() -> Result<(), ThemeTokenError> {
        let pkg = TokenPackage::try_bundled()?;
        let Some(base) = pkg.resolve_theme(ThemeId::Light, DensityMode::Comfortable) else {
            return Err(ThemeTokenError::PackageInvalid {
                path: "bundled".to_string(),
                detail: "missing bundled light theme".to_string(),
            });
        };
        let mut tokens = base.clone();
        let body_before = tokens.type_scale.get("type.body").cloned();

        let parse_c = |hex: &str| -> Result<Rgba, ThemeTokenError> {
            Rgba::parse_hex(hex)
                .map_err(|e| ThemeTokenError::PackageInvalid { path: "test".to_string(), detail: e.to_string() })
        };
        let c_accent = parse_c("#112233")?;
        let c_hover = parse_c("#223344")?;
        let c_on = parse_c("#eeffee")?;
        let c_subtle = parse_c("#ddeeff")?;

        apply_single_brand_override(&mut tokens, "sem.brand.accent", &SkinValue::Color(c_accent));
        apply_single_brand_override(&mut tokens, "sem.brand.accent-hover", &SkinValue::Color(c_hover));
        apply_single_brand_override(&mut tokens, "sem.brand.on-accent", &SkinValue::Color(c_on));
        apply_single_brand_override(&mut tokens, "sem.brand.subtle", &SkinValue::Color(c_subtle));

        for (key, expected, field) in [
            ("sem.brand.accent", c_accent, tokens.brand_accent),
            ("sem.brand.accent-hover", c_hover, tokens.brand_accent_hover),
            ("sem.brand.on-accent", c_on, tokens.brand_on_accent),
            ("sem.brand.subtle", c_subtle, tokens.brand_subtle),
        ] {
            assert_eq!(field, expected.to_rgb8());
            assert_eq!(tokens.color.get(key), Some(&expected));
            assert_eq!(tokens.all_bindings.get(key), Some(&expected.to_rgb8()));
        }

        // Defense-in-depth: non-brand tokens are ignored even if passed directly.
        let surface_before = tokens.surface_base;
        let surface_color_before = tokens.color.get("sem.surface.base").copied();
        apply_single_brand_override(&mut tokens, "sem.surface.base", &SkinValue::Color(c_accent));
        assert_eq!(tokens.surface_base, surface_before);
        assert_eq!(tokens.color.get("sem.surface.base").copied(), surface_color_before);

        // Display font family override updates only `type.family.display` and leaves `type.body` intact.
        apply_single_brand_override(
            &mut tokens,
            BRAND_TIER_DISPLAY_FONT_TOKEN,
            &SkinValue::FontFamily("Acme Display".to_string()),
        );
        assert_eq!(
            tokens.type_scale.get(BRAND_TIER_DISPLAY_FONT_TOKEN).map(|t| t.font_family.as_str()),
            Some("Acme Display")
        );
        assert_eq!(tokens.type_scale.get("type.body"), body_before.as_ref());

        // Non-display type override is ignored.
        apply_single_brand_override(&mut tokens, "type.body", &SkinValue::FontFamily("Bad Body".to_string()));
        assert_eq!(tokens.type_scale.get("type.body"), body_before.as_ref());
        Ok(())
    }

    #[test]
    fn raw_skin_rejects_empty_or_invalid_status_skin_and_normalizes_bare_parent() -> Result<(), ThemeTokenError> {
        let invalid_docs: [&[u8]; 5] = [
            br#"{"format":"status-skin@1"}"#,
            br#"{"format":"status-skin@1","themes":{}}"#,
            br#"{"format":"status-skin@1","themes":{"light":{}}}"#,
            br#"{"format":"status-skin@1","themes":"bad"}"#,
            br##"{"format":"status-skin@1","themes":{"light":{"sem.brand.accent":"#6a1b9a"}}}"##,
        ];
        for doc in invalid_docs {
            assert!(
                matches!(
                    RawSkin::parse_json(doc, None, "bad-status-skin"),
                    Err(ThemeTokenError::PackageInvalid { .. })
                ),
                "expected PackageInvalid for status-skin@1 payload"
            );
        }

        assert_eq!(skin_file_base_dir(Path::new("skin.json")), Path::new("."));
        assert_eq!(skin_file_base_dir(Path::new("./skin.json")), Path::new("."));
        assert_eq!(skin_file_base_dir(Path::new("dir/skin.json")), Path::new("dir"));
        assert_eq!(skin_file_base_dir(Path::new("/abs/skin.json")), Path::new("/abs"));

        // Passing an empty base_dir directly resolves relative to "." without ENOENT.
        let resolved = resolve_contained_asset_path(Path::new(""), "Cargo.toml", "mark")?;
        assert!(resolved.ends_with("Cargo.toml"));
        Ok(())
    }
}
