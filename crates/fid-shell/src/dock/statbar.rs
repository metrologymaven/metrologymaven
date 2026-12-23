//! Status bar as provenance strip (spec leaf `VIZ.SHELL.DOCK.STATBAR`).
//!
//! Displays authoritative, read-only session and renderer provenance at all times while a project
//! is open (`REQ-VIZ.SHELL.DOCK.STATBAR-001`):
//! - kernel manifest digest (12 lowercase hex prefix; full wire digest on hover & accessible
//!   description; full 64-hex digest on clipboard copy, `REQ-003`, `AC-4`);
//! - registry manifest digest (12-hex prefix; full hover/copy/accessible description);
//! - journal head digest (12-hex prefix; full hover/copy/accessible description; refreshed within
//!   one frame of a commit event bypassing the counts throttle, `REQ-004`, `AC-1`);
//! - active display units (`I18N.UNITS` plain-data contract, never altering stored SI values);
//! - renderer capability tier (`T0`..`T3` + sanitized backend/adapter/driver details);
//! - displayed vs. total points and triangles with a non-color LOD reduced marker when drawing is
//!   budget-limited, locale-grouped via [`UiNumber::Count`], both numbers in the accessible name,
//!   and refreshed at most every `250 ms` (`<= 4 Hz`, `REQ-002`, `REQ-004`, `AC-2`);
//! - recording indicator slot driven purely by plain data from `VIZ.CAPTURE.REC`, never hidden
//!   while recording is active (persisting as a floating chip when the bar is hidden or Focus Mode
//!   is active, `REQ-005`, `AC-3`).
//!
//! # Invariants (`CONSTITUTION §8; C1; C2; C3; C6`)
//! - Reads strictly from `R0` queries ([`ShellBus::query`]) or published data; never computes or
//!   alters metrology values of record.
//! - Missing, unattested (`NO_KERNEL_MANIFEST`), corrupt, or errored sources immediately clear the
//!   affected field to `None` and render localized `"unavailable"` text — **never stale values**.
//! - Zero `Duration::from_*`, zero `Instant::now()`, zero literal colors, zero literal UI strings,
//!   zero `unsafe`, zero panics/`unwrap`/`expect`, `BTreeMap`/`BTreeSet` only, `wasm32`-clean.

#![deny(clippy::todo, clippy::unimplemented, clippy::unreachable)]

use crate::a11y::{AxBounds, AxNodeSpec, AxRole, AxTreeBuilder, LiveRegion, WidgetId};
use crate::bus::ShellBus;
use crate::error::{AxTreeError, DockError};
use crate::focus::{FocusModeState, HudChip};
use crate::panel::{sanitize_untrusted_text, DockArea, MessageId, PanelDecl, PanelId, PanelUi, UiNode, UiStyleToken};
use crate::theme::{Args, LocalizedText, PanelScaleContext, ThemeId, UiNumber, UiText, SETTINGS_LIST_VALUES_CMD};
use fid_canon::CValue;
pub use fid_render::frame::graph::Backend as RenderBackend;
pub use fid_render::frame::tier::{CapabilityTier, PointRasterPath, PrimitiveCounts, RenderInfo, TransparencyPath};
use fid_surface::Outcome;
use fid_types::{CommandId, Digest};
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, PoisonError};

/// Opt-in [`PanelId`] for registering the status bar as a panel (`StatusBar::panel_decl`).
pub const STATBAR_PANEL_ID: &str = "viz.status_bar";
/// Stable shell chrome container [`WidgetId`] (`DockHost::build_ax_tree_with_l10n`, `export.rs`).
pub const STATBAR_CHROME_ID: &str = "shell.status_bar";
/// Minimum interval in milliseconds between primitive-counts refreshes (`REQ-004`, `<= 4 Hz`).
/// Stored as integer `u64` ms (zero `Duration::from_*`, passing `theme_no_literal_styles`).
pub const COUNTS_REFRESH_INTERVAL_MS: u64 = 250;
/// Number of lowercase hex characters shown in visible digest prefixes (`REQ-003`).
pub const SHORT_DIGEST_HEX_LEN: usize = 12;
/// Authoritative `R0` query command ID for renderer tier & primitive counts (`VIZ.RENDER.FRAME.TIER`).
pub const VIEW_GET_RENDER_INFO_CMD: &str = "view.get_render_info@1";
/// Authoritative `R0` query command ID for registry manifest digest (`CORE.REG.MAN`).
pub const REGISTRY_SHOW_MANIFEST_CMD: &str = "registry.show_manifest@1";
/// Workspace-wide sentinel hex (`SHA-256(b"")`, `fid_journal::NO_KERNEL_MANIFEST`) denoting an
/// unattested kernel manifest — treated as unavailable so provenance is never spoofed.
pub const NO_KERNEL_MANIFEST_HEX: &str = "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855";
/// Minimum logical height for an active recording indicator chip (`VIZ.CAPTURE.REC.INDIC`:
/// `>= 24 px` scaling up at `125%..=200%`, never shrinking below `24 px`, `>= 44 px` in `floor`).
pub const RECORDING_CHIP_MIN_LOGICAL_PX: f64 = 24.0;
/// Maximum retained entries in [`MemoryClipboard`].
pub const MAX_CLIPBOARD_HISTORY: usize = 64;
/// Maximum safe IEEE-754 integer for canonical JSON `CValue::Num` (`2^53 - 1`).
const MAX_SAFE_JSON_U64: u64 = (1u64 << 53) - 1;

// Catalog message IDs (synced across `theme/l10n.rs` and `fixtures/viz/l10n/make_fixtures.py`).
const MSG_PANEL_TITLE: &str = "panel.viz.status_bar.title";
const MSG_BAR_TITLE: &str = "shell.status_bar.title";
const MSG_NO_PROJECT: &str = "shell.status_bar.no_project";
const MSG_KERNEL: &str = "shell.status_bar.kernel";
const MSG_KERNEL_DESC: &str = "shell.status_bar.kernel_desc";
const MSG_KERNEL_UNAVAILABLE: &str = "shell.status_bar.kernel_unavailable";
const MSG_MANIFEST: &str = "shell.status_bar.manifest";
const MSG_MANIFEST_DESC: &str = "shell.status_bar.manifest_desc";
const MSG_MANIFEST_UNAVAILABLE: &str = "shell.status_bar.manifest_unavailable";
const MSG_HEAD: &str = "shell.status_bar.head";
const MSG_HEAD_DESC: &str = "shell.status_bar.head_desc";
const MSG_HEAD_UNAVAILABLE: &str = "shell.status_bar.head_unavailable";
const MSG_UNITS: &str = "shell.status_bar.units";
const MSG_UNITS_UNAVAILABLE: &str = "shell.status_bar.units_unavailable";
const MSG_TIER: &str = "shell.status_bar.tier";
const MSG_TIER_DEGRADED: &str = "shell.status_bar.tier_degraded";
const MSG_TIER_DESC: &str = "shell.status_bar.tier_desc";
const MSG_TIER_UNAVAILABLE: &str = "shell.status_bar.tier_unavailable";
const MSG_PTS: &str = "shell.status_bar.counts_pts";
const MSG_PTS_REDUCED: &str = "shell.status_bar.counts_pts_reduced";
const MSG_PTS_UNAVAILABLE: &str = "shell.status_bar.counts_pts_unavailable";
const MSG_TRIS: &str = "shell.status_bar.counts_tris";
const MSG_TRIS_REDUCED: &str = "shell.status_bar.counts_tris_reduced";
const MSG_TRIS_UNAVAILABLE: &str = "shell.status_bar.counts_tris_unavailable";
const MSG_REC_ACTIVE: &str = "shell.status_bar.recording_active";
const MSG_REC_DESC: &str = "shell.status_bar.recording_desc";
const MSG_REC_IDLE: &str = "shell.status_bar.recording_idle";
const MSG_REC_STARTED: &str = "shell.status_bar.recording_started";
const MSG_REC_STOPPED: &str = "shell.status_bar.recording_stopped";

// ------------------------------------------------------------------ Digest Formatting Helpers

/// Returns `true` when `digest` equals the unattested kernel manifest sentinel
/// (`SHA-256(b"")`, `fid_journal::NO_KERNEL_MANIFEST`).
pub fn is_unattested_kernel_digest(digest: &Digest) -> bool {
    digest.hex() == NO_KERNEL_MANIFEST_HEX
}

/// Returns the first 12 lowercase hex characters of `digest` (`REQ-003`).
///
/// Slices `digest.hex()` (never `"sha256:..."` and never `#`-prefixed).
pub fn short_digest(digest: &Digest) -> &str {
    let hex = digest.hex();
    let end = SHORT_DIGEST_HEX_LEN.min(hex.len());
    &hex[..end]
}

/// Returns the exact 64-character lowercase hex digest placed on the clipboard (`AC-4`).
pub fn clipboard_digest(digest: &Digest) -> &str {
    digest.hex()
}

/// Returns the canonical wire digest (`"sha256:<64-hex>"`) exposed on hover and in accessible
/// descriptions (`REQ-003`).
pub fn wire_digest(digest: &Digest) -> &str {
    digest.as_str()
}

// ------------------------------------------------------------------ Plain-Data Contracts

/// Angle display style aligned with `I18N.UNITS` (`units.angle_style`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum AngleStyle {
    #[default]
    Decimal,
    Dms,
}

impl AngleStyle {
    /// Canonical lowercase wire string.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Decimal => "decimal",
            Self::Dms => "dms",
        }
    }

    /// Parses `"decimal"` or `"dms"`.
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim() {
            "decimal" => Some(Self::Decimal),
            "dms" => Some(Self::Dms),
            _ => None,
        }
    }
}

/// Active display-unit summary read from `I18N.UNITS` settings or [`crate::palette::DisplayUnitPrefs`].
///
/// Pure display metadata; never computes or alters stored SI values (`CONSTITUTION §4`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DisplayUnits {
    pub length: String,
    pub small_length: String,
    pub angle: String,
    pub angle_style: AngleStyle,
}

impl DisplayUnits {
    /// Constructs a sanitized [`DisplayUnits`] record.
    pub fn new(
        length: impl AsRef<str>,
        small_length: impl AsRef<str>,
        angle: impl AsRef<str>,
        angle_style: AngleStyle,
    ) -> Self {
        Self {
            length: sanitize_untrusted_text(length.as_ref().trim()),
            small_length: sanitize_untrusted_text(small_length.as_ref().trim()),
            angle: sanitize_untrusted_text(angle.as_ref().trim()),
            angle_style,
        }
    }

