//! Shipped design-token loader (`design/tokens/*`) via `fid-canon`.
//!
//! Zero hardcoded theme hexes: every color, target-size minimum, status palette color, and
//! non-color cue (`P-NOCOLOR`) is loaded directly from `design/tokens/primitive/color.tokens.json`,
//! `design/tokens/themes/{light,dark,hc,floor}.json`, `design/tokens/status.json`, and
//! `design/tokens/density/comfortable.json`.

use crate::error::GpuiSpikeError;
use fid_canon::CValue;
use gpui::{Hsla, Rgba};
use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

const MAX_TOKEN_BYTES: usize = 4 * 1024 * 1024;
const MAX_TOKEN_DEPTH: usize = 32;

/// Minimum hit target enforced by `fid-northstar audit-ui` on desktop themes (`light`/`dark`/`hc`).
pub const DESKTOP_MIN_TARGET_PX: f32 = 24.0;
/// Minimum hit target enforced by `fid-northstar audit-ui` on shop-floor kiosk theme (`floor`).
pub const FLOOR_MIN_TARGET_PX: f32 = 44.0;

/// The four Metrology Maven themes (`UX.TOKENS.COLOR`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum ThemeId {
    Light,
    Dark,
    Hc,
    Floor,
}

impl ThemeId {
    /// All four themes in canonical order.
    pub const ALL: [Self; 4] = [Self::Light, Self::Dark, Self::Hc, Self::Floor];

    /// Canonical theme string accepted by `fid-northstar audit-ui` and `design/tokens/themes/`.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Light => "light",
            Self::Dark => "dark",
            Self::Hc => "hc",
            Self::Floor => "floor",
        }
    }

    /// Theme JSON filename under `design/tokens/themes/`.
    pub fn file_name(self) -> &'static str {
        match self {
            Self::Light => "light.json",
            Self::Dark => "dark.json",
            Self::Hc => "hc.json",
            Self::Floor => "floor.json",
        }
    }

    /// Whether this theme requires shop-floor kiosk hit targets (`>= 44 px`).
    pub fn is_kiosk(self) -> bool {
        matches!(self, Self::Floor)
    }
}

/// Opaque sRGB 8-bit color resolved from `design/tokens/`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rgb8 {
    pub r: u8,
    pub g: u8,
    pub b: u8,
}

impl Rgb8 {
    /// Parses a strictly opaque 7-byte `#rrggbb` hex string.
    pub fn parse_hex(s: &str) -> Result<Self, GpuiSpikeError> {
        let bytes = s.as_bytes();
        if bytes.len() != 7 || bytes[0] != b'#' {
            return Err(GpuiSpikeError::Fixture(format!("expected opaque #rrggbb hex, got {s:?}")));
        }
        let r = parse_hex_byte(bytes[1], bytes[2])?;
        let g = parse_hex_byte(bytes[3], bytes[4])?;
        let b = parse_hex_byte(bytes[5], bytes[6])?;
        Ok(Self { r, g, b })
    }

    /// Canonical lowercase `#rrggbb` hex representation.
    pub fn to_hex(self) -> String {
        format!("#{:02x}{:02x}{:02x}", self.r, self.g, self.b)
    }

    /// Converts to GPUI `Rgba` with alpha `1.0`.
    pub fn to_gpui_rgba(self) -> Rgba {
        Rgba { r: f32::from(self.r) / 255.0, g: f32::from(self.g) / 255.0, b: f32::from(self.b) / 255.0, a: 1.0 }
    }

    /// Converts to GPUI `Hsla` with alpha `1.0`.
    pub fn to_gpui_hsla(self) -> Hsla {
        Hsla::from(self.to_gpui_rgba())
    }

    /// Raw `[r, g, b]` array.
    pub fn to_array(self) -> [u8; 3] {
        [self.r, self.g, self.b]
    }
}

fn parse_hex_nibble(b: u8) -> Result<u8, GpuiSpikeError> {
    match b {
        b'0'..=b'9' => Ok(b - b'0'),
        b'a'..=b'f' => Ok(b - b'a' + 10),
        b'A'..=b'F' => Ok(b - b'A' + 10),
        _ => Err(GpuiSpikeError::Fixture(format!("invalid hex digit byte 0x{b:02x}"))),
    }
}

fn parse_hex_byte(hi: u8, lo: u8) -> Result<u8, GpuiSpikeError> {
    Ok((parse_hex_nibble(hi)? << 4) | parse_hex_nibble(lo)?)
}

/// Non-color cue loaded from `design/tokens/status.json` (`P-NOCOLOR`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StatusCue {
    pub key: String,
    pub glyph: String,
    pub text: String,
}

