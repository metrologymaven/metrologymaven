//! Results table panel (`viz.results`) with outcome filters, inline tolerance/uncertainty
//! sparkbars, TSV copy, catalogued fix actions, and `view.fly_to@1` navigation
//! (spec node `VIZ.SHELL.TREE.RESULTS`, `REQ-001`..`REQ-007`, `AC-1`..`AC-6`).
//!
//! # Architecture & Contracts
//!
//! - **Verbatim kernel values + kernel-value sorting (`REQ-001`, `AC-4`, `C1`):**
//!   every numeric cell is a [`KernelNumericCell`] pairing an immutable kernel-formatted
//!   [`KernelFormattedValue`] (`KRN.NUM.FMT`) with its kernel-supplied numeric sort key
//!   (`f64` normalized `-0.0 -> +0.0` and optional exact [`fid_num::kdec::Decimal`]).
//!   Display and TSV export always emit `formatted.as_str()` verbatim without locale
//!   decimal replacement or re-rounding; numeric column sorting compares kernel values
//!   directly (never parsing displayed strings).
//! - **All six outcome filters & live counts (`REQ-002`, `AC-1`):**
//!   `CONFORMS`, `NONCONFORMS`, `INDETERMINATE`, `NOT_DECIDABLE`, `STALE`, and
//!   `NOT_EVALUATED`, plus evaluation-basis filter and bounded C6-sanitized search.
//! - **Stale & UEC-0 honesty (`C2`, `D-045`, `VIZ.OVERLAY.STATUS` REQ-003/007):**
//!   when [`ResultRow::is_stale`] is `true`, [`ResultRow::effective_outcome`] is unconditionally
//!   [`ResultOutcome::Stale`] — never leaking a prior `CONFORMS`/`NONCONFORMS` outcome,
//!   glyph, token, sparkbar verdict, or filter count. `UEC-0` rows reject any numeric
//!   `expanded_u` (`ResultsError::Uec0WithUncertainty`) and render `"Not evaluated"` with
//!   zero uncertainty whiskers. Values with `claimed`, `declared_input`, or
//!   `uncharacterized_input` never receive measured styling (`TextValueClaimed` on
//!   `SurfaceValueClaimed`).
//! - **Accessibility, `FLOW.DEADEND.WHY` & `FLOW.RUNNER.CHKUI` (`REQ-003`, `REQ-004`, `AC-2`, `AC-3`):**
//!   every row renders inside `Table -> Row` with `RowHeader`, a `view.fly_to@1` action,
//!   either `AxRole::NotDecidable` (for `NOT_DECIDABLE` rows) or `AxRole::ValueOfRecord`
//!   (for all other rows) containing a leaf verbatim numeric `Cell`, direct child `"Why?"`
//!   button (`explain.result@1`), and direct child 1-activation `FixService` actions carrying
//!   `attrs.command` (or localized `"No fix available"` when degraded/uncatalogued). Every
//!   row exposes an [`EvaluationBasis`] badge whose text and `attrs.basis` equal
//!   `evaluation_basis`. Decorative status/basis/evidence chips never repeat `reason_code`.
//! - **Bus-only navigation & read-only values of record (`REQ-005`, `AC-5`, `C3`):**
//!   row activation submits `R1` `view.fly_to@1` strictly through [`ShellBus::submit`]
//!   with zero journaling. The table exposes zero methods to edit a value of record.
//! - **Inline tolerance + uncertainty sparkbar (`REQ-007`, `AC-6`, `P-NOCOLOR`):**
//!   [`SparkbarGeometry`] computes display-only normalized positions from kernel `f64`
//!   values and renders a crisp printable-ASCII non-color bar (`[---|---(-*-|-)-]`)
//!   with distinct limit ticks `|`, actual marker `*`, and bracketed `±U` whiskers `(` `)`.

use crate::a11y::{AxPositionMeta, EvaluationBasis, LiveRegion, ReasonCode, StandardsRef};
use crate::bus::ShellBus;
use crate::dock::ClipboardSink;
use crate::error::{DockError, ResultsError};
use crate::palette::{PaletteIndex, PreconditionEvaluator};
use crate::panel::{sanitize_untrusted_text, DockArea, MessageId, PanelDecl, PanelId, PanelUi, UiStyleToken};
use crate::theme::{Args, KernelFormattedValue, UiNumber, UiText, UntrustedText};
use crate::tree::problems::{
    normalize_domain_reason_code, reason_code_for_not_decidable, FixActivation, FixContext, FixResolution, FixService,
};
use fid_bus_api::PrincipalKind;
use fid_canon::{digest_bytes, CValue};
use fid_kdec::{Decision, Outcome as KdecOutcome};
use fid_kunc::EvidenceClass;
use fid_num::fmt::Reported;
use fid_num::kdec::{cmp as cmp_f64_dec, cmp_dec, Decimal};
use fid_render::scene::proj::{DisplayStatus, KernelStatus, SceneGraph};
use fid_surface::{Envelope, Projection};
use fid_types::{CommandId, Digest};
use fid_uuid::Uuid;
use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::fs::{self, File};
use std::io::Read;
use std::path::Path;
use std::sync::{Arc, Mutex, PoisonError};

/// Canonical panel identifier for the results table panel (`VIZ.SHELL.TREE.RESULTS`).
pub const RESULTS_PANEL_ID: &str = "viz.results";
/// Registry command submitted on row activation (`R1`, zero journaling, `AC-5`).
pub const VIEW_FLY_TO_CMD: &str = "view.fly_to@1";
/// Registry command attached to each row's `"Why?"` action (`REQ-004`, `FLOW.DEADEND.WHY`).
pub const EXPLAIN_RESULT_CMD: &str = "explain.result@1";
/// Default target viewport identifier for `view.fly_to@1`.
pub const DEFAULT_VIEWPORT_ID: &str = "main";
/// Hard upper bound on result rows retained by a [`ResultsPanel`] (`CONSTITUTION §8`).
pub const MAX_RESULT_ROWS: usize = 100_000;
/// Default number of rows rendered per frame in the virtualised table window.
pub const DEFAULT_MAX_VISIBLE_RESULTS: usize = 64;
/// Hard ceiling on visible rows rendered in one frame.
pub const MAX_VISIBLE_RESULTS_CAP: usize = 256;
/// Default frozen leading columns (`Balloon`, `Characteristic`).
pub const DEFAULT_FROZEN_COLUMNS: usize = 2;
/// Maximum byte length of a `fixtures/viz/results-500` JSON document (`8 MiB`).
pub const MAX_RESULTS_FIXTURE_BYTES: usize = 8 * 1024 * 1024;
/// Maximum JSON nesting depth accepted when loading a results fixture.
pub const MAX_RESULTS_FIXTURE_DEPTH: usize = 32;
/// Maximum UTF-8 byte length of a search query.
pub const MAX_SEARCH_QUERY_BYTES: usize = 256;
/// Maximum ASCII byte length of a [`CharacteristicId`].
pub const MAX_CHAR_ID_BYTES: usize = 128;
/// Maximum number of rows copied into a single TSV clipboard payload.
pub const MAX_TSV_COPY_ROWS: usize = 100_000;
/// Number of inner character slots rendered inside `[` ... `]` by [`SparkbarGeometry::render_non_color_bar`].
pub const SPARKBAR_SLOTS: usize = 21;

const SPARKBAR_LSL_COL: usize = 3;
const SPARKBAR_USL_COL: usize = 17;
const MAX_VIEWPORT_ID_BYTES: usize = 64;
const MAX_TEXT_FIELD_BYTES: usize = 512;
const MAX_UNIT_BYTES: usize = 16;
const MAX_INPUT_DIGESTS: usize = 64;

const MSG_RESULTS_TITLE: &str = "panel.viz.results.title";
const MSG_RESULTS_TABLE: &str = "panel.viz.results.characteristics";
const MSG_RESULTS_SUMMARY: &str = "results.status.summary";
const MSG_RESULTS_EMPTY: &str = "results.empty";
const MSG_RESULTS_NONE: &str = "results.none";
const MSG_RESULTS_FILTER_GROUP: &str = "results.filter.group";
const MSG_RESULTS_FILTER_ALL: &str = "results.filter.all";
const MSG_RESULTS_FILTER_CONFORMS: &str = "results.filter.conforms";
const MSG_RESULTS_FILTER_NONCONFORMS: &str = "results.filter.nonconforms";
const MSG_RESULTS_FILTER_INDETERMINATE: &str = "results.filter.indeterminate";
const MSG_RESULTS_FILTER_NOT_DECIDABLE: &str = "results.filter.not_decidable";
const MSG_RESULTS_FILTER_STALE: &str = "results.filter.stale";
const MSG_RESULTS_FILTER_NOT_EVALUATED: &str = "results.filter.not_evaluated";
const MSG_RESULTS_ACTION_CLEAR: &str = "results.action.clear_filters";
const MSG_RESULTS_ACTION_COPY_TSV: &str = "results.action.copy_tsv";
const MSG_RESULTS_ACTION_FLY_TO: &str = "results.action.fly_to";
const MSG_RESULTS_ACTION_WHY: &str = "results.action.why";
const MSG_RESULTS_BADGE_CLAIMED: &str = "results.badge.claimed";
const MSG_RESULTS_BADGE_DECLARED: &str = "results.badge.declared_input";
const MSG_RESULTS_BADGE_PROVISIONAL: &str = "results.badge.provisional";
const MSG_RESULTS_BADGE_UNCHAR: &str = "results.badge.uncharacterized_input";
const MSG_RESULTS_BASIS_POINTS: &str = "results.basis.points";
const MSG_RESULTS_BASIS_FEATURES: &str = "results.basis.features";
const MSG_RESULTS_BASIS_RESULTS_ONLY: &str = "results.basis.results_only";
const MSG_RESULTS_BASIS_DIRECT_READING: &str = "results.basis.direct_reading";
const MSG_RESULTS_COL_BALLOON: &str = "results.col.balloon";
const MSG_RESULTS_COL_CHARACTERISTIC: &str = "results.col.characteristic";
const MSG_RESULTS_COL_NOMINAL: &str = "results.col.nominal";
const MSG_RESULTS_COL_LSL: &str = "results.col.lsl";
const MSG_RESULTS_COL_USL: &str = "results.col.usl";
const MSG_RESULTS_COL_ACTUAL: &str = "results.col.actual";
const MSG_RESULTS_COL_DEVIATION: &str = "results.col.deviation";
const MSG_RESULTS_COL_U_EXPANDED: &str = "results.col.u_expanded";
const MSG_RESULTS_COL_SPARKBAR: &str = "results.col.sparkbar";
const MSG_RESULTS_COL_UEC: &str = "results.col.uec";
const MSG_RESULTS_COL_BASIS: &str = "results.col.basis";
const MSG_RESULTS_COL_STATUS: &str = "results.col.status";
const MSG_RESULTS_OUTCOME_CONFORMS: &str = "results.outcome.conforms";
const MSG_RESULTS_OUTCOME_NONCONFORMS: &str = "results.outcome.nonconforms";
const MSG_RESULTS_OUTCOME_INDETERMINATE: &str = "results.outcome.indeterminate";
const MSG_RESULTS_OUTCOME_NOT_DECIDABLE: &str = "results.outcome.not_decidable";
const MSG_RESULTS_OUTCOME_STALE: &str = "results.outcome.stale";
const MSG_RESULTS_OUTCOME_NOT_EVALUATED: &str = "results.outcome.not_evaluated";
const MSG_RESULTS_ROW_SUMMARY: &str = "results.row.summary";
const MSG_RESULTS_SPARKBAR_UNAVAILABLE: &str = "results.sparkbar.unavailable";
const MSG_RESULTS_UEC_NOT_EVALUATED: &str = "results.uec.not_evaluated";
const MSG_RESULTS_UEC0: &str = "results.uec.uec0";
const MSG_RESULTS_UEC1: &str = "results.uec.uec1";
const MSG_RESULTS_UEC2: &str = "results.uec.uec2";
const MSG_RESULTS_UEC3: &str = "results.uec.uec3";
const MSG_RESULTS_VALUE_MISSING: &str = "results.value.missing";
const MSG_CATALOGUE_LOAD_ERROR: &str = "problems.catalogue.load_error";
const MSG_NO_FIX_AVAILABLE: &str = "problems.fix.none_available";

// ------------------------------------------------------------------ Validated Identifiers

/// Validated characteristic identifier (`^[A-Za-z0-9][A-Za-z0-9._:-]{0,127}$`).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct CharacteristicId(String);