    /// Standard metric preset (`mm`, `um`, `deg`, `Decimal`).
    pub fn metric_default() -> Self {
        Self::new("mm", "um", "deg", AngleStyle::Decimal)
    }

    /// Standard inch preset (`in`, `thou`, `deg`, `Decimal`).
    pub fn inch_default() -> Self {
        Self::new("in", "thou", "deg", AngleStyle::Decimal)
    }

    /// Adapts [`crate::palette::DisplayUnitPrefs`] into [`DisplayUnits`].
    ///
    /// Returns `None` if `prefs` defines no valid, non-empty, C6-safe length or angle preferences
    /// (so missing or control/bidi-only unit sources render `"unavailable"` rather than guessing).
    pub fn from_prefs(prefs: &crate::palette::DisplayUnitPrefs) -> Option<Self> {
        let len = prefs.get("length").and_then(sanitize_unit_value);
        let small = prefs.get("small_length").and_then(sanitize_unit_value);
        let ang = prefs.get("angle").and_then(sanitize_unit_value);
        if len.is_none() && small.is_none() && ang.is_none() {
            return None;
        }
        let length = len.as_deref().unwrap_or("mm");
        let small_length = small.as_deref().unwrap_or(if length == "in" { "thou" } else { "um" });
        let angle = ang.as_deref().unwrap_or("deg");
        let angle_style = AngleStyle::parse(angle).unwrap_or(AngleStyle::Decimal);
        Some(Self::new(length, small_length, angle, angle_style))
    }

    /// Parses `I18N.UNITS` settings (`units.length`, `units.small_length`, `units.angle`,
    /// `units.angle_style`) from a `settings.list_values@1` canonical [`CValue`] reply.
    ///
    /// Honors `fid-store`'s `"source_scope"` (with fallback to `"scope"` / `"source"`) precedence
    /// (`project > user > machine > default`), rejects whitespace or C6-forbidden-only values, and
    /// returns `None` when no valid `units.*` settings are present.
    pub fn from_settings_rows(result: &CValue) -> Option<Self> {
        let rows = match result {
            CValue::Arr(items) => items.as_slice(),
            CValue::Obj(map) => match map.get("values").or_else(|| map.get("settings")) {
                Some(CValue::Arr(items)) => items.as_slice(),
                _ => return None,
            },
            _ => return None,
        };

        // Rank scopes so `project > user > machine > default` if multiple rows exist.
        let scope_rank = |scope: Option<&str>| -> u8 {
            match scope {
                Some("project") => 4,
                Some("user") => 3,
                Some("machine") => 2,
                Some("default") => 1,
                _ => 0,
            }
        };

        let mut best: BTreeMap<&str, (u8, String)> = BTreeMap::new();
        for row in rows {
            let CValue::Obj(obj) = row else { continue };
            let Some(CValue::Str(key)) = obj.get("key") else { continue };
            let target_key = match key.as_str() {
                "units.length" => "units.length",
                "units.small_length" => "units.small_length",
                "units.angle" => "units.angle",
                "units.angle_style" => "units.angle_style",
                _ => continue,
            };
            let Some(CValue::Str(val)) = obj.get("value") else { continue };
            let Some(clean) = sanitize_unit_value(val) else {
                continue;
            };
            let scope = match obj.get("source_scope").or_else(|| obj.get("scope")).or_else(|| obj.get("source")) {
                Some(CValue::Str(s)) => Some(s.as_str()),
                _ => None,
            };
            let rank = scope_rank(scope);
            let replace = best.get(target_key).is_none_or(|(prev_rank, _)| rank >= *prev_rank);
            if replace {
                best.insert(target_key, (rank, clean));
            }
        }

        let len = best.get("units.length").map(|(_, v)| v.as_str());
        let small = best.get("units.small_length").map(|(_, v)| v.as_str());
        let ang = best.get("units.angle").map(|(_, v)| v.as_str());
        let style = best.get("units.angle_style").and_then(|(_, v)| AngleStyle::parse(v));

        if len.is_none() && small.is_none() && ang.is_none() && style.is_none() {
            return None;
        }
        let length = len.unwrap_or("mm");
        let small_length = small.unwrap_or(if length == "in" { "thou" } else { "um" });
        let angle = ang.unwrap_or("deg");
        let angle_style = style.unwrap_or_else(|| AngleStyle::parse(angle).unwrap_or(AngleStyle::Decimal));
        Some(Self::new(length, small_length, angle, angle_style))
    }

    /// Compact ASCII-clean, C6-sanitized display summary (for example `"mm / deg"` or `"in / dms"`).
    pub fn compact_label(&self) -> String {
        let len = sanitize_untrusted_text(self.length.trim());
        let ang = match self.angle_style {
            AngleStyle::Dms => "dms".to_string(),
            AngleStyle::Decimal => sanitize_untrusted_text(self.angle.trim()),
        };
        match (len.is_empty(), ang.is_empty()) {
            (false, false) => format!("{len} / {ang}"),
            (false, true) => len,
            (true, false) => ang,
            (true, true) => String::new(),
        }
    }
}

/// Displayed versus total point and triangle counts (`VIZ.RENDER.FRAME.TIER`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PrimitiveCountSnapshot {
    pub points: PrimitiveCounts,
    pub triangles: PrimitiveCounts,
}

impl PrimitiveCountSnapshot {
    /// Constructs a validated snapshot from `points` and `triangles`, failing closed (`None`) on
    /// corrupt inputs where `displayed > total`.
    pub const fn try_new(points: PrimitiveCounts, triangles: PrimitiveCounts) -> Option<Self> {
        if points.displayed > points.total || triangles.displayed > triangles.total {
            None
        } else {
            Some(Self { points, triangles })
        }
    }

    /// Extracts validated primitive counts from [`RenderInfo`], returning `None` if `displayed > total`.
    pub const fn try_from_render_info(info: &RenderInfo) -> Option<Self> {
        Self::try_new(info.points, info.triangles)
    }

    /// Returns `true` when both point and triangle counts satisfy `displayed <= total`.
    pub const fn is_consistent(&self) -> bool {
        self.points.displayed <= self.points.total && self.triangles.displayed <= self.triangles.total
    }

    /// Whether the point LOD budget limited drawing (`points.displayed < points.total`).
    pub const fn is_points_reduced(&self) -> bool {
        self.points.displayed < self.points.total
    }

    /// Whether the triangle LOD budget limited drawing (`triangles.displayed < triangles.total`).
    pub const fn is_triangles_reduced(&self) -> bool {
        self.triangles.displayed < self.triangles.total
    }

    /// Whether either points or triangles are LOD-reduced (`REQ-002`).
    pub const fn is_reduced(&self) -> bool {
        self.is_points_reduced() || self.is_triangles_reduced()
    }
}

/// Plain-data recording indicator state supplied by `VIZ.CAPTURE.REC` (`REQ-005`, `NODE.md` Design).
///
/// `fid-shell` has zero dependency on `fid-capture`; the capture crate pushes this plain struct
/// through the status-bar host slot.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RecIndicator {
    pub active: bool,
    pub recording_id: Option<String>,
    pub elapsed_secs: u64,
    pub mandated: bool,
}

impl RecIndicator {
    /// Inactive recording indicator.
    pub fn idle() -> Self {
        Self::default()
    }

    /// Active recording indicator with C6-sanitized optional `recording_id`.
    pub fn active(recording_id: impl AsRef<str>, elapsed_secs: u64, mandated: bool) -> Self {
        let clean_id = sanitize_untrusted_text(recording_id.as_ref().trim());
        let id = if clean_id.is_empty() { None } else { Some(clean_id) };
        Self { active: true, recording_id: id, elapsed_secs, mandated }
    }

    /// Formats `elapsed_secs` deterministically as `HH:MM:SS` using pure `u64` arithmetic
    /// (zero overflow even at `u64::MAX`).
    pub fn elapsed_hms(&self) -> String {
        let hours = self.elapsed_secs / 3600;
        let mins = (self.elapsed_secs % 3600) / 60;
        let secs = self.elapsed_secs % 60;
        format!("{hours:02}:{mins:02}:{secs:02}")
    }
}

/// Authoritative journal-head commit event payload (`REQ-004`, `AC-1`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JournalHeadEvent {
    pub head: Digest,
    pub kernel_digest: Option<Digest>,
    pub manifest_digest: Option<Digest>,
    pub branch: Option<String>,
    pub seq: Option<u64>,
}

/// Read-only renderer metadata from [`RenderInfo`] exposed on hover and in accessible description.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RenderSourceDetail {
    pub backend: String,
    pub adapter: String,
    pub driver: String,
    pub point_raster: PointRasterPath,
    pub transparency: TransparencyPath,
    /// `true` when running on degraded tiers (`T2`/`T3`) or [`RenderBackend::Software`].
    pub degraded: bool,
}

impl RenderSourceDetail {
    /// Builds a C6-sanitized detail record from [`RenderInfo`].
    pub fn from_render_info(info: &RenderInfo) -> Self {
        let degraded =
            matches!(info.tier, CapabilityTier::T2 | CapabilityTier::T3) || info.backend == RenderBackend::Software;
        Self {
            backend: sanitize_untrusted_text(info.backend.as_str()),
            adapter: sanitize_untrusted_text(&info.adapter),
            driver: sanitize_untrusted_text(&info.driver),
            point_raster: info.point_raster,
            transparency: info.transparency,
            degraded,
        }
    }
}

/// Authoritative status-bar provenance model (`spec/viz/shell/dock/statbar/NODE.md` Design).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct StatusModel {
    pub kernel_digest: Option<Digest>,
    pub manifest_digest: Option<Digest>,
    pub head: Option<Digest>,
    pub units: Option<DisplayUnits>,
    pub tier: Option<CapabilityTier>,
    pub counts: Option<PrimitiveCountSnapshot>,
    pub recording: RecIndicator,
}

/// Layout density/environment mode for the status bar (`Desktop` vs shop-floor `Kiosk`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum StatusBarLayoutMode {
    #[default]
    Desktop,
    Kiosk,
}

