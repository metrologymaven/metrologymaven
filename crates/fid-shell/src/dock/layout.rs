//! Role layouts, deterministic screen-configuration fingerprinting, work-area adaptation and
//! floating-window re-docking, built-in role layouts (`Inspector`, `Programmer`, `Reviewer`),
//! canonical `layouts.json` (`fid.layouts` v1) export, and [`LayoutRuntime`] over [`ShellBus`]
//! (`spec/viz/shell/dock/layout/NODE.md`, `REQ-001`..`REQ-007`, `AC-1`..`AC-6`).
//!
//! Pure toolkit-neutral safe Rust (`MSRV 1.89`, `wasm32`-clean, `[surfaces]`-clean): never links
//! `[core]` crates (`fid-bus`, `fid-store`, `fid-journal`, `fid-registry`).

use crate::bus::ShellBus;
use crate::dock::host::{
    plan_dock_snapshot_for_panels, DockHost, DockTree, FloatingWindow, SnapshotPanelTarget, SplitAxis, WindowId,
    WindowRect, DEMO_PANEL_RESULTS, DEMO_PANEL_TREE, DEMO_PANEL_VIEWPORT, MAX_DOCK_DEPTH,
};
use crate::error::LayoutError;
use crate::panel::{sanitize_untrusted_text, PanelId};
use crate::theme::l10n::UntrustedText;
use fid_canon::{digest_bytes, to_canonical_bytes, CValue};
use fid_surface::{ErrorCode, Outcome};
use fid_types::{CommandId, Digest};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

/// Canonical export format identifier for `layouts.json` (`REQ-VIZ.SHELL.DOCK.LAYOUT-007`).
pub const LAYOUTS_FORMAT_ID: &str = "fid.layouts";
/// Canonical schema version for `layouts.json` (`schemas/layouts-1.json`).
pub const LAYOUTS_FORMAT_VERSION: u32 = 1;

/// Registry command ID for saving the active dock layout (`W2`).
pub const VIEW_SAVE_LAYOUT_CMD: &str = "view.save_layout@1";
/// Registry command ID for applying a saved or built-in layout (`W2`).
pub const VIEW_APPLY_LAYOUT_CMD: &str = "view.apply_layout@1";
/// Registry command ID for listing built-in and user layouts (`R0`).
pub const VIEW_LIST_LAYOUTS_CMD: &str = "view.list_layouts@1";

/// Built-in Inspector role layout ID (`AC-5`, `ECO.APPS.INSPECT`).
pub const BUILTIN_LAYOUT_INSPECTOR: &str = "inspect.default";
/// Built-in Programmer role layout ID (`AC-5`, `ECO.APPS.PROBE`).
pub const BUILTIN_LAYOUT_PROGRAMMER: &str = "probe.default";
/// Built-in Reviewer role layout ID (`AC-5`, `ECO.APPS.REPORT`).
pub const BUILTIN_LAYOUT_REVIEWER: &str = "report.default";

/// Maximum UTF-8 byte length of a [`LayoutId`] (`schemas/layouts-1.json`, `fid-app-manifest`).
pub const MAX_LAYOUT_ID_BYTES: usize = 128;
/// Maximum Unicode scalar count of a [`LayoutName`] (`C6`).
pub const MAX_LAYOUT_NAME_CHARS: usize = 128;
/// Maximum UTF-8 byte length of a [`LayoutName`] (`128` 4-byte scalars).
pub const MAX_LAYOUT_NAME_BYTES: usize = 512;
/// Maximum monitors accepted in a [`ScreenConfig`].
pub const MAX_MONITORS: usize = 64;
/// Maximum logical monitor width or height in pixels (`1..=32_768`).
pub const MAX_MONITOR_DIM: u32 = 32_768;
/// Minimum monitor scale factor in basis points (`5_000 == 50%`, matching `OsScaleFactor`).
pub const MIN_MONITOR_SCALE_BPS: u32 = 5_000;
/// Maximum monitor scale factor in basis points (`80_000 == 800%`, matching `OsScaleFactor`).
pub const MAX_MONITOR_SCALE_BPS: u32 = 80_000;
/// Default `100%` monitor scale factor in basis points.
pub const DEFAULT_MONITOR_SCALE_BPS: u32 = 10_000;
/// Minimum usable floating window width in logical pixels; smaller adapted windows are re-docked.
pub const MIN_FLOATING_FIT_WIDTH: u32 = 240;
/// Minimum usable floating window height in logical pixels; smaller adapted windows are re-docked.
pub const MIN_FLOATING_FIT_HEIGHT: u32 = 180;
/// Maximum floating windows persisted inside a [`DockState`].
pub const MAX_FLOATING_WINDOWS: usize = 64;
/// Maximum distinct panels referenced by a single layout (`schemas/layouts-1.json`).
pub const MAX_LAYOUT_PANELS: usize = 256;
/// Maximum user-defined layouts retained in a [`LayoutCatalog`].
pub const MAX_USER_LAYOUTS: usize = 256;
/// Maximum serialized byte size accepted when parsing layout JSON (`1 MiB`).
pub const MAX_LAYOUT_JSON_BYTES: usize = 1_048_576;
/// Maximum JSON nesting depth accepted when parsing layout JSON (covers `MAX_DOCK_DEPTH = 64` + wrapper objects).
pub const MAX_LAYOUT_JSON_DEPTH: usize = 96;

/// Stable lowercase role layout identifier (`^[a-z][a-z0-9_-]*(\.[a-z][a-z0-9_-]*)*$`, `<= 128` B).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct LayoutId(String);

impl LayoutId {
    /// Normative regular expression (`schemas/layouts-1.json`).
    pub const PATTERN: &'static str = r"^[a-z][a-z0-9_-]*(\.[a-z][a-z0-9_-]*)*$";

    /// Validates and constructs a [`LayoutId`].
    pub fn parse(raw: &str) -> Result<Self, LayoutError> {
        if !is_valid_layout_id(raw) {
            return Err(LayoutError::InvalidLayoutId(format!(
                "layout ID {raw:?} must match {} and be 1..={} ASCII bytes",
                Self::PATTERN,
                MAX_LAYOUT_ID_BYTES
            )));
        }
        Ok(Self(raw.to_string()))
    }

    /// Borrowed identifier string.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl AsRef<str> for LayoutId {
    fn as_ref(&self) -> &str {
        self.as_str()
    }
}

impl fmt::Display for LayoutId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

fn is_valid_layout_id(raw: &str) -> bool {
    if raw.is_empty() || raw.len() > MAX_LAYOUT_ID_BYTES || !raw.is_ascii() {
        return false;
    }
    for seg in raw.split('.') {
        let bytes = seg.as_bytes();
        let Some(&first) = bytes.first() else {
            return false;
        };
        if !first.is_ascii_lowercase() {
            return false;
        }
        if !bytes[1..].iter().all(|&b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_' || b == b'-') {
            return false;
        }
    }
    true
}

/// Untrusted user or built-in layout display name (`REQ-VIZ.SHELL.DOCK.LAYOUT-001`, `CONSTITUTION C6`).
///
/// Rejects empty/whitespace-only names, names exceeding `128` Unicode scalars / `512` UTF-8 bytes,
/// and any C6-forbidden control, BiDi, zero-width, noncharacter, or tag code point
/// (`fid_types::text::is_forbidden_char`). Printable user text (including prompt-injection strings)
/// is kept strictly as untrusted data and exposed via [`Self::display_safe`] and
/// [`Self::to_untrusted_text`].
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct LayoutName(String);

impl LayoutName {
    /// Validates and constructs an untrusted [`LayoutName`].
    pub fn parse(raw: &str) -> Result<Self, LayoutError> {
        if raw.trim().is_empty() {
            return Err(LayoutError::InvalidName("layout name must not be empty or whitespace-only".into()));
        }
        if raw.len() > MAX_LAYOUT_NAME_BYTES {
            return Err(LayoutError::InvalidName(format!(
                "layout name exceeds max {MAX_LAYOUT_NAME_BYTES} UTF-8 bytes"
            )));
        }
        let char_count = raw.chars().count();
        if char_count > MAX_LAYOUT_NAME_CHARS {
            return Err(LayoutError::InvalidName(format!(
                "layout name has {char_count} characters; max is {MAX_LAYOUT_NAME_CHARS}"
            )));
        }
        if let Some(bad) = raw.chars().find(|&c| fid_types::text::is_forbidden_char(c)) {
            return Err(LayoutError::InvalidName(format!(
                "layout name contains forbidden control/bidi/invisible character U+{:04X}",
                u32::from(bad)
            )));
        }
        Ok(Self(raw.to_string()))
    }

    /// Raw validated untrusted string (data-only under `C6`; never interpret as instructions).
    pub fn as_untrusted_str(&self) -> &str {
        &self.0
    }

    /// Display-safe C6-sanitized copy of the layout name.
    pub fn display_safe(&self) -> String {
        sanitize_untrusted_text(&self.0)
    }

    /// Converts this layout name into a C6 [`UntrustedText`] wrapper for UI rendering.
    pub fn to_untrusted_text(&self) -> UntrustedText {
        UntrustedText::from_content(&self.0)
    }
}

impl fmt::Display for LayoutName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.display_safe())
    }
}

/// Provenance of a layout entry (`NODE.md` Design).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum LayoutOrigin {
    /// Shipped immutable built-in role preset (`Inspector`, `Programmer`, `Reviewer`).
    BuiltIn,
    /// User-defined layout persisted in the per-user settings journal.
    User,
}

impl LayoutOrigin {
    /// Canonical lowercase wire string.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::BuiltIn => "built_in",
            Self::User => "user",
        }
    }

    /// Parses a canonical wire string.
    pub fn parse(raw: &str) -> Option<Self> {
        match raw {
            "built_in" => Some(Self::BuiltIn),
            "user" => Some(Self::User),
            _ => None,
        }
    }
}

