//! Per-frame semantic accessibility widget tree, stable widget IDs, metrology roles,
//! and single-frame dual projections (`VIZ.SHELL.A11Y.AXTREE`).
//!
//! One [`AxTree`] is built per frame from panel declarations ([`crate::panel::PanelUi`])
//! and emits three deterministic projections from the exact same node arena (`REQ-007`, `AC-5`):
//! 1. **Control-channel inspection projection** ([`AxTree::to_inspection_tree`], [`InspectionTree`])
//!    exposing full metrology roles, bounds, actions, and all 7 attributes (`command`, `reason_code`,
//!    `standards_ref`, `basis`, `entity_id`, `message_id`, `secret` with redaction by default).
//! 2. **Platform AccessKit projection** ([`AxTree::to_accesskit_update`], [`AccessKitTreeUpdate`],
//!    plus incremental [`AxTree::diff`]) matching the exact `accesskit 0.24.1` / `0.25.2`
//!    wire schema (`tree`, `treeId`, `focus`, `nodes: [[id, { role, actions, childActions, flags, properties }]]`)
//!    with D0-stable 53-bit safe integer [`AxNodeId`]s (`1..=2^53-1`) and `authorId == WidgetId`.
//! 3. **Canonical `audit-ui` projection** ([`AxTree::to_canonical_a11y_cvalue`]) emitting the
//!    exact `schema: 1` 7-key format verified out-of-process by `fid-northstar audit-ui`.

use crate::error::AxTreeError;
use crate::panel::{sanitize_untrusted_text, MessageId, PanelId, UiNode, UiRole};
use crate::theme::scale::{EffectiveScale, LogicalSize};
use fid_canon::{to_canonical_bytes, CValue};
use fid_types::CommandId;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::hash::{Hash, Hasher};
use std::sync::Arc;

// ------------------------------------------------------------------ Hard Bounds (`CONSTITUTION §8`)

/// Maximum encoded UTF-8 byte length of a complete [`WidgetId`].
pub const MAX_WIDGET_ID_BYTES: usize = 512;
/// Maximum encoded UTF-8 byte length of a single stable key segment in a [`WidgetId`].
pub const MAX_KEY_SEGMENT_BYTES: usize = 128;
/// Maximum slash-separated segments (panel ID + keys) in a [`WidgetId`].
pub const MAX_WIDGET_ID_SEGMENTS: usize = 32;
/// Maximum number of nodes permitted in a single-frame [`AxTree`].
pub const MAX_AX_NODES: usize = 100_000;
/// Maximum parent-child nesting depth permitted in an [`AxTree`].
pub const MAX_AX_DEPTH: usize = 64;
/// Maximum UTF-8 byte length of any single display/description/value text field.
pub const MAX_AX_TEXT_BYTES: usize = 4_096;
/// Maximum absolute pixel coordinate permitted in [`AxBounds`] (matches `fid-northstar::audit_ui`).
pub const MAX_AX_COORD: f64 = 1.0e7;
/// Largest lossless integer representable in IEEE-754 `f64` / RFC 8785 JSON (`2^53 - 1`).
pub const MAX_SAFE_NODE_ID: u64 = (1u64 << 53) - 1;
/// Canonical root widget ID of the primary shell window.
pub const SHELL_WINDOW_ID: &str = "shell.window";
/// AccessKit root tree nil UUID (`accesskit::TreeId::ROOT`).
pub const ACCESSKIT_ROOT_TREE_ID: &str = "00000000-0000-0000-0000-000000000000";
/// Toolkit identifier emitted into `AccessKitTreeUpdate.tree.toolkitName`.
pub const ACCESSKIT_TOOLKIT_NAME: &str = "fid-shell";
/// Toolkit version emitted into `AccessKitTreeUpdate.tree.toolkitVersion`.
pub const ACCESSKIT_TOOLKIT_VERSION: &str = env!("CARGO_PKG_VERSION");
/// Replacement marker used when `secret == true` values are redacted in inspection traces.
pub const REDACTED_VALUE: &str = "[REDACTED]";

const MAX_DESIGNATOR_BYTES: usize = 32;
const MAX_CLAUSE_BYTES: usize = 32;
const MAX_REASON_CODE_BYTES: usize = 128;

// Upstream `accesskit 0.24.1` / `0.25.2` bitmasks (verified against `audit_ui.rs:55-85`).
const ACTION_CLICK_BIT: u32 = 1 << 0;
const ACTION_FOCUS_BIT: u32 = 1 << 1;
const VALID_ACTIONS_MASK: u32 = (1 << 22) - 1;

const FLAG_HIDDEN: u32 = 1 << 0;
const FLAG_REQUIRED: u32 = 1 << 2;
const FLAG_BUSY: u32 = 1 << 4;
const FLAG_MODAL: u32 = 1 << 6;
const FLAG_READ_ONLY: u32 = 1 << 8;
const FLAG_DISABLED: u32 = 1 << 9;
const VALID_FLAGS_MASK: u32 = (1 << 18) - 1;

// ------------------------------------------------------------------ Stable Widget IDs (`REQ-002`, `REQ-003`)

/// Validates one stable key segment in a [`WidgetId`].
///
/// Permits ASCII `[A-Za-z0-9_.:@-]` (preserving `@` for `CommandId` keys such as
/// `align.run_bestfit@1` and `:`/`-` for entity IDs) up to [`MAX_KEY_SEGMENT_BYTES`];
/// rejects empty strings, `.`, `..`, `/`, `#` (reserved for `#dup<n>`), whitespace,
/// non-ASCII characters, and `fid_types::text::is_forbidden_char`.
pub fn validate_key_segment(raw: &str) -> Result<(), AxTreeError> {
    if raw.is_empty() {
        return Err(AxTreeError::InvalidWidgetId("widget key segment must not be empty".to_string()));
    }
    if raw.len() > MAX_KEY_SEGMENT_BYTES {
        return Err(AxTreeError::InvalidWidgetId(format!(
            "widget key segment {raw:?} exceeds {MAX_KEY_SEGMENT_BYTES} bytes"
        )));
    }
    if raw == "." || raw == ".." {
        return Err(AxTreeError::InvalidWidgetId(format!("widget key segment {raw:?} cannot be '.' or '..'")));
    }
    if raw.as_bytes().iter().all(|&b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b':' | b'@' | b'-')) {
        return Ok(());
    }
    for ch in raw.chars() {
        if fid_types::text::is_forbidden_char(ch) {
            return Err(AxTreeError::InvalidWidgetId(format!(
                "widget key segment contains forbidden C6 character U+{:04X}",
                u32::from(ch)
            )));
        }
        if !(ch.is_ascii_alphanumeric() || matches!(ch, '_' | '.' | ':' | '@' | '-')) {
            return Err(AxTreeError::InvalidWidgetId(format!(
                "widget key segment {raw:?} contains disallowed character {ch:?}"
            )));
        }
    }
    Ok(())
}

fn validate_panel_prefix(seg: &str) -> Result<(), AxTreeError> {
    let bytes = seg.as_bytes();
    if bytes.len() >= 3 && bytes.len() <= PanelId::MAX_BYTES {
        let mut segments = 0usize;
        let mut ok = true;
        for part in seg.split('.') {
            let pb = part.as_bytes();
            let Some(&first) = pb.first() else {
                ok = false;
                break;
            };
            if !first.is_ascii_lowercase()
                || !pb[1..].iter().all(|&b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
            {
                ok = false;
                break;
            }
            segments = segments.saturating_add(1);
        }
        if ok && segments >= 2 {
            return Ok(());
        }
    }
    PanelId::parse(seg).map(|_| ()).map_err(|e| AxTreeError::InvalidWidgetId(e.to_string()))
}

fn parse_dup_suffix(suffix: &str) -> Result<usize, AxTreeError> {
    let Some(digits) = suffix.strip_prefix("dup") else {
        return Err(AxTreeError::InvalidWidgetId(format!("invalid duplicate suffix '#{suffix}' (expected '#dup<n>')")));
    };
    if digits.is_empty() || digits.starts_with('0') || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return Err(AxTreeError::InvalidWidgetId(format!(
            "duplicate suffix '#{suffix}' must have a positive integer without leading zeros"
        )));
    }
    let n = digits
        .parse::<usize>()
        .map_err(|_| AxTreeError::InvalidWidgetId(format!("duplicate suffix '#{suffix}' overflows usize")))?;
    if n == 0 {
        return Err(AxTreeError::InvalidWidgetId("duplicate suffix index must be >= 1".to_string()));
    }
    Ok(n)
}

fn validate_base_widget_id(base: &str) -> Result<(), AxTreeError> {
    if base.is_empty() {
        return Err(AxTreeError::InvalidWidgetId("widget ID must not be empty".to_string()));
    }
    if base.len() > MAX_WIDGET_ID_BYTES {
        return Err(AxTreeError::InvalidWidgetId(format!("widget ID exceeds {MAX_WIDGET_ID_BYTES} bytes")));
    }
    if base.starts_with('/') || base.ends_with('/') {
        return Err(AxTreeError::InvalidWidgetId(format!("widget ID {base:?} must not start or end with '/'")));
    }
    let mut segments = 0usize;
    for (idx, seg) in base.split('/').enumerate() {
        segments = segments.saturating_add(1);
        if segments > MAX_WIDGET_ID_SEGMENTS {
            return Err(AxTreeError::InvalidWidgetId(format!(
                "widget ID {base:?} exceeds {MAX_WIDGET_ID_SEGMENTS} segments"
            )));
        }
        if idx == 0 {
            validate_panel_prefix(seg)?;
        } else {
            validate_key_segment(seg)?;
        }
    }
    Ok(())
}

/// Stable frame-, session-, and machine-invariant widget identifier (`REQ-VIZ.SHELL.A11Y.AXTREE-002`).
///
/// Format: `<panel_id>` or `<panel_id>/<key1>[/<key2>...]`, with an optional `#dup<n>` suffix
/// assigned **only** by [`AxTreeBuilder`] when two widgets in the same frame collide (`REQ-003`).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct WidgetId(Arc<str>);

impl WidgetId {
    /// Creates the container [`WidgetId`] for a panel (`<panel_id>`).
    pub fn for_panel(panel: &PanelId) -> Self {
        Self(Arc::from(panel.as_str()))
    }

    /// Creates a [`WidgetId`] from a [`PanelId`] and zero or more stable key segments.
    pub fn new(panel: &PanelId, keys: &[&str]) -> Result<Self, AxTreeError> {
        if keys.len().saturating_add(1) > MAX_WIDGET_ID_SEGMENTS {
            return Err(AxTreeError::InvalidWidgetId(format!(
                "widget ID segment count {} exceeds {MAX_WIDGET_ID_SEGMENTS}",
                keys.len().saturating_add(1)
            )));
        }
        let mut out = String::from(panel.as_str());
        for &key in keys {
            validate_key_segment(key)?;
            out.push('/');
            out.push_str(key);
        }
        if out.len() > MAX_WIDGET_ID_BYTES {
            return Err(AxTreeError::InvalidWidgetId(format!("widget ID {out:?} exceeds {MAX_WIDGET_ID_BYTES} bytes")));
        }
        Ok(Self(Arc::from(out)))
    }

    /// Creates a [`WidgetId`] keyed by a stable entity identifier (`<panel_id>/<entity_id>`).
    pub fn from_entity(panel: &PanelId, entity_id: &str) -> Result<Self, AxTreeError> {
        Self::new(panel, &[entity_id])
    }

    /// Creates a [`WidgetId`] keyed by a registry [`CommandId`] (`<panel_id>/<domain.verb@major>`).
    pub fn from_command(panel: &PanelId, command: &CommandId) -> Result<Self, AxTreeError> {
        Self::new(panel, &[command.as_str()])
    }

    /// Appends one validated child key segment (`<self>/<key>`).
    ///
    /// Refuses if `self` already carries a builder-assigned `#dup<n>` suffix.
    pub fn child(&self, key: &str) -> Result<Self, AxTreeError> {
        if self.is_duplicate() {
            return Err(AxTreeError::InvalidWidgetId(format!(
                "cannot append child key {key:?} to duplicate-suffixed widget ID {:?}",
                self.as_str()
            )));
        }
        validate_key_segment(key)?;
        let current_segments = self.0.split('/').count();
        if current_segments.saturating_add(1) > MAX_WIDGET_ID_SEGMENTS {
            return Err(AxTreeError::InvalidWidgetId(format!(
                "widget ID would exceed {MAX_WIDGET_ID_SEGMENTS} segments"
            )));
        }
        let needed = self.0.len().saturating_add(1).saturating_add(key.len());
        if needed > MAX_WIDGET_ID_BYTES {
            return Err(AxTreeError::InvalidWidgetId(format!("widget ID would exceed {MAX_WIDGET_ID_BYTES} bytes")));
        }
        let mut out = String::with_capacity(needed);
        out.push_str(&self.0);
        out.push('/');
        out.push_str(key);
        Ok(Self(Arc::from(out)))
    }

    /// Parses a user-supplied [`WidgetId`], rejecting any `#` (`#dup<n>` is reserved for [`AxTreeBuilder`]).
    pub fn parse(raw: &str) -> Result<Self, AxTreeError> {
        if raw.contains('#') {
            return Err(AxTreeError::InvalidWidgetId(format!(
                "user-supplied widget ID {raw:?} must not contain '#' (reserved for #dup<n>)"
            )));
        }
        validate_base_widget_id(raw)?;
        Ok(Self(Arc::from(raw)))
    }

    /// Parses a [`WidgetId`] that may include a builder-assigned `#dup<n>` suffix (e.g. golden snapshots).
    pub fn parse_allowing_dup(raw: &str) -> Result<Self, AxTreeError> {
        if raw.len() > MAX_WIDGET_ID_BYTES {
            return Err(AxTreeError::InvalidWidgetId(format!("widget ID exceeds {MAX_WIDGET_ID_BYTES} bytes")));
        }
        if let Some((base, suffix)) = raw.split_once('#') {
            if suffix.contains('#') {
                return Err(AxTreeError::InvalidWidgetId(format!(
                    "widget ID {raw:?} contains multiple '#' delimiters"
                )));
            }
            validate_base_widget_id(base)?;
            let _ = parse_dup_suffix(suffix)?;
            Ok(Self(Arc::from(raw)))
        } else {
            validate_base_widget_id(raw)?;
            Ok(Self(Arc::from(raw)))
        }
    }

    pub(crate) fn with_dup_suffix(base: &str, n: usize) -> Result<Self, AxTreeError> {
        if n == 0 {
            return Err(AxTreeError::InvalidWidgetId("duplicate suffix index must be >= 1".to_string()));
        }
        let suffix = format!("#dup{n}");
        if base.len().saturating_add(suffix.len()) > MAX_WIDGET_ID_BYTES {
            return Err(AxTreeError::InvalidWidgetId(format!(
                "disambiguated widget ID '{base}{suffix}' exceeds {MAX_WIDGET_ID_BYTES} bytes"
            )));
        }
        Ok(Self(Arc::from(format!("{base}{suffix}"))))
    }

    /// Borrowed full widget ID string (including `#dup<n>` if present).
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Leading panel ID segment (`<panel_id>`).
    pub fn panel_id(&self) -> &str {
        let base = self.base_id();
        base.split('/').next().unwrap_or(base)
    }

    /// Base widget ID with any trailing `#dup<n>` suffix stripped.
    pub fn base_id(&self) -> &str {
        self.0.split('#').next().unwrap_or(&self.0)
    }

    /// Returns `true` if this widget ID carries a builder-assigned `#dup<n>` suffix.
    pub fn is_duplicate(&self) -> bool {
        self.0.contains('#')
    }

    /// Returns `Some(n)` if this widget ID carries a `#dup<n>` suffix.
    pub fn dup_index(&self) -> Option<usize> {
        let (_, suffix) = self.0.split_once('#')?;
        parse_dup_suffix(suffix).ok()
    }
}

impl AsRef<str> for WidgetId {
    fn as_ref(&self) -> &str {
        self.as_str()
    }
}

impl fmt::Display for WidgetId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

// ------------------------------------------------------------------ Deterministic 53-bit `AxNodeId`

const FNV1A_64_OFFSET: u64 = 0xcbf2_9ce4_8422_2325;
const FNV1A_64_PRIME: u64 = 0x0000_0100_0000_01b3;

fn fnv1a_64(bytes: &[u8]) -> u64 {
    let mut hash = FNV1A_64_OFFSET;
    for &b in bytes {
        hash ^= u64::from(b);
        hash = hash.wrapping_mul(FNV1A_64_PRIME);
    }
    hash
}