/// Effective rendering visibility of the status bar (`REQ-005`, `AC-3`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum StatusBarVisibility {
    /// Full provenance strip is visible.
    FullBar,
    /// Main status bar is hidden (by user or Focus Mode), while active recording persists as an
    /// unsuppressible floating chip (`REQ-005`, `AC-3`).
    FloatingRecordingChip,
    /// Completely hidden (only possible when recording is inactive).
    Hidden,
}

impl StatusBarVisibility {
    /// Canonical lowercase wire label.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::FullBar => "full_bar",
            Self::FloatingRecordingChip => "floating_recording_chip",
            Self::Hidden => "hidden",
        }
    }
}

/// One-shot recording transition announcement emitted once on start and once on stop (never on
/// steady elapsed-time ticks, `VIZ.CAPTURE.REC.INDIC`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum RecordingAnnouncement {
    Started,
    Stopped,
}

/// Closed enum identifying every provenance field rendered by [`StatusBar`] (`REQ-001`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum StatbarField {
    KernelDigest,
    ManifestDigest,
    JournalHead,
    DisplayUnits,
    RenderTier,
    PointsCounts,
    TrianglesCounts,
    RecordingIndicator,
}

impl StatbarField {
    /// All 8 status-bar provenance fields in deterministic display order.
    pub const ALL: [Self; 8] = [
        Self::KernelDigest,
        Self::ManifestDigest,
        Self::JournalHead,
        Self::DisplayUnits,
        Self::RenderTier,
        Self::PointsCounts,
        Self::TrianglesCounts,
        Self::RecordingIndicator,
    ];

    /// Stable widget key segment (`<panel_id>/<key>`).
    pub const fn widget_key(self) -> &'static str {
        match self {
            Self::KernelDigest => "kernel_digest",
            Self::ManifestDigest => "manifest_digest",
            Self::JournalHead => "journal_head",
            Self::DisplayUnits => "display_units",
            Self::RenderTier => "render_tier",
            Self::PointsCounts => "points_counts",
            Self::TrianglesCounts => "triangles_counts",
            Self::RecordingIndicator => "recording_indicator",
        }
    }

    /// Whether this field supports full-digest clipboard copy (`REQ-003`, `AC-4`).
    pub const fn is_copyable(self) -> bool {
        matches!(self, Self::KernelDigest | Self::ManifestDigest | Self::JournalHead)
    }
}

// ------------------------------------------------------------------ Clipboard Sink

/// Toolkit-neutral clipboard sink for copying full 64-hex digests (`REQ-003`, `AC-4`).
pub trait ClipboardSink {
    /// Places `text` onto the clipboard, returning an error message on failure.
    fn copy_text(&mut self, text: &str) -> Result<(), String>;
}

/// In-memory [`ClipboardSink`] for headless testing and deterministic verification.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MemoryClipboard {
    last: Option<String>,
    history: Vec<String>,
}

impl MemoryClipboard {
    /// Creates an empty in-memory clipboard.
    pub fn new() -> Self {
        Self::default()
    }

    /// Most recently copied text, if any.
    pub fn last(&self) -> Option<&str> {
        self.last.as_deref()
    }

    /// Bounded chronological copy history (capped at [`MAX_CLIPBOARD_HISTORY`]).
    pub fn history(&self) -> &[String] {
        &self.history
    }
}

impl ClipboardSink for MemoryClipboard {
    fn copy_text(&mut self, text: &str) -> Result<(), String> {
        let owned = text.to_string();
        self.last = Some(owned.clone());
        if self.history.len() >= MAX_CLIPBOARD_HISTORY {
            let excess = self.history.len() + 1 - MAX_CLIPBOARD_HISTORY;
            self.history.drain(0..excess);
        }
        self.history.push(owned);
        Ok(())
    }
}

// ------------------------------------------------------------------ StatusBar Controller

/// Status bar provenance controller (`VIZ.SHELL.DOCK.STATBAR`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StatusBar {
    model: StatusModel,
    render_detail: Option<RenderSourceDetail>,
    project_open: bool,
    layout_mode: StatusBarLayoutMode,
    brief: bool,
    /// Fields without a source are left out instead of shown as unavailable.
    known_only: bool,
    user_hidden: bool,
    focus_mode_active: bool,
    counts_refresh_interval_ms: u64,
    last_counts_refresh_ms: Option<u64>,
    pending_counts: Option<PrimitiveCountSnapshot>,
    counts_refresh_count: u64,
    render_epoch: u64,
    last_recording_active: bool,
    pending_recording_announcement: Option<RecordingAnnouncement>,
    recording_start_announcements: u64,
    recording_stop_announcements: u64,
}

impl Default for StatusBar {
    fn default() -> Self {
        Self::new()
    }
}

impl StatusBar {
    /// Creates a new status bar with `project_open = true`, all provenance sources unavailable
    /// (zero stale placeholders), recording idle, and the default `250 ms` counts throttle.
    pub fn new() -> Self {
        Self {
            model: StatusModel::default(),
            render_detail: None,
            project_open: true,
            layout_mode: StatusBarLayoutMode::Desktop,
            brief: false,
            known_only: false,
            user_hidden: false,
            focus_mode_active: false,
            counts_refresh_interval_ms: COUNTS_REFRESH_INTERVAL_MS,
            last_counts_refresh_ms: None,
            pending_counts: None,
            counts_refresh_count: 0,
            render_epoch: 0,
            last_recording_active: false,
            pending_recording_announcement: None,
            recording_start_announcements: 0,
            recording_stop_announcements: 0,
        }
    }

    /// Overrides the minimum counts-refresh interval in milliseconds (clamped `>= 1`).
    pub fn with_counts_refresh_interval_ms(mut self, interval_ms: u64) -> Self {
        self.counts_refresh_interval_ms = interval_ms.max(1);
        self
    }

    /// Shows in the bar only what a person acts on: the units, slow graphics, points left
    /// out by the detail budget and a recording. The
    /// panel of [`StatusBar::panel_decl`] and [`StatusBar::render_ui`] keep every field, so a host
    /// that sets this must offer them elsewhere (D-069).
    pub fn set_brief(&mut self, brief: bool) {
        self.brief = brief;
        self.bump_epoch();
    }

    /// Leaves the fields without a source and the counts of what is drawn whole out of [`StatusBar::render_ui`], for a host whose readers have
    /// no use for them.
    pub fn set_known_only(&mut self, on: bool) {
        self.known_only = on;
        self.bump_epoch();
    }

    // ---- Read-only state accessors ----

    /// Current plain-data [`StatusModel`].
    pub fn model(&self) -> &StatusModel {
        &self.model
    }

    /// Optional sanitized renderer metadata from the latest [`RenderInfo`].
    pub fn render_detail(&self) -> Option<&RenderSourceDetail> {
        self.render_detail.as_ref()
    }

    /// Whether a project is currently open (`REQ-001`).
    pub const fn is_project_open(&self) -> bool {
        self.project_open
    }

    /// Current layout mode (`Desktop` or `Kiosk`).
    pub const fn layout_mode(&self) -> StatusBarLayoutMode {
        self.layout_mode
    }

    /// Monotonic render epoch bumped on every state change.
    pub const fn render_epoch(&self) -> u64 {
        self.render_epoch
    }

    /// Total number of throttled counts refreshes applied (`<= 4 Hz` check).
    pub const fn counts_refresh_count(&self) -> u64 {
        self.counts_refresh_count
    }

    /// Whether a throttled counts snapshot is queued waiting for the next `250 ms` boundary.
    pub const fn has_pending_counts(&self) -> bool {
        self.pending_counts.is_some()
    }

    /// Current pending one-shot recording start/stop live announcement, if any.
    pub const fn pending_recording_announcement(&self) -> Option<RecordingAnnouncement> {
        self.pending_recording_announcement
    }

    /// Total number of recording-start live announcements generated (1 per recording start).
    pub const fn recording_start_announcements(&self) -> u64 {
        self.recording_start_announcements
    }

    /// Total number of recording-stop live announcements generated (1 per recording stop).
    pub const fn recording_stop_announcements(&self) -> u64 {
        self.recording_stop_announcements
    }

    /// Consumes the pending one-shot recording live announcement after a frame has projected it.
    pub fn acknowledge_recording_announcement(&mut self) -> Option<RecordingAnnouncement> {
        let taken = self.pending_recording_announcement.take();
        if taken.is_some() {
            self.bump_epoch();
        }
        taken
    }

    /// Returns whether a counts refresh is permitted at monotonic timestamp `now_ms`.
    pub const fn is_counts_refresh_due(&self, now_ms: u64) -> bool {
        match self.last_counts_refresh_ms {
            None => true,
            Some(last) => now_ms.saturating_sub(last) >= self.counts_refresh_interval_ms,
        }
    }

    // ---- Project lifecycle & visibility policy (REQ-001, REQ-005, AC-3) ----

    /// Updates whether a project is open. Closing a project (`open == false`) immediately clears
    /// project-scoped provenance (`kernel_digest`, `head`, `counts`) so zero stale values remain.
    pub fn set_project_open(&mut self, open: bool) -> bool {
        if self.project_open == open {
            return false;
        }
        self.project_open = open;
        if !open {
            self.model.kernel_digest = None;
            self.model.head = None;
            self.model.counts = None;
            self.pending_counts = None;
            self.last_counts_refresh_ms = None;
        }
        self.bump_epoch();
        true
    }

    /// Effective status-bar visibility state (`REQ-005`, `AC-3`).
    pub const fn visibility(&self) -> StatusBarVisibility {
        if !self.user_hidden && !self.focus_mode_active {
            StatusBarVisibility::FullBar
        } else if self.model.recording.active {
            StatusBarVisibility::FloatingRecordingChip
        } else {
            StatusBarVisibility::Hidden
        }
    }

    /// Whether the full provenance status bar is currently visible.
    pub const fn is_bar_visible(&self) -> bool {
        matches!(self.visibility(), StatusBarVisibility::FullBar)
    }

    /// Whether the recording indicator is currently visible (either inside the full bar or as an
    /// unsuppressible floating chip while hidden / in Focus Mode, `REQ-005`, `AC-3`).
    pub const fn is_recording_chip_visible(&self) -> bool {
        self.model.recording.active || self.is_bar_visible()
    }

    /// Whether the recording indicator is currently shown specifically as a floating chip
    /// because the main status bar is hidden while recording is active (`AC-3`).
    pub const fn is_floating_recording_chip(&self) -> bool {
        matches!(self.visibility(), StatusBarVisibility::FloatingRecordingChip)
    }