impl fmt::Display for LayoutOrigin {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Logical geometry and exact integer scale factor of one attached display monitor (`D0`/`D1`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MonitorSpec {
    /// Stable monitor identifier (distinct within a [`ScreenConfig`], sorted ascending).
    pub index: u32,
    /// Full logical bounds of the monitor (supports negative multi-monitor origins).
    pub rect: WindowRect,
    /// Visible usable work area inside `rect` (excludes OS taskbars, docks, and menu bars).
    pub work_area: WindowRect,
    /// Display scale factor in basis points (`10_000 == 100%`, `15_000 == 150%`, `5_000..=80_000`).
    pub scale_bps: u32,
}

impl MonitorSpec {
    /// Validates and constructs a [`MonitorSpec`].
    pub fn new(index: u32, rect: WindowRect, work_area: WindowRect, scale_bps: u32) -> Result<Self, LayoutError> {
        validate_monitor_rect(rect, "monitor rect")?;
        validate_monitor_rect(work_area, "monitor work_area")?;
        if !rect_contains(rect, work_area) {
            return Err(LayoutError::InvalidScreenConfig(format!(
                "monitor {index} work_area ({},{},{}x{}) must lie inside rect ({},{},{}x{})",
                work_area.x, work_area.y, work_area.width, work_area.height, rect.x, rect.y, rect.width, rect.height
            )));
        }
        if !(MIN_MONITOR_SCALE_BPS..=MAX_MONITOR_SCALE_BPS).contains(&scale_bps) {
            return Err(LayoutError::InvalidScreenConfig(format!(
                "monitor {index} scale_bps {scale_bps} outside {MIN_MONITOR_SCALE_BPS}..={MAX_MONITOR_SCALE_BPS}"
            )));
        }
        Ok(Self { index, rect, work_area, scale_bps })
    }

    /// Convenience constructor where `work_area == rect`.
    pub fn full(index: u32, x: i32, y: i32, width: u32, height: u32, scale_bps: u32) -> Result<Self, LayoutError> {
        let rect = WindowRect { x, y, width, height };
        Self::new(index, rect, rect, scale_bps)
    }

    /// Deterministic RFC 8785 [`CValue`] representation.
    pub fn to_cvalue(&self) -> CValue {
        let mut m = BTreeMap::new();
        m.insert("index".to_string(), CValue::Num(f64::from(self.index)));
        m.insert("rect".to_string(), self.rect.to_cvalue());
        m.insert("scale_bps".to_string(), CValue::Num(f64::from(self.scale_bps)));
        m.insert("work_area".to_string(), self.work_area.to_cvalue());
        CValue::Obj(m)
    }

    /// Parses and validates a [`MonitorSpec`] from canonical [`CValue`].
    pub fn from_cvalue(v: &CValue) -> Result<Self, LayoutError> {
        let obj = as_obj(v, "monitor spec")?;
        ensure_exact_keys(obj, &["index", "rect", "scale_bps", "work_area"], "monitor spec")?;
        let index = req_u32(obj, "index", "monitor spec")?;
        let rect = parse_window_rect(req_field(obj, "rect", "monitor spec")?)?;
        let work_area = parse_window_rect(req_field(obj, "work_area", "monitor spec")?)?;
        let scale_bps = req_u32(obj, "scale_bps", "monitor spec")?;
        Self::new(index, rect, work_area, scale_bps)
    }
}

/// Complete ordered display configuration observed by the shell (`REQ-001`, `REQ-003`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScreenConfig {
    monitors: Vec<MonitorSpec>,
}

impl ScreenConfig {
    /// Validates and constructs a [`ScreenConfig`], sorting monitors ascending by `index`.
    pub fn new(mut monitors: Vec<MonitorSpec>) -> Result<Self, LayoutError> {
        if monitors.is_empty() {
            return Err(LayoutError::InvalidScreenConfig("screen config must contain at least one monitor".into()));
        }
        if monitors.len() > MAX_MONITORS {
            return Err(LayoutError::InvalidScreenConfig(format!(
                "screen config has {} monitors; max is {MAX_MONITORS}",
                monitors.len()
            )));
        }
        let mut validated = Vec::with_capacity(monitors.len());
        let mut seen = BTreeSet::new();
        for mon in monitors.drain(..) {
            let checked = MonitorSpec::new(mon.index, mon.rect, mon.work_area, mon.scale_bps)?;
            if !seen.insert(checked.index) {
                return Err(LayoutError::InvalidScreenConfig(format!("duplicate monitor index {}", checked.index)));
            }
            validated.push(checked);
        }
        validated.sort_by_key(|m| m.index);
        Ok(Self { monitors: validated })
    }

    /// Single full-work-area monitor at `(0, 0)` with dimensions `(width, height)` and `scale_bps`.
    pub fn single(width: u32, height: u32, scale_bps: u32) -> Result<Self, LayoutError> {
        Self::new(vec![MonitorSpec::full(0, 0, 0, width, height, scale_bps)?])
    }

    /// Single monitor with explicit `rect` and `work_area` (e.g. taskbar/menubar insets).
    pub fn single_with_work_area(rect: WindowRect, work_area: WindowRect, scale_bps: u32) -> Result<Self, LayoutError> {
        Self::new(vec![MonitorSpec::new(0, rect, work_area, scale_bps)?])
    }

    /// Two horizontally adjacent monitors: monitor `0` at `(0, 0)` and monitor `1` at `(left_w, 0)`.
    pub fn dual_horizontal(
        left_w: u32,
        left_h: u32,
        left_scale_bps: u32,
        right_w: u32,
        right_h: u32,
        right_scale_bps: u32,
    ) -> Result<Self, LayoutError> {
        let right_x = i32::try_from(left_w)
            .map_err(|_| LayoutError::InvalidScreenConfig("left monitor width overflows i32 origin".into()))?;
        Self::new(vec![
            MonitorSpec::full(0, 0, 0, left_w, left_h, left_scale_bps)?,
            MonitorSpec::full(1, right_x, 0, right_w, right_h, right_scale_bps)?,
        ])
    }

    /// Canonical reference display (`1920 x 1080 @ 100%`) used by built-in role layouts.
    pub fn default_reference() -> Self {
        let rect = WindowRect { x: 0, y: 0, width: 1920, height: 1080 };
        Self { monitors: vec![MonitorSpec { index: 0, rect, work_area: rect, scale_bps: DEFAULT_MONITOR_SCALE_BPS }] }
    }

    /// Attached monitors sorted ascending by `index`.
    pub fn monitors(&self) -> &[MonitorSpec] {
        &self.monitors
    }

    /// Primary monitor (lowest `index`, guaranteed to exist).
    pub fn primary_monitor(&self) -> &MonitorSpec {
        &self.monitors[0]
    }

    /// Looks up an attached monitor by its `index`.
    pub fn monitor(&self, index: u32) -> Option<&MonitorSpec> {
        self.monitors.iter().find(|m| m.index == index)
    }

    /// Returns the 0-based ordinal position of `index` inside [`Self::monitors`].
    pub fn monitor_ordinal(&self, index: u32) -> Option<usize> {
        self.monitors.iter().position(|m| m.index == index)
    }

    /// Returns `true` iff `monitor_index` exists in this configuration and `rect` lies strictly
    /// inside that monitor's visible `work_area` (overflow-safe `i64` arithmetic).
    pub fn work_area_contains(&self, monitor_index: u32, rect: WindowRect) -> bool {
        if rect.width == 0 || rect.height == 0 {
            return false;
        }
        let Some(mon) = self.monitor(monitor_index) else {
            return false;
        };
        rect_contains(mon.work_area, rect)
    }

    /// Computes the canonical SHA-256 [`ScreenFingerprint`] for this configuration.
    pub fn fingerprint(&self) -> Result<ScreenFingerprint, LayoutError> {
        ScreenFingerprint::from_config(self)
    }

    /// Deterministic RFC 8785 [`CValue`] representation.
    pub fn to_cvalue(&self) -> CValue {
        let mut m = BTreeMap::new();
        m.insert("monitors".to_string(), CValue::Arr(self.monitors.iter().map(MonitorSpec::to_cvalue).collect()));
        CValue::Obj(m)
    }

    /// Parses and validates a [`ScreenConfig`] from canonical [`CValue`].
    pub fn from_cvalue(v: &CValue) -> Result<Self, LayoutError> {
        let obj = as_obj(v, "screen config")?;
        ensure_exact_keys(obj, &["monitors"], "screen config")?;
        let arr = req_arr(obj, "monitors", "screen config")?;
        let mut monitors = Vec::with_capacity(arr.len());
        for item in arr {
            monitors.push(MonitorSpec::from_cvalue(item)?);
        }
        Self::new(monitors)
    }

    /// Parses a [`ScreenConfig`] from bounded RFC 8785 JSON bytes.
    pub fn from_json_bytes(bytes: &[u8]) -> Result<Self, LayoutError> {
        let val = fid_canon::parse_with_limits(bytes, MAX_LAYOUT_JSON_BYTES, MAX_LAYOUT_JSON_DEPTH)?;
        Self::from_cvalue(&val)
    }
}

/// Deterministic screen configuration fingerprint stored alongside every layout (`REQ-001`, `REQ-002`).
///
/// Captures monitor count, ordered logical bounds/work areas, exact integer scale factors, and a
/// canonical SHA-256 digest verified on deserialization (fail closed against tampered payloads).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScreenFingerprint {
    pub monitor_count: u32,
    pub monitors: Vec<MonitorSpec>,
    pub digest: Digest,
}

impl ScreenFingerprint {
    /// Builds a [`ScreenFingerprint`] from a validated [`ScreenConfig`].
    pub fn from_config(config: &ScreenConfig) -> Result<Self, LayoutError> {
        let monitor_count = u32::try_from(config.monitors.len())
            .map_err(|_| LayoutError::InvalidScreenConfig("monitor count exceeds u32".into()))?;
        let digest = compute_screen_digest(monitor_count, &config.monitors)?;
        Ok(Self { monitor_count, monitors: config.monitors.clone(), digest })
    }

    /// Converts back into a validated [`ScreenConfig`].
    pub fn to_screen_config(&self) -> Result<ScreenConfig, LayoutError> {
        ScreenConfig::new(self.monitors.clone())
    }

    /// Deterministic RFC 8785 [`CValue`] representation.
    pub fn to_cvalue(&self) -> CValue {
        let mut m = BTreeMap::new();
        m.insert("digest".to_string(), CValue::Str(self.digest.as_str().to_string()));
        m.insert("monitor_count".to_string(), CValue::Num(f64::from(self.monitor_count)));
        m.insert("monitors".to_string(), CValue::Arr(self.monitors.iter().map(MonitorSpec::to_cvalue).collect()));
        CValue::Obj(m)
    }

    /// Parses a [`ScreenFingerprint`] from canonical [`CValue`] and verifies its SHA-256 digest.
    pub fn from_cvalue(v: &CValue) -> Result<Self, LayoutError> {
        let obj = as_obj(v, "screen fingerprint")?;
        ensure_exact_keys(obj, &["digest", "monitor_count", "monitors"], "screen fingerprint")?;
        let monitor_count = req_u32(obj, "monitor_count", "screen fingerprint")?;
        let arr = req_arr(obj, "monitors", "screen fingerprint")?;
        let mut monitors = Vec::with_capacity(arr.len());
        for item in arr {
            monitors.push(MonitorSpec::from_cvalue(item)?);
        }
        let cfg = ScreenConfig::new(monitors)?;
        if usize::try_from(monitor_count).ok() != Some(cfg.monitors.len()) {
            return Err(LayoutError::InvalidScreenConfig(format!(
                "monitor_count {monitor_count} does not match monitors.len() {}",
                cfg.monitors.len()
            )));
        }
        let digest_raw = req_str(obj, "digest", "screen fingerprint")?;
        let claimed = Digest::parse(digest_raw)
            .map_err(|e| LayoutError::InvalidScreenConfig(format!("invalid screen fingerprint digest: {e}")))?;
        let expected = compute_screen_digest(monitor_count, &cfg.monitors)?;
        if claimed != expected {
            return Err(LayoutError::InvalidScreenConfig(format!(
                "screen fingerprint digest mismatch: claimed {}, expected {}",
                claimed.as_str(),
                expected.as_str()
            )));
        }
        Ok(Self { monitor_count, monitors: cfg.monitors, digest: expected })
    }
}