fn splitmix64(mut x: u64) -> u64 {
    x = x.wrapping_add(0x9e37_79b9_7f4a_7c15);
    x = (x ^ (x >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    x ^ (x >> 31)
}

/// Deterministic D0 53-bit safe integer AccessKit node identifier (`1..=MAX_SAFE_NODE_ID`).
///
/// Losslessly representable as an IEEE-754 `f64` / RFC 8785 JSON number for
/// `fid-northstar audit-ui` (`MAX_SAFE_JSON_INT = 2^53 - 1`) and `accesskit::NodeId(u64)`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct AxNodeId(u64);

impl AxNodeId {
    /// Constructs a validated [`AxNodeId`] in `1..=MAX_SAFE_NODE_ID`.
    pub fn new(raw: u64) -> Result<Self, AxTreeError> {
        if raw == 0 || raw > MAX_SAFE_NODE_ID {
            return Err(AxTreeError::InvalidPlatformUpdate(format!(
                "AccessKit node ID {raw} must be in 1..={MAX_SAFE_NODE_ID}"
            )));
        }
        Ok(Self(raw))
    }

    /// Derives a D0-deterministic 53-bit non-zero [`AxNodeId`] from `id` via FNV-1a-64 + SplitMix64.
    pub fn from_widget_id(id: &WidgetId) -> Self {
        let mixed = splitmix64(fnv1a_64(id.as_str().as_bytes()));
        let masked = mixed & MAX_SAFE_NODE_ID;
        Self(if masked == 0 { 1 } else { masked })
    }

    /// Raw integer value in `1..=MAX_SAFE_NODE_ID`.
    pub const fn as_u64(self) -> u64 {
        self.0
    }

    /// Exact lossless JSON number encoding (`CValue::Num(self.0 as f64)`).
    pub fn to_cvalue(self) -> CValue {
        CValue::Num(self.0 as f64)
    }

    const fn next_probe(self) -> Self {
        if self.0 >= MAX_SAFE_NODE_ID {
            Self(1)
        } else {
            Self(self.0 + 1)
        }
    }
}

impl fmt::Display for AxNodeId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0)
    }
}

// ------------------------------------------------------------------ Validated Metrology Attributes

/// Evaluation basis of a displayed metrology result (`CONSTITUTION §5`, `REQ-005`).
///
/// Wire strings match `fid_gdt::EvaluationBasis` verbatim (`POINTS`, `FEATURES`,
/// `RESULTS_ONLY`, `DIRECT_READING`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum EvaluationBasis {
    Points,
    Features,
    ResultsOnly,
    DirectReading,
}

impl EvaluationBasis {
    /// All evaluation basis variants in canonical order.
    pub const ALL: [Self; 4] = [Self::Points, Self::Features, Self::ResultsOnly, Self::DirectReading];

    /// Canonical uppercase wire string (`CONSTITUTION §5`).
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Points => "POINTS",
            Self::Features => "FEATURES",
            Self::ResultsOnly => "RESULTS_ONLY",
            Self::DirectReading => "DIRECT_READING",
        }
    }

    /// Parses a canonical wire string.
    pub fn parse(raw: &str) -> Option<Self> {
        match raw {
            "POINTS" => Some(Self::Points),
            "FEATURES" => Some(Self::Features),
            "RESULTS_ONLY" => Some(Self::ResultsOnly),
            "DIRECT_READING" => Some(Self::DirectReading),
            _ => None,
        }
    }
}

impl fmt::Display for EvaluationBasis {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Validates a catalogued reason code matching `^[a-z][a-z0-9_]*\.[a-z][a-z0-9_]*$`
/// (exact parity with `fid-fixes::catalogue::REASON_CODE_PATTERN`, `<= 128` bytes).
pub fn validate_reason_code(raw: &str) -> Result<(), AxTreeError> {
    if raw.len() < 3 || raw.len() > MAX_REASON_CODE_BYTES || !raw.is_ascii() {
        return Err(AxTreeError::InvalidReasonCode(format!(
            "reason_code {raw:?} must match <domain>.<code> lowercase ASCII (3..={MAX_REASON_CODE_BYTES} bytes)"
        )));
    }
    let Some((domain, code)) = raw.split_once('.') else {
        return Err(AxTreeError::InvalidReasonCode(format!(
            "reason_code {raw:?} must have exactly two dot-separated lowercase segments"
        )));
    };
    if code.contains('.') {
        return Err(AxTreeError::InvalidReasonCode(format!(
            "reason_code {raw:?} must have exactly two dot-separated lowercase segments"
        )));
    }
    let is_seg = |s: &str| -> bool {
        let b = s.as_bytes();
        b.first().is_some_and(u8::is_ascii_lowercase)
            && b[1..].iter().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || *c == b'_')
    };
    if !is_seg(domain) || !is_seg(code) {
        return Err(AxTreeError::InvalidReasonCode(format!(
            "reason_code {raw:?} must match ^[a-z][a-z0-9_]*\\.[a-z][a-z0-9_]*$"
        )));
    }
    Ok(())
}

/// Validated catalogued reason code (`<domain>.<code>`, e.g. `"decide.rule_missing"`).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ReasonCode(String);

impl ReasonCode {
    /// Validates and constructs a [`ReasonCode`].
    pub fn parse(raw: &str) -> Result<Self, AxTreeError> {
        validate_reason_code(raw)?;
        Ok(Self(raw.to_string()))
    }

    /// Borrowed reason code string.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl AsRef<str> for ReasonCode {
    fn as_ref(&self) -> &str {
        self.as_str()
    }
}

impl From<ReasonCode> for String {
    fn from(value: ReasonCode) -> Self {
        value.0
    }
}

impl fmt::Display for ReasonCode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// Structured standard citation (`CONSTITUTION §5`, `REQ-VIZ.SHELL.A11Y.AXTREE-006`).
///
/// Private fields enforce the exact non-prose grammar of `fid-kdec::rule::StandardsRef` so
/// copyrighted standards text can never enter accessibility attributes:
/// - `designator`: 2..=32 ASCII bytes of `[A-Z0-9 ./-]` starting with `[A-Z]`, no double/trailing space
/// - `edition`: exactly 4 ASCII digits (e.g. `"2017"`, `"2018"`)
/// - `clause`: `<= 32` bytes, 1..=5 dot-separated parts (first `1..=999` or single `[A-Z]` annex,
///   remaining parts `0..=999` without leading zeros)
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct StandardsRef {
    designator: String,
    edition: String,
    clause: String,
}

impl StandardsRef {
    /// Validates and constructs a non-prose [`StandardsRef`].
    pub fn new(designator: &str, edition: &str, clause: &str) -> Result<Self, AxTreeError> {
        if !is_valid_designator(designator) {
            return Err(AxTreeError::InvalidStandardsRef(format!(
                "invalid designator {designator:?}: must be 2..={MAX_DESIGNATOR_BYTES} uppercase ASCII citation tokens (no prose)"
            )));
        }
        if !is_valid_edition(edition) {
            return Err(AxTreeError::InvalidStandardsRef(format!(
                "invalid edition {edition:?}: must be a 4-digit ASCII year"
            )));
        }
        if !is_valid_clause(clause) {
            return Err(AxTreeError::InvalidStandardsRef(format!(
                "invalid clause {clause:?}: must be 1..=5 dot-separated clause numbers (<= {MAX_CLAUSE_BYTES} bytes, no prose)"
            )));
        }
        Ok(Self { designator: designator.to_string(), edition: edition.to_string(), clause: clause.to_string() })
    }

    /// Standard designator (e.g. `"ISO 14253-1"`, `"ASME Y14.5"`, `"ISO 1101"`).
    pub fn designator(&self) -> &str {
        &self.designator
    }

    /// Four-digit publication edition year (e.g. `"2017"`).
    pub fn edition(&self) -> &str {
        &self.edition
    }

    /// Structured clause identifier (e.g. `"5.2"`, `"8.2.2"`, `"A.3"`).
    pub fn clause(&self) -> &str {
        &self.clause
    }

    /// Citation-only summary string (`"{designator}:{edition} cl. {clause}"`, zero standards prose).
    pub fn citation_label(&self) -> String {
        format!("{}:{} cl. {}", self.designator, self.edition, self.clause)
    }

    /// Canonical RFC 8785 JSON object `{ "clause", "designator", "edition" }`.
    pub fn to_cvalue(&self) -> CValue {
        let mut m = BTreeMap::new();
        m.insert("clause".to_string(), CValue::Str(self.clause.clone()));
        m.insert("designator".to_string(), CValue::Str(self.designator.clone()));
        m.insert("edition".to_string(), CValue::Str(self.edition.clone()));
        CValue::Obj(m)
    }

    /// Parses and validates a [`StandardsRef`] from canonical JSON.
    pub fn from_cvalue(val: &CValue) -> Result<Self, AxTreeError> {
        let CValue::Obj(obj) = val else {
            return Err(AxTreeError::InvalidStandardsRef("standards_ref must be a JSON object".to_string()));
        };
        for key in obj.keys() {
            if !matches!(key.as_str(), "designator" | "edition" | "clause") {
                return Err(AxTreeError::InvalidStandardsRef(format!("unexpected standards_ref key {key:?}")));
            }
        }
        let get_str = |k: &str| -> Result<&str, AxTreeError> {
            match obj.get(k) {
                Some(CValue::Str(s)) => Ok(s.as_str()),
                _ => Err(AxTreeError::InvalidStandardsRef(format!("standards_ref missing string field {k:?}"))),
            }
        };
        Self::new(get_str("designator")?, get_str("edition")?, get_str("clause")?)
    }
}

impl fmt::Display for StandardsRef {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}:{} cl. {}", self.designator, self.edition, self.clause)
    }
}

fn is_valid_designator(s: &str) -> bool {
    let b = s.as_bytes();
    (2..=MAX_DESIGNATOR_BYTES).contains(&b.len())
        && b.first().is_some_and(u8::is_ascii_uppercase)
        && b.last() != Some(&b' ')
        && !s.contains("  ")
        && b.iter().all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || b" ./-".contains(c))
}

fn is_valid_edition(s: &str) -> bool {
    s.len() == 4 && s.bytes().all(|c| c.is_ascii_digit())
}

fn is_valid_clause_num(p: &str, zero_ok: bool) -> bool {
    let b = p.as_bytes();
    (1..=3).contains(&b.len())
        && b.iter().all(u8::is_ascii_digit)
        && (b.first() != Some(&b'0') || (zero_ok && b.len() == 1))
}

fn is_valid_clause(s: &str) -> bool {
    if s.is_empty() || s.len() > MAX_CLAUSE_BYTES {
        return false;
    }
    let mut parts = s.split('.');
    let first_ok = match parts.next() {
        Some(p) => is_valid_clause_num(p, false) || (p.len() == 1 && p.bytes().all(|c| c.is_ascii_uppercase())),
        None => false,
    };
    let mut count = 1usize;
    for p in parts {
        count = count.saturating_add(1);
        if count > 5 || !is_valid_clause_num(p, true) {
            return false;
        }
    }
    first_ok
}

// ------------------------------------------------------------------ Roles, State, Actions, Bounds

/// Closed set of upstream `accesskit 0.24.1` / `0.25.2` platform roles emitted by [`AxTree`].
///
/// Every variant's camelCase and PascalCase wire strings are verified members of `ACCESSKIT_ROLES`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum AccessKitRole {
    Window,
    Pane,
    Region,
    Toolbar,
    MenuBar,
    Menu,
    MenuItem,
    Dialog,
    Group,
    Heading,
    Button,
    Label,
    TextInput,
    PasswordInput,
    CheckBox,
    ComboBox,
    List,
    ListItem,
    Tree,
    TreeItem,
    Table,
    Row,
    ColumnHeader,
    RowHeader,
    Cell,
    Canvas,
    Status,
    Note,
    TabList,
    Tab,
    TabPanel,
}

impl AccessKitRole {
    /// Wire camelCase role string matching `accesskit 0.24.1` / `0.25.2` serde serialization.
    pub const fn as_camel_str(self) -> &'static str {
        match self {
            Self::Window => "window",
            Self::Pane => "pane",
            Self::Region => "region",
            Self::Toolbar => "toolbar",
            Self::MenuBar => "menuBar",
            Self::Menu => "menu",
            Self::MenuItem => "menuItem",
            Self::Dialog => "dialog",
            Self::Group => "group",
            Self::Heading => "heading",
            Self::Button => "button",
            Self::Label => "label",
            Self::TextInput => "textInput",
            Self::PasswordInput => "passwordInput",
            Self::CheckBox => "checkBox",
            Self::ComboBox => "comboBox",
            Self::List => "list",
            Self::ListItem => "listItem",
            Self::Tree => "tree",
            Self::TreeItem => "treeItem",
            Self::Table => "table",
            Self::Row => "row",
            Self::ColumnHeader => "columnHeader",
            Self::RowHeader => "rowHeader",
            Self::Cell => "cell",
            Self::Canvas => "canvas",
            Self::Status => "status",
            Self::Note => "note",
            Self::TabList => "tabList",
            Self::Tab => "tab",
            Self::TabPanel => "tabPanel",
        }
    }

    /// Canonical PascalCase role name matching `ACCESSKIT_ROLES`.
    pub const fn as_pascal_str(self) -> &'static str {
        match self {
            Self::Window => "Window",
            Self::Pane => "Pane",
            Self::Region => "Region",
            Self::Toolbar => "Toolbar",
            Self::MenuBar => "MenuBar",
            Self::Menu => "Menu",
            Self::MenuItem => "MenuItem",
            Self::Dialog => "Dialog",
            Self::Group => "Group",
            Self::Heading => "Heading",
            Self::Button => "Button",
            Self::Label => "Label",
            Self::TextInput => "TextInput",
            Self::PasswordInput => "PasswordInput",
            Self::CheckBox => "CheckBox",
            Self::ComboBox => "ComboBox",
            Self::List => "List",
            Self::ListItem => "ListItem",
            Self::Tree => "Tree",
            Self::TreeItem => "TreeItem",
            Self::Table => "Table",
            Self::Row => "Row",
            Self::ColumnHeader => "ColumnHeader",
            Self::RowHeader => "RowHeader",
            Self::Cell => "Cell",
            Self::Canvas => "Canvas",
            Self::Status => "Status",
            Self::Note => "Note",
            Self::TabList => "TabList",
            Self::Tab => "Tab",
            Self::TabPanel => "TabPanel",
        }
    }

    /// Returns `true` if this AccessKit role is inherently interactive (`audit_ui::is_interactive_role`).
    pub const fn is_interactive_role(self) -> bool {
        matches!(
            self,
            Self::Button
                | Self::CheckBox
                | Self::TextInput
                | Self::PasswordInput
                | Self::ComboBox
                | Self::Tab
                | Self::MenuItem
                | Self::TreeItem
        )
    }
}

/// Semantic accessibility roles covering both standard UI widgets and the 5 metrology roles
/// (`VIZ.SHELL.A11Y.AXTREE` Scope, `REQ-001`, `REQ-005`, `REQ-006`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum AxRole {
    // Standard UI roles
    Window,
    Panel,
    Region,
    Toolbar,
    MenuBar,
    Menu,
    MenuItem,
    Dialog,
    Group,
    Heading,
    Button,
    Text,
    TextField,
    CheckBox,
    ComboBox,
    List,
    ListItem,
    Tree,
    TreeItem,
    Table,
    Row,
    ColumnHeader,
    RowHeader,
    TableCell,
    Canvas,
    Status,
    TabList,
    Tab,
    TabPanel,
    // Metrology semantic roles (`REQ-005`, `REQ-006`)
    ValueOfRecord,
    NotDecidable,
    CataloguedState,
    Explanation,
    StatusChip,
}