impl CharacteristicId {
    /// Parses and validates a characteristic identifier.
    pub fn parse(raw: &str) -> Result<Self, ResultsError> {
        let bytes = raw.as_bytes();
        if bytes.is_empty() || bytes.len() > MAX_CHAR_ID_BYTES {
            return Err(ResultsError::InvalidCharacteristicId(format!(
                "characteristic ID length {} must be in 1..={MAX_CHAR_ID_BYTES}",
                bytes.len()
            )));
        }
        if !bytes[0].is_ascii_alphanumeric() {
            return Err(ResultsError::InvalidCharacteristicId(
                "characteristic ID must start with ASCII alphanumeric".to_string(),
            ));
        }
        if !bytes[1..].iter().all(|&b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b':' | b'-')) {
            return Err(ResultsError::InvalidCharacteristicId(
                "characteristic ID must contain only ASCII [A-Za-z0-9._:-]".to_string(),
            ));
        }
        Ok(Self(raw.to_string()))
    }

    /// Borrowed identifier string.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl AsRef<str> for CharacteristicId {
    fn as_ref(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for CharacteristicId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// Validated canonical lowercase hyphenated RFC 4122 UUID matching `view.fly_to@1` and `fid-render`.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ResultEntityId(String);

impl ResultEntityId {
    /// Parses a UUID string and validates canonical lowercase hyphenated form.
    pub fn parse(raw: &str) -> Result<Self, ResultsError> {
        let parsed =
            Uuid::parse(raw).map_err(|_| ResultsError::InvalidEntityId(format!("invalid RFC 4122 UUID {raw:?}")))?;
        let canonical = parsed.to_string();
        if raw != canonical {
            return Err(ResultsError::InvalidEntityId(format!(
                "entity UUID must be canonical lowercase hyphenated form ({canonical})"
            )));
        }
        Ok(Self(canonical))
    }

    /// Wraps a [`Uuid`] directly in canonical lowercase hyphenated form.
    pub fn from_uuid(uuid: Uuid) -> Self {
        Self(uuid.to_string())
    }

    /// Borrowed canonical lowercase UUID string.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl AsRef<str> for ResultEntityId {
    fn as_ref(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for ResultEntityId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

fn validate_viewport_id(raw: &str) -> Result<String, ResultsError> {
    let bytes = raw.as_bytes();
    if bytes.is_empty() || bytes.len() > MAX_VIEWPORT_ID_BYTES {
        return Err(ResultsError::InvalidViewportId(format!(
            "viewport ID length {} must be in 1..={MAX_VIEWPORT_ID_BYTES}",
            bytes.len()
        )));
    }
    if !bytes.iter().all(|&b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-')) {
        return Err(ResultsError::InvalidViewportId(format!(
            "viewport ID {raw:?} must match ^[A-Za-z0-9._-]{{1,{MAX_VIEWPORT_ID_BYTES}}}$"
        )));
    }
    Ok(raw.to_string())
}

// ------------------------------------------------------------------ Reason-Code Normalization

/// Maps a raw `NOT_DECIDABLE` or `UEC-0` wire reason code from `fid-kdec`, `fid-kunc`, or `fid-gdt`
/// into its canonical 2-segment catalogued [`ReasonCode`] so all 6 shipped catalogue reasons
/// resolve cleanly (`decide.rule_missing`, `unc.u_missing`, `unc.instrument_missing`,
/// `unc.model_missing`, `gdt.no_rule_bound`, `gdt.unc_no_decision`, plus `decide.pdf_unavailable`
/// and `decide.label_only`).
pub fn reason_code_for_result_not_decidable(wire: &str) -> ReasonCode {
    match wire {
        "no_rule_bound" => parse_reason_code_const("gdt.no_rule_bound"),
        "unc_no_decision" => parse_reason_code_const("gdt.unc_no_decision"),
        "instrument_missing" => parse_reason_code_const("unc.instrument_missing"),
        "model_missing" => parse_reason_code_const("unc.model_missing"),
        "u_missing" => parse_reason_code_const("unc.u_missing"),
        "rule_missing" => parse_reason_code_const("decide.rule_missing"),
        "pdf_unavailable" => parse_reason_code_const("decide.pdf_unavailable"),
        "label_only" => parse_reason_code_const("decide.label_only"),
        other => {
            if let Ok(exact) = ReasonCode::parse(other) {
                exact
            } else {
                reason_code_for_not_decidable(other)
            }
        }
    }
}

// ------------------------------------------------------------------ Verbatim Numeric Cell

/// Read-only numeric cell pairing a kernel-supplied numeric sort key (`f64` and optional exact
/// [`Decimal`]) with its immutable kernel-formatted [`KernelFormattedValue`] (`REQ-001`, `AC-4`).
///
/// Private fields and absence of mutating setters guarantee that display strings are never
/// reformatted or edited and numeric sorting never parses displayed strings (`C1`).
#[derive(Debug, Clone, PartialEq)]
pub struct KernelNumericCell {
    kernel_value: f64,
    exact_decimal: Option<Decimal>,
    formatted: KernelFormattedValue,
}

impl KernelNumericCell {
    /// Constructs a [`KernelNumericCell`] from a finite kernel `f64` and a [`Reported`] record.
    pub fn from_reported(kernel_value: f64, reported: &Reported) -> Result<Self, ResultsError> {
        Self::from_parts(kernel_value, KernelFormattedValue::from_reported(reported))
    }

    /// Constructs a [`KernelNumericCell`] from a finite kernel `f64` and a validated
    /// [`KernelFormattedValue`]. Normalizes `-0.0` to `+0.0`.
    pub fn from_parts(kernel_value: f64, formatted: KernelFormattedValue) -> Result<Self, ResultsError> {
        if !kernel_value.is_finite() {
            return Err(ResultsError::NonFiniteKernelValue { field: "kernel_value" });
        }
        let normalized = normalize_zero(kernel_value);
        Ok(Self { kernel_value: normalized, exact_decimal: None, formatted })
    }

    /// Constructs a [`KernelNumericCell`] from a finite kernel `f64` and a canonical `KRN.NUM.FMT`
    /// ASCII string (validated via [`KernelFormattedValue::from_kernel_string`]).
    pub fn from_kernel_str(kernel_value: f64, formatted: &str) -> Result<Self, ResultsError> {
        let kv = KernelFormattedValue::from_kernel_string(formatted)
            .map_err(|e| ResultsError::InvalidKernelValue(e.to_string()))?;
        Self::from_parts(kernel_value, kv)
    }

    /// Constructs a [`KernelNumericCell`] from an exact kernel [`Decimal`] (`KRN.NUM.KDEC`) and
    /// its immutable kernel-formatted [`KernelFormattedValue`].
    pub fn from_decimal(decimal: Decimal, formatted: KernelFormattedValue) -> Result<Self, ResultsError> {
        let f = decimal.to_f64().map_err(|_| ResultsError::NonFiniteKernelValue { field: "decimal" })?;
        if !f.is_finite() {
            return Err(ResultsError::NonFiniteKernelValue { field: "decimal" });
        }
        Ok(Self { kernel_value: normalize_zero(f), exact_decimal: Some(decimal), formatted })
    }

    /// Kernel-supplied finite `f64` sort/display-geometry value (`-0.0` normalized to `+0.0`).
    pub const fn kernel_value(&self) -> f64 {
        self.kernel_value
    }

    /// Optional exact kernel [`Decimal`] value when supplied (`KRN.NUM.KDEC`).
    pub const fn exact_decimal(&self) -> Option<Decimal> {
        self.exact_decimal
    }

    /// Immutable verbatim [`KernelFormattedValue`] (`KRN.NUM.FMT`).
    pub const fn formatted(&self) -> &KernelFormattedValue {
        &self.formatted
    }

    /// Borrowed verbatim display string (never reformatted across locales).
    pub fn as_str(&self) -> &str {
        self.formatted.as_str()
    }

    /// Total deterministic numeric ordering (`D0`) comparing exact [`Decimal`] values when present
    /// (via `fid_num::kdec::{cmp_dec, cmp}`) and finite normalized `f64` values otherwise.
    /// Never parses `self.formatted`.
    pub fn cmp_kernel(&self, other: &Self) -> Ordering {
        match (self.exact_decimal, other.exact_decimal) {
            (Some(a), Some(b)) => cmp_dec(&a, &b),
            (Some(a), None) => cmp_f64_dec(other.kernel_value, &a)
                .map(Ordering::reverse)
                .unwrap_or_else(|_| self.kernel_value.total_cmp(&other.kernel_value)),
            (None, Some(b)) => {
                cmp_f64_dec(self.kernel_value, &b).unwrap_or_else(|_| self.kernel_value.total_cmp(&other.kernel_value))
            }
            (None, None) => self.kernel_value.total_cmp(&other.kernel_value),
        }
    }
}

const fn normalize_zero(x: f64) -> f64 {
    if x == 0.0 {
        0.0
    } else {
        x
    }
}

// ------------------------------------------------------------------ Outcomes & Counts

/// All six result display outcomes (`REQ-VIZ.SHELL.TREE.RESULTS-002`, `VIZ.OVERLAY.STATUS`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ResultOutcome {
    Conforms = 0,
    Nonconforms = 1,
    Indeterminate = 2,
    NotDecidable = 3,
    Stale = 4,
    NotEvaluated = 5,
}

impl ResultOutcome {
    /// All six outcomes in canonical filter-bar order.
    pub const ALL: [Self; 6] =
        [Self::Conforms, Self::Nonconforms, Self::Indeterminate, Self::NotDecidable, Self::Stale, Self::NotEvaluated];

    /// Canonical uppercase wire string matching `VIZ.OVERLAY.STATUS` and `fixtures/viz/results-500`.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Conforms => "CONFORMS",
            Self::Nonconforms => "NONCONFORMS",
            Self::Indeterminate => "INDETERMINATE",
            Self::NotDecidable => "NOT_DECIDABLE",
            Self::Stale => "STALE",
            Self::NotEvaluated => "NOT_EVALUATED",
        }
    }

    /// Parses a canonical wire string (case-sensitive uppercase or lowercase `VIZ.OVERLAY.STATUS` names).
    pub fn parse(raw: &str) -> Option<Self> {
        match raw {
            "CONFORMS" | "conforms" => Some(Self::Conforms),
            "NONCONFORMS" | "nonconforms" => Some(Self::Nonconforms),
            "INDETERMINATE" | "indeterminate" => Some(Self::Indeterminate),
            "NOT_DECIDABLE" | "not_decidable" | "not-decidable" => Some(Self::NotDecidable),
            "STALE" | "stale" => Some(Self::Stale),
            "NOT_EVALUATED" | "not_evaluated" | "not-evaluated" => Some(Self::NotEvaluated),
            _ => None,
        }
    }

    /// Maps a kernel [`fid_kdec::Outcome`] into a [`ResultOutcome`].
    pub const fn from_kdec(outcome: KdecOutcome) -> Self {
        match outcome {
            KdecOutcome::Conforms => Self::Conforms,
            KdecOutcome::Nonconforms => Self::Nonconforms,
            KdecOutcome::Indeterminate => Self::Indeterminate,
            KdecOutcome::NotDecidable(_) => Self::NotDecidable,
        }
    }

    /// Crisp printable-ASCII non-color status glyph (`P-NOCOLOR`, native 8×8 bitmap support).
    pub const fn glyph(self) -> &'static str {
        match self {
            Self::Conforms => "[OK]",
            Self::Nonconforms => "[X]",
            Self::Indeterminate => "[!]",
            Self::NotDecidable => "[?]",
            Self::Stale => "[~]",
            Self::NotEvaluated => "[-]",
        }
    }

    /// Catalog message key for this outcome's status label.
    pub const fn message_key(self) -> &'static str {
        match self {
            Self::Conforms => MSG_RESULTS_OUTCOME_CONFORMS,
            Self::Nonconforms => MSG_RESULTS_OUTCOME_NONCONFORMS,
            Self::Indeterminate => MSG_RESULTS_OUTCOME_INDETERMINATE,
            Self::NotDecidable => MSG_RESULTS_OUTCOME_NOT_DECIDABLE,
            Self::Stale => MSG_RESULTS_OUTCOME_STALE,
            Self::NotEvaluated => MSG_RESULTS_OUTCOME_NOT_EVALUATED,
        }
    }

    /// Catalog message key for this outcome's filter button (`"{label} ({count})"`).
    pub const fn filter_message_key(self) -> &'static str {
        match self {
            Self::Conforms => MSG_RESULTS_FILTER_CONFORMS,
            Self::Nonconforms => MSG_RESULTS_FILTER_NONCONFORMS,
            Self::Indeterminate => MSG_RESULTS_FILTER_INDETERMINATE,
            Self::NotDecidable => MSG_RESULTS_FILTER_NOT_DECIDABLE,
            Self::Stale => MSG_RESULTS_FILTER_STALE,
            Self::NotEvaluated => MSG_RESULTS_FILTER_NOT_EVALUATED,
        }
    }

    /// Stable widget key segment for this outcome's filter button.
    pub const fn filter_widget_key(self) -> &'static str {
        match self {
            Self::Conforms => "filter_conforms",
            Self::Nonconforms => "filter_nonconforms",
            Self::Indeterminate => "filter_indeterminate",
            Self::NotDecidable => "filter_not_decidable",
            Self::Stale => "filter_stale",
            Self::NotEvaluated => "filter_not_evaluated",
        }
    }

    /// Audited semantic foreground token paired STRICTLY with [`UiStyleToken::SurfaceRaised`]
    /// (`>= 7.57:1` across `light`, `dark`, `hc`, and `floor`).
    pub const fn style_token(self) -> UiStyleToken {
        match self {
            Self::Conforms => UiStyleToken::StatusConforms,
            Self::Nonconforms => UiStyleToken::StatusNonconforms,
            Self::Indeterminate => UiStyleToken::StatusIndeterminate,
            Self::NotDecidable => UiStyleToken::StatusNotDecidable,
            Self::Stale => UiStyleToken::StatusStale,
            Self::NotEvaluated => UiStyleToken::StatusNotEvaluated,
        }
    }

    /// Deterministic severity-first sort rank (`NONCONFORMS < INDETERMINATE < NOT_DECIDABLE < STALE < NOT_EVALUATED < CONFORMS`).
    pub const fn sort_rank(self) -> u8 {
        match self {
            Self::Nonconforms => 0,
            Self::Indeterminate => 1,
            Self::NotDecidable => 2,
            Self::Stale => 3,
            Self::NotEvaluated => 4,
            Self::Conforms => 5,
        }
    }
}

impl fmt::Display for ResultOutcome {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Live counts across all six effective result outcomes (`REQ-VIZ.SHELL.TREE.RESULTS-002`, `AC-1`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct OutcomeCounts {
    pub total: usize,
    pub conforms: usize,
    pub nonconforms: usize,
    pub indeterminate: usize,
    pub not_decidable: usize,
    pub stale: usize,
    pub not_evaluated: usize,
}

impl OutcomeCounts {
    /// Returns the count for `outcome`.
    pub const fn count_of(&self, outcome: ResultOutcome) -> usize {
        match outcome {
            ResultOutcome::Conforms => self.conforms,
            ResultOutcome::Nonconforms => self.nonconforms,
            ResultOutcome::Indeterminate => self.indeterminate,
            ResultOutcome::NotDecidable => self.not_decidable,
            ResultOutcome::Stale => self.stale,
            ResultOutcome::NotEvaluated => self.not_evaluated,
        }
    }

    fn increment(&mut self, outcome: ResultOutcome) {
        self.total = self.total.saturating_add(1);
        match outcome {
            ResultOutcome::Conforms => self.conforms = self.conforms.saturating_add(1),
            ResultOutcome::Nonconforms => self.nonconforms = self.nonconforms.saturating_add(1),
            ResultOutcome::Indeterminate => self.indeterminate = self.indeterminate.saturating_add(1),
            ResultOutcome::NotDecidable => self.not_decidable = self.not_decidable.saturating_add(1),
            ResultOutcome::Stale => self.stale = self.stale.saturating_add(1),
            ResultOutcome::NotEvaluated => self.not_evaluated = self.not_evaluated.saturating_add(1),
        }
    }
}

// ------------------------------------------------------------------ Provenance (Prepared for VIZ.SHELL.TREE.WHY)

/// Structured non-prose standard citation carried on a [`ResultProvenance`] (`CONSTITUTION §5`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SpecContextRef {
    dialect: String,
    standards_ref: StandardsRef,
}

impl SpecContextRef {
    /// Validates and constructs a structured non-prose [`SpecContextRef`].
    pub fn new(dialect: &str, standard: &str, edition: &str, clause: &str) -> Result<Self, ResultsError> {
        let clean_dialect = sanitize_untrusted_text(dialect.trim());
        if clean_dialect.is_empty() || clean_dialect.len() > 32 {
            return Err(ResultsError::InvalidStandardsRef(format!(
                "dialect {dialect:?} must be 1..=32 non-empty bytes"
            )));
        }
        let standards_ref = StandardsRef::new(standard, edition, clause)
            .map_err(|e| ResultsError::InvalidStandardsRef(e.to_string()))?;
        Ok(Self { dialect: clean_dialect, standards_ref })
    }

    /// Tolerance dialect tag (e.g. `"ASME"`, `"ISO"`).
    pub fn dialect(&self) -> &str {
        &self.dialect
    }

    /// Validated non-prose [`StandardsRef`] (`designator`, `edition`, `clause`).
    pub const fn standards_ref(&self) -> &StandardsRef {
        &self.standards_ref
    }
}

/// Read-only `CONSTITUTION §5` provenance record carried by a [`ResultRow`] and passed directly
/// into `VIZ.SHELL.TREE.WHY`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResultProvenance {
    pub algorithm_id: String,
    pub algorithm_version: String,
    pub kernel_version: String,
    pub input_digests: Vec<Digest>,
    pub decision_rule_id: Option<String>,
    pub spec_context: Option<SpecContextRef>,
    pub journal_entry_hash: Option<Digest>,
}

// ------------------------------------------------------------------ ResultRow & Spec Builder

/// Input descriptor accepted by [`ResultRow::new`] to construct a validated read-only [`ResultRow`].
#[derive(Debug, Clone, PartialEq)]
pub struct ResultRowSpec {
    pub balloon: u32,
    pub characteristic_id: CharacteristicId,
    pub entity_id: ResultEntityId,
    pub name: String,
    pub feature_name: Option<String>,
    pub note: Option<String>,
    pub unit: String,
    pub nominal: Option<KernelNumericCell>,
    pub lsl: Option<KernelNumericCell>,
    pub usl: Option<KernelNumericCell>,
    pub actual: Option<KernelNumericCell>,
    pub deviation: Option<KernelNumericCell>,
    pub expanded_u: Option<KernelNumericCell>,
    pub uec: EvidenceClass,
    pub evaluation_basis: EvaluationBasis,
    pub outcome: ResultOutcome,
    pub stale: bool,
    pub stale_since_digest: Option<Digest>,
    pub reason_code: Option<ReasonCode>,
    pub claimed: bool,
    pub provisional: bool,
    pub declared_input: bool,
    pub uncharacterized_input: bool,
    pub provenance: Option<ResultProvenance>,
}

/// Immutable, validated results-table row (`REQ-001`..`REQ-007`).
///
/// Exposes read-only accessors ONLY — there are intentionally zero setters for measured values
/// of record (`REQ-VIZ.SHELL.TREE.RESULTS-005`).
#[derive(Debug, Clone, PartialEq)]
pub struct ResultRow {
    balloon: u32,
    characteristic_id: CharacteristicId,
    entity_id: ResultEntityId,
    name: String,
    feature_name: Option<String>,
    note: Option<String>,
    unit: String,
    nominal: Option<KernelNumericCell>,
    lsl: Option<KernelNumericCell>,
    usl: Option<KernelNumericCell>,
    actual: Option<KernelNumericCell>,
    deviation: Option<KernelNumericCell>,
    expanded_u: Option<KernelNumericCell>,
    uec: EvidenceClass,
    evaluation_basis: EvaluationBasis,
    kernel_outcome: ResultOutcome,
    stale: bool,
    stale_since_digest: Option<Digest>,
    reason_code: Option<ReasonCode>,
    claimed: bool,
    provisional: bool,
    declared_input: bool,
    uncharacterized_input: bool,
    provenance: Option<ResultProvenance>,
    stable_key: String,
}

impl ResultRow {
    /// Validates invariants and constructs a read-only [`ResultRow`].
    ///
    /// Enforces:
    /// - `lsl < usl` when both limits are present (`ResultsError::InvalidToleranceRange`).
    /// - `uec == EvidenceClass::Uec0 => expanded_u.is_none()` (`ResultsError::Uec0WithUncertainty`).
    /// - `expanded_u > 0.0` when present (`ResultsError::InvalidUncertainty`).
    /// - `outcome == ResultOutcome::NotDecidable => reason_code.is_some()` (`ResultsError::MissingReasonCode`).
    /// - C6 sanitization of untrusted `name`, `feature_name`, `note`, and `unit`.
    pub fn new(spec: ResultRowSpec) -> Result<Self, ResultsError> {
        if let (Some(lsl), Some(usl)) = (&spec.lsl, &spec.usl) {
            if lsl.cmp_kernel(usl) != Ordering::Less {
                return Err(ResultsError::InvalidToleranceRange {
                    lsl: lsl.as_str().to_string(),
                    usl: usl.as_str().to_string(),
                });
            }
        }
        if spec.uec == EvidenceClass::Uec0 && spec.expanded_u.is_some() {
            return Err(ResultsError::Uec0WithUncertainty);
        }
        if let Some(u) = &spec.expanded_u {
            if !(u.kernel_value() > 0.0 && u.kernel_value().is_finite()) {
                return Err(ResultsError::InvalidUncertainty(format!(
                    "expanded uncertainty U must be strictly positive, got {}",
                    u.as_str()
                )));
            }
        }
        if spec.outcome == ResultOutcome::NotDecidable && spec.reason_code.is_none() {
            return Err(ResultsError::MissingReasonCode);
        }
        let stale = spec.stale || spec.outcome == ResultOutcome::Stale;
        let clean_name = truncate_utf8_bytes(&sanitize_untrusted_text(&spec.name), MAX_TEXT_FIELD_BYTES).to_string();
        let clean_feature = spec
            .feature_name
            .as_deref()
            .map(|s| truncate_utf8_bytes(&sanitize_untrusted_text(s), MAX_TEXT_FIELD_BYTES).to_string())
            .filter(|s| !s.trim().is_empty());
        let clean_note = spec
            .note
            .as_deref()
            .map(|s| truncate_utf8_bytes(&sanitize_untrusted_text(s), MAX_TEXT_FIELD_BYTES).to_string())
            .filter(|s| !s.trim().is_empty());
        let clean_unit = truncate_utf8_bytes(&sanitize_untrusted_text(&spec.unit), MAX_UNIT_BYTES).to_string();
        let stable_key = compute_row_stable_key(&spec.characteristic_id);

        Ok(Self {
            balloon: spec.balloon,
            characteristic_id: spec.characteristic_id,
            entity_id: spec.entity_id,
            name: clean_name,
            feature_name: clean_feature,
            note: clean_note,
            unit: clean_unit,
            nominal: spec.nominal,
            lsl: spec.lsl,
            usl: spec.usl,
            actual: spec.actual,
            deviation: spec.deviation,
            expanded_u: spec.expanded_u,
            uec: spec.uec,
            evaluation_basis: spec.evaluation_basis,
            kernel_outcome: spec.outcome,
            stale,
            stale_since_digest: spec.stale_since_digest,
            reason_code: spec.reason_code,
            claimed: spec.claimed,
            provisional: spec.provisional,
            declared_input: spec.declared_input,
            uncharacterized_input: spec.uncharacterized_input,
            provenance: spec.provenance,
            stable_key,
        })
    }

    /// Builds a [`ResultRow`] directly from a checked [`fid_kdec::Decision`], preserving
    /// `claimed`, `declared_input`, `uncharacterized_input`, `UEC` class, and normalized
    /// `NOT_DECIDABLE` reason code (`UNC.DEC.TYPE`).
    ///
    /// Fails closed with [`ResultsError::Uec0WithUncertainty`] if the decision resolves to `UEC-0`
    /// while `expanded_u` is `Some(_)`, matching [`Self::new`].
    #[allow(clippy::too_many_arguments)]
    pub fn from_kdec_decision(
        balloon: u32,
        characteristic_id: CharacteristicId,
        entity_id: ResultEntityId,
        name: impl Into<String>,
        unit: impl Into<String>,
        nominal: Option<KernelNumericCell>,
        lsl: Option<KernelNumericCell>,
        usl: Option<KernelNumericCell>,
        actual: Option<KernelNumericCell>,
        deviation: Option<KernelNumericCell>,
        expanded_u: Option<KernelNumericCell>,
        evaluation_basis: EvaluationBasis,
        decision: &Decision,
        provisional: bool,
        provenance: Option<ResultProvenance>,
    ) -> Result<Self, ResultsError> {
        let uec = decision.basis().map_or(EvidenceClass::Uec0, |b| b.class());
        let outcome = ResultOutcome::from_kdec(decision.outcome());
        let reason_code = match decision.outcome() {
            KdecOutcome::NotDecidable(reason) => Some(reason_code_for_result_not_decidable(reason.wire())),
            _ => None,
        };
        Self::new(ResultRowSpec {
            balloon,
            characteristic_id,
            entity_id,
            name: name.into(),
            feature_name: None,
            note: None,
            unit: unit.into(),
            nominal,
            lsl,
            usl,
            actual,
            deviation,
            expanded_u,
            uec,
            evaluation_basis,
            outcome,
            stale: false,
            stale_since_digest: None,
            reason_code,
            claimed: decision.is_claimed(),
            provisional,
            declared_input: decision.rests_on_declared_input(),
            uncharacterized_input: decision.rests_on_uncharacterized_input(),
            provenance,
        })
    }

