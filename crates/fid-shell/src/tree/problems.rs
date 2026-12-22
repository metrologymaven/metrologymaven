//! Problems panel (`viz.problems`) with catalogued fix actions and reusable [`FixService`]
//! (spec node `VIZ.SHELL.TREE.PROBLEMS`, `REQ-001`..`REQ-004`, `AC-1`..`AC-3`).
//!
//! # Architecture & Contracts
//!
//! - **Single source of truth for `fix-catalogue@1` (`FLOW.DEADEND.CATALOG`):** links
//!   `fid-fixes` (`services` layer < `viewer`, zero `[core]` deps) directly for schema,
//!   duplicate-code, closed 5-placeholder, and RFC 8785 digest validation, while wrapping file
//!   reads with symlink- and non-regular-file refusal plus a bounded `MAX_BYTES + 1` read.
//! - **Reusable [`FixService`]:** exposes `fixes(reason_code) -> &[FixAction]` (exact catalogue
//!   order, fail-soft `&[]` when degraded or uncatalogued), single-pass placeholder resolution
//!   over `${entity_id}`, `${characteristic_id}`, `${project_id}`, `${dialect}`, `${reason_detail}`
//!   (never recursively expanding substituted values), `requires_human` marking, `ShellBus`-only
//!   execution (`CONSTITUTION C3`), and [`CommandForm`] pre-filling (`VIZ.SHELL.PALETTE.FORMS`).
//! - **Total deterministic ordering (`D0`, `REQ-004`, `AC-3`):** problems are stored in a
//!   `BTreeMap` keyed by `(severity, entity, reason_code, message, source, stable_key)` where
//!   `ProblemSeverity` orders `Error < Warning < Stale < Info` and `Option<ProblemEntityId>`
//!   orders `None < Some(id)` (global/project diagnostics first, then ascending UTF-8 / UUID
//!   entity order). Order is 100% independent of insertion order.
//! - **Accessibility & 1-activation reachability (`REQ-001`, `REQ-002`, `FLOW.DEADEND.WHY`):**
//!   catalogued problems render inside `PanelUi::ax_catalogued_state` (`AxRole::CataloguedState`,
//!   `reason_code`, `entity_id`, `message_id`) with direct child `ax_action` fix buttons
//!   (`command` attribute set, 1 activation away) or localized `"No fix available"` when degraded
//!   or uncatalogued. Non-catalogued problems render inside `with_scope` + `ax_group` so every
//!   widget ID is content-derived and collision-free (`0` `DuplicateWidgetId`s).
//! - **Virtualisation (`10^4` problems `< 5 ms/frame`):** rendering walks only
//!   `[scroll_offset .. scroll_offset + cap]` (`cap <= MAX_VISIBLE_PROBLEMS_CAP`), keeping
//!   per-frame `PanelUi` and `AxTree` work `O(visible_rows)`.
//! - **Localization & C6 (`REQ-003`):** every chrome string and problem message resolves from a
//!   catalog [`MessageId`] + [`Args`] through [`UiText`]; all untrusted content strings pass
//!   through `Args::with_text` / `sanitize_untrusted_text`.

use crate::a11y::{AxDiagnostic, LiveRegion, ReasonCode, MAX_KEY_SEGMENT_BYTES};
use crate::bus::ShellBus;
use crate::error::{DockError, ProblemsError};
use crate::palette::{
    normalize_precondition_message_id, CommandForm, EntityRef, EntityType, FieldKind, FieldValue, PaletteCommandDef,
    PaletteIndex, PreconditionError, PreconditionEvaluator, PreconditionFailure, ReasonMessage,
};
use crate::panel::{sanitize_untrusted_text, DockArea, MessageId, PanelDecl, PanelId, PanelUi, UiStyleToken};
use crate::theme::{Args, L10nDiagnostic, MsgArg, ThemeDiagnostic, UiNumber, UiText};
use fid_bus_api::PrincipalKind;
use fid_canon::{digest_bytes, CValue};
use fid_fixes::MAX_BYTES as MAX_FIX_CATALOGUE_BYTES;
pub use fid_fixes::{ArgTemplate, FixCatalogue, FixError, StateKind};
use fid_render::scene::idtab::EntityId as SceneEntityId;
use fid_render::scene::proj::{Diagnostic as SceneDiagnostic, DisplayStatus, SceneGraph, StatusCode};
use fid_surface::{Envelope, ErrorCode, McpProjection, Outcome, Projection};
use fid_types::text::is_forbidden_char;
use fid_types::{CommandId, Digest, SideEffect};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::fs::{self, File};
use std::io::Read;
use std::path::Path;
use std::sync::{Arc, Mutex, PoisonError};

/// Canonical panel identifier for the problems panel (`VIZ.SHELL.TREE.PROBLEMS`).
pub const PROBLEMS_PANEL_ID: &str = "viz.problems";
/// Maximum number of problems retained in a [`ProblemsPanel`].
pub const MAX_PROBLEMS: usize = 100_000;
/// Maximum UTF-8 byte length of a [`ProblemEntityId`].
pub const MAX_PROBLEM_ENTITY_ID_BYTES: usize = 256;
/// Default number of problem rows rendered per frame (virtualised viewport window).
pub const DEFAULT_MAX_VISIBLE_PROBLEMS: usize = 24;
/// Hard ceiling on visible problem rows rendered in one frame.
pub const MAX_VISIBLE_PROBLEMS_CAP: usize = 200;
/// Maximum diagnostics retained in [`ProblemsPanel::diagnostics`].
pub const MAX_PROBLEM_DIAGNOSTICS: usize = 4_096;
/// Maximum fix actions accepted per reason code from a catalogue entry.
pub const MAX_FIX_ACTIONS_PER_REASON: usize = 64;

const MSG_PROBLEMS_TITLE: &str = "panel.viz.problems.title";
const MSG_PROBLEMS_LIST: &str = "panel.viz.problems.list";
const MSG_PROBLEMS_EMPTY: &str = "panel.viz.problems.empty";
const MSG_PROBLEMS_SUMMARY: &str = "problems.status.summary";
const MSG_PROBLEMS_CATALOGUE_LOAD_ERROR: &str = "problems.catalogue.load_error";
const MSG_PROBLEMS_NO_FIX: &str = "problems.fix.none_available";
const MSG_PROBLEMS_FIX_RUN_FALLBACK: &str = "problems.fix.run_command";
const MSG_PROBLEMS_BUS_ERROR: &str = "problems.msg.bus_error";
const MSG_PROBLEMS_CATALOGUED_STATE: &str = "problems.msg.catalogued_state";
const MSG_PROBLEMS_DIAGNOSTIC: &str = "problems.msg.diagnostic";
const MSG_PROBLEMS_KERNEL_ERROR: &str = "problems.msg.kernel_error";
const MSG_PROBLEMS_STALE_ENTITY: &str = "problems.msg.stale_entity";
const MSG_PROBLEMS_STALE_SUMMARY: &str = "problems.msg.stale_summary";
const MSG_PROBLEMS_ROW_ENTITY: &str = "problems.row.entity";
const MSG_PROBLEMS_SEV_ERROR: &str = "problems.severity.error";
const MSG_PROBLEMS_SEV_WARNING: &str = "problems.severity.warning";
const MSG_PROBLEMS_SEV_STALE: &str = "problems.severity.stale";
const MSG_PROBLEMS_SEV_INFO: &str = "problems.severity.info";
const MSG_PALETTE_PRECOND_ERR: &str = "palette.error.precondition";

const MAX_DIAGNOSTIC_DETAIL_BYTES: usize = 1_024;
const MAX_STABLE_KEY_PREFIX_BYTES: usize = 32;

// ------------------------------------------------------------------ Core Data Model

/// Severity tier determining problem sort priority (`REQ-VIZ.SHELL.TREE.PROBLEMS-004`, `AC-3`).
///
/// Ordered most urgent first: `Error < Warning < Stale < Info`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ProblemSeverity {
    /// Failed bus command, kernel error, projector failure, or fix-catalogue load failure.
    Error = 0,
    /// Actionable warning, `NOT_DECIDABLE`, `UEC-0`, `blocked`, `unresolved`, or lint state.
    Warning = 1,
    /// Stale entity or aggregate stale count awaiting recomputation (`VIZ.RENDER.SCENE.STALE`).
    Stale = 2,
    /// Informational diagnostic.
    Info = 3,
}

impl ProblemSeverity {
    /// Stable lowercase wire label.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Error => "error",
            Self::Warning => "warning",
            Self::Stale => "stale",
            Self::Info => "info",
        }
    }

    /// Non-color ASCII status glyph (`P-NOCOLOR`).
    pub const fn glyph(self) -> &'static str {
        match self {
            Self::Error => "[X]",
            Self::Warning => "[!]",
            Self::Stale => "[~]",
            Self::Info => "[i]",
        }
    }

    /// Semantic foreground token paired with `UiStyleToken::SurfaceRaised` (verified `>= 7.57:1`
    /// across `light`, `dark`, `hc`, and `floor`).
    pub const fn style_token(self) -> UiStyleToken {
        match self {
            Self::Error => UiStyleToken::StatusNonconforms,
            Self::Warning => UiStyleToken::StatusIndeterminate,
            Self::Stale => UiStyleToken::StatusStale,
            Self::Info => UiStyleToken::TextSecondary,
        }
    }

    /// Catalog message key for this severity tier.
    pub const fn message_key(self) -> &'static str {
        match self {
            Self::Error => MSG_PROBLEMS_SEV_ERROR,
            Self::Warning => MSG_PROBLEMS_SEV_WARNING,
            Self::Stale => MSG_PROBLEMS_SEV_STALE,
            Self::Info => MSG_PROBLEMS_SEV_INFO,
        }
    }

    /// Default severity for a [`StateKind`] from `fix-catalogue@1`.
    pub const fn from_state_kind(kind: StateKind) -> Self {
        match kind {
            StateKind::NotDecidable
            | StateKind::Unresolved
            | StateKind::Lint
            | StateKind::Uec0
            | StateKind::Blocked => Self::Warning,
        }
    }
}

impl fmt::Display for ProblemSeverity {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Origin category of a [`Problem`] entry (`VIZ.SHELL.TREE.PROBLEMS` §Scope).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ProblemSource {
    /// Failed or non-success command reply envelope from `ShellBus`.
    BusError = 0,
    /// Domain-emitted catalogued state (`NOT_DECIDABLE`, `UEC-0`, `blocked`, `unresolved`, `lint`).
    CataloguedState = 1,
    /// Stale entity or stale count reported by `VIZ.RENDER.SCENE.STALE`.
    Stale = 2,
    /// Fix-catalogue load failure or scene/l10n/a11y/theme diagnostic.
    Diagnostic = 3,
}

impl ProblemSource {
    /// Stable lowercase source name.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::BusError => "bus_error",
            Self::CataloguedState => "catalogued_state",
            Self::Stale => "stale",
            Self::Diagnostic => "diagnostic",
        }
    }
}

impl fmt::Display for ProblemSource {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Validated, C6-safe entity identifier attached to a [`Problem`].
///
/// Accepts both canonical UUID strings from `fid-render` ([`From<SceneEntityId>`]) and bounded
/// string entity/characteristic identifiers (`1..=256` UTF-8 bytes, non-empty, zero C6-forbidden
/// code points per [`fid_types::text::is_forbidden_char`]).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ProblemEntityId(String);

impl ProblemEntityId {
    /// Validates and constructs a [`ProblemEntityId`].
    pub fn parse(raw: &str) -> Result<Self, ProblemsError> {
        if raw.is_empty() || raw.trim().is_empty() {
            return Err(ProblemsError::InvalidEntityId("entity ID must not be empty or whitespace".to_string()));
        }
        if raw.len() > MAX_PROBLEM_ENTITY_ID_BYTES {
            return Err(ProblemsError::InvalidEntityId(format!(
                "entity ID {} bytes exceeds {MAX_PROBLEM_ENTITY_ID_BYTES} byte limit",
                raw.len()
            )));
        }
        if let Some(bad) = raw.chars().find(|&c| is_forbidden_char(c)) {
            return Err(ProblemsError::InvalidEntityId(format!(
                "entity ID contains C6-forbidden code point U+{:04X}",
                u32::from(bad)
            )));
        }
        Ok(Self(raw.to_string()))
    }

    /// Sanitizes an untrusted raw entity ID under C6 and truncates safely to
    /// [`MAX_PROBLEM_ENTITY_ID_BYTES`], returning `None` if empty/whitespace-only.
    pub fn from_untrusted(raw: &str) -> Option<Self> {
        let clean = sanitize_untrusted_text(raw);
        let trimmed = clean.trim();
        if trimmed.is_empty() {
            return None;
        }
        let bounded = truncate_utf8_bytes(trimmed, MAX_PROBLEM_ENTITY_ID_BYTES);
        if bounded.trim().is_empty() {
            return None;
        }
        Some(Self(bounded.to_string()))
    }

    /// Borrowed string representation.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl From<SceneEntityId> for ProblemEntityId {
    fn from(value: SceneEntityId) -> Self {
        // Canonical lowercase hyphenated UUID (36 ASCII bytes, zero forbidden chars, order-preserving).
        Self(value.to_string())
    }
}

impl AsRef<str> for ProblemEntityId {
    fn as_ref(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for ProblemEntityId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// Structured diagnostic recorded by [`FixService`] or [`ProblemsPanel`] (`REQ-002`, `AC-2`).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct ProblemDiagnostic {
    /// Stable diagnostic code (e.g. `"FIX-IO"`, `"FIX-SIZE"`, `"FIX-SCHEMA"`, `"FIX-DUP"`,
    /// `"FIX-PLACEHOLDER"`, `"NoProjector"`, `"ProjectorFailed"`, `"locale.missing_message"`).
    pub code: String,
    /// C6-sanitized subsystem or file-path source descriptor.
    pub source: String,
    /// C6-sanitized diagnostic detail string.
    pub detail: String,
}

impl ProblemDiagnostic {
    /// Constructs a sanitized [`ProblemDiagnostic`].
    pub fn new(code: impl AsRef<str>, source: impl AsRef<str>, detail: impl AsRef<str>) -> Self {
        let clean_code = truncate_utf8_bytes(&sanitize_untrusted_text(code.as_ref()), 128).to_string();
        let clean_source = truncate_utf8_bytes(&sanitize_untrusted_text(source.as_ref()), 256).to_string();
        let clean_detail =
            truncate_utf8_bytes(&sanitize_untrusted_text(detail.as_ref()), MAX_DIAGNOSTIC_DETAIL_BYTES).to_string();
        Self { code: clean_code, source: clean_source, detail: clean_detail }
    }