    /// Whether any status-bar chrome (full bar or floating recording chip) is visible.
    pub const fn is_visible(&self) -> bool {
        !matches!(self.visibility(), StatusBarVisibility::Hidden)
    }

    /// Attempts to hide the status bar (`AC-3`).
    ///
    /// Returns `true` only if the entire status bar is now hidden. When recording is active, the
    /// main bar hides while the recording slot remains visible as a floating chip and this method
    /// returns `false`.
    pub fn request_hide(&mut self) -> bool {
        let prev = self.visibility();
        self.user_hidden = true;
        if self.visibility() != prev {
            self.bump_epoch();
        }
        matches!(self.visibility(), StatusBarVisibility::Hidden)
    }

    /// Shows the full status bar (clearing any user hide request).
    pub fn show(&mut self) {
        let prev = self.visibility();
        self.user_hidden = false;
        if self.visibility() != prev {
            self.bump_epoch();
        }
    }

    /// Sets user-requested visibility (`true` calls [`Self::show`], `false` calls [`Self::request_hide`]).
    ///
    /// Returns the resulting [`StatusBarVisibility`].
    pub fn set_visible(&mut self, visible: bool) -> StatusBarVisibility {
        if visible {
            self.show();
        } else {
            let _ = self.request_hide();
        }
        self.visibility()
    }

    /// Sets the layout mode (`Desktop` or `Kiosk`).
    pub fn set_layout_mode(&mut self, mode: StatusBarLayoutMode) {
        if self.layout_mode != mode {
            self.layout_mode = mode;
            self.bump_epoch();
        }
    }

    /// Derives [`StatusBarLayoutMode`] from the active [`ThemeId`] (`ThemeId::Floor` -> `Kiosk`).
    pub fn sync_layout_mode_from_theme(&mut self, theme: ThemeId) {
        let mode = if theme.is_kiosk() { StatusBarLayoutMode::Kiosk } else { StatusBarLayoutMode::Desktop };
        self.set_layout_mode(mode);
    }

    /// Updates whether zero-chrome Focus Mode (`F11`/`Tab`) is active.
    pub fn set_focus_mode(&mut self, active: bool) {
        let prev = self.visibility();
        self.focus_mode_active = active;
        if self.visibility() != prev {
            self.bump_epoch();
        }
    }

    /// Synchronizes focus-mode state and the pinned [`FocusModeState::recording_chip`] slot
    /// (`REQ-005`, `AC-3`).
    ///
    /// Whenever recording is active, `focus.recording_chip_visible()` stays `true` even when
    /// `focus.chrome_visible()` is `false`.
    pub fn sync_with_focus_mode(&mut self, focus: &mut FocusModeState, ui_text: &dyn UiText) {
        self.set_focus_mode(focus.is_active());
        if self.model.recording.active {
            let elapsed = self.model.recording.elapsed_hms();
            let args = Args::empty().with_text("elapsed", elapsed.clone());
            let label = resolve_ui_text(ui_text, MSG_REC_ACTIVE, &args);
            focus.set_recording_chip(Some(HudChip::new("recording", &label, &elapsed)));
        } else {
            focus.set_recording_chip(None);
        }
    }

    // ---- Authoritative data ingestion (REQ-001, REQ-002, REQ-004, C2, C3) ----

    /// Updates `kernel_digest` from an authoritative source.
    ///
    /// Treats `NO_KERNEL_MANIFEST` (`SHA-256(b"")`) as unavailable (`None`), never retaining stale
    /// prior digests.
    pub fn apply_kernel_digest(&mut self, digest: Option<Digest>) -> bool {
        let normalized = digest.filter(|d| !is_unattested_kernel_digest(d));
        if self.model.kernel_digest == normalized {
            return false;
        }
        self.model.kernel_digest = normalized;
        self.bump_epoch();
        true
    }

    /// Updates `manifest_digest` from an authoritative source (`None` clears any stale value).
    pub fn apply_manifest_digest(&mut self, digest: Option<Digest>) -> bool {
        if self.model.manifest_digest == digest {
            return false;
        }
        self.model.manifest_digest = digest;
        self.bump_epoch();
        true
    }

    /// Immediately updates `head` (bypassing the `250 ms` counts throttle, `REQ-004`, `AC-1`).
    /// Passing `None` clears any stale value.
    pub fn apply_journal_head(&mut self, head: Option<Digest>) -> bool {
        if self.model.head == head {
            return false;
        }
        self.model.head = head;
        self.bump_epoch();
        true
    }

    /// Immediately applies a [`JournalHeadEvent`] within one frame of commit (`REQ-004`, `AC-1`).
    ///
    /// Updates `head` immediately and also updates `kernel_digest` / `manifest_digest` when
    /// carried on the event.
    pub fn apply_journal_head_event(&mut self, event: &JournalHeadEvent) -> bool {
        let mut changed = self.apply_journal_head(Some(event.head));
        if let Some(kd) = event.kernel_digest {
            changed |= self.apply_kernel_digest(Some(kd));
        }
        if let Some(md) = event.manifest_digest {
            changed |= self.apply_manifest_digest(Some(md));
        }
        changed
    }

    /// Synchronizes `head` immediately from [`ShellBus::last_committed_head`] (`REQ-004`, `AC-1`).
    ///
    /// Bypasses the `250 ms` counts throttle so the very next frame reflects a newly committed
    /// command.
    pub fn sync_head_from_bus(&mut self, bus: &ShellBus) -> bool {
        match bus.last_committed_head() {
            Some(&head) => self.apply_journal_head(Some(head)),
            None => false,
        }
    }

    /// Synchronizes `manifest_digest` from the bus's attached [`fid_surface::Projection`], if any.
    pub fn sync_manifest_from_bus_projection(&mut self, bus: &ShellBus) -> bool {
        self.apply_manifest_digest(bus.manifest().map(|p| p.manifest_digest))
    }

    /// Queries `registry.show_manifest@1` strictly via `R0` [`ShellBus::query`] (`REQ-001`, `C3`).
    ///
    /// On any bus error, non-`Computed` reply, or malformed digest, clears `manifest_digest` to
    /// `None` (`"unavailable"`, never stale!).
    pub fn refresh_manifest_from_bus(&mut self, bus: &mut ShellBus) -> bool {
        let Ok(cmd) = CommandId::parse(REGISTRY_SHOW_MANIFEST_CMD) else {
            return self.apply_manifest_digest(None);
        };
        let parsed = match bus.query(cmd, CValue::Obj(BTreeMap::new())) {
            Ok(env) if env.outcome == Outcome::Computed => match env.result {
                Some(CValue::Obj(ref map)) => match map.get("digest") {
                    Some(CValue::Str(s)) => Digest::parse(s).ok(),
                    _ => None,
                },
                _ => None,
            },
            _ => None,
        };
        self.apply_manifest_digest(parsed)
    }

    /// Applies an authoritative [`RenderInfo`] snapshot at monotonic timestamp `now_ms`.
    ///
    /// - `tier` and sanitized [`RenderSourceDetail`] update immediately.
    /// - Valid primitive counts update at most once per `counts_refresh_interval_ms` (`250 ms`,
    ///   `REQ-004`); updates arriving within the throttle window are stashed and flushed once due.
    /// - Corrupt counts (`displayed > total`) immediately clear `counts` to `None` (never stale!)
    ///   and, when due, stamp `last_counts_refresh_ms = Some(now_ms)` so bus polling never exceeds
    ///   `<= 4 Hz`.
    pub fn apply_render_info(&mut self, info: &RenderInfo, now_ms: u64) -> bool {
        let mut changed = false;
        let next_tier = Some(info.tier);
        let next_detail = Some(RenderSourceDetail::from_render_info(info));
        if self.model.tier != next_tier || self.render_detail != next_detail {
            self.model.tier = next_tier;
            self.render_detail = next_detail;
            changed = true;
        }

        match PrimitiveCountSnapshot::try_from_render_info(info) {
            None => {
                // Corrupt `displayed > total` fails closed immediately (no stale counts!) and
                // stamps the throttle timestamp when due so bus queries stay strictly <= 4 Hz.
                if self.model.counts.take().is_some() {
                    changed = true;
                }
                self.pending_counts = None;
                if self.is_counts_refresh_due(now_ms) {
                    self.last_counts_refresh_ms = Some(now_ms);
                }
            }
            Some(snap) => {
                if self.is_counts_refresh_due(now_ms) {
                    if self.model.counts != Some(snap) {
                        self.model.counts = Some(snap);
                        changed = true;
                    }
                    self.pending_counts = None;
                    self.last_counts_refresh_ms = Some(now_ms);
                    self.counts_refresh_count = self.counts_refresh_count.saturating_add(1);
                } else {
                    self.pending_counts = Some(snap);
                }
            }
        }

        if changed {
            self.bump_epoch();
        }
        changed
    }

    /// Clears `tier`, `counts`, `render_detail`, and queued counts to unavailable (never stale!).
    pub fn clear_render_info(&mut self) -> bool {
        let changed = self.model.tier.is_some() || self.model.counts.is_some() || self.render_detail.is_some();
        self.model.tier = None;
        self.model.counts = None;
        self.render_detail = None;
        self.pending_counts = None;
        if changed {
            self.bump_epoch();
        }
        changed
    }

    /// Queries `view.get_render_info@1` strictly via `R0` [`ShellBus::query`] at monotonic
    /// timestamp `now_ms`, honoring the `250 ms` (`<= 4 Hz`) counts-refresh throttle (`REQ-004`).
    ///
    /// - Inside the `250 ms` throttle window, issues **zero** bus queries and returns `false`.
    /// - When due and the query fails (for example `RendererNotReady`, `UnknownViewport`,
    ///   `QueryMutated`, or malformed JSON), immediately clears `tier` and `counts` to `None`
    ///   (`"unavailable"`, **never stale values**).
    pub fn refresh_render_info_from_bus(&mut self, bus: &mut ShellBus, viewport: Option<&str>, now_ms: u64) -> bool {
        if !self.is_counts_refresh_due(now_ms) {
            return false;
        }
        let Ok(cmd) = CommandId::parse(VIEW_GET_RENDER_INFO_CMD) else {
            self.last_counts_refresh_ms = Some(now_ms);
            return self.clear_render_info();
        };
        let mut params = BTreeMap::new();
        if let Some(vp) = viewport {
            params.insert("viewport".to_string(), CValue::Str(vp.to_string()));
        }
        match bus.query(cmd, CValue::Obj(params)) {
            Ok(env) if env.outcome == Outcome::Computed => {
                if let Some(ref val) = env.result {
                    if let Ok(info) = RenderInfo::from_cvalue(val) {
                        return self.apply_render_info(&info, now_ms);
                    }
                }
                self.last_counts_refresh_ms = Some(now_ms);
                self.clear_render_info()
            }
            _ => {
                self.last_counts_refresh_ms = Some(now_ms);
                self.clear_render_info()
            }
        }
    }