    /// Drawing balloon number.
    pub const fn balloon(&self) -> u32 {
        self.balloon
    }

    /// Characteristic identifier.
    pub const fn characteristic_id(&self) -> &CharacteristicId {
        &self.characteristic_id
    }

    /// Canonical lowercase RFC 4122 entity UUID for `view.fly_to@1` and `SceneGraph` matching.
    pub const fn entity_id(&self) -> &ResultEntityId {
        &self.entity_id
    }

    /// C6-sanitized characteristic display name.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// Optional C6-sanitized feature name.
    pub fn feature_name(&self) -> Option<&str> {
        self.feature_name.as_deref()
    }

    /// Optional C6-sanitized note text.
    pub fn note(&self) -> Option<&str> {
        self.note.as_deref()
    }

    /// C6-sanitized unit symbol (e.g. `"mm"`, `"deg"`).
    pub fn unit(&self) -> &str {
        &self.unit
    }

    /// Nominal numeric cell.
    pub const fn nominal(&self) -> Option<&KernelNumericCell> {
        self.nominal.as_ref()
    }

    /// Lower specification limit numeric cell.
    pub const fn lsl(&self) -> Option<&KernelNumericCell> {
        self.lsl.as_ref()
    }

    /// Upper specification limit numeric cell.
    pub const fn usl(&self) -> Option<&KernelNumericCell> {
        self.usl.as_ref()
    }

    /// Actual measured/evaluated numeric cell.
    pub const fn actual(&self) -> Option<&KernelNumericCell> {
        self.actual.as_ref()
    }

    /// Deviation numeric cell.
    pub const fn deviation(&self) -> Option<&KernelNumericCell> {
        self.deviation.as_ref()
    }

    /// Expanded uncertainty `U` numeric cell (`None` whenever `uec == EvidenceClass::Uec0`).
    pub const fn expanded_u(&self) -> Option<&KernelNumericCell> {
        self.expanded_u.as_ref()
    }

    /// Uncertainty evidence class (`UEC-0`..`UEC-3`).
    pub const fn uec(&self) -> EvidenceClass {
        self.uec
    }

    /// Evaluation basis (`POINTS`, `FEATURES`, `RESULTS_ONLY`, `DIRECT_READING`).
    pub const fn evaluation_basis(&self) -> EvaluationBasis {
        self.evaluation_basis
    }

    /// Effective display outcome: unconditionally [`ResultOutcome::Stale`] whenever
    /// [`Self::is_stale`] is `true`, never leaking a prior `CONFORMS`/`NONCONFORMS` outcome
    /// (`C2`, `VIZ.OVERLAY.STATUS`).
    pub const fn effective_outcome(&self) -> ResultOutcome {
        if self.is_stale() {
            ResultOutcome::Stale
        } else {
            self.kernel_outcome
        }
    }

    /// Whether this row is currently stale (`VIZ.RENDER.SCENE.STALE`).
    pub const fn is_stale(&self) -> bool {
        self.stale || matches!(self.kernel_outcome, ResultOutcome::Stale)
    }

    /// Digest at which this row became stale, if reported.
    pub const fn stale_since_digest(&self) -> Option<Digest> {
        self.stale_since_digest
    }

    /// Effective reason code exposed to accessibility and fix resolution (`None` when stale so
    /// stale rows never surface stale decision reasons as current).
    pub const fn effective_reason_code(&self) -> Option<&ReasonCode> {
        if self.is_stale() {
            None
        } else {
            self.reason_code.as_ref()
        }
    }

    /// Whether the underlying uncertainty statement was declared or spec-derived (`claimed`).
    pub const fn is_claimed(&self) -> bool {
        self.claimed
    }

    /// Whether the GD&T interpretation is provisional (`D-045`).
    pub const fn is_provisional(&self) -> bool {
        self.provisional
    }

    /// Whether the value rests on a declared input.
    pub const fn rests_on_declared_input(&self) -> bool {
        self.declared_input
    }

    /// Whether the value rests on an uncharacterized input.
    pub const fn rests_on_uncharacterized_input(&self) -> bool {
        self.uncharacterized_input
    }

    /// Parity with `fid_overlay::status::RenderSpec::claimed_styling()`: any claimed value or
    /// value resting on declared or uncharacterized input NEVER receives measured styling.
    pub const fn uses_claimed_styling(&self) -> bool {
        self.claimed || self.declared_input || self.uncharacterized_input
    }

    /// Optional `CONSTITUTION §5` provenance metadata for `VIZ.SHELL.TREE.WHY`.
    pub const fn provenance(&self) -> Option<&ResultProvenance> {
        self.provenance.as_ref()
    }

    /// Content-derived collision-free widget key segment independent of scroll offset or sort order.
    pub fn stable_key(&self) -> &str {
        &self.stable_key
    }

    /// Builds a [`FixContext`] populated with this row's `characteristic_id`, `entity_id`, and
    /// optional `dialect` for [`FixService`] placeholder substitution.
    pub fn fix_context(&self) -> FixContext {
        let mut ctx = FixContext::new()
            .with_characteristic_id(self.characteristic_id.as_str())
            .with_entity_id(self.entity_id.as_str());
        if let Some(dialect) =
            self.provenance.as_ref().and_then(|p| p.spec_context.as_ref()).map(SpecContextRef::dialect)
        {
            ctx = ctx.with_dialect(dialect);
        }
        ctx
    }

    /// Inline tolerance + uncertainty sparkbar geometry, or `None` when stale, missing limits, or
    /// missing actual value.
    pub fn sparkbar(&self) -> Option<SparkbarGeometry> {
        SparkbarGeometry::for_row(self)
    }
}

fn compute_row_stable_key(char_id: &CharacteristicId) -> String {
    let hash = digest_bytes(char_id.as_str().as_bytes()).0;
    let mut hex = String::with_capacity(12);
    for &b in hash.iter().take(6) {
        hex.push(hex_nibble(b >> 4));
        hex.push(hex_nibble(b & 0x0f));
    }
    let prefix = truncate_utf8_bytes(char_id.as_str(), 40);
    format!("r_{prefix}:{hex}")
}

// ------------------------------------------------------------------ Inline Tolerance + Uncertainty Sparkbar

/// Pure `D0` display-only geometry for an inline tolerance-utilisation and uncertainty guard-band
/// sparkbar (`REQ-VIZ.SHELL.TREE.RESULTS-007`, `AC-6`, `research/viz-ux-sota/UX-INTERACTION-SPEC.md` §3).
///
/// Computed strictly from kernel-supplied `f64` values for display; never alters verbatim kernel
/// display strings or kernel conformance outcomes.
#[derive(Debug, Clone, PartialEq)]
pub struct SparkbarGeometry {
    /// Normalized `[0.0, 1.0]` position of LSL tick (`Some(0.15)` when LSL is present).
    pub lsl_tick: Option<f64>,
    /// Normalized `[0.0, 1.0]` position of USL tick (`Some(0.85)` when USL is present).
    pub usl_tick: Option<f64>,
    /// Normalized `[0.0, 1.0]` position of nominal target, when present.
    pub nominal_tick: Option<f64>,
    /// Normalized `[0.0, 1.0]` position of actual measured value.
    pub marker_pos: f64,
    /// Normalized `[0.0, 1.0]` position of `actual - U` (`None` when `U` absent or `UEC-0`).
    pub whisker_low: Option<f64>,
    /// Normalized `[0.0, 1.0]` position of `actual + U` (`None` when `U` absent or `UEC-0`).
    pub whisker_high: Option<f64>,
    /// `true` when `(actual - U) < lsl && (actual + U) > lsl`.
    pub straddles_lsl: bool,
    /// `true` when `(actual - U) < usl && (actual + U) > usl`.
    pub straddles_usl: bool,
    /// `true` when `actual < lsl`.
    pub overflow_low: bool,
    /// `true` when `actual > usl`.
    pub overflow_high: bool,
    /// Display-only finite utilization magnitude for sorting the sparkbar column.
    pub utilization_ratio: f64,
}

impl SparkbarGeometry {
    /// Computes display-only sparkbar geometry from kernel-supplied `f64` values.
    ///
    /// Returns `None` if `actual` is non-finite, neither `lsl` nor `usl` is finite, `lsl >= usl`,
    /// or `expanded_u` is non-finite / `<= 0.0`.
    pub fn compute(
        nominal: Option<f64>,
        lsl: Option<f64>,
        usl: Option<f64>,
        actual: f64,
        expanded_u: Option<f64>,
    ) -> Option<Self> {
        if !actual.is_finite() {
            return None;
        }
        if let Some(n) = nominal {
            if !n.is_finite() {
                return None;
            }
        }
        if let Some(u) = expanded_u {
            if !(u.is_finite() && u > 0.0) {
                return None;
            }
        }

        let (lo_ref, hi_ref, lsl_tick, usl_tick) = match (lsl, usl) {
            (Some(lo), Some(hi)) => {
                if !lo.is_finite() || !hi.is_finite() || lo >= hi {
                    return None;
                }
                (lo, hi, Some(0.15), Some(0.85))
            }
            (None, Some(hi)) => {
                if !hi.is_finite() {
                    return None;
                }
                let lo = nominal.filter(|&n| n < hi).unwrap_or(if hi > 0.0 { 0.0 } else { hi - 1.0 });
                if !lo.is_finite() || lo >= hi {
                    return None;
                }
                (lo, hi, None, Some(0.85))
            }
            (Some(lo), None) => {
                if !lo.is_finite() {
                    return None;
                }
                let hi = nominal.filter(|&n| n > lo).unwrap_or(lo + 1.0);
                if !hi.is_finite() || lo >= hi {
                    return None;
                }
                (lo, hi, Some(0.15), None)
            }
            (None, None) => return None,
        };

        let span = hi_ref - lo_ref;
        if !(span.is_finite() && span > 0.0) {
            return None;
        }

        let map_pos = |x: f64| -> f64 {
            let t = (x - lo_ref) / span;
            let raw = 0.15 + 0.70 * t;
            if raw.is_finite() {
                normalize_zero(raw.clamp(0.0, 1.0))
            } else if x < lo_ref {
                0.0
            } else {
                1.0
            }
        };

        let marker_pos = map_pos(actual);
        let nominal_tick = nominal.map(map_pos);
        let overflow_low = lsl.is_some_and(|lo| actual < lo);
        let overflow_high = usl.is_some_and(|hi| actual > hi);

        let (whisker_low, whisker_high, straddles_lsl, straddles_usl) = match expanded_u {
            Some(u) => {
                let lo_end = actual - u;
                let hi_end = actual + u;
                let sl = lsl.is_some_and(|lo| lo_end < lo && hi_end > lo);
                let su = usl.is_some_and(|hi| lo_end < hi && hi_end > hi);
                (Some(map_pos(lo_end)), Some(map_pos(hi_end)), sl, su)
            }
            None => (None, None, false, false),
        };

        let center = match (lsl, usl) {
            (Some(lo), Some(hi)) => lo + 0.5 * (hi - lo),
            _ => nominal.unwrap_or(lo_ref),
        };
        let half_span = match (lsl, usl) {
            (Some(_), Some(_)) => 0.5 * span,
            _ => span,
        };
        let util_raw = if half_span > 0.0 && half_span.is_finite() { (actual - center).abs() / half_span } else { 0.0 };
        let utilization_ratio = if util_raw.is_finite() { normalize_zero(util_raw) } else { f64::MAX };

        Some(Self {
            lsl_tick,
            usl_tick,
            nominal_tick,
            marker_pos,
            whisker_low,
            whisker_high,
            straddles_lsl,
            straddles_usl,
            overflow_low,
            overflow_high,
            utilization_ratio,
        })
    }

    /// Computes sparkbar geometry for a [`ResultRow`].
    ///
    /// Always returns `None` for stale rows (`C2` — never leaks a prior conformance verdict via
    /// sparkbar position) and always omits uncertainty whiskers for `UEC-0`.
    pub fn for_row(row: &ResultRow) -> Option<Self> {
        if row.is_stale() {
            return None;
        }
        let actual = row.actual()?.kernel_value();
        let u =
            if row.uec() == EvidenceClass::Uec0 { None } else { row.expanded_u().map(KernelNumericCell::kernel_value) };
        Self::compute(
            row.nominal().map(KernelNumericCell::kernel_value),
            row.lsl().map(KernelNumericCell::kernel_value),
            row.usl().map(KernelNumericCell::kernel_value),
            actual,
            u,
        )
    }

    /// Renders a deterministic 23-character printable-ASCII non-color bar (`[` + 21 slots + `]`)
    /// using native 8×8 bitmap glyphs (`-` track, `|` limit ticks at cols 3 & 17, `*` actual
    /// marker, `(` / `)` expanded uncertainty `±U` whiskers when present).
    ///
    /// Guarantees:
    /// - Present `|` limit ticks at `SPARKBAR_LSL_COL` (3) and `SPARKBAR_USL_COL` (17) are never
    ///   overwritten.
    /// - Whenever `whisker_low.is_some() && whisker_high.is_some()`, `'('`, `'*'`, and `')'` are
    ///   always emitted in strict order `pos('(') < pos('*') < pos(')')` with exact visual
    ///   limit-crossing semantics for `overflow_low`, `overflow_high`, `straddles_lsl`, and
    ///   `straddles_usl` relative to both `|` ticks (`AC-6`, `P-NOCOLOR`).
    /// - Whenever whiskers are absent (`UEC-0`), zero `'('` or `')'` markers are emitted.
    pub fn render_non_color_bar(&self) -> String {
        let mut slots = ['-'; SPARKBAR_SLOTS];
        let max_slot = SPARKBAR_SLOTS - 1;
        let has_lsl = self.lsl_tick.is_some();
        let has_usl = self.usl_tick.is_some();

        if has_lsl {
            slots[SPARKBAR_LSL_COL] = '|';
        }
        if has_usl {
            slots[SPARKBAR_USL_COL] = '|';
        }

        let zone_min = if has_lsl { SPARKBAR_LSL_COL + 1 } else { 0 };
        let zone_max = if has_usl { SPARKBAR_USL_COL - 1 } else { max_slot };
        let ov_lo = has_lsl && self.overflow_low;
        let ov_hi = has_usl && self.overflow_high && !ov_lo;
        let st_lo = has_lsl && self.straddles_lsl;
        let st_hi = has_usl && self.straddles_usl;
        let raw_act = norm_to_slot(self.marker_pos, max_slot);

        let actual_col = if let (Some(wl), Some(wh)) = (self.whisker_low, self.whisker_high) {
            let raw_lo = norm_to_slot(wl, max_slot);
            let raw_hi = norm_to_slot(wh, max_slot);

            let (lo_col, act_col, hi_col) = if ov_lo {
                if st_hi {
                    let act = raw_act.clamp(1, SPARKBAR_LSL_COL - 1);
                    let lo = raw_lo.clamp(0, act - 1);
                    let hi = raw_hi.clamp(SPARKBAR_USL_COL + 1, max_slot);
                    (lo, act, hi)
                } else if st_lo {
                    let act = raw_act.clamp(1, SPARKBAR_LSL_COL - 1);
                    let lo = raw_lo.clamp(0, act - 1);
                    let hi = raw_hi.clamp(SPARKBAR_LSL_COL + 1, zone_max);
                    (lo, act, hi)
                } else {
                    (0, 1, SPARKBAR_LSL_COL - 1)
                }
            } else if ov_hi {
                if st_lo {
                    let act = raw_act.clamp(SPARKBAR_USL_COL + 1, max_slot - 1);
                    let lo = raw_lo.clamp(0, SPARKBAR_LSL_COL - 1);
                    let hi = raw_hi.clamp(act + 1, max_slot);
                    (lo, act, hi)
                } else if st_hi {
                    let act = raw_act.clamp(SPARKBAR_USL_COL + 1, max_slot - 1);
                    let lo = raw_lo.clamp(zone_min, SPARKBAR_USL_COL - 1);
                    let hi = raw_hi.clamp(act + 1, max_slot);
                    (lo, act, hi)
                } else {
                    (SPARKBAR_USL_COL + 1, SPARKBAR_USL_COL + 2, max_slot)
                }
            } else {
                let act_min = if st_lo { zone_min } else { zone_min + 1 };
                let act_max = if st_hi { zone_max } else { zone_max - 1 };
                let act = raw_act.clamp(act_min, act_max);
                let lo = if st_lo { raw_lo.clamp(0, SPARKBAR_LSL_COL - 1) } else { raw_lo.clamp(zone_min, act - 1) };
                let hi =
                    if st_hi { raw_hi.clamp(SPARKBAR_USL_COL + 1, max_slot) } else { raw_hi.clamp(act + 1, zone_max) };
                (lo, act, hi)
            };

            slots[lo_col] = '(';
            slots[hi_col] = ')';
            act_col
        } else if ov_lo {
            raw_act.clamp(0, SPARKBAR_LSL_COL - 1)
        } else if ov_hi {
            raw_act.clamp(SPARKBAR_USL_COL + 1, max_slot)
        } else {
            raw_act.clamp(zone_min, zone_max)
        };

        slots[actual_col] = '*';

        let mut out = String::with_capacity(SPARKBAR_SLOTS + 2);
        out.push('[');
        for ch in slots {
            out.push(ch);
        }
        out.push(']');
        out
    }

    /// Non-empty accessible state descriptor for the sparkbar cell.
    pub const fn state_summary(&self) -> &'static str {
        if self.straddles_lsl && self.straddles_usl {
            "guard_band_straddles_both"
        } else if self.straddles_usl {
            "guard_band_straddles_usl"
        } else if self.straddles_lsl {
            "guard_band_straddles_lsl"
        } else if self.overflow_high {
            "over_usl"
        } else if self.overflow_low {
            "under_lsl"
        } else if self.whisker_low.is_some() {
            "within_limits_with_u"
        } else {
            "within_limits_no_u"
        }
    }
}

fn norm_to_slot(pos: f64, max_slot: usize) -> usize {
    if !pos.is_finite() {
        return 0;
    }
    let max_f = max_slot as f64;
    (pos * max_f).round().clamp(0.0, max_f) as usize
}