impl AxRole {
    /// Canonical inspection & `audit-ui` role string.
    ///
    /// - Standard roles emit exact `ACCESSKIT_ROLES` PascalCase names (notably [`Self::Text`] emits
    ///   `"Label"`, never `"StaticText"`, and [`Self::Panel`] emits `"Pane"`).
    /// - Metrology roles emit exact `METROLOGY_ROLES` snake_case names (`"value_of_record"`,
    ///   `"not_decidable"`, `"catalogued_state"`, `"explanation"`, `"status_chip"`).
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Window => "Window",
            Self::Panel => "Pane",
            Self::Region => "Region",
            Self::Toolbar => "Toolbar",
            Self::MenuBar => "MenuBar",
            Self::Menu => "Menu",
            Self::MenuItem => "MenuItem",
            Self::Dialog => "Dialog",
            Self::Group => "Group",
            Self::Heading => "Heading",
            Self::Button => "Button",
            Self::Text => "Label",
            Self::TextField => "TextInput",
            Self::CheckBox => "CheckBox",
            Self::ComboBox => "ComboBox",
            Self::List => "List",
            Self::ListItem => "ListItem",
            Self::Tree => "Tree",
            Self::TreeItem => "TreeItem",
            Self::Table => "Table",
            Self::Row => "Row",
            Self::ColumnHeader => "ColumnHeader",
            Self::RowHeader => "RowHeader",
            Self::TableCell => "Cell",
            Self::Canvas => "Canvas",
            Self::Status => "Status",
            Self::TabList => "TabList",
            Self::Tab => "Tab",
            Self::TabPanel => "TabPanel",
            Self::ValueOfRecord => "value_of_record",
            Self::NotDecidable => "not_decidable",
            Self::CataloguedState => "catalogued_state",
            Self::Explanation => "explanation",
            Self::StatusChip => "status_chip",
        }
    }

    /// Parses a canonical role name or friendly alias (rejects unknown strings with [`AxTreeError::InvalidRole`]).
    pub fn parse(raw: &str) -> Result<Self, AxTreeError> {
        match raw {
            "Window" | "window" => Ok(Self::Window),
            "Pane" | "pane" | "Panel" | "panel" => Ok(Self::Panel),
            "Region" | "region" => Ok(Self::Region),
            "Toolbar" | "toolbar" => Ok(Self::Toolbar),
            "MenuBar" | "menuBar" => Ok(Self::MenuBar),
            "Menu" | "menu" => Ok(Self::Menu),
            "MenuItem" | "menuItem" => Ok(Self::MenuItem),
            "Dialog" | "dialog" => Ok(Self::Dialog),
            "Group" | "group" => Ok(Self::Group),
            "Heading" | "heading" => Ok(Self::Heading),
            "Button" | "button" => Ok(Self::Button),
            "Label" | "label" | "StaticText" | "Text" => Ok(Self::Text),
            "TextInput" | "textInput" | "TextField" | "PasswordInput" | "passwordInput" => Ok(Self::TextField),
            "CheckBox" | "checkBox" => Ok(Self::CheckBox),
            "ComboBox" | "comboBox" => Ok(Self::ComboBox),
            "List" | "list" => Ok(Self::List),
            "ListItem" | "listItem" => Ok(Self::ListItem),
            "Tree" | "tree" => Ok(Self::Tree),
            "TreeItem" | "treeItem" => Ok(Self::TreeItem),
            "Table" | "table" => Ok(Self::Table),
            "Row" | "row" => Ok(Self::Row),
            "ColumnHeader" | "columnHeader" => Ok(Self::ColumnHeader),
            "RowHeader" | "rowHeader" => Ok(Self::RowHeader),
            "Cell" | "cell" | "TableCell" => Ok(Self::TableCell),
            "Canvas" | "canvas" => Ok(Self::Canvas),
            "Status" | "status" => Ok(Self::Status),
            "TabList" | "tabList" => Ok(Self::TabList),
            "Tab" | "tab" => Ok(Self::Tab),
            "TabPanel" | "tabPanel" => Ok(Self::TabPanel),
            "value_of_record" => Ok(Self::ValueOfRecord),
            "not_decidable" => Ok(Self::NotDecidable),
            "catalogued_state" => Ok(Self::CataloguedState),
            "explanation" => Ok(Self::Explanation),
            "status_chip" => Ok(Self::StatusChip),
            _ => Err(AxTreeError::InvalidRole(format!("unknown AxRole {raw:?}"))),
        }
    }

    /// Returns `true` for the 5 metrology domain roles (`REQ-005`, `REQ-006`).
    pub const fn is_metrology(self) -> bool {
        matches!(
            self,
            Self::ValueOfRecord | Self::NotDecidable | Self::CataloguedState | Self::Explanation | Self::StatusChip
        )
    }

    /// Maps this semantic role to its nearest valid `accesskit 0.24.1` / `0.25.2` platform role.
    ///
    /// Context-aware guards:
    /// - [`Self::Text`] -> [`AccessKitRole::Label`] (never `"StaticText"`).
    /// - [`Self::ValueOfRecord`] -> [`AccessKitRole::Cell`] **only** inside a [`Self::Table`] ancestor,
    ///   otherwise [`AccessKitRole::Label`] (prevents `NS-A11Y-ORPHAN-TABLECELL`).
    /// - [`Self::NotDecidable`] -> [`AccessKitRole::Row`] when inside a [`Self::Table`] with children,
    ///   otherwise [`AccessKitRole::Status`].
    /// - [`Self::TextField`] with `secret == true` -> [`AccessKitRole::PasswordInput`].
    pub const fn to_accesskit_role(self, inside_table: bool, has_children: bool, secret: bool) -> AccessKitRole {
        match self {
            Self::Window => AccessKitRole::Window,
            Self::Panel => AccessKitRole::Pane,
            Self::Region => AccessKitRole::Region,
            Self::Toolbar => AccessKitRole::Toolbar,
            Self::MenuBar => AccessKitRole::MenuBar,
            Self::Menu => AccessKitRole::Menu,
            Self::MenuItem => AccessKitRole::MenuItem,
            Self::Dialog => AccessKitRole::Dialog,
            Self::Group => AccessKitRole::Group,
            Self::Heading => AccessKitRole::Heading,
            Self::Button => AccessKitRole::Button,
            Self::Text => AccessKitRole::Label,
            Self::TextField => {
                if secret {
                    AccessKitRole::PasswordInput
                } else {
                    AccessKitRole::TextInput
                }
            }
            Self::CheckBox => AccessKitRole::CheckBox,
            Self::ComboBox => AccessKitRole::ComboBox,
            Self::List => AccessKitRole::List,
            Self::ListItem => AccessKitRole::ListItem,
            Self::Tree => AccessKitRole::Tree,
            Self::TreeItem => AccessKitRole::TreeItem,
            Self::Table => AccessKitRole::Table,
            Self::Row => AccessKitRole::Row,
            Self::ColumnHeader => AccessKitRole::ColumnHeader,
            Self::RowHeader => AccessKitRole::RowHeader,
            Self::TableCell => AccessKitRole::Cell,
            Self::Canvas => AccessKitRole::Canvas,
            Self::Status => AccessKitRole::Status,
            Self::TabList => AccessKitRole::TabList,
            Self::Tab => AccessKitRole::Tab,
            Self::TabPanel => AccessKitRole::TabPanel,
            Self::ValueOfRecord => {
                if inside_table {
                    AccessKitRole::Cell
                } else {
                    AccessKitRole::Label
                }
            }
            Self::NotDecidable => {
                if inside_table && has_children {
                    AccessKitRole::Row
                } else {
                    AccessKitRole::Status
                }
            }
            Self::CataloguedState => AccessKitRole::Status,
            Self::Explanation => AccessKitRole::Note,
            Self::StatusChip => AccessKitRole::Status,
        }
    }

    /// Platform `roleDescription` emitted in `AccessKitTreeUpdate` for metrology roles.
    pub const fn role_description(self) -> Option<&'static str> {
        match self {
            Self::ValueOfRecord => Some("value_of_record"),
            Self::NotDecidable => Some("not_decidable"),
            Self::CataloguedState => Some("catalogued_state"),
            Self::Explanation => Some("explanation"),
            Self::StatusChip => Some("status_chip"),
            _ => None,
        }
    }

    /// Converts a declarative [`UiRole`] into its semantic [`AxRole`] (`StaticText` -> [`Self::Text`]).
    pub const fn from_ui_role(role: UiRole) -> Self {
        match role {
            UiRole::Window => Self::Window,
            UiRole::Region => Self::Region,
            UiRole::Toolbar => Self::Toolbar,
            UiRole::Heading => Self::Heading,
            UiRole::Button => Self::Button,
            UiRole::StaticText => Self::Text,
            UiRole::Tree => Self::Tree,
            UiRole::TreeItem => Self::TreeItem,
            UiRole::Table => Self::Table,
            UiRole::Row => Self::Row,
            UiRole::ColumnHeader => Self::ColumnHeader,
            UiRole::RowHeader => Self::RowHeader,
            UiRole::Cell => Self::TableCell,
            UiRole::Canvas => Self::Canvas,
            UiRole::Status => Self::Status,
        }
    }
}

/// Tri-state checkbox/toggle state (`REQ-001`, AccessKit `Toggled`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum CheckedState {
    False,
    True,
    Mixed,
}

impl CheckedState {
    /// Wire value matching AccessKit `Toggled` serialization (`"false" | "true" | "mixed"`).
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::False => "false",
            Self::True => "true",
            Self::Mixed => "mixed",
        }
    }
}

/// ARIA / AccessKit live-region politeness level.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum LiveRegion {
    #[default]
    Off,
    Polite,
    Assertive,
}

impl LiveRegion {
    /// Wire value matching AccessKit `Live` serialization (`"off" | "polite" | "assertive"`).
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Polite => "polite",
            Self::Assertive => "assertive",
        }
    }
}

/// Complete typed accessibility state for an [`AxNode`] (`REQ-001`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AxState {
    pub enabled: bool,
    pub focused: bool,
    pub keyboard_focusable: bool,
    pub interactive: bool,
    pub selected: Option<bool>,
    pub expanded: Option<bool>,
    pub checked: Option<CheckedState>,
    pub read_only: bool,
    pub hidden: bool,
    pub busy: bool,
    pub required: bool,
    pub modal: bool,
    pub live: LiveRegion,
    pub detail: Option<String>,
}

impl Default for AxState {
    fn default() -> Self {
        Self {
            enabled: true,
            focused: false,
            keyboard_focusable: false,
            interactive: false,
            selected: None,
            expanded: None,
            checked: None,
            read_only: false,
            hidden: false,
            busy: false,
            required: false,
            modal: false,
            live: LiveRegion::Off,
            detail: None,
        }
    }
}

impl AxState {
    /// Deterministic, always non-empty human- and machine-readable state summary.
    pub fn state_summary(&self) -> String {
        let mut out = String::with_capacity(32);
        let push_sep = |dst: &mut String, part: &str| {
            if !dst.is_empty() {
                dst.push_str(", ");
            }
            dst.push_str(part);
        };
        let primary = if self.enabled { "enabled" } else { "disabled" };
        push_sep(&mut out, primary);
        if self.focused {
            push_sep(&mut out, "focused");
        }
        if let Some(sel) = self.selected {
            push_sep(&mut out, if sel { "selected" } else { "unselected" });
        }
        if let Some(exp) = self.expanded {
            push_sep(&mut out, if exp { "expanded" } else { "collapsed" });
        }
        if let Some(chk) = self.checked {
            if !out.is_empty() {
                out.push_str(", ");
            }
            out.push_str("checked=");
            out.push_str(chk.as_str());
        }
        if self.read_only {
            push_sep(&mut out, "readonly");
        }
        if self.hidden {
            push_sep(&mut out, "hidden");
        }
        if self.busy {
            push_sep(&mut out, "busy");
        }
        if self.required {
            push_sep(&mut out, "required");
        }
        if self.modal {
            push_sep(&mut out, "modal");
        }
        if let Some(detail) = &self.detail {
            let trimmed = detail.trim();
            if !trimmed.is_empty() && !out.split(", ").any(|p| p == trimmed) {
                push_sep(&mut out, trimmed);
            }
        }
        out
    }

    fn to_flags_mask(&self, force_read_only: bool) -> u32 {
        let mut flags = 0u32;
        if self.hidden {
            flags |= FLAG_HIDDEN;
        }
        if self.required {
            flags |= FLAG_REQUIRED;
        }
        if self.busy {
            flags |= FLAG_BUSY;
        }
        if self.modal {
            flags |= FLAG_MODAL;
        }
        if self.read_only || force_read_only {
            flags |= FLAG_READ_ONLY;
        }
        if !self.enabled {
            flags |= FLAG_DISABLED;
        }
        flags & VALID_FLAGS_MASK
    }

    fn to_inspection_cvalue(&self) -> CValue {
        let mut m = BTreeMap::new();
        m.insert("busy".to_string(), CValue::Bool(self.busy));
        if let Some(chk) = self.checked {
            m.insert("checked".to_string(), CValue::Str(chk.as_str().to_string()));
        }
        if let Some(detail) = &self.detail {
            if !detail.is_empty() {
                m.insert("detail".to_string(), CValue::Str(detail.clone()));
            }
        }
        m.insert("enabled".to_string(), CValue::Bool(self.enabled));
        if let Some(exp) = self.expanded {
            m.insert("expanded".to_string(), CValue::Bool(exp));
        }
        m.insert("focused".to_string(), CValue::Bool(self.focused));
        m.insert("hidden".to_string(), CValue::Bool(self.hidden));
        m.insert("interactive".to_string(), CValue::Bool(self.interactive));
        m.insert("keyboard_focusable".to_string(), CValue::Bool(self.keyboard_focusable));
        if self.live != LiveRegion::Off {
            m.insert("live".to_string(), CValue::Str(self.live.as_str().to_string()));
        }
        m.insert("modal".to_string(), CValue::Bool(self.modal));
        m.insert("read_only".to_string(), CValue::Bool(self.read_only));
        m.insert("required".to_string(), CValue::Bool(self.required));
        if let Some(sel) = self.selected {
            m.insert("selected".to_string(), CValue::Bool(sel));
        }
        CValue::Obj(m)
    }
}

/// Supported widget actions aligned 1:1 with `accesskit 0.24.1` / `0.25.2` `Action` bit positions.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[repr(u32)]
pub enum AxAction {
    Click = 0,
    Focus = 1,
    Blur = 2,
    Collapse = 3,
    Expand = 4,
    CustomAction = 5,
    Decrement = 6,
    Increment = 7,
    ReplaceSelectedText = 10,
    ScrollIntoView = 15,
    SetValue = 20,
    ShowContextMenu = 21,
}

impl AxAction {
    /// Exact AccessKit `actions` bitmask bit (`1u32 << bit_position`).
    pub const fn bit_mask(self) -> u32 {
        1u32 << (self as u32)
    }

    /// Canonical PascalCase action name matching `ACCESSKIT_ACTIONS`.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Click => "Click",
            Self::Focus => "Focus",
            Self::Blur => "Blur",
            Self::Collapse => "Collapse",
            Self::Expand => "Expand",
            Self::CustomAction => "CustomAction",
            Self::Decrement => "Decrement",
            Self::Increment => "Increment",
            Self::ReplaceSelectedText => "ReplaceSelectedText",
            Self::ScrollIntoView => "ScrollIntoView",
            Self::SetValue => "SetValue",
            Self::ShowContextMenu => "ShowContextMenu",
        }
    }
}

/// Validated finite bounding box in window pixels (`width >= 0`, `height >= 0`, `|coord| <= MAX_AX_COORD`,
/// `-0.0` normalized to `+0.0`, bit-exact `Eq`/`Hash`).
#[derive(Debug, Clone, Copy)]
pub struct AxBounds {
    x: f64,
    y: f64,
    width: f64,
    height: f64,
}

impl AxBounds {
    /// Zero bounding box at origin `(0, 0, 0, 0)`.
    pub const ZERO: Self = Self { x: 0.0, y: 0.0, width: 0.0, height: 0.0 };

    /// Validates and constructs an [`AxBounds`], rejecting non-finite, negative width/height,
    /// or coordinates exceeding [`MAX_AX_COORD`].
    pub fn new(x: f64, y: f64, width: f64, height: f64) -> Result<Self, AxTreeError> {
        if !x.is_finite() || !y.is_finite() || !width.is_finite() || !height.is_finite() {
            return Err(AxTreeError::InvalidBounds("bounds coordinates must be finite".to_string()));
        }
        if width < 0.0 || height < 0.0 {
            return Err(AxTreeError::InvalidBounds(format!(
                "bounds width ({width}) and height ({height}) must be non-negative"
            )));
        }
        let x1 = x + width;
        let y1 = y + height;
        if !x1.is_finite()
            || !y1.is_finite()
            || x.abs() > MAX_AX_COORD
            || y.abs() > MAX_AX_COORD
            || width > MAX_AX_COORD
            || height > MAX_AX_COORD
            || x1.abs() > MAX_AX_COORD
            || y1.abs() > MAX_AX_COORD
        {
            return Err(AxTreeError::InvalidBounds(format!("bounds exceed MAX_AX_COORD ({MAX_AX_COORD})")));
        }
        Ok(Self {
            x: normalize_zero(x),
            y: normalize_zero(y),
            width: normalize_zero(width),
            height: normalize_zero(height),
        })
    }

    /// Fail-closed sanitizing constructor: non-finite values map to `0.0`, dimensions clamp to
    /// `0.0..=MAX_AX_COORD`, and endpoints clamp within `[-MAX_AX_COORD, MAX_AX_COORD]`.
    pub fn from_sanitized(x: f64, y: f64, width: f64, height: f64) -> Self {
        let sx = if x.is_finite() { normalize_zero(x.clamp(-MAX_AX_COORD, MAX_AX_COORD)) } else { 0.0 };
        let sy = if y.is_finite() { normalize_zero(y.clamp(-MAX_AX_COORD, MAX_AX_COORD)) } else { 0.0 };
        let max_w = (MAX_AX_COORD - sx).max(0.0);
        let max_h = (MAX_AX_COORD - sy).max(0.0);
        let sw = if width.is_finite() && width > 0.0 { normalize_zero(width.min(max_w)) } else { 0.0 };
        let sh = if height.is_finite() && height > 0.0 { normalize_zero(height.min(max_h)) } else { 0.0 };
        Self { x: sx, y: sy, width: sw, height: sh }
    }