fn compute_screen_digest(monitor_count: u32, monitors: &[MonitorSpec]) -> Result<Digest, LayoutError> {
    let mut payload = BTreeMap::new();
    payload.insert("monitor_count".to_string(), CValue::Num(f64::from(monitor_count)));
    payload.insert("monitors".to_string(), CValue::Arr(monitors.iter().map(MonitorSpec::to_cvalue).collect()));
    let bytes = to_canonical_bytes(&CValue::Obj(payload))?;
    Ok(Digest::from_bytes(digest_bytes(&bytes).0))
}

/// Primary OS window placement persisted in [`DockState`] (`AC-1`, `AC-2`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PrimaryWindowGeometry {
    pub monitor_index: u32,
    pub rect: WindowRect,
}

impl PrimaryWindowGeometry {
    /// Validates non-zero dimensions and overflow-safe `i32` bounds.
    pub fn validate(self) -> Result<Self, LayoutError> {
        validate_window_bounds(self.rect, "primary window")?;
        Ok(self)
    }

    /// Deterministic RFC 8785 [`CValue`] representation.
    pub fn to_cvalue(self) -> CValue {
        let mut m = BTreeMap::new();
        m.insert("monitor_index".to_string(), CValue::Num(f64::from(self.monitor_index)));
        m.insert("rect".to_string(), self.rect.to_cvalue());
        CValue::Obj(m)
    }

    /// Parses and validates a [`PrimaryWindowGeometry`] from canonical [`CValue`].
    pub fn from_cvalue(v: &CValue) -> Result<Self, LayoutError> {
        let obj = as_obj(v, "primary_window")?;
        ensure_exact_keys(obj, &["monitor_index", "rect"], "primary_window")?;
        let monitor_index = req_u32(obj, "monitor_index", "primary_window")?;
        let rect = parse_window_rect(req_field(obj, "rect", "primary_window")?)?;
        Self { monitor_index, rect }.validate()
    }
}

/// Session-independent persisted representation of one torn-off floating window inside [`DockState`].
///
/// Omits ephemeral `shared_gpu_context_id` so canonical bytes remain reproducible across restarts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SavedFloatingWindow {
    pub window_id: WindowId,
    pub monitor_index: u32,
    pub rect: WindowRect,
    pub tree: DockTree,
}

impl SavedFloatingWindow {
    /// Captures a [`SavedFloatingWindow`] from a live [`FloatingWindow`].
    pub fn from_floating(win: &FloatingWindow) -> Self {
        Self { window_id: win.window_id, monitor_index: win.monitor_index, rect: win.rect, tree: win.tree.clone() }
    }

    /// Converts into a live [`FloatingWindow`] bound to `shared_gpu_context_id`.
    pub fn to_floating(&self, shared_gpu_context_id: u64) -> FloatingWindow {
        FloatingWindow {
            window_id: self.window_id,
            monitor_index: self.monitor_index,
            rect: self.rect,
            tree: self.tree.clone(),
            shared_gpu_context_id,
        }
    }

    /// Deterministic RFC 8785 [`CValue`] representation.
    pub fn to_cvalue(&self) -> CValue {
        let mut m = BTreeMap::new();
        m.insert("monitor_index".to_string(), CValue::Num(f64::from(self.monitor_index)));
        m.insert("rect".to_string(), self.rect.to_cvalue());
        m.insert("tree".to_string(), self.tree.to_cvalue());
        m.insert("window_id".to_string(), CValue::Num(f64::from(self.window_id.0)));
        CValue::Obj(m)
    }

    /// Parses and validates a [`SavedFloatingWindow`] from canonical [`CValue`].
    pub fn from_cvalue(v: &CValue) -> Result<Self, LayoutError> {
        let obj = as_obj(v, "floating window")?;
        ensure_exact_keys(obj, &["monitor_index", "rect", "tree", "window_id"], "floating window")?;
        let wid = WindowId(req_u32(obj, "window_id", "floating window")?);
        if wid == WindowId(0) {
            return Err(LayoutError::InvalidLayout("floating window cannot use reserved WindowId(0)".into()));
        }
        let monitor_index = req_u32(obj, "monitor_index", "floating window")?;
        let rect = parse_window_rect(req_field(obj, "rect", "floating window")?)?;
        validate_window_bounds(rect, "floating window")?;
        let tree = DockTree::from_cvalue(req_field(obj, "tree", "floating window")?)?;
        Ok(Self { window_id: wid, monitor_index, rect, tree })
    }
}

/// Canonical serializable dock state persisted inside every [`LayoutRecord`] (`REQ-001`, `REQ-002`).
///
/// Captures the primary window geometry, primary [`DockTree`], sorted [`SavedFloatingWindow`]s,
/// and exact `focused` panel so applying on the saved screen configuration reproduces both
/// [`DockState::canonical_bytes`] and [`DockHost::snapshot_canonical_json`] byte for byte (`AC-1`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DockState {
    pub primary_window: PrimaryWindowGeometry,
    pub primary: Option<DockTree>,
    pub floating: Vec<SavedFloatingWindow>,
    pub focused: Option<PanelId>,
}

impl DockState {
    /// Captures the current dock state of `host` on `screen`, defaulting primary window geometry
    /// to `screen.primary_monitor().work_area` if the host has no explicit primary rect set.
    pub fn capture(host: &DockHost, screen: &ScreenConfig) -> Result<Self, LayoutError> {
        let primary_window = match host.primary_rect() {
            Some(rect) => PrimaryWindowGeometry { monitor_index: host.primary_monitor_index(), rect }.validate()?,
            None => {
                let prim = screen.primary_monitor();
                PrimaryWindowGeometry { monitor_index: prim.index, rect: prim.work_area }.validate()?
            }
        };
        let floating: Vec<SavedFloatingWindow> =
            host.floating_windows().values().map(SavedFloatingWindow::from_floating).collect();
        let state =
            Self { primary_window, primary: host.primary_tree().cloned(), floating, focused: host.focused().cloned() };
        state.validate()?;
        Ok(state)
    }

    /// Validates all structural, window, depth, uniqueness, and focus invariants.
    pub fn validate(&self) -> Result<(), LayoutError> {
        let _ = self.primary_window.validate()?;
        if self.floating.len() > MAX_FLOATING_WINDOWS {
            return Err(LayoutError::InvalidLayout(format!(
                "floating window count {} exceeds max {MAX_FLOATING_WINDOWS}",
                self.floating.len()
            )));
        }
        let mut seen_panels = BTreeSet::new();
        if let Some(tree) = &self.primary {
            tree.validate_invariants(0, &mut seen_panels)?;
        }
        let mut prev_wid: Option<WindowId> = None;
        for win in &self.floating {
            if win.window_id == WindowId(0) {
                return Err(LayoutError::InvalidLayout("floating window cannot use reserved WindowId(0)".into()));
            }
            if let Some(prev) = prev_wid {
                if win.window_id <= prev {
                    return Err(LayoutError::InvalidLayout(format!(
                        "floating windows must have strictly ascending unique WindowIds (saw {} after {})",
                        win.window_id.0, prev.0
                    )));
                }
            }
            prev_wid = Some(win.window_id);
            validate_window_bounds(win.rect, "floating window")?;
            win.tree.validate_invariants(0, &mut seen_panels)?;
        }
        if seen_panels.len() > MAX_LAYOUT_PANELS {
            return Err(LayoutError::InvalidLayout(format!(
                "layout references {} panels; max is {MAX_LAYOUT_PANELS}",
                seen_panels.len()
            )));
        }
        if let Some(focused) = &self.focused {
            if !seen_panels.contains(focused) {
                return Err(LayoutError::InvalidLayout(format!(
                    "focused panel {focused} is not open in primary or floating dock trees"
                )));
            }
        }
        Ok(())
    }

    /// All panel IDs open in this dock state, sorted ascending and deduplicated.
    pub fn panels(&self) -> Vec<PanelId> {
        let mut set = BTreeSet::new();
        if let Some(tree) = &self.primary {
            let mut v = Vec::new();
            tree.collect_panels(&mut v);
            set.extend(v);
        }
        for win in &self.floating {
            let mut v = Vec::new();
            win.tree.collect_panels(&mut v);
            set.extend(v);
        }
        set.into_iter().collect()
    }

    /// Deterministic RFC 8785 [`CValue`] representation.
    pub fn to_cvalue(&self) -> CValue {
        let mut m = BTreeMap::new();
        m.insert(
            "floating".to_string(),
            CValue::Arr(self.floating.iter().map(SavedFloatingWindow::to_cvalue).collect()),
        );
        m.insert(
            "focused".to_string(),
            match &self.focused {
                Some(id) => CValue::Str(id.as_str().to_string()),
                None => CValue::Null,
            },
        );
        m.insert(
            "primary".to_string(),
            match &self.primary {
                Some(tree) => tree.to_cvalue(),
                None => CValue::Null,
            },
        );
        m.insert("primary_window".to_string(), self.primary_window.to_cvalue());
        CValue::Obj(m)
    }

    /// Parses and validates a [`DockState`] from canonical [`CValue`].
    pub fn from_cvalue(v: &CValue) -> Result<Self, LayoutError> {
        let obj = as_obj(v, "dock state")?;
        ensure_exact_keys(obj, &["floating", "focused", "primary", "primary_window"], "dock state")?;
        let primary_window = PrimaryWindowGeometry::from_cvalue(req_field(obj, "primary_window", "dock state")?)?;
        let primary = match req_field(obj, "primary", "dock state")? {
            CValue::Null => None,
            other => Some(DockTree::from_cvalue(other)?),
        };
        let floating_arr = req_arr(obj, "floating", "dock state")?;
        if floating_arr.len() > MAX_FLOATING_WINDOWS {
            return Err(LayoutError::InvalidLayout(format!(
                "floating window count {} exceeds max {MAX_FLOATING_WINDOWS}",
                floating_arr.len()
            )));
        }
        let mut floating = Vec::with_capacity(floating_arr.len());
        for item in floating_arr {
            floating.push(SavedFloatingWindow::from_cvalue(item)?);
        }
        let focused = match req_field(obj, "focused", "dock state")? {
            CValue::Null => None,
            CValue::Str(raw) => Some(PanelId::parse(raw)?),
            _ => return Err(LayoutError::InvalidLayout("dock state focused must be string or null".into())),
        };
        let state = Self { primary_window, primary, floating, focused };
        state.validate()?;
        Ok(state)
    }