// ------------------------------------------------------------------ Columns, Sorting & Filtering

/// Columns displayed by [`ResultsPanel`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ResultColumn {
    Balloon,
    Characteristic,
    Nominal,
    Lsl,
    Usl,
    Actual,
    Deviation,
    UncertaintyU,
    Sparkbar,
    Uec,
    Basis,
    Status,
}

impl ResultColumn {
    /// All 12 columns in canonical default order (`Balloon` and `Characteristic` frozen by default).
    pub const ALL: [Self; 12] = [
        Self::Balloon,
        Self::Characteristic,
        Self::Nominal,
        Self::Lsl,
        Self::Usl,
        Self::Actual,
        Self::Deviation,
        Self::UncertaintyU,
        Self::Sparkbar,
        Self::Uec,
        Self::Basis,
        Self::Status,
    ];

    /// Stable widget key segment for this column's header.
    pub const fn header_key(self) -> &'static str {
        match self {
            Self::Balloon => "col_balloon",
            Self::Characteristic => "col_characteristic",
            Self::Nominal => "col_nominal",
            Self::Lsl => "col_lsl",
            Self::Usl => "col_usl",
            Self::Actual => "col_actual",
            Self::Deviation => "col_deviation",
            Self::UncertaintyU => "col_u_expanded",
            Self::Sparkbar => "col_sparkbar",
            Self::Uec => "col_uec",
            Self::Basis => "col_basis",
            Self::Status => "col_status",
        }
    }

    /// Catalog message key for this column's header.
    pub const fn message_key(self) -> &'static str {
        match self {
            Self::Balloon => MSG_RESULTS_COL_BALLOON,
            Self::Characteristic => MSG_RESULTS_COL_CHARACTERISTIC,
            Self::Nominal => MSG_RESULTS_COL_NOMINAL,
            Self::Lsl => MSG_RESULTS_COL_LSL,
            Self::Usl => MSG_RESULTS_COL_USL,
            Self::Actual => MSG_RESULTS_COL_ACTUAL,
            Self::Deviation => MSG_RESULTS_COL_DEVIATION,
            Self::UncertaintyU => MSG_RESULTS_COL_U_EXPANDED,
            Self::Sparkbar => MSG_RESULTS_COL_SPARKBAR,
            Self::Uec => MSG_RESULTS_COL_UEC,
            Self::Basis => MSG_RESULTS_COL_BASIS,
            Self::Status => MSG_RESULTS_COL_STATUS,
        }
    }

    /// Tabular decimal alignment column key for right-aligned lining numeral columns (`REQ-007`).
    pub const fn decimal_column_key(self) -> Option<&'static str> {
        match self {
            Self::Nominal => Some("col_nominal"),
            Self::Lsl => Some("col_lsl"),
            Self::Usl => Some("col_usl"),
            Self::Actual => Some("col_actual"),
            Self::Deviation => Some("col_deviation"),
            Self::UncertaintyU => Some("col_u_expanded"),
            _ => None,
        }
    }
}

/// Sort direction for a [`SortSpec`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum SortDirection {
    Ascending,
    Descending,
}

impl SortDirection {
    /// Wire label used in accessibility state summaries.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Ascending => "asc",
            Self::Descending => "desc",
        }
    }
}

/// Active column sort specification (`REQ-001`, `AC-4`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SortSpec {
    pub column: ResultColumn,
    pub direction: SortDirection,
}

impl SortSpec {
    /// Creates a new [`SortSpec`].
    pub const fn new(column: ResultColumn, direction: SortDirection) -> Self {
        Self { column, direction }
    }
}

/// Active outcome, evaluation-basis, and search filters (`REQ-002`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ResultFilter {
    /// When empty, all outcomes are included; otherwise rows must match one of these outcomes.
    pub outcomes: BTreeSet<ResultOutcome>,
    /// When empty, all evaluation bases are included; otherwise rows must match one of these bases.
    pub bases: BTreeSet<EvaluationBasis>,
    /// Bounded C6-sanitized ASCII case-insensitive substring filter.
    pub search_query: String,
}

impl ResultFilter {
    /// Returns `true` when no outcome, basis, or search filters are active.
    pub fn is_empty(&self) -> bool {
        self.outcomes.is_empty() && self.bases.is_empty() && self.search_query.is_empty()
    }
}

// ------------------------------------------------------------------ Actions

/// Result of activating a row to fly the 3D viewport camera to its characteristic
/// (`REQ-VIZ.SHELL.TREE.RESULTS-005`, `AC-5`).
#[derive(Debug, Clone, PartialEq)]
pub struct FlyToActivation {
    pub command: CommandId,
    pub entity_id: ResultEntityId,
    pub characteristic_id: CharacteristicId,
    pub viewport: String,
    pub envelope: Envelope,
    pub journal_head_before: Option<Digest>,
    pub journal_head_after: Option<Digest>,
}

/// Request produced when activating a row's `"Why?"` action (`REQ-004`, `VIZ.SHELL.TREE.WHY`).
#[derive(Debug, Clone, PartialEq)]
pub struct WhyRequest {
    pub command: CommandId,
    pub characteristic_id: CharacteristicId,
    pub entity_id: ResultEntityId,
    pub params: CValue,
}

// ------------------------------------------------------------------ ResultsPanel

/// Virtualised metrology results table panel (`viz.results`, `VIZ.SHELL.TREE.RESULTS`).
///
/// Register opt-in via [`ResultsPanel::panel_decl`] or [`ResultsPanel::panel_decl_capped`]
/// without altering [`crate::dock::DockHost::register_demo_panels`].
#[derive(Debug, Clone)]
pub struct ResultsPanel {
    records: Vec<ResultRow>,
    index_by_char: BTreeMap<CharacteristicId, usize>,
    visible_indices: Vec<usize>,
    cached_counts: OutcomeCounts,
    filter: ResultFilter,
    sort: Option<SortSpec>,
    columns: Vec<ResultColumn>,
    frozen_columns: usize,
    horizontal_scroll: usize,
    scroll_offset: usize,
    max_visible_rows: usize,
    selected_rows: BTreeSet<CharacteristicId>,
    focused_row: Option<CharacteristicId>,
    default_viewport: String,
    fix_service: Arc<FixService>,
    last_why_request: Option<WhyRequest>,
    scene_managed_stale: BTreeSet<CharacteristicId>,
}

impl ResultsPanel {
    /// Creates an empty [`ResultsPanel`] backed by a shared [`FixService`].
    pub fn new(fix_service: Arc<FixService>) -> Self {
        Self {
            records: Vec::new(),
            index_by_char: BTreeMap::new(),
            visible_indices: Vec::new(),
            cached_counts: OutcomeCounts::default(),
            filter: ResultFilter::default(),
            sort: None,
            columns: ResultColumn::ALL.to_vec(),
            frozen_columns: DEFAULT_FROZEN_COLUMNS,
            horizontal_scroll: 0,
            scroll_offset: 0,
            max_visible_rows: DEFAULT_MAX_VISIBLE_RESULTS,
            selected_rows: BTreeSet::new(),
            focused_row: None,
            default_viewport: DEFAULT_VIEWPORT_ID.to_string(),
            fix_service,
            last_why_request: None,
            scene_managed_stale: BTreeSet::new(),
        }
    }

    /// Creates an empty [`ResultsPanel`] using the shipped `fix-catalogue@1` (fail-soft if degraded).
    pub fn with_shipped_fixes() -> Self {
        Self::new(Arc::new(FixService::shipped_or_degraded()))
    }

    /// Creates a [`ResultsPanel`] loading a `fix-catalogue@1` file from disk, degrading fail-softly
    /// with a banner diagnostic on any I/O, symlink, size, or schema error.
    pub fn from_catalogue_file_or_degraded(path: &Path) -> Self {
        Self::new(Arc::new(FixService::from_file_or_degraded(path)))
    }

    /// Creates a [`ResultsPanel`] loading a `fix-catalogue@1` byte payload, degrading fail-softly
    /// on error.
    pub fn from_catalogue_bytes_or_degraded(source: &str, bytes: &[u8]) -> Self {
        Self::new(Arc::new(FixService::from_bytes_or_degraded(source, bytes)))
    }

    /// Shared [`FixService`] backing catalogued fix actions in this panel.
    pub fn fix_service(&self) -> &Arc<FixService> {
        &self.fix_service
    }

    /// Replaces the panel's [`FixService`].
    pub fn set_fix_service(&mut self, fix_service: Arc<FixService>) {
        self.fix_service = fix_service;
    }

    /// Appends one validated [`ResultRow`], enforcing `MAX_RESULT_ROWS` and unique `characteristic_id`.
    pub fn push_row(&mut self, row: ResultRow) -> Result<(), ResultsError> {
        if self.records.len() >= MAX_RESULT_ROWS {
            return Err(ResultsError::TooManyRows { count: self.records.len() + 1, limit: MAX_RESULT_ROWS });
        }
        if self.index_by_char.contains_key(&row.characteristic_id) {
            return Err(ResultsError::DuplicateCharacteristic(row.characteristic_id.as_str().to_string()));
        }
        let idx = self.records.len();
        self.index_by_char.insert(row.characteristic_id.clone(), idx);
        self.records.push(row);
        self.rebuild_counts_and_view();
        Ok(())
    }

    /// Atomically replaces all rows in the table (`O(N log N)` single rebuild).
    pub fn set_rows(&mut self, rows: Vec<ResultRow>) -> Result<(), ResultsError> {
        if rows.len() > MAX_RESULT_ROWS {
            return Err(ResultsError::TooManyRows { count: rows.len(), limit: MAX_RESULT_ROWS });
        }
        let mut next_index = BTreeMap::new();
        for (idx, row) in rows.iter().enumerate() {
            if next_index.insert(row.characteristic_id.clone(), idx).is_some() {
                return Err(ResultsError::DuplicateCharacteristic(row.characteristic_id.as_str().to_string()));
            }
        }
        self.records = rows;
        self.index_by_char = next_index;
        self.selected_rows.retain(|id| self.index_by_char.contains_key(id));
        self.scene_managed_stale.clear();
        if let Some(ref focused) = self.focused_row {
            if !self.index_by_char.contains_key(focused) {
                self.focused_row = None;
            }
        }
        self.scroll_offset = 0;
        self.rebuild_counts_and_view();
        Ok(())
    }

    /// Parses and validates a `fid.viz.results.fixture` v1 JSON byte payload (such as
    /// `fixtures/viz/results-500/results-500.json`).
    pub fn load_fixture_bytes(source: &str, bytes: &[u8]) -> Result<Vec<ResultRow>, ResultsError> {
        let clean_source = sanitize_untrusted_text(source);
        if bytes.len() > MAX_RESULTS_FIXTURE_BYTES {
            return Err(ResultsError::FixtureLoad {
                source: clean_source,
                detail: format!("payload {} bytes exceeds {} byte limit", bytes.len(), MAX_RESULTS_FIXTURE_BYTES),
            });
        }
        let parsed =
            fid_canon::parse_with_limits(bytes, MAX_RESULTS_FIXTURE_BYTES, MAX_RESULTS_FIXTURE_DEPTH).map_err(|e| {
                ResultsError::FixtureLoad { source: clean_source.clone(), detail: format!("invalid JSON: {e}") }
            })?;
        let CValue::Obj(root) = parsed else {
            return Err(ResultsError::FixtureLoad {
                source: clean_source,
                detail: "fixture root must be a JSON object".to_string(),
            });
        };
        if root.get("format") != Some(&CValue::Str("fid.viz.results.fixture".to_string())) {
            return Err(ResultsError::FixtureLoad {
                source: clean_source,
                detail: "expected format \"fid.viz.results.fixture\"".to_string(),
            });
        }
        if !cvalue_is_version_1(root.get("version")) {
            return Err(ResultsError::FixtureLoad {
                source: clean_source,
                detail: "expected integer version 1".to_string(),
            });
        }
        let Some(CValue::Arr(items)) = root.get("records") else {
            return Err(ResultsError::FixtureLoad {
                source: clean_source,
                detail: "missing `records` array".to_string(),
            });
        };
        if items.len() > MAX_RESULT_ROWS {
            return Err(ResultsError::TooManyRows { count: items.len(), limit: MAX_RESULT_ROWS });
        }
        let mut rows = Vec::with_capacity(items.len());
        let mut seen_chars = BTreeSet::new();
        for (idx, item) in items.iter().enumerate() {
            let row = parse_fixture_record(item).map_err(|detail| ResultsError::FixtureLoad {
                source: clean_source.clone(),
                detail: format!("record[{idx}]: {detail}"),
            })?;
            if !seen_chars.insert(row.characteristic_id.clone()) {
                return Err(ResultsError::DuplicateCharacteristic(row.characteristic_id.as_str().to_string()));
            }
            rows.push(row);
        }
        Ok(rows)
    }

    /// Reads and validates a `fid.viz.results.fixture` v1 JSON file from disk, refusing symlinks
    /// and non-regular files and capping reads at [`MAX_RESULTS_FIXTURE_BYTES`] + 1 bytes.
    pub fn load_fixture_file(path: &Path) -> Result<Vec<ResultRow>, ResultsError> {
        let source = sanitize_untrusted_text(&path.display().to_string());
        let bytes = read_regular_fixture_file(path, &source)?;
        Self::load_fixture_bytes(&source, &bytes)
    }

    /// Synchronizes row `stale` state against a live [`SceneGraph`] (`VIZ.RENDER.SCENE.STALE`),
    /// preserving `claimed`, `provisional`, `declared_input`, `uncharacterized_input`, and
    /// `evaluation_basis` while ensuring stale rows never leak prior `CONFORMS`/`NONCONFORMS`
    /// outcomes or filter counts.
    ///
    /// Enforces conservative fail-closed precedence `Stale > Error/NotEvaluated > Kernel` across
    /// multiple scene nodes sharing an entity UUID, OR-merges evidence flags across `Stale` nodes,
    /// and never clears a row whose `kernel_outcome` is [`ResultOutcome::Stale`] until fresh rows
    /// are supplied via [`Self::set_rows`].
    ///
    /// Un-staling is fail closed. A scene sync clears `stale` only on a row that an earlier sync
    /// staled (never on a row loaded stale), and only when every [`DisplayStatus::Kernel`] status
    /// the scene reports for the row's entity agrees with what the row recorded: the same outcome
    /// (for `NOT_DECIDABLE`, the same reason code) and no evidence flag the row lacks. If any kernel
    /// status differs, the entity was recomputed to something this row does not show, so the row
    /// stays stale until [`Self::set_rows`] supplies fresh rows.
    pub fn sync_scene_graph(&mut self, graph: &SceneGraph) {
        self.sync_scene_statuses(
            graph.outdated().map(|uuid| uuid.to_string()),
            graph.nodes().map(|node| (node.identity.entity().to_string(), &node.status)),
        );
    }

    fn sync_scene_statuses<'a>(
        &mut self,
        outdated_entities: impl IntoIterator<Item = String>,
        node_statuses: impl IntoIterator<Item = (String, &'a DisplayStatus)>,
    ) {
        let mut stale_entities: BTreeMap<String, (Option<Digest>, bool, bool, bool)> = BTreeMap::new();
        let mut non_fresh_entities: BTreeSet<String> = BTreeSet::new();
        let mut fresh_entities: BTreeMap<String, Vec<KernelStatus>> = BTreeMap::new();

        for entity_key in outdated_entities {
            stale_entities.entry(entity_key).or_insert((None, false, false, false));
        }
        for (key, status) in node_statuses {
            match status {
                DisplayStatus::Stale { since_digest, evidence } => {
                    fresh_entities.remove(&key);
                    stale_entities
                        .entry(key)
                        .and_modify(|entry| {
                            if entry.0.is_none() {
                                entry.0 = Some(*since_digest);
                            }
                            entry.1 |= evidence.claimed;
                            entry.2 |= evidence.declared_input;
                            entry.3 |= evidence.uncharacterized_input;
                        })
                        .or_insert((
                            Some(*since_digest),
                            evidence.claimed,
                            evidence.declared_input,
                            evidence.uncharacterized_input,
                        ));
                }
                DisplayStatus::Error(_) | DisplayStatus::NotEvaluated => {
                    fresh_entities.remove(&key);
                    non_fresh_entities.insert(key);
                }
                DisplayStatus::Kernel(kernel) => {
                    if !stale_entities.contains_key(&key) && !non_fresh_entities.contains(&key) {
                        let seen = fresh_entities.entry(key).or_default();
                        if !seen.contains(kernel) {
                            seen.push(*kernel);
                        }
                    }
                }
            }
        }

        let mut changed = false;
        for row in &mut self.records {
            let entity_key = row.entity_id.as_str();
            if let Some(&(since, claimed, declared, unchar)) = stale_entities.get(entity_key) {
                if !row.stale {
                    row.stale = true;
                    self.scene_managed_stale.insert(row.characteristic_id.clone());
                    changed = true;
                }
                if since.is_some() && row.stale_since_digest != since {
                    row.stale_since_digest = since;
                    changed = true;
                }
                if claimed && !row.claimed {
                    row.claimed = true;
                    changed = true;
                }
                if declared && !row.declared_input {
                    row.declared_input = true;
                    changed = true;
                }
                if unchar && !row.uncharacterized_input {
                    row.uncharacterized_input = true;
                    changed = true;
                }
            } else if row.stale && row.kernel_outcome != ResultOutcome::Stale {
                // Fail closed: only a row an earlier sync staled may be un-staled, and only when every kernel
                // status the scene reports for its entity agrees with what the row recorded.
                let reported = fresh_entities.get(entity_key);
                let agrees = reported.is_none_or(|seen| seen.iter().all(|k| kernel_status_agrees(row, k)));
                if !agrees {
                    // The entity was recomputed to something this row does not show: the row stays stale
                    // until `set_rows` supplies fresh rows, whatever a later sync reports.
                    self.scene_managed_stale.remove(&row.characteristic_id);
                } else if !non_fresh_entities.contains(entity_key)
                    && self.scene_managed_stale.remove(&row.characteristic_id)
                {
                    row.stale = false;
                    row.stale_since_digest = None;
                    changed = true;
                }
            }
        }

        if changed {
            self.rebuild_counts_and_view();
        }
    }

    // ---- Queries & Accessors (Read-Only) ----

    /// Cached counts across all rows by effective outcome (`REQ-002`, `AC-1`).
    pub const fn counts(&self) -> OutcomeCounts {
        self.cached_counts
    }

    /// Total number of rows loaded in the table (unfiltered).
    pub fn total_len(&self) -> usize {
        self.records.len()
    }

    /// Number of rows matching the active filters.
    pub fn filtered_len(&self) -> usize {
        self.visible_indices.len()
    }

    /// Returns `true` when the table has zero loaded rows.
    pub fn is_empty(&self) -> bool {
        self.records.is_empty()
    }