/// Machado CVD status-pair entry for `fid-northstar audit-ui`.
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

/// Resolved semantic color palette and ergonomics tokens for one theme.
#[derive(Debug, Clone, PartialEq)]
pub struct ThemeTokens {
    pub id: ThemeId,
    pub surface_base: Rgb8,
    pub surface_raised: Rgb8,
    pub surface_sunken: Rgb8,
    pub surface_inverse: Rgb8,
    pub text_primary: Rgb8,
    pub text_secondary: Rgb8,
    pub text_muted: Rgb8,
    pub text_inverse: Rgb8,
    pub text_value_measured: Rgb8,
    pub status_conforms: Rgb8,
    pub status_nonconforms: Rgb8,
    pub status_stale: Rgb8,
    pub status_not_evaluated: Rgb8,
    pub brand_accent: Rgb8,
    pub brand_on_accent: Rgb8,
    pub brand_subtle: Rgb8,
    pub focus_ring: Rgb8,
    pub border_strong: Rgb8,
    pub border_subtle: Rgb8,
    pub target_min_px: f32,
    pub all_bindings: BTreeMap<String, Rgb8>,
}

impl ThemeTokens {
    /// Effective minimum interactive hit target at `scale_pct` (75..=200), honoring both
    /// `density/comfortable.json` and `fid-northstar audit-ui`'s kiosk 44 px / desktop 24 px floors.
    pub fn effective_target_min_px(&self, scale_pct: u16) -> f32 {
        let scale = f32::from(scale_pct) / 100.0;
        let scaled = (self.target_min_px * scale).round();
        let floor = if self.id.is_kiosk() { FLOOR_MIN_TARGET_PX } else { DESKTOP_MIN_TARGET_PX };
        scaled.max(floor)
    }

    /// Minimum WCAG contrast ratio required by `fid-northstar audit-ui` for text probes on this theme.
    pub fn text_min_wcag(&self) -> f64 {
        match self.id {
            ThemeId::Hc => 7.0,
            ThemeId::Light | ThemeId::Dark | ThemeId::Floor => 4.5,
        }
    }

    /// Target APCA `|Lc|` threshold verified against shipped tokens (`>= 75.0 Lc` Moonshot across all 4 themes).
    pub fn text_min_apca_lc(&self) -> f64 {
        75.0
    }

    /// APCA `|Lc|` floor for status-label probes, drawn in a `sem.status.*` colour next to the
    /// state's glyph (D-061). High contrast keeps 75. The same rule as `fid-shell`'s theme map.
    pub fn status_min_apca_lc(&self) -> f64 {
        match self.id {
            ThemeId::Hc => 75.0,
            ThemeId::Light | ThemeId::Dark | ThemeId::Floor => 60.0,
        }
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
    /// Loads and resolves all tokens from `<repo_root>/design/tokens`.
    pub fn load_from_dir(tokens_dir: &Path) -> Result<Self, GpuiSpikeError> {
        let primitives = load_primitive_colors(&tokens_dir.join("primitive/color.tokens.json"))?;
        let target_mins = load_density_targets(&tokens_dir.join("density/comfortable.json"))?;
        let (status_cues, status_pairs) = load_status_tokens(&tokens_dir.join("status.json"))?;

        let mut themes = BTreeMap::new();
        for theme_id in ThemeId::ALL {
            let path = tokens_dir.join("themes").join(theme_id.file_name());
            let target_min_px = target_mins.get(theme_id.as_str()).copied().ok_or_else(|| {
                GpuiSpikeError::Fixture(format!("missing density target_min for theme {}", theme_id.as_str()))
            })?;
            let resolved = load_theme_file(&path, theme_id, &primitives, target_min_px)?;
            themes.insert(theme_id, resolved);
        }

        Ok(Self { themes, status_cues, status_pairs })
    }

    /// Retrieves resolved tokens for `theme`.
    pub fn theme(&self, theme: ThemeId) -> Result<&ThemeTokens, GpuiSpikeError> {
        self.themes.get(&theme).ok_or_else(|| GpuiSpikeError::Fixture(format!("theme {} not loaded", theme.as_str())))
    }
}

fn parse_json_file(path: &Path) -> Result<CValue, GpuiSpikeError> {
    let bytes = fs::read(path).map_err(|e| GpuiSpikeError::Io(format!("failed reading {}: {e}", path.display())))?;
    fid_canon::parse_with_limits(&bytes, MAX_TOKEN_BYTES, MAX_TOKEN_DEPTH)
        .map_err(|e| GpuiSpikeError::Fixture(format!("failed parsing {}: {e}", path.display())))
}

fn as_obj<'a>(val: &'a CValue, ctx: &str) -> Result<&'a BTreeMap<String, CValue>, GpuiSpikeError> {
    match val {
        CValue::Obj(map) => Ok(map),
        _ => Err(GpuiSpikeError::Fixture(format!("expected JSON object for {ctx}"))),
    }
}