    /// Flushes any throttled [`PrimitiveCountSnapshot`] once `now_ms` reaches the next `250 ms`
    /// boundary (`REQ-004`).
    pub fn flush_pending_counts(&mut self, now_ms: u64) -> bool {
        if !self.is_counts_refresh_due(now_ms) {
            return false;
        }
        let Some(snap) = self.pending_counts.take() else {
            return false;
        };
        let changed = self.model.counts != Some(snap);
        self.model.counts = Some(snap);
        self.last_counts_refresh_ms = Some(now_ms);
        self.counts_refresh_count = self.counts_refresh_count.saturating_add(1);
        if changed {
            self.bump_epoch();
        }
        changed
    }

    /// Updates active display units (`None` clears to `"unavailable"`, never stale).
    pub fn apply_display_units(&mut self, units: Option<DisplayUnits>) -> bool {
        let normalized = units.filter(|u| !u.compact_label().is_empty());
        if self.model.units == normalized {
            return false;
        }
        self.model.units = normalized;
        self.bump_epoch();
        true
    }

    /// Queries `settings.list_values@1` strictly via `R0` [`ShellBus::query`] for `I18N.UNITS`
    /// display-unit preferences. On any failure or missing keys, clears `units` to `None`.
    pub fn refresh_display_units_from_bus(&mut self, bus: &mut ShellBus) -> bool {
        let Ok(cmd) = CommandId::parse(SETTINGS_LIST_VALUES_CMD) else {
            return self.apply_display_units(None);
        };
        let parsed = match bus.query(cmd, CValue::Obj(BTreeMap::new())) {
            Ok(env) if env.outcome == Outcome::Computed => {
                env.result.as_ref().and_then(DisplayUnits::from_settings_rows)
            }
            _ => None,
        };
        self.apply_display_units(parsed)
    }

    /// Updates the plain-data [`RecIndicator`] pushed from `VIZ.CAPTURE.REC` (`REQ-005`).
    ///
    /// Emits strictly one [`RecordingAnnouncement::Started`] on `false -> true` and one
    /// [`RecordingAnnouncement::Stopped`] on `true -> false`, and clears any pending announcement
    /// on steady elapsed-time ticks (`true -> true`) to prevent screen-reader spam. Bumps
    /// `render_epoch` whenever either `model.recording` or `pending_recording_announcement` changes.
    pub fn apply_recording(&mut self, mut recording: RecIndicator) -> bool {
        recording.recording_id =
            recording.recording_id.map(|id| sanitize_untrusted_text(id.trim())).filter(|id| !id.is_empty());
        let prev_active = self.last_recording_active;
        let next_active = recording.active;
        let prev_ann = self.pending_recording_announcement;
        if !prev_active && next_active {
            self.pending_recording_announcement = Some(RecordingAnnouncement::Started);
            self.recording_start_announcements = self.recording_start_announcements.saturating_add(1);
        } else if prev_active && !next_active {
            self.pending_recording_announcement = Some(RecordingAnnouncement::Stopped);
            self.recording_stop_announcements = self.recording_stop_announcements.saturating_add(1);
        } else {
            self.pending_recording_announcement = None;
        }
        self.last_recording_active = next_active;

        let changed = self.model.recording != recording || self.pending_recording_announcement != prev_ann;
        if !changed {
            return false;
        }
        self.model.recording = recording;
        self.bump_epoch();
        true
    }

    // ---- Hover tooltips & clipboard copy (REQ-003, AC-4) ----

    /// Returns the effective attested digest for `field`, if available.
    ///
    /// Treats `NO_KERNEL_MANIFEST` as unavailable (`None`) even if written directly into
    /// [`StatusModel::kernel_digest`].
    pub fn full_digest(&self, field: StatbarField) -> Option<Digest> {
        match field {
            StatbarField::KernelDigest => self.effective_kernel_digest(),
            StatbarField::ManifestDigest => self.model.manifest_digest,
            StatbarField::JournalHead => self.model.head,
            _ => None,
        }
    }

    /// Copies the exact 64-character lowercase hex digest (`digest.hex()`) of `field` to
    /// `clipboard` (`REQ-003`, `AC-4`).
    ///
    /// Fails closed (returns `Ok(None)` without overwriting `clipboard`) when `field` is
    /// non-copyable or its digest is unavailable.
    pub fn copy_field(&self, field: StatbarField, clipboard: &mut dyn ClipboardSink) -> Result<Option<String>, String> {
        if !field.is_copyable() {
            return Ok(None);
        }
        let Some(digest) = self.full_digest(field) else {
            return Ok(None);
        };
        let full_hex = clipboard_digest(&digest);
        clipboard.copy_text(full_hex)?;
        Ok(Some(full_hex.to_string()))
    }

    /// Returns the localized hover tooltip / accessible description for `field`, exposing full
    /// canonical wire digests (`"sha256:<64-hex>"`, `REQ-003`) and sanitized renderer/recording
    /// metadata (`C6`).
    pub fn hover_tooltip(&self, field: StatbarField, ui_text: &dyn UiText) -> Option<String> {
        match field {
            StatbarField::KernelDigest => self.effective_kernel_digest().map(|d| {
                let args = Args::empty().with_text("digest", wire_digest(&d));
                resolve_ui_text(ui_text, MSG_KERNEL_DESC, &args)
            }),
            StatbarField::ManifestDigest => self.model.manifest_digest.map(|d| {
                let args = Args::empty().with_text("digest", wire_digest(&d));
                resolve_ui_text(ui_text, MSG_MANIFEST_DESC, &args)
            }),
            StatbarField::JournalHead => self.model.head.map(|d| {
                let args = Args::empty().with_text("digest", wire_digest(&d));
                resolve_ui_text(ui_text, MSG_HEAD_DESC, &args)
            }),
            StatbarField::RenderTier => match (self.model.tier, &self.render_detail) {
                (Some(tier), Some(detail)) => {
                    let args = Args::empty()
                        .with_text("tier", tier.as_str())
                        .with_text("backend", detail.backend.clone())
                        .with_text("adapter", detail.adapter.clone())
                        .with_text("driver", detail.driver.clone());
                    Some(resolve_ui_text(ui_text, MSG_TIER_DESC, &args))
                }
                _ => None,
            },
            StatbarField::RecordingIndicator => {
                if self.model.recording.active {
                    self.model.recording.recording_id.as_deref().map(|id| {
                        let args = Args::empty()
                            .with_text("id", sanitize_untrusted_text(id))
                            .with_text("elapsed", self.model.recording.elapsed_hms());
                        resolve_ui_text(ui_text, MSG_REC_DESC, &args)
                    })
                } else {
                    None
                }
            }
            StatbarField::DisplayUnits | StatbarField::PointsCounts | StatbarField::TrianglesCounts => None,
        }
    }

    // ---- Declarative UI rendering, AxTree projection & canonical snapshot ----

    /// Emits all visible status-bar widgets into `ui` strictly via localized [`MessageId`]s and
    /// semantic [`UiStyleToken`]s (`REQ-001`..`REQ-005`).
    pub fn render_ui(&self, ui: &mut PanelUi) {
        match self.visibility() {
            StatusBarVisibility::Hidden => {}
            StatusBarVisibility::FloatingRecordingChip => {
                self.render_recording_widget(ui, true);
                self.render_recording_announcement(ui);
            }
            StatusBarVisibility::FullBar => {
                if !self.project_open {
                    if let Some(lbl) = resolve_panel_msg(ui, MSG_NO_PROJECT, &Args::empty()) {
                        ui.ax_status_chip_described(
                            "no_project",
                            "",
                            lbl,
                            UiStyleToken::TextMuted,
                            UiStyleToken::SurfaceRaised,
                            None,
                            None,
                            LiveRegion::Off,
                            None,
                            "no_project",
                        );
                    }
                    if self.model.recording.active {
                        self.render_recording_widget(ui, false);
                    }
                    self.render_recording_announcement(ui);
                    return;
                }

                let all = !self.known_only;
                for (field, digest, known, unavailable) in [
                    (StatbarField::KernelDigest, self.effective_kernel_digest(), MSG_KERNEL, MSG_KERNEL_UNAVAILABLE),
                    (StatbarField::ManifestDigest, self.model.manifest_digest, MSG_MANIFEST, MSG_MANIFEST_UNAVAILABLE),
                    (StatbarField::JournalHead, self.model.head, MSG_HEAD, MSG_HEAD_UNAVAILABLE),
                ] {
                    if all || digest.is_some() {
                        self.render_digest_widget(ui, field, digest, known, unavailable);
                    }
                }
                if all || self.model.units.is_some() {
                    self.render_units_widget(ui);
                }
                if all || self.model.tier.is_some() {
                    self.render_tier_widget(ui);
                }
                // A number of triangles tells whoever measures nothing, unless some are missing.
                let is_reduced = self.valid_counts().is_some_and(|c| c.is_points_reduced() || c.is_triangles_reduced());
                if all || is_reduced {
                    self.render_counts_widgets(ui);
                }
                if all || self.model.recording.active {
                    self.render_recording_widget(ui, false);
                }
                self.render_recording_announcement(ui);
            }
        }
    }

    /// The bar of [`StatusBar::set_brief`]. What is not known is left out here, not shown as fine:
    /// the full list says that it is unavailable.
    fn render_brief(&self, ui: &mut PanelUi) {
        if self.model.units.is_some() {
            self.render_units_widget(ui);
        }
        if self.render_detail.as_ref().is_some_and(|d| d.degraded) {
            self.render_tier_widget(ui);
        }
        // What is drawn is less than what there is (REQ-002).
        if self.valid_counts().is_some_and(|c| c.is_points_reduced()) {
            self.render_counts_widgets(ui);
        }
        if self.model.recording.active {
            self.render_recording_widget(ui, false);
        }
        self.render_recording_announcement(ui);
    }