    /// Active filter configuration.
    pub const fn filter(&self) -> &ResultFilter {
        &self.filter
    }

    /// Active sort specification, if any.
    pub const fn sort(&self) -> Option<SortSpec> {
        self.sort
    }

    /// Returns the `visible_idx`-th row in the current filtered and sorted view.
    pub fn visible_row_at(&self, visible_idx: usize) -> Option<&ResultRow> {
        self.visible_indices.get(visible_idx).and_then(|&rec_idx| self.records.get(rec_idx))
    }

    /// Iterates all rows matching the current filters in active sorted order.
    pub fn visible_rows(&self) -> impl Iterator<Item = &ResultRow> {
        self.visible_indices.iter().filter_map(|&idx| self.records.get(idx))
    }

    /// Looks up a row by its characteristic ID regardless of active filters.
    pub fn row_by_id(&self, id: &str) -> Option<&ResultRow> {
        let parsed = CharacteristicId::parse(id).ok()?;
        let &idx = self.index_by_char.get(&parsed)?;
        self.records.get(idx)
    }

    /// Configured default viewport identifier for `view.fly_to@1`.
    pub fn default_viewport(&self) -> &str {
        &self.default_viewport
    }

    /// Sets the default viewport identifier used by [`Self::activate_row`].
    pub fn set_default_viewport(&mut self, viewport: &str) -> Result<(), ResultsError> {
        self.default_viewport = validate_viewport_id(viewport)?;
        Ok(())
    }

    /// Most recent [`WhyRequest`] triggered via [`Self::activate_why`], if any.
    pub const fn last_why_request(&self) -> Option<&WhyRequest> {
        self.last_why_request.as_ref()
    }

    // ---- Filtering & Sorting ----

    /// Replaces the outcome filter with a single outcome (`Some`) or clears it (`None`).
    pub fn set_outcome_filter(&mut self, outcome: Option<ResultOutcome>) {
        self.filter.outcomes.clear();
        if let Some(o) = outcome {
            self.filter.outcomes.insert(o);
        }
        self.scroll_offset = 0;
        self.rebuild_view();
    }

    /// Toggles `outcome` in the multi-select outcome filter set.
    pub fn toggle_outcome_filter(&mut self, outcome: ResultOutcome) {
        if !self.filter.outcomes.remove(&outcome) {
            self.filter.outcomes.insert(outcome);
        }
        self.scroll_offset = 0;
        self.rebuild_view();
    }

    /// Replaces the evaluation-basis filter with a single basis (`Some`) or clears it (`None`).
    pub fn set_basis_filter(&mut self, basis: Option<EvaluationBasis>) {
        self.filter.bases.clear();
        if let Some(b) = basis {
            self.filter.bases.insert(b);
        }
        self.scroll_offset = 0;
        self.rebuild_view();
    }

    /// Sets the C6-sanitized search query (bounded at [`MAX_SEARCH_QUERY_BYTES`]).
    pub fn set_search_query(&mut self, query: &str) -> Result<(), ResultsError> {
        if query.len() > MAX_SEARCH_QUERY_BYTES {
            return Err(ResultsError::QueryTooLong { bytes: query.len(), limit: MAX_SEARCH_QUERY_BYTES });
        }
        let clean = sanitize_untrusted_text(query.trim());
        self.filter.search_query = truncate_utf8_bytes(&clean, MAX_SEARCH_QUERY_BYTES).to_string();
        self.scroll_offset = 0;
        self.rebuild_view();
        Ok(())
    }

    /// Clears all outcome, basis, and search filters.
    pub fn clear_filters(&mut self) {
        self.filter.outcomes.clear();
        self.filter.bases.clear();
        self.filter.search_query.clear();
        self.scroll_offset = 0;
        self.rebuild_view();
    }

    /// Sets the active column sort (`REQ-001`, `AC-4`), sorting numeric columns strictly by kernel
    /// numeric values (`f64` / [`Decimal`]) with deterministic tie-breaker `(balloon, characteristic_id)`.
    pub fn set_sort(&mut self, sort: Option<SortSpec>) {
        self.sort = sort;
        self.scroll_offset = 0;
        self.sort_visible_indices();
    }

    // ---- Virtual Scrolling, Selection & Frozen Columns ----

    /// Number of leading columns pinned during horizontal scrolling.
    pub fn frozen_column_count(&self) -> usize {
        self.frozen_columns.min(self.columns.len())
    }

    /// Sets the number of frozen leading columns (clamped to `0..=columns.len()`), re-clamping
    /// `horizontal_scroll` against the remaining scrollable column count.
    pub fn set_frozen_columns(&mut self, count: usize) {
        self.frozen_columns = count.min(self.columns.len());
        let max_off = self.columns.len().saturating_sub(self.frozen_columns);
        self.horizontal_scroll = self.horizontal_scroll.min(max_off);
    }

    /// Slice of leading frozen columns.
    pub fn frozen_columns(&self) -> &[ResultColumn] {
        let n = self.frozen_column_count();
        &self.columns[..n]
    }

    /// Slice of horizontally scrollable non-frozen columns starting from `horizontal_scroll`.
    ///
    /// Toolkit renderers use [`Self::frozen_columns`] and [`Self::scrollable_columns`] for
    /// horizontal viewport culling while [`Self::render_ui_capped`] emits the full semantic
    /// column set for complete accessibility and control-channel inspection.
    pub fn scrollable_columns(&self) -> &[ResultColumn] {
        let frozen = self.frozen_column_count();
        let rest = &self.columns[frozen..];
        let offset = self.horizontal_scroll.min(rest.len());
        &rest[offset..]
    }

    /// Current horizontal scroll offset over non-frozen columns.
    pub const fn horizontal_scroll(&self) -> usize {
        self.horizontal_scroll
    }

    /// Sets the horizontal scroll offset over non-frozen columns.
    pub fn set_horizontal_scroll(&mut self, offset: usize) {
        let max_off = self.columns.len().saturating_sub(self.frozen_column_count());
        self.horizontal_scroll = offset.min(max_off);
    }

    /// Current vertical virtual-scroll start row offset.
    pub const fn scroll_offset(&self) -> usize {
        self.scroll_offset
    }

    /// Sets the vertical virtual-scroll start row offset.
    pub fn set_scroll_offset(&mut self, offset: usize) {
        self.scroll_offset = offset;
    }

    /// Configured maximum visible rows rendered per frame.
    pub const fn max_visible_rows(&self) -> usize {
        self.max_visible_rows
    }

    /// Sets the per-frame virtualised visible row window (clamped to `1..=MAX_VISIBLE_RESULTS_CAP`).
    pub fn set_max_visible_rows(&mut self, max_rows: usize) {
        self.max_visible_rows = max_rows.clamp(1, MAX_VISIBLE_RESULTS_CAP);
    }

    /// Selected characteristic IDs (used by TSV copy when `selected_only == true` and reflected in
    /// rendered row state summaries).
    pub const fn selected_rows(&self) -> &BTreeSet<CharacteristicId> {
        &self.selected_rows
    }

    /// Currently focused characteristic ID (updated by row selection and activation and reflected
    /// in rendered row state summaries).
    pub const fn focused_row(&self) -> Option<&CharacteristicId> {
        self.focused_row.as_ref()
    }

    /// Selects a visible row by index.
    pub fn select_visible_row(&mut self, visible_idx: usize) -> Result<(), ResultsError> {
        let id =
            self.visible_row_at(visible_idx).ok_or(ResultsError::UnknownRow(visible_idx))?.characteristic_id.clone();
        self.selected_rows.insert(id.clone());
        self.focused_row = Some(id);
        Ok(())
    }

    /// Clears all selected rows.
    pub fn clear_selection(&mut self) {
        self.selected_rows.clear();
    }

    // ---- Bus-Only Actions (Zero Side Doors, Zero Value-of-Record Edits) ----

    /// Activates the `visible_idx`-th visible row, submitting `R1` `view.fly_to@1` strictly via
    /// [`ShellBus::submit`] with `{"entity": "<uuid>", "viewport": "<id>"}` (`REQ-005`, `AC-5`).
    ///
    /// Records `journal_head_before` and `journal_head_after` so callers can assert zero journaling.
    pub fn activate_row(
        &mut self,
        visible_idx: usize,
        viewport: Option<&str>,
        bus: &mut ShellBus,
    ) -> Result<FlyToActivation, ResultsError> {
        let row = self.visible_row_at(visible_idx).ok_or(ResultsError::UnknownRow(visible_idx))?;
        let char_id = row.characteristic_id.clone();
        let entity_id = row.entity_id.clone();
        self.submit_fly_to(char_id, entity_id, viewport, bus)
    }

    /// Activates a row addressed by characteristic ID, submitting `view.fly_to@1` via [`ShellBus::submit`].
    pub fn activate_row_by_id(
        &mut self,
        characteristic_id: &str,
        viewport: Option<&str>,
        bus: &mut ShellBus,
    ) -> Result<FlyToActivation, ResultsError> {
        let parsed = CharacteristicId::parse(characteristic_id)?;
        let &rec_idx = self
            .index_by_char
            .get(&parsed)
            .ok_or_else(|| ResultsError::UnknownCharacteristic(parsed.as_str().to_string()))?;
        let entity_id = self.records[rec_idx].entity_id.clone();
        self.submit_fly_to(parsed, entity_id, viewport, bus)
    }

    fn submit_fly_to(
        &mut self,
        characteristic_id: CharacteristicId,
        entity_id: ResultEntityId,
        viewport: Option<&str>,
        bus: &mut ShellBus,
    ) -> Result<FlyToActivation, ResultsError> {
        let vp = match viewport {
            Some(v) => validate_viewport_id(v)?,
            None => self.default_viewport.clone(),
        };
        let command = parse_cmd_id_const(VIEW_FLY_TO_CMD);
        let mut params = BTreeMap::new();
        params.insert("entity".to_string(), CValue::Str(entity_id.as_str().to_string()));
        params.insert("viewport".to_string(), CValue::Str(vp.clone()));

        let journal_head_before = bus.last_committed_head().copied();
        let envelope = bus.submit(command.clone(), CValue::Obj(params));
        let journal_head_after = bus.last_committed_head().copied();
        self.focused_row = Some(characteristic_id.clone());

        Ok(FlyToActivation {
            command,
            entity_id,
            characteristic_id,
            viewport: vp,
            envelope,
            journal_head_before,
            journal_head_after,
        })
    }

    /// Activates the `"Why?"` action on the `visible_idx`-th row (`REQ-004`, zero journal mutation).
    pub fn activate_why(&mut self, visible_idx: usize) -> Result<WhyRequest, ResultsError> {
        let row = self.visible_row_at(visible_idx).ok_or(ResultsError::UnknownRow(visible_idx))?;
        let req = build_why_request(row);
        self.last_why_request = Some(req.clone());
        Ok(req)
    }

    /// Activates the `"Why?"` action on a row addressed by characteristic ID.
    pub fn activate_why_by_id(&mut self, characteristic_id: &str) -> Result<WhyRequest, ResultsError> {
        let parsed = CharacteristicId::parse(characteristic_id)?;
        let &rec_idx = self
            .index_by_char
            .get(&parsed)
            .ok_or_else(|| ResultsError::UnknownCharacteristic(parsed.as_str().to_string()))?;
        let req = build_why_request(&self.records[rec_idx]);
        self.last_why_request = Some(req.clone());
        Ok(req)
    }

    /// Resolves catalogued fix actions for the `visible_idx`-th row using the shared [`FixService`].
    pub fn fixes_for_row(
        &self,
        visible_idx: usize,
        palette_index: Option<&PaletteIndex>,
        manifest: Option<&Projection>,
        principal: PrincipalKind,
    ) -> Result<FixResolution, ResultsError> {
        let row = self.visible_row_at(visible_idx).ok_or(ResultsError::UnknownRow(visible_idx))?;
        let Some(rc) = row.effective_reason_code() else {
            return Ok(FixResolution {
                actions: Vec::new(),
                not_catalogued: false,
                degraded: self.fix_service.is_degraded(),
            });
        };
        Ok(self.fix_service.resolve_fixes_for_principal(
            rc.as_str(),
            &row.fix_context(),
            palette_index,
            manifest,
            principal,
        ))
    }

    /// Activates the `fix_index`-th catalogued fix action of the `visible_idx`-th visible row
    /// strictly via [`FixService::execute_fix`] (`AC-3`, `C3`).
    pub fn activate_fix(
        &self,
        visible_idx: usize,
        fix_index: usize,
        palette_index: Option<&PaletteIndex>,
        precond_eval: Option<&dyn PreconditionEvaluator>,
        ui_text: &dyn UiText,
        bus: &mut ShellBus,
    ) -> Result<FixActivation, ResultsError> {
        let resolution = self.fixes_for_row(visible_idx, palette_index, bus.manifest(), bus.principal_kind())?;
        let resolved =
            resolution.actions.get(fix_index).ok_or(ResultsError::UnknownFix { row_index: visible_idx, fix_index })?;
        Ok(FixService::execute_fix(resolved, palette_index, precond_eval, ui_text, bus))
    }

    // ---- TSV Copy (Verbatim Displayed Strings) ----

    /// Formats the visible (or selected visible) rows as a LF-terminated TSV string preserving
    /// verbatim [`KernelFormattedValue`] strings and flattening `\t`/`\r`/`\n` inside text cells
    /// to spaces (`VIZ.SHELL.TREE.RESULTS` §Scope).
    ///
    /// The status cell of a row carrying an evidence flag ends with a fixed ASCII marker such as
    /// ` [provisional; claimed]` (tokens `provisional`, `claimed`, `declared_input`,
    /// `uncharacterized_input`, in that order), so a provisional or claimed value never copies out
    /// looking measured or final (`D-045`). A row with no flag is unchanged.
    pub fn copy_tsv(&self, selected_only: bool, ui_text: &dyn UiText) -> String {
        let empty_args = Args::empty();
        let missing_text = ui_text.message(&parse_msg_id_const(MSG_RESULTS_VALUE_MISSING), &empty_args);
        let uec0_text = ui_text.message(&parse_msg_id_const(MSG_RESULTS_UEC_NOT_EVALUATED), &empty_args);
        let spark_unavail = ui_text.message(&parse_msg_id_const(MSG_RESULTS_SPARKBAR_UNAVAILABLE), &empty_args);

        let mut out = String::new();
        for (col_idx, &col) in self.columns.iter().enumerate() {
            if col_idx > 0 {
                out.push('\t');
            }
            let hdr = ui_text.message(&parse_msg_id_const(col.message_key()), &empty_args);
            out.push_str(&sanitize_tsv_cell(hdr.as_ref()));
        }
        out.push('\n');

        let mut emitted = 0usize;
        for &rec_idx in &self.visible_indices {
            if emitted >= MAX_TSV_COPY_ROWS {
                break;
            }
            let row = &self.records[rec_idx];
            if selected_only && !self.selected_rows.contains(&row.characteristic_id) {
                continue;
            }
            let eff_outcome = row.effective_outcome();
            for (col_idx, &col) in self.columns.iter().enumerate() {
                if col_idx > 0 {
                    out.push('\t');
                }
                match col {
                    ResultColumn::Balloon => out.push_str(&row.balloon.to_string()),
                    ResultColumn::Characteristic => out.push_str(&sanitize_tsv_cell(&row.name)),
                    ResultColumn::Nominal => {
                        let s = row.nominal.as_ref().map_or(missing_text.as_ref(), KernelNumericCell::as_str);
                        out.push_str(&sanitize_tsv_cell(s));
                    }
                    ResultColumn::Lsl => {
                        let s = row.lsl.as_ref().map_or(missing_text.as_ref(), KernelNumericCell::as_str);
                        out.push_str(&sanitize_tsv_cell(s));
                    }
                    ResultColumn::Usl => {
                        let s = row.usl.as_ref().map_or(missing_text.as_ref(), KernelNumericCell::as_str);
                        out.push_str(&sanitize_tsv_cell(s));
                    }
                    ResultColumn::Actual => {
                        let s = row.actual.as_ref().map_or(missing_text.as_ref(), KernelNumericCell::as_str);
                        out.push_str(&sanitize_tsv_cell(s));
                    }
                    ResultColumn::Deviation => {
                        let s = row.deviation.as_ref().map_or(missing_text.as_ref(), KernelNumericCell::as_str);
                        out.push_str(&sanitize_tsv_cell(s));
                    }
                    ResultColumn::UncertaintyU => {
                        let s = if row.uec == EvidenceClass::Uec0 {
                            uec0_text.as_ref()
                        } else {
                            row.expanded_u.as_ref().map_or(missing_text.as_ref(), KernelNumericCell::as_str)
                        };
                        out.push_str(&sanitize_tsv_cell(s));
                    }
                    ResultColumn::Sparkbar => {
                        if let Some(geom) = SparkbarGeometry::for_row(row) {
                            out.push_str(&sanitize_tsv_cell(&geom.render_non_color_bar()));
                        } else {
                            out.push_str(&sanitize_tsv_cell(spark_unavail.as_ref()));
                        }
                    }
                    ResultColumn::Uec => {
                        let uec_txt = ui_text.message(&parse_msg_id_const(uec_message_key(row.uec)), &empty_args);
                        out.push_str(&sanitize_tsv_cell(uec_txt.as_ref()));
                    }
                    ResultColumn::Basis => {
                        let b_txt =
                            ui_text.message(&parse_msg_id_const(basis_message_key(row.evaluation_basis)), &empty_args);
                        out.push_str(&sanitize_tsv_cell(b_txt.as_ref()));
                    }
                    ResultColumn::Status => {
                        let st_txt = ui_text.message(&parse_msg_id_const(eff_outcome.message_key()), &empty_args);
                        out.push_str(&sanitize_tsv_cell(st_txt.as_ref()));
                        out.push_str(&tsv_evidence_suffix(row));
                    }
                }
            }
            out.push('\n');
            emitted = emitted.saturating_add(1);
        }
        out
    }

    /// Generates TSV text via [`Self::copy_tsv`] and places it onto `clipboard`.
    pub fn copy_tsv_to_clipboard(
        &self,
        selected_only: bool,
        ui_text: &dyn UiText,
        clipboard: &mut dyn ClipboardSink,
    ) -> Result<String, ResultsError> {
        let tsv = self.copy_tsv(selected_only, ui_text);
        clipboard.copy_text(&tsv).map_err(ResultsError::ClipboardFailed)?;
        Ok(tsv)
    }

    // ---- Rendering & Opt-In Panel Registration ----

    /// Renders the results panel through [`PanelUi`] using [`Self::max_visible_rows`].
    pub fn render_ui(&self, ui: &mut PanelUi) {
        self.render_ui_capped(ui, self.max_visible_rows);
    }