fn as_str<'a>(val: &'a CValue, ctx: &str) -> Result<&'a str, GpuiSpikeError> {
    match val {
        CValue::Str(s) => Ok(s.as_str()),
        _ => Err(GpuiSpikeError::Fixture(format!("expected JSON string for {ctx}"))),
    }
}

fn load_primitive_colors(path: &Path) -> Result<BTreeMap<String, Rgb8>, GpuiSpikeError> {
    let root = parse_json_file(path)?;
    let mut out = BTreeMap::new();
    collect_dtcg_colors(&root, "", &mut out)?;
    if out.is_empty() {
        return Err(GpuiSpikeError::Fixture(format!("no primitive colors found in {}", path.display())));
    }
    Ok(out)
}

fn collect_dtcg_colors(val: &CValue, prefix: &str, out: &mut BTreeMap<String, Rgb8>) -> Result<(), GpuiSpikeError> {
    let CValue::Obj(map) = val else {
        return Ok(());
    };
    if let Some(raw) = map.get("$value") {
        let hex = as_str(raw, prefix)?;
        out.insert(prefix.to_string(), Rgb8::parse_hex(hex)?);
        return Ok(());
    }
    for (k, v) in map {
        if k.starts_with('$') {
            continue;
        }
        let next = if prefix.is_empty() { k.clone() } else { format!("{prefix}.{k}") };
        collect_dtcg_colors(v, &next, out)?;
    }
    Ok(())
}

fn load_density_targets(path: &Path) -> Result<BTreeMap<String, f32>, GpuiSpikeError> {
    let root = parse_json_file(path)?;
    let obj = as_obj(&root, "density root")?;
    let targets =
        obj.get("target_min").ok_or_else(|| GpuiSpikeError::Fixture("density file missing target_min".into()))?;
    let tmap = as_obj(targets, "density target_min")?;
    let mut out = BTreeMap::new();
    for (k, v) in tmap {
        let raw = as_str(v, k)?;
        let stripped = raw
            .strip_suffix("px")
            .ok_or_else(|| GpuiSpikeError::Fixture(format!("expected '<n>px' for target_min.{k}, got {raw:?}")))?;
        let px_val: f32 = stripped
            .parse()
            .map_err(|_| GpuiSpikeError::Fixture(format!("invalid numeric target_min.{k}: {raw:?}")))?;
        out.insert(k.clone(), px_val);
    }
    Ok(out)
}