    /// Renders only the floating recording chip into `ui` when recording is active (`AC-3`).
    pub fn render_floating_recording_chip(&self, ui: &mut PanelUi) {
        if self.model.recording.active {
            self.render_recording_widget(ui, true);
            self.render_recording_announcement(ui);
        }
    }

    /// Renders this status bar under [`STATBAR_CHROME_ID`] (`"shell.status_bar"`) returning its
    /// declarative [`UiNode`] list (used by [`crate::dock::DockHost`] and [`crate::export`]).
    pub fn render_chrome_nodes(
        &self,
        scale_ctx: PanelScaleContext,
        ui_text: Arc<dyn UiText>,
    ) -> Result<Vec<UiNode>, DockError> {
        let mut ui = PanelUi::with_l10n(PanelId::parse(STATBAR_CHROME_ID)?, scale_ctx, ui_text);
        if self.brief && self.project_open && self.visibility() == StatusBarVisibility::FullBar {
            self.render_brief(&mut ui);
        } else {
            self.render_ui(&mut ui);
        }
        Ok(ui.finish())
    }

    /// Creates an opt-in registerable [`PanelDecl`] (`"viz.status_bar"`) suitable for
    /// `fid-shell-ci::theme_check::run_theme_check_with_host` without modifying
    /// [`crate::dock::DockHost::register_demo_panels`].
    pub fn panel_decl(bar: Arc<Mutex<StatusBar>>) -> Result<PanelDecl, DockError> {
        Ok(PanelDecl {
            id: PanelId::parse(STATBAR_PANEL_ID)?,
            owning_crate: "fid-shell".to_string(),
            title: MessageId::parse(MSG_PANEL_TITLE)?,
            default_area: DockArea::Bottom,
            is_viewport: false,
            redact_in_capture: false,
            render: Box::new(move |ui| {
                let guard = bar.lock().unwrap_or_else(PoisonError::into_inner);
                guard.render_ui(ui);
            }),
        })
    }

    /// Projects this status bar into a single-frame [`AxTreeBuilder`] as `shell.status_bar`
    /// (`DockHost::build_ax_tree_with_l10n`).
    ///
    /// Returns `Ok(None)` when hidden and not recording, except for the single transient
    /// [`RecordingAnnouncement::Stopped`] frame (`LiveRegion::Assertive`) so screen readers still
    /// receive the stop announcement when recording ends while the status bar is hidden.
    pub(crate) fn project_into_ax_tree(
        &self,
        builder: &mut AxTreeBuilder,
        parent_id: &WidgetId,
        scale_ctx: PanelScaleContext,
        ui_text: Arc<dyn UiText>,
        bounds_by_id: &BTreeMap<String, AxBounds>,
    ) -> Result<Option<WidgetId>, AxTreeError> {
        let vis = self.visibility();
        let transient_stop_only = vis == StatusBarVisibility::Hidden
            && self.pending_recording_announcement == Some(RecordingAnnouncement::Stopped);
        if vis == StatusBarVisibility::Hidden && !transient_stop_only {
            return Ok(None);
        }

        let title_msg = MessageId::parse(MSG_BAR_TITLE).map_err(|e| AxTreeError::InvalidWidgetId(e.to_string()))?;
        let title_text = ui_text.message(&title_msg, &Args::empty());
        let mut container = AxNodeSpec::new(STATBAR_CHROME_ID, AxRole::Region, title_text.as_ref());
        container.bounds = bounds_by_id.get(STATBAR_CHROME_ID).copied().unwrap_or(AxBounds::ZERO);
        container.state.detail = Some(vis.as_str().to_string());
        container.attrs.message_id = Some(title_msg);

        let sb_id = builder.add_node(parent_id, container)?;
        let nodes = if transient_stop_only {
            let mut ui = PanelUi::with_l10n(
                PanelId::parse(STATBAR_CHROME_ID).map_err(|e| AxTreeError::InvalidWidgetId(e.to_string()))?,
                scale_ctx,
                ui_text,
            );
            self.render_recording_announcement(&mut ui);
            ui.finish()
        } else {
            self.render_chrome_nodes(scale_ctx, ui_text).map_err(|e| AxTreeError::InvalidWidgetId(e.to_string()))?
        };
        builder.add_ui_nodes(&sb_id, &nodes, bounds_by_id)?;
        Ok(Some(sb_id))
    }

    /// Deterministic sample [`StatusBar`] for 4×4 `audit-ui` frame export (`crates/fid-shell/src/export.rs`),
    /// exercising all 8 provenance fields, interactive digest-copy buttons, reduced LOD marker,
    /// and active recording chip with zero hardcoded UI text.
    pub(crate) fn sample_audit_bar() -> Self {
        let mut bar = Self::new();
        let kernel = Digest::from_bytes([
            0x1a, 0x2b, 0x3c, 0x4d, 0x5e, 0x6f, 0x70, 0x81, 0x92, 0xa3, 0xb4, 0xc5, 0xd6, 0xe7, 0xf8, 0x09, 0x11, 0x22,
            0x33, 0x44, 0x55, 0x66, 0x77, 0x88, 0x99, 0xaa, 0xbb, 0xcc, 0xdd, 0xee, 0xff, 0x10,
        ]);
        let manifest = Digest::from_bytes([
            0x9f, 0x8e, 0x7d, 0x6c, 0x5b, 0x4a, 0x39, 0x28, 0x17, 0x06, 0xa5, 0xb4, 0xc3, 0xd2, 0xe1, 0xf0, 0x0f, 0x1e,
            0x2d, 0x3c, 0x4b, 0x5a, 0x69, 0x78, 0x87, 0x96, 0xa5, 0xb4, 0xc3, 0xd2, 0xe1, 0x01,
        ]);
        let head = Digest::from_bytes([
            0x01, 0x23, 0x45, 0x67, 0x89, 0xab, 0xcd, 0xef, 0x10, 0x32, 0x54, 0x76, 0x98, 0xba, 0xdc, 0xfe, 0x24, 0x68,
            0xac, 0xe0, 0x13, 0x57, 0x9b, 0xdf, 0xfe, 0xdc, 0xba, 0x98, 0x76, 0x54, 0x32, 0x10,
        ]);
        let _ = bar.apply_kernel_digest(Some(kernel));
        let _ = bar.apply_manifest_digest(Some(manifest));
        let _ = bar.apply_journal_head(Some(head));
        let _ = bar.apply_display_units(Some(DisplayUnits::metric_default()));
        let info = RenderInfo {
            tier: CapabilityTier::T0,
            backend: RenderBackend::Vulkan,
            adapter: "Reference GPU".to_string(),
            driver: "1.0".to_string(),
            point_raster: PointRasterPath::Compute64,
            transparency: TransparencyPath::Wboit,
            frame_budget_ms: 16,
            mem_budget_bytes: 512 * 1024 * 1024,
            points: PrimitiveCounts { displayed: 96_000, total: 1_000_000 },
            triangles: PrimitiveCounts { displayed: 12, total: 12 },
        };
        let _ = bar.apply_render_info(&info, 0);
        let _ = bar.apply_recording(RecIndicator::active("rec-audit-01", 83, false));
        let _ = bar.acknowledge_recording_announcement();
        bar
    }

    /// Canonical RFC 8785 [`CValue`] snapshot of the status bar's provenance state.
    pub fn to_cvalue(&self) -> CValue {
        let mut root = BTreeMap::new();
        root.insert("project_open".to_string(), CValue::Bool(self.project_open));
        root.insert("visibility".to_string(), CValue::Str(self.visibility().as_str().to_string()));
        root.insert(
            "layout_mode".to_string(),
            CValue::Str(match self.layout_mode {
                StatusBarLayoutMode::Desktop => "desktop".to_string(),
                StatusBarLayoutMode::Kiosk => "kiosk".to_string(),
            }),
        );
        root.insert("kernel_digest".to_string(), digest_opt_cvalue(self.effective_kernel_digest()));
        root.insert("manifest_digest".to_string(), digest_opt_cvalue(self.model.manifest_digest));
        root.insert("head".to_string(), digest_opt_cvalue(self.model.head));
        root.insert(
            "units".to_string(),
            match &self.model.units {
                Some(u) => {
                    let mut m = BTreeMap::new();
                    m.insert("angle".to_string(), CValue::Str(u.angle.clone()));
                    m.insert("angle_style".to_string(), CValue::Str(u.angle_style.as_str().to_string()));
                    m.insert("length".to_string(), CValue::Str(u.length.clone()));
                    m.insert("small_length".to_string(), CValue::Str(u.small_length.clone()));
                    CValue::Obj(m)
                }
                None => CValue::Null,
            },
        );
        root.insert(
            "tier".to_string(),
            match self.model.tier {
                Some(t) => CValue::Str(t.as_str().to_string()),
                None => CValue::Null,
            },
        );
        root.insert(
            "counts".to_string(),
            match self.valid_counts() {
                Some(c) => {
                    let mut pts = BTreeMap::new();
                    pts.insert("displayed".to_string(), u64_to_cvalue(c.points.displayed));
                    pts.insert("total".to_string(), u64_to_cvalue(c.points.total));
                    let mut tris = BTreeMap::new();
                    tris.insert("displayed".to_string(), u64_to_cvalue(c.triangles.displayed));
                    tris.insert("total".to_string(), u64_to_cvalue(c.triangles.total));
                    let mut m = BTreeMap::new();
                    m.insert("points".to_string(), CValue::Obj(pts));
                    m.insert("reduced".to_string(), CValue::Bool(c.is_reduced()));
                    m.insert("triangles".to_string(), CValue::Obj(tris));
                    CValue::Obj(m)
                }
                None => CValue::Null,
            },
        );
        let mut rec = BTreeMap::new();
        rec.insert("active".to_string(), CValue::Bool(self.model.recording.active));
        rec.insert("elapsed_hms".to_string(), CValue::Str(self.model.recording.elapsed_hms()));
        rec.insert("elapsed_secs".to_string(), u64_to_cvalue(self.model.recording.elapsed_secs));
        rec.insert("mandated".to_string(), CValue::Bool(self.model.recording.mandated));
        rec.insert(
            "recording_id".to_string(),
            match &self.model.recording.recording_id {
                Some(id) => CValue::Str(id.clone()),
                None => CValue::Null,
            },
        );
        root.insert("recording".to_string(), CValue::Obj(rec));
        CValue::Obj(root)
    }