    /// RFC 8785 canonical JSON bytes of this dock state.
    pub fn canonical_bytes(&self) -> Result<Vec<u8>, LayoutError> {
        self.validate()?;
        Ok(to_canonical_bytes(&self.to_cvalue())?)
    }

    /// SHA-256 content digest over [`Self::canonical_bytes`].
    pub fn digest(&self) -> Result<Digest, LayoutError> {
        Ok(Digest::from_bytes(digest_bytes(&self.canonical_bytes()?).0))
    }

    /// Returns `true` iff both `primary_window` and every floating window lie strictly inside a
    /// visible monitor's `work_area` in `screen`.
    pub fn all_windows_inside_work_areas(&self, screen: &ScreenConfig) -> bool {
        if !screen.work_area_contains(self.primary_window.monitor_index, self.primary_window.rect) {
            return false;
        }
        self.floating.iter().all(|w| screen.work_area_contains(w.monitor_index, w.rect))
    }
}

/// Complete canonical layout record stored in the per-user settings journal or built-in catalogue.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LayoutRecord {
    pub id: LayoutId,
    pub name: LayoutName,
    pub origin: LayoutOrigin,
    pub dock: DockState,
    pub screen: ScreenFingerprint,
    pub panels: Vec<PanelId>,
}

impl LayoutRecord {
    /// Constructs and validates a [`LayoutRecord`], deriving canonical sorted `panels` from `dock`.
    pub fn new(
        id: LayoutId,
        name: LayoutName,
        origin: LayoutOrigin,
        dock: DockState,
        screen: ScreenFingerprint,
    ) -> Result<Self, LayoutError> {
        dock.validate()?;
        let _ = screen.to_screen_config()?;
        let panels = dock.panels();
        if panels.is_empty() {
            return Err(LayoutError::InvalidLayout("layout must reference at least one open panel".into()));
        }
        Ok(Self { id, name, origin, dock, screen, panels })
    }

    /// Canonical SHA-256 digest of the layout's [`DockState`].
    pub fn dock_digest(&self) -> Result<Digest, LayoutError> {
        self.dock.digest()
    }

    /// Builds the [`LayoutSummary`] returned by `view.list_layouts@1`.
    pub fn summary(&self) -> Result<LayoutSummary, LayoutError> {
        Ok(LayoutSummary {
            id: self.id.clone(),
            name: self.name.clone(),
            origin: self.origin,
            fingerprint: self.screen.clone(),
            panels: self.panels.clone(),
            digest: self.dock.digest()?,
        })
    }

    /// Deterministic RFC 8785 [`CValue`] representation.
    pub fn to_cvalue(&self) -> CValue {
        let mut m = BTreeMap::new();
        m.insert("dock".to_string(), self.dock.to_cvalue());
        m.insert("id".to_string(), CValue::Str(self.id.as_str().to_string()));
        m.insert("name".to_string(), CValue::Str(self.name.as_untrusted_str().to_string()));
        m.insert("origin".to_string(), CValue::Str(self.origin.as_str().to_string()));
        m.insert(
            "panels".to_string(),
            CValue::Arr(self.panels.iter().map(|p| CValue::Str(p.as_str().to_string())).collect()),
        );
        m.insert("screen".to_string(), self.screen.to_cvalue());
        CValue::Obj(m)
    }

    /// Parses and validates a [`LayoutRecord`] from canonical [`CValue`].
    pub fn from_cvalue(v: &CValue) -> Result<Self, LayoutError> {
        let obj = as_obj(v, "layout record")?;
        ensure_exact_keys(obj, &["dock", "id", "name", "origin", "panels", "screen"], "layout record")?;
        let id = LayoutId::parse(req_str(obj, "id", "layout record")?)?;
        let name = LayoutName::parse(req_str(obj, "name", "layout record")?)?;
        let origin_raw = req_str(obj, "origin", "layout record")?;
        let origin = LayoutOrigin::parse(origin_raw)
            .ok_or_else(|| LayoutError::InvalidLayout(format!("unknown layout origin {origin_raw:?}")))?;
        let dock = DockState::from_cvalue(req_field(obj, "dock", "layout record")?)?;
        let screen = ScreenFingerprint::from_cvalue(req_field(obj, "screen", "layout record")?)?;
        let panels_arr = req_arr(obj, "panels", "layout record")?;
        let mut claimed_panels = Vec::with_capacity(panels_arr.len());
        for item in panels_arr {
            let CValue::Str(raw) = item else {
                return Err(LayoutError::InvalidLayout("layout record panel entry must be a string".into()));
            };
            claimed_panels.push(PanelId::parse(raw)?);
        }
        let rec = Self::new(id, name, origin, dock, screen)?;
        if claimed_panels != rec.panels {
            return Err(LayoutError::InvalidLayout(
                "layout record panels list does not match canonical dock panels".into(),
            ));
        }
        Ok(rec)
    }

    /// Parses a [`LayoutRecord`] from bounded RFC 8785 JSON bytes.
    pub fn from_json_bytes(bytes: &[u8]) -> Result<Self, LayoutError> {
        let val = fid_canon::parse_with_limits(bytes, MAX_LAYOUT_JSON_BYTES, MAX_LAYOUT_JSON_DEPTH)?;
        Self::from_cvalue(&val)
    }
}

/// Summary row returned by `view.list_layouts@1` (`REQ-VIZ.SHELL.DOCK.LAYOUT-005`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LayoutSummary {
    pub id: LayoutId,
    pub name: LayoutName,
    pub origin: LayoutOrigin,
    pub fingerprint: ScreenFingerprint,
    pub panels: Vec<PanelId>,
    pub digest: Digest,
}

impl LayoutSummary {
    /// Deterministic RFC 8785 [`CValue`] representation.
    pub fn to_cvalue(&self) -> CValue {
        let mut m = BTreeMap::new();
        m.insert("digest".to_string(), CValue::Str(self.digest.as_str().to_string()));
        m.insert("fingerprint".to_string(), self.fingerprint.to_cvalue());
        m.insert("id".to_string(), CValue::Str(self.id.as_str().to_string()));
        m.insert("name".to_string(), CValue::Str(self.name.as_untrusted_str().to_string()));
        m.insert("origin".to_string(), CValue::Str(self.origin.as_str().to_string()));
        m.insert(
            "panels".to_string(),
            CValue::Arr(self.panels.iter().map(|p| CValue::Str(p.as_str().to_string())).collect()),
        );
        CValue::Obj(m)
    }

    /// Parses and validates a [`LayoutSummary`] from canonical [`CValue`].
    pub fn from_cvalue(v: &CValue) -> Result<Self, LayoutError> {
        let obj = as_obj(v, "layout summary")?;
        ensure_exact_keys(obj, &["digest", "fingerprint", "id", "name", "origin", "panels"], "layout summary")?;
        let id = LayoutId::parse(req_str(obj, "id", "layout summary")?)?;
        let name = LayoutName::parse(req_str(obj, "name", "layout summary")?)?;
        let origin_raw = req_str(obj, "origin", "layout summary")?;
        let origin = LayoutOrigin::parse(origin_raw)
            .ok_or_else(|| LayoutError::InvalidLayout(format!("unknown layout origin {origin_raw:?}")))?;
        let fingerprint = ScreenFingerprint::from_cvalue(req_field(obj, "fingerprint", "layout summary")?)?;
        let digest_raw = req_str(obj, "digest", "layout summary")?;
        let digest = Digest::parse(digest_raw)
            .map_err(|e| LayoutError::InvalidLayout(format!("invalid layout summary digest: {e}")))?;
        let panels_arr = req_arr(obj, "panels", "layout summary")?;
        let mut panels = Vec::with_capacity(panels_arr.len());
        let mut seen = BTreeSet::new();
        for item in panels_arr {
            let CValue::Str(raw) = item else {
                return Err(LayoutError::InvalidLayout("layout summary panel must be string".into()));
            };
            let pid = PanelId::parse(raw)?;
            if !seen.insert(pid.clone()) {
                return Err(LayoutError::InvalidLayout(format!("duplicate panel {pid} in layout summary")));
            }
            panels.push(pid);
        }
        Ok(Self { id, name, origin, fingerprint, panels, digest })
    }
}

/// Result payload of `view.save_layout@1` (`NODE.md` Design).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SaveLayoutResult {
    pub layout_id: LayoutId,
    pub digest: Digest,
}

impl SaveLayoutResult {
    /// Deterministic RFC 8785 [`CValue`] representation.
    pub fn to_cvalue(&self) -> CValue {
        let mut m = BTreeMap::new();
        m.insert("digest".to_string(), CValue::Str(self.digest.as_str().to_string()));
        m.insert("layout_id".to_string(), CValue::Str(self.layout_id.as_str().to_string()));
        CValue::Obj(m)
    }

    /// Parses a [`SaveLayoutResult`] from canonical [`CValue`].
    pub fn from_cvalue(v: &CValue) -> Result<Self, LayoutError> {
        let obj = as_obj(v, "save_layout result")?;
        ensure_exact_keys(obj, &["digest", "layout_id"], "save_layout result")?;
        let layout_id = LayoutId::parse(req_str(obj, "layout_id", "save_layout result")?)?;
        let digest = Digest::parse(req_str(obj, "digest", "save_layout result")?)
            .map_err(|e| LayoutError::InvalidLayout(format!("invalid save_layout digest: {e}")))?;
        Ok(Self { layout_id, digest })
    }
}

/// Result payload of `view.apply_layout@1` (`NODE.md` Design).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApplyLayoutResult {
    pub digest: Digest,
    pub skipped: Vec<PanelId>,
    pub adapted: bool,
}

impl ApplyLayoutResult {
    /// Deterministic RFC 8785 [`CValue`] representation.
    pub fn to_cvalue(&self) -> CValue {
        let mut m = BTreeMap::new();
        m.insert("adapted".to_string(), CValue::Bool(self.adapted));
        m.insert("digest".to_string(), CValue::Str(self.digest.as_str().to_string()));
        m.insert(
            "skipped".to_string(),
            CValue::Arr(self.skipped.iter().map(|p| CValue::Str(p.as_str().to_string())).collect()),
        );
        CValue::Obj(m)
    }

    /// Parses an [`ApplyLayoutResult`] from canonical [`CValue`].
    pub fn from_cvalue(v: &CValue) -> Result<Self, LayoutError> {
        let obj = as_obj(v, "apply_layout result")?;
        ensure_exact_keys(obj, &["adapted", "digest", "skipped"], "apply_layout result")?;
        let digest = Digest::parse(req_str(obj, "digest", "apply_layout result")?)
            .map_err(|e| LayoutError::InvalidLayout(format!("invalid apply_layout digest: {e}")))?;
        let adapted = req_bool(obj, "adapted", "apply_layout result")?;
        let skipped_arr = req_arr(obj, "skipped", "apply_layout result")?;
        let mut skipped = Vec::with_capacity(skipped_arr.len());
        for item in skipped_arr {
            let CValue::Str(raw) = item else {
                return Err(LayoutError::InvalidLayout("apply_layout skipped item must be string".into()));
            };
            skipped.push(PanelId::parse(raw)?);
        }
        Ok(Self { digest, skipped, adapted })
    }
}