    /// Constructs physical pixel bounds from a logical origin, [`LogicalSize`], and [`EffectiveScale`].
    pub fn from_logical_and_scale(x_logical: f64, y_logical: f64, size: LogicalSize, scale: EffectiveScale) -> Self {
        let f = scale.factor();
        Self::from_sanitized(x_logical * f, y_logical * f, size.width() * f, size.height() * f)
    }

    /// Left coordinate in window pixels.
    pub const fn x(self) -> f64 {
        self.x
    }

    /// Top coordinate in window pixels.
    pub const fn y(self) -> f64 {
        self.y
    }

    /// Non-negative width in window pixels.
    pub const fn width(self) -> f64 {
        self.width
    }

    /// Non-negative height in window pixels.
    pub const fn height(self) -> f64 {
        self.height
    }

    /// Converts to wire-exact `accesskit::Rect { x0, y0, x1, y1 }`.
    pub fn to_accesskit_rect(self) -> AccessKitRect {
        AccessKitRect {
            x0: self.x,
            y0: self.y,
            x1: normalize_zero(self.x + self.width),
            y1: normalize_zero(self.y + self.height),
        }
    }

    /// Canonical inspection JSON object `{ "h", "w", "x", "y" }`.
    pub fn to_inspection_cvalue(self) -> CValue {
        let mut m = BTreeMap::new();
        m.insert("h".to_string(), CValue::Num(self.height));
        m.insert("w".to_string(), CValue::Num(self.width));
        m.insert("x".to_string(), CValue::Num(self.x));
        m.insert("y".to_string(), CValue::Num(self.y));
        CValue::Obj(m)
    }
}

impl Default for AxBounds {
    fn default() -> Self {
        Self::ZERO
    }
}

impl PartialEq for AxBounds {
    fn eq(&self, other: &Self) -> bool {
        self.x.to_bits() == other.x.to_bits()
            && self.y.to_bits() == other.y.to_bits()
            && self.width.to_bits() == other.width.to_bits()
            && self.height.to_bits() == other.height.to_bits()
    }
}

impl Eq for AxBounds {}

impl Hash for AxBounds {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.x.to_bits().hash(state);
        self.y.to_bits().hash(state);
        self.width.to_bits().hash(state);
        self.height.to_bits().hash(state);
    }
}

fn normalize_zero(v: f64) -> f64 {
    if v == 0.0 {
        0.0
    } else {
        v
    }
}

/// Structural position/grid/set metadata projected onto AccessKit properties.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AxPositionMeta {
    pub row_index: Option<u32>,
    pub column_index: Option<u32>,
    pub row_count: Option<u32>,
    pub column_count: Option<u32>,
    pub level: Option<u32>,
    pub position_in_set: Option<u32>,
    pub size_of_set: Option<u32>,
    pub orientation: Option<&'static str>,
}

/// Metrology and control-channel semantic attributes attached to an [`AxNode`]
/// (`VIZ.SHELL.A11Y.AXTREE` Scope, `REQ-004`..`REQ-006`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AxAttrs {
    pub command: Option<CommandId>,
    pub reason_code: Option<String>,
    pub standards_ref: Option<StandardsRef>,
    pub basis: Option<EvaluationBasis>,
    pub entity_id: Option<String>,
    pub message_id: Option<MessageId>,
    pub secret: bool,
    pub description: Option<String>,
    pub position: Option<AxPositionMeta>,
    pub keyboard_shortcut: Option<String>,
}

impl AxAttrs {
    fn to_inspection_cvalue(&self, redact_secrets: bool) -> CValue {
        let mut m = BTreeMap::new();
        if let Some(basis) = self.basis {
            m.insert("basis".to_string(), CValue::Str(basis.as_str().to_string()));
        }
        if let Some(cmd) = &self.command {
            m.insert("command".to_string(), CValue::Str(cmd.as_str().to_string()));
        }
        if let Some(desc) = &self.description {
            if !desc.is_empty() {
                let text = if self.secret && redact_secrets { REDACTED_VALUE.to_string() } else { desc.clone() };
                m.insert("description".to_string(), CValue::Str(text));
            }
        }
        if let Some(eid) = &self.entity_id {
            if !eid.is_empty() {
                m.insert("entity_id".to_string(), CValue::Str(eid.clone()));
            }
        }
        if let Some(ks) = &self.keyboard_shortcut {
            if !ks.is_empty() && !(self.secret && redact_secrets) {
                m.insert("keyboard_shortcut".to_string(), CValue::Str(ks.clone()));
            }
        }
        if let Some(mid) = &self.message_id {
            m.insert("message_id".to_string(), CValue::Str(mid.as_str().to_string()));
        }
        if let Some(rc) = &self.reason_code {
            m.insert("reason_code".to_string(), CValue::Str(rc.clone()));
        }
        m.insert("secret".to_string(), CValue::Bool(self.secret));
        if let Some(sref) = &self.standards_ref {
            m.insert("standards_ref".to_string(), sref.to_cvalue());
        }
        CValue::Obj(m)
    }
}

/// One node in the per-frame semantic widget tree (`NODE.md` Scope & Design).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AxNode {
    pub id: WidgetId,
    pub accesskit_id: AxNodeId,
    pub parent_id: Option<WidgetId>,
    pub role: AxRole,
    pub name: String,
    pub state: AxState,
    pub value: Option<String>,
    pub bounds: AxBounds,
    pub actions: BTreeSet<AxAction>,
    pub attrs: AxAttrs,
    pub children: Vec<WidgetId>,
}

/// Non-fatal per-frame diagnostic recorded while building an [`AxTree`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AxDiagnostic {
    /// `REQ-003`, `AC-3`: two or more widgets shared an ID; subsequent occurrences were suffixed `#dup<n>`.
    DuplicateWidgetId { original: String, assigned: WidgetId, occurrence: usize, panel_id: String },
    /// Widget had an empty or whitespace-only accessible name (truthfully preserved for `A11Y.AUDIT`).
    EmptyAccessibleName { id: WidgetId, role: AxRole },
    /// Non-finite or out-of-range bounds were sanitized fail-closed.
    InvalidBounds { id: WidgetId, detail: String },
}

impl AxDiagnostic {
    /// Canonical JSON representation for inspection reports.
    pub fn to_cvalue(&self) -> CValue {
        let mut m = BTreeMap::new();
        match self {
            Self::DuplicateWidgetId { original, assigned, occurrence, panel_id } => {
                m.insert("assigned".to_string(), CValue::Str(assigned.as_str().to_string()));
                m.insert("code".to_string(), CValue::Str("DuplicateWidgetId".to_string()));
                m.insert("occurrence".to_string(), CValue::Num(*occurrence as f64));
                m.insert("original".to_string(), CValue::Str(original.clone()));
                m.insert("panel_id".to_string(), CValue::Str(panel_id.clone()));
            }
            Self::EmptyAccessibleName { id, role } => {
                m.insert("code".to_string(), CValue::Str("EmptyAccessibleName".to_string()));
                m.insert("id".to_string(), CValue::Str(id.as_str().to_string()));
                m.insert("role".to_string(), CValue::Str(role.as_str().to_string()));
            }
            Self::InvalidBounds { id, detail } => {
                m.insert("code".to_string(), CValue::Str("InvalidBounds".to_string()));
                m.insert("detail".to_string(), CValue::Str(detail.clone()));
                m.insert("id".to_string(), CValue::Str(id.as_str().to_string()));
            }
        }
        CValue::Obj(m)
    }
}

// ------------------------------------------------------------------ AccessKit Wire Types (`accesskit 0.24.1` / `0.25.2`)

/// Wire-exact `accesskit::Rect` (`{ x0, y0, x1, y1 }`).
#[derive(Debug, Clone, Copy)]
pub struct AccessKitRect {
    pub x0: f64,
    pub y0: f64,
    pub x1: f64,
    pub y1: f64,
}

impl AccessKitRect {
    /// Canonical JSON object `{ "x0", "x1", "y0", "y1" }`.
    pub fn to_cvalue(self) -> CValue {
        let mut m = BTreeMap::new();
        m.insert("x0".to_string(), CValue::Num(self.x0));
        m.insert("x1".to_string(), CValue::Num(self.x1));
        m.insert("y0".to_string(), CValue::Num(self.y0));
        m.insert("y1".to_string(), CValue::Num(self.y1));
        CValue::Obj(m)
    }
}

impl PartialEq for AccessKitRect {
    fn eq(&self, other: &Self) -> bool {
        self.x0.to_bits() == other.x0.to_bits()
            && self.y0.to_bits() == other.y0.to_bits()
            && self.x1.to_bits() == other.x1.to_bits()
            && self.y1.to_bits() == other.y1.to_bits()
    }
}

impl Eq for AccessKitRect {}

/// Wire-exact `accesskit::Tree` metadata (`{ root, toolkitName, toolkitVersion }`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AccessKitTree {
    pub root: AxNodeId,
    pub toolkit_name: String,
    pub toolkit_version: String,
}

impl AccessKitTree {
    /// Canonical JSON object matching `accesskit::Tree`.
    pub fn to_cvalue(&self) -> CValue {
        let mut m = BTreeMap::new();
        m.insert("root".to_string(), self.root.to_cvalue());
        m.insert("toolkitName".to_string(), CValue::Str(self.toolkit_name.clone()));
        m.insert("toolkitVersion".to_string(), CValue::Str(self.toolkit_version.clone()));
        CValue::Obj(m)
    }
}

/// Wire-exact `accesskit::Node` projection containing strictly allowlisted AccessKit properties.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AccessKitNode {
    pub role: AccessKitRole,
    pub actions: u32,
    pub child_actions: u32,
    pub flags: u32,
    pub author_id: String,
    pub label: String,
    pub description: Option<String>,
    pub value: Option<String>,
    pub role_description: Option<String>,
    pub state_description: Option<String>,
    pub bounds: AccessKitRect,
    pub children: Vec<AxNodeId>,
    pub expanded: Option<bool>,
    pub selected: Option<bool>,
    pub toggled: Option<&'static str>,
    pub live: Option<&'static str>,
    pub position: Option<AxPositionMeta>,
    pub keyboard_shortcut: Option<String>,
}

impl AccessKitNode {
    /// Canonical JSON object matching `accesskit 0.24.1` / `0.25.2` wrapped-`properties` `Node` format.
    pub fn to_cvalue(&self) -> CValue {
        let mut props = BTreeMap::new();
        props.insert("authorId".to_string(), CValue::Str(self.author_id.clone()));
        props.insert("bounds".to_string(), self.bounds.to_cvalue());
        if !self.children.is_empty() {
            props.insert("children".to_string(), CValue::Arr(self.children.iter().map(|c| c.to_cvalue()).collect()));
        }
        if let Some(desc) = &self.description {
            if !desc.is_empty() {
                props.insert("description".to_string(), CValue::Str(desc.clone()));
            }
        }
        if let Some(exp) = self.expanded {
            props.insert("expanded".to_string(), CValue::Bool(exp));
        }
        if let Some(ks) = &self.keyboard_shortcut {
            if !ks.is_empty() {
                props.insert("keyboardShortcut".to_string(), CValue::Str(ks.clone()));
            }
        }
        props.insert("label".to_string(), CValue::Str(self.label.clone()));
        if let Some(live) = self.live {
            props.insert("live".to_string(), CValue::Str(live.to_string()));
        }
        if let Some(pos) = &self.position {
            if let Some(v) = pos.column_count {
                props.insert("columnCount".to_string(), CValue::Num(f64::from(v)));
            }
            if let Some(v) = pos.column_index {
                props.insert("columnIndex".to_string(), CValue::Num(f64::from(v)));
            }
            if let Some(v) = pos.level {
                props.insert("level".to_string(), CValue::Num(f64::from(v)));
            }
            if let Some(o) = pos.orientation {
                props.insert("orientation".to_string(), CValue::Str(o.to_string()));
            }
            if let Some(v) = pos.position_in_set {
                props.insert("positionInSet".to_string(), CValue::Num(f64::from(v)));
            }
            if let Some(v) = pos.row_count {
                props.insert("rowCount".to_string(), CValue::Num(f64::from(v)));
            }
            if let Some(v) = pos.row_index {
                props.insert("rowIndex".to_string(), CValue::Num(f64::from(v)));
            }
            if let Some(v) = pos.size_of_set {
                props.insert("sizeOfSet".to_string(), CValue::Num(f64::from(v)));
            }
        }
        if let Some(rd) = &self.role_description {
            if !rd.is_empty() {
                props.insert("roleDescription".to_string(), CValue::Str(rd.clone()));
            }
        }
        if let Some(sel) = self.selected {
            props.insert("selected".to_string(), CValue::Bool(sel));
        }
        if let Some(sd) = &self.state_description {
            if !sd.is_empty() {
                props.insert("stateDescription".to_string(), CValue::Str(sd.clone()));
            }
        }
        if let Some(t) = self.toggled {
            props.insert("toggled".to_string(), CValue::Str(t.to_string()));
        }
        if let Some(val) = &self.value {
            props.insert("value".to_string(), CValue::Str(val.clone()));
        }

        let mut node = BTreeMap::new();
        node.insert("actions".to_string(), CValue::Num(f64::from(self.actions & VALID_ACTIONS_MASK)));
        node.insert("childActions".to_string(), CValue::Num(f64::from(self.child_actions & VALID_ACTIONS_MASK)));
        node.insert("flags".to_string(), CValue::Num(f64::from(self.flags & VALID_FLAGS_MASK)));
        node.insert("properties".to_string(), CValue::Obj(props));
        node.insert("role".to_string(), CValue::Str(self.role.as_camel_str().to_string()));
        CValue::Obj(node)
    }
}

/// Wire-exact `accesskit::TreeUpdate` payload emitted by [`AxTree::to_accesskit_update`] and
/// [`AxTreeDiff::to_accesskit_update`], verified directly by `fid-northstar audit-ui`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AccessKitTreeUpdate {
    pub tree: Option<AccessKitTree>,
    pub tree_id: String,
    pub focus: AxNodeId,
    pub nodes: Vec<(AxNodeId, AccessKitNode)>,
}

impl AccessKitTreeUpdate {
    /// Set of all `authorId` widget identifiers carried by this update (`AC-5`).
    pub fn author_id_set(&self) -> BTreeSet<String> {
        self.nodes.iter().map(|(_, n)| n.author_id.clone()).collect()
    }

    /// Canonical RFC 8785 JSON value matching `audit_ui::A11yInputFormat::AccessKitTreeUpdate`.
    pub fn to_cvalue(&self) -> CValue {
        let nodes_arr: Vec<CValue> =
            self.nodes.iter().map(|(id, node)| CValue::Arr(vec![id.to_cvalue(), node.to_cvalue()])).collect();
        let mut root = BTreeMap::new();
        root.insert("focus".to_string(), self.focus.to_cvalue());
        root.insert("nodes".to_string(), CValue::Arr(nodes_arr));
        if let Some(tree) = &self.tree {
            root.insert("tree".to_string(), tree.to_cvalue());
        }
        root.insert("treeId".to_string(), CValue::Str(self.tree_id.clone()));
        CValue::Obj(root)
    }

    /// Canonical RFC 8785 JSON bytes of this platform update.
    pub fn to_canonical_json(&self) -> Result<Vec<u8>, AxTreeError> {
        to_canonical_bytes(&self.to_cvalue()).map_err(|e| AxTreeError::Serialization(e.to_string()))
    }
}

// ------------------------------------------------------------------ Control-Channel Inspection Projection

/// Options governing control-channel inspection projection (`VIZ.SHELL.A11Y.UIHOST`, `AUTO.CTRL.TRACE`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InspectionOptions {
    /// When `true` (the default), any node with `attrs.secret == true` has its `value` and
    /// `attrs.description` replaced with [`REDACTED_VALUE`] (`"[REDACTED]"`).
    pub redact_secrets: bool,
}

impl Default for InspectionOptions {
    fn default() -> Self {
        Self { redact_secrets: true }
    }
}

/// One node in the control-channel inspection projection (`REQ-001`, `REQ-004`..`REQ-007`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InspectionNode {
    pub id: WidgetId,
    pub parent_id: Option<WidgetId>,
    pub role: AxRole,
    pub name: String,
    pub enabled: bool,
    pub focused: bool,
    pub keyboard_focusable: bool,
    pub interactive: bool,
    pub state: AxState,
    pub state_summary: String,
    pub value: Option<String>,
    pub bounds: AxBounds,
    pub actions: Vec<AxAction>,
    pub attrs: AxAttrs,
    pub children: Vec<WidgetId>,
}