    // ---- Internal helpers ----

    fn bump_epoch(&mut self) {
        self.render_epoch = self.render_epoch.saturating_add(1);
    }

    fn effective_kernel_digest(&self) -> Option<Digest> {
        self.model.kernel_digest.filter(|d| !is_unattested_kernel_digest(d))
    }

    fn valid_counts(&self) -> Option<PrimitiveCountSnapshot> {
        self.model.counts.filter(PrimitiveCountSnapshot::is_consistent)
    }

    fn render_digest_widget(
        &self,
        ui: &mut PanelUi,
        field: StatbarField,
        digest: Option<Digest>,
        msg_available: &str,
        msg_unavailable: &str,
    ) {
        let key = field.widget_key();
        match digest {
            Some(d) => {
                let args = Args::empty().with_text("prefix", short_digest(&d));
                let desc = self.hover_tooltip(field, ui.ui_text());
                if let Some(lbl) = resolve_panel_msg(ui, msg_available, &args) {
                    ui.ax_button_described(
                        key,
                        lbl,
                        None,
                        Some(wire_digest(&d)),
                        desc.as_deref(),
                        UiStyleToken::TextPrimary,
                        UiStyleToken::SurfaceBase,
                        "enabled, copyable",
                    );
                }
            }
            None => {
                if let Some(lbl) = resolve_panel_msg(ui, msg_unavailable, &Args::empty()) {
                    ui.ax_status_chip_described(
                        key,
                        "",
                        lbl,
                        UiStyleToken::TextMuted,
                        UiStyleToken::SurfaceRaised,
                        None,
                        None,
                        LiveRegion::Off,
                        None,
                        "unavailable",
                    );
                }
            }
        }
    }

    fn render_units_widget(&self, ui: &mut PanelUi) {
        let key = StatbarField::DisplayUnits.widget_key();
        let compact = self.model.units.as_ref().map(DisplayUnits::compact_label).filter(|s| !s.is_empty());
        match compact {
            Some(units_str) => {
                let args = Args::empty().with_text("units", units_str.clone());
                if let Some(lbl) = resolve_panel_msg(ui, MSG_UNITS, &args) {
                    ui.ax_status_chip_described(
                        key,
                        "",
                        lbl,
                        UiStyleToken::TextPrimary,
                        UiStyleToken::SurfaceBase,
                        Some(&units_str),
                        None,
                        LiveRegion::Off,
                        None,
                        "ready",
                    );
                }
            }
            None => {
                if let Some(lbl) = resolve_panel_msg(ui, MSG_UNITS_UNAVAILABLE, &Args::empty()) {
                    ui.ax_status_chip_described(
                        key,
                        "",
                        lbl,
                        UiStyleToken::TextMuted,
                        UiStyleToken::SurfaceRaised,
                        None,
                        None,
                        LiveRegion::Off,
                        None,
                        "unavailable",
                    );
                }
            }
        }
    }

    fn render_tier_widget(&self, ui: &mut PanelUi) {
        let key = StatbarField::RenderTier.widget_key();
        match self.model.tier {
            Some(tier) => {
                let degraded = self
                    .render_detail
                    .as_ref()
                    .map_or(matches!(tier, CapabilityTier::T2 | CapabilityTier::T3), |d| d.degraded);
                let desc = self.hover_tooltip(StatbarField::RenderTier, ui.ui_text());
                if degraded {
                    let backend = self.render_detail.as_ref().map_or("software", |d| d.backend.as_str());
                    let args = Args::empty().with_text("tier", tier.as_str()).with_text("backend", backend);
                    if let Some(lbl) = resolve_panel_msg(ui, MSG_TIER_DEGRADED, &args) {
                        ui.ax_status_chip_described(
                            key,
                            "",
                            lbl,
                            UiStyleToken::StatusStale,
                            UiStyleToken::SurfaceRaised,
                            Some(tier.as_str()),
                            desc.as_deref(),
                            LiveRegion::Off,
                            None,
                            "degraded",
                        );
                    }
                } else {
                    let args = Args::empty().with_text("tier", tier.as_str());
                    if let Some(lbl) = resolve_panel_msg(ui, MSG_TIER, &args) {
                        ui.ax_status_chip_described(
                            key,
                            "",
                            lbl,
                            UiStyleToken::TextPrimary,
                            UiStyleToken::SurfaceBase,
                            Some(tier.as_str()),
                            desc.as_deref(),
                            LiveRegion::Off,
                            None,
                            "ready",
                        );
                    }
                }
            }
            None => {
                if let Some(lbl) = resolve_panel_msg(ui, MSG_TIER_UNAVAILABLE, &Args::empty()) {
                    ui.ax_status_chip_described(
                        key,
                        "",
                        lbl,
                        UiStyleToken::TextMuted,
                        UiStyleToken::SurfaceRaised,
                        None,
                        None,
                        LiveRegion::Off,
                        None,
                        "unavailable",
                    );
                }
            }
        }
    }

    fn render_counts_widgets(&self, ui: &mut PanelUi) {
        match self.valid_counts() {
            Some(snap) => {
                render_one_count(ui, StatbarField::PointsCounts.widget_key(), snap.points, MSG_PTS, MSG_PTS_REDUCED);
                render_one_count(
                    ui,
                    StatbarField::TrianglesCounts.widget_key(),
                    snap.triangles,
                    MSG_TRIS,
                    MSG_TRIS_REDUCED,
                );
            }
            None => {
                if let Some(lbl) = resolve_panel_msg(ui, MSG_PTS_UNAVAILABLE, &Args::empty()) {
                    ui.ax_status_chip_described(
                        StatbarField::PointsCounts.widget_key(),
                        "",
                        lbl,
                        UiStyleToken::TextMuted,
                        UiStyleToken::SurfaceRaised,
                        None,
                        None,
                        LiveRegion::Off,
                        None,
                        "unavailable",
                    );
                }
                if let Some(lbl) = resolve_panel_msg(ui, MSG_TRIS_UNAVAILABLE, &Args::empty()) {
                    ui.ax_status_chip_described(
                        StatbarField::TrianglesCounts.widget_key(),
                        "",
                        lbl,
                        UiStyleToken::TextMuted,
                        UiStyleToken::SurfaceRaised,
                        None,
                        None,
                        LiveRegion::Off,
                        None,
                        "unavailable",
                    );
                }
            }
        }
    }

    fn render_recording_widget(&self, ui: &mut PanelUi, floating: bool) {
        let key = StatbarField::RecordingIndicator.widget_key();
        if self.model.recording.active {
            let elapsed = self.model.recording.elapsed_hms();
            let args = Args::empty().with_text("elapsed", elapsed.clone());
            let desc = self.hover_tooltip(StatbarField::RecordingIndicator, ui.ui_text());
            let state = if floating { "floating, recording" } else { "recording" };
            if let Some(lbl) = resolve_panel_msg(ui, MSG_REC_ACTIVE, &args) {
                ui.ax_status_chip_described(
                    key,
                    "",
                    lbl,
                    UiStyleToken::StatusNonconforms,
                    UiStyleToken::SurfaceRaised,
                    Some(&elapsed),
                    desc.as_deref(),
                    LiveRegion::Off,
                    Some(RECORDING_CHIP_MIN_LOGICAL_PX),
                    state,
                );
            }
        } else if let Some(lbl) = resolve_panel_msg(ui, MSG_REC_IDLE, &Args::empty()) {
            ui.ax_status_chip_described(
                key,
                "",
                lbl,
                UiStyleToken::TextMuted,
                UiStyleToken::SurfaceRaised,
                None,
                None,
                LiveRegion::Off,
                None,
                "idle",
            );
        }
    }

    fn render_recording_announcement(&self, ui: &mut PanelUi) {
        let msg_key = match self.pending_recording_announcement {
            Some(RecordingAnnouncement::Started) => MSG_REC_STARTED,
            Some(RecordingAnnouncement::Stopped) => MSG_REC_STOPPED,
            None => return,
        };
        if let Some(lbl) = resolve_panel_msg(ui, msg_key, &Args::empty()) {
            ui.ax_live_status("recording_announcement", lbl, LiveRegion::Assertive);
        }
    }
}

fn render_one_count(ui: &mut PanelUi, key: &str, counts: PrimitiveCounts, msg_full: &str, msg_reduced: &str) {
    let reduced = counts.displayed < counts.total;
    let args = Args::empty()
        .with_ui_number("displayed", UiNumber::Count(saturating_u64_to_i64(counts.displayed)))
        .with_ui_number("total", UiNumber::Count(saturating_u64_to_i64(counts.total)));
    let (msg_id, fg, bg, state) = if reduced {
        (msg_reduced, UiStyleToken::StatusStale, UiStyleToken::SurfaceRaised, "reduced")
    } else {
        (msg_full, UiStyleToken::TextPrimary, UiStyleToken::SurfaceBase, "full")
    };
    if let Some(lbl) = resolve_panel_msg(ui, msg_id, &args) {
        ui.ax_status_chip_described(key, "", lbl, fg, bg, None, None, LiveRegion::Off, None, state);
    }
}

fn resolve_panel_msg(ui: &PanelUi, raw_id: &str, args: &Args) -> Option<LocalizedText> {
    let id = MessageId::parse(raw_id).ok()?;
    Some(ui.message(&id, args))
}

fn resolve_ui_text(ui_text: &dyn UiText, raw_id: &str, args: &Args) -> String {
    match MessageId::parse(raw_id) {
        Ok(id) => ui_text.message(&id, args).into_owned(),
        Err(_) => String::new(),
    }
}

fn sanitize_unit_value(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if !trimmed.chars().any(|ch| !ch.is_whitespace() && !fid_types::text::is_forbidden_char(ch)) {
        return None;
    }
    let sanitized = sanitize_untrusted_text(trimmed);
    if sanitized.trim().is_empty() {
        None
    } else {
        Some(sanitized)
    }
}

fn saturating_u64_to_i64(v: u64) -> i64 {
    i64::try_from(v).unwrap_or(i64::MAX)
}

fn u64_to_cvalue(v: u64) -> CValue {
    if v <= MAX_SAFE_JSON_U64 {
        CValue::Num(v as f64)
    } else {
        CValue::U64(v)
    }
}