fn load_status_tokens(path: &Path) -> Result<(BTreeMap<String, StatusCue>, Vec<StatusCvdPairSpec>), GpuiSpikeError> {
    let root = parse_json_file(path)?;
    let obj = as_obj(&root, "status.json")?;

    let cues_obj = as_obj(
        obj.get("cues").ok_or_else(|| GpuiSpikeError::Fixture("status.json missing cues".into()))?,
        "status.json cues",
    )?;
    let mut cues = BTreeMap::new();
    for (key, val) in cues_obj {
        let cobj = as_obj(val, key)?;
        let glyph = as_str(
            cobj.get("glyph").ok_or_else(|| GpuiSpikeError::Fixture(format!("cue {key} missing glyph")))?,
            "glyph",
        )?
        .to_string();
        let text = as_str(
            cobj.get("text").ok_or_else(|| GpuiSpikeError::Fixture(format!("cue {key} missing text")))?,
            "text",
        )?
        .to_string();
        cues.insert(key.clone(), StatusCue { key: key.clone(), glyph, text });
    }

    let themes_obj = as_obj(
        obj.get("themes").ok_or_else(|| GpuiSpikeError::Fixture("status.json missing themes".into()))?,
        "status.json themes",
    )?;

    let conforms_cue =
        cues.get("conforms").ok_or_else(|| GpuiSpikeError::Fixture("status.json missing conforms cue".into()))?;
    let nonconforms_cue =
        cues.get("nonconforms").ok_or_else(|| GpuiSpikeError::Fixture("status.json missing nonconforms cue".into()))?;
    let stale_cue = cues.get("stale").ok_or_else(|| GpuiSpikeError::Fixture("status.json missing stale cue".into()))?;

    let mut pairs = Vec::new();
    for theme_id in ThemeId::ALL {
        let tname = theme_id.as_str();
        let tmap = as_obj(
            themes_obj
                .get(tname)
                .ok_or_else(|| GpuiSpikeError::Fixture(format!("status.json missing theme {tname}")))?,
            tname,
        )?;
        let conforms_hex = Rgb8::parse_hex(as_str(
            tmap.get("conforms").ok_or_else(|| GpuiSpikeError::Fixture(format!("{tname} missing conforms")))?,
            "conforms",
        )?)?
        .to_hex();
        let nonconforms_hex = Rgb8::parse_hex(as_str(
            tmap.get("nonconforms").ok_or_else(|| GpuiSpikeError::Fixture(format!("{tname} missing nonconforms")))?,
            "nonconforms",
        )?)?
        .to_hex();
        let stale_hex = Rgb8::parse_hex(as_str(
            tmap.get("stale").ok_or_else(|| GpuiSpikeError::Fixture(format!("{tname} missing stale")))?,
            "stale",
        )?)?
        .to_hex();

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

    Ok((cues, pairs))
}

fn load_theme_file(
    path: &Path,
    theme_id: ThemeId,
    primitives: &BTreeMap<String, Rgb8>,
    target_min_px: f32,
) -> Result<ThemeTokens, GpuiSpikeError> {
    let root = parse_json_file(path)?;
    let obj = as_obj(&root, "theme root")?;
    let bindings_obj = as_obj(
        obj.get("bindings").ok_or_else(|| GpuiSpikeError::Fixture(format!("{} missing bindings", path.display())))?,
        "bindings",
    )?;

    let mut all_bindings = BTreeMap::new();
    for (sem_key, raw_ref) in bindings_obj {
        let alias = as_str(raw_ref, sem_key)?;
        let resolved = if let Some(inner) = alias.strip_prefix('{').and_then(|s| s.strip_suffix('}')) {
            primitives.get(inner).copied().ok_or_else(|| {
                GpuiSpikeError::Fixture(format!(
                    "unresolved primitive reference {alias} for {sem_key} in {}",
                    path.display()
                ))
            })?
        } else {
            Rgb8::parse_hex(alias)?
        };
        all_bindings.insert(sem_key.clone(), resolved);
    }

    let get = |k: &str| -> Result<Rgb8, GpuiSpikeError> {
        all_bindings
            .get(k)
            .copied()
            .ok_or_else(|| GpuiSpikeError::Fixture(format!("missing token {k} in {}", path.display())))
    };

    Ok(ThemeTokens {
        id: theme_id,
        surface_base: get("sem.surface.base")?,
        surface_raised: get("sem.surface.raised")?,
        surface_sunken: get("sem.surface.sunken")?,
        surface_inverse: get("sem.surface.inverse")?,
        text_primary: get("sem.text.primary")?,
        text_secondary: get("sem.text.secondary")?,
        text_muted: get("sem.text.muted")?,
        text_inverse: get("sem.text.inverse")?,
        text_value_measured: get("sem.text.value.measured")?,
        status_conforms: get("sem.status.conforms")?,
        status_nonconforms: get("sem.status.nonconforms")?,
        status_stale: get("sem.status.stale")?,
        status_not_evaluated: get("sem.status.not-evaluated")?,
        brand_accent: get("sem.brand.accent")?,
        brand_on_accent: get("sem.brand.on-accent")?,
        brand_subtle: get("sem.brand.subtle")?,
        focus_ring: get("sem.focus.ring")?,
        border_strong: get("sem.border.strong")?,
        border_subtle: get("sem.border.subtle")?,
        target_min_px,
        all_bindings,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rgb8_parse_hex_rejects_alpha_and_malformed() -> Result<(), GpuiSpikeError> {
        let c = Rgb8::parse_hex("#1c1d1f")?;
        assert_eq!(c.to_hex(), "#1c1d1f");
        for bad in ["#1c1d1fff", "1c1d1f", "#fff", "#gggggg", ""] {
            assert!(Rgb8::parse_hex(bad).is_err(), "expected error for {bad:?}");
        }
        Ok(())
    }

    #[test]
    fn floor_theme_enforces_44px_even_at_75_percent() -> Result<(), GpuiSpikeError> {
        let repo_root = Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .and_then(Path::parent)
            .ok_or_else(|| GpuiSpikeError::Io("repo root".into()))?;
        let bundle = TokenBundle::load_from_dir(&repo_root.join("design/tokens"))?;
        assert_eq!(bundle.status_pairs.len(), 8);
        assert!(bundle.theme(ThemeId::Floor)?.effective_target_min_px(75) >= 44.0);
        assert!(bundle.theme(ThemeId::Light)?.effective_target_min_px(75) >= 24.0);
        assert_eq!(bundle.theme(ThemeId::Hc)?.all_bindings.len(), 29);
        Ok(())
    }
}