impl InspectionNode {
    fn to_cvalue(&self, redact_secrets: bool) -> CValue {
        let mut m = BTreeMap::new();
        m.insert(
            "actions".to_string(),
            CValue::Arr(self.actions.iter().map(|a| CValue::Str(a.as_str().to_string())).collect()),
        );
        m.insert("attrs".to_string(), self.attrs.to_inspection_cvalue(redact_secrets));
        m.insert("bounds".to_string(), self.bounds.to_inspection_cvalue());
        m.insert(
            "children".to_string(),
            CValue::Arr(self.children.iter().map(|c| CValue::Str(c.as_str().to_string())).collect()),
        );
        m.insert("enabled".to_string(), CValue::Bool(self.enabled));
        m.insert("focused".to_string(), CValue::Bool(self.focused));
        m.insert("id".to_string(), CValue::Str(self.id.as_str().to_string()));
        m.insert("interactive".to_string(), CValue::Bool(self.interactive));
        m.insert("keyboard_focusable".to_string(), CValue::Bool(self.keyboard_focusable));
        m.insert("name".to_string(), CValue::Str(self.name.clone()));
        if let Some(p) = &self.parent_id {
            m.insert("parent_id".to_string(), CValue::Str(p.as_str().to_string()));
        }
        m.insert("role".to_string(), CValue::Str(self.role.as_str().to_string()));
        m.insert("state".to_string(), self.state.to_inspection_cvalue());
        m.insert("state_summary".to_string(), CValue::Str(self.state_summary.clone()));
        if let Some(v) = &self.value {
            m.insert("value".to_string(), CValue::Str(v.clone()));
        }
        CValue::Obj(m)
    }
}

/// Complete or rooted-subtree control-channel inspection projection (`VIZ.SHELL.A11Y.UIHOST`, `AC-1`, `AC-5`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InspectionTree {
    pub root: WidgetId,
    pub focus: Option<WidgetId>,
    pub nodes: Vec<InspectionNode>,
    pub diagnostics: Vec<AxDiagnostic>,
    redact_secrets: bool,
}

impl InspectionTree {
    /// Deterministic pre-order list of all widget IDs in this inspection projection (`AC-1`).
    pub fn widget_ids(&self) -> Vec<String> {
        self.nodes.iter().map(|n| n.id.as_str().to_string()).collect()
    }

    /// Set of all [`WidgetId`]s in this inspection projection (`AC-5`).
    pub fn widget_id_set(&self) -> BTreeSet<WidgetId> {
        self.nodes.iter().map(|n| n.id.clone()).collect()
    }

    /// Looks up a node by exact [`WidgetId`].
    pub fn get(&self, id: &WidgetId) -> Option<&InspectionNode> {
        self.nodes.iter().find(|n| &n.id == id)
    }

    /// Looks up a node by exact widget ID string.
    pub fn get_str(&self, id: &str) -> Option<&InspectionNode> {
        self.nodes.iter().find(|n| n.id.as_str() == id)
    }

    /// Canonical RFC 8785 JSON value (`format: "fid.a11y.inspection"`, `schema: 1`).
    pub fn to_cvalue(&self) -> CValue {
        let mut root = BTreeMap::new();
        root.insert(
            "diagnostics".to_string(),
            CValue::Arr(self.diagnostics.iter().map(AxDiagnostic::to_cvalue).collect()),
        );
        root.insert(
            "focus".to_string(),
            match &self.focus {
                Some(id) => CValue::Str(id.as_str().to_string()),
                None => CValue::Null,
            },
        );
        root.insert("format".to_string(), CValue::Str("fid.a11y.inspection".to_string()));
        root.insert(
            "nodes".to_string(),
            CValue::Arr(self.nodes.iter().map(|n| n.to_cvalue(self.redact_secrets)).collect()),
        );
        root.insert("root".to_string(), CValue::Str(self.root.as_str().to_string()));
        root.insert("schema".to_string(), CValue::Num(1.0));
        CValue::Obj(root)
    }

    /// Canonical RFC 8785 JSON bytes of this inspection projection.
    pub fn to_canonical_json(&self) -> Result<Vec<u8>, AxTreeError> {
        to_canonical_bytes(&self.to_cvalue()).map_err(|e| AxTreeError::Serialization(e.to_string()))
    }
}

// ------------------------------------------------------------------ Node Spec & Builder

/// Declarative input specification for adding a single node directly to [`AxTreeBuilder`].
#[derive(Debug, Clone)]
pub struct AxNodeSpec {
    pub id: String,
    pub role: AxRole,
    pub name: String,
    pub state: AxState,
    pub value: Option<String>,
    pub bounds: AxBounds,
    pub actions: BTreeSet<AxAction>,
    pub attrs: AxAttrs,
}

impl AxNodeSpec {
    /// Creates a minimal node specification with default enabled state and zero bounds.
    pub fn new(id: impl Into<String>, role: AxRole, name: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            role,
            name: name.into(),
            state: AxState::default(),
            value: None,
            bounds: AxBounds::ZERO,
            actions: BTreeSet::new(),
            attrs: AxAttrs::default(),
        }
    }
}

const EMPTY_SLOT: u32 = u32::MAX;

/// Deterministic, zero-`RandomState` open-addressed index table mapping widget ID strings
/// (stored in `nodes[idx].id`) to arena indices (`0..MAX_AX_NODES`) in O(1) expected time.
#[derive(Debug, Clone)]
struct DeterministicIdTable {
    slots: Vec<u32>,
    count: usize,
}

impl DeterministicIdTable {
    fn with_capacity(expected_nodes: usize) -> Self {
        let min_slots = expected_nodes.saturating_mul(2).max(16).next_power_of_two();
        Self { slots: vec![EMPTY_SLOT; min_slots], count: 0 }
    }

    fn find(&self, nodes: &[AxNode], id: &str) -> Option<usize> {
        let len = self.slots.len();
        if len == 0 {
            return None;
        }
        let mask = len - 1;
        let mut pos = (fnv1a_64(id.as_bytes()) as usize) & mask;
        for _ in 0..len {
            let slot = self.slots[pos];
            if slot == EMPTY_SLOT {
                return None;
            }
            let idx = slot as usize;
            if let Some(node) = nodes.get(idx) {
                if node.id.as_str() == id {
                    return Some(idx);
                }
            }
            pos = (pos + 1) & mask;
        }
        None
    }

    fn grow(&mut self, existing_nodes: &[AxNode]) {
        let new_len = self.slots.len().saturating_mul(2).max(16);
        let mask = new_len - 1;
        let mut new_slots = vec![EMPTY_SLOT; new_len];
        for (i, node) in existing_nodes.iter().enumerate() {
            let mut pos = (fnv1a_64(node.id.as_str().as_bytes()) as usize) & mask;
            for _ in 0..new_len {
                if new_slots[pos] == EMPTY_SLOT {
                    new_slots[pos] = i as u32;
                    break;
                }
                pos = (pos + 1) & mask;
            }
        }
        self.slots = new_slots;
        self.count = existing_nodes.len();
    }

    fn insert(&mut self, nodes: &[AxNode], id: &str, idx: usize) {
        if self.count.saturating_add(1).saturating_mul(10) >= self.slots.len().saturating_mul(7) {
            self.grow(&nodes[..idx]);
        }
        let len = self.slots.len();
        let mask = len - 1;
        let mut pos = (fnv1a_64(id.as_bytes()) as usize) & mask;
        for _ in 0..len {
            if self.slots[pos] == EMPTY_SLOT {
                self.slots[pos] = idx as u32;
                self.count = self.count.saturating_add(1);
                return;
            }
            pos = (pos + 1) & mask;
        }
    }
}

/// Per-frame builder assembling an immutable [`AxTree`] with O(1) indexed arena storage,
/// structural duplicate-ID disambiguation (`#dup<n>`), and C6 untrusted text sanitization.
pub struct AxTreeBuilder {
    nodes: Vec<AxNode>,
    id_table: DeterministicIdTable,
    ax_entries: Vec<(AxNodeId, usize)>,
    dup_counts: BTreeMap<String, usize>,
    children_indices: Vec<Vec<usize>>,
    parent_indices: Vec<Option<usize>>,
    depths: Vec<usize>,
    last_parent_idx: Option<usize>,
    diagnostics: Vec<AxDiagnostic>,
}

impl AxTreeBuilder {
    /// Starts a new frame tree rooted at `shell.window` with accessible `window_name` and `bounds`.
    pub fn new(window_name: &str, bounds: AxBounds) -> Self {
        Self::with_capacity(window_name, bounds, 32)
    }

    /// Starts a new frame tree with pre-allocated arena capacity for `capacity` nodes.
    pub fn with_capacity(window_name: &str, bounds: AxBounds, capacity: usize) -> Self {
        let cap = capacity.max(1);
        let root_id = WidgetId(Arc::from(SHELL_WINDOW_ID));
        let root_ax_id = AxNodeId::from_widget_id(&root_id);
        let clean_name = sanitize_bounded_text(window_name);
        let mut diagnostics = Vec::new();
        if clean_name.trim().is_empty() {
            diagnostics.push(AxDiagnostic::EmptyAccessibleName { id: root_id.clone(), role: AxRole::Window });
        }
        let root_node = AxNode {
            id: root_id,
            accesskit_id: root_ax_id,
            parent_id: None,
            role: AxRole::Window,
            name: clean_name,
            state: AxState { enabled: true, ..AxState::default() },
            value: None,
            bounds,
            actions: BTreeSet::new(),
            attrs: AxAttrs::default(),
            children: Vec::new(),
        };
        let mut nodes = Vec::with_capacity(cap);
        nodes.push(root_node);
        let mut id_table = DeterministicIdTable::with_capacity(cap);
        id_table.insert(&nodes, SHELL_WINDOW_ID, 0);
        let mut ax_entries = Vec::with_capacity(cap);
        ax_entries.push((root_ax_id, 0));
        let mut children_indices = Vec::with_capacity(cap);
        children_indices.push(Vec::new());
        let mut parent_indices = Vec::with_capacity(cap);
        parent_indices.push(None);
        let mut depths = Vec::with_capacity(cap);
        depths.push(0);

        Self {
            nodes,
            id_table,
            ax_entries,
            dup_counts: BTreeMap::new(),
            children_indices,
            parent_indices,
            depths,
            last_parent_idx: Some(0),
            diagnostics,
        }
    }

    /// Returns the root `shell.window` [`WidgetId`].
    pub fn root_id(&self) -> &WidgetId {
        &self.nodes[0].id
    }

    /// Updates the root window node's state detail text (C6-sanitized).
    pub fn set_root_detail(&mut self, detail: &str) {
        let clean = sanitize_bounded_text(detail);
        self.nodes[0].state.detail = if clean.trim().is_empty() { None } else { Some(clean) };
    }

    fn resolve_parent_idx(&mut self, parent_id: &WidgetId) -> Result<usize, AxTreeError> {
        if let Some(cached) = self.last_parent_idx {
            if let Some(node) = self.nodes.get(cached) {
                if node.id == *parent_id {
                    return Ok(cached);
                }
            }
        }
        let Some(parent_idx) = self.id_table.find(&self.nodes, parent_id.as_str()) else {
            return Err(AxTreeError::UnknownWidget(parent_id.as_str().to_string()));
        };
        self.last_parent_idx = Some(parent_idx);
        Ok(parent_idx)
    }

    /// Adds a single node directly under `parent_id`, returning its resolved [`WidgetId`]
    /// (which carries `#dup<n>` if it collided with an earlier node in this frame).
    pub fn add_node(&mut self, parent_id: &WidgetId, spec: AxNodeSpec) -> Result<WidgetId, AxTreeError> {
        let parent_idx = self.resolve_parent_idx(parent_id)?;
        let (assigned, _) = self.insert_spec(parent_idx, spec, false)?;
        Ok(assigned)
    }

    /// Adds a node permitting a pre-existing `#dup<n>` suffix in `spec.id` (for testing collision skip).
    pub fn add_node_allowing_dup(&mut self, parent_id: &WidgetId, spec: AxNodeSpec) -> Result<WidgetId, AxTreeError> {
        let parent_idx = self.resolve_parent_idx(parent_id)?;
        let (assigned, _) = self.insert_spec(parent_idx, spec, true)?;
        Ok(assigned)
    }

    /// Adds a panel container (`<panel_id>`) and recursively adds its declarative [`UiNode`] subtree,
    /// binding optional per-widget [`AxBounds`] from `bounds_by_id`.
    pub fn add_panel(
        &mut self,
        panel_id: &PanelId,
        panel_name: &str,
        title_message_id: Option<MessageId>,
        panel_bounds: AxBounds,
        ui_nodes: &[UiNode],
        bounds_by_id: &BTreeMap<String, AxBounds>,
    ) -> Result<WidgetId, AxTreeError> {
        let mut panel_spec = AxNodeSpec::new(panel_id.as_str(), AxRole::Panel, panel_name);
        panel_spec.bounds = panel_bounds;
        panel_spec.state.detail = Some("open".to_string());
        panel_spec.attrs.message_id = title_message_id;
        let (assigned_panel_id, panel_idx) = self.insert_spec(0, panel_spec, false)?;
        self.add_ui_nodes_under_idx(panel_idx, ui_nodes, bounds_by_id)?;
        Ok(assigned_panel_id)
    }

    /// Recursively attaches declarative [`UiNode`]s under an already-inserted parent [`WidgetId`].
    pub fn add_ui_nodes(
        &mut self,
        parent_id: &WidgetId,
        ui_nodes: &[UiNode],
        bounds_by_id: &BTreeMap<String, AxBounds>,
    ) -> Result<(), AxTreeError> {
        let parent_idx = self.resolve_parent_idx(parent_id)?;
        self.add_ui_nodes_under_idx(parent_idx, ui_nodes, bounds_by_id)
    }

    fn add_ui_nodes_under_idx(
        &mut self,
        parent_idx: usize,
        ui_nodes: &[UiNode],
        bounds_by_id: &BTreeMap<String, AxBounds>,
    ) -> Result<(), AxTreeError> {
        for ui in ui_nodes {
            let role = ui.ax.role_override.unwrap_or_else(|| AxRole::from_ui_role(ui.role));
            let enabled = !ui.ax.disabled;
            let read_only = ui.ax.read_only || matches!(role, AxRole::ValueOfRecord);
            let bounds = bounds_by_id.get(&ui.widget_id).copied().unwrap_or_else(|| {
                AxBounds::from_sanitized(0.0, 0.0, ui.logical_size.width(), ui.logical_size.height())
            });

            let state = AxState {
                enabled,
                focused: false,
                keyboard_focusable: ui.keyboard_focusable && enabled,
                interactive: ui.interactive,
                selected: ui.ax.selected,
                expanded: ui.ax.expanded,
                checked: ui.ax.checked,
                read_only,
                hidden: ui.ax.hidden,
                busy: ui.ax.busy,
                required: ui.ax.required,
                modal: ui.ax.modal,
                live: ui.ax.live,
                detail: if ui.state_summary.trim().is_empty() { None } else { Some(ui.state_summary.clone()) },
            };

            let attrs = AxAttrs {
                command: ui.ax.command.clone(),
                reason_code: ui.ax.reason_code.clone(),
                standards_ref: ui.ax.standards_ref.clone(),
                basis: ui.ax.basis,
                entity_id: ui.ax.entity_id.clone(),
                message_id: ui.ax.message_id.clone(),
                secret: ui.ax.secret,
                description: ui.ax.description.clone(),
                position: ui.ax.position.clone(),
                keyboard_shortcut: ui.ax.keyboard_shortcut.clone(),
            };

            let spec = AxNodeSpec {
                id: ui.widget_id.clone(),
                role,
                name: ui.label.clone(),
                state,
                value: ui.ax.value.clone(),
                bounds,
                actions: ui.ax.actions.clone(),
                attrs,
            };

            let (_assigned, child_parent_idx) = self.insert_spec(parent_idx, spec, false)?;
            if !ui.children.is_empty() {
                self.add_ui_nodes_under_idx(child_parent_idx, &ui.children, bounds_by_id)?;
            }
        }
        Ok(())
    }