fn digest_opt_cvalue(d: Option<Digest>) -> CValue {
    match d {
        Some(dig) => CValue::Str(wire_digest(&dig).to_string()),
        None => CValue::Null,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::{CatalogUiText, EffectiveScale, MotionPolicy, OsScaleFactor, UiScale};

    fn test_digest(seed: u8) -> Digest {
        let mut bytes = [0u8; 32];
        for (idx, slot) in bytes.iter_mut().enumerate() {
            *slot = seed.wrapping_add((idx as u8).wrapping_mul(17));
        }
        Digest::from_bytes(bytes)
    }

    #[test]
    fn short_digest_slices_exact_12_lowercase_hex_never_prefix() {
        let d = test_digest(0xab);
        let short = short_digest(&d);
        assert_eq!(short.len(), SHORT_DIGEST_HEX_LEN);
        assert_eq!(short, &d.hex()[..12]);
        assert!(!short.contains("sha256:"));
        assert!(!short.starts_with('#'));
        assert!(short.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')));
        assert_eq!(clipboard_digest(&d).len(), 64);
        assert_eq!(wire_digest(&d).len(), 71);
        assert!(wire_digest(&d).starts_with("sha256:"));
        assert!(wire_digest(&d).ends_with(clipboard_digest(&d)));
    }

    #[test]
    fn no_kernel_manifest_sentinel_is_treated_as_unavailable_never_stale() -> Result<(), String> {
        let mut bar = StatusBar::new();
        let valid = test_digest(0x11);
        assert!(bar.apply_kernel_digest(Some(valid)));
        assert_eq!(bar.full_digest(StatbarField::KernelDigest), Some(valid));

        let unattested = Digest::parse(&format!("sha256:{NO_KERNEL_MANIFEST_HEX}")).map_err(|e| e.to_string())?;
        assert!(is_unattested_kernel_digest(&unattested));
        assert!(bar.apply_kernel_digest(Some(unattested)));
        assert_eq!(bar.full_digest(StatbarField::KernelDigest), None);

        let mut clip = MemoryClipboard::new();
        assert_eq!(bar.copy_field(StatbarField::KernelDigest, &mut clip)?, None);
        assert_eq!(clip.last(), None);
        Ok(())
    }

    #[test]
    fn rec_indicator_elapsed_hms_handles_zero_hours_and_u64_max() {
        assert_eq!(RecIndicator::active("r1", 0, false).elapsed_hms(), "00:00:00");
        assert_eq!(RecIndicator::active("r1", 3661, false).elapsed_hms(), "01:01:01");
        assert_eq!(RecIndicator::active("r1", u64::MAX, true).elapsed_hms(), "5124095576030431:00:15");
    }

    #[test]
    fn recording_announcements_fire_once_on_start_and_once_on_stop_never_on_ticks() {
        let mut bar = StatusBar::new();
        assert_eq!(bar.pending_recording_announcement(), None);
        assert_eq!(bar.recording_start_announcements(), 0);
        assert_eq!(bar.recording_stop_announcements(), 0);

        // Start -> 1 Started announcement.
        let epoch_0 = bar.render_epoch();
        assert!(bar.apply_recording(RecIndicator::active("rec-1", 0, false)));
        assert_eq!(bar.pending_recording_announcement(), Some(RecordingAnnouncement::Started));
        assert_eq!(bar.recording_start_announcements(), 1);
        assert_eq!(bar.render_epoch(), epoch_0 + 1);

        // Identical sub-second tick clears pending Started -> MUST return true and bump render_epoch!
        let epoch_after_start = bar.render_epoch();
        assert!(bar.apply_recording(RecIndicator::active("rec-1", 0, false)));
        assert_eq!(bar.pending_recording_announcement(), None);
        assert_eq!(bar.recording_start_announcements(), 1);
        assert_eq!(bar.render_epoch(), epoch_after_start + 1);

        // Another identical tick when pending is already None -> returns false, zero epoch bump.
        let epoch_steady = bar.render_epoch();
        assert!(!bar.apply_recording(RecIndicator::active("rec-1", 0, false)));
        assert_eq!(bar.render_epoch(), epoch_steady);

        // Steady ticks -> 0 extra announcements.
        for secs in 1..=10 {
            assert!(bar.apply_recording(RecIndicator::active("rec-1", secs, false)));
            assert_eq!(bar.pending_recording_announcement(), None);
        }
        assert_eq!(bar.recording_start_announcements(), 1);
        assert_eq!(bar.recording_stop_announcements(), 0);

        // Stop -> 1 Stopped announcement.
        let epoch_pre_stop = bar.render_epoch();
        assert!(bar.apply_recording(RecIndicator::idle()));
        assert_eq!(bar.pending_recording_announcement(), Some(RecordingAnnouncement::Stopped));
        assert_eq!(bar.recording_stop_announcements(), 1);
        assert_eq!(bar.render_epoch(), epoch_pre_stop + 1);

        // First repeated idle clears pending Stopped -> returns true and bumps render_epoch.
        let epoch_after_stop = bar.render_epoch();
        assert!(bar.apply_recording(RecIndicator::idle()));
        assert_eq!(bar.pending_recording_announcement(), None);
        assert_eq!(bar.recording_stop_announcements(), 1);
        assert_eq!(bar.render_epoch(), epoch_after_stop + 1);

        // Subsequent repeated idle with no pending announcement -> returns false, no epoch bump.
        let epoch_idle = bar.render_epoch();
        assert!(!bar.apply_recording(RecIndicator::idle()));
        assert_eq!(bar.render_epoch(), epoch_idle);
        assert_eq!(bar.recording_stop_announcements(), 1);
    }

    #[test]
    fn display_units_source_scope_precedence_and_control_only_rejection() {
        fn row(key: &str, value: &str, scope_field: &str, scope: &str) -> CValue {
            let mut m = BTreeMap::new();
            m.insert("key".to_string(), CValue::Str(key.to_string()));
            m.insert("value".to_string(), CValue::Str(value.to_string()));
            m.insert(scope_field.to_string(), CValue::Str(scope.to_string()));
            CValue::Obj(m)
        }

        // Lower-precedence rows appearing AFTER higher-precedence `source_scope` rows must NOT overwrite.
        let rows = CValue::Arr(vec![
            row("units.length", "in", "source_scope", "project"),
            row("units.length", "mm", "source_scope", "user"),
            row("units.length", "cm", "source_scope", "machine"),
            row("units.length", "m", "source_scope", "default"),
            row("units.angle_style", "dms", "source_scope", "user"),
            row("units.angle_style", "decimal", "source_scope", "machine"),
            row("units.angle_style", "decimal", "source_scope", "default"),
        ]);
        let parsed = DisplayUnits::from_settings_rows(&rows);
        assert_eq!(parsed, Some(DisplayUnits::new("in", "thou", "deg", AngleStyle::Dms)));

        // Control/bidi-only and whitespace-only values fail closed to None in both paths.
        for hostile in ["   ", "\u{202e}\n", "\u{202e}\u{2066}\x00\t\r\n", "\u{feff}"] {
            let prefs = crate::palette::DisplayUnitPrefs::new()
                .with_unit("length", hostile)
                .with_unit("small_length", hostile)
                .with_unit("angle", hostile);
            assert_eq!(DisplayUnits::from_prefs(&prefs), None, "from_prefs must reject {hostile:?}");

            let setting_rows = CValue::Arr(vec![
                row("units.length", hostile, "source_scope", "user"),
                row("units.angle", hostile, "source_scope", "user"),
                row("units.angle_style", hostile, "source_scope", "user"),
            ]);
            assert_eq!(
                DisplayUnits::from_settings_rows(&setting_rows),
                None,
                "from_settings_rows must reject {hostile:?}"
            );
        }

        // Control-tainted angle_style value fails closed to None rather than fabricating defaulted siblings.
        let bad_style_only = CValue::Arr(vec![row("units.angle_style", "dms\u{202e}", "source_scope", "user")]);
        assert_eq!(DisplayUnits::from_settings_rows(&bad_style_only), None);
    }

    #[test]
    fn recording_chip_scales_up_at_200_pct_and_never_shrinks_below_24px_at_75_pct() -> Result<(), DockError> {
        let mut bar = StatusBar::new();
        let _ = bar.apply_recording(RecIndicator::active("rec-scale", 42, false));
        let _ = bar.request_hide();
        assert_eq!(bar.visibility(), StatusBarVisibility::FloatingRecordingChip);

        let ui_text = CatalogUiText::bundled_english_arc();
        for (scale, expected_min_h) in [(UiScale::PCT_75, 24.0), (UiScale::PCT_100, 24.0), (UiScale::PCT_200, 48.0)] {
            let ctx = PanelScaleContext {
                effective_scale: EffectiveScale::new(OsScaleFactor::ONE, scale),
                motion: MotionPolicy::STANDARD,
                ..PanelScaleContext::default()
            };
            let nodes = bar.render_chrome_nodes(ctx, Arc::clone(&ui_text))?;
            let rec_node = nodes
                .iter()
                .find(|n| n.widget_id == "shell.status_bar/recording_indicator")
                .ok_or_else(|| DockError::InvalidDockOperation("missing recording chip".to_string()))?;
            assert!(
                rec_node.logical_size.height() >= expected_min_h,
                "scale={scale} expected height >= {expected_min_h}, got {}",
                rec_node.logical_size.height()
            );
        }
        Ok(())
    }

    #[test]
    fn hostile_displayed_gt_total_clears_stale_counts_and_never_panics() {
        let mut bar = StatusBar::new();
        let valid = RenderInfo {
            tier: CapabilityTier::T0,
            backend: RenderBackend::Vulkan,
            adapter: "GPU".to_string(),
            driver: "1.0".to_string(),
            point_raster: PointRasterPath::Compute64,
            transparency: TransparencyPath::Wboit,
            frame_budget_ms: 16,
            mem_budget_bytes: 1024,
            points: PrimitiveCounts { displayed: 10, total: 100 },
            triangles: PrimitiveCounts { displayed: 5, total: 5 },
        };
        assert!(bar.apply_render_info(&valid, 0));
        assert!(bar.model().counts.is_some());

        let hostile = RenderInfo { points: PrimitiveCounts { displayed: 500, total: 100 }, ..valid };
        assert!(bar.apply_render_info(&hostile, 10));
        assert_eq!(bar.model().counts, None, "hostile displayed > total must clear stale counts");
    }
}