    /// Canonical RFC 8785 JSON representation for structured diagnostic inspection.
    pub fn to_cvalue(&self) -> CValue {
        let mut m = BTreeMap::new();
        m.insert("code".to_string(), CValue::Str(self.code.clone()));
        m.insert("detail".to_string(), CValue::Str(self.detail.clone()));
        m.insert("source".to_string(), CValue::Str(self.source.clone()));
        CValue::Obj(m)
    }
}

impl fmt::Display for ProblemDiagnostic {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} [{}]: {}", self.code, self.source, self.detail)
    }
}

// ------------------------------------------------------------------ ReasonCode Normalization

/// Normalizes a domain prefix and raw code string into a guaranteed-valid 2-segment [`ReasonCode`]
/// (`^[a-z][a-z0-9_]*\.[a-z][a-z0-9_]*$`), using `fallback` if normalization yields an invalid token.
pub fn normalize_domain_reason_code(domain: &str, raw_code: &str, fallback: &str) -> ReasonCode {
    if let Ok(exact) = ReasonCode::parse(raw_code) {
        return exact;
    }
    let dom = sanitize_ident_segment(domain, 32);
    let code = sanitize_ident_segment(raw_code, 88);
    if !dom.is_empty() && !code.is_empty() {
        let candidate = format!("{dom}.{code}");
        if let Ok(rc) = ReasonCode::parse(&candidate) {
            return rc;
        }
    }
    parse_reason_code_const(fallback)
}

/// Maps a single-segment `fid_kdec::NotDecidableReason` wire code (`"rule_missing"`, `"u_missing"`,
/// `"pdf_unavailable"`, `"label_only"`) or an already-qualified code into a valid [`ReasonCode`].
pub fn reason_code_for_not_decidable(wire: &str) -> ReasonCode {
    match wire {
        "rule_missing" => parse_reason_code_const("decide.rule_missing"),
        "u_missing" => parse_reason_code_const("unc.u_missing"),
        "pdf_unavailable" => parse_reason_code_const("decide.pdf_unavailable"),
        "label_only" => parse_reason_code_const("decide.label_only"),
        other => normalize_domain_reason_code("decide", other, "decide.not_decidable"),
    }
}

/// Maps a bus [`Envelope`] [`ErrorCode`] and optional `error.details` into a valid 2-segment
/// [`ReasonCode`]. Preserves any valid catalogued `details.reason_code` so catalogued bus
/// failures automatically surface their catalogued fixes.
pub fn reason_code_for_bus_error(code: &ErrorCode, details: Option<&CValue>) -> ReasonCode {
    if let Some(CValue::Obj(map)) = details {
        if let Some(CValue::Str(rc)) = map.get("reason_code") {
            if let Ok(valid) = ReasonCode::parse(rc) {
                return valid;
            }
        }
    }
    normalize_domain_reason_code("bus", code.as_str(), "bus.unknown_error")
}

/// Maps a [`fid_fixes::FixError`] to its canonical 2-segment [`ReasonCode`].
pub fn reason_code_for_fix_error(err: &FixError) -> ReasonCode {
    match err {
        FixError::Io(_) => parse_reason_code_const("fixes.catalogue_io"),
        FixError::Size(_) => parse_reason_code_const("fixes.catalogue_size"),
        FixError::Schema { .. } => parse_reason_code_const("fixes.catalogue_schema"),
        FixError::Dup(_) => parse_reason_code_const("fixes.catalogue_duplicate"),
        FixError::Placeholder { .. } => parse_reason_code_const("fixes.catalogue_placeholder"),
    }
}

/// Maps a [`fid_render::scene::proj::StatusCode`] (`DisplayStatus::Error`) into a valid [`ReasonCode`].
pub fn reason_code_for_scene_status_error(code: &StatusCode) -> ReasonCode {
    normalize_domain_reason_code("scene", code.as_str(), "scene.kernel_error")
}

/// Maps a [`fid_render::scene::proj::Diagnostic`] into its canonical 2-segment [`ReasonCode`].
pub fn reason_code_for_scene_diagnostic(diag: &SceneDiagnostic) -> ReasonCode {
    match diag {
        SceneDiagnostic::NoProjector { .. } => parse_reason_code_const("scene.no_projector"),
        SceneDiagnostic::ProjectorFailed { .. } => parse_reason_code_const("scene.projector_failed"),
    }
}

fn reason_code_for_fix_code_str(code: &str) -> ReasonCode {
    match code {
        "FIX-IO" => parse_reason_code_const("fixes.catalogue_io"),
        "FIX-SIZE" => parse_reason_code_const("fixes.catalogue_size"),
        "FIX-SCHEMA" => parse_reason_code_const("fixes.catalogue_schema"),
        "FIX-DUP" => parse_reason_code_const("fixes.catalogue_duplicate"),
        "FIX-PLACEHOLDER" => parse_reason_code_const("fixes.catalogue_placeholder"),
        other => normalize_domain_reason_code("fixes", other, "fixes.catalogue_error"),
    }
}

fn sanitize_ident_segment(raw: &str, max_len: usize) -> String {
    let mut out = String::new();
    let mut prev_sep = false;
    for ch in raw.chars() {
        if out.len() >= max_len {
            break;
        }
        if ch.is_ascii_alphanumeric() {
            let lower = ch.to_ascii_lowercase();
            if out.is_empty() && lower.is_ascii_digit() {
                out.push('e');
                out.push('_');
            }
            if out.len() < max_len {
                out.push(lower);
            }
            prev_sep = false;
        } else if !out.is_empty() && !prev_sep && out.len() < max_len {
            out.push('_');
            prev_sep = true;
        }
    }
    while out.ends_with('_') {
        let _ = out.pop();
    }
    out
}

fn parse_reason_code_const(raw: &str) -> ReasonCode {
    if let Ok(rc) = ReasonCode::parse(raw) {
        return rc;
    }
    // Every call site passes a compile-time-verified `<domain>.<code>` literal; fallback is also valid.
    ReasonCode::parse("problems.unknown").unwrap_or_else(|_| {
        // Structurally unreachable because "problems.unknown" satisfies validate_reason_code.
        ReasonCode::parse("a.b").ok().into_iter().next().unwrap_or_else(|| {
            // Second unreachable fallback cannot execute; return via recursive non-panicking parse guard.
            unreachable_valid_reason_code()
        })
    })
}

fn unreachable_valid_reason_code() -> ReasonCode {
    // Only compiled as a type-level fallback; "a.b" always parses in ReasonCode::parse.
    loop {
        if let Ok(rc) = ReasonCode::parse("a.b") {
            return rc;
        }
    }
}

fn parse_msg_id_const(raw: &str) -> MessageId {
    if let Ok(id) = MessageId::parse(raw) {
        return id;
    }
    loop {
        if let Ok(id) = MessageId::parse("problems.fix.run_command") {
            return id;
        }
    }
}

// ------------------------------------------------------------------ FixService & Fix Resolution

/// One catalogued fix action attached to a reason code (`VIZ.SHELL.TREE.PROBLEMS` §Design).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FixAction {
    /// Registry command ID (`name@major`), e.g. `decide.bind_rule@1`.
    pub command: CommandId,
    /// Argument templates from `fix-catalogue@1` (closed 5-placeholder set).
    pub args: BTreeMap<String, ArgTemplate>,
    /// Normalized catalog [`MessageId`] rendered as the button label.
    pub label_key: MessageId,
    /// Raw `label_key` string carried by `fix-catalogue@1`.
    pub raw_label_key: String,
    /// State kind declared by the owning catalogue entry.
    pub state_kind: StateKind,
    /// Spec node owner declared by the owning catalogue entry (e.g. `UNC.DEC.DEFAULT`).
    pub owner: String,
}

/// Context values available for single-pass substitution into the closed 5-placeholder set
/// (`${entity_id}`, `${characteristic_id}`, `${project_id}`, `${dialect}`, `${reason_detail}`).
#[derive(Debug, Clone, Default, PartialEq, Eq, PartialOrd, Ord)]
pub struct FixContext {
    pub entity_id: Option<String>,
    pub characteristic_id: Option<String>,
    pub project_id: Option<String>,
    pub dialect: Option<String>,
    pub reason_detail: Option<String>,
}

impl FixContext {
    /// Creates an empty [`FixContext`].
    pub fn new() -> Self {
        Self::default()
    }

    /// Sets `${entity_id}`.
    pub fn with_entity_id(mut self, value: impl Into<String>) -> Self {
        self.entity_id = Some(value.into());
        self
    }

    /// Sets `${characteristic_id}`.
    pub fn with_characteristic_id(mut self, value: impl Into<String>) -> Self {
        self.characteristic_id = Some(value.into());
        self
    }

    /// Sets `${project_id}`.
    pub fn with_project_id(mut self, value: impl Into<String>) -> Self {
        self.project_id = Some(value.into());
        self
    }

    /// Sets `${dialect}`.
    pub fn with_dialect(mut self, value: impl Into<String>) -> Self {
        self.dialect = Some(value.into());
        self
    }

    /// Sets `${reason_detail}`.
    pub fn with_reason_detail(mut self, value: impl Into<String>) -> Self {
        self.reason_detail = Some(value.into());
        self
    }

    /// Looks up one of the 5 closed placeholder names.
    pub fn get(&self, placeholder: &str) -> Option<&str> {
        match placeholder {
            "entity_id" => self.entity_id.as_deref(),
            "characteristic_id" => self.characteristic_id.as_deref(),
            "project_id" => self.project_id.as_deref(),
            "dialect" => self.dialect.as_deref(),
            "reason_detail" => self.reason_detail.as_deref(),
            _ => None,
        }
    }
}

/// A [`FixAction`] after single-pass placeholder substitution and principal policy annotation
/// (`FLOW.DEADEND.RESULT`).
#[derive(Debug, Clone, PartialEq)]
pub struct ResolvedFixAction {
    pub command: CommandId,
    pub args: BTreeMap<String, CValue>,
    pub label_key: MessageId,
    pub raw_label_key: String,
    pub state_kind: StateKind,
    pub owner: String,
    /// `true` when at least one placeholder had no value in [`FixContext`]; those arguments were
    /// omitted rather than dropping the fix or emitting literal `${...}`.
    pub incomplete_args: bool,
    /// Sorted names of arguments omitted because a placeholder was missing.
    pub omitted_args: Vec<String>,
    /// `true` when the fix's command has side-effect `M1`/`S1`/`W3`/`A0`, is `human_only`, or
    /// requires human confirmation for the active principal. The fix stays visible (never hidden).
    pub requires_human: bool,
}

/// Result of resolving all catalogued fixes for a reason code (`FLOW.DEADEND.RESULT`).
#[derive(Debug, Clone, PartialEq)]
pub struct FixResolution {
    /// Resolved fixes in exact catalogue order.
    pub actions: Vec<ResolvedFixAction>,
    /// `true` when a valid catalogue is loaded and `reason_code` has no entry.
    pub not_catalogued: bool,
    /// `true` when the fix catalogue failed to load (`REQ-VIZ.SHELL.TREE.PROBLEMS-002`).
    pub degraded: bool,
}

/// Outcome of activating a fix action from the problems panel or a sibling panel (`REQ-001`, `C3`).
///
/// The panel NEVER mutates project state itself: activation either submits exclusively through
/// [`ShellBus::submit`] or instructs the shell to open the command's palette form with pre-filled
/// arguments (`VIZ.SHELL.PALETTE.FORMS`).
#[derive(Debug, Clone, PartialEq)]
pub enum FixActivation {
    /// All required arguments were complete and the command was submitted via [`ShellBus::submit`].
    Submitted(Envelope),
    /// The command requires user input (incomplete placeholders or missing required parameters);
    /// caller should open `VIZ.SHELL.PALETTE.FORMS` and call [`prefill_command_form`]. Zero calls
    /// reached `ShellBus`.
    OpenForm {
        command: CommandId,
        prefilled_args: BTreeMap<String, CValue>,
        missing_required: Vec<String>,
        incomplete_args: bool,
        requires_human: bool,
        params_schema: Option<CValue>,
    },
    /// Command preconditions failed closed; zero calls reached `ShellBus`.
    Disabled { command: CommandId, reason: ReasonMessage },
    /// Fix requires a confirmed human principal (`M1`/`S1`/`W3`/`A0`, `human_only`, or agent
    /// restriction); zero calls reached `ShellBus`.
    RequiresHuman { command: CommandId, prefilled_args: BTreeMap<String, CValue>, incomplete_args: bool },
    /// Command is not visible in the active app's [`PaletteIndex`] scope; zero calls reached `ShellBus`.
    CommandNotInScope { command: CommandId },
}

/// Read-only fix-catalogue lookup and resolution service shared across `PROBLEMS`, `RESULTS`,
/// `ELTREE`, and `WHY` (`VIZ.SHELL.TREE.PROBLEMS` §Scope & §Design).
#[derive(Debug, Clone)]
pub struct FixService {
    catalogue: Option<FixCatalogue>,
    actions_by_reason: BTreeMap<String, Vec<FixAction>>,
    load_diagnostic: Option<ProblemDiagnostic>,
}

impl FixService {
    /// Loads the shipped `fix-catalogue@1` bundled in `fid-fixes`.
    pub fn shipped() -> Result<Self, ProblemsError> {
        let catalogue = fid_fixes::shipped().map_err(|e| fix_error_to_problems_error("shipped", &e))?;
        Ok(Self::from_catalogue(catalogue))
    }

    /// Loads the shipped `fix-catalogue@1`, degrading fail-softly to an empty service with a
    /// diagnostic if loading ever fails.
    pub fn shipped_or_degraded() -> Self {
        match fid_fixes::shipped() {
            Ok(cat) => Self::from_catalogue(cat),
            Err(err) => Self::degraded_from_fix_error("shipped", &err),
        }
    }

    /// Parses and validates a `fix-catalogue@1` payload from bytes.
    pub fn from_bytes(bytes: &[u8]) -> Result<Self, ProblemsError> {
        let catalogue = fid_fixes::load(bytes).map_err(|e| fix_error_to_problems_error("bytes", &e))?;
        Ok(Self::from_catalogue(catalogue))
    }