    fn insert_spec(
        &mut self,
        parent_idx: usize,
        mut spec: AxNodeSpec,
        allow_dup_input: bool,
    ) -> Result<(WidgetId, usize), AxTreeError> {
        if self.nodes.len() >= MAX_AX_NODES {
            return Err(AxTreeError::MaxNodesExceeded { limit: MAX_AX_NODES });
        }
        let depth = self.depths[parent_idx].saturating_add(1);
        if depth > MAX_AX_DEPTH {
            return Err(AxTreeError::MaxDepthExceeded { limit: MAX_AX_DEPTH });
        }

        if let Some(rc) = &spec.attrs.reason_code {
            validate_reason_code(rc)?;
        }

        // Validate widget ID and probe deterministic O(1) index table before allocating `WidgetId`.
        if allow_dup_input {
            let _ = WidgetId::parse_allowing_dup(&spec.id)?;
        } else {
            if spec.id.contains('#') {
                return Err(AxTreeError::InvalidWidgetId(format!(
                    "user-supplied widget ID {:?} must not contain '#' (reserved for #dup<n>)",
                    spec.id
                )));
            }
            validate_base_widget_id(&spec.id)?;
        }

        let assigned_id = if self.id_table.find(&self.nodes, &spec.id).is_none() {
            WidgetId(Arc::from(spec.id.as_str()))
        } else {
            let base_key = spec.id.split('#').next().unwrap_or(&spec.id).to_string();
            let count = self.dup_counts.entry(base_key.clone()).or_insert(0);
            loop {
                *count = count.saturating_add(1);
                let candidate = WidgetId::with_dup_suffix(&base_key, *count)?;
                if self.id_table.find(&self.nodes, candidate.as_str()).is_none() {
                    self.diagnostics.push(AxDiagnostic::DuplicateWidgetId {
                        original: base_key,
                        assigned: candidate.clone(),
                        occurrence: *count,
                        panel_id: candidate.panel_id().to_string(),
                    });
                    break candidate;
                }
            }
        };

        // Sanitize all untrusted text fields under C6 and enforce MAX_AX_TEXT_BYTES (zero-alloc on clean ASCII).
        let clean_name = sanitize_bounded_owned(spec.name);
        if clean_name.trim().is_empty() {
            self.diagnostics.push(AxDiagnostic::EmptyAccessibleName { id: assigned_id.clone(), role: spec.role });
        }
        let clean_value = spec.value.map(sanitize_bounded_owned);
        spec.attrs.description = spec.attrs.description.map(sanitize_bounded_owned);
        spec.attrs.entity_id = spec.attrs.entity_id.map(sanitize_bounded_owned);
        spec.attrs.keyboard_shortcut = spec.attrs.keyboard_shortcut.map(sanitize_bounded_owned);
        spec.state.detail = spec.state.detail.and_then(|d| {
            let c = sanitize_bounded_owned(d);
            if c.trim().is_empty() {
                None
            } else {
                Some(c)
            }
        });
        if matches!(spec.role, AxRole::ValueOfRecord) {
            spec.state.read_only = true;
        }

        // Derive canonical action set consistent with enabled/focusable/interactive state.
        let mut actions = spec.actions;
        if spec.state.enabled {
            if spec.state.keyboard_focusable {
                actions.insert(AxAction::Focus);
            }
            if spec.state.interactive
                && matches!(
                    spec.role,
                    AxRole::Button
                        | AxRole::MenuItem
                        | AxRole::ListItem
                        | AxRole::TreeItem
                        | AxRole::Tab
                        | AxRole::CheckBox
                        | AxRole::ComboBox
                )
            {
                actions.insert(AxAction::Click);
            }
            if matches!(spec.role, AxRole::TextField) && !spec.state.read_only {
                actions.insert(AxAction::SetValue);
            }
            if let Some(exp) = spec.state.expanded {
                if exp {
                    actions.insert(AxAction::Collapse);
                } else {
                    actions.insert(AxAction::Expand);
                }
            }
        } else {
            spec.state.keyboard_focusable = false;
            actions.clear();
        }

        // Compute deterministic 53-bit AxNodeId (collisions resolved deterministically in `finish`).
        let ax_id = AxNodeId::from_widget_id(&assigned_id);

        let idx = self.nodes.len();
        let parent_widget_id = self.nodes[parent_idx].id.clone();
        self.nodes.push(AxNode {
            id: assigned_id.clone(),
            accesskit_id: ax_id,
            parent_id: Some(parent_widget_id),
            role: spec.role,
            name: clean_name,
            state: spec.state,
            value: clean_value,
            bounds: spec.bounds,
            actions,
            attrs: spec.attrs,
            children: Vec::new(),
        });
        self.id_table.insert(&self.nodes, assigned_id.as_str(), idx);
        self.nodes[parent_idx].children.push(assigned_id.clone());
        self.children_indices[parent_idx].push(idx);
        self.children_indices.push(Vec::new());
        self.parent_indices.push(Some(parent_idx));
        self.depths.push(depth);
        self.ax_entries.push((ax_id, idx));

        Ok((assigned_id, idx))
    }

    /// Finalizes the [`AxTree`], resolving deterministic 53-bit [`AxNodeId`] collision probes and
    /// a guaranteed-valid visible focus target.
    pub fn finish(
        mut self,
        focused_hint: Option<&WidgetId>,
        focused_panel: Option<&PanelId>,
    ) -> Result<AxTree, AxTreeError> {
        if self.nodes.is_empty() {
            return Err(AxTreeError::EmptyTree);
        }

        // Resolve any rare 53-bit hash collision deterministically in declaration order and build
        // a cache-contiguous sorted lookup index for O(log N) `get_by_accesskit_id`.
        self.ax_entries.sort_unstable_by_key(|&(id, idx)| (id, idx));
        let has_ax_collision = self.ax_entries.windows(2).any(|w| w[0].0 == w[1].0);
        if has_ax_collision {
            let mut used = BTreeSet::new();
            self.ax_entries.clear();
            for (idx, node) in self.nodes.iter_mut().enumerate() {
                let mut ax_id = node.accesskit_id;
                while !used.insert(ax_id) {
                    ax_id = ax_id.next_probe();
                }
                node.accesskit_id = ax_id;
                self.ax_entries.push((ax_id, idx));
            }
            self.ax_entries.sort_unstable_by_key(|&(id, _)| id);
        }

        let hidden_effective = compute_effective_hidden(&self.nodes, &self.parent_indices);
        let is_focus_eligible = |idx: usize| -> bool {
            let n = &self.nodes[idx];
            !hidden_effective[idx] && n.state.enabled && n.state.keyboard_focusable
        };
        let is_visible_enabled = |idx: usize| -> bool {
            let n = &self.nodes[idx];
            !hidden_effective[idx] && n.state.enabled
        };

        let mut resolved_idx: Option<usize> = None;

        // 1. Prefer explicit focused widget hint if visible & enabled & focusable (or visible panel/root).
        if let Some(hint) = focused_hint {
            if let Some(idx) = self.id_table.find(&self.nodes, hint.as_str()) {
                if is_focus_eligible(idx) || (idx == 0 && is_visible_enabled(idx)) {
                    resolved_idx = Some(idx);
                }
            }
        }

        // 2. Otherwise prefer first focusable widget inside focused_panel, then focused_panel itself.
        if resolved_idx.is_none() {
            if let Some(panel) = focused_panel {
                let panel_str = panel.as_str();
                for (idx, node) in self.nodes.iter().enumerate() {
                    if node.id.panel_id() == panel_str && is_focus_eligible(idx) {
                        resolved_idx = Some(idx);
                        break;
                    }
                }
                if resolved_idx.is_none() {
                    if let Some(pidx) = self.id_table.find(&self.nodes, panel.as_str()) {
                        if is_visible_enabled(pidx) {
                            resolved_idx = Some(pidx);
                        }
                    }
                }
            }
        }

        // 3. Otherwise first focusable visible enabled widget in pre-order.
        if resolved_idx.is_none() {
            for idx in 0..self.nodes.len() {
                if is_focus_eligible(idx) {
                    resolved_idx = Some(idx);
                    break;
                }
            }
        }

        // 4. Final fallback: root window node (always index 0).
        let focus_idx = resolved_idx.unwrap_or(0);
        for (idx, node) in self.nodes.iter_mut().enumerate() {
            node.state.focused = idx == focus_idx;
        }

        let root = self.nodes[0].id.clone();
        let focus = self.nodes[focus_idx].id.clone();
        Ok(AxTree {
            root,
            focus,
            nodes: self.nodes,
            id_table: self.id_table,
            by_ax_id: self.ax_entries,
            children_indices: self.children_indices,
            parent_indices: self.parent_indices,
            diagnostics: self.diagnostics,
        })
    }
}

fn is_clean_printable_ascii(s: &str) -> bool {
    s.as_bytes().iter().all(|&b| (0x20..0x7F).contains(&b))
}

fn sanitize_bounded_owned(raw: String) -> String {
    if raw.len() <= MAX_AX_TEXT_BYTES
        && (is_clean_printable_ascii(&raw) || !raw.chars().any(fid_types::text::is_forbidden_char))
    {
        return raw;
    }
    sanitize_bounded_text(&raw)
}

fn sanitize_bounded_text(raw: &str) -> String {
    let clean = sanitize_untrusted_text(raw);
    if clean.len() <= MAX_AX_TEXT_BYTES {
        return clean;
    }
    let mut end = MAX_AX_TEXT_BYTES;
    while end > 0 && !clean.is_char_boundary(end) {
        end -= 1;
    }
    clean[..end].to_string()
}

fn compute_effective_hidden(nodes: &[AxNode], parent_indices: &[Option<usize>]) -> Vec<bool> {
    let mut hidden = vec![false; nodes.len()];
    for idx in 0..nodes.len() {
        let parent_hidden = parent_indices[idx].is_some_and(|p| hidden[p]);
        hidden[idx] = parent_hidden || nodes[idx].state.hidden;
    }
    hidden
}

fn compute_inside_table(nodes: &[AxNode], parent_indices: &[Option<usize>]) -> Vec<bool> {
    let mut in_table = vec![false; nodes.len()];
    for idx in 0..nodes.len() {
        in_table[idx] = parent_indices[idx].is_some_and(|p| in_table[p] || matches!(nodes[p].role, AxRole::Table));
    }
    in_table
}

// ------------------------------------------------------------------ Immutable Single-Frame `AxTree`

/// Complete single-frame semantic widget tree (`VIZ.SHELL.A11Y.AXTREE`, `REQ-001`..`REQ-007`).
#[derive(Debug, Clone)]
pub struct AxTree {
    root: WidgetId,
    focus: WidgetId,
    nodes: Vec<AxNode>,
    id_table: DeterministicIdTable,
    by_ax_id: Vec<(AxNodeId, usize)>,
    children_indices: Vec<Vec<usize>>,
    parent_indices: Vec<Option<usize>>,
    diagnostics: Vec<AxDiagnostic>,
}

impl PartialEq for AxTree {
    fn eq(&self, other: &Self) -> bool {
        self.root == other.root
            && self.focus == other.focus
            && self.nodes == other.nodes
            && self.diagnostics == other.diagnostics
    }
}

impl Eq for AxTree {}

impl AxTree {
    fn index_of_str(&self, id: &str) -> Option<usize> {
        self.id_table.find(&self.nodes, id)
    }

    /// Root widget ID (`shell.window`).
    pub fn root_id(&self) -> &WidgetId {
        &self.root
    }

    /// Currently focused widget ID (guaranteed present in `self`).
    pub fn focus_id(&self) -> &WidgetId {
        &self.focus
    }

    /// AccessKit [`AxNodeId`] of the root node.
    pub fn root_accesskit_id(&self) -> AxNodeId {
        self.nodes[0].accesskit_id
    }

    /// AccessKit [`AxNodeId`] of the focused node.
    pub fn focus_accesskit_id(&self) -> AxNodeId {
        self.index_of_str(self.focus.as_str()).map_or(self.nodes[0].accesskit_id, |idx| self.nodes[idx].accesskit_id)
    }

    /// Total number of nodes in this frame tree.
    pub fn len(&self) -> usize {
        self.nodes.len()
    }

    /// Returns `true` if the tree has zero nodes.
    pub fn is_empty(&self) -> bool {
        self.nodes.is_empty()
    }

    /// Looks up a node by [`WidgetId`] in O(1) expected time.
    pub fn get(&self, id: &WidgetId) -> Option<&AxNode> {
        self.index_of_str(id.as_str()).map(|idx| &self.nodes[idx])
    }

    /// Looks up a node by widget ID string in O(1) expected time without allocating.
    pub fn get_str(&self, id: &str) -> Option<&AxNode> {
        self.index_of_str(id).map(|idx| &self.nodes[idx])
    }

    /// Looks up a node by its 53-bit [`AxNodeId`] in O(log N).
    pub fn get_by_accesskit_id(&self, id: AxNodeId) -> Option<&AxNode> {
        let pos = self.by_ax_id.binary_search_by_key(&id, |&(k, _)| k).ok()?;
        self.nodes.get(self.by_ax_id[pos].1)
    }