    /// Renders the results panel through [`PanelUi`], virtualised to
    /// `max_visible_rows.clamp(1, MAX_VISIBLE_RESULTS_CAP)` rows (`O(visible_rows)`).
    ///
    /// Semantic [`PanelUi`] output always retains the complete column set for accessibility and
    /// control-channel inspection, while toolkit renderers perform horizontal viewport culling via
    /// [`Self::frozen_columns`] and [`Self::scrollable_columns`] (and the current horizontal scroll
    /// offset is exposed in the table state summary as `hscroll=<offset>`).
    pub fn render_ui_capped(&self, ui: &mut PanelUi, max_visible_rows: usize) {
        let title_msg = parse_msg_id_const(MSG_RESULTS_TITLE);
        let summary_msg = parse_msg_id_const(MSG_RESULTS_SUMMARY);
        let table_msg = parse_msg_id_const(MSG_RESULTS_TABLE);
        let empty_msg = parse_msg_id_const(MSG_RESULTS_EMPTY);
        let filter_group_msg = parse_msg_id_const(MSG_RESULTS_FILTER_GROUP);
        let filter_all_msg = parse_msg_id_const(MSG_RESULTS_FILTER_ALL);
        let clear_msg = parse_msg_id_const(MSG_RESULTS_ACTION_CLEAR);
        let copy_tsv_msg = parse_msg_id_const(MSG_RESULTS_ACTION_COPY_TSV);
        let fly_to_msg = parse_msg_id_const(MSG_RESULTS_ACTION_FLY_TO);
        let why_msg = parse_msg_id_const(MSG_RESULTS_ACTION_WHY);
        let row_summary_msg = parse_msg_id_const(MSG_RESULTS_ROW_SUMMARY);
        let missing_msg = parse_msg_id_const(MSG_RESULTS_VALUE_MISSING);
        let uec_not_eval_msg = parse_msg_id_const(MSG_RESULTS_UEC_NOT_EVALUATED);
        let spark_unavail_msg = parse_msg_id_const(MSG_RESULTS_SPARKBAR_UNAVAILABLE);
        let no_fix_msg = parse_msg_id_const(MSG_NO_FIX_AVAILABLE);
        let badge_claimed_msg = parse_msg_id_const(MSG_RESULTS_BADGE_CLAIMED);
        let badge_declared_msg = parse_msg_id_const(MSG_RESULTS_BADGE_DECLARED);
        let badge_unchar_msg = parse_msg_id_const(MSG_RESULTS_BADGE_UNCHAR);
        let badge_provisional_msg = parse_msg_id_const(MSG_RESULTS_BADGE_PROVISIONAL);

        let fly_to_cmd = parse_cmd_id_const(VIEW_FLY_TO_CMD);
        let why_cmd = parse_cmd_id_const(EXPLAIN_RESULT_CMD);

        ui.heading("title", title_msg, None);

        let total = self.records.len();
        // Filters and counts of nothing say nothing.
        if total == 0 {
            let none = parse_msg_id_const(MSG_RESULTS_NONE);
            ui.text("empty", none, UiStyleToken::TextSecondary, UiStyleToken::SurfaceRaised);
            return;
        }

        let filtered = self.visible_indices.len();
        let summary_args = Args::new()
            .with_ui_number("visible", UiNumber::Count(i64::try_from(filtered).unwrap_or(i64::MAX)))
            .with_ui_number("total", UiNumber::Count(i64::try_from(total).unwrap_or(i64::MAX)));
        let summary_lbl = ui.message(&summary_msg, &summary_args);
        ui.ax_live_status("summary", summary_lbl, LiveRegion::Polite);

        if let Some(diag) = self.fix_service.load_diagnostic() {
            let cat_err_msg = parse_msg_id_const(MSG_CATALOGUE_LOAD_ERROR);
            let cat_err_args = Args::new().with_text("code", &diag.code).with_text("detail", &diag.detail);
            let cat_err_lbl = ui.message(&cat_err_msg, &cat_err_args);
            ui.text("catalogue_degraded", cat_err_lbl, UiStyleToken::StatusNonconforms, UiStyleToken::SurfaceRaised);
        }

        let counts = self.cached_counts;
        let filter_state = format!("active_outcomes={}", self.filter.outcomes.len());
        ui.ax_group("filters", filter_group_msg, &filter_state, |grp| {
            let all_active = self.filter.outcomes.is_empty();
            let all_args =
                Args::new().with_ui_number("count", UiNumber::Count(i64::try_from(counts.total).unwrap_or(i64::MAX)));
            let all_lbl = grp.message(&filter_all_msg, &all_args);
            let (all_fg, all_bg) = filter_button_tokens(all_active);
            grp.ax_button_described(
                "filter_all",
                all_lbl,
                None,
                None,
                None,
                all_fg,
                all_bg,
                if all_active { "pressed" } else { "enabled" },
            );

            for outcome in ResultOutcome::ALL {
                let active = self.filter.outcomes.contains(&outcome);
                let cnt = counts.count_of(outcome);
                let args = Args::new().with_ui_number("count", UiNumber::Count(i64::try_from(cnt).unwrap_or(i64::MAX)));
                let lbl = grp.message(&parse_msg_id_const(outcome.filter_message_key()), &args);
                let (fg, bg) = filter_button_tokens(active);
                grp.ax_button_described(
                    outcome.filter_widget_key(),
                    lbl,
                    None,
                    None,
                    None,
                    fg,
                    bg,
                    if active { "pressed" } else { "enabled" },
                );
            }

            if !self.filter.is_empty() {
                grp.ax_button_described(
                    "clear_filters",
                    clear_msg,
                    None,
                    None,
                    None,
                    UiStyleToken::TextPrimary,
                    UiStyleToken::SurfaceRaised,
                    "enabled",
                );
            }
            grp.ax_button_described(
                "copy_tsv",
                copy_tsv_msg,
                None,
                None,
                None,
                UiStyleToken::TextPrimary,
                UiStyleToken::SurfaceRaised,
                "enabled",
            );
        });

        if filtered == 0 {
            ui.text("empty", empty_msg, UiStyleToken::TextSecondary, UiStyleToken::SurfaceRaised);
            return;
        }

        let (start, count) = self.visible_window(max_visible_rows);
        let frozen_n = self.frozen_column_count();
        let hscroll = self.columns.len().saturating_sub(frozen_n).saturating_sub(self.scrollable_columns().len());
        let table_state = format!(
            "rows={filtered}, total={total}, offset={start}, visible={count}, frozen={frozen_n}, hscroll={hscroll}"
        );

        ui.table("table", table_msg, &table_state, |tbl| {
            for (col_idx, &col) in self.columns.iter().enumerate() {
                let col_msg = parse_msg_id_const(col.message_key());
                let is_frozen = col_idx < frozen_n;
                let sort_part = self.sort.filter(|s| s.column == col).map(|s| s.direction.as_str());
                let col_state = match (is_frozen, sort_part) {
                    (true, Some(dir)) => format!("frozen, sort={dir}"),
                    (true, None) => "frozen".to_string(),
                    (false, Some(dir)) => format!("sort={dir}"),
                    (false, None) => "column-header".to_string(),
                };
                tbl.column_header(col.header_key(), col_msg, &col_state);
            }

            for (win_offset, &rec_idx) in self.visible_indices.iter().skip(start).take(count).enumerate() {
                let row = &self.records[rec_idx];
                let eff_outcome = row.effective_outcome();
                let claimed = row.uses_claimed_styling();
                let is_selected = self.selected_rows.contains(&row.characteristic_id);
                let is_focused = self.focused_row.as_ref() == Some(&row.characteristic_id);
                let hdr_state = match (is_selected, is_focused) {
                    (true, true) => format!("{}, selected, focused", eff_outcome.as_str()),
                    (true, false) => format!("{}, selected", eff_outcome.as_str()),
                    (false, true) => format!("{}, focused", eff_outcome.as_str()),
                    (false, false) => eff_outcome.as_str().to_string(),
                };
                let fly_to_state = match (is_selected, is_focused) {
                    (true, true) => "selected, focused",
                    (true, false) => "selected",
                    (false, true) => "focused",
                    (false, false) => "enabled",
                };
                let balloon_str = row.balloon.to_string();
                let row_args = Args::new().with_text("balloon", &balloon_str).with_text("name", &row.name);
                let row_summary = tbl.message(&row_summary_msg, &row_args);
                let pos = Some(AxPositionMeta {
                    row_index: u32::try_from(start.saturating_add(win_offset)).ok(),
                    row_count: u32::try_from(filtered).ok(),
                    position_in_set: u32::try_from(start.saturating_add(win_offset).saturating_add(1)).ok(),
                    size_of_set: u32::try_from(filtered).ok(),
                    ..AxPositionMeta::default()
                });
                let (val_fg, val_bg, val_border) = if claimed {
                    (
                        UiStyleToken::TextValueClaimed,
                        UiStyleToken::SurfaceValueClaimed,
                        Some(UiStyleToken::BorderValueClaimed),
                    )
                } else {
                    (UiStyleToken::TextValueMeasured, UiStyleToken::SurfaceRaised, Some(UiStyleToken::BorderSubtle))
                };

                tbl.ax_table_row(row.stable_key(), row_summary.clone(), Some(row.entity_id.as_str()), |tr| {
                    tr.row_header("hdr", row_summary.clone(), &hdr_state);
                    tr.ax_action("fly_to", fly_to_msg.clone(), fly_to_cmd.clone(), fly_to_state);

                    if eff_outcome == ResultOutcome::NotDecidable {
                        let rc = row
                            .effective_reason_code()
                            .cloned()
                            .unwrap_or_else(|| parse_reason_code_const("decide.not_decidable"));
                        let rc_str = rc.as_str().to_string();
                        tr.ax_not_decidable(
                            "state",
                            row_summary.clone(),
                            rc,
                            row.evaluation_basis,
                            row.entity_id.as_str(),
                            None,
                            |nd| {
                                emit_optional_numeric_cell(
                                    nd,
                                    "val",
                                    row.actual.as_ref(),
                                    &missing_msg,
                                    val_fg,
                                    val_bg,
                                    val_border,
                                    ResultColumn::Actual.decimal_column_key(),
                                    pos.clone(),
                                );
                                nd.ax_action("why", why_msg.clone(), why_cmd.clone(), "enabled");
                                emit_row_fixes(nd, &self.fix_service, &rc_str, &no_fix_msg);
                            },
                        );
                    } else {
                        let container_rc = row.effective_reason_code().cloned();
                        let container_rc_str = container_rc.as_ref().map(|r| r.as_str().to_string());
                        tr.ax_value_of_record_group(
                            "value",
                            row_summary.clone(),
                            row.actual.as_ref().map(|c| c.formatted().clone()),
                            row.evaluation_basis,
                            row.entity_id.as_str(),
                            container_rc,
                            claimed,
                            None,
                            |vor| {
                                emit_optional_numeric_cell(
                                    vor,
                                    "val",
                                    row.actual.as_ref(),
                                    &missing_msg,
                                    val_fg,
                                    val_bg,
                                    val_border,
                                    ResultColumn::Actual.decimal_column_key(),
                                    pos.clone(),
                                );
                                vor.ax_action("why", why_msg.clone(), why_cmd.clone(), "enabled");
                                if let Some(ref rc_str) = container_rc_str {
                                    emit_row_fixes(vor, &self.fix_service, rc_str, &no_fix_msg);
                                }
                            },
                        );
                    }

                    tr.table_cell_styled(
                        "balloon",
                        UntrustedText::from_content(&balloon_str),
                        UiStyleToken::TextPrimary,
                        UiStyleToken::SurfaceRaised,
                        Some(UiStyleToken::BorderSubtle),
                        "readonly",
                        None,
                        true,
                        None,
                    );
                    emit_optional_numeric_cell(
                        tr,
                        "nominal",
                        row.nominal.as_ref(),
                        &missing_msg,
                        UiStyleToken::TextPrimary,
                        UiStyleToken::SurfaceRaised,
                        Some(UiStyleToken::BorderSubtle),
                        ResultColumn::Nominal.decimal_column_key(),
                        None,
                    );
                    emit_optional_numeric_cell(
                        tr,
                        "lsl",
                        row.lsl.as_ref(),
                        &missing_msg,
                        UiStyleToken::TextPrimary,
                        UiStyleToken::SurfaceRaised,
                        Some(UiStyleToken::BorderSubtle),
                        ResultColumn::Lsl.decimal_column_key(),
                        None,
                    );
                    emit_optional_numeric_cell(
                        tr,
                        "usl",
                        row.usl.as_ref(),
                        &missing_msg,
                        UiStyleToken::TextPrimary,
                        UiStyleToken::SurfaceRaised,
                        Some(UiStyleToken::BorderSubtle),
                        ResultColumn::Usl.decimal_column_key(),
                        None,
                    );
                    emit_optional_numeric_cell(
                        tr,
                        "deviation",
                        row.deviation.as_ref(),
                        &missing_msg,
                        val_fg,
                        val_bg,
                        val_border,
                        ResultColumn::Deviation.decimal_column_key(),
                        None,
                    );

                    if row.uec == EvidenceClass::Uec0 {
                        tr.table_cell_styled(
                            "u_expanded",
                            uec_not_eval_msg.clone(),
                            UiStyleToken::TextSecondary,
                            UiStyleToken::SurfaceRaised,
                            Some(UiStyleToken::BorderSubtle),
                            "not_evaluated",
                            None,
                            true,
                            None,
                        );
                    } else {
                        emit_optional_numeric_cell(
                            tr,
                            "u_expanded",
                            row.expanded_u.as_ref(),
                            &missing_msg,
                            val_fg,
                            val_bg,
                            val_border,
                            ResultColumn::UncertaintyU.decimal_column_key(),
                            None,
                        );
                    }

                    if let Some(geom) = SparkbarGeometry::for_row(row) {
                        let bar = geom.render_non_color_bar();
                        tr.table_cell_styled(
                            "sparkbar",
                            UntrustedText::from_content(&bar),
                            UiStyleToken::TextPrimary,
                            UiStyleToken::SurfaceRaised,
                            Some(UiStyleToken::BorderSubtle),
                            geom.state_summary(),
                            None,
                            true,
                            None,
                        );
                    } else {
                        tr.table_cell_styled(
                            "sparkbar",
                            spark_unavail_msg.clone(),
                            UiStyleToken::TextSecondary,
                            UiStyleToken::SurfaceRaised,
                            Some(UiStyleToken::BorderSubtle),
                            "unavailable",
                            None,
                            true,
                            None,
                        );
                    }

                    tr.table_cell_styled(
                        "uec",
                        parse_msg_id_const(uec_message_key(row.uec)),
                        UiStyleToken::TextPrimary,
                        UiStyleToken::SurfaceRaised,
                        Some(UiStyleToken::BorderSubtle),
                        row.uec.wire(),
                        None,
                        true,
                        None,
                    );

                    let basis_msg = parse_msg_id_const(basis_message_key(row.evaluation_basis));
                    tr.ax_basis_chip(
                        "basis",
                        basis_msg.clone(),
                        row.evaluation_basis,
                        UiStyleToken::TextPrimary,
                        UiStyleToken::SurfaceRaised,
                        Some(basis_msg),
                    );

                    // Status chip ALWAYS paints on SurfaceRaised (>= 7.57:1 across all 4 themes)
                    // and NEVER repeats reason_code (Finding #7).
                    let outcome_msg = parse_msg_id_const(eff_outcome.message_key());
                    tr.ax_status_chip(
                        "status",
                        eff_outcome.glyph(),
                        outcome_msg.clone(),
                        eff_outcome.style_token(),
                        UiStyleToken::SurfaceRaised,
                        Some(outcome_msg),
                        None,
                    );

                    if row.claimed {
                        tr.ax_status_chip(
                            "badge_claimed",
                            "[C]",
                            badge_claimed_msg.clone(),
                            UiStyleToken::TextValueClaimed,
                            UiStyleToken::SurfaceValueClaimed,
                            Some(badge_claimed_msg.clone()),
                            None,
                        );
                    }
                    if row.declared_input {
                        tr.ax_status_chip(
                            "badge_declared",
                            "[D]",
                            badge_declared_msg.clone(),
                            UiStyleToken::TextValueClaimed,
                            UiStyleToken::SurfaceValueClaimed,
                            Some(badge_declared_msg.clone()),
                            None,
                        );
                    }
                    if row.uncharacterized_input {
                        tr.ax_status_chip(
                            "badge_unchar",
                            "[U]",
                            badge_unchar_msg.clone(),
                            UiStyleToken::TextValueClaimed,
                            UiStyleToken::SurfaceValueClaimed,
                            Some(badge_unchar_msg.clone()),
                            None,
                        );
                    }
                    if row.provisional {
                        tr.ax_status_chip(
                            "badge_provisional",
                            "[P]",
                            badge_provisional_msg.clone(),
                            UiStyleToken::TextSecondary,
                            UiStyleToken::SurfaceRaised,
                            Some(badge_provisional_msg.clone()),
                            None,
                        );
                    }
                });
            }
        });
    }

    /// Creates an opt-in registerable [`PanelDecl`] (`viz.results`) backed by a shared
    /// [`ResultsPanel`] without altering [`crate::dock::DockHost::register_demo_panels`].
    pub fn panel_decl(panel: Arc<Mutex<ResultsPanel>>) -> Result<PanelDecl, DockError> {
        Ok(PanelDecl {
            id: PanelId::parse(RESULTS_PANEL_ID)?,
            owning_crate: "fid-shell".to_string(),
            title: MessageId::parse(MSG_RESULTS_TITLE)?,
            default_area: DockArea::Bottom,
            is_viewport: false,
            redact_in_capture: false,
            render: Box::new(move |ui| {
                let guard = panel.lock().unwrap_or_else(PoisonError::into_inner);
                guard.render_ui(ui);
            }),
        })
    }

    /// Creates an opt-in registerable [`PanelDecl`] (`viz.results`) with an explicit per-frame
    /// virtualised row cap (`max_visible_rows.clamp(1, MAX_VISIBLE_RESULTS_CAP)`).
    pub fn panel_decl_capped(panel: Arc<Mutex<ResultsPanel>>, max_visible_rows: usize) -> Result<PanelDecl, DockError> {
        let cap = max_visible_rows.clamp(1, MAX_VISIBLE_RESULTS_CAP);
        Ok(PanelDecl {
            id: PanelId::parse(RESULTS_PANEL_ID)?,
            owning_crate: "fid-shell".to_string(),
            title: MessageId::parse(MSG_RESULTS_TITLE)?,
            default_area: DockArea::Bottom,
            is_viewport: false,
            redact_in_capture: false,
            render: Box::new(move |ui| {
                let guard = panel.lock().unwrap_or_else(PoisonError::into_inner);
                guard.render_ui_capped(ui, cap);
            }),
        })
    }

    // ---- Internal Indexing, Filtering & Deterministic Sorting ----