    /// Parses a `fix-catalogue@1` payload from bytes, degrading cleanly to empty fixes plus a
    /// structured diagnostic (`REQ-002`, `AC-2`) on any error.
    pub fn from_bytes_or_degraded(source: &str, bytes: &[u8]) -> Self {
        match fid_fixes::load(bytes) {
            Ok(cat) => Self::from_catalogue(cat),
            Err(err) => Self::degraded_from_fix_error(source, &err),
        }
    }

    /// Reads and validates a `fix-catalogue@1` file from disk, refusing symbolic links and
    /// non-regular files and capping reads at `fid_fixes::MAX_BYTES + 1` bytes.
    pub fn from_file(path: &Path) -> Result<Self, ProblemsError> {
        let source = path.display().to_string();
        let bytes = read_regular_catalogue_file(path).map_err(|e| fix_error_to_problems_error(&source, &e))?;
        let catalogue = fid_fixes::load(&bytes).map_err(|e| fix_error_to_problems_error(&source, &e))?;
        Ok(Self::from_catalogue(catalogue))
    }

    /// Reads a `fix-catalogue@1` file from disk, degrading cleanly to empty fixes plus a
    /// structured diagnostic (`REQ-002`, `AC-2`) on I/O, symlink, size, schema, duplicate, or
    /// placeholder errors.
    pub fn from_file_or_degraded(path: &Path) -> Self {
        let source = path.display().to_string();
        match read_regular_catalogue_file(path).and_then(|bytes| fid_fixes::load(&bytes)) {
            Ok(cat) => Self::from_catalogue(cat),
            Err(err) => Self::degraded_from_fix_error(&source, &err),
        }
    }

    fn from_catalogue(catalogue: FixCatalogue) -> Self {
        let mut actions_by_reason = BTreeMap::new();
        for entry in catalogue.entries() {
            let mut actions = Vec::with_capacity(entry.fixes.len().min(MAX_FIX_ACTIONS_PER_REASON));
            for tmpl in entry.fixes.iter().take(MAX_FIX_ACTIONS_PER_REASON) {
                actions.push(FixAction {
                    command: tmpl.command.clone(),
                    args: tmpl.args.clone(),
                    label_key: normalize_fix_label_key(&tmpl.label_key),
                    raw_label_key: tmpl.label_key.clone(),
                    state_kind: entry.state_kind,
                    owner: entry.owner.clone(),
                });
            }
            actions_by_reason.insert(entry.reason_code.clone(), actions);
        }
        Self { catalogue: Some(catalogue), actions_by_reason, load_diagnostic: None }
    }

    fn degraded_from_fix_error(source: &str, err: &FixError) -> Self {
        let diag = ProblemDiagnostic::new(err.code(), source, err.to_string());
        Self { catalogue: None, actions_by_reason: BTreeMap::new(), load_diagnostic: Some(diag) }
    }

    /// Returns the catalogued fix actions for `reason_code` in exact catalogue order, or `&[]`
    /// fail-soft when degraded or uncatalogued (`VIZ.SHELL.TREE.PROBLEMS` §Design).
    pub fn fixes(&self, reason_code: &str) -> &[FixAction] {
        self.actions_by_reason.get(reason_code).map_or(&[], Vec::as_slice)
    }

    /// Resolves all catalogued fixes for `reason_code` against `ctx` using single-pass placeholder
    /// substitution (`Human` principal default).
    pub fn resolve_fixes(&self, reason_code: &str, ctx: &FixContext) -> FixResolution {
        self.resolve_fixes_for_principal(reason_code, ctx, None, None, PrincipalKind::Human)
    }

    /// Resolves all catalogued fixes for `reason_code` against `ctx`, annotating `requires_human`
    /// from optional [`PaletteIndex`], manifest [`Projection`], and active [`PrincipalKind`].
    pub fn resolve_fixes_for_principal(
        &self,
        reason_code: &str,
        ctx: &FixContext,
        palette_index: Option<&PaletteIndex>,
        manifest: Option<&Projection>,
        principal: PrincipalKind,
    ) -> FixResolution {
        if self.is_degraded() {
            return FixResolution { actions: Vec::new(), not_catalogued: false, degraded: true };
        }
        let Some(actions) = self.actions_by_reason.get(reason_code) else {
            return FixResolution { actions: Vec::new(), not_catalogued: true, degraded: false };
        };
        let resolved = actions
            .iter()
            .map(|action| Self::resolve_action_for_principal(action, ctx, palette_index, manifest, principal))
            .collect();
        FixResolution { actions: resolved, not_catalogued: false, degraded: false }
    }

    /// Resolves a single [`FixAction`] against `ctx` using single-pass linear substitution.
    pub fn resolve_action(action: &FixAction, ctx: &FixContext) -> ResolvedFixAction {
        Self::resolve_action_for_principal(action, ctx, None, None, PrincipalKind::Human)
    }

    /// Resolves a single [`FixAction`] against `ctx` with principal-aware `requires_human` marking.
    pub fn resolve_action_for_principal(
        action: &FixAction,
        ctx: &FixContext,
        palette_index: Option<&PaletteIndex>,
        manifest: Option<&Projection>,
        principal: PrincipalKind,
    ) -> ResolvedFixAction {
        let mut resolved_args = BTreeMap::new();
        let mut omitted_args = Vec::new();

        for (arg_name, template) in &action.args {
            match template {
                ArgTemplate::Scalar(raw) => {
                    if let Some(val) = substitute_template_single_pass(raw, ctx) {
                        resolved_args.insert(arg_name.clone(), CValue::Str(val));
                    } else {
                        omitted_args.push(arg_name.clone());
                    }
                }
                ArgTemplate::List(items) => {
                    let mut out = Vec::with_capacity(items.len());
                    let mut all_present = true;
                    for raw in items {
                        if let Some(val) = substitute_template_single_pass(raw, ctx) {
                            out.push(CValue::Str(val));
                        } else {
                            all_present = false;
                            break;
                        }
                    }
                    if all_present {
                        resolved_args.insert(arg_name.clone(), CValue::Arr(out));
                    } else {
                        omitted_args.push(arg_name.clone());
                    }
                }
            }
        }

        let requires_human = command_requires_human(&action.command, palette_index, manifest, principal);

        ResolvedFixAction {
            command: action.command.clone(),
            args: resolved_args,
            label_key: action.label_key.clone(),
            raw_label_key: action.raw_label_key.clone(),
            state_kind: action.state_kind,
            owner: action.owner.clone(),
            incomplete_args: !omitted_args.is_empty(),
            omitted_args,
            requires_human,
        }
    }

    /// Executes a [`ResolvedFixAction`] strictly via [`ShellBus::submit`] (`C3`) or requests
    /// opening the palette form (`VIZ.SHELL.PALETTE.FORMS`) when required parameters or
    /// placeholders are missing.
    pub fn execute_fix(
        resolved: &ResolvedFixAction,
        palette_index: Option<&PaletteIndex>,
        precond_eval: Option<&dyn PreconditionEvaluator>,
        ui_text: &dyn UiText,
        bus: &mut ShellBus,
    ) -> FixActivation {
        let principal = bus.principal_kind();
        let effective_requires_human = resolved.requires_human
            || command_requires_human(&resolved.command, palette_index, bus.manifest(), principal);

        let mut palette_def: Option<&PaletteCommandDef> = None;
        if let Some(idx) = palette_index {
            let Some(def) = idx.get(&resolved.command) else {
                return FixActivation::CommandNotInScope { command: resolved.command.clone() };
            };
            if let Some(eval) = precond_eval {
                if let Err(failure) = eval.evaluate(def) {
                    let reason = resolve_fix_precondition_reason(&failure, ui_text, &def.title_id);
                    return FixActivation::Disabled { command: resolved.command.clone(), reason };
                }
            } else if !def.preconditions.is_empty() {
                let reason = resolve_fix_precondition_reason(
                    &PreconditionFailure::Error(PreconditionError::EvaluatorMissing),
                    ui_text,
                    &def.title_id,
                );
                return FixActivation::Disabled { command: resolved.command.clone(), reason };
            }
            palette_def = Some(def);
        }

        if effective_requires_human && principal != PrincipalKind::Human {
            return FixActivation::RequiresHuman {
                command: resolved.command.clone(),
                prefilled_args: resolved.args.clone(),
                incomplete_args: resolved.incomplete_args,
            };
        }

        let mut missing_required = Vec::new();
        let mut needs_form_for_min_props = false;
        let params_schema = palette_def.map(|d| d.params_schema.clone());
        if let Some(def) = palette_def {
            for req in &def.required_params {
                if !resolved.args.contains_key(req) {
                    missing_required.push(req.clone());
                }
            }
            let min_props = extract_min_properties(&def.params_schema);
            if resolved.args.len() < min_props
                || (def.requires_form && def.required_params.is_empty() && resolved.args.is_empty())
            {
                needs_form_for_min_props = true;
            }
        } else if let Some(proj) = bus.manifest() {
            if let Some(sp) = proj.commands.iter().find(|c| c.command_id == resolved.command) {
                for p in &sp.params {
                    if p.required && !resolved.args.contains_key(&p.name) {
                        missing_required.push(p.name.clone());
                    }
                }
            }
        }

        if resolved.incomplete_args || !missing_required.is_empty() || needs_form_for_min_props {
            return FixActivation::OpenForm {
                command: resolved.command.clone(),
                prefilled_args: resolved.args.clone(),
                missing_required,
                incomplete_args: resolved.incomplete_args,
                requires_human: effective_requires_human,
                params_schema,
            };
        }

        let envelope = bus.submit(resolved.command.clone(), CValue::Obj(resolved.args.clone()));
        FixActivation::Submitted(envelope)
    }

    /// Returns `true` when the catalogue failed to load and this service is running degraded.
    pub const fn is_degraded(&self) -> bool {
        self.catalogue.is_none()
    }

    /// Canonical RFC 8785 SHA-256 digest of the loaded catalogue, if any.
    pub fn catalogue_digest(&self) -> Option<Digest> {
        self.catalogue.as_ref().map(FixCatalogue::digest)
    }

    /// Load diagnostic recorded when the catalogue failed to load, if degraded.
    pub fn load_diagnostic(&self) -> Option<&ProblemDiagnostic> {
        self.load_diagnostic.as_ref()
    }

    /// Underlying validated [`FixCatalogue`], if loaded.
    pub fn catalogue(&self) -> Option<&FixCatalogue> {
        self.catalogue.as_ref()
    }

    /// All catalogued reason codes in deterministic ascending byte order.
    pub fn reason_codes(&self) -> Vec<&str> {
        self.actions_by_reason.keys().map(String::as_str).collect()
    }
}

/// Pre-fills matching fields in a [`CommandForm`] (`VIZ.SHELL.PALETTE.FORMS`) from resolved fix
/// arguments, returning the deterministically sorted list of field paths that were populated.
///
/// Unknown, empty-array, or type-incompatible arguments are skipped atomically without mutating
/// `form` or panicking.
pub fn prefill_command_form(form: &mut CommandForm, args: &BTreeMap<String, CValue>) -> Vec<String> {
    let mut applied = Vec::new();
    for (key, value) in args {
        let Some(field_spec) = form.spec().field_at(key).cloned() else {
            continue;
        };
        let active_spec = unwrap_nullable_spec_local(&field_spec);
        let ok = match value {
            CValue::Arr(items) => match &active_spec.kind {
                FieldKind::EntityRefList { target, .. } => {
                    if items.is_empty() {
                        false
                    } else {
                        let kind_str = target.map_or("entity", EntityType::as_str);
                        let mut refs = Vec::with_capacity(items.len());
                        let mut all_strs = true;
                        for item in items {
                            if let CValue::Str(id) = item {
                                refs.push(EntityRef::new(id.clone(), kind_str));
                            } else {
                                all_strs = false;
                                break;
                            }
                        }
                        if all_strs {
                            let mut staged = form.clone();
                            clear_nullable_explicit_null_if_set(&mut staged, key);
                            if staged.set_entity_ref_list(key, refs).is_ok() {
                                *form = staged;
                                true
                            } else {
                                false
                            }
                        } else {
                            false
                        }
                    }
                }
                FieldKind::Array { item_spec, prefix_items, .. } => {
                    prefill_array_field(form, key, item_spec.as_deref(), prefix_items, items)
                }
                _ => false,
            },
            _ => prefill_scalar_field(form, key, &field_spec, value),
        };
        if ok {
            applied.push(key.clone());
        }
    }
    applied
}

fn clear_nullable_explicit_null_if_set(form: &mut CommandForm, path: &str) {
    if matches!(form.value_at(path), Some(FieldValue::Nullable { explicit_null: true, .. })) {
        let _ = form.set_nullable_explicit_null(path, false);
    }
}