    /// Iterates every [`AxNode`] in deterministic pre-order (panel order -> declaration order).
    pub fn iter(&self) -> std::slice::Iter<'_, AxNode> {
        self.nodes.iter()
    }

    /// Returns all widget IDs in deterministic pre-order (`AC-1`, `ids-min.json`).
    pub fn widget_ids(&self) -> Vec<String> {
        self.nodes.iter().map(|n| n.id.as_str().to_string()).collect()
    }

    /// All diagnostics recorded during construction of this frame tree.
    pub fn diagnostics(&self) -> &[AxDiagnostic] {
        &self.diagnostics
    }

    /// Returns only [`AxDiagnostic::DuplicateWidgetId`] entries (`REQ-003`, `AC-3`).
    pub fn duplicate_diagnostics(&self) -> Vec<&AxDiagnostic> {
        self.diagnostics.iter().filter(|d| matches!(d, AxDiagnostic::DuplicateWidgetId { .. })).collect()
    }

    /// Returns `true` if any duplicate widget ID collision occurred in this frame.
    pub fn has_duplicates(&self) -> bool {
        self.diagnostics.iter().any(|d| matches!(d, AxDiagnostic::DuplicateWidgetId { .. }))
    }

    /// CI gate helper (`REQ-003`): fails with [`AxTreeError::DuplicateWidgetId`] if any duplicate
    /// widget ID was detected in this frame.
    pub fn assert_no_duplicates(&self) -> Result<(), AxTreeError> {
        for diag in &self.diagnostics {
            if let AxDiagnostic::DuplicateWidgetId { original, assigned, .. } = diag {
                return Err(AxTreeError::DuplicateWidgetId {
                    original: original.clone(),
                    assigned: assigned.as_str().to_string(),
                });
            }
        }
        Ok(())
    }

    /// Visible, enabled, keyboard-focusable widget IDs in deterministic pre-order (Tab order).
    pub fn focusable_order(&self) -> Vec<&WidgetId> {
        let hidden = compute_effective_hidden(&self.nodes, &self.parent_indices);
        self.nodes
            .iter()
            .enumerate()
            .filter(|(idx, n)| !hidden[*idx] && n.state.enabled && n.state.keyboard_focusable)
            .map(|(_, n)| &n.id)
            .collect()
    }

    fn accesskit_tree_meta(&self) -> AccessKitTree {
        AccessKitTree {
            root: self.root_accesskit_id(),
            toolkit_name: ACCESSKIT_TOOLKIT_NAME.to_string(),
            toolkit_version: ACCESSKIT_TOOLKIT_VERSION.to_string(),
        }
    }

    fn project_accesskit_node(&self, idx: usize, inside_table: bool) -> (AxNodeId, AccessKitNode) {
        let node = &self.nodes[idx];
        let child_indices = &self.children_indices[idx];
        let has_children = !child_indices.is_empty();
        let ak_role = node.role.to_accesskit_role(inside_table, has_children, node.attrs.secret);

        let mut actions_mask = 0u32;
        if node.state.enabled {
            for &act in &node.actions {
                actions_mask |= act.bit_mask();
            }
            if node.state.keyboard_focusable {
                actions_mask |= ACTION_FOCUS_BIT;
            }
            if node.state.interactive && ak_role.is_interactive_role() && (actions_mask & ACTION_CLICK_BIT) == 0 {
                // Ensure interactive standard buttons/checkboxes/tree items remain actionable.
                if matches!(
                    ak_role,
                    AccessKitRole::Button
                        | AccessKitRole::CheckBox
                        | AccessKitRole::ComboBox
                        | AccessKitRole::MenuItem
                        | AccessKitRole::Tab
                        | AccessKitRole::TreeItem
                ) {
                    actions_mask |= ACTION_CLICK_BIT;
                }
            }
        }

        let force_read_only = matches!(node.role, AxRole::ValueOfRecord);
        let flags = node.state.to_flags_mask(force_read_only);
        let children: Vec<AxNodeId> = child_indices.iter().map(|&c| self.nodes[c].accesskit_id).collect();

        // Structured platform description (never leaks secret values or copyrighted standards prose!).
        let description = build_platform_description(node);
        let value = if node.attrs.secret { None } else { node.value.clone() };

        let ak_node = AccessKitNode {
            role: ak_role,
            actions: actions_mask & VALID_ACTIONS_MASK,
            child_actions: 0,
            flags,
            author_id: node.id.as_str().to_string(),
            label: node.name.clone(),
            description,
            value,
            role_description: node.role.role_description().map(str::to_string),
            state_description: Some(node.state.state_summary()),
            bounds: node.bounds.to_accesskit_rect(),
            children,
            expanded: node.state.expanded,
            selected: node.state.selected,
            toggled: node.state.checked.map(CheckedState::as_str),
            live: if node.state.live == LiveRegion::Off { None } else { Some(node.state.live.as_str()) },
            position: node.attrs.position.clone(),
            keyboard_shortcut: if node.attrs.secret { None } else { node.attrs.keyboard_shortcut.clone() },
        };

        (node.accesskit_id, ak_node)
    }

    /// Projects this frame's [`AxTree`] into a full wire-exact [`AccessKitTreeUpdate`]
    /// (`REQ-001`, `REQ-007`, `AC-4`, `AC-5`).
    pub fn to_accesskit_update(&self) -> AccessKitTreeUpdate {
        let inside_table = compute_inside_table(&self.nodes, &self.parent_indices);
        let mut nodes = Vec::with_capacity(self.nodes.len());
        for (idx, in_tbl) in inside_table.iter().copied().enumerate() {
            nodes.push(self.project_accesskit_node(idx, in_tbl));
        }
        AccessKitTreeUpdate {
            tree: Some(self.accesskit_tree_meta()),
            tree_id: ACCESSKIT_ROOT_TREE_ID.to_string(),
            focus: self.focus_accesskit_id(),
            nodes,
        }
    }

    /// Projects this frame's [`AxTree`] directly to canonical `AccessKitTreeUpdate` JSON (`CValue`),
    /// accepted by `fid-northstar audit-ui` (`a11y_format == "accesskit-tree-update"`).
    pub fn to_accesskit_tree_update_cvalue(&self) -> CValue {
        self.to_accesskit_update().to_cvalue()
    }

    /// Projects this frame's [`AxTree`] to the exact `schema: 1` 7-key canonical JSON format
    /// consumed by `crates/fid-shell/src/export.rs` and `fid-northstar audit-ui`
    /// (`a11y_format == "canonical"`).
    pub fn to_canonical_a11y_cvalue(&self) -> CValue {
        let hidden = compute_effective_hidden(&self.nodes, &self.parent_indices);
        let mut arr = Vec::with_capacity(self.nodes.len());
        for (idx, node) in self.nodes.iter().enumerate() {
            if hidden[idx] {
                continue;
            }
            let role_str = if matches!(node.role, AxRole::TextField) && node.attrs.secret {
                "PasswordInput"
            } else {
                node.role.as_str()
            };
            let interactive = node.state.enabled && node.state.interactive;
            let kb = node.state.enabled && node.state.keyboard_focusable;
            let mut m = BTreeMap::new();
            m.insert("id".to_string(), CValue::Str(node.id.as_str().to_string()));
            m.insert("interactive".to_string(), CValue::Bool(interactive));
            m.insert("keyboard_focusable".to_string(), CValue::Bool(kb));
            m.insert("name".to_string(), CValue::Str(node.name.clone()));
            if let Some(p) = &node.parent_id {
                m.insert("parent_id".to_string(), CValue::Str(p.as_str().to_string()));
            }
            m.insert("role".to_string(), CValue::Str(role_str.to_string()));
            m.insert("state_summary".to_string(), CValue::Str(node.state.state_summary()));
            arr.push(CValue::Obj(m));
        }
        let mut root = BTreeMap::new();
        root.insert("nodes".to_string(), CValue::Arr(arr));
        root.insert("schema".to_string(), CValue::Num(1.0));
        CValue::Obj(root)
    }

    /// Projects this frame's [`AxTree`] into the full control-channel [`InspectionTree`]
    /// (`REQ-007`, `AC-1`, `AC-2`, `AC-5`).
    pub fn to_inspection_tree(&self, opts: InspectionOptions) -> InspectionTree {
        let mut out = Vec::with_capacity(self.nodes.len());
        for node in &self.nodes {
            out.push(project_inspection_node(node, opts));
        }
        InspectionTree {
            root: self.root.clone(),
            focus: Some(self.focus.clone()),
            nodes: out,
            diagnostics: self.diagnostics.clone(),
            redact_secrets: opts.redact_secrets,
        }
    }

    /// Projects the subtree rooted at `root` into an [`InspectionTree`] (`VIZ.SHELL.A11Y.UIHOST`).
    pub fn to_inspection_subtree(
        &self,
        root: &WidgetId,
        opts: InspectionOptions,
    ) -> Result<InspectionTree, AxTreeError> {
        let Some(start_idx) = self.index_of_str(root.as_str()) else {
            return Err(AxTreeError::UnknownWidget(root.as_str().to_string()));
        };
        let mut out = Vec::new();
        let mut stack = vec![start_idx];
        let mut contains_focus = false;
        while let Some(idx) = stack.pop() {
            let node = &self.nodes[idx];
            if node.id == self.focus {
                contains_focus = true;
            }
            out.push(project_inspection_node(node, opts));
            for &child_idx in self.children_indices[idx].iter().rev() {
                stack.push(child_idx);
            }
        }
        Ok(InspectionTree {
            root: root.clone(),
            focus: if contains_focus { Some(self.focus.clone()) } else { None },
            nodes: out,
            diagnostics: self.diagnostics.clone(),
            redact_secrets: opts.redact_secrets,
        })
    }

    /// Projects this frame's [`AxTree`] directly to canonical inspection JSON (`CValue`).
    pub fn to_inspection_cvalue(&self, opts: InspectionOptions) -> CValue {
        self.to_inspection_tree(opts).to_cvalue()
    }

    /// Verifies `AC-5` (`REQ-007`): the node set of the inspection projection equals the node set
    /// of the platform AccessKit projection by [`WidgetId`] (`authorId`) in this exact frame.
    pub fn verify_projection_parity(&self) -> Result<(), AxTreeError> {
        let insp = self.to_inspection_tree(InspectionOptions::default());
        let ak = self.to_accesskit_update();
        if insp.nodes.len() != ak.nodes.len() || ak.nodes.len() != self.nodes.len() {
            return Err(AxTreeError::ProjectionParityMismatch(format!(
                "node count mismatch: tree={}, inspection={}, accesskit={}",
                self.nodes.len(),
                insp.nodes.len(),
                ak.nodes.len()
            )));
        }
        let insp_ids: BTreeSet<&str> = insp.nodes.iter().map(|n| n.id.as_str()).collect();
        let ak_ids: BTreeSet<&str> = ak.nodes.iter().map(|(_, n)| n.author_id.as_str()).collect();
        if insp_ids != ak_ids {
            return Err(AxTreeError::ProjectionParityMismatch(
                "inspection widget ID set does not match AccessKit authorId set".to_string(),
            ));
        }
        Ok(())
    }

    /// Computes a minimal incremental [`AxTreeDiff`] transitioning from `prev` to `next`.
    pub fn diff(prev: &AxTree, next: &AxTree) -> AxTreeDiff {
        let prev_in_table = compute_inside_table(&prev.nodes, &prev.parent_indices);
        let next_in_table = compute_inside_table(&next.nodes, &next.parent_indices);

        let mut added = Vec::new();
        let mut updated = Vec::new();
        let mut removed = Vec::new();

        for (next_idx, next_node) in next.nodes.iter().enumerate() {
            match prev.index_of_str(next_node.id.as_str()) {
                None => added.push(next_node.id.clone()),
                Some(prev_idx) => {
                    let prev_node = &prev.nodes[prev_idx];
                    let prev_child_ids: Vec<AxNodeId> =
                        prev.children_indices[prev_idx].iter().map(|&c| prev.nodes[c].accesskit_id).collect();
                    let next_child_ids: Vec<AxNodeId> =
                        next.children_indices[next_idx].iter().map(|&c| next.nodes[c].accesskit_id).collect();
                    if prev_node != next_node
                        || prev_in_table[prev_idx] != next_in_table[next_idx]
                        || prev_child_ids != next_child_ids
                    {
                        updated.push(next_node.id.clone());
                    }
                }
            }
        }

        for prev_node in &prev.nodes {
            if next.index_of_str(prev_node.id.as_str()).is_none() {
                removed.push(prev_node.id.clone());
            }
        }

        let focus_changed = prev.focus != next.focus || prev.focus_accesskit_id() != next.focus_accesskit_id();
        let root_changed = prev.root != next.root || prev.root_accesskit_id() != next.root_accesskit_id();

        AxTreeDiff { added, removed, updated, focus_changed, root_changed }
    }
}

fn build_platform_description(node: &AxNode) -> Option<String> {
    if node.attrs.secret {
        return None;
    }
    let desc = node.attrs.description.as_deref().map(str::trim).filter(|s| !s.is_empty());
    if desc.is_none()
        && node.attrs.standards_ref.is_none()
        && node.attrs.reason_code.is_none()
        && node.attrs.basis.is_none()
    {
        return None;
    }
    let mut out = String::with_capacity(32);
    let push_sep = |dst: &mut String| {
        if !dst.is_empty() {
            dst.push_str("; ");
        }
    };
    if let Some(d) = desc {
        out.push_str(d);
    }
    if let Some(sref) = &node.attrs.standards_ref {
        push_sep(&mut out);
        out.push_str(sref.designator());
        out.push(':');
        out.push_str(sref.edition());
        out.push_str(" cl. ");
        out.push_str(sref.clause());
    }
    if let Some(rc) = &node.attrs.reason_code {
        push_sep(&mut out);
        out.push_str("reason=");
        out.push_str(rc);
    }
    if let Some(basis) = node.attrs.basis {
        push_sep(&mut out);
        out.push_str("basis=");
        out.push_str(basis.as_str());
    }
    Some(out)
}

fn project_inspection_node(node: &AxNode, opts: InspectionOptions) -> InspectionNode {
    let value = match (&node.value, node.attrs.secret && opts.redact_secrets) {
        (Some(_), true) => Some(REDACTED_VALUE.to_string()),
        (other, _) => other.clone(),
    };
    let mut attrs = node.attrs.clone();
    if attrs.secret && opts.redact_secrets {
        if attrs.description.is_some() {
            attrs.description = Some(REDACTED_VALUE.to_string());
        }
        attrs.keyboard_shortcut = None;
    }
    InspectionNode {
        id: node.id.clone(),
        parent_id: node.parent_id.clone(),
        role: node.role,
        name: node.name.clone(),
        enabled: node.state.enabled,
        focused: node.state.focused,
        keyboard_focusable: node.state.enabled && node.state.keyboard_focusable,
        interactive: node.state.enabled && node.state.interactive,
        state: node.state.clone(),
        state_summary: node.state.state_summary(),
        value,
        bounds: node.bounds,
        actions: node.actions.iter().copied().collect(),
        attrs,
        children: node.children.clone(),
    }
}

// ------------------------------------------------------------------ Focus Synchronization & Incremental Diff

/// Tracks widget-level keyboard focus synchronized with [`crate::dock::DockHost::focused`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AxFocusTracker {
    focused_widget: Option<WidgetId>,
}

impl AxFocusTracker {
    /// Currently tracked widget focus target, if any.
    pub fn focused_widget(&self) -> Option<&WidgetId> {
        self.focused_widget.as_ref()
    }

    /// Sets or clears the tracked focused widget.
    pub fn set_focus(&mut self, widget: Option<WidgetId>) {
        self.focused_widget = widget;
    }

    /// Resolves a guaranteed-valid visible focus target inside `tree`:
    /// prefers `self.focused_widget` if visible+enabled+focusable, else first focusable widget
    /// in `focused_panel`, else `focused_panel` container, else first focusable widget, else root.
    pub fn resolve_focus(&self, tree: &AxTree, focused_panel: Option<&PanelId>) -> WidgetId {
        let hidden = compute_effective_hidden(&tree.nodes, &tree.parent_indices);
        let is_eligible = |idx: usize| -> bool {
            let n = &tree.nodes[idx];
            !hidden[idx] && n.state.enabled && n.state.keyboard_focusable
        };
        if let Some(hint) = &self.focused_widget {
            if let Some(idx) = tree.index_of_str(hint.as_str()) {
                if is_eligible(idx) {
                    return hint.clone();
                }
            }
        }
        if let Some(panel) = focused_panel {
            let panel_str = panel.as_str();
            for (idx, node) in tree.nodes.iter().enumerate() {
                if node.id.panel_id() == panel_str && is_eligible(idx) {
                    return node.id.clone();
                }
            }
            if let Some(idx) = tree.index_of_str(panel.as_str()) {
                if !hidden[idx] && tree.nodes[idx].state.enabled {
                    return tree.nodes[idx].id.clone();
                }
            }
        }
        if let Some(first) = tree.focusable_order().first() {
            return (*first).clone();
        }
        tree.root_id().clone()
    }

    /// Advances keyboard focus to the next visible enabled focusable widget in Tab order (wrapping).
    pub fn tab_next(&mut self, tree: &AxTree) -> Option<WidgetId> {
        let order = tree.focusable_order();
        if order.is_empty() {
            self.focused_widget = None;
            return None;
        }
        let next = match &self.focused_widget {
            Some(cur) => match order.iter().position(|w| *w == cur) {
                Some(pos) => order[(pos + 1) % order.len()].clone(),
                None => order[0].clone(),
            },
            None => order[0].clone(),
        };
        self.focused_widget = Some(next.clone());
        Some(next)
    }

    /// Moves keyboard focus to the previous visible enabled focusable widget in Shift+Tab order (wrapping).
    pub fn tab_prev(&mut self, tree: &AxTree) -> Option<WidgetId> {
        let order = tree.focusable_order();
        if order.is_empty() {
            self.focused_widget = None;
            return None;
        }
        let prev = match &self.focused_widget {
            Some(cur) => match order.iter().position(|w| *w == cur) {
                Some(0) | None => order[order.len() - 1].clone(),
                Some(pos) => order[pos - 1].clone(),
            },
            None => order[order.len() - 1].clone(),
        };
        self.focused_widget = Some(prev.clone());
        Some(prev)
    }
}

/// Minimal frame-to-frame difference between two [`AxTree`] snapshots.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AxTreeDiff {
    pub added: Vec<WidgetId>,
    pub removed: Vec<WidgetId>,
    pub updated: Vec<WidgetId>,
    pub focus_changed: bool,
    pub root_changed: bool,
}

impl AxTreeDiff {
    /// Returns `true` when zero nodes changed and neither focus nor root changed.
    pub fn is_empty(&self) -> bool {
        self.added.is_empty()
            && self.removed.is_empty()
            && self.updated.is_empty()
            && !self.focus_changed
            && !self.root_changed
    }

    /// Emits a minimal incremental [`AccessKitTreeUpdate`] containing only `added` and `updated`
    /// nodes in deterministic pre-order (removed nodes are omitted; their parents are in `updated`
    /// with updated `children` lists), `tree: Some(..)` iff `root_changed`, and always `focus`.
    pub fn to_accesskit_update(&self, next: &AxTree) -> AccessKitTreeUpdate {
        let changed_set: BTreeSet<&WidgetId> = self.added.iter().chain(self.updated.iter()).collect();
        let inside_table = compute_inside_table(&next.nodes, &next.parent_indices);
        let mut nodes = Vec::with_capacity(changed_set.len());
        for (idx, node) in next.nodes.iter().enumerate() {
            if changed_set.contains(&node.id) {
                nodes.push(next.project_accesskit_node(idx, inside_table[idx]));
            }
        }
        AccessKitTreeUpdate {
            tree: if self.root_changed { Some(next.accesskit_tree_meta()) } else { None },
            tree_id: ACCESSKIT_ROOT_TREE_ID.to_string(),
            focus: next.focus_accesskit_id(),
            nodes,
        }
    }
}

// ------------------------------------------------------------------ Platform Accessibility Adapter Boundary

/// Target OS accessibility bridge (`REQ-001`, `AC-4`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum PlatformTarget {
    WindowsUia,
    MacOsNsAccessibility,
    Headless,
}

impl PlatformTarget {
    /// Canonical target identifier string.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::WindowsUia => "windows-uia",
            Self::MacOsNsAccessibility => "macos-nsaccessibility",
            Self::Headless => "headless",
        }
    }
}

/// Platform accessibility sink implemented by native OS adapters (Windows UIA, macOS NSAccessibility)
/// and deterministic headless CI test adapters ([`HeadlessPlatformAdapter`]).
pub trait AxPlatformAdapter {
    /// Platform API target served by this adapter.
    fn target(&self) -> PlatformTarget;
    /// Applies a full or incremental [`AccessKitTreeUpdate`] to the platform bridge.
    fn push_update(&mut self, update: AccessKitTreeUpdate) -> Result<(), AxTreeError>;
    /// Most recently accepted update, if any.
    fn last_update(&self) -> Option<&AccessKitTreeUpdate>;
}