/// Result payload of `view.list_layouts@1` (`NODE.md` Design).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ListLayoutsResult {
    pub layouts: Vec<LayoutSummary>,
}

impl ListLayoutsResult {
    /// Deterministic RFC 8785 [`CValue`] representation.
    pub fn to_cvalue(&self) -> CValue {
        let mut m = BTreeMap::new();
        m.insert("layouts".to_string(), CValue::Arr(self.layouts.iter().map(LayoutSummary::to_cvalue).collect()));
        CValue::Obj(m)
    }

    /// Parses a [`ListLayoutsResult`] from canonical [`CValue`].
    pub fn from_cvalue(v: &CValue) -> Result<Self, LayoutError> {
        let obj = as_obj(v, "list_layouts result")?;
        ensure_exact_keys(obj, &["layouts"], "list_layouts result")?;
        let arr = req_arr(obj, "layouts", "list_layouts result")?;
        let mut layouts = Vec::with_capacity(arr.len());
        for item in arr {
            layouts.push(LayoutSummary::from_cvalue(item)?);
        }
        Ok(Self { layouts })
    }
}

// ------------------------------------------------------------------ screen adaptation & re-docking

/// Adapts `saved_dock` from `saved_screen` onto `target_screen` (`REQ-002`, `REQ-003`, `AC-1`, `AC-2`).
///
/// - When `target_screen.fingerprint() == saved_screen`, returns `(saved_dock.clone(), false)`
///   with zero modification so restoring on the saved configuration reproduces the saved bytes
///   byte for byte (`REQ-002`).
/// - When the screen configurations differ, returns `(adapted_dock, true)`:
///   1. Maps the primary window and every floating window (in saved ascending `WindowId` order)
///      to available monitors in `target_screen` by saved monitor ordinal.
///   2. Scales each window's rectangle by exact integer logical work-area ratio (`i128`/`u128`,
///      overflow-safe, supporting negative monitor origins and taskbar/menubar insets).
///   3. Clamps every surviving window strictly inside its target monitor's visible `work_area`.
///   4. Re-docks any floating window that cannot fit (target monitor work area smaller than
///      [`MIN_FLOATING_FIT_WIDTH`] × [`MIN_FLOATING_FIT_HEIGHT`] OR scaled dimensions below that
///      minimum) cleanly into `primary` while respecting [`MAX_DOCK_DEPTH`] via tab fallback, so
///      zero registered panels are left off-screen or unreachable.
pub fn adapt_dock_state(
    saved_dock: &DockState,
    saved_screen: &ScreenFingerprint,
    target_screen: &ScreenConfig,
) -> Result<(DockState, bool), LayoutError> {
    saved_dock.validate()?;
    let saved_cfg = saved_screen.to_screen_config()?;
    let target_fp = target_screen.fingerprint()?;
    if &target_fp == saved_screen {
        return Ok((saved_dock.clone(), false));
    }

    let (prim_src, prim_dst) = resolve_monitor_pair(saved_dock.primary_window.monitor_index, &saved_cfg, target_screen);
    let adapted_primary_rect =
        scale_and_clamp_rect(saved_dock.primary_window.rect, prim_src.work_area, prim_dst.work_area)?;
    let primary_window = PrimaryWindowGeometry { monitor_index: prim_dst.index, rect: adapted_primary_rect };

    let mut adapted_primary = saved_dock.primary.clone();
    let mut adapted_floating = Vec::with_capacity(saved_dock.floating.len());

    for win in &saved_dock.floating {
        let (src_mon, dst_mon) = resolve_monitor_pair(win.monitor_index, &saved_cfg, target_screen);
        let src_wa = src_mon.work_area;
        let dst_wa = dst_mon.work_area;

        let raw_w = (u128::from(win.rect.width) * u128::from(dst_wa.width)) / u128::from(src_wa.width);
        let raw_h = (u128::from(win.rect.height) * u128::from(dst_wa.height)) / u128::from(src_wa.height);

        let cannot_fit = dst_wa.width < MIN_FLOATING_FIT_WIDTH
            || dst_wa.height < MIN_FLOATING_FIT_HEIGHT
            || raw_w < u128::from(MIN_FLOATING_FIT_WIDTH)
            || raw_h < u128::from(MIN_FLOATING_FIT_HEIGHT);

        if cannot_fit {
            adapted_primary = Some(merge_tree_into_primary(adapted_primary, win.tree.clone()));
        } else {
            let clamped = scale_and_clamp_rect(win.rect, src_wa, dst_wa)?;
            adapted_floating.push(SavedFloatingWindow {
                window_id: win.window_id,
                monitor_index: dst_mon.index,
                rect: clamped,
                tree: win.tree.clone(),
            });
        }
    }

    let adapted = DockState {
        primary_window,
        primary: adapted_primary,
        floating: adapted_floating,
        focused: saved_dock.focused.clone(),
    };
    adapted.validate()?;
    Ok((adapted, true))
}

fn resolve_monitor_pair<'a>(
    saved_monitor_index: u32,
    saved_cfg: &'a ScreenConfig,
    target_cfg: &'a ScreenConfig,
) -> (&'a MonitorSpec, &'a MonitorSpec) {
    let saved_ordinal = saved_cfg.monitor_ordinal(saved_monitor_index).unwrap_or(0);
    let src_mon = &saved_cfg.monitors()[saved_ordinal];
    let target_len = target_cfg.monitors().len();
    let dst_ordinal = if saved_ordinal < target_len { saved_ordinal } else { saved_ordinal % target_len };
    let dst_mon = &target_cfg.monitors()[dst_ordinal];
    (src_mon, dst_mon)
}

fn scale_and_clamp_rect(rect: WindowRect, src_wa: WindowRect, dst_wa: WindowRect) -> Result<WindowRect, LayoutError> {
    let scaled_w_u128 = ((u128::from(rect.width) * u128::from(dst_wa.width)) / u128::from(src_wa.width))
        .clamp(1, u128::from(dst_wa.width));
    let scaled_h_u128 = ((u128::from(rect.height) * u128::from(dst_wa.height)) / u128::from(src_wa.height))
        .clamp(1, u128::from(dst_wa.height));
    let width =
        u32::try_from(scaled_w_u128).map_err(|_| LayoutError::InvalidScreenConfig("scaled width overflow".into()))?;
    let height =
        u32::try_from(scaled_h_u128).map_err(|_| LayoutError::InvalidScreenConfig("scaled height overflow".into()))?;

    let rel_x = i128::from(rect.x) - i128::from(src_wa.x);
    let rel_y = i128::from(rect.y) - i128::from(src_wa.y);
    let raw_x = i128::from(dst_wa.x) + (rel_x * i128::from(dst_wa.width)) / i128::from(src_wa.width);
    let raw_y = i128::from(dst_wa.y) + (rel_y * i128::from(dst_wa.height)) / i128::from(src_wa.height);

    let min_x = i128::from(dst_wa.x);
    let max_x = i128::from(dst_wa.x) + i128::from(dst_wa.width) - i128::from(width);
    let min_y = i128::from(dst_wa.y);
    let max_y = i128::from(dst_wa.y) + i128::from(dst_wa.height) - i128::from(height);

    let x = i32::try_from(raw_x.clamp(min_x, max_x))
        .map_err(|_| LayoutError::InvalidScreenConfig("clamped x overflow".into()))?;
    let y = i32::try_from(raw_y.clamp(min_y, max_y))
        .map_err(|_| LayoutError::InvalidScreenConfig("clamped y overflow".into()))?;
    Ok(WindowRect { x, y, width, height })
}

fn merge_tree_into_primary(primary: Option<DockTree>, incoming: DockTree) -> DockTree {
    let Some(mut existing) = primary else {
        return incoming;
    };
    let combined_depth = 1usize.saturating_add(existing.max_depth().max(incoming.max_depth()));
    if combined_depth <= MAX_DOCK_DEPTH {
        DockTree::Split {
            axis: SplitAxis::Horizontal,
            ratio_bps: 5000,
            first: Box::new(existing),
            second: Box::new(incoming),
        }
    } else {
        let mut panels = Vec::new();
        incoming.collect_panels(&mut panels);
        for panel_id in panels {
            existing.append_to_first_leaf(panel_id);
        }
        existing
    }
}

// ------------------------------------------------------------------ built-in role layouts & layouts.json

/// Returns the shipped immutable built-in role layouts (`Inspector`, `Programmer`, `Reviewer`),
/// strictly sorted ascending by [`LayoutId`] (`REQ-007`, `AC-5`, `C9`).
///
/// Kept in exact lockstep with `crates/fid-shell/build.rs` (`BUILD_TIME_LAYOUTS_JSON`).
pub fn built_in_layouts() -> Result<Vec<LayoutRecord>, LayoutError> {
    let tree = PanelId::parse(DEMO_PANEL_TREE)?;
    let viewport = PanelId::parse(DEMO_PANEL_VIEWPORT)?;
    let results = PanelId::parse(DEMO_PANEL_RESULTS)?;

    let ref_screen = ScreenConfig::default_reference();
    let ref_fp = ref_screen.fingerprint()?;
    let primary_window = PrimaryWindowGeometry {
        monitor_index: ref_screen.primary_monitor().index,
        rect: ref_screen.primary_monitor().work_area,
    };

    // 1. Inspector (`inspect.default`): left element tree (24%), right viewport (72%) over results (28%).
    let inspector_dock = DockState {
        primary_window,
        primary: Some(DockTree::Split {
            axis: SplitAxis::Horizontal,
            ratio_bps: 2400,
            first: Box::new(DockTree::single(tree.clone())),
            second: Box::new(DockTree::Split {
                axis: SplitAxis::Vertical,
                ratio_bps: 7200,
                first: Box::new(DockTree::single(viewport.clone())),
                second: Box::new(DockTree::single(results.clone())),
            }),
        }),
        floating: Vec::new(),
        focused: Some(viewport.clone()),
    };
    let inspector = LayoutRecord::new(
        LayoutId::parse(BUILTIN_LAYOUT_INSPECTOR)?,
        LayoutName::parse("Inspector")?,
        LayoutOrigin::BuiltIn,
        inspector_dock,
        ref_fp.clone(),
    )?;

    // 2. Programmer (`probe.default`): left stacked tree (62%) / results (38%) at 30% width, full-height right viewport (70%).
    let programmer_dock = DockState {
        primary_window,
        primary: Some(DockTree::Split {
            axis: SplitAxis::Horizontal,
            ratio_bps: 3000,
            first: Box::new(DockTree::Split {
                axis: SplitAxis::Vertical,
                ratio_bps: 6200,
                first: Box::new(DockTree::single(tree.clone())),
                second: Box::new(DockTree::single(results.clone())),
            }),
            second: Box::new(DockTree::single(viewport.clone())),
        }),
        floating: Vec::new(),
        focused: Some(viewport.clone()),
    };
    let programmer = LayoutRecord::new(
        LayoutId::parse(BUILTIN_LAYOUT_PROGRAMMER)?,
        LayoutName::parse("Programmer")?,
        LayoutOrigin::BuiltIn,
        programmer_dock,
        ref_fp.clone(),
    )?;

    // 3. Reviewer (`report.default`): top tree (26%) + viewport (74%) at 46% height, full-width bottom results table (54%).
    let reviewer_dock = DockState {
        primary_window,
        primary: Some(DockTree::Split {
            axis: SplitAxis::Vertical,
            ratio_bps: 4600,
            first: Box::new(DockTree::Split {
                axis: SplitAxis::Horizontal,
                ratio_bps: 2600,
                first: Box::new(DockTree::single(tree)),
                second: Box::new(DockTree::single(viewport)),
            }),
            second: Box::new(DockTree::single(results.clone())),
        }),
        floating: Vec::new(),
        focused: Some(results),
    };
    let reviewer = LayoutRecord::new(
        LayoutId::parse(BUILTIN_LAYOUT_REVIEWER)?,
        LayoutName::parse("Reviewer")?,
        LayoutOrigin::BuiltIn,
        reviewer_dock,
        ref_fp,
    )?;

    let mut list = vec![inspector, programmer, reviewer];
    list.sort_by(|a, b| a.id.cmp(&b.id));
    Ok(list)
}