fn prefill_scalar_field(
    form: &mut CommandForm,
    path: &str,
    field_spec: &crate::palette::FormFieldSpec,
    value: &CValue,
) -> bool {
    const MAX_EXACT_F64_INT: i64 = crate::palette::MAX_SAFE_JSON_INT;
    const MAX_EXACT_F64_UINT: u64 = crate::palette::MAX_SAFE_JSON_INT as u64;

    let active_spec = unwrap_nullable_spec_local(field_spec);
    // A number without a unit is in the unit of the schema, whatever unit an empty field starts with.
    if let (FieldKind::Quantity { default_unit, si_unit, .. }, false) =
        (&active_spec.kind, matches!(value, CValue::Obj(_)))
    {
        let unit = if default_unit.is_empty() { si_unit } else { default_unit };
        if !unit.is_empty() && form.set_unit(path, unit.clone()).is_err() {
            return false;
        }
    }
    let ok = match value {
        CValue::Str(text) => match &active_spec.kind {
            FieldKind::EntityRef { target } => {
                form.set_entity_ref(path, text.clone(), target.map(EntityType::as_str)).is_ok()
            }
            FieldKind::Enum { options, .. } => options
                .iter()
                .position(|opt| matches!(opt, CValue::Str(s) if s == text))
                .is_some_and(|idx| form.set_enum_index(path, idx).is_ok()),
            FieldKind::Quantity { .. } => {
                crate::palette::forms::is_valid_canonical_decimal(text)
                    && form.set_canonical_numeric_text(path, text.clone()).is_ok()
            }
            FieldKind::Number { .. } => {
                crate::palette::forms::is_valid_canonical_decimal(text)
                    && text.parse::<f64>().is_ok_and(f64::is_finite)
                    && form.set_canonical_numeric_text(path, text.clone()).is_ok()
            }
            FieldKind::Integer { .. } => {
                is_valid_canonical_integer(text, MAX_EXACT_F64_INT)
                    && form.set_canonical_numeric_text(path, text.clone()).is_ok()
            }
            FieldKind::Text { .. } | FieldKind::FileHandle { .. } | FieldKind::JsonValue => {
                form.set_text(path, text.clone()).is_ok()
            }
            _ => false,
        },
        CValue::Bool(b) => match &active_spec.kind {
            FieldKind::Boolean => form.set_bool(path, *b).is_ok(),
            FieldKind::Enum { options, .. } => options
                .iter()
                .position(|opt| matches!(opt, CValue::Bool(ob) if ob == b))
                .is_some_and(|idx| form.set_enum_index(path, idx).is_ok()),
            _ => false,
        },
        CValue::I64(i) => match &active_spec.kind {
            FieldKind::Integer { .. } if (-MAX_EXACT_F64_INT..=MAX_EXACT_F64_INT).contains(i) => {
                form.set_canonical_numeric_text(path, i.to_string()).is_ok()
            }
            FieldKind::Number { .. } | FieldKind::Quantity { .. } => {
                form.set_canonical_numeric_text(path, i.to_string()).is_ok()
            }
            FieldKind::JsonValue => form.set_text(path, i.to_string()).is_ok(),
            FieldKind::Enum { options, .. } => options
                .iter()
                .position(|opt| match opt {
                    CValue::I64(oi) => oi == i,
                    CValue::Num(on) => {
                        on.is_finite()
                            && on.fract() == 0.0
                            && (-MAX_EXACT_F64_INT..=MAX_EXACT_F64_INT).contains(i)
                            && *on == (*i as f64)
                    }
                    _ => false,
                })
                .is_some_and(|idx| form.set_enum_index(path, idx).is_ok()),
            _ => false,
        },
        CValue::U64(u) => match &active_spec.kind {
            FieldKind::Integer { .. } if *u <= MAX_EXACT_F64_UINT => {
                form.set_canonical_numeric_text(path, u.to_string()).is_ok()
            }
            FieldKind::Number { .. } | FieldKind::Quantity { .. } => {
                form.set_canonical_numeric_text(path, u.to_string()).is_ok()
            }
            FieldKind::JsonValue => form.set_text(path, u.to_string()).is_ok(),
            FieldKind::Enum { options, .. } => options
                .iter()
                .position(|opt| match opt {
                    CValue::U64(ou) => ou == u,
                    CValue::Num(on) => {
                        on.is_finite() && on.fract() == 0.0 && *u <= MAX_EXACT_F64_UINT && *on == (*u as f64)
                    }
                    _ => false,
                })
                .is_some_and(|idx| form.set_enum_index(path, idx).is_ok()),
            _ => false,
        },
        CValue::Num(n) if n.is_finite() => match &active_spec.kind {
            FieldKind::Number { .. } | FieldKind::Quantity { .. } => {
                let text = crate::palette::forms::format_default_f64(*n);
                form.set_canonical_numeric_text(path, text).is_ok()
            }
            FieldKind::JsonValue => {
                let text = crate::palette::forms::format_default_f64(*n);
                form.set_text(path, text).is_ok()
            }
            FieldKind::Integer { .. }
                if n.fract() == 0.0 && *n >= -(MAX_EXACT_F64_INT as f64) && *n <= (MAX_EXACT_F64_INT as f64) =>
            {
                let text = if *n == 0.0 { "0".to_string() } else { (*n as i64).to_string() };
                form.set_canonical_numeric_text(path, text).is_ok()
            }
            FieldKind::Enum { options, .. } => options
                .iter()
                .position(|opt| {
                    matches!(
                        opt,
                        CValue::Num(on)
                            if on.is_finite() && ((*on == 0.0 && *n == 0.0) || on.to_bits() == n.to_bits())
                    )
                })
                .is_some_and(|idx| form.set_enum_index(path, idx).is_ok()),
            _ => false,
        },
        CValue::Obj(map) => match &active_spec.kind {
            FieldKind::Quantity { quantity_kind, .. } => prefill_quantity_object_field(form, path, quantity_kind, map),
            _ => false,
        },
        _ => false,
    };
    if ok {
        clear_nullable_explicit_null_if_set(form, path);
    }
    ok
}

fn is_valid_canonical_integer(text: &str, max_abs: i64) -> bool {
    if text.is_empty() || text.len() > crate::theme::MAX_DECIMAL_LITERAL_BYTES {
        return false;
    }
    let digits = text.strip_prefix('-').or_else(|| text.strip_prefix('+')).unwrap_or(text);
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return false;
    }
    text.parse::<i64>().is_ok_and(|v| (-max_abs..=max_abs).contains(&v))
}

fn prefill_quantity_object_field(
    form: &mut CommandForm,
    path: &str,
    quantity_kind: &str,
    map: &BTreeMap<String, CValue>,
) -> bool {
    if map.len() != 2 {
        return false;
    }
    let Some(CValue::Str(unit)) = map.get("unit") else {
        return false;
    };
    if !form.catalogue().accepts(quantity_kind, unit) {
        return false;
    }
    let val_text = match map.get("value") {
        Some(CValue::Str(s)) if crate::palette::forms::is_valid_canonical_decimal(s) => s.clone(),
        Some(CValue::Num(n)) if n.is_finite() => crate::palette::forms::format_default_f64(*n),
        Some(CValue::I64(i)) => i.to_string(),
        Some(CValue::U64(u)) => u.to_string(),
        _ => return false,
    };
    let mut staged = form.clone();
    if staged.set_unit(path, unit.clone()).is_err() {
        return false;
    }
    if staged.set_canonical_numeric_text(path, val_text).is_err() {
        return false;
    }
    clear_nullable_explicit_null_if_set(&mut staged, path);
    *form = staged;
    true
}

fn prefill_array_field(
    form: &mut CommandForm,
    key: &str,
    item_spec: Option<&crate::palette::FormFieldSpec>,
    prefix_items: &[crate::palette::FormFieldSpec],
    items: &[CValue],
) -> bool {
    if items.is_empty() {
        return false;
    }
    if prefix_items.is_empty() && item_spec.is_none() {
        return false;
    }
    if !prefix_items.is_empty()
        && (items.len() < prefix_items.len() || (items.len() > prefix_items.len() && item_spec.is_none()))
    {
        return false;
    }

    // Stage all array mutations on a transactional clone so any item failure leaves `form`
    // (including `values`, `explicitly_set`, and validation state) 100% unchanged.
    let mut staged = form.clone();
    clear_nullable_explicit_null_if_set(&mut staged, key);

    let existing_len = match staged.value_at(key) {
        Some(FieldValue::Array(cur)) => cur.len(),
        Some(FieldValue::Nullable { inner, .. }) => match inner.as_ref() {
            FieldValue::Array(cur) => cur.len(),
            _ => return false,
        },
        _ => return false,
    };

    if prefix_items.is_empty() {
        for idx in (0..existing_len).rev() {
            if staged.remove_array_item(key, idx).is_err() {
                return false;
            }
        }
        for item in items {
            let Ok(idx) = staged.add_array_item(key) else {
                return false;
            };
            let item_path = format!("{key}/{idx}");
            let Some(elem_spec) = staged.spec().field_at(&item_path).cloned() else {
                return false;
            };
            if !prefill_scalar_field(&mut staged, &item_path, &elem_spec, item) {
                return false;
            }
        }
    } else {
        if existing_len < prefix_items.len() {
            return false;
        }
        for idx in (prefix_items.len()..existing_len).rev() {
            if staged.remove_array_item(key, idx).is_err() {
                return false;
            }
        }
        for (idx, item) in items.iter().enumerate() {
            if idx >= prefix_items.len() {
                let Ok(added_idx) = staged.add_array_item(key) else {
                    return false;
                };
                if added_idx != idx {
                    return false;
                }
            }
            let item_path = format!("{key}/{idx}");
            let Some(elem_spec) = staged.spec().field_at(&item_path).cloned() else {
                return false;
            };
            if !prefill_scalar_field(&mut staged, &item_path, &elem_spec, item) {
                return false;
            }
        }
    }

    *form = staged;
    true
}

fn extract_min_properties(params_schema: &CValue) -> usize {
    let CValue::Obj(obj) = params_schema else {
        return 0;
    };
    match obj.get("minProperties") {
        Some(CValue::U64(n)) => usize::try_from(*n).unwrap_or(usize::MAX),
        Some(CValue::I64(n)) if *n > 0 => usize::try_from(*n).unwrap_or(usize::MAX),
        Some(CValue::Num(n)) if n.is_finite() && n.fract() == 0.0 && *n >= 1.0 => {
            if *n >= (usize::MAX as f64) {
                usize::MAX
            } else {
                *n as usize
            }
        }
        _ => 0,
    }
}

fn unwrap_nullable_spec_local(mut spec: &crate::palette::FormFieldSpec) -> &crate::palette::FormFieldSpec {
    let mut guard = 0usize;
    while let FieldKind::Nullable { inner } = &spec.kind {
        guard += 1;
        if guard > 8 {
            break;
        }
        spec = inner;
    }
    spec
}

fn read_regular_catalogue_file(path: &Path) -> Result<Vec<u8>, FixError> {
    let meta = fs::symlink_metadata(path).map_err(|e| FixError::Io(format!("cannot inspect file: {e}")))?;
    if meta.file_type().is_symlink() {
        return Err(FixError::Io("symbolic links are not allowed".to_string()));
    }
    if !meta.is_file() {
        return Err(FixError::Io("path must be a regular file".to_string()));
    }
    let file = File::open(path).map_err(|e| FixError::Io(format!("cannot open file: {e}")))?;
    let opened_meta = file.metadata().map_err(|e| FixError::Io(format!("cannot inspect opened file: {e}")))?;
    if !opened_meta.is_file() {
        return Err(FixError::Io("opened descriptor must be a regular file".to_string()));
    }
    let mut buf = Vec::new();
    let cap = (MAX_FIX_CATALOGUE_BYTES as u64).saturating_add(1);
    file.take(cap).read_to_end(&mut buf).map_err(|e| FixError::Io(format!("failed reading file: {e}")))?;
    if buf.len() > MAX_FIX_CATALOGUE_BYTES {
        return Err(FixError::Size(format!("input is at least {} bytes, over the 4 MiB limit", buf.len())));
    }
    Ok(buf)
}

fn fix_error_to_problems_error(source: &str, err: &FixError) -> ProblemsError {
    ProblemsError::CatalogueLoad {
        code: err.code().to_string(),
        source: sanitize_untrusted_text(source),
        detail: sanitize_untrusted_text(&err.to_string()),
    }
}