/// Deterministic pure-Rust platform accessibility adapter validating `AC-4` invariants
/// (valid AccessKit role, non-empty accessible name, valid root/focus, acyclic single-parent tree,
/// and unique `authorId`s) across full snapshots and incremental [`AxTreeDiff`] updates.
#[derive(Debug, Clone)]
pub struct HeadlessPlatformAdapter {
    target: PlatformTarget,
    root: Option<AxNodeId>,
    focus: Option<AxNodeId>,
    live_nodes: BTreeMap<AxNodeId, AccessKitNode>,
    updates: Vec<AccessKitTreeUpdate>,
}

impl HeadlessPlatformAdapter {
    /// Creates a new [`HeadlessPlatformAdapter`] targeting `target`.
    pub fn new(target: PlatformTarget) -> Self {
        Self { target, root: None, focus: None, live_nodes: BTreeMap::new(), updates: Vec::new() }
    }

    /// Currently materialized live platform nodes indexed by [`AxNodeId`].
    pub fn live_nodes(&self) -> &BTreeMap<AxNodeId, AccessKitNode> {
        &self.live_nodes
    }

    /// Current live root [`AxNodeId`], if initialized.
    pub fn root(&self) -> Option<AxNodeId> {
        self.root
    }

    /// Current live focus [`AxNodeId`], if initialized.
    pub fn focus(&self) -> Option<AxNodeId> {
        self.focus
    }

    /// History of all accepted [`AccessKitTreeUpdate`]s.
    pub fn updates(&self) -> &[AccessKitTreeUpdate] {
        &self.updates
    }

    /// Set of live `authorId` widget IDs currently exposed to the platform API (`AC-5`).
    pub fn live_author_ids(&self) -> BTreeSet<String> {
        self.live_nodes.values().map(|n| n.author_id.clone()).collect()
    }
}

impl AxPlatformAdapter for HeadlessPlatformAdapter {
    fn target(&self) -> PlatformTarget {
        self.target
    }

    fn push_update(&mut self, update: AccessKitTreeUpdate) -> Result<(), AxTreeError> {
        let mut next_nodes = self.live_nodes.clone();
        let next_root = match &update.tree {
            Some(meta) => Some(meta.root),
            None => self.root,
        };
        let Some(root_id) = next_root else {
            return Err(AxTreeError::InvalidPlatformUpdate(
                "initial AccessKitTreeUpdate must include tree.root".to_string(),
            ));
        };

        let mut update_seen = BTreeSet::new();
        for (id, node) in &update.nodes {
            if !update_seen.insert(*id) {
                return Err(AxTreeError::InvalidPlatformUpdate(format!(
                    "duplicate AxNodeId {id} in single AccessKitTreeUpdate"
                )));
            }
            next_nodes.insert(*id, node.clone());
        }

        if !next_nodes.contains_key(&root_id) {
            return Err(AxTreeError::InvalidPlatformUpdate(format!("tree.root {root_id} missing from live nodes")));
        }

        // Traverse reachable tree from root: verify single-parent acyclicity & prune detached subtrees.
        let mut reachable = BTreeSet::new();
        let mut stack = vec![root_id];
        while let Some(cur) = stack.pop() {
            if !reachable.insert(cur) {
                return Err(AxTreeError::InvalidPlatformUpdate(format!(
                    "cycle or multi-parent DAG detected at node {cur}"
                )));
            }
            let Some(node) = next_nodes.get(&cur) else {
                return Err(AxTreeError::InvalidPlatformUpdate(format!("child node {cur} missing from live nodes")));
            };
            for &child in &node.children {
                if !next_nodes.contains_key(&child) {
                    return Err(AxTreeError::InvalidPlatformUpdate(format!(
                        "node {cur} references missing child {child}"
                    )));
                }
                stack.push(child);
            }
        }

        next_nodes.retain(|id, _| reachable.contains(id));

        if !next_nodes.contains_key(&update.focus) {
            return Err(AxTreeError::InvalidPlatformUpdate(format!(
                "focus node {} missing from live reachable tree",
                update.focus
            )));
        }

        // Validate AC-4 invariants across every live node: non-empty name & unique authorId.
        let mut seen_authors = BTreeSet::new();
        for (id, node) in &next_nodes {
            if node.author_id.trim().is_empty() {
                return Err(AxTreeError::InvalidPlatformUpdate(format!("node {id} has empty authorId")));
            }
            if !seen_authors.insert(node.author_id.as_str()) {
                return Err(AxTreeError::InvalidPlatformUpdate(format!(
                    "duplicate authorId {:?} in live platform tree",
                    node.author_id
                )));
            }
            if node.label.trim().is_empty() {
                return Err(AxTreeError::EmptyAccessibleName { id: node.author_id.clone() });
            }
        }

        self.root = Some(root_id);
        self.focus = Some(update.focus);
        self.live_nodes = next_nodes;
        self.updates.push(update);
        Ok(())
    }

    fn last_update(&self) -> Option<&AccessKitTreeUpdate> {
        self.updates.last()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::error::ShellError;

    #[test]
    fn widget_id_validates_grammar_and_preserves_command_at_sign() -> Result<(), ShellError> {
        let p = PanelId::parse("viz.palette")?;
        let cmd = CommandId::parse("align.run_bestfit@1").map_err(|e| ShellError::Data(e.to_string()))?;
        let wid = WidgetId::from_command(&p, &cmd)?;
        assert_eq!(wid.as_str(), "viz.palette/align.run_bestfit@1");
        let field = wid.child("tolerance")?;
        assert_eq!(field.as_str(), "viz.palette/align.run_bestfit@1/tolerance");
        assert_eq!(field.panel_id(), "viz.palette");
        assert_eq!(field.base_id(), "viz.palette/align.run_bestfit@1/tolerance");
        assert!(!field.is_duplicate());

        let ent = WidgetId::from_entity(&p, "01936f00-0000-7000-8000-000000000001")?;
        assert_eq!(ent.as_str(), "viz.palette/01936f00-0000-7000-8000-000000000001");

        // User-supplied `#dup1`, empty, traversal, whitespace, C6 bidi must be rejected.
        for bad in [
            "",
            "viz.tree/",
            "/ok",
            "viz.tree//ok",
            "viz.tree/.",
            "viz.tree/..",
            "viz.tree/ok#dup1",
            "viz.tree/a b",
            "viz.tree/a\u{202E}b",
            "notpanel/ok",
        ] {
            assert!(WidgetId::parse(bad).is_err(), "expected WidgetId::parse({bad:?}) to fail");
        }

        let dup = WidgetId::parse_allowing_dup("viz.tree/ok#dup2")?;
        assert!(dup.is_duplicate());
        assert_eq!(dup.dup_index(), Some(2));
        assert_eq!(dup.base_id(), "viz.tree/ok");
        assert!(dup.child("x").is_err(), "cannot append child onto duplicate-suffixed ID");
        assert!(WidgetId::parse_allowing_dup("viz.tree/ok#dup0").is_err());
        assert!(WidgetId::parse_allowing_dup("viz.tree/ok#dup01").is_err());
        Ok(())
    }

    #[test]
    fn ax_node_id_is_d0_deterministic_and_within_53_bit_safe_int() -> Result<(), AxTreeError> {
        let a = WidgetId::parse("viz.results/char_1/why")?;
        let b = WidgetId::parse("viz.results/char_2/why")?;
        let id_a1 = AxNodeId::from_widget_id(&a);
        let id_a2 = AxNodeId::from_widget_id(&a);
        let id_b = AxNodeId::from_widget_id(&b);
        assert_eq!(id_a1, id_a2);
        assert_ne!(id_a1, id_b);
        assert!(id_a1.as_u64() >= 1 && id_a1.as_u64() <= MAX_SAFE_NODE_ID);
        assert!(id_b.as_u64() >= 1 && id_b.as_u64() <= MAX_SAFE_NODE_ID);
        assert_eq!((id_a1.as_u64() as f64) as u64, id_a1.as_u64());
        Ok(())
    }

    #[test]
    fn standards_ref_enforces_non_prose_c5_grammar_and_round_trips() -> Result<(), AxTreeError> {
        let r = StandardsRef::new("ISO 14253-1", "2017", "5.2")?;
        assert_eq!(r.citation_label(), "ISO 14253-1:2017 cl. 5.2");
        let rt = StandardsRef::from_cvalue(&r.to_cvalue())?;
        assert_eq!(rt, r);

        assert!(StandardsRef::new("ASME Y14.5", "2018", "A.3.0").is_ok());
        assert!(StandardsRef::new("JCGM 106", "2012", "8.2.2").is_ok());

        for (d, e, c) in [
            ("ISO 14253-1 states conformance shall be proven", "2017", "5.2"),
            ("iso 14253-1", "2017", "5.2"),
            ("ISO  14253-1", "2017", "5.2"),
            ("ISO 14253-1 ", "2017", "5.2"),
            ("ISO 14253-1", "201", "5.2"),
            ("ISO 14253-1", "2017a", "5.2"),
            ("ISO 14253-1", "2017", "0.1"),
            ("ISO 14253-1", "2017", "5.02"),
            ("ISO 14253-1", "2017", "1.2.3.4.5.6"),
            ("ISO 14253-1", "2017", "clause 5 text"),
        ] {
            assert!(StandardsRef::new(d, e, c).is_err(), "expected invalid StandardsRef({d:?}, {e:?}, {c:?})");
        }
        Ok(())
    }

    #[test]
    fn reason_code_validates_two_segment_lowercase_grammar() {
        assert!(ReasonCode::parse("decide.rule_missing").is_ok());
        assert!(ReasonCode::parse("unc.u_missing").is_ok());
        for bad in ["", "rule_missing", "decide.rule.missing", "Decide.rule_missing", "decide.rule-missing"] {
            assert!(ReasonCode::parse(bad).is_err(), "expected invalid reason_code {bad:?}");
        }
    }

    #[test]
    fn role_mappings_avoid_static_text_and_orphan_cell() {
        assert_eq!(AxRole::from_ui_role(UiRole::StaticText), AxRole::Text);
        assert_eq!(AxRole::Text.as_str(), "Label");
        assert_eq!(AxRole::Text.to_accesskit_role(false, false, false), AccessKitRole::Label);

        // ValueOfRecord maps to Cell inside Table, Label outside Table.
        assert_eq!(AxRole::ValueOfRecord.to_accesskit_role(true, false, false), AccessKitRole::Cell);
        assert_eq!(AxRole::ValueOfRecord.to_accesskit_role(false, false, false), AccessKitRole::Label);
        assert_eq!(AxRole::ValueOfRecord.role_description(), Some("value_of_record"));

        // TextField with secret=true maps to PasswordInput.
        assert_eq!(AxRole::TextField.to_accesskit_role(false, false, false), AccessKitRole::TextInput);
        assert_eq!(AxRole::TextField.to_accesskit_role(false, false, true), AccessKitRole::PasswordInput);
    }

    #[test]
    fn duplicate_container_rebinds_children_and_records_diagnostics() -> Result<(), AxTreeError> {
        let mut b = AxTreeBuilder::new("Shell", AxBounds::from_sanitized(0.0, 0.0, 800.0, 600.0));
        let root = b.root_id().clone();
        let panel = b.add_node(&root, AxNodeSpec::new("viz.dup", AxRole::Panel, "Dup Panel"))?;

        let c1 = b.add_node(&panel, AxNodeSpec::new("viz.dup/row", AxRole::Group, "Row 1"))?;
        let k1 = b.add_node(&c1, AxNodeSpec::new("viz.dup/row/ok", AxRole::Button, "OK 1"))?;

        let c2 = b.add_node(&panel, AxNodeSpec::new("viz.dup/row", AxRole::Group, "Row 2"))?;
        let k2 = b.add_node(&c2, AxNodeSpec::new("viz.dup/row/ok", AxRole::Button, "OK 2"))?;

        assert_eq!(c1.as_str(), "viz.dup/row");
        assert_eq!(c2.as_str(), "viz.dup/row#dup1");
        assert_eq!(k1.as_str(), "viz.dup/row/ok");
        assert_eq!(k2.as_str(), "viz.dup/row/ok#dup1");

        let tree = b.finish(None, None)?;
        assert!(tree.has_duplicates());
        assert_eq!(tree.duplicate_diagnostics().len(), 2);
        assert!(tree.assert_no_duplicates().is_err());
        assert_eq!(tree.get(&k2).and_then(|n| n.parent_id.as_ref()), Some(&c2));
        assert_eq!(tree.get(&c2).map(|n| n.children.as_slice()), Some(&[k2][..]));
        tree.verify_projection_parity()?;
        Ok(())
    }

    #[test]
    fn focus_tracker_tab_cycles_and_incremental_diff_tracks_changes() -> Result<(), AxTreeError> {
        let build = |include_third: bool, focus_hint: Option<&WidgetId>| -> Result<AxTree, AxTreeError> {
            let mut b = AxTreeBuilder::new("Shell", AxBounds::from_sanitized(0.0, 0.0, 800.0, 600.0));
            let root = b.root_id().clone();
            let panel = b.add_node(&root, AxNodeSpec::new("viz.t", AxRole::Panel, "Panel"))?;
            let mut b1 = AxNodeSpec::new("viz.t/b1", AxRole::Button, "First");
            b1.state.interactive = true;
            b1.state.keyboard_focusable = true;
            let _ = b.add_node(&panel, b1)?;

            let mut b2 = AxNodeSpec::new("viz.t/b2", AxRole::Button, "Second");
            b2.state.interactive = true;
            b2.state.keyboard_focusable = true;
            let _ = b.add_node(&panel, b2)?;

            if include_third {
                let mut b3 = AxNodeSpec::new("viz.t/b3", AxRole::Button, "Third");
                b3.state.interactive = true;
                b3.state.keyboard_focusable = true;
                let _ = b.add_node(&panel, b3)?;
            }
            b.finish(focus_hint, None)
        };

        let t1 = build(false, None)?;
        let mut tracker = AxFocusTracker::default();
        let f1 = tracker.tab_next(&t1).ok_or(AxTreeError::EmptyTree)?;
        let f2 = tracker.tab_next(&t1).ok_or(AxTreeError::EmptyTree)?;
        assert_eq!(f1.as_str(), "viz.t/b1");
        assert_eq!(f2.as_str(), "viz.t/b2");
        assert_eq!(tracker.tab_prev(&t1).as_ref().map(WidgetId::as_str), Some("viz.t/b1"));

        let t2 = build(true, Some(&f2))?;
        let diff = AxTree::diff(&t1, &t2);
        assert_eq!(diff.added.len(), 1);
        assert_eq!(diff.added[0].as_str(), "viz.t/b3");
        assert!(diff.focus_changed);
        assert!(!diff.root_changed);

        let mut adapter = HeadlessPlatformAdapter::new(PlatformTarget::WindowsUia);
        adapter.push_update(t1.to_accesskit_update())?;
        assert_eq!(adapter.live_nodes().len(), t1.len());

        let inc = diff.to_accesskit_update(&t2);
        assert!(inc.tree.is_none());
        adapter.push_update(inc)?;
        assert_eq!(adapter.live_nodes().len(), t2.len());
        assert_eq!(adapter.focus(), Some(t2.focus_accesskit_id()));
        Ok(())
    }

    #[test]
    fn id_table_growth_across_rehashes_preserves_unique_slots() -> Result<(), AxTreeError> {
        // Start with default capacity (32) and insert 250 nodes + duplicates to force multiple table grows.
        let mut b = AxTreeBuilder::new("Shell", AxBounds::ZERO);
        let root = b.root_id().clone();
        let panel = b.add_node(&root, AxNodeSpec::new("viz.grow", AxRole::Panel, "Grow"))?;
        for i in 0..240usize {
            let _ = b.add_node(&panel, AxNodeSpec::new(format!("viz.grow/k_{i}"), AxRole::Button, format!("K {i}")))?;
        }
        for _ in 0..10usize {
            let _ = b.add_node(&panel, AxNodeSpec::new("viz.grow/k_0", AxRole::Button, "Dup"))?;
        }
        let tree = b.finish(None, None)?;
        assert_eq!(tree.len(), 252);
        assert_eq!(tree.id_table.count, tree.len());
        let occupied: Vec<u32> = tree.id_table.slots.iter().copied().filter(|&s| s != EMPTY_SLOT).collect();
        assert_eq!(occupied.len(), tree.len(), "rehash must never produce duplicate slot entries");
        let unique: BTreeSet<u32> = occupied.into_iter().collect();
        assert_eq!(unique.len(), tree.len());
        for i in 0..240usize {
            assert!(tree.get_str(&format!("viz.grow/k_{i}")).is_some());
        }
        for d in 1..=10usize {
            assert!(tree.get_str(&format!("viz.grow/k_0#dup{d}")).is_some());
        }
        Ok(())
    }
}