    fn visible_window(&self, requested_cap: usize) -> (usize, usize) {
        let total = self.visible_indices.len();
        if total == 0 {
            return (0, 0);
        }
        let cap = requested_cap.clamp(1, MAX_VISIBLE_RESULTS_CAP);
        if total <= cap {
            return (0, total);
        }
        let max_start = total.saturating_sub(cap);
        let start = self.scroll_offset.min(max_start);
        (start, cap.min(total.saturating_sub(start)))
    }

    fn rebuild_counts_and_view(&mut self) {
        let mut counts = OutcomeCounts::default();
        for row in &self.records {
            counts.increment(row.effective_outcome());
        }
        self.cached_counts = counts;
        self.rebuild_view();
    }

    fn rebuild_view(&mut self) {
        self.visible_indices.clear();
        if self.filter.is_empty() {
            self.visible_indices.extend(0..self.records.len());
        } else {
            let query_lower = self.filter.search_query.to_ascii_lowercase();
            let query_bytes = query_lower.as_bytes();
            let has_outcomes = !self.filter.outcomes.is_empty();
            let has_bases = !self.filter.bases.is_empty();
            let has_query = !query_bytes.is_empty();

            for (idx, row) in self.records.iter().enumerate() {
                if has_outcomes && !self.filter.outcomes.contains(&row.effective_outcome()) {
                    continue;
                }
                if has_bases && !self.filter.bases.contains(&row.evaluation_basis) {
                    continue;
                }
                if has_query && !row_matches_query(row, query_bytes) {
                    continue;
                }
                self.visible_indices.push(idx);
            }
        }
        self.sort_visible_indices();
    }

    fn sort_visible_indices(&mut self) {
        let records = &self.records;
        match self.sort {
            None => {
                self.visible_indices.sort_unstable_by(|&a, &b| cmp_row_tiebreak(&records[a], &records[b]));
            }
            Some(spec) => {
                self.visible_indices.sort_unstable_by(|&a, &b| {
                    cmp_rows_by_column(&records[a], &records[b], spec.column, spec.direction)
                });
            }
        }
    }
}

// ------------------------------------------------------------------ Helpers

const fn filter_button_tokens(active: bool) -> (UiStyleToken, UiStyleToken) {
    if active {
        (UiStyleToken::BrandOnAccent, UiStyleToken::BrandAccent)
    } else {
        (UiStyleToken::TextPrimary, UiStyleToken::SurfaceRaised)
    }
}

/// Whether a scene [`KernelStatus`] can be shown equal to what `row` recorded: the same outcome
/// (for `NOT_DECIDABLE`, the same normalized reason code) and no evidence flag the row lacks.
/// Anything else is a mismatch, so a stale row stays stale ([`ResultsPanel::sync_scene_graph`]).
fn kernel_status_agrees(row: &ResultRow, status: &KernelStatus) -> bool {
    let outcome_agrees = ResultOutcome::from_kdec(status.outcome) == row.kernel_outcome;
    let reason_agrees = match status.outcome {
        KdecOutcome::NotDecidable(reason) => {
            let scene_reason = reason_code_for_result_not_decidable(reason.wire());
            row.reason_code.as_ref() == Some(&scene_reason)
        }
        _ => true,
    };
    let claimed_ok = row.claimed || !status.claimed;
    let declared_ok = row.declared_input || !status.declared_input;
    let unchar_ok = row.uncharacterized_input || !status.uncharacterized_input;
    outcome_agrees && reason_agrees && claimed_ok && declared_ok && unchar_ok
}

/// Fixed ASCII evidence marker appended to a row's TSV status cell (`D-045`): a provisional or
/// claimed value must never copy out looking measured or final. Lists every evidence flag the
/// on-screen row badges, in a fixed order and as fixed non-localised tokens, for example
/// `" [provisional; claimed]"`. Empty for a row with no flag, so its TSV line is unchanged.
fn tsv_evidence_suffix(row: &ResultRow) -> String {
    let mut tokens: Vec<&str> = Vec::new();
    if row.provisional {
        tokens.push("provisional");
    }
    if row.claimed {
        tokens.push("claimed");
    }
    if row.declared_input {
        tokens.push("declared_input");
    }
    if row.uncharacterized_input {
        tokens.push("uncharacterized_input");
    }
    if tokens.is_empty() {
        return String::new();
    }
    format!(" [{}]", tokens.join("; "))
}

#[allow(clippy::too_many_arguments)]
fn emit_optional_numeric_cell(
    ui: &mut PanelUi,
    key: &str,
    cell: Option<&KernelNumericCell>,
    missing_msg: &MessageId,
    fg: UiStyleToken,
    bg: UiStyleToken,
    border: Option<UiStyleToken>,
    decimal_column: Option<&str>,
    position: Option<AxPositionMeta>,
) {
    match cell {
        Some(c) => {
            ui.table_cell_styled(
                key,
                c.formatted().clone(),
                fg,
                bg,
                border,
                "readonly",
                decimal_column,
                true,
                position,
            );
        }
        None => {
            ui.table_cell_styled(
                key,
                missing_msg.clone(),
                UiStyleToken::TextSecondary,
                UiStyleToken::SurfaceRaised,
                Some(UiStyleToken::BorderSubtle),
                "missing",
                None,
                true,
                position,
            );
        }
    }
}

fn emit_row_fixes(ui: &mut PanelUi, fix_service: &FixService, reason_code: &str, no_fix_msg: &MessageId) {
    let fixes = fix_service.fixes(reason_code);
    if fixes.is_empty() {
        ui.text("no_fix", no_fix_msg.clone(), UiStyleToken::TextMuted, UiStyleToken::SurfaceRaised);
    } else {
        for (idx, fix) in fixes.iter().enumerate() {
            let key = fix_button_key(idx, &fix.command);
            ui.ax_action(&key, fix.label_key.clone(), fix.command.clone(), "enabled");
        }
    }
}

fn fix_button_key(index: usize, command: &CommandId) -> String {
    let clean: String = command
        .as_str()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.' | ':' | '@') { c } else { '_' })
        .take(64)
        .collect();
    format!("fix_{index}_{clean}")
}

fn build_why_request(row: &ResultRow) -> WhyRequest {
    let mut params = BTreeMap::new();
    params.insert("characteristic".to_string(), CValue::Str(row.characteristic_id.as_str().to_string()));
    params.insert("entity".to_string(), CValue::Str(row.entity_id.as_str().to_string()));
    WhyRequest {
        command: parse_cmd_id_const(EXPLAIN_RESULT_CMD),
        characteristic_id: row.characteristic_id.clone(),
        entity_id: row.entity_id.clone(),
        params: CValue::Obj(params),
    }
}

const fn basis_message_key(basis: EvaluationBasis) -> &'static str {
    match basis {
        EvaluationBasis::Points => MSG_RESULTS_BASIS_POINTS,
        EvaluationBasis::Features => MSG_RESULTS_BASIS_FEATURES,
        EvaluationBasis::ResultsOnly => MSG_RESULTS_BASIS_RESULTS_ONLY,
        EvaluationBasis::DirectReading => MSG_RESULTS_BASIS_DIRECT_READING,
    }
}

const fn uec_message_key(uec: EvidenceClass) -> &'static str {
    match uec {
        EvidenceClass::Uec0 => MSG_RESULTS_UEC0,
        EvidenceClass::Uec1 => MSG_RESULTS_UEC1,
        EvidenceClass::Uec2 => MSG_RESULTS_UEC2,
        EvidenceClass::Uec3 => MSG_RESULTS_UEC3,
    }
}

const fn uec_rank(uec: EvidenceClass) -> u8 {
    match uec {
        EvidenceClass::Uec0 => 0,
        EvidenceClass::Uec1 => 1,
        EvidenceClass::Uec2 => 2,
        EvidenceClass::Uec3 => 3,
    }
}

const fn basis_rank(basis: EvaluationBasis) -> u8 {
    match basis {
        EvaluationBasis::Points => 0,
        EvaluationBasis::Features => 1,
        EvaluationBasis::ResultsOnly => 2,
        EvaluationBasis::DirectReading => 3,
    }
}

fn cmp_row_tiebreak(a: &ResultRow, b: &ResultRow) -> Ordering {
    a.balloon.cmp(&b.balloon).then_with(|| a.characteristic_id.cmp(&b.characteristic_id))
}

fn cmp_opt_numeric(a: Option<&KernelNumericCell>, b: Option<&KernelNumericCell>, dir: SortDirection) -> Ordering {
    // Missing values ALWAYS sort last in both Ascending and Descending order.
    match (a, b) {
        (Some(va), Some(vb)) => {
            let ord = va.cmp_kernel(vb);
            match dir {
                SortDirection::Ascending => ord,
                SortDirection::Descending => ord.reverse(),
            }
        }
        (Some(_), None) => Ordering::Less,
        (None, Some(_)) => Ordering::Greater,
        (None, None) => Ordering::Equal,
    }
}

fn cmp_opt_f64_display(a: Option<f64>, b: Option<f64>, dir: SortDirection) -> Ordering {
    match (a.filter(|v| v.is_finite()), b.filter(|v| v.is_finite())) {
        (Some(va), Some(vb)) => {
            let ord = normalize_zero(va).total_cmp(&normalize_zero(vb));
            match dir {
                SortDirection::Ascending => ord,
                SortDirection::Descending => ord.reverse(),
            }
        }
        (Some(_), None) => Ordering::Less,
        (None, Some(_)) => Ordering::Greater,
        (None, None) => Ordering::Equal,
    }
}

fn cmp_rows_by_column(a: &ResultRow, b: &ResultRow, col: ResultColumn, dir: SortDirection) -> Ordering {
    let primary = match col {
        ResultColumn::Balloon => {
            let ord = a.balloon.cmp(&b.balloon);
            if dir == SortDirection::Descending {
                ord.reverse()
            } else {
                ord
            }
        }
        ResultColumn::Characteristic => {
            let ord = a.name.as_bytes().cmp(b.name.as_bytes());
            if dir == SortDirection::Descending {
                ord.reverse()
            } else {
                ord
            }
        }
        ResultColumn::Nominal => cmp_opt_numeric(a.nominal.as_ref(), b.nominal.as_ref(), dir),
        ResultColumn::Lsl => cmp_opt_numeric(a.lsl.as_ref(), b.lsl.as_ref(), dir),
        ResultColumn::Usl => cmp_opt_numeric(a.usl.as_ref(), b.usl.as_ref(), dir),
        ResultColumn::Actual => cmp_opt_numeric(a.actual.as_ref(), b.actual.as_ref(), dir),
        ResultColumn::Deviation => cmp_opt_numeric(a.deviation.as_ref(), b.deviation.as_ref(), dir),
        ResultColumn::UncertaintyU => {
            let ua = if a.uec == EvidenceClass::Uec0 { None } else { a.expanded_u.as_ref() };
            let ub = if b.uec == EvidenceClass::Uec0 { None } else { b.expanded_u.as_ref() };
            cmp_opt_numeric(ua, ub, dir)
        }
        ResultColumn::Sparkbar => cmp_opt_f64_display(
            SparkbarGeometry::for_row(a).map(|g| g.utilization_ratio),
            SparkbarGeometry::for_row(b).map(|g| g.utilization_ratio),
            dir,
        ),
        ResultColumn::Uec => {
            let ord = uec_rank(a.uec).cmp(&uec_rank(b.uec));
            if dir == SortDirection::Descending {
                ord.reverse()
            } else {
                ord
            }
        }
        ResultColumn::Basis => {
            let ord = basis_rank(a.evaluation_basis).cmp(&basis_rank(b.evaluation_basis));
            if dir == SortDirection::Descending {
                ord.reverse()
            } else {
                ord
            }
        }
        ResultColumn::Status => {
            let ord = a.effective_outcome().sort_rank().cmp(&b.effective_outcome().sort_rank());
            if dir == SortDirection::Descending {
                ord.reverse()
            } else {
                ord
            }
        }
    };
    primary.then_with(|| cmp_row_tiebreak(a, b))
}

fn row_matches_query(row: &ResultRow, needle_lower: &[u8]) -> bool {
    if contains_ascii_ci(row.characteristic_id.as_str().as_bytes(), needle_lower)
        || contains_ascii_ci(row.name.as_bytes(), needle_lower)
    {
        return true;
    }
    if let Some(feat) = &row.feature_name {
        if contains_ascii_ci(feat.as_bytes(), needle_lower) {
            return true;
        }
    }
    if let Some(note) = &row.note {
        if contains_ascii_ci(note.as_bytes(), needle_lower) {
            return true;
        }
    }
    // Check balloon digits without heap allocation.
    let mut buf = [0u8; 16];
    let b_slice = format_u32_stack(row.balloon, &mut buf);
    contains_ascii_ci(b_slice, needle_lower)
}

fn contains_ascii_ci(haystack: &[u8], needle_lower: &[u8]) -> bool {
    let nlen = needle_lower.len();
    if nlen == 0 {
        return true;
    }
    if haystack.len() < nlen {
        return false;
    }
    let first = needle_lower[0];
    let limit = haystack.len() - nlen;
    for i in 0..=limit {
        if haystack[i].to_ascii_lowercase() == first {
            let mut matched = true;
            for j in 1..nlen {
                if haystack[i + j].to_ascii_lowercase() != needle_lower[j] {
                    matched = false;
                    break;
                }
            }
            if matched {
                return true;
            }
        }
    }
    false
}

fn format_u32_stack(mut n: u32, buf: &mut [u8; 16]) -> &[u8] {
    if n == 0 {
        buf[15] = b'0';
        return &buf[15..];
    }
    let mut i = 16usize;
    while n > 0 && i > 0 {
        i -= 1;
        buf[i] = b'0' + (n % 10) as u8;
        n /= 10;
    }
    &buf[i..]
}

fn sanitize_tsv_cell(raw: &str) -> String {
    let clean = sanitize_untrusted_text(raw);
    let mut out = String::with_capacity(clean.len());
    for ch in clean.chars() {
        if matches!(ch, '\t' | '\r' | '\n') {
            out.push(' ');
        } else {
            out.push(ch);
        }
    }
    out
}

fn read_regular_fixture_file(path: &Path, source: &str) -> Result<Vec<u8>, ResultsError> {
    let meta = fs::symlink_metadata(path).map_err(|e| ResultsError::FixtureLoad {
        source: source.to_string(),
        detail: format!("cannot inspect file: {e}"),
    })?;
    if meta.file_type().is_symlink() {
        return Err(ResultsError::FixtureLoad {
            source: source.to_string(),
            detail: "symbolic links are not allowed".to_string(),
        });
    }
    if !meta.is_file() {
        return Err(ResultsError::FixtureLoad {
            source: source.to_string(),
            detail: "path must be a regular file".to_string(),
        });
    }
    let file = File::open(path).map_err(|e| ResultsError::FixtureLoad {
        source: source.to_string(),
        detail: format!("cannot open file: {e}"),
    })?;
    let opened_meta = file.metadata().map_err(|e| ResultsError::FixtureLoad {
        source: source.to_string(),
        detail: format!("cannot inspect opened file: {e}"),
    })?;
    if !opened_meta.is_file() {
        return Err(ResultsError::FixtureLoad {
            source: source.to_string(),
            detail: "opened descriptor must be a regular file".to_string(),
        });
    }
    let mut buf = Vec::new();
    let cap = (MAX_RESULTS_FIXTURE_BYTES as u64).saturating_add(1);
    file.take(cap).read_to_end(&mut buf).map_err(|e| ResultsError::FixtureLoad {
        source: source.to_string(),
        detail: format!("failed reading file: {e}"),
    })?;
    if buf.len() > MAX_RESULTS_FIXTURE_BYTES {
        return Err(ResultsError::FixtureLoad {
            source: source.to_string(),
            detail: format!("file exceeds {} byte limit", MAX_RESULTS_FIXTURE_BYTES),
        });
    }
    Ok(buf)
}

fn parse_fixture_record(val: &CValue) -> Result<ResultRow, String> {
    let CValue::Obj(obj) = val else {
        return Err("record must be a JSON object".to_string());
    };
    let balloon = parse_cvalue_u32(obj.get("balloon"), "balloon")?;
    let char_raw = req_str(obj, "characteristic_id")?;
    let characteristic_id = CharacteristicId::parse(char_raw).map_err(|e| e.to_string())?;
    let entity_raw = req_str(obj, "entity_id")?;
    let entity_id = ResultEntityId::parse(entity_raw).map_err(|e| e.to_string())?;
    let name = req_str(obj, "name")?.to_string();
    let feature_name = opt_str(obj, "feature_name")?.map(str::to_string);
    let note = opt_str(obj, "note")?.map(str::to_string);
    let unit = req_str(obj, "unit")?.to_string();

    let nominal = opt_numeric_cell(obj, "nominal")?;
    let lsl = opt_numeric_cell(obj, "lsl")?;
    let usl = opt_numeric_cell(obj, "usl")?;
    let actual = opt_numeric_cell(obj, "actual")?;
    let deviation = opt_numeric_cell(obj, "deviation")?;
    let expanded_u = opt_numeric_cell(obj, "expanded_u")?;

    let uec_raw = req_str(obj, "uec")?;
    let uec = EvidenceClass::from_wire(uec_raw).ok_or_else(|| format!("unknown uec {uec_raw:?}"))?;
    let basis_raw = req_str(obj, "evaluation_basis")?;
    let evaluation_basis =
        EvaluationBasis::parse(basis_raw).ok_or_else(|| format!("unknown evaluation_basis {basis_raw:?}"))?;
    let outcome_raw = req_str(obj, "outcome")?;
    let outcome = ResultOutcome::parse(outcome_raw).ok_or_else(|| format!("unknown outcome {outcome_raw:?}"))?;

    let stale = opt_bool(obj, "stale")?.unwrap_or(false);
    let stale_since_digest = match opt_str(obj, "stale_since_digest")? {
        Some(raw) => Some(Digest::parse(raw).map_err(|e| format!("invalid stale_since_digest: {e}"))?),
        None => None,
    };
    let reason_code = match opt_str(obj, "reason_code")? {
        Some(raw) => Some(ReasonCode::parse(raw).map_err(|e| format!("invalid reason_code {raw:?}: {e}"))?),
        None => None,
    };
    let claimed = opt_bool(obj, "claimed")?.unwrap_or(false);
    let provisional = opt_bool(obj, "provisional")?.unwrap_or(false);
    let declared_input = opt_bool(obj, "declared_input")?.unwrap_or(false);
    let uncharacterized_input = opt_bool(obj, "uncharacterized_input")?.unwrap_or(false);
    let provenance = match obj.get("provenance") {
        None | Some(CValue::Null) => None,
        Some(pv) => Some(parse_provenance(pv)?),
    };

    ResultRow::new(ResultRowSpec {
        balloon,
        characteristic_id,
        entity_id,
        name,
        feature_name,
        note,
        unit,
        nominal,
        lsl,
        usl,
        actual,
        deviation,
        expanded_u,
        uec,
        evaluation_basis,
        outcome,
        stale,
        stale_since_digest,
        reason_code,
        claimed,
        provisional,
        declared_input,
        uncharacterized_input,
        provenance,
    })
    .map_err(|e| e.to_string())
}