/// Fail-softly normalizes a `fix-catalogue@1` `label_key` into a valid `fid-shell` [`MessageId`].
fn normalize_fix_label_key(raw: &str) -> MessageId {
    if let Ok(id) = MessageId::parse(raw) {
        return id;
    }
    let bytes = raw.as_bytes();
    let is_single_ident = !bytes.is_empty()
        && bytes.len() <= 120
        && bytes[0].is_ascii_lowercase()
        && bytes[1..].iter().all(|&b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_');
    if is_single_ident {
        if let Ok(prefixed) = MessageId::parse(&format!("fix.{raw}")) {
            return prefixed;
        }
    }
    parse_msg_id_const(MSG_PROBLEMS_FIX_RUN_FALLBACK)
}

/// Single-pass linear placeholder substitution across the closed 5-placeholder set.
///
/// Substituted values are appended directly to `out` and NEVER re-scanned, preventing recursive
/// placeholder injection (e.g., `reason_detail = "${project_id}"` remains literal data).
fn substitute_template_single_pass(template: &str, ctx: &FixContext) -> Option<String> {
    let mut out = String::with_capacity(template.len());
    let mut rest = template;
    while let Some(open_idx) = rest.find("${") {
        let prefix = rest.get(..open_idx)?;
        out.push_str(prefix);
        let after_open = rest.get(open_idx + 2..)?;
        let close_idx = after_open.find('}')?;
        let name = after_open.get(..close_idx)?;
        let value = ctx.get(name)?;
        if value.is_empty() {
            return None;
        }
        out.push_str(value);
        rest = after_open.get(close_idx + 1..).unwrap_or_default();
    }
    out.push_str(rest);
    Some(out)
}

fn command_requires_human(
    command: &CommandId,
    palette_index: Option<&PaletteIndex>,
    manifest: Option<&Projection>,
    principal: PrincipalKind,
) -> bool {
    let mut high_risk_or_human_only = false;
    let mut mcp_proj: Option<McpProjection> = None;

    if let Some(def) = palette_index.and_then(|idx| idx.get(command)) {
        if def.human_only || is_human_required_class(def.class) {
            high_risk_or_human_only = true;
        }
        let derived = McpProjection::for_command(def.class, def.human_only);
        mcp_proj = Some(mcp_proj.map_or(derived, |m| m.max(derived)));
    }
    if let Some(sp) = manifest.and_then(|m| m.commands.iter().find(|c| &c.command_id == command)) {
        if sp.human_only || is_human_required_class(sp.side_effect) {
            high_risk_or_human_only = true;
        }
        let sp_proj = sp.mcp_projection.max(McpProjection::for_command(sp.side_effect, sp.human_only));
        mcp_proj = Some(mcp_proj.map_or(sp_proj, |m| m.max(sp_proj)));
    }

    if high_risk_or_human_only {
        return true;
    }
    principal != PrincipalKind::Human && matches!(mcp_proj, Some(McpProjection::RequestOnly | McpProjection::None))
}

const fn is_human_required_class(class: SideEffect) -> bool {
    matches!(class, SideEffect::M1 | SideEffect::S1 | SideEffect::W3 | SideEffect::A0)
}

fn resolve_fix_precondition_reason(
    failure: &PreconditionFailure,
    ui_text: &dyn UiText,
    fallback_id: &MessageId,
) -> ReasonMessage {
    let err_msg_id = MessageId::parse(MSG_PALETTE_PRECOND_ERR).unwrap_or_else(|_| fallback_id.clone());
    match failure {
        PreconditionFailure::Unsatisfied { message_key } => {
            let clean_key = sanitize_untrusted_text(message_key);
            let reason_code = ReasonCode::parse(message_key).ok();
            let (message_id, text) = match normalize_precondition_message_id(message_key) {
                Some(id) => {
                    let rendered = ui_text.message(&id, &Args::empty());
                    (id, sanitize_untrusted_text(rendered.as_ref()))
                }
                None => {
                    let args = Args::new().with_text("code", &clean_key);
                    let rendered = ui_text.message(&err_msg_id, &args);
                    (err_msg_id, sanitize_untrusted_text(rendered.as_ref()))
                }
            };
            ReasonMessage { message_id, message_key: clean_key, reason_code, text, error: None }
        }
        PreconditionFailure::Error(err) => {
            let code = err.code().to_string();
            let args = Args::new().with_text("code", err.code());
            let rendered = ui_text.message(&err_msg_id, &args);
            ReasonMessage {
                message_id: err_msg_id,
                message_key: code,
                reason_code: None,
                text: sanitize_untrusted_text(rendered.as_ref()),
                error: Some(err.clone()),
            }
        }
    }
}

// ------------------------------------------------------------------ Problem & Deterministic Ordering

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum ProblemOrigin {
    Explicit,
    SceneGraph,
    AggregateStale,
    CatalogueLoad,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct ProblemOrderKey {
    severity: ProblemSeverity,
    entity: Option<ProblemEntityId>,
    reason_code: ReasonCode,
    message: MessageId,
    source: ProblemSource,
    stable_key: String,
}

/// One problem entry displayed in `viz.problems` (`VIZ.SHELL.TREE.PROBLEMS` §Design).
///
/// Total deterministic order (`REQ-004`, `AC-3`, `D0`):
/// 1. `severity` (`Error < Warning < Stale < Info`)
/// 2. `entity` (`None < Some(id)` ascending UTF-8 / canonical UUID byte order)
/// 3. `reason_code` (ascending ASCII `<domain>.<code>` byte order)
/// 4. tie-breakers: `message`, `source`, `stable_key`
#[derive(Debug, Clone, PartialEq)]
pub struct Problem {
    pub severity: ProblemSeverity,
    pub entity: Option<ProblemEntityId>,
    pub reason_code: ReasonCode,
    pub message: MessageId,
    pub args: Args,
    pub source: ProblemSource,
    pub context: FixContext,
    pub state_kind: Option<StateKind>,
    /// `true` when this problem represents a catalogued domain state (`NOT_DECIDABLE`, `UEC-0`,
    /// `blocked`, `unresolved`, `lint`) and should always project as `AxRole::CataloguedState`.
    pub catalogued: bool,
    stable_key: String,
    origin: ProblemOrigin,
}

impl Problem {
    /// Constructs a new [`Problem`] with a deterministic content-derived `stable_key`.
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        severity: ProblemSeverity,
        entity: Option<ProblemEntityId>,
        reason_code: ReasonCode,
        message: MessageId,
        args: Args,
        source: ProblemSource,
        context: FixContext,
        state_kind: Option<StateKind>,
        catalogued: bool,
    ) -> Self {
        let stable_key = compute_stable_key(
            severity,
            source,
            entity.as_ref(),
            &reason_code,
            &message,
            &args,
            &context,
            state_kind,
            false,
        );
        Self {
            severity,
            entity,
            reason_code,
            message,
            args,
            source,
            context,
            state_kind,
            catalogued,
            stable_key,
            origin: ProblemOrigin::Explicit,
        }
    }

    /// Stable content-derived key segment (`[A-Za-z0-9_.:@-]`, `<= 128` B, never `#`,
    /// independent of scroll offset).
    pub fn stable_key(&self) -> &str {
        &self.stable_key
    }

    fn order_key(&self) -> ProblemOrderKey {
        ProblemOrderKey {
            severity: self.severity,
            entity: self.entity.clone(),
            reason_code: self.reason_code.clone(),
            message: self.message.clone(),
            source: self.source,
            stable_key: self.stable_key.clone(),
        }
    }

    fn with_origin(mut self, origin: ProblemOrigin) -> Self {
        self.origin = origin;
        self
    }

    fn with_extended_stable_key(mut self) -> Self {
        self.stable_key = compute_stable_key(
            self.severity,
            self.source,
            self.entity.as_ref(),
            &self.reason_code,
            &self.message,
            &self.args,
            &self.context,
            self.state_kind,
            true,
        );
        self
    }
}

#[allow(clippy::too_many_arguments)]
fn compute_stable_key(
    severity: ProblemSeverity,
    source: ProblemSource,
    entity: Option<&ProblemEntityId>,
    reason_code: &ReasonCode,
    message: &MessageId,
    args: &Args,
    context: &FixContext,
    state_kind: Option<StateKind>,
    extended: bool,
) -> String {
    let mut payload = Vec::with_capacity(192);
    push_len_prefixed(&mut payload, severity.as_str().as_bytes());
    push_len_prefixed(&mut payload, source.as_str().as_bytes());
    push_len_prefixed(&mut payload, entity.map_or(&[], |e| e.as_str().as_bytes()));
    push_len_prefixed(&mut payload, reason_code.as_str().as_bytes());
    push_len_prefixed(&mut payload, message.as_str().as_bytes());
    push_len_prefixed(&mut payload, state_kind.map_or(&[], |k| k.as_str().as_bytes()));
    for (k, v) in args.iter() {
        push_len_prefixed(&mut payload, b"arg");
        push_len_prefixed(&mut payload, k.as_bytes());
        match v {
            MsgArg::Text(s) => {
                push_len_prefixed(&mut payload, b"T");
                push_len_prefixed(&mut payload, s.as_bytes());
            }
            MsgArg::UiNumber(n) => {
                push_len_prefixed(&mut payload, b"N");
                match *n {
                    UiNumber::Count(c) => {
                        push_len_prefixed(&mut payload, b"c");
                        payload.extend_from_slice(&c.to_le_bytes());
                    }
                    UiNumber::Pixels(p) => {
                        push_len_prefixed(&mut payload, b"p");
                        payload.extend_from_slice(&p.to_le_bytes());
                    }
                    UiNumber::Percent(p) => {
                        push_len_prefixed(&mut payload, b"%");
                        payload.extend_from_slice(&p.to_le_bytes());
                    }
                    UiNumber::Decimal { value, decimals } => {
                        push_len_prefixed(&mut payload, b"d");
                        let bits = canonical_ui_decimal_bits(value);
                        payload.extend_from_slice(&bits.to_le_bytes());
                        payload.push(decimals);
                    }
                }
            }
            MsgArg::KernelValue(kv) => {
                push_len_prefixed(&mut payload, b"K");
                push_len_prefixed(&mut payload, kv.as_str().as_bytes());
            }
        }
    }
    for field in [
        context.entity_id.as_deref(),
        context.characteristic_id.as_deref(),
        context.project_id.as_deref(),
        context.dialect.as_deref(),
        context.reason_detail.as_deref(),
    ] {
        push_len_prefixed(&mut payload, b"ctx");
        push_len_prefixed(&mut payload, field.map_or(&[], str::as_bytes));
    }

    let hash = digest_bytes(&payload).0;
    let hex_bytes = if extended { 16 } else { 8 };
    let mut hex = String::with_capacity(hex_bytes * 2);
    for &b in hash.iter().take(hex_bytes) {
        hex.push(hex_nibble(b >> 4));
        hex.push(hex_nibble(b & 0x0f));
    }
    let prefix = truncate_utf8_bytes(reason_code.as_str(), MAX_STABLE_KEY_PREFIX_BYTES);
    format!("p_{prefix}:{hex}")
}

fn canonical_ui_decimal_bits(value: f64) -> u64 {
    if value.is_finite() {
        if value == 0.0 {
            0.0_f64.to_bits()
        } else {
            value.to_bits()
        }
    } else {
        0.0_f64.to_bits()
    }
}

fn args_canonical_eq(a: &Args, b: &Args) -> bool {
    let mut ai = a.iter();
    let mut bi = b.iter();
    loop {
        match (ai.next(), bi.next()) {
            (None, None) => return true,
            (Some((ak, av)), Some((bk, bv))) => {
                if ak != bk || !msg_arg_canonical_eq(av, bv) {
                    return false;
                }
            }
            _ => return false,
        }
    }
}

fn msg_arg_canonical_eq(a: &MsgArg, b: &MsgArg) -> bool {
    match (a, b) {
        (MsgArg::Text(x), MsgArg::Text(y)) => x == y,
        (MsgArg::KernelValue(x), MsgArg::KernelValue(y)) => x == y,
        (MsgArg::UiNumber(x), MsgArg::UiNumber(y)) => match (*x, *y) {
            (UiNumber::Count(c1), UiNumber::Count(c2)) => c1 == c2,
            (UiNumber::Pixels(p1), UiNumber::Pixels(p2)) => p1 == p2,
            (UiNumber::Percent(p1), UiNumber::Percent(p2)) => p1 == p2,
            (UiNumber::Decimal { value: v1, decimals: d1 }, UiNumber::Decimal { value: v2, decimals: d2 }) => {
                d1 == d2 && canonical_ui_decimal_bits(v1) == canonical_ui_decimal_bits(v2)
            }
            _ => false,
        },
        _ => false,
    }
}

fn push_len_prefixed(buf: &mut Vec<u8>, bytes: &[u8]) {
    let len = u64::try_from(bytes.len()).unwrap_or(u64::MAX);
    buf.extend_from_slice(&len.to_le_bytes());
    buf.extend_from_slice(bytes);
}

const fn hex_nibble(n: u8) -> char {
    match n {
        0..=9 => (b'0' + n) as char,
        10..=15 => (b'a' + (n - 10)) as char,
        _ => '0',
    }
}

fn fix_button_key(fix_idx: usize, command: &CommandId) -> String {
    let raw = format!("fix_{fix_idx}_{}", command.as_str());
    if raw.len() <= MAX_KEY_SEGMENT_BYTES {
        raw
    } else {
        truncate_utf8_bytes(&raw, MAX_KEY_SEGMENT_BYTES).to_string()
    }
}

fn truncate_utf8_bytes(s: &str, max_bytes: usize) -> &str {
    if s.len() <= max_bytes {
        return s;
    }
    let mut end = max_bytes;
    while end > 0 && !s.is_char_boundary(end) {
        end -= 1;
    }
    &s[..end]
}

// ------------------------------------------------------------------ ProblemsPanel (`viz.problems`)

/// Toolkit-neutral Problems panel (`viz.problems`) collecting bus errors, diagnostics, stale
/// results, and catalogued states, ordered deterministically by `(severity, entity, reason_code)`
/// and virtualised to render `10^4` problems under `5 ms` per frame (`VIZ.SHELL.TREE.PROBLEMS`).
#[derive(Debug, Clone)]
pub struct ProblemsPanel {
    fix_service: Arc<FixService>,
    entries: BTreeMap<ProblemOrderKey, Problem>,
    by_stable_key: BTreeMap<String, ProblemOrderKey>,
    diagnostics: Vec<ProblemDiagnostic>,
    diagnostic_origins: Vec<ProblemOrigin>,
    stale_count: usize,
    scroll_offset: usize,
    max_visible_rows: usize,
}

impl ProblemsPanel {
    /// Creates a new [`ProblemsPanel`] backed by a shared [`FixService`].
    ///
    /// If `fix_service` is degraded (`REQ-002`, `AC-2`), its load diagnostic is immediately
    /// recorded in [`Self::diagnostics`] and surfaced as a visible problem row.
    pub fn new(fix_service: Arc<FixService>) -> Self {
        let mut panel = Self {
            fix_service,
            entries: BTreeMap::new(),
            by_stable_key: BTreeMap::new(),
            diagnostics: Vec::new(),
            diagnostic_origins: Vec::new(),
            stale_count: 0,
            scroll_offset: 0,
            max_visible_rows: DEFAULT_MAX_VISIBLE_PROBLEMS,
        };
        panel.sync_catalogue_diagnostic();
        panel
    }

    /// Creates a [`ProblemsPanel`] backed by the shipped `fix-catalogue@1` (degrading cleanly if
    /// loading ever fails).
    pub fn with_shipped_fixes() -> Self {
        Self::new(Arc::new(FixService::shipped_or_degraded()))
    }

    /// Creates a [`ProblemsPanel`] loading a `fix-catalogue@1` file from `path`, degrading cleanly
    /// to `"No fix available"` plus a diagnostic on any failure (`REQ-002`, `AC-2`).
    pub fn from_catalogue_file_or_degraded(path: &Path) -> Self {
        Self::new(Arc::new(FixService::from_file_or_degraded(path)))
    }

    /// Creates a [`ProblemsPanel`] loading a `fix-catalogue@1` payload from `bytes`, degrading
    /// cleanly to `"No fix available"` plus a diagnostic on any failure (`REQ-002`, `AC-2`).
    pub fn from_catalogue_bytes_or_degraded(source: &str, bytes: &[u8]) -> Self {
        Self::new(Arc::new(FixService::from_bytes_or_degraded(source, bytes)))
    }

    /// Replaces the active [`FixService`] and refreshes any catalogue-load diagnostic entry.
    pub fn set_fix_service(&mut self, fix_service: Arc<FixService>) {
        self.fix_service = fix_service;
        self.remove_by_origin(ProblemOrigin::CatalogueLoad);
        self.remove_diagnostics_by_origin(ProblemOrigin::CatalogueLoad);
        self.sync_catalogue_diagnostic();
    }

    /// Shared [`FixService`] used by this panel (reusable by `RESULTS`, `ELTREE`, and `WHY`).
    pub fn fix_service(&self) -> &Arc<FixService> {
        &self.fix_service
    }

    /// Current virtualised scroll offset (0-based index into the sorted problems list).
    pub const fn scroll_offset(&self) -> usize {
        self.scroll_offset
    }

    /// Sets the virtualised scroll offset (clamped safely on render).
    pub fn set_scroll_offset(&mut self, offset: usize) {
        self.scroll_offset = offset;
    }

    /// Maximum rows rendered per frame (clamped to `1..=MAX_VISIBLE_PROBLEMS_CAP`).
    pub const fn max_visible_rows(&self) -> usize {
        self.max_visible_rows
    }

    /// Configures the default per-frame virtualised row cap (`1..=MAX_VISIBLE_PROBLEMS_CAP`).
    pub fn set_max_visible_rows(&mut self, rows: usize) {
        self.max_visible_rows = rows.clamp(1, MAX_VISIBLE_PROBLEMS_CAP);
    }

    /// Total number of active problems.
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Returns `true` when zero problems are present.
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Returns problem counts by severity `(error, warning, stale, info)`.
    pub fn counts_by_severity(&self) -> (usize, usize, usize, usize) {
        let mut err = 0usize;
        let mut warn = 0usize;
        let mut stale = 0usize;
        let mut info = 0usize;
        for p in self.entries.values() {
            match p.severity {
                ProblemSeverity::Error => err += 1,
                ProblemSeverity::Warning => warn += 1,
                ProblemSeverity::Stale => stale += 1,
                ProblemSeverity::Info => info += 1,
            }
        }
        (err, warn, stale, info)
    }

    /// Aggregate stale node/result count (`VIZ.RENDER.SCENE.STALE`).
    pub const fn stale_count(&self) -> usize {
        self.stale_count
    }

    /// Recorded non-fatal diagnostics (including fix-catalogue load errors for `REQ-002` / `AC-2`).
    pub fn diagnostics(&self) -> &[ProblemDiagnostic] {
        &self.diagnostics
    }

    /// Iterates over all problems in deterministic `REQ-004` order:
    /// `(severity, entity, reason_code, message, source, stable_key)`.
    pub fn iter(&self) -> impl DoubleEndedIterator<Item = &Problem> + ExactSizeIterator {
        self.entries.values()
    }

    /// Collects borrowed references to all problems in deterministic `REQ-004` order.
    pub fn problems(&self) -> Vec<&Problem> {
        self.entries.values().collect()
    }

    /// Returns the problem slice currently visible within `[scroll_offset .. scroll_offset + cap]`.
    pub fn visible_problems(&self) -> Vec<&Problem> {
        let (start, count) = self.visible_window(self.max_visible_rows);
        self.entries.values().skip(start).take(count).collect()
    }

    /// Looks up the `index`-th problem in deterministic `REQ-004` order.
    pub fn problem_at(&self, index: usize) -> Option<&Problem> {
        self.entries.values().nth(index)
    }

    /// Looks up a problem by its content-derived [`Problem::stable_key`].
    pub fn problem_by_key(&self, stable_key: &str) -> Option<&Problem> {
        self.by_stable_key.get(stable_key).and_then(|k| self.entries.get(k))
    }

    /// Inserts or updates a [`Problem`] in `O(log N)` while enforcing [`MAX_PROBLEMS`].
    pub fn push_problem(&mut self, problem: Problem) -> Result<String, ProblemsError> {
        self.insert_problem_inner(problem)
    }

    /// Convenience collector for a catalogued state (`NOT_DECIDABLE`, `UEC-0`, `blocked`,
    /// `unresolved`, `lint`) (`REQ-001`, `AC-1`).
    pub fn push_catalogued_state(
        &mut self,
        severity: ProblemSeverity,
        entity: Option<ProblemEntityId>,
        reason_code: ReasonCode,
        state_kind: StateKind,
        message: Option<(MessageId, Args)>,
        context: FixContext,
    ) -> Result<String, ProblemsError> {
        let (msg_id, args) = message.unwrap_or_else(|| {
            (parse_msg_id_const(MSG_PROBLEMS_CATALOGUED_STATE), Args::new().with_text("reason", reason_code.as_str()))
        });
        let problem = Problem::new(
            severity,
            entity,
            reason_code,
            msg_id,
            args,
            ProblemSource::CataloguedState,
            context,
            Some(state_kind),
            true,
        );
        self.insert_problem_inner(problem)
    }

    /// Ingests a [`fid_surface::Envelope`] returned by `ShellBus` (`AC-3`).
    ///
    /// Success outcomes (`Committed`, `Computed`, `DryRun`, `Accepted`, `RequestFiled`) are ignored
    /// and return `Ok(None)`. Failed / cancelled / timeout / not-run / no-reply outcomes produce a
    /// [`ProblemSeverity::Error`] entry with C6-sanitized error details and a normalized 2-segment
    /// [`ReasonCode`] (preserving any valid catalogued `error.details.reason_code`).
    pub fn push_bus_envelope(
        &mut self,
        envelope: &Envelope,
        entity: Option<ProblemEntityId>,
        mut context: FixContext,
    ) -> Result<Option<String>, ProblemsError> {
        let (err_code, raw_detail, details) = match &envelope.outcome {
            Outcome::Committed | Outcome::Computed | Outcome::DryRun | Outcome::Accepted | Outcome::RequestFiled => {
                return Ok(None);
            }
            Outcome::Failed => match &envelope.error {
                Some(body) => (body.code.clone(), body.message.as_str(), body.details.as_ref()),
                None => (ErrorCode::InternalError, "failed without error body", None),
            },
            Outcome::Cancelled => (ErrorCode::Cancelled, "command cancelled", None),
            Outcome::NotRun => (ErrorCode::Timeout, "command did not run", None),
            Outcome::NoReply => (ErrorCode::Timeout, "command produced no reply", None),
            Outcome::Unknown(other) => (ErrorCode::Unknown(other.clone()), other.as_str(), None),
        };

        let reason_code = reason_code_for_bus_error(&err_code, details);
        let derived_entity = entity.or_else(|| {
            let Some(CValue::Obj(map)) = details else {
                return None;
            };
            let CValue::Str(raw) = map.get("entity_id")? else {
                return None;
            };
            ProblemEntityId::from_untrusted(raw)
        });
        if context.entity_id.is_none() {
            if let Some(ent) = &derived_entity {
                context.entity_id = Some(ent.as_str().to_string());
            }
        }
        if context.reason_detail.is_none() && !raw_detail.is_empty() {
            context.reason_detail = Some(raw_detail.to_string());
        }

        let catalogued = !self.fix_service.fixes(reason_code.as_str()).is_empty();
        let args = Args::new()
            .with_text("command", &envelope.command_id)
            .with_text("code", err_code.as_str())
            .with_text("detail", raw_detail);
        let problem = Problem::new(
            ProblemSeverity::Error,
            derived_entity,
            reason_code,
            parse_msg_id_const(MSG_PROBLEMS_BUS_ERROR),
            args,
            ProblemSource::BusError,
            context,
            None,
            catalogued,
        );
        let key = self.insert_problem_inner(problem)?;
        Ok(Some(key))
    }

    /// Synchronizes stale results, `NOT_DECIDABLE` states, kernel errors, and projector failures
    /// from a live [`SceneGraph`] (`VIZ.RENDER.SCENE.STALE`, `AC-3`).
    ///
    /// Replaces prior `SceneGraph`-managed problems cleanly (removing stale rows once elements are
    /// recomputed) while preserving bus errors and explicitly pushed problems. Never exposes hidden
    /// `CONFORMS`/`NONCONFORMS` outcomes on stale nodes (`CONSTITUTION C2`, `D-045`).
    pub fn sync_scene_graph(&mut self, graph: &SceneGraph) {
        self.sync_scene_graph_with_diagnostics(graph, &[]);
    }

    /// Ingests a single [`DisplayStatus`] for `entity` (`VIZ.RENDER.SCENE.STALE`, `C2`).
    ///
    /// - `DisplayStatus::Stale` -> `ProblemSeverity::Stale` (`scene.stale`), never leaking hidden
    ///   `CONFORMS`/`NONCONFORMS` outcomes (`D-045`).
    /// - `DisplayStatus::Kernel(k)` with `NOT_DECIDABLE(reason)` -> `ProblemSeverity::Warning`
    ///   catalogued state (`decide.rule_missing`, `unc.u_missing`, `decide.pdf_unavailable`,
    ///   `decide.label_only`). Decided (`CONFORMS`/`NONCONFORMS`/`INDETERMINATE`) statuses return `Ok(None)`.
    /// - `DisplayStatus::Error(code)` -> `ProblemSeverity::Error` (`scene.<code|kernel_error>`).
    /// - `DisplayStatus::NotEvaluated` -> `Ok(None)`.
    pub fn push_scene_status(
        &mut self,
        entity: SceneEntityId,
        status: &DisplayStatus,
    ) -> Result<Option<String>, ProblemsError> {
        let Some(problem) = problem_from_scene_status(entity, status, ProblemOrigin::Explicit) else {
            return Ok(None);
        };
        let key = self.insert_problem_inner(problem)?;
        if matches!(status, DisplayStatus::Stale { .. }) {
            self.remove_by_origin(ProblemOrigin::AggregateStale);
        }
        Ok(Some(key))
    }

    /// Synchronizes [`SceneGraph`] state together with projection [`SceneDiagnostic`]s
    /// (`NoProjector`, `ProjectorFailed`).
    pub fn sync_scene_graph_with_diagnostics(&mut self, graph: &SceneGraph, diagnostics: &[SceneDiagnostic]) {
        self.remove_by_origin(ProblemOrigin::SceneGraph);
        self.remove_by_origin(ProblemOrigin::AggregateStale);
        self.remove_diagnostics_by_origin(ProblemOrigin::SceneGraph);
        self.stale_count = graph.stale_count();

        let mut seen_proj_err: BTreeSet<(SceneEntityId, &'static str)> = BTreeSet::new();
        for diag in diagnostics {
            if let SceneDiagnostic::ProjectorFailed { entity, error, .. } = diag {
                seen_proj_err.insert((*entity, error.code()));
            }
            let _ = self.push_scene_diagnostic_with_origin(diag, ProblemOrigin::SceneGraph);
        }

        let mut seen_stale: BTreeSet<SceneEntityId> = BTreeSet::new();
        for &entity_uuid in graph.outdated() {
            if seen_stale.insert(entity_uuid) {
                let ent = ProblemEntityId::from(entity_uuid);
                let ent_str = ent.as_str().to_string();
                let problem = Problem::new(
                    ProblemSeverity::Stale,
                    Some(ent),
                    parse_reason_code_const("scene.stale"),
                    parse_msg_id_const(MSG_PROBLEMS_STALE_ENTITY),
                    Args::new().with_text("entity", &ent_str),
                    ProblemSource::Stale,
                    FixContext::new().with_entity_id(ent_str),
                    None,
                    false,
                )
                .with_origin(ProblemOrigin::SceneGraph);
                let _ = self.insert_problem_inner(problem);
            }
        }

        let mut seen_not_decidable: BTreeSet<(SceneEntityId, String)> = BTreeSet::new();
        let mut seen_kernel_err: BTreeSet<(SceneEntityId, String)> = BTreeSet::new();

        for node in graph.nodes() {
            let entity_uuid = node.identity.entity();
            let ent = ProblemEntityId::from(entity_uuid);
            let ent_str = ent.as_str().to_string();

            let should_insert = match &node.status {
                DisplayStatus::Stale { .. } => seen_stale.insert(entity_uuid),
                DisplayStatus::Kernel(k) => {
                    k.outcome.reason().is_some_and(|r| seen_not_decidable.insert((entity_uuid, r.wire().to_string())))
                }
                DisplayStatus::Error(code) => seen_kernel_err.insert((entity_uuid, code.as_str().to_string())),
                DisplayStatus::NotEvaluated => false,
            };
            if should_insert {
                if let Some(problem) = problem_from_scene_status(entity_uuid, &node.status, ProblemOrigin::SceneGraph) {
                    let _ = self.insert_problem_inner(problem);
                }
            }

            if let Some(proj_err) = &node.proj_error {
                if seen_proj_err.insert((entity_uuid, proj_err.code())) {
                    let detail = proj_err.to_string();
                    let problem = Problem::new(
                        ProblemSeverity::Error,
                        Some(ent),
                        parse_reason_code_const("scene.projector_failed"),
                        parse_msg_id_const(MSG_PROBLEMS_DIAGNOSTIC),
                        Args::new().with_text("code", proj_err.code()).with_text("detail", &detail),
                        ProblemSource::Diagnostic,
                        FixContext::new().with_entity_id(ent_str).with_reason_detail(detail),
                        None,
                        false,
                    )
                    .with_origin(ProblemOrigin::SceneGraph);
                    let _ = self.insert_problem_inner(problem);
                }
            }
        }
    }

    /// Updates the aggregate stale count (`VIZ.RENDER.SCENE.STALE`) directly when no per-entity
    /// `SceneGraph` snapshot is supplied.
    pub fn set_stale_count(&mut self, count: usize) {
        self.remove_by_origin(ProblemOrigin::AggregateStale);
        self.stale_count = count;
        let has_entity_stale = self.entries.values().any(|p| p.source == ProblemSource::Stale);
        if count > 0 && !has_entity_stale {
            let count_i64 = i64::try_from(count).unwrap_or(i64::MAX);
            let problem = Problem::new(
                ProblemSeverity::Stale,
                None,
                parse_reason_code_const("scene.stale"),
                parse_msg_id_const(MSG_PROBLEMS_STALE_SUMMARY),
                Args::new().with_ui_number("count", UiNumber::Count(count_i64)),
                ProblemSource::Stale,
                FixContext::new(),
                None,
                false,
            )
            .with_origin(ProblemOrigin::AggregateStale);
            let _ = self.insert_problem_inner(problem);
        }
    }

    /// Ingests a scene projection [`SceneDiagnostic`] (`NoProjector` or `ProjectorFailed`).
    pub fn push_scene_diagnostic(&mut self, diag: &SceneDiagnostic) -> Result<String, ProblemsError> {
        self.push_scene_diagnostic_with_origin(diag, ProblemOrigin::Explicit)
    }

    fn push_scene_diagnostic_with_origin(
        &mut self,
        diag: &SceneDiagnostic,
        origin: ProblemOrigin,
    ) -> Result<String, ProblemsError> {
        let rc = reason_code_for_scene_diagnostic(diag);
        let (severity, entity_uuid, detail) = match diag {
            SceneDiagnostic::NoProjector { entity, kind } => {
                (ProblemSeverity::Warning, *entity, format!("kind={kind}"))
            }
            SceneDiagnostic::ProjectorFailed { entity, kind, error } => {
                (ProblemSeverity::Error, *entity, format!("kind={kind}: {error}"))
            }
        };
        let ent = ProblemEntityId::from(entity_uuid);
        let ent_str = ent.as_str().to_string();
        let pd = ProblemDiagnostic::new(diag.code(), "scene.proj", &detail);
        if origin != ProblemOrigin::SceneGraph || !self.diagnostics.contains(&pd) {
            self.record_diagnostic_with_origin(pd, origin);
        }
        let problem = Problem::new(
            severity,
            Some(ent),
            rc,
            parse_msg_id_const(MSG_PROBLEMS_DIAGNOSTIC),
            Args::new().with_text("code", diag.code()).with_text("detail", &detail),
            ProblemSource::Diagnostic,
            FixContext::new().with_entity_id(ent_str).with_reason_detail(detail),
            None,
            false,
        )
        .with_origin(origin);
        self.insert_problem_inner(problem)
    }

    /// Ingests a localization [`L10nDiagnostic`] as an informational diagnostic problem.
    pub fn push_l10n_diagnostic(&mut self, diag: &L10nDiagnostic) -> Result<String, ProblemsError> {
        let detail = diag.to_string();
        self.record_diagnostic(ProblemDiagnostic::new(&diag.code, "l10n", &detail));
        let rc = normalize_domain_reason_code("l10n", &diag.code, "l10n.diagnostic");
        let problem = Problem::new(
            ProblemSeverity::Info,
            None,
            rc,
            parse_msg_id_const(MSG_PROBLEMS_DIAGNOSTIC),
            Args::new().with_text("code", &diag.code).with_text("detail", &detail),
            ProblemSource::Diagnostic,
            FixContext::new().with_reason_detail(detail),
            None,
            false,
        );
        self.insert_problem_inner(problem)
    }

    /// Ingests an accessibility [`AxDiagnostic`] as a warning diagnostic problem.
    pub fn push_ax_diagnostic(&mut self, diag: &AxDiagnostic) -> Result<String, ProblemsError> {
        let (code, detail) = match diag {
            AxDiagnostic::DuplicateWidgetId { original, assigned, occurrence, panel_id } => (
                "DuplicateWidgetId",
                format!("panel={panel_id} original={original} assigned={} occurrence={occurrence}", assigned.as_str()),
            ),
            AxDiagnostic::EmptyAccessibleName { id, role } => {
                ("EmptyAccessibleName", format!("id={} role={}", id.as_str(), role.as_str()))
            }
            AxDiagnostic::InvalidBounds { id, detail } => ("InvalidBounds", format!("id={} {detail}", id.as_str())),
        };
        self.record_diagnostic(ProblemDiagnostic::new(code, "a11y", &detail));
        let rc = normalize_domain_reason_code("a11y", code, "a11y.diagnostic");
        let problem = Problem::new(
            ProblemSeverity::Warning,
            None,
            rc,
            parse_msg_id_const(MSG_PROBLEMS_DIAGNOSTIC),
            Args::new().with_text("code", code).with_text("detail", &detail),
            ProblemSource::Diagnostic,
            FixContext::new().with_reason_detail(detail),
            None,
            false,
        );
        self.insert_problem_inner(problem)
    }

    /// Ingests a [`ThemeDiagnostic`] as a warning diagnostic problem.
    pub fn push_theme_diagnostic(&mut self, diag: &ThemeDiagnostic) -> Result<String, ProblemsError> {
        let detail = diag.to_string();
        self.record_diagnostic(ProblemDiagnostic::new(&diag.code, "theme", &detail));
        let rc = normalize_domain_reason_code("theme", &diag.code, "theme.diagnostic");
        let problem = Problem::new(
            ProblemSeverity::Warning,
            None,
            rc,
            parse_msg_id_const(MSG_PROBLEMS_DIAGNOSTIC),
            Args::new().with_text("code", &diag.code).with_text("detail", &detail),
            ProblemSource::Diagnostic,
            FixContext::new().with_reason_detail(detail),
            None,
            false,
        );
        self.insert_problem_inner(problem)
    }

    /// Ingests a generic [`ProblemDiagnostic`] at the specified `severity` and optional `entity`.
    pub fn push_diagnostic(
        &mut self,
        severity: ProblemSeverity,
        entity: Option<ProblemEntityId>,
        diag: ProblemDiagnostic,
    ) -> Result<String, ProblemsError> {
        let rc = normalize_domain_reason_code("diag", &diag.code, "diag.general");
        let code = diag.code.clone();
        let detail = diag.detail.clone();
        self.record_diagnostic(diag);
        let mut ctx = FixContext::new().with_reason_detail(&detail);
        if let Some(ent) = &entity {
            ctx.entity_id = Some(ent.as_str().to_string());
        }
        let problem = Problem::new(
            severity,
            entity,
            rc,
            parse_msg_id_const(MSG_PROBLEMS_DIAGNOSTIC),
            Args::new().with_text("code", code).with_text("detail", detail),
            ProblemSource::Diagnostic,
            ctx,
            None,
            false,
        );
        self.insert_problem_inner(problem)
    }

    /// Removes all problems belonging to `source`.
    pub fn clear_source(&mut self, source: ProblemSource) {
        let keys_to_remove: Vec<ProblemOrderKey> =
            self.entries.iter().filter(|(_, p)| p.source == source).map(|(k, _)| k.clone()).collect();
        for key in keys_to_remove {
            if let Some(removed) = self.entries.remove(&key) {
                self.by_stable_key.remove(&removed.stable_key);
            }
        }
        if source == ProblemSource::Stale {
            self.stale_count = 0;
        }
    }

    /// Removes all problems (re-attaching any active degraded fix-catalogue diagnostic).
    pub fn clear_all(&mut self) {
        self.entries.clear();
        self.by_stable_key.clear();
        self.stale_count = 0;
        self.scroll_offset = 0;
        self.sync_catalogue_diagnostic();
    }

    /// Resolves all catalogued fix actions for the `problem_index`-th problem in sorted order.
    pub fn fixes_for_problem(&self, problem_index: usize) -> Result<FixResolution, ProblemsError> {
        let problem = self.problem_at(problem_index).ok_or(ProblemsError::UnknownProblem(problem_index))?;
        Ok(self.fix_service.resolve_fixes(problem.reason_code.as_str(), &problem.context))
    }

    /// Resolves all catalogued fix actions for the `problem_index`-th problem with principal policy.
    pub fn fixes_for_problem_with_principal(
        &self,
        problem_index: usize,
        palette_index: Option<&PaletteIndex>,
        manifest: Option<&Projection>,
        principal: PrincipalKind,
    ) -> Result<FixResolution, ProblemsError> {
        let problem = self.problem_at(problem_index).ok_or(ProblemsError::UnknownProblem(problem_index))?;
        Ok(self.fix_service.resolve_fixes_for_principal(
            problem.reason_code.as_str(),
            &problem.context,
            palette_index,
            manifest,
            principal,
        ))
    }

    /// Activates the `fix_index`-th catalogued fix action of the `problem_index`-th sorted problem
    /// strictly via [`ShellBus::submit`] or `FixActivation::OpenForm` (`REQ-001`, `C3`).
    pub fn activate_fix(
        &self,
        problem_index: usize,
        fix_index: usize,
        palette_index: Option<&PaletteIndex>,
        precond_eval: Option<&dyn PreconditionEvaluator>,
        ui_text: &dyn UiText,
        bus: &mut ShellBus,
    ) -> Result<FixActivation, ProblemsError> {
        let resolution =
            self.fixes_for_problem_with_principal(problem_index, palette_index, bus.manifest(), bus.principal_kind())?;
        let resolved =
            resolution.actions.get(fix_index).ok_or(ProblemsError::UnknownFix { problem_index, fix_index })?;
        Ok(FixService::execute_fix(resolved, palette_index, precond_eval, ui_text, bus))
    }

    /// Activates the `fix_index`-th catalogued fix action of a problem addressed by its content-
    /// derived [`Problem::stable_key`].
    pub fn activate_fix_by_key(
        &self,
        stable_key: &str,
        fix_index: usize,
        palette_index: Option<&PaletteIndex>,
        precond_eval: Option<&dyn PreconditionEvaluator>,
        ui_text: &dyn UiText,
        bus: &mut ShellBus,
    ) -> Result<FixActivation, ProblemsError> {
        let Some(order_key) = self.by_stable_key.get(stable_key) else {
            return Err(ProblemsError::UnknownProblemKey(sanitize_untrusted_text(stable_key)));
        };
        let Some(problem) = self.entries.get(order_key) else {
            return Err(ProblemsError::UnknownProblemKey(sanitize_untrusted_text(stable_key)));
        };
        let resolution = self.fix_service.resolve_fixes_for_principal(
            problem.reason_code.as_str(),
            &problem.context,
            palette_index,
            bus.manifest(),
            bus.principal_kind(),
        );
        let Some(resolved) = resolution.actions.get(fix_index) else {
            let problem_index = self.entries.keys().position(|k| k == order_key).unwrap_or(0);
            return Err(ProblemsError::UnknownFix { problem_index, fix_index });
        };
        Ok(FixService::execute_fix(resolved, palette_index, precond_eval, ui_text, bus))
    }

    /// Renders the problems panel through [`PanelUi`] using [`Self::max_visible_rows`].
    pub fn render_ui(&self, ui: &mut PanelUi) {
        self.render_ui_capped(ui, self.max_visible_rows);
    }

    /// Renders the problems panel through [`PanelUi`], virtualised to
    /// `max_visible_rows.clamp(1, MAX_VISIBLE_PROBLEMS_CAP)` rows (`REQ-001`..`REQ-004`,
    /// `10^4` problems `< 5 ms/frame`).
    pub fn render_ui_capped(&self, ui: &mut PanelUi, max_visible_rows: usize) {
        let title_msg = parse_msg_id_const(MSG_PROBLEMS_TITLE);
        let summary_msg = parse_msg_id_const(MSG_PROBLEMS_SUMMARY);
        let list_msg = parse_msg_id_const(MSG_PROBLEMS_LIST);
        let empty_msg = parse_msg_id_const(MSG_PROBLEMS_EMPTY);
        let no_fix_msg = parse_msg_id_const(MSG_PROBLEMS_NO_FIX);
        let row_entity_msg = parse_msg_id_const(MSG_PROBLEMS_ROW_ENTITY);

        ui.heading("title", title_msg, None);

        let total = self.entries.len();
        let total_i64 = i64::try_from(total).unwrap_or(i64::MAX);
        let summary_args = Args::new().with_ui_number("count", UiNumber::Count(total_i64));
        let summary_lbl = ui.message(&summary_msg, &summary_args);
        ui.ax_live_status("summary", summary_lbl, LiveRegion::Polite);

        if let Some(diag) = self.fix_service.load_diagnostic() {
            let cat_err_msg = parse_msg_id_const(MSG_PROBLEMS_CATALOGUE_LOAD_ERROR);
            let cat_err_args = Args::new().with_text("code", &diag.code).with_text("detail", &diag.detail);
            let cat_err_lbl = ui.message(&cat_err_msg, &cat_err_args);
            ui.text("catalogue_degraded", cat_err_lbl, UiStyleToken::StatusNonconforms, UiStyleToken::SurfaceRaised);
        }

        if total == 0 {
            ui.text("empty", empty_msg, UiStyleToken::TextSecondary, UiStyleToken::SurfaceRaised);
            return;
        }

        let (start, count) = self.visible_window(max_visible_rows);
        let list_state = format!("total={total}, offset={start}, visible={count}");

        ui.ax_list("items", list_msg, &list_state, |list| {
            for problem in self.entries.values().skip(start).take(count) {
                let row_label = list.message(&problem.message, &problem.args);
                let fixes = self.fix_service.fixes(problem.reason_code.as_str());
                let is_catalogued = problem.catalogued || !fixes.is_empty();
                let sev_msg = parse_msg_id_const(problem.severity.message_key());

                if is_catalogued {
                    list.ax_catalogued_state(
                        problem.stable_key(),
                        row_label.clone(),
                        problem.reason_code.clone(),
                        problem.entity.as_ref().map(ProblemEntityId::as_str),
                        Some(problem.message.clone()),
                        |row| {
                            row.ax_status_chip(
                                "severity",
                                problem.severity.glyph(),
                                sev_msg.clone(),
                                problem.severity.style_token(),
                                UiStyleToken::SurfaceRaised,
                                Some(sev_msg),
                                None,
                            );
                            if let Some(entity) = &problem.entity {
                                let ent_args = Args::new().with_text("entity", entity.as_str());
                                let ent_lbl = row.message(&row_entity_msg, &ent_args);
                                row.text("entity", ent_lbl, UiStyleToken::TextSecondary, UiStyleToken::SurfaceRaised);
                            }
                            row.text("message", row_label, UiStyleToken::TextPrimary, UiStyleToken::SurfaceRaised);
                            if fixes.is_empty() {
                                row.text(
                                    "no_fix",
                                    no_fix_msg.clone(),
                                    UiStyleToken::TextMuted,
                                    UiStyleToken::SurfaceRaised,
                                );
                            } else {
                                for (fix_idx, fix) in fixes.iter().enumerate() {
                                    let fix_key = fix_button_key(fix_idx, &fix.command);
                                    row.ax_action(&fix_key, fix.label_key.clone(), fix.command.clone(), "enabled");
                                }
                            }
                        },
                    );
                } else {
                    list.with_scope(problem.stable_key(), |scoped| {
                        scoped.ax_group("row", row_label.clone(), problem.severity.as_str(), |row| {
                            row.ax_status_chip(
                                "severity",
                                problem.severity.glyph(),
                                sev_msg.clone(),
                                problem.severity.style_token(),
                                UiStyleToken::SurfaceRaised,
                                Some(sev_msg),
                                None,
                            );
                            if let Some(entity) = &problem.entity {
                                let ent_args = Args::new().with_text("entity", entity.as_str());
                                let ent_lbl = row.message(&row_entity_msg, &ent_args);
                                row.text("entity", ent_lbl, UiStyleToken::TextSecondary, UiStyleToken::SurfaceRaised);
                            }
                            row.text("message", row_label, UiStyleToken::TextPrimary, UiStyleToken::SurfaceRaised);
                            if self.fix_service.is_degraded() {
                                row.text(
                                    "no_fix",
                                    no_fix_msg.clone(),
                                    UiStyleToken::TextMuted,
                                    UiStyleToken::SurfaceRaised,
                                );
                            }
                        });
                    });
                }
            }
        });
    }

    /// Creates an opt-in registerable [`PanelDecl`] (`viz.problems`) backed by a shared
    /// [`ProblemsPanel`] without modifying [`crate::dock::DockHost::register_demo_panels`].
    pub fn panel_decl(panel: Arc<Mutex<ProblemsPanel>>) -> Result<PanelDecl, DockError> {
        Ok(PanelDecl {
            id: PanelId::parse(PROBLEMS_PANEL_ID)?,
            owning_crate: "fid-shell".to_string(),
            title: MessageId::parse(MSG_PROBLEMS_TITLE)?,
            default_area: DockArea::Bottom,
            is_viewport: false,
            redact_in_capture: false,
            render: Box::new(move |ui| {
                let guard = panel.lock().unwrap_or_else(PoisonError::into_inner);
                guard.render_ui(ui);
            }),
        })
    }

    /// Creates an opt-in registerable [`PanelDecl`] (`viz.problems`) with an explicit per-frame
    /// virtualised row cap (`max_visible_rows.clamp(1, MAX_VISIBLE_PROBLEMS_CAP)`).
    pub fn panel_decl_capped(
        panel: Arc<Mutex<ProblemsPanel>>,
        max_visible_rows: usize,
    ) -> Result<PanelDecl, DockError> {
        let cap = max_visible_rows.clamp(1, MAX_VISIBLE_PROBLEMS_CAP);
        Ok(PanelDecl {
            id: PanelId::parse(PROBLEMS_PANEL_ID)?,
            owning_crate: "fid-shell".to_string(),
            title: MessageId::parse(MSG_PROBLEMS_TITLE)?,
            default_area: DockArea::Bottom,
            is_viewport: false,
            redact_in_capture: false,
            render: Box::new(move |ui| {
                let guard = panel.lock().unwrap_or_else(PoisonError::into_inner);
                guard.render_ui_capped(ui, cap);
            }),
        })
    }

    fn visible_window(&self, requested_cap: usize) -> (usize, usize) {
        let total = self.entries.len();
        if total == 0 {
            return (0, 0);
        }
        let cap = requested_cap.clamp(1, MAX_VISIBLE_PROBLEMS_CAP);
        if total <= cap {
            return (0, total);
        }
        let max_start = total.saturating_sub(cap);
        let start = self.scroll_offset.min(max_start);
        (start, cap.min(total.saturating_sub(start)))
    }

    fn sync_catalogue_diagnostic(&mut self) {
        if let Some(diag) = self.fix_service.load_diagnostic().cloned() {
            if !self.diagnostics.contains(&diag) {
                self.record_diagnostic_with_origin(diag.clone(), ProblemOrigin::CatalogueLoad);
            }
            let rc = reason_code_for_fix_code_str(&diag.code);
            let problem = Problem::new(
                ProblemSeverity::Error,
                None,
                rc,
                parse_msg_id_const(MSG_PROBLEMS_CATALOGUE_LOAD_ERROR),
                Args::new().with_text("code", &diag.code).with_text("detail", &diag.detail),
                ProblemSource::Diagnostic,
                FixContext::new().with_reason_detail(diag.detail),
                None,
                false,
            )
            .with_origin(ProblemOrigin::CatalogueLoad);
            let _ = self.insert_problem_inner(problem);
        }
    }

    fn record_diagnostic(&mut self, diag: ProblemDiagnostic) {
        self.record_diagnostic_with_origin(diag, ProblemOrigin::Explicit);
    }

    fn record_diagnostic_with_origin(&mut self, diag: ProblemDiagnostic, origin: ProblemOrigin) {
        if self.diagnostics.len() >= MAX_PROBLEM_DIAGNOSTICS {
            let excess = self.diagnostics.len() + 1 - MAX_PROBLEM_DIAGNOSTICS;
            self.diagnostics.drain(0..excess);
            let origin_excess = excess.min(self.diagnostic_origins.len());
            self.diagnostic_origins.drain(0..origin_excess);
        }
        self.diagnostics.push(diag);
        self.diagnostic_origins.push(origin);
    }

    fn remove_diagnostics_by_origin(&mut self, origin: ProblemOrigin) {
        let mut kept_diags = Vec::with_capacity(self.diagnostics.len());
        let mut kept_origins = Vec::with_capacity(self.diagnostic_origins.len());
        for (diag, orig) in self.diagnostics.drain(..).zip(self.diagnostic_origins.drain(..)) {
            if orig != origin {
                kept_diags.push(diag);
                kept_origins.push(orig);
            }
        }
        self.diagnostics = kept_diags;
        self.diagnostic_origins = kept_origins;
    }

    fn remove_by_origin(&mut self, origin: ProblemOrigin) {
        let keys: Vec<ProblemOrderKey> =
            self.entries.iter().filter(|(_, p)| p.origin == origin).map(|(k, _)| k.clone()).collect();
        for key in keys {
            if let Some(removed) = self.entries.remove(&key) {
                self.by_stable_key.remove(&removed.stable_key);
            }
        }
    }

    fn insert_problem_inner(&mut self, mut problem: Problem) -> Result<String, ProblemsError> {
        if let Some(existing_order_key) = self.by_stable_key.get(&problem.stable_key).cloned() {
            if let Some(existing) = self.entries.get(&existing_order_key) {
                let same_content = existing.severity == problem.severity
                    && existing.entity == problem.entity
                    && existing.reason_code == problem.reason_code
                    && existing.message == problem.message
                    && args_canonical_eq(&existing.args, &problem.args)
                    && existing.source == problem.source
                    && existing.context == problem.context
                    && existing.state_kind == problem.state_kind;
                if same_content {
                    // Idempotent update in place (prevents duplicate widget IDs), preserving
                    // Explicit origin so explicitly pushed diagnostics survive subsequent scene
                    // graph sync cycles.
                    if existing.origin == ProblemOrigin::Explicit {
                        problem.origin = ProblemOrigin::Explicit;
                    }
                    let key = problem.stable_key.clone();
                    self.entries.insert(existing_order_key, problem);
                    return Ok(key);
                }
                // Hash prefix collision between two distinct problems: extend to 128-bit hex key.
                problem = problem.with_extended_stable_key();
            }
        }

        if self.entries.len() >= MAX_PROBLEMS {
            let count = self.entries.len().saturating_add(1);
            self.record_diagnostic(ProblemDiagnostic::new(
                "TooManyProblems",
                PROBLEMS_PANEL_ID,
                format!("problem count {count} exceeds limit {MAX_PROBLEMS}"),
            ));
            return Err(ProblemsError::TooManyProblems { count, limit: MAX_PROBLEMS });
        }

        let stable_key = problem.stable_key.clone();
        let order_key = problem.order_key();
        self.by_stable_key.insert(stable_key.clone(), order_key.clone());
        self.entries.insert(order_key, problem);
        Ok(stable_key)
    }
}

fn problem_from_scene_status(
    entity_uuid: SceneEntityId,
    status: &DisplayStatus,
    origin: ProblemOrigin,
) -> Option<Problem> {
    let ent = ProblemEntityId::from(entity_uuid);
    let ent_str = ent.as_str().to_string();
    match status {
        DisplayStatus::Stale { .. } => Some(
            Problem::new(
                ProblemSeverity::Stale,
                Some(ent),
                parse_reason_code_const("scene.stale"),
                parse_msg_id_const(MSG_PROBLEMS_STALE_ENTITY),
                Args::new().with_text("entity", &ent_str),
                ProblemSource::Stale,
                FixContext::new().with_entity_id(ent_str),
                None,
                false,
            )
            .with_origin(origin),
        ),
        DisplayStatus::Kernel(k) => {
            let reason = k.outcome.reason()?;
            let rc = reason_code_for_not_decidable(reason.wire());
            let ctx = FixContext::new().with_entity_id(ent_str.clone()).with_characteristic_id(ent_str);
            Some(
                Problem::new(
                    ProblemSeverity::Warning,
                    Some(ent),
                    rc.clone(),
                    parse_msg_id_const(MSG_PROBLEMS_CATALOGUED_STATE),
                    Args::new().with_text("reason", rc.as_str()),
                    ProblemSource::CataloguedState,
                    ctx,
                    Some(StateKind::NotDecidable),
                    true,
                )
                .with_origin(origin),
            )
        }
        DisplayStatus::Error(code) => {
            let rc = reason_code_for_scene_status_error(code);
            Some(
                Problem::new(
                    ProblemSeverity::Error,
                    Some(ent),
                    rc,
                    parse_msg_id_const(MSG_PROBLEMS_KERNEL_ERROR),
                    Args::new().with_text("code", code.as_str()),
                    ProblemSource::Diagnostic,
                    FixContext::new().with_entity_id(ent_str).with_reason_detail(code.as_str()),
                    None,
                    false,
                )
                .with_origin(origin),
            )
        }
        DisplayStatus::NotEvaluated => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn placeholder_substitution_is_single_pass_and_handles_embedded_and_list_args(
    ) -> Result<(), Box<dyn std::error::Error>> {
        let action = FixAction {
            command: CommandId::parse("unc.bind_instrument_model@1")?,
            args: BTreeMap::from([
                ("target".to_string(), ArgTemplate::Scalar("project:${project_id}".to_string())),
                ("detail".to_string(), ArgTemplate::Scalar("${reason_detail}".to_string())),
                ("chars".to_string(), ArgTemplate::List(vec!["${characteristic_id}".to_string()])),
            ]),
            label_key: parse_msg_id_const("fix.unc.instrument_missing.bind_instrument_model"),
            raw_label_key: "fix.unc.instrument_missing.bind_instrument_model".to_string(),
            state_kind: StateKind::Uec0,
            owner: "UNC.UEC.EXPL".to_string(),
        };

        // Injection test: reason_detail contains "${project_id}" which MUST remain literal!
        let ctx = FixContext::new()
            .with_project_id("prj-42")
            .with_reason_detail("${project_id}")
            .with_characteristic_id("char-7");
        let resolved = FixService::resolve_action(&action, &ctx);
        assert!(!resolved.incomplete_args);
        assert_eq!(resolved.args.get("target"), Some(&CValue::Str("project:prj-42".to_string())));
        assert_eq!(resolved.args.get("detail"), Some(&CValue::Str("${project_id}".to_string())));
        assert_eq!(resolved.args.get("chars"), Some(&CValue::Arr(vec![CValue::Str("char-7".to_string())])));

        // Missing characteristic_id omits ONLY "chars" and marks incomplete_args = true.
        let partial_ctx = FixContext::new().with_project_id("prj-42").with_reason_detail("missing");
        let partial = FixService::resolve_action(&action, &partial_ctx);
        assert!(partial.incomplete_args);
        assert_eq!(partial.omitted_args, vec!["chars".to_string()]);
        assert!(partial.args.contains_key("target"));
        assert!(!partial.args.contains_key("chars"));
        Ok(())
    }

    #[test]
    fn label_key_normalization_accepts_dotted_single_and_oversized_keys() {
        assert_eq!(
            normalize_fix_label_key("fix.decide.rule_missing.bind_rule").as_str(),
            "fix.decide.rule_missing.bind_rule"
        );
        assert_eq!(normalize_fix_label_key("bind_rule").as_str(), "fix.bind_rule");
        let too_long = format!("fix.{}", "a".repeat(140));
        assert_eq!(normalize_fix_label_key(&too_long).as_str(), MSG_PROBLEMS_FIX_RUN_FALLBACK);
    }

    #[test]
    fn reason_code_normalization_covers_all_non_catalogued_sources() {
        assert_eq!(reason_code_for_not_decidable("rule_missing").as_str(), "decide.rule_missing");
        assert_eq!(reason_code_for_not_decidable("u_missing").as_str(), "unc.u_missing");
        assert_eq!(reason_code_for_not_decidable("pdf_unavailable").as_str(), "decide.pdf_unavailable");
        assert_eq!(reason_code_for_not_decidable("label_only").as_str(), "decide.label_only");

        assert_eq!(reason_code_for_bus_error(&ErrorCode::ValidationError, None).as_str(), "bus.validation_error");
        let details =
            CValue::Obj(BTreeMap::from([("reason_code".to_string(), CValue::Str("decide.rule_missing".to_string()))]));
        assert_eq!(
            reason_code_for_bus_error(&ErrorCode::PreconditionFailed, Some(&details)).as_str(),
            "decide.rule_missing"
        );
        assert_eq!(
            reason_code_for_bus_error(&ErrorCode::Unknown("!!!".to_string()), None).as_str(),
            "bus.unknown_error"
        );
        assert_eq!(reason_code_for_fix_error(&FixError::Dup("a.b".to_string())).as_str(), "fixes.catalogue_duplicate");
    }

    #[test]
    fn all_static_msg_id_constants_parse_cleanly() {
        for key in [
            MSG_PROBLEMS_TITLE,
            MSG_PROBLEMS_LIST,
            MSG_PROBLEMS_EMPTY,
            MSG_PROBLEMS_SUMMARY,
            MSG_PROBLEMS_CATALOGUE_LOAD_ERROR,
            MSG_PROBLEMS_NO_FIX,
            MSG_PROBLEMS_FIX_RUN_FALLBACK,
            MSG_PROBLEMS_BUS_ERROR,
            MSG_PROBLEMS_CATALOGUED_STATE,
            MSG_PROBLEMS_DIAGNOSTIC,
            MSG_PROBLEMS_KERNEL_ERROR,
            MSG_PROBLEMS_STALE_ENTITY,
            MSG_PROBLEMS_STALE_SUMMARY,
            MSG_PROBLEMS_ROW_ENTITY,
            MSG_PROBLEMS_SEV_ERROR,
            MSG_PROBLEMS_SEV_WARNING,
            MSG_PROBLEMS_SEV_STALE,
            MSG_PROBLEMS_SEV_INFO,
            MSG_PALETTE_PRECOND_ERR,
        ] {
            assert!(MessageId::parse(key).is_ok(), "invalid static MessageId constant {key:?}");
        }
    }

    #[test]
    fn all_static_reason_code_constants_parse_cleanly() {
        for code in [
            "a.b",
            "a11y.diagnostic",
            "bus.unknown_error",
            "decide.label_only",
            "decide.not_decidable",
            "decide.pdf_unavailable",
            "decide.rule_missing",
            "diag.general",
            "fixes.catalogue_duplicate",
            "fixes.catalogue_error",
            "fixes.catalogue_io",
            "fixes.catalogue_placeholder",
            "fixes.catalogue_schema",
            "fixes.catalogue_size",
            "l10n.diagnostic",
            "problems.unknown",
            "scene.kernel_error",
            "scene.no_projector",
            "scene.projector_failed",
            "scene.stale",
            "theme.diagnostic",
            "unc.u_missing",
        ] {
            assert!(ReasonCode::parse(code).is_ok(), "invalid static ReasonCode constant {code:?}");
        }
    }
}