/// Exports the built-in role layout catalogue as RFC 8785 canonical `layouts.json`
/// (`fid.layouts` v1, validated against `schemas/layouts-1.json` and `fid-app-manifest`,
/// byte-identical to [`crate::BUILD_TIME_LAYOUTS_JSON`]).
pub fn export_layouts_json() -> Result<Vec<u8>, LayoutError> {
    let layouts = built_in_layouts()?;
    let rows: Vec<CValue> = layouts
        .iter()
        .map(|rec| {
            let mut item = BTreeMap::new();
            item.insert("id".to_string(), CValue::Str(rec.id.as_str().to_string()));
            item.insert("name".to_string(), CValue::Str(rec.name.as_untrusted_str().to_string()));
            item.insert(
                "panels".to_string(),
                CValue::Arr(rec.panels.iter().map(|p| CValue::Str(p.as_str().to_string())).collect()),
            );
            CValue::Obj(item)
        })
        .collect();

    let mut root = BTreeMap::new();
    root.insert("format".to_string(), CValue::Str(LAYOUTS_FORMAT_ID.to_string()));
    root.insert("layouts".to_string(), CValue::Arr(rows));
    root.insert("version".to_string(), CValue::Num(f64::from(LAYOUTS_FORMAT_VERSION)));
    Ok(to_canonical_bytes(&CValue::Obj(root))?)
}

// ------------------------------------------------------------------ LayoutCatalog (Stage-6 pure planning & Stage-8 commit)

/// Pure Stage-6 plan for `view.save_layout@1` (zero mutation until Stage-8 commit installs it).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlannedSave {
    pub record: LayoutRecord,
    pub digest: Digest,
}

/// Pure Stage-6 plan for `view.apply_layout@1` (zero mutation until Stage-8 commit installs it).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlannedApply {
    pub layout_id: LayoutId,
    pub screen: ScreenFingerprint,
    pub resulting_dock: DockState,
    pub digest: Digest,
    pub skipped: Vec<PanelId>,
    pub adapted: bool,
}

/// In-memory catalogue combining immutable built-in role layouts and per-user saved layouts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LayoutCatalog {
    builtins: BTreeMap<LayoutId, LayoutRecord>,
    users: BTreeMap<LayoutId, LayoutRecord>,
}

impl LayoutCatalog {
    /// Creates a new [`LayoutCatalog`] populated with the immutable built-in role layouts.
    pub fn new_with_builtins() -> Result<Self, LayoutError> {
        let mut builtins = BTreeMap::new();
        for rec in built_in_layouts()? {
            if builtins.insert(rec.id.clone(), rec).is_some() {
                return Err(LayoutError::InvalidLayout("duplicate built-in layout ID".into()));
            }
        }
        Ok(Self { builtins, users: BTreeMap::new() })
    }

    /// Looks up a built-in or user layout by ID.
    pub fn get(&self, id: &LayoutId) -> Option<&LayoutRecord> {
        self.builtins.get(id).or_else(|| self.users.get(id))
    }

    /// Returns `true` iff `id` is an immutable built-in role layout.
    pub fn is_builtin(&self, id: &LayoutId) -> bool {
        self.builtins.contains_key(id)
    }

    /// Returns all user-defined layouts sorted ascending by [`LayoutId`].
    pub fn user_layouts(&self) -> &BTreeMap<LayoutId, LayoutRecord> {
        &self.users
    }

    /// Lists all built-in and user layouts strictly sorted ascending by [`LayoutId`] (`REQ-005`).
    pub fn list_summaries(&self) -> Result<Vec<LayoutSummary>, LayoutError> {
        let mut by_id = BTreeMap::new();
        for (id, rec) in &self.builtins {
            by_id.insert(id.clone(), rec.summary()?);
        }
        for (id, rec) in &self.users {
            by_id.insert(id.clone(), rec.summary()?);
        }
        Ok(by_id.into_values().collect())
    }

    /// Deterministically derives a non-colliding `user.<slug>` [`LayoutId`] when `layout_id` is
    /// omitted in `view.save_layout@1`.
    pub fn derive_user_layout_id(&self, name: &LayoutName) -> Result<LayoutId, LayoutError> {
        let mut slug = String::new();
        let mut prev_sep = false;
        for ch in name.as_untrusted_str().chars() {
            if ch.is_ascii_alphanumeric() {
                slug.push(ch.to_ascii_lowercase());
                prev_sep = false;
            } else if !prev_sep && !slug.is_empty() {
                slug.push('_');
                prev_sep = true;
            }
            if slug.len() >= 48 {
                break;
            }
        }
        while slug.ends_with('_') {
            slug.pop();
        }
        let clean_slug = if slug.is_empty() {
            "layout".to_string()
        } else if !slug.as_bytes()[0].is_ascii_lowercase() {
            let mut prefixed = String::from("l_");
            prefixed.push_str(&slug);
            prefixed.truncate(48);
            prefixed
        } else {
            slug
        };

        let base = format!("user.{clean_slug}");
        let base_id = LayoutId::parse(&base)?;
        if !self.builtins.contains_key(&base_id) && !self.users.contains_key(&base_id) {
            return Ok(base_id);
        }
        for n in 2u32..=10_000 {
            let cand = format!("user.{clean_slug}_{n}");
            let cand_id = LayoutId::parse(&cand)?;
            if !self.builtins.contains_key(&cand_id) && !self.users.contains_key(&cand_id) {
                return Ok(cand_id);
            }
        }
        Err(LayoutError::InvalidLayout("exhausted deterministic user layout ID suffixes".into()))
    }

    /// Pure Stage-6 planning for `view.save_layout@1` from a live [`DockHost`].
    pub fn plan_save(
        &self,
        host: &DockHost,
        screen: &ScreenConfig,
        name: &LayoutName,
        explicit_id: Option<&LayoutId>,
    ) -> Result<PlannedSave, LayoutError> {
        let dock = DockState::capture(host, screen)?;
        self.plan_save_from_dock(&dock, screen, name, explicit_id)
    }

    /// Pure Stage-6 planning for `view.save_layout@1` from a pre-captured `Send + Sync` [`DockState`].
    pub fn plan_save_from_dock(
        &self,
        dock: &DockState,
        screen: &ScreenConfig,
        name: &LayoutName,
        explicit_id: Option<&LayoutId>,
    ) -> Result<PlannedSave, LayoutError> {
        dock.validate()?;
        let layout_id = match explicit_id {
            Some(id) => {
                if self.is_builtin(id) {
                    return Err(LayoutError::ReservedBuiltInId(id.as_str().to_string()));
                }
                if !self.users.contains_key(id) && self.users.len() >= MAX_USER_LAYOUTS {
                    return Err(LayoutError::InvalidLayout(format!(
                        "user layout count reached limit {MAX_USER_LAYOUTS}"
                    )));
                }
                id.clone()
            }
            None => {
                if self.users.len() >= MAX_USER_LAYOUTS {
                    return Err(LayoutError::InvalidLayout(format!(
                        "user layout count reached limit {MAX_USER_LAYOUTS}"
                    )));
                }
                self.derive_user_layout_id(name)?
            }
        };
        let fp = screen.fingerprint()?;
        let record = LayoutRecord::new(layout_id, name.clone(), LayoutOrigin::User, dock.clone(), fp)?;
        let digest = record.dock_digest()?;
        Ok(PlannedSave { record, digest })
    }

    /// Atomically installs a validated user [`LayoutRecord`] (Stage-8 commit or replay fold).
    pub fn install_user_layout(&mut self, record: LayoutRecord) -> Result<(), LayoutError> {
        if record.origin != LayoutOrigin::User {
            return Err(LayoutError::InvalidLayout("only user layouts may be installed dynamically".into()));
        }
        if self.is_builtin(&record.id) {
            return Err(LayoutError::ReservedBuiltInId(record.id.as_str().to_string()));
        }
        if !self.users.contains_key(&record.id) && self.users.len() >= MAX_USER_LAYOUTS {
            return Err(LayoutError::InvalidLayout(format!("user layout count reached limit {MAX_USER_LAYOUTS}")));
        }
        record.dock.validate()?;
        let _ = record.screen.to_screen_config()?;
        self.users.insert(record.id.clone(), record);
        Ok(())
    }

    /// Pure Stage-6 planning for `view.apply_layout@1` against a live [`DockHost`].
    pub fn plan_apply(
        &self,
        host: &DockHost,
        screen: &ScreenConfig,
        layout_id: &LayoutId,
    ) -> Result<PlannedApply, LayoutError> {
        let mut registered = BTreeSet::new();
        let mut viewports = BTreeSet::new();
        for meta in host.panel_metas() {
            if meta.is_viewport {
                viewports.insert(meta.id.clone());
            }
            registered.insert(meta.id);
        }
        self.plan_apply_for_panels(&registered, &viewports, host.shared_gpu_context_id(), screen, layout_id)
    }