fn parse_provenance(val: &CValue) -> Result<ResultProvenance, String> {
    let CValue::Obj(obj) = val else {
        return Err("provenance must be a JSON object".to_string());
    };
    let algorithm_id = sanitize_untrusted_text(req_str(obj, "algorithm_id")?);
    let algorithm_version = sanitize_untrusted_text(req_str(obj, "algorithm_version")?);
    let kernel_version = sanitize_untrusted_text(req_str(obj, "kernel_version")?);
    let decision_rule_id = opt_str(obj, "decision_rule_id")?.map(sanitize_untrusted_text);
    let journal_entry_hash = match opt_str(obj, "journal_entry_hash")? {
        Some(s) => Some(Digest::parse(s).map_err(|e| format!("invalid journal_entry_hash: {e}"))?),
        None => None,
    };

    let mut input_digests = Vec::new();
    match obj.get("input_digests") {
        Some(CValue::Arr(arr)) => {
            if arr.len() > MAX_INPUT_DIGESTS {
                return Err(format!("input_digests length {} exceeds {MAX_INPUT_DIGESTS}", arr.len()));
            }
            for item in arr {
                let CValue::Str(s) = item else {
                    return Err("input_digests elements must be strings".to_string());
                };
                input_digests.push(Digest::parse(s).map_err(|e| format!("invalid input digest: {e}"))?);
            }
        }
        None | Some(CValue::Null) => {}
        _ => return Err("input_digests must be an array".to_string()),
    }

    let spec_context = match obj.get("spec_context") {
        None | Some(CValue::Null) => None,
        Some(CValue::Obj(sc)) => {
            let dialect = req_str(sc, "dialect")?;
            let standard = req_str(sc, "standard")?;
            let edition = req_str(sc, "edition")?;
            let clause = req_str(sc, "clause")?;
            Some(SpecContextRef::new(dialect, standard, edition, clause).map_err(|e| e.to_string())?)
        }
        _ => return Err("spec_context must be an object or null".to_string()),
    };

    Ok(ResultProvenance {
        algorithm_id,
        algorithm_version,
        kernel_version,
        input_digests,
        decision_rule_id,
        spec_context,
        journal_entry_hash,
    })
}

fn req_str<'a>(obj: &'a BTreeMap<String, CValue>, key: &str) -> Result<&'a str, String> {
    match obj.get(key) {
        Some(CValue::Str(s)) => Ok(s.as_str()),
        _ => Err(format!("missing string field {key:?}")),
    }
}

fn opt_str<'a>(obj: &'a BTreeMap<String, CValue>, key: &str) -> Result<Option<&'a str>, String> {
    match obj.get(key) {
        None | Some(CValue::Null) => Ok(None),
        Some(CValue::Str(s)) => Ok(Some(s.as_str())),
        _ => Err(format!("field {key:?} must be string or null")),
    }
}

fn opt_bool(obj: &BTreeMap<String, CValue>, key: &str) -> Result<Option<bool>, String> {
    match obj.get(key) {
        None | Some(CValue::Null) => Ok(None),
        Some(CValue::Bool(b)) => Ok(Some(*b)),
        _ => Err(format!("field {key:?} must be boolean or null")),
    }
}

fn opt_numeric_cell(obj: &BTreeMap<String, CValue>, key: &str) -> Result<Option<KernelNumericCell>, String> {
    match obj.get(key) {
        None | Some(CValue::Null) => Ok(None),
        Some(CValue::Obj(cell_obj)) => {
            let formatted = req_str(cell_obj, "formatted")?;
            let value = parse_cvalue_f64(cell_obj.get("value"), key)?;
            let cell = KernelNumericCell::from_kernel_str(value, formatted).map_err(|e| format!("{key}: {e}"))?;
            Ok(Some(cell))
        }
        _ => Err(format!("field {key:?} must be {{value, formatted}} object or null")),
    }
}

fn parse_cvalue_f64(val: Option<&CValue>, field: &str) -> Result<f64, String> {
    let f = match val {
        Some(CValue::Num(n)) => *n,
        Some(CValue::I64(i)) => *i as f64,
        Some(CValue::U64(u)) => *u as f64,
        _ => return Err(format!("field {field:?} missing numeric `value`")),
    };
    if !f.is_finite() {
        return Err(format!("field {field:?} numeric `value` must be finite"));
    }
    Ok(f)
}

fn parse_cvalue_u32(val: Option<&CValue>, field: &str) -> Result<u32, String> {
    match val {
        Some(CValue::U64(u)) => u32::try_from(*u).map_err(|_| format!("{field} out of u32 range")),
        Some(CValue::I64(i)) => u32::try_from(*i).map_err(|_| format!("{field} out of u32 range")),
        Some(CValue::Num(n)) if n.is_finite() && n.fract() == 0.0 && *n >= 0.0 && *n <= f64::from(u32::MAX) => {
            Ok(*n as u32)
        }
        _ => Err(format!("missing non-negative integer field {field:?}")),
    }
}

fn cvalue_is_version_1(val: Option<&CValue>) -> bool {
    match val {
        Some(CValue::U64(1)) | Some(CValue::I64(1)) => true,
        Some(CValue::Num(n)) => *n == 1.0,
        _ => false,
    }
}

fn truncate_utf8_bytes(s: &str, max_bytes: usize) -> &str {
    if s.len() <= max_bytes {
        return s;
    }
    let mut idx = max_bytes;
    while idx > 0 && !s.is_char_boundary(idx) {
        idx -= 1;
    }
    &s[..idx]
}

const fn hex_nibble(v: u8) -> char {
    match v & 0x0f {
        0..=9 => (b'0' + (v & 0x0f)) as char,
        n => (b'a' + (n - 10)) as char,
    }
}

fn parse_msg_id_const(raw: &str) -> MessageId {
    if let Ok(id) = MessageId::parse(raw) {
        return id;
    }
    loop {
        if let Ok(id) = MessageId::parse(MSG_RESULTS_TITLE) {
            return id;
        }
    }
}

fn parse_reason_code_const(raw: &str) -> ReasonCode {
    if let Ok(rc) = ReasonCode::parse(raw) {
        return rc;
    }
    normalize_domain_reason_code("decide", raw, "decide.not_decidable")
}

fn parse_cmd_id_const(raw: &str) -> CommandId {
    if let Ok(id) = CommandId::parse(raw) {
        return id;
    }
    loop {
        if let Ok(id) = CommandId::parse(VIEW_FLY_TO_CMD) {
            return id;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_static_msg_id_and_cmd_constants_parse_cleanly() {
        for key in [
            MSG_RESULTS_TITLE,
            MSG_RESULTS_TABLE,
            MSG_RESULTS_SUMMARY,
            MSG_RESULTS_EMPTY,
            MSG_RESULTS_FILTER_GROUP,
            MSG_RESULTS_FILTER_ALL,
            MSG_RESULTS_FILTER_CONFORMS,
            MSG_RESULTS_FILTER_NONCONFORMS,
            MSG_RESULTS_FILTER_INDETERMINATE,
            MSG_RESULTS_FILTER_NOT_DECIDABLE,
            MSG_RESULTS_FILTER_STALE,
            MSG_RESULTS_FILTER_NOT_EVALUATED,
            MSG_RESULTS_ACTION_CLEAR,
            MSG_RESULTS_ACTION_COPY_TSV,
            MSG_RESULTS_ACTION_FLY_TO,
            MSG_RESULTS_ACTION_WHY,
            MSG_RESULTS_BADGE_CLAIMED,
            MSG_RESULTS_BADGE_DECLARED,
            MSG_RESULTS_BADGE_PROVISIONAL,
            MSG_RESULTS_BADGE_UNCHAR,
            MSG_RESULTS_BASIS_POINTS,
            MSG_RESULTS_BASIS_FEATURES,
            MSG_RESULTS_BASIS_RESULTS_ONLY,
            MSG_RESULTS_BASIS_DIRECT_READING,
            MSG_RESULTS_COL_BALLOON,
            MSG_RESULTS_COL_CHARACTERISTIC,
            MSG_RESULTS_COL_NOMINAL,
            MSG_RESULTS_COL_LSL,
            MSG_RESULTS_COL_USL,
            MSG_RESULTS_COL_ACTUAL,
            MSG_RESULTS_COL_DEVIATION,
            MSG_RESULTS_COL_U_EXPANDED,
            MSG_RESULTS_COL_SPARKBAR,
            MSG_RESULTS_COL_UEC,
            MSG_RESULTS_COL_BASIS,
            MSG_RESULTS_COL_STATUS,
            MSG_RESULTS_OUTCOME_CONFORMS,
            MSG_RESULTS_OUTCOME_NONCONFORMS,
            MSG_RESULTS_OUTCOME_INDETERMINATE,
            MSG_RESULTS_OUTCOME_NOT_DECIDABLE,
            MSG_RESULTS_OUTCOME_STALE,
            MSG_RESULTS_OUTCOME_NOT_EVALUATED,
            MSG_RESULTS_ROW_SUMMARY,
            MSG_RESULTS_SPARKBAR_UNAVAILABLE,
            MSG_RESULTS_UEC_NOT_EVALUATED,
            MSG_RESULTS_UEC0,
            MSG_RESULTS_UEC1,
            MSG_RESULTS_UEC2,
            MSG_RESULTS_UEC3,
            MSG_RESULTS_VALUE_MISSING,
            MSG_CATALOGUE_LOAD_ERROR,
            MSG_NO_FIX_AVAILABLE,
        ] {
            assert!(MessageId::parse(key).is_ok(), "invalid static MessageId {key:?}");
        }
        assert!(CommandId::parse(VIEW_FLY_TO_CMD).is_ok());
        assert!(CommandId::parse(EXPLAIN_RESULT_CMD).is_ok());
    }

    #[test]
    fn gdt_and_kdec_reason_code_normalization_covers_all_six_catalogue_reasons() {
        assert_eq!(reason_code_for_result_not_decidable("rule_missing").as_str(), "decide.rule_missing");
        assert_eq!(reason_code_for_result_not_decidable("u_missing").as_str(), "unc.u_missing");
        assert_eq!(reason_code_for_result_not_decidable("instrument_missing").as_str(), "unc.instrument_missing");
        assert_eq!(reason_code_for_result_not_decidable("model_missing").as_str(), "unc.model_missing");
        assert_eq!(reason_code_for_result_not_decidable("no_rule_bound").as_str(), "gdt.no_rule_bound");
        assert_eq!(reason_code_for_result_not_decidable("unc_no_decision").as_str(), "gdt.unc_no_decision");
        assert_eq!(reason_code_for_result_not_decidable("pdf_unavailable").as_str(), "decide.pdf_unavailable");
        assert_eq!(reason_code_for_result_not_decidable("label_only").as_str(), "decide.label_only");
    }

    #[test]
    fn sparkbar_ac6_guard_band_straddles_usl_with_pure_ascii_markers() -> Result<(), Box<dyn std::error::Error>> {
        let geom = SparkbarGeometry::compute(Some(0.0), Some(-0.050), Some(0.050), 0.042, Some(0.012))
            .ok_or("valid AC-6 sparkbar")?;
        assert!(geom.straddles_usl);
        assert!(!geom.straddles_lsl);
        assert!(!geom.overflow_high);
        assert!(!geom.overflow_low);
        let bar = geom.render_non_color_bar();
        assert!(bar.is_ascii(), "bar must use native 8x8 ASCII glyphs: {bar:?}");
        assert_eq!(bar.len(), SPARKBAR_SLOTS + 2);
        let bytes = bar.as_bytes();
        let lsl_idx = bytes.iter().position(|&b| b == b'|').ok_or("lsl tick")?;
        let usl_idx = bytes.iter().rposition(|&b| b == b'|').ok_or("usl tick")?;
        let actual_idx = bytes.iter().position(|&b| b == b'*').ok_or("actual marker")?;
        let lo_idx = bytes.iter().position(|&b| b == b'(').ok_or("lower whisker")?;
        let hi_idx = bytes.iter().position(|&b| b == b')').ok_or("upper whisker")?;
        assert!(lsl_idx < lo_idx && lo_idx < actual_idx && actual_idx < usl_idx && usl_idx < hi_idx, "bar={bar}");

        // Invalid ranges & non-finite inputs fail closed to None.
        assert!(SparkbarGeometry::compute(Some(0.0), Some(1.0), Some(1.0), 1.0, None).is_none());
        assert!(SparkbarGeometry::compute(Some(0.0), Some(2.0), Some(1.0), 1.5, None).is_none());
        assert!(SparkbarGeometry::compute(Some(0.0), Some(-1.0), Some(1.0), f64::NAN, None).is_none());
        assert!(SparkbarGeometry::compute(Some(0.0), Some(-1.0), Some(1.0), 0.0, Some(0.0)).is_none());
        Ok(())
    }

    #[test]
    fn kernel_numeric_cell_sorts_by_decimal_and_f64_without_parsing_display_string(
    ) -> Result<(), Box<dyn std::error::Error>> {
        let d1 = Decimal::parse("0.0101").map_err(|e| format!("{e:?}"))?;
        let d2 = Decimal::parse("0.0104").map_err(|e| format!("{e:?}"))?;
        let kv = KernelFormattedValue::from_kernel_string("0.01")?;
        let c1 = KernelNumericCell::from_decimal(d1, kv.clone())?;
        let c2 = KernelNumericCell::from_decimal(d2, kv)?;
        assert_eq!(c1.as_str(), "0.01");
        assert_eq!(c2.as_str(), "0.01");
        assert_eq!(c1.cmp_kernel(&c2), Ordering::Less);

        // -0.0 and +0.0 normalize identically.
        let z_neg = KernelNumericCell::from_kernel_str(-0.0, "0.0000")?;
        let z_pos = KernelNumericCell::from_kernel_str(0.0, "0.0000")?;
        assert_eq!(z_neg.kernel_value().to_bits(), z_pos.kernel_value().to_bits());
        assert_eq!(z_neg.cmp_kernel(&z_pos), Ordering::Equal);
        Ok(())
    }

    #[test]
    fn sync_scene_statuses_enforces_precedence_and_merges_stale_evidence() -> Result<(), Box<dyn std::error::Error>> {
        let entity = ResultEntityId::parse("10000000-0000-4000-8000-0000000000aa")?;
        let row = ResultRow::new(ResultRowSpec {
            balloon: 1,
            characteristic_id: CharacteristicId::parse("char.multi_node")?,
            entity_id: entity.clone(),
            name: "Multi-Node Bore".to_string(),
            feature_name: None,
            note: None,
            unit: "mm".to_string(),
            nominal: Some(KernelNumericCell::from_kernel_str(10.0, "10.0000")?),
            lsl: Some(KernelNumericCell::from_kernel_str(9.95, "9.9500")?),
            usl: Some(KernelNumericCell::from_kernel_str(10.05, "10.0500")?),
            actual: Some(KernelNumericCell::from_kernel_str(10.01, "10.0100")?),
            deviation: Some(KernelNumericCell::from_kernel_str(0.01, "0.0100")?),
            expanded_u: Some(KernelNumericCell::from_kernel_str(0.004, "0.0040")?),
            uec: EvidenceClass::Uec2,
            evaluation_basis: EvaluationBasis::Points,
            outcome: ResultOutcome::Conforms,
            stale: false,
            stale_since_digest: None,
            reason_code: None,
            claimed: false,
            provisional: false,
            declared_input: false,
            uncharacterized_input: false,
            provenance: None,
        })?;

        let d1 = Digest::from_bytes([0x11; 32]);
        let d2 = Digest::from_bytes([0x22; 32]);
        let st_kernel = DisplayStatus::parse("kernel:CONFORMS:---")?;
        let st_error = DisplayStatus::parse("error:kernel.fail")?;
        let st_not_eval = DisplayStatus::parse("not_evaluated")?;
        let st_stale_claimed = DisplayStatus::parse(&format!("stale:c--:{d1}"))?;
        let st_stale_decl_unchar = DisplayStatus::parse(&format!("stale:-du:{d2}"))?;
        let key = entity.as_str().to_string();

        // 1. Multi-node Stale OR-merges evidence flags & retains first non-None since_digest,
        //    and overrides Kernel regardless of node order (Kernel before Stale).
        let mut panel = ResultsPanel::with_shipped_fixes();
        panel.push_row(row)?;
        panel.sync_scene_statuses(
            std::iter::empty(),
            [
                (key.clone(), &st_kernel),
                (key.clone(), &st_stale_claimed),
                (key.clone(), &st_stale_decl_unchar),
                (key.clone(), &st_kernel),
            ],
        );
        let r = panel.row_by_id("char.multi_node").ok_or("missing row")?;
        assert!(r.is_stale());
        assert_eq!(r.effective_outcome(), ResultOutcome::Stale);
        assert_eq!(r.stale_since_digest(), Some(d1));
        assert!(r.is_claimed());
        assert!(r.rests_on_declared_input());
        assert!(r.rests_on_uncharacterized_input());
        assert!(r.sparkbar().is_none());

        // 2. Kernel + Error (in both orders) must NOT clear scene-managed staleness!
        panel.sync_scene_statuses(std::iter::empty(), [(key.clone(), &st_kernel), (key.clone(), &st_error)]);
        assert!(panel.row_by_id("char.multi_node").ok_or("row")?.is_stale());
        panel.sync_scene_statuses(std::iter::empty(), [(key.clone(), &st_error), (key.clone(), &st_kernel)]);
        assert!(panel.row_by_id("char.multi_node").ok_or("row")?.is_stale());

        // 3. Kernel + NotEvaluated (in both orders) must NOT clear scene-managed staleness!
        panel.sync_scene_statuses(std::iter::empty(), [(key.clone(), &st_kernel), (key.clone(), &st_not_eval)]);
        assert!(panel.row_by_id("char.multi_node").ok_or("row")?.is_stale());
        panel.sync_scene_statuses(std::iter::empty(), [(key.clone(), &st_not_eval), (key.clone(), &st_kernel)]);
        assert!(panel.row_by_id("char.multi_node").ok_or("row")?.is_stale());

        // 4. Pure Kernel across all nodes clears scene-managed staleness while keeping merged evidence!
        panel.sync_scene_statuses(std::iter::empty(), [(key.clone(), &st_kernel)]);
        let fresh = panel.row_by_id("char.multi_node").ok_or("row")?;
        assert!(!fresh.is_stale());
        assert_eq!(fresh.effective_outcome(), ResultOutcome::Conforms);
        assert!(fresh.is_claimed());
        assert!(fresh.rests_on_declared_input());
        assert!(fresh.rests_on_uncharacterized_input());
        assert!(fresh.sparkbar().is_some());
        Ok(())
    }
}