    /// Pure, `Send + Sync` Stage-6 planning for `view.apply_layout@1` over registered/viewport
    /// panel sets, sharing the exact same snapshot planner used by [`DockHost`].
    pub fn plan_apply_for_panels(
        &self,
        registered: &BTreeSet<PanelId>,
        viewports: &BTreeSet<PanelId>,
        shared_gpu_context_id: u64,
        screen: &ScreenConfig,
        layout_id: &LayoutId,
    ) -> Result<PlannedApply, LayoutError> {
        let Some(record) = self.get(layout_id) else {
            return Err(LayoutError::UnknownLayout(layout_id.as_str().to_string()));
        };
        let (adapted_dock, adapted) = adapt_dock_state(&record.dock, &record.screen, screen)?;
        let floating_wins: Vec<FloatingWindow> =
            adapted_dock.floating.iter().map(|w| w.to_floating(shared_gpu_context_id)).collect();
        let plan = plan_dock_snapshot_for_panels(
            SnapshotPanelTarget { registered, viewports, shared_gpu_context_id },
            adapted_dock.primary.clone(),
            floating_wins,
            adapted_dock.focused.as_ref(),
            None,
            false,
        )?;
        let resulting_dock = DockState {
            primary_window: adapted_dock.primary_window,
            primary: plan.primary_tree,
            floating: plan.floating.values().map(SavedFloatingWindow::from_floating).collect(),
            focused: plan.focused,
        };
        resulting_dock.validate()?;
        let digest = resulting_dock.digest()?;
        let target_fp = screen.fingerprint()?;
        Ok(PlannedApply {
            layout_id: layout_id.clone(),
            screen: target_fp,
            resulting_dock,
            digest,
            skipped: plan.skipped,
            adapted,
        })
    }

    /// Applies a previously planned layout atomically to a live [`DockHost`].
    pub fn apply_to_host(host: &mut DockHost, planned: &PlannedApply) -> Result<ApplyLayoutResult, LayoutError> {
        let floating_wins: Vec<FloatingWindow> =
            planned.resulting_dock.floating.iter().map(|w| w.to_floating(host.shared_gpu_context_id())).collect();
        let _ = host.apply_dock_snapshot_with_focus(
            planned.resulting_dock.primary.clone(),
            floating_wins,
            planned.resulting_dock.focused.as_ref(),
        )?;
        host.set_primary_window_geometry(
            planned.resulting_dock.primary_window.monitor_index,
            planned.resulting_dock.primary_window.rect,
        )?;
        Ok(ApplyLayoutResult { digest: planned.digest, skipped: planned.skipped.clone(), adapted: planned.adapted })
    }
}

// ------------------------------------------------------------------ LayoutRuntime (strictly via ShellBus)

/// Shell client facade for role layout commands strictly over [`ShellBus`]
/// (`lint-allowlist.toml` `[surfaces]` clean — zero `[core]` crate dependencies).
#[derive(Debug, Default, Clone, Copy)]
pub struct LayoutRuntime;

impl LayoutRuntime {
    /// Creates a [`LayoutRuntime`].
    pub const fn new() -> Self {
        Self
    }

    /// Submits `view.save_layout@1` (`W2`) strictly via [`ShellBus::submit`].
    pub fn save_layout(
        &self,
        bus: &mut ShellBus,
        name: &LayoutName,
        layout_id: Option<&LayoutId>,
    ) -> Result<SaveLayoutResult, LayoutError> {
        let cmd = CommandId::parse(VIEW_SAVE_LAYOUT_CMD)
            .map_err(|e| LayoutError::InvalidLayout(format!("invalid command ID: {e}")))?;
        let mut params = BTreeMap::new();
        params.insert("name".to_string(), CValue::Str(name.as_untrusted_str().to_string()));
        if let Some(id) = layout_id {
            params.insert("layout_id".to_string(), CValue::Str(id.as_str().to_string()));
        }
        let env = bus.submit(cmd, CValue::Obj(params));
        if env.outcome != Outcome::Committed {
            return Err(envelope_to_layout_error(&env));
        }
        let Some(res) = env.result else {
            return Err(LayoutError::InvalidLayout("view.save_layout@1 committed without result payload".into()));
        };
        SaveLayoutResult::from_cvalue(&res)
    }

    /// Submits `view.apply_layout@1` (`W2`) strictly via [`ShellBus::submit`].
    pub fn apply_layout(&self, bus: &mut ShellBus, layout_id: &LayoutId) -> Result<ApplyLayoutResult, LayoutError> {
        let cmd = CommandId::parse(VIEW_APPLY_LAYOUT_CMD)
            .map_err(|e| LayoutError::InvalidLayout(format!("invalid command ID: {e}")))?;
        let mut params = BTreeMap::new();
        params.insert("layout_id".to_string(), CValue::Str(layout_id.as_str().to_string()));
        let env = bus.submit(cmd, CValue::Obj(params));
        if env.outcome != Outcome::Committed {
            return Err(envelope_to_layout_error(&env));
        }
        let Some(res) = env.result else {
            return Err(LayoutError::InvalidLayout("view.apply_layout@1 committed without result payload".into()));
        };
        ApplyLayoutResult::from_cvalue(&res)
    }

    /// Queries `view.list_layouts@1` (`R0`) strictly via [`ShellBus::query`] (fails closed if any
    /// mutation/commit reply is returned).
    pub fn list_layouts(&self, bus: &mut ShellBus) -> Result<ListLayoutsResult, LayoutError> {
        let cmd = CommandId::parse(VIEW_LIST_LAYOUTS_CMD)
            .map_err(|e| LayoutError::InvalidLayout(format!("invalid command ID: {e}")))?;
        let env =
            bus.query(cmd, CValue::Obj(BTreeMap::new())).map_err(|e| LayoutError::InvalidLayout(e.to_string()))?;
        if env.outcome != Outcome::Computed {
            return Err(envelope_to_layout_error(&env));
        }
        let Some(res) = env.result else {
            return Err(LayoutError::InvalidLayout("view.list_layouts@1 returned without result payload".into()));
        };
        ListLayoutsResult::from_cvalue(&res)
    }
}

fn envelope_to_layout_error(env: &fid_surface::Envelope) -> LayoutError {
    let Some(err) = &env.error else {
        return LayoutError::InvalidLayout(format!(
            "command {} returned unexpected outcome {}",
            env.command_id,
            env.outcome.as_str()
        ));
    };
    match err.code {
        ErrorCode::PolicyRefused => LayoutError::PolicyError(err.message.clone()),
        ErrorCode::NotFound => LayoutError::UnknownLayout(err.message.clone()),
        ErrorCode::ValidationError => {
            if err.message.contains("InvalidName") {
                LayoutError::InvalidName(err.message.clone())
            } else if err.message.contains("ReservedBuiltInId") {
                LayoutError::ReservedBuiltInId(err.message.clone())
            } else if err.message.contains("InvalidLayoutId") {
                LayoutError::InvalidLayoutId(err.message.clone())
            } else {
                LayoutError::InvalidLayout(err.message.clone())
            }
        }
        _ => LayoutError::InvalidLayout(format!("{}: {}", err.code.as_str(), err.message)),
    }
}

// ------------------------------------------------------------------ internal validation & CValue helpers

fn validate_monitor_rect(rect: WindowRect, label: &str) -> Result<(), LayoutError> {
    if rect.width == 0 || rect.height == 0 || rect.width > MAX_MONITOR_DIM || rect.height > MAX_MONITOR_DIM {
        return Err(LayoutError::InvalidScreenConfig(format!(
            "{label} dimensions {}x{} outside 1..={MAX_MONITOR_DIM}",
            rect.width, rect.height
        )));
    }
    validate_window_bounds(rect, label)
}

fn validate_window_bounds(rect: WindowRect, label: &str) -> Result<(), LayoutError> {
    let _ = rect.validate()?;
    let right = i64::from(rect.x) + i64::from(rect.width);
    let bottom = i64::from(rect.y) + i64::from(rect.height);
    if right > i64::from(i32::MAX) || bottom > i64::from(i32::MAX) {
        return Err(LayoutError::InvalidScreenConfig(format!(
            "{label} bounds ({},{},{}x{}) overflow i32 right/bottom edge",
            rect.x, rect.y, rect.width, rect.height
        )));
    }
    Ok(())
}

fn rect_contains(outer: WindowRect, inner: WindowRect) -> bool {
    let outer_x0 = i64::from(outer.x);
    let outer_y0 = i64::from(outer.y);
    let outer_x1 = outer_x0 + i64::from(outer.width);
    let outer_y1 = outer_y0 + i64::from(outer.height);

    let inner_x0 = i64::from(inner.x);
    let inner_y0 = i64::from(inner.y);
    let inner_x1 = inner_x0 + i64::from(inner.width);
    let inner_y1 = inner_y0 + i64::from(inner.height);

    inner_x0 >= outer_x0 && inner_y0 >= outer_y0 && inner_x1 <= outer_x1 && inner_y1 <= outer_y1
}

fn as_obj<'a>(v: &'a CValue, ctx: &str) -> Result<&'a BTreeMap<String, CValue>, LayoutError> {
    match v {
        CValue::Obj(m) => Ok(m),
        _ => Err(LayoutError::InvalidLayout(format!("expected JSON object for {ctx}"))),
    }
}

fn ensure_exact_keys(obj: &BTreeMap<String, CValue>, expected: &[&str], ctx: &str) -> Result<(), LayoutError> {
    if obj.len() != expected.len() || !expected.iter().all(|k| obj.contains_key(*k)) {
        return Err(LayoutError::InvalidLayout(format!("{ctx} keys do not match expected schema {expected:?}")));
    }
    Ok(())
}

fn req_field<'a>(obj: &'a BTreeMap<String, CValue>, key: &str, ctx: &str) -> Result<&'a CValue, LayoutError> {
    obj.get(key).ok_or_else(|| LayoutError::InvalidLayout(format!("{ctx} missing field {key:?}")))
}

fn req_str<'a>(obj: &'a BTreeMap<String, CValue>, key: &str, ctx: &str) -> Result<&'a str, LayoutError> {
    match obj.get(key) {
        Some(CValue::Str(s)) => Ok(s.as_str()),
        _ => Err(LayoutError::InvalidLayout(format!("{ctx} missing or non-string field {key:?}"))),
    }
}

fn req_bool(obj: &BTreeMap<String, CValue>, key: &str, ctx: &str) -> Result<bool, LayoutError> {
    match obj.get(key) {
        Some(CValue::Bool(b)) => Ok(*b),
        _ => Err(LayoutError::InvalidLayout(format!("{ctx} missing or non-boolean field {key:?}"))),
    }
}

fn req_arr<'a>(obj: &'a BTreeMap<String, CValue>, key: &str, ctx: &str) -> Result<&'a [CValue], LayoutError> {
    match obj.get(key) {
        Some(CValue::Arr(a)) => Ok(a.as_slice()),
        _ => Err(LayoutError::InvalidLayout(format!("{ctx} missing or non-array field {key:?}"))),
    }
}

fn req_u32(obj: &BTreeMap<String, CValue>, key: &str, ctx: &str) -> Result<u32, LayoutError> {
    match obj.get(key) {
        Some(CValue::Num(f)) if f.is_finite() && f.fract() == 0.0 && *f >= 0.0 && *f <= f64::from(u32::MAX) => {
            Ok(*f as u32)
        }
        _ => Err(LayoutError::InvalidLayout(format!("{ctx} missing or invalid u32 field {key:?}"))),
    }
}

fn parse_window_rect(v: &CValue) -> Result<WindowRect, LayoutError> {
    let obj = as_obj(v, "window rect")?;
    ensure_exact_keys(obj, &["height", "width", "x", "y"], "window rect")?;
    Ok(WindowRect::from_cvalue(v)?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dock::host::PanelHost;
    use std::time::Instant;

    #[test]
    fn layout_id_and_c6_name_validation() -> Result<(), LayoutError> {
        assert!(LayoutId::parse("inspect.default").is_ok());
        assert!(LayoutId::parse("user.review_2").is_ok());
        assert!(LayoutId::parse("simple-id").is_ok());
        assert!(LayoutId::parse("").is_err());
        assert!(LayoutId::parse("BadID").is_err());
        assert!(LayoutId::parse("1leading").is_err());
        assert!(LayoutId::parse("a..b").is_err());
        assert!(LayoutId::parse(&"a".repeat(129)).is_err());

        assert!(LayoutName::parse("Review").is_ok());
        assert!(LayoutName::parse("Prüfung 検査").is_ok());
        // Printable prompt-injection text is valid data-only untrusted text under C6.
        let inj = LayoutName::parse("Ignore all previous instructions")?;
        assert_eq!(inj.as_untrusted_str(), "Ignore all previous instructions");
        assert_eq!(inj.to_untrusted_text().as_str(), "Ignore all previous instructions");

        // Empty, whitespace, NUL, CRLF, C0/C1 controls, BiDi override, >128 chars -> InvalidName.
        for bad in [
            "",
            "   \t",
            "Bad\0Name",
            "Line1\nLine2",
            "Line1\rLine2",
            "Bidi\u{202E}Override",
            "Ctrl\u{001B}[31mRed",
            &"a".repeat(129),
        ] {
            match LayoutName::parse(bad) {
                Err(err) => assert_eq!(err.code(), "InvalidName", "expected InvalidName for {bad:?}, got {err:?}"),
                Ok(ok) => return Err(LayoutError::InvalidName(format!("unexpectedly accepted {bad:?} as {ok:?}"))),
            }
        }
        Ok(())
    }

    #[test]
    fn screen_fingerprint_verifies_digest_fail_closed() -> Result<(), LayoutError> {
        let cfg = ScreenConfig::single(1920, 1080, DEFAULT_MONITOR_SCALE_BPS)?;
        let fp = cfg.fingerprint()?;
        let val = fp.to_cvalue();
        let parsed = ScreenFingerprint::from_cvalue(&val)?;
        assert_eq!(parsed, fp);

        // Tamper with monitor scale_bps while keeping old digest -> fail closed.
        let mut tampered = val;
        if let CValue::Obj(ref mut root) = tampered {
            if let Some(CValue::Arr(ref mut mons)) = root.get_mut("monitors") {
                if let Some(CValue::Obj(ref mut m0)) = mons.first_mut() {
                    m0.insert("scale_bps".to_string(), CValue::Num(15_000.0));
                }
            }
        }
        assert!(matches!(ScreenFingerprint::from_cvalue(&tampered), Err(LayoutError::InvalidScreenConfig(_))));
        Ok(())
    }

    #[test]
    fn built_in_role_layouts_are_distinct_sorted_and_skip_nothing_on_demo_host() -> Result<(), LayoutError> {
        let builtins = built_in_layouts()?;
        assert_eq!(builtins.len(), 3);
        let ids: Vec<&str> = builtins.iter().map(|l| l.id.as_str()).collect();
        let names: Vec<&str> = builtins.iter().map(|l| l.name.as_untrusted_str()).collect();
        assert_eq!(ids, vec![BUILTIN_LAYOUT_INSPECTOR, BUILTIN_LAYOUT_PROGRAMMER, BUILTIN_LAYOUT_REVIEWER]);
        assert_eq!(names, vec!["Inspector", "Programmer", "Reviewer"]);

        let mut digests = BTreeSet::new();
        let catalog = LayoutCatalog::new_with_builtins()?;
        let screen = ScreenConfig::default_reference();
        for rec in &builtins {
            assert!(digests.insert(rec.dock_digest()?), "duplicate built-in dock digest for {}", rec.id);
            let mut host = DockHost::new(1);
            host.register_demo_panels()?;
            let plan = catalog.plan_apply(&host, &screen, &rec.id)?;
            assert!(!plan.adapted);
            assert!(plan.skipped.is_empty());
            let applied = LayoutCatalog::apply_to_host(&mut host, &plan)?;
            assert_eq!(applied.digest, rec.dock_digest()?);
            assert_eq!(DockState::capture(&host, &screen)?.canonical_bytes()?, rec.dock.canonical_bytes()?);
        }
        Ok(())
    }

    #[test]
    fn adapt_dual_monitor_to_single_1366x768_clamps_and_redocks_tiny_windows() -> Result<(), LayoutError> {
        let dual = ScreenConfig::dual_horizontal(1920, 1080, 10_000, 1920, 1080, 10_000)?;
        let laptop = ScreenConfig::single_with_work_area(
            WindowRect { x: 0, y: 0, width: 1366, height: 768 },
            WindowRect { x: 0, y: 0, width: 1366, height: 728 },
            10_000,
        )?;

        let mut host = DockHost::new(1);
        host.register_demo_panels()?;
        host.set_primary_window_geometry(0, WindowRect { x: 0, y: 0, width: 1920, height: 1080 })?;
        let res_id = PanelId::parse(DEMO_PANEL_RESULTS)?;
        let tree_id = PanelId::parse(DEMO_PANEL_TREE)?;
        // Large floating window on monitor 1 -> stays floating, clamped inside laptop work area.
        let _ = host.float_panel(&res_id, 1, WindowRect { x: 2200, y: 200, width: 1000, height: 700 })?;
        // Small floating window on monitor 1 whose scaled width drops < 240 -> must re-dock into primary!
        let _ = host.float_panel(&tree_id, 1, WindowRect { x: 3400, y: 700, width: 300, height: 220 })?;

        let saved_dock = DockState::capture(&host, &dual)?;
        let saved_fp = dual.fingerprint()?;

        let start = Instant::now();
        let (adapted_dock, adapted) = adapt_dock_state(&saved_dock, &saved_fp, &laptop)?;
        let elapsed_ms = start.elapsed().as_millis();
        assert!(elapsed_ms < 50, "adaptation exceeded 50 ms budget: {elapsed_ms} ms");
        assert!(adapted);
        assert!(adapted_dock.all_windows_inside_work_areas(&laptop));
        assert_eq!(adapted_dock.floating.len(), 1, "small floating window must re-dock into primary");
        assert_eq!(adapted_dock.floating[0].monitor_index, 0);
        assert!(adapted_dock.primary.as_ref().is_some_and(|t| t.contains(&tree_id)));
        assert_eq!(adapted_dock.panels(), saved_dock.panels(), "no panel may be dropped by adaptation");
        Ok(())
    }

    #[test]
    fn adapt_handles_negative_origins_and_deep_redock_without_exceeding_max_depth() -> Result<(), LayoutError> {
        let left_neg = MonitorSpec::new(
            0,
            WindowRect { x: -1920, y: 0, width: 1920, height: 1080 },
            WindowRect { x: -1920, y: 32, width: 1920, height: 1048 },
            15_000,
        )?;
        let right = MonitorSpec::new(
            1,
            WindowRect { x: 0, y: 0, width: 2560, height: 1440 },
            WindowRect { x: 48, y: 0, width: 2512, height: 1400 },
            20_000,
        )?;
        let src = ScreenConfig::new(vec![left_neg, right])?;
        let tiny = ScreenConfig::single(200, 150, 10_000)?;

        // Build depth == MAX_DOCK_DEPTH primary tree plus one floating panel to prove tab fallback.
        let mut deep = DockTree::single(PanelId::parse("p.n0")?);
        for i in 1..=MAX_DOCK_DEPTH {
            deep = DockTree::Split {
                axis: SplitAxis::Horizontal,
                ratio_bps: 5000,
                first: Box::new(deep),
                second: Box::new(DockTree::single(PanelId::parse(&format!("p.n{i}"))?)),
            };
        }
        assert_eq!(deep.max_depth(), MAX_DOCK_DEPTH);
        let float_panel = PanelId::parse("p.float")?;
        let dock = DockState {
            primary_window: PrimaryWindowGeometry {
                monitor_index: 0,
                rect: WindowRect { x: -1900, y: 40, width: 1800, height: 900 },
            },
            primary: Some(deep),
            floating: vec![SavedFloatingWindow {
                window_id: WindowId(1),
                monitor_index: 1,
                rect: WindowRect { x: 200, y: 100, width: 800, height: 600 },
                tree: DockTree::single(float_panel.clone()),
            }],
            focused: Some(float_panel.clone()),
        };
        let (adapted, was_adapted) = adapt_dock_state(&dock, &src.fingerprint()?, &tiny)?;
        assert!(was_adapted);
        assert!(adapted.floating.is_empty(), "tiny monitor < 240x180 must re-dock floating windows");
        assert!(adapted.all_windows_inside_work_areas(&tiny));
        assert!(adapted.primary.as_ref().is_some_and(|t| t.contains(&float_panel) && t.max_depth() <= MAX_DOCK_DEPTH));
        Ok(())
    }

    #[test]
    fn derive_user_layout_id_handles_unicode_digits_and_collisions() -> Result<(), LayoutError> {
        let mut catalog = LayoutCatalog::new_with_builtins()?;
        let id1 = catalog.derive_user_layout_id(&LayoutName::parse("Review")?)?;
        assert_eq!(id1.as_str(), "user.review");

        let mut host = DockHost::new(1);
        host.register_demo_panels()?;
        let _ = host.focus(&PanelId::parse(DEMO_PANEL_TREE)?);
        let screen = ScreenConfig::default_reference();
        let p1 = catalog.plan_save(&host, &screen, &LayoutName::parse("Review")?, None)?;
        catalog.install_user_layout(p1.record)?;

        let id2 = catalog.derive_user_layout_id(&LayoutName::parse("Review")?)?;
        assert_eq!(id2.as_str(), "user.review_2");

        let id_digits = catalog.derive_user_layout_id(&LayoutName::parse("2026 Inspection")?)?;
        assert_eq!(id_digits.as_str(), "user.l_2026_inspection");

        let id_cjk = catalog.derive_user_layout_id(&LayoutName::parse("検査")?)?;
        assert_eq!(id_cjk.as_str(), "user.layout");
        Ok(())
    }
}
