//! Command palette search, enabled-state gating, local recency, `ShellBus` execution, and
//! accessible rendering (`VIZ.SHELL.PALETTE.SEARCH`, `REQ-001`..`REQ-006`, `AC-1`..`AC-5`).
//!
//! # Architectural Isolation (`[surfaces]` / `CORE.BUS.LINT`)
//!
//! `fid-shell` is in `[surfaces]` (`lint-allowlist.toml`) and therefore never links `[core]`
//! crates such as `fid-registry`, `fid-bus`, or `fid-store`. Instead:
//! - Canonical `CORE.REG.MAN` manifests are validated through [`fid_surface::project`] plus
//!   bounded [`fid_canon::parse_with_limits`].
//! - FPL precondition evaluation (`CORE.REG.DEF.PRED`) crosses the core-free
//!   [`PreconditionEvaluator`] trait, implemented over live `fid_registry::pred` in non-surface
//!   `viewer`-layer `fid-view-cmd::palette`.
//! - Command execution goes exclusively through [`ShellBus::submit`] (`REQ-004`, `C3`).
//! - Local recency persistence is standalone user-profile UI state (`fid.palette.recency` v1,
//!   command IDs only — never a `CORE.STO.SET` setting, never in the project database, zero
//!   network access `C7`).

use crate::a11y::{AxPositionMeta, LiveRegion, ReasonCode};
use crate::bus::ShellBus;
use crate::error::{DockError, PaletteError};
use crate::panel::{sanitize_untrusted_text, DockArea, MessageId, PanelDecl, PanelId, PanelUi, UiStyleToken};
use crate::theme::{
    Args, Catalog, CatalogEntry, LanguageTag, LocalizedText, MotionPolicy, PanelTransition, ThemeTokens, UiNumber,
    UiText,
};
use fid_canon::{parse_with_limits, to_canonical_bytes, CValue};
use fid_surface::{project, Envelope, Outcome, Projection, SurfaceProjection};
use fid_types::{CommandId, CommandName, Digest, SideEffect};
use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read as _, Write as _};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering as AtomicOrdering};
use std::sync::{Arc, Mutex, PoisonError};

// ------------------------------------------------------------------ Constants & Hard Bounds

/// Stable panel identifier for the command palette (`VIZ.SHELL.PALETTE.SEARCH`).
pub const PALETTE_PANEL_ID: &str = "viz.palette";
/// Standalone user-profile recency file format identifier (`NODE.md` Design).
pub const RECENCY_FORMAT_ID: &str = "fid.palette.recency";
/// Current schema version of the standalone recency file.
pub const RECENCY_FORMAT_VERSION: u32 = 1;

/// Maximum canonical manifest size accepted (`fid-canon` 64 MiB limit).
pub const MAX_MANIFEST_BYTES: usize = fid_canon::MAX_INPUT_BYTES;
/// Maximum JSON nesting depth accepted for manifests.
pub const MAX_MANIFEST_DEPTH: usize = 64;
/// Maximum commands accepted in one palette manifest (`CORE.REG.MAN` `MAX_COMMANDS`).
pub const MAX_MANIFEST_COMMANDS: usize = 50_000;
/// Maximum preconditions accepted per command definition.
pub const MAX_PRECONDITIONS_PER_COMMAND: usize = 64;
/// Maximum `x-ui.synonyms` strings retained per command.
pub const MAX_SYNONYMS_PER_COMMAND: usize = 32;
/// Maximum step bound permitted by `CORE.REG.DEF.FIELD` declarations.
const MAX_DECLARED_PRECONDITION_BOUND: u32 = 1_000_000;
/// Maximum byte length of a single FPL expression string (`CORE.REG.DEF.PRED` `MAX_SRC_BYTES`).
const MAX_PRECONDITION_EXPR_BYTES: usize = 4_096;

/// Maximum UTF-8 byte length of a palette search query.
pub const MAX_QUERY_BYTES: usize = 256;
/// Maximum Unicode scalar values retained in a palette search query.
pub const MAX_QUERY_CHARS: usize = 128;
/// Maximum whitespace-delimited query tokens evaluated per keystroke.
pub const MAX_QUERY_TOKENS: usize = 16;
/// Maximum Unicode scalar values indexed per command text field.
pub const MAX_CANDIDATE_TEXT_CHARS: usize = 256;

/// Maximum distinct command IDs persisted in the local recency list.
pub const MAX_RECENCY_ENTRIES: usize = 256;
/// Maximum byte length of a recency JSON file on disk (64 KiB).
pub const MAX_RECENCY_FILE_BYTES: usize = 64 * 1024;
/// Maximum JSON nesting depth accepted for a recency file.
pub const MAX_RECENCY_DEPTH: usize = 4;

/// Default visible rows rendered in one headless/UI palette frame.
pub const DEFAULT_MAX_VISIBLE_ROWS: usize = 12;
/// Hard ceiling on rendered rows per frame (protects headless canvas bounds `MAX_VIEWPORT_DIM`).
pub const MAX_VISIBLE_ROWS_CAP: usize = 200;

const MSG_PALETTE_TITLE: &str = "panel.viz.palette.title";
const MSG_PALETTE_SEARCH: &str = "panel.viz.palette.search_label";
const MSG_PALETTE_COMMANDS: &str = "panel.viz.palette.commands";
const MSG_PALETTE_NO_MATCHES: &str = "panel.viz.palette.no_matches";
const MSG_PALETTE_MATCHES: &str = "palette.status.matches";
const MSG_PALETTE_DISABLED: &str = "palette.status.disabled";
const MSG_PALETTE_PRECOND_ERR: &str = "palette.error.precondition";

const WEIGHT_LOCALIZED_TITLE: i64 = 1_200;
const WEIGHT_LOCALIZED_COMPACT: i64 = 1_150;
const WEIGHT_ENGLISH_TITLE: i64 = 1_100;
const WEIGHT_ENGLISH_COMPACT: i64 = 1_050;
const WEIGHT_VERB: i64 = 1_050;
const WEIGHT_VERB_COMPACT: i64 = 1_000;
const WEIGHT_NAME: i64 = 1_000;
const WEIGHT_ID: i64 = 950;
const WEIGHT_ALIAS: i64 = 850;
const WEIGHT_DESCRIPTION: i64 = 200;

// ------------------------------------------------------------------ Context Generation & Scope

/// Monotonic context generation counter used to memoise FPL precondition verdicts across
/// repeated keystrokes without redundant evaluator calls (`REQ-002`, `REQ-005`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub struct ContextGeneration(pub u64);

impl ContextGeneration {
    /// Creates a generation token.
    pub const fn new(value: u64) -> Self {
        Self(value)
    }

    /// Raw numeric generation value.
    pub const fn get(self) -> u64 {
        self.0
    }

    /// Returns the next generation value (`wrapping_add(1)`).
    pub const fn next(self) -> Self {
        Self(self.0.wrapping_add(1))
    }
}

/// App-level command visibility policy derived from `ECO.APPS.MANIFEST` (`REQ-001`, `AC-1`).
///
/// A command is GUI-visible iff:
/// 1. Its namespace (prefix before the first `.` in `command.name()`) is in [`Self::namespaces`];
/// 2. Its `exposure` includes `"gui"` (excludes commands projected `never` for GUI use);
/// 3. Its `lifecycle.state` is `"active"`, or `"deprecated"` when [`Self::include_deprecated`] is
///    `true` (always excludes `"hidden"`, `"removed"`, and unknown states);
/// 4. Its [`SideEffect`] class is NOT in [`Self::forbidden_classes`].
///
/// Note: `mcp_projection == "never"` (e.g. `M1`, `S1`, `A0`) does **not** hide a command from
/// the GUI palette when `"gui"` is in `exposure` and the class is not forbidden (`UX.COMP.CMD`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PaletteScope {
    pub namespaces: BTreeSet<String>,
    pub forbidden_classes: BTreeSet<SideEffect>,
    pub include_deprecated: bool,
    /// Also lists commands declared for the command line only. For a host whose bus port is a
    /// command-line one (`fid-desktop`): the bus gives it exactly those commands.
    pub include_cli: bool,
}

impl PaletteScope {
    /// Creates a scope enabling the given namespaces with `include_deprecated = true` and no
    /// forbidden classes.
    pub fn for_namespaces<I, S>(namespaces: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        Self {
            namespaces: namespaces.into_iter().map(Into::into).collect(),
            forbidden_classes: BTreeSet::new(),
            include_deprecated: true,
            include_cli: false,
        }
    }

    /// Sets whether commands declared for the command line only are listed (default: `false`).
    pub const fn with_include_cli(mut self, include_cli: bool) -> Self {
        self.include_cli = include_cli;
        self
    }

    /// Replaces the forbidden side-effect class set (defense-in-depth with `ECO.APPS.MANIFEST`).
    pub fn with_forbidden_classes(mut self, forbidden_classes: BTreeSet<SideEffect>) -> Self {
        self.forbidden_classes = forbidden_classes;
        self
    }

    /// Sets whether `deprecated` lifecycle commands remain listed (default: `true`).
    pub const fn with_include_deprecated(mut self, include_deprecated: bool) -> Self {
        self.include_deprecated = include_deprecated;
        self
    }

    /// Returns `true` iff `def` satisfies all four GUI-visibility predicates under this scope.
    pub fn allows(&self, def: &PaletteCommandDef) -> bool {
        self.namespaces.contains(&def.namespace)
            && (def.is_gui_exposed() || self.include_cli && def.exposure.iter().any(|s| s == "cli"))
            && def.is_lifecycle_visible(self.include_deprecated)
            && !self.forbidden_classes.contains(&def.class)
    }
}

// ------------------------------------------------------------------ Command Definitions & Preconditions

/// One declared FPL precondition read from a `CORE.REG.MAN` command definition.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PreconditionDecl {
    pub expr: String,
    pub bound: u32,
    pub message_key: String,
}

/// Verified palette command definition extracted from a canonical `CORE.REG.MAN` manifest.
#[derive(Debug, Clone, PartialEq)]
pub struct PaletteCommandDef {
    pub command: CommandId,
    pub namespace: String,
    pub title_id: MessageId,
    pub fallback_title: String,
    pub description: String,
    pub class: SideEffect,
    pub human_only: bool,
    pub undo: String,
    pub exposure: Vec<String>,
    pub lifecycle_state: String,
    pub replaced_by: Option<CommandId>,
    pub preconditions: Vec<PreconditionDecl>,
    pub params_schema: CValue,
    pub required_params: Vec<String>,
    pub requires_form: bool,
    pub synonyms: Vec<String>,
    pub aliases: Vec<String>,
    pub definition_digest: Digest,
}

impl PaletteCommandDef {
    /// Returns `true` when `"gui"` is among the command's declared exposure surfaces.
    pub fn is_gui_exposed(&self) -> bool {
        self.exposure.iter().any(|s| s == "gui")
    }

    /// Returns `true` when `lifecycle_state` is `"active"`, or `"deprecated"` if permitted.
    /// Fails closed (`false`) for `"hidden"`, `"removed"`, or any unrecognized state.
    pub fn is_lifecycle_visible(&self, include_deprecated: bool) -> bool {
        match self.lifecycle_state.as_str() {
            "active" => true,
            "deprecated" => include_deprecated,
            _ => false,
        }
    }

    /// Returns `true` when the command's lifecycle state is `"deprecated"`.
    pub fn is_deprecated(&self) -> bool {
        self.lifecycle_state == "deprecated"
    }

    /// Returns the `UX.ICONS.CLASS` icon identifier (`"class.r0"` .. `"class.a0"`).
    pub const fn class_icon_id(&self) -> &'static str {
        match self.class {
            SideEffect::R0 => "class.r0",
            SideEffect::R1 => "class.r1",
            SideEffect::I1 => "class.i1",
            SideEffect::W1 => "class.w1",
            SideEffect::W2 => "class.w2",
            SideEffect::W3 => "class.w3",
            SideEffect::X1 => "class.x1",
            SideEffect::D1 => "class.d1",
            SideEffect::M1 => "class.m1",
            SideEffect::S1 => "class.s1",
            SideEffect::A0 => "class.a0",
        }
    }

    /// Returns `true` for high-risk classes (`W3`, `X1`, `D1`, `M1`, `S1`, `A0`) that `UX.COMP.CMD`
    /// highlights prominently alongside their side-effect badge.
    pub const fn is_high_risk(&self) -> bool {
        matches!(
            self.class,
            SideEffect::W3 | SideEffect::X1 | SideEffect::D1 | SideEffect::M1 | SideEffect::S1 | SideEffect::A0
        )
    }
}

/// Fail-closed error raised during FPL precondition compilation or evaluation (`NODE.md` Errors).
///
/// Any `PreconditionError` disables the command and surfaces a sanitized error reason message;
/// it never enables the command and never panics.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PreconditionError {
    /// FPL evaluation reached its declared step bound (`precondition_budget`).
    BudgetExceeded { steps: u32, bound: u32 },
    /// FPL evaluation encountered a NaN operand (`nan_operand`).
    NanOperand { pos: usize },
    /// Required context field was absent (`missing_field`).
    MissingField { path: String },
    /// Runtime value did not match expected static type (`type_error`).
    TypeError { pos: usize, detail: String },
    /// Precondition failed FPL syntax, type, or bound compilation.
    CompileFailed { code: String, detail: String },
    /// Command declares preconditions but no live FPL evaluator was supplied.
    EvaluatorMissing,
    /// Generic fail-closed evaluation failure.
    EvaluationFailed { code: String, detail: String },
}

impl PreconditionError {
    /// Stable machine-readable snake_case error code.
    pub const fn code(&self) -> &'static str {
        match self {
            Self::BudgetExceeded { .. } => "precondition_budget",
            Self::NanOperand { .. } => "nan_operand",
            Self::MissingField { .. } => "missing_field",
            Self::TypeError { .. } => "type_error",
            Self::CompileFailed { .. } => "compile_failed",
            Self::EvaluatorMissing => "evaluator_missing",
            Self::EvaluationFailed { .. } => "evaluation_failed",
        }
    }
}

impl fmt::Display for PreconditionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::BudgetExceeded { steps, bound } => {
                write!(f, "precondition_budget: stopped after {steps} steps (bound {bound})")
            }
            Self::NanOperand { pos } => write!(f, "nan_operand at byte {pos}"),
            Self::MissingField { path } => write!(f, "missing_field: {path}"),
            Self::TypeError { pos, detail } => write!(f, "type_error at byte {pos}: {detail}"),
            Self::CompileFailed { code, detail } => write!(f, "compile_failed ({code}): {detail}"),
            Self::EvaluatorMissing => f.write_str("evaluator_missing: no precondition evaluator configured"),
            Self::EvaluationFailed { code, detail } => write!(f, "evaluation_failed ({code}): {detail}"),
        }
    }
}

impl std::error::Error for PreconditionError {}

/// Outcome when a command's preconditions do not allow execution in the current context.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PreconditionFailure {
    /// A declared precondition evaluated cleanly to `false`, returning its catalog `message_key`.
    Unsatisfied { message_key: String },
    /// Precondition compilation or evaluation errored (always fails closed as disabled).
    Error(PreconditionError),
}

/// Core-free precondition evaluation seam (`[surfaces]` boundary).
///
/// Production builds inject `fid_view_cmd::palette::BoundPreconditionEvaluator`, backed directly
/// by `fid_registry::pred::{compile_command, evaluate}`.
pub trait PreconditionEvaluator {
    /// Evaluates `command`'s declared preconditions against the current context.
    fn evaluate(&self, command: &PaletteCommandDef) -> Result<(), PreconditionFailure>;
}

/// Minimal built-in evaluator that enables commands with **zero** declared preconditions and
/// **fails closed** with [`PreconditionError::EvaluatorMissing`] whenever a command declares any
/// precondition.
#[derive(Debug, Clone, Copy, Default)]
pub struct AlwaysEnabledEvaluator;

impl PreconditionEvaluator for AlwaysEnabledEvaluator {
    fn evaluate(&self, command: &PaletteCommandDef) -> Result<(), PreconditionFailure> {
        if command.preconditions.is_empty() {
            Ok(())
        } else {
            Err(PreconditionFailure::Error(PreconditionError::EvaluatorMissing))
        }
    }
}

/// Deterministic map-backed [`PreconditionEvaluator`] useful for unit tests and mocked UI states.
///
/// Commands with no preconditions always pass unless explicitly overridden. Commands with
/// preconditions whose IDs are absent from the map **fail closed** with
/// [`PreconditionError::EvaluatorMissing`].
#[derive(Debug, Clone, Default)]
pub struct StaticPreconditionEvaluator {
    verdicts: BTreeMap<CommandId, Result<(), PreconditionFailure>>,
}

impl StaticPreconditionEvaluator {
    /// Creates an empty evaluator.
    pub fn new() -> Self {
        Self::default()
    }

    /// Sets an explicit verdict for `command`.
    pub fn set(&mut self, command: CommandId, verdict: Result<(), PreconditionFailure>) -> &mut Self {
        self.verdicts.insert(command, verdict);
        self
    }

    /// Marks `command` enabled.
    pub fn enable(&mut self, command: CommandId) -> &mut Self {
        self.set(command, Ok(()))
    }

    /// Marks `command` disabled with an unsatisfied precondition `message_key`.
    pub fn disable(&mut self, command: CommandId, message_key: impl Into<String>) -> &mut Self {
        self.set(command, Err(PreconditionFailure::Unsatisfied { message_key: message_key.into() }))
    }

    /// Marks `command` disabled due to a fail-closed [`PreconditionError`].
    pub fn fail_with_error(&mut self, command: CommandId, error: PreconditionError) -> &mut Self {
        self.set(command, Err(PreconditionFailure::Error(error)))
    }
}

impl PreconditionEvaluator for StaticPreconditionEvaluator {
    fn evaluate(&self, command: &PaletteCommandDef) -> Result<(), PreconditionFailure> {
        if let Some(verdict) = self.verdicts.get(&command.command) {
            return verdict.clone();
        }
        if command.preconditions.is_empty() {
            Ok(())
        } else {
            Err(PreconditionFailure::Error(PreconditionError::EvaluatorMissing))
        }
    }
}

/// Resolved localized reason displayed when a command is disabled (`REQ-002`, `AC-2`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReasonMessage {
    /// Catalog [`MessageId`] resolved through [`UiText`].
    pub message_id: MessageId,
    /// C6-sanitized precondition `message_key` or error code.
    pub message_key: String,
    /// Validated 2-segment [`ReasonCode`] when `message_key` satisfies `validate_reason_code`,
    /// otherwise `None` (preventing `AxTreeError::InvalidReasonCode` on 1- or 3+-segment keys).
    pub reason_code: Option<ReasonCode>,
    /// C6-sanitized human-readable reason text rendered in the UI and `AxAttrs.description`.
    pub text: String,
    /// Underlying [`PreconditionError`] when disabled due to a fail-closed evaluation error.
    pub error: Option<PreconditionError>,
}

/// One ranked entry in the command palette (`spec/viz/shell/palette/search/NODE.md` Design).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PaletteEntry {
    pub command: CommandId,
    pub title: MessageId,
    pub display_title: String,
    pub class: SideEffect,
    pub enabled: Result<(), ReasonMessage>,
    pub deprecated: bool,
    pub human_only: bool,
    pub requires_form: bool,
    pub score: i64,
}

/// Outcome of attempting to execute a command from the palette (`REQ-004`, `AC-4`).
#[derive(Debug, Clone, PartialEq)]
pub enum PaletteExecution {
    /// Command had no required parameters (or parameters were explicitly provided) and was
    /// submitted through [`ShellBus::submit`].
    Submitted(Envelope),
    /// Enabled command requires user arguments; caller must open `VIZ.SHELL.PALETTE.FORMS`
    /// without submitting incomplete arguments to `ShellBus`.
    NeedsForm { command: CommandId, params_schema: CValue, required_params: Vec<String> },
    /// Command is disabled by preconditions; zero calls reached `ShellBus`.
    Disabled { command: CommandId, reason: ReasonMessage },
}

// ------------------------------------------------------------------ Helpers: IDs & Normalization

/// Derives the canonical command-title [`MessageId`] `cmd.<name>.title` for `command`.
pub fn command_title_message_id(command: &CommandId) -> Result<MessageId, PaletteError> {
    let raw = format!("cmd.{}.title", command.name());
    MessageId::parse(&raw).map_err(|e| PaletteError::ManifestInvalid(format!("invalid title message ID: {e}")))
}

/// Normalizes a registry precondition `message_key` into a valid dotted [`MessageId`].
///
/// Accepts already-dotted keys (`>= 2` lowercase segments, e.g. `"precondition.align.requires_selection"`
/// or `"align.selection_required"`) verbatim, and prefixes single-segment valid `CommandName` keys
/// (e.g. `"unadopted_version"`) with `"precondition."`. Returns `None` if invalid.
pub fn normalize_precondition_message_id(raw_key: &str) -> Option<MessageId> {
    if let Ok(id) = MessageId::parse(raw_key) {
        return Some(id);
    }
    if is_single_lowercase_segment(raw_key) {
        let prefixed = format!("precondition.{raw_key}");
        return MessageId::parse(&prefixed).ok();
    }
    None
}

fn is_single_lowercase_segment(raw: &str) -> bool {
    let bytes = raw.as_bytes();
    if bytes.is_empty() || bytes.len() > 110 {
        return false;
    }
    bytes[0].is_ascii_lowercase()
        && bytes[1..].iter().all(|&b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
}

/// MSRV-1.89-safe UTF-8 char-boundary truncation by byte cap (never slices mid-codepoint).
fn truncate_utf8_bytes(raw: &str, max_bytes: usize) -> &str {
    if raw.len() <= max_bytes {
        return raw;
    }
    let mut end = max_bytes;
    while end > 0 && !raw.is_char_boundary(end) {
        end -= 1;
    }
    &raw[..end]
}

fn normalize_text_chars(raw: &str, max_chars: usize) -> Vec<char> {
    let mut out = Vec::new();
    for ch in raw.chars() {
        for lc in ch.to_lowercase() {
            if out.len() >= max_chars {
                return out;
            }
            out.push(lc);
        }
    }
    out
}

fn compact_text_chars(chars: &[char], max_chars: usize) -> Vec<char> {
    let mut out = Vec::new();
    for &ch in chars {
        if matches!(ch, ' ' | '-' | '_' | '.' | '/' | ':' | '@') {
            continue;
        }
        if out.len() >= max_chars {
            break;
        }
        out.push(ch);
    }
    out
}

fn is_word_sep(ch: char) -> bool {
    matches!(ch, ' ' | '-' | '_' | '.' | '/' | ':' | '@')
}

fn sanitize_bounded_query(raw: &str) -> String {
    let byte_capped = truncate_utf8_bytes(raw, MAX_QUERY_BYTES);
    let sanitized = sanitize_untrusted_text(byte_capped);
    let mut out = String::new();
    for (idx, ch) in sanitized.chars().enumerate() {
        if idx >= MAX_QUERY_CHARS || out.len().saturating_add(ch.len_utf8()) > MAX_QUERY_BYTES {
            break;
        }
        out.push(ch);
    }
    out
}

fn fallback_palette_msg_id(raw: &'static str) -> Option<MessageId> {
    MessageId::parse(raw).ok()
}

fn resolve_message_or_fallback(ui_text: &dyn UiText, id: &MessageId, fallback: &str) -> String {
    let rendered = ui_text.message(id, &Args::empty());
    let missing_sentinel = format!("[{}]", id.as_str());
    if rendered.as_ref() == missing_sentinel.as_str() {
        sanitize_untrusted_text(fallback)
    } else {
        sanitize_untrusted_text(rendered.as_ref())
    }
}

fn resolve_reason_message(
    failure: &PreconditionFailure,
    ui_text: &dyn UiText,
    fallback_id: &MessageId,
) -> ReasonMessage {
    let err_msg_id = fallback_palette_msg_id(MSG_PALETTE_PRECOND_ERR).unwrap_or_else(|| fallback_id.clone());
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

// ------------------------------------------------------------------ Local Recency List (C6 / C7)

/// Result of [`RecencyList::load_or_empty`], carrying an optional non-fatal diagnostic when a
/// corrupt, symlinked, or oversized recency file was ignored cleanly.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecencyLoadReport {
    pub list: RecencyList,
    pub diagnostic: Option<String>,
}

/// Standalone user-profile list of recently executed command IDs (`REQ-003`, `NODE.md` Design).
///
/// Persisted as canonical RFC 8785 JSON (`format: "fid.palette.recency"`, `version: 1`) containing
/// **command IDs only** — never command parameters, file paths, usernames, or timestamps, never
/// stored in `CORE.STO.SET` or the project database, and with zero network access (`C7`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RecencyList {
    commands: Vec<CommandId>,
}

impl RecencyList {
    /// Creates an empty recency list.
    pub const fn new() -> Self {
        Self { commands: Vec::new() }
    }

    /// Constructs a deduplicated, bounded recency list (most-recent-first).
    pub fn from_commands(commands: Vec<CommandId>) -> Self {
        let mut seen = BTreeSet::new();
        let mut out = Vec::new();
        for cmd in commands {
            if out.len() >= MAX_RECENCY_ENTRIES {
                break;
            }
            if seen.insert(cmd.clone()) {
                out.push(cmd);
            }
        }
        Self { commands: out }
    }

    /// Records `command` as the most recently executed entry, deduplicating and capping at
    /// [`MAX_RECENCY_ENTRIES`].
    pub fn record(&mut self, command: CommandId) {
        if let Some(pos) = self.commands.iter().position(|c| c == &command) {
            self.commands.remove(pos);
        }
        self.commands.insert(0, command);
        if self.commands.len() > MAX_RECENCY_ENTRIES {
            self.commands.truncate(MAX_RECENCY_ENTRIES);
        }
    }

    /// Returns the 0-based recency rank of `command` (`0` = most recent), or `None`.
    pub fn rank_of(&self, command: &CommandId) -> Option<usize> {
        self.commands.iter().position(|c| c == command)
    }

    /// Ordered slice of recent command IDs (most-recent-first).
    pub fn entries(&self) -> &[CommandId] {
        &self.commands
    }

    /// Number of stored command IDs.
    pub fn len(&self) -> usize {
        self.commands.len()
    }

    /// Returns `true` when no recent commands are stored.
    pub fn is_empty(&self) -> bool {
        self.commands.is_empty()
    }

    /// Serializes this recency list to canonical LF-free RFC 8785 JSON bytes containing command IDs only.
    pub fn to_canonical_bytes(&self) -> Result<Vec<u8>, PaletteError> {
        let mut root = BTreeMap::new();
        root.insert(
            "commands".to_string(),
            CValue::Arr(self.commands.iter().map(|c| CValue::Str(c.as_str().to_string())).collect()),
        );
        root.insert("format".to_string(), CValue::Str(RECENCY_FORMAT_ID.to_string()));
        root.insert("version".to_string(), CValue::Num(f64::from(RECENCY_FORMAT_VERSION)));
        to_canonical_bytes(&CValue::Obj(root)).map_err(|e| PaletteError::Serialization(e.to_string()))
    }

    /// Strictly parses and validates recency JSON bytes (strict top-level keys, bounded size &
    /// depth, command IDs only).
    pub fn from_json_bytes(bytes: &[u8]) -> Result<Self, PaletteError> {
        if bytes.len() > MAX_RECENCY_FILE_BYTES {
            return Err(PaletteError::InvalidRecency(format!(
                "recency payload {} bytes exceeds {} byte limit",
                bytes.len(),
                MAX_RECENCY_FILE_BYTES
            )));
        }
        let val = parse_with_limits(bytes, MAX_RECENCY_FILE_BYTES, MAX_RECENCY_DEPTH)
            .map_err(|e| PaletteError::InvalidRecency(format!("invalid JSON: {e}")))?;
        let CValue::Obj(root) = val else {
            return Err(PaletteError::InvalidRecency("recency root must be a JSON object".to_string()));
        };
        if root.len() != 3
            || !root.contains_key("format")
            || !root.contains_key("version")
            || !root.contains_key("commands")
        {
            return Err(PaletteError::InvalidRecency(
                "recency root must have exactly format, version, and commands".to_string(),
            ));
        }
        if root.get("format") != Some(&CValue::Str(RECENCY_FORMAT_ID.to_string())) {
            return Err(PaletteError::InvalidRecency(format!("expected format {RECENCY_FORMAT_ID:?}")));
        }
        if !cvalue_is_u32(root.get("version"), RECENCY_FORMAT_VERSION) {
            return Err(PaletteError::InvalidRecency(format!("expected integer version {RECENCY_FORMAT_VERSION}")));
        }
        let Some(CValue::Arr(items)) = root.get("commands") else {
            return Err(PaletteError::InvalidRecency("commands must be an array of command IDs".to_string()));
        };
        if items.len() > MAX_RECENCY_ENTRIES {
            return Err(PaletteError::InvalidRecency(format!(
                "commands array has {} entries, exceeding limit {}",
                items.len(),
                MAX_RECENCY_ENTRIES
            )));
        }
        let mut parsed = Vec::with_capacity(items.len());
        for (idx, item) in items.iter().enumerate() {
            let CValue::Str(raw) = item else {
                return Err(PaletteError::InvalidRecency(format!("commands[{idx}] must be a string command ID")));
            };
            let cmd = CommandId::parse(raw)
                .map_err(|e| PaletteError::InvalidRecency(format!("commands[{idx}] invalid CommandId: {e}")))?;
            parsed.push(cmd);
        }
        Ok(Self::from_commands(parsed))
    }

    /// Loads a recency file from disk, refusing symlinks, non-regular files (e.g. FIFOs/dirs),
    /// oversized files (`> 64 KiB`), and malformed content.
    pub fn load_from_file(path: &Path) -> Result<Self, PaletteError> {
        let bytes = read_regular_file_bounded(path, MAX_RECENCY_FILE_BYTES)?;
        Self::from_json_bytes(&bytes)
    }

    /// Loads a recency file gracefully: missing files yield an empty list with no diagnostic;
    /// corrupt, symlinked, or oversized files yield an empty list plus a diagnostic without
    /// blocking palette opening.
    pub fn load_or_empty(path: &Path) -> RecencyLoadReport {
        if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
            if let Ok(parent_meta) = fs::symlink_metadata(parent) {
                if parent_meta.file_type().is_symlink() {
                    return RecencyLoadReport {
                        list: Self::new(),
                        diagnostic: Some("recency parent directory must not be a symlink".to_string()),
                    };
                }
            }
        }
        match fs::symlink_metadata(path) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => RecencyLoadReport { list: Self::new(), diagnostic: None },
            Err(e) => {
                RecencyLoadReport { list: Self::new(), diagnostic: Some(format!("cannot inspect recency file: {e}")) }
            }
            Ok(_) => match Self::load_from_file(path) {
                Ok(list) => RecencyLoadReport { list, diagnostic: None },
                Err(e) => RecencyLoadReport { list: Self::new(), diagnostic: Some(e.to_string()) },
            },
        }
    }

    /// Atomically saves this recency list to `path`, refusing symlink/non-regular targets and
    /// symlink parent directories on both Unix and Windows.
    pub fn save_to_file(&self, path: &Path) -> Result<(), PaletteError> {
        if path.as_os_str().is_empty() {
            return Err(PaletteError::Io("recency path must not be empty".to_string()));
        }
        let parent = path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .ok_or_else(|| PaletteError::Io("recency path must have a parent directory".to_string()))?;

        match fs::symlink_metadata(parent) {
            Ok(meta) => {
                if meta.file_type().is_symlink() {
                    return Err(PaletteError::Io("recency parent directory must not be a symlink".to_string()));
                }
                if !meta.is_dir() {
                    return Err(PaletteError::Io("recency parent path is not a directory".to_string()));
                }
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                fs::create_dir_all(parent)
                    .map_err(|err| PaletteError::Io(format!("cannot create recency directory: {err}")))?;
            }
            Err(e) => {
                return Err(PaletteError::Io(format!("cannot inspect recency parent directory: {e}")));
            }
        }

        ensure_not_symlink_or_special(path)?;

        let bytes = self.to_canonical_bytes()?;
        let tmp_path = unique_sibling_temp_path(parent, path)?;
        let write_result = (|| -> Result<(), PaletteError> {
            let mut file = OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&tmp_path)
                .map_err(|e| PaletteError::Io(format!("cannot create temporary recency file: {e}")))?;
            file.write_all(&bytes)
                .map_err(|e| PaletteError::Io(format!("cannot write temporary recency file: {e}")))?;
            file.sync_all().map_err(|e| PaletteError::Io(format!("cannot flush temporary recency file: {e}")))?;
            Ok(())
        })();
        if let Err(err) = write_result {
            let _ = fs::remove_file(&tmp_path);
            return Err(err);
        }

        ensure_not_symlink_or_special(path).inspect_err(|_| {
            let _ = fs::remove_file(&tmp_path);
        })?;

        if let Err(rename_err) = replace_file_safely(&tmp_path, path) {
            let _ = fs::remove_file(&tmp_path);
            return Err(rename_err);
        }
        Ok(())
    }
}

fn ensure_not_symlink_or_special(path: &Path) -> Result<(), PaletteError> {
    match fs::symlink_metadata(path) {
        Ok(meta) => {
            if meta.file_type().is_symlink() {
                return Err(PaletteError::Io("symbolic links are not allowed for recency file".to_string()));
            }
            if !meta.is_file() {
                return Err(PaletteError::Io("recency target must be a regular file".to_string()));
            }
            Ok(())
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(PaletteError::Io(format!("cannot inspect recency target: {e}"))),
    }
}

fn unique_sibling_temp_path(parent: &Path, target: &Path) -> Result<PathBuf, PaletteError> {
    static TMP_SEQ: AtomicU64 = AtomicU64::new(1);
    let stem = target.file_name().and_then(|n| n.to_str()).unwrap_or("recency");
    let pid = std::process::id();
    for _ in 0..64 {
        let seq = TMP_SEQ.fetch_add(1, AtomicOrdering::Relaxed);
        let candidate = parent.join(format!(".{stem}.tmp.{pid}.{seq}"));
        if fs::symlink_metadata(&candidate).is_err() {
            return Ok(candidate);
        }
    }
    Err(PaletteError::Io("unable to allocate unique temporary file for recency save".to_string()))
}

fn replace_file_safely(tmp_path: &Path, target_path: &Path) -> Result<(), PaletteError> {
    match fs::rename(tmp_path, target_path) {
        Ok(()) => Ok(()),
        #[cfg(windows)]
        Err(e) if matches!(e.kind(), io::ErrorKind::AlreadyExists | io::ErrorKind::PermissionDenied) => {
            ensure_not_symlink_or_special(target_path)?;
            fs::remove_file(target_path)
                .map_err(|err| PaletteError::Io(format!("cannot replace existing recency file: {err}")))?;
            fs::rename(tmp_path, target_path)
                .map_err(|err| PaletteError::Io(format!("cannot finalize recency file rename: {err}")))
        }
        Err(e) => Err(PaletteError::Io(format!("cannot atomically replace recency file: {e}"))),
    }
}

fn read_regular_file_bounded(path: &Path, max_bytes: usize) -> Result<Vec<u8>, PaletteError> {
    if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
        let parent_meta = fs::symlink_metadata(parent)
            .map_err(|e| PaletteError::Io(format!("cannot inspect parent directory: {e}")))?;
        if parent_meta.file_type().is_symlink() {
            return Err(PaletteError::Io("recency parent directory must not be a symlink".to_string()));
        }
        if !parent_meta.is_dir() {
            return Err(PaletteError::Io("recency parent path is not a directory".to_string()));
        }
    }
    let meta = fs::symlink_metadata(path).map_err(|e| PaletteError::Io(format!("cannot inspect file: {e}")))?;
    if meta.file_type().is_symlink() {
        return Err(PaletteError::Io("symbolic links are not allowed".to_string()));
    }
    if !meta.is_file() {
        return Err(PaletteError::Io("path must be a regular file".to_string()));
    }
    let file = File::open(path).map_err(|e| PaletteError::Io(format!("cannot open file: {e}")))?;
    let opened_meta = file.metadata().map_err(|e| PaletteError::Io(format!("cannot inspect opened file: {e}")))?;
    if !opened_meta.is_file() {
        return Err(PaletteError::Io("opened path must be a regular file".to_string()));
    }
    let mut bytes = Vec::new();
    let cap = (max_bytes as u64).saturating_add(1);
    file.take(cap).read_to_end(&mut bytes).map_err(|e| PaletteError::Io(format!("failed reading file: {e}")))?;
    if bytes.len() > max_bytes {
        return Err(PaletteError::InvalidRecency(format!("file exceeds {max_bytes} byte limit")));
    }
    Ok(bytes)
}

fn cvalue_is_u32(val: Option<&CValue>, expected: u32) -> bool {
    match val {
        Some(CValue::Num(n)) => n.fract() == 0.0 && (*n - f64::from(expected)).abs() == 0.0,
        Some(CValue::U64(n)) => *n == u64::from(expected),
        Some(CValue::I64(n)) => *n == i64::from(expected),
        _ => false,
    }
}

fn cvalue_as_u32(val: Option<&CValue>) -> Option<u32> {
    match val {
        Some(CValue::Num(n)) if n.is_finite() && n.fract() == 0.0 && *n >= 0.0 && *n <= f64::from(u32::MAX) => {
            Some(*n as u32)
        }
        Some(CValue::U64(n)) => u32::try_from(*n).ok(),
        Some(CValue::I64(n)) => u32::try_from(*n).ok(),
        _ => None,
    }
}

fn cvalue_as_usize_pos(val: Option<&CValue>) -> bool {
    match val {
        Some(CValue::Num(n)) => n.is_finite() && n.fract() == 0.0 && *n >= 1.0,
        Some(CValue::U64(n)) => *n >= 1,
        Some(CValue::I64(n)) => *n >= 1,
        _ => false,
    }
}

// ------------------------------------------------------------------ Pre-indexed Command Search

fn char_bit(ch: char) -> u64 {
    match ch {
        'a'..='z' => 1u64 << (u32::from(ch) - u32::from('a')),
        '0'..='9' => 1u64 << (26 + (u32::from(ch) - u32::from('0'))),
        '_' => 1u64 << 36,
        '-' => 1u64 << 37,
        '.' => 1u64 << 38,
        ' ' => 1u64 << 39,
        '@' => 1u64 << 40,
        c if !c.is_ascii() => 1u64 << 63,
        _ => 1u64 << 41,
    }
}

fn compute_char_mask(chars: &[char]) -> u64 {
    let mut mask = 0u64;
    for &ch in chars {
        mask |= char_bit(ch);
    }
    mask
}

#[derive(Debug, Clone)]
struct FieldHaystack {
    mask: u64,
    chars: Vec<char>,
}

impl FieldHaystack {
    fn from_chars(chars: Vec<char>) -> Self {
        let mask = compute_char_mask(&chars);
        Self { mask, chars }
    }
}

#[derive(Debug, Clone)]
struct IndexedCommand {
    english_title: FieldHaystack,
    english_title_compact: FieldHaystack,
    id: FieldHaystack,
    name: FieldHaystack,
    verb: FieldHaystack,
    verb_compact: FieldHaystack,
    aliases: Vec<FieldHaystack>,
    description: FieldHaystack,
    all_mask: u64,
}

impl IndexedCommand {
    fn build(def: &PaletteCommandDef) -> Self {
        let english_title_chars = normalize_text_chars(&def.fallback_title, MAX_CANDIDATE_TEXT_CHARS);
        let english_title_compact_chars = compact_text_chars(&english_title_chars, MAX_CANDIDATE_TEXT_CHARS);
        let english_title = FieldHaystack::from_chars(english_title_chars);
        let english_title_compact = FieldHaystack::from_chars(english_title_compact_chars);
        let id = FieldHaystack::from_chars(normalize_text_chars(def.command.as_str(), MAX_CANDIDATE_TEXT_CHARS));
        let name = FieldHaystack::from_chars(normalize_text_chars(def.command.name(), MAX_CANDIDATE_TEXT_CHARS));
        let verb_raw = def.command.name().split_once('.').map_or(def.command.name(), |(_, v)| v);
        let verb_chars = normalize_text_chars(verb_raw, MAX_CANDIDATE_TEXT_CHARS);
        let verb_compact_chars = compact_text_chars(&verb_chars, MAX_CANDIDATE_TEXT_CHARS);
        let verb = FieldHaystack::from_chars(verb_chars);
        let verb_compact = FieldHaystack::from_chars(verb_compact_chars);
        let aliases: Vec<FieldHaystack> = def
            .aliases
            .iter()
            .map(|a| normalize_text_chars(a, MAX_CANDIDATE_TEXT_CHARS))
            .filter(|v| !v.is_empty())
            .map(FieldHaystack::from_chars)
            .collect();
        let description = FieldHaystack::from_chars(normalize_text_chars(&def.description, MAX_CANDIDATE_TEXT_CHARS));
        let mut all_mask = english_title.mask
            | english_title_compact.mask
            | id.mask
            | name.mask
            | verb.mask
            | verb_compact.mask
            | description.mask;
        for a in &aliases {
            all_mask |= a.mask;
        }
        Self { english_title, english_title_compact, id, name, verb, verb_compact, aliases, description, all_mask }
    }
}

#[derive(Debug, Clone)]
struct LocalizedHaystack {
    display_title: String,
    title: FieldHaystack,
    title_compact: FieldHaystack,
    differs_from_english: bool,
}

/// Verified, deterministically ordered GUI-visible command index built from a `CORE.REG.MAN`
/// manifest and an app [`PaletteScope`] (`REQ-001`, `AC-1`).
#[derive(Debug, Clone)]
pub struct PaletteIndex {
    manifest_digest: Digest,
    commands: Vec<PaletteCommandDef>,
    by_id: BTreeMap<CommandId, usize>,
    indexed: Vec<IndexedCommand>,
}

impl PaletteIndex {
    /// Verifies canonical `CORE.REG.MAN` `manifest_bytes` via [`fid_surface::project`] and
    /// [`fid_canon::parse_with_limits`], extracts full palette metadata (`preconditions`,
    /// `params_schema`, `x-ui` synonyms, `undo`, `lifecycle`), and retains strictly the commands
    /// permitted by `scope` (`REQ-001`, `AC-1`).
    pub fn from_manifest_bytes(manifest_bytes: &[u8], scope: &PaletteScope) -> Result<Self, PaletteError> {
        if manifest_bytes.len() > MAX_MANIFEST_BYTES {
            return Err(PaletteError::ManifestInvalid(format!(
                "manifest {} bytes exceeds {} byte limit",
                manifest_bytes.len(),
                MAX_MANIFEST_BYTES
            )));
        }

        // Authoritative RFC 8785, format, quantity_catalogue_digest, definition_digest, and
        // surface projection validation without linking fid-registry.
        let projection =
            project(manifest_bytes).map_err(|e| PaletteError::ManifestInvalid(format!("surface projection: {e}")))?;
        Self::from_manifest_bytes_projected(manifest_bytes, &projection, scope)
    }

    fn from_manifest_bytes_projected(
        manifest_bytes: &[u8],
        projection: &Projection,
        scope: &PaletteScope,
    ) -> Result<Self, PaletteError> {
        let root = parse_with_limits(manifest_bytes, MAX_MANIFEST_BYTES, MAX_MANIFEST_DEPTH)
            .map_err(|e| PaletteError::ManifestInvalid(format!("canonical JSON parse: {e}")))?;
        let CValue::Obj(top) = root else {
            return Err(PaletteError::ManifestInvalid("manifest root must be an object".to_string()));
        };
        let Some(CValue::Arr(raw_commands)) = top.get("commands") else {
            return Err(PaletteError::ManifestInvalid("manifest missing commands array".to_string()));
        };
        if raw_commands.len() > MAX_MANIFEST_COMMANDS {
            return Err(PaletteError::TooManyCommands { count: raw_commands.len(), limit: MAX_MANIFEST_COMMANDS });
        }
        if raw_commands.len() != projection.commands.len() {
            return Err(PaletteError::ManifestInvalid(
                "manifest command count mismatch with surface projection".to_string(),
            ));
        }

        let mut surf_by_id: BTreeMap<CommandId, &SurfaceProjection> = BTreeMap::new();
        for sp in &projection.commands {
            if surf_by_id.insert(sp.command_id.clone(), sp).is_some() {
                return Err(PaletteError::ManifestInvalid(format!("duplicate projected command {}", sp.command_id)));
            }
        }

        let mut seen_ids = BTreeSet::new();
        let mut parsed_defs = Vec::with_capacity(raw_commands.len());
        for (idx, raw) in raw_commands.iter().enumerate() {
            let def = parse_manifest_command(idx, raw, &surf_by_id)?;
            if !seen_ids.insert(def.command.clone()) {
                return Err(PaletteError::ManifestInvalid(format!(
                    "commands[{idx}]: duplicate command {}",
                    def.command
                )));
            }
            parsed_defs.push(def);
        }

        Self::from_commands(projection.manifest_digest, parsed_defs, scope)
    }

    /// Convenience loader that validates canonical `CORE.REG.MAN` `manifest_bytes` and retains
    /// every GUI-exposed active/deprecated command across all namespaces declared in the manifest
    /// (still excluding hidden/removed and non-GUI commands via [`PaletteScope::allows`]).
    pub fn from_manifest_bytes_all_namespaces(manifest_bytes: &[u8]) -> Result<Self, PaletteError> {
        if manifest_bytes.len() > MAX_MANIFEST_BYTES {
            return Err(PaletteError::ManifestInvalid(format!(
                "manifest {} bytes exceeds {} byte limit",
                manifest_bytes.len(),
                MAX_MANIFEST_BYTES
            )));
        }
        let projection =
            project(manifest_bytes).map_err(|e| PaletteError::ManifestInvalid(format!("surface projection: {e}")))?;
        let mut namespaces = BTreeSet::new();
        for sp in &projection.commands {
            if let Some((ns, _)) = sp.command_id.name().split_once('.') {
                namespaces.insert(ns.to_string());
            }
        }
        let scope = PaletteScope::for_namespaces(namespaces);
        Self::from_manifest_bytes_projected(manifest_bytes, &projection, &scope)
    }

    /// Builds a [`PaletteIndex`] from pre-parsed [`PaletteCommandDef`] records, enforcing
    /// [`MAX_MANIFEST_COMMANDS`], duplicate-ID rejection, [`PaletteScope`] filtering, and strict
    /// deterministic `(name bytes, major)` ordering.
    pub fn from_commands(
        manifest_digest: Digest,
        commands: Vec<PaletteCommandDef>,
        scope: &PaletteScope,
    ) -> Result<Self, PaletteError> {
        if commands.len() > MAX_MANIFEST_COMMANDS {
            return Err(PaletteError::TooManyCommands { count: commands.len(), limit: MAX_MANIFEST_COMMANDS });
        }
        let mut seen = BTreeSet::new();
        let mut visible = Vec::new();
        for def in commands {
            if !seen.insert(def.command.clone()) {
                return Err(PaletteError::ManifestInvalid(format!("duplicate command {}", def.command)));
            }
            if scope.allows(&def) {
                visible.push(def);
            }
        }
        visible.sort_by(|a, b| {
            a.command
                .name()
                .as_bytes()
                .cmp(b.command.name().as_bytes())
                .then_with(|| a.command.major().cmp(&b.command.major()))
        });
        let mut by_id = BTreeMap::new();
        let mut indexed = Vec::with_capacity(visible.len());
        for (i, def) in visible.iter().enumerate() {
            by_id.insert(def.command.clone(), i);
            indexed.push(IndexedCommand::build(def));
        }
        Ok(Self { manifest_digest, commands: visible, by_id, indexed })
    }

    /// SHA-256 digest of the canonical manifest bytes.
    pub const fn manifest_digest(&self) -> Digest {
        self.manifest_digest
    }

    /// All GUI-visible commands in deterministic `(name, major)` order.
    pub fn commands(&self) -> &[PaletteCommandDef] {
        &self.commands
    }

    /// Number of GUI-visible commands in this index.
    pub fn len(&self) -> usize {
        self.commands.len()
    }

    /// Returns `true` when zero commands are visible in this scope.
    pub fn is_empty(&self) -> bool {
        self.commands.is_empty()
    }

    /// Looks up a GUI-visible command definition by exact [`CommandId`].
    pub fn get(&self, command: &CommandId) -> Option<&PaletteCommandDef> {
        self.by_id.get(command).and_then(|&idx| self.commands.get(idx))
    }

    /// Builds an English (`"en"`) [`Catalog`] mapping every visible command's `title_id` to its
    /// sanitized manifest `fallback_title` for merging into a [`crate::theme::CatalogSet`].
    pub fn english_title_catalog(&self) -> Catalog {
        let mut messages = BTreeMap::new();
        for cmd in &self.commands {
            messages.insert(
                cmd.title_id.as_str().to_string(),
                CatalogEntry { text: cmd.fallback_title.clone(), plural: BTreeMap::new(), source_sha256: None },
            );
        }
        Catalog { locale: LanguageTag::english(), messages }
    }
}

fn parse_manifest_command(
    idx: usize,
    raw: &CValue,
    surf_by_id: &BTreeMap<CommandId, &SurfaceProjection>,
) -> Result<PaletteCommandDef, PaletteError> {
    let at = |m: &str| PaletteError::ManifestInvalid(format!("commands[{idx}]: {m}"));
    let CValue::Obj(obj) = raw else {
        return Err(at("command entry must be an object"));
    };
    let Some(CValue::Str(name)) = obj.get("id") else {
        return Err(at("id must be a string"));
    };
    let Some(major) = cvalue_as_u32(obj.get("major")) else {
        return Err(at("major must be a non-negative integer"));
    };
    let command = CommandId::parse(&format!("{name}@{major}")).map_err(|_| at("invalid command ID"))?;
    let Some(&surf) = surf_by_id.get(&command) else {
        return Err(at("command absent from verified surface projection"));
    };
    let Some((ns, _verb)) = command.name().split_once('.') else {
        return Err(at("command ID must contain a namespace dot"));
    };
    let namespace = ns.to_string();

    let fallback_title = match obj.get("title") {
        Some(CValue::Str(s)) => sanitize_untrusted_text(s),
        _ => return Err(at("title must be a string")),
    };
    let description = match obj.get("description") {
        Some(CValue::Str(s)) => sanitize_untrusted_text(s),
        _ => return Err(at("description must be a string")),
    };
    let undo = match obj.get("undo") {
        Some(CValue::Str(s)) => sanitize_untrusted_text(s),
        _ => return Err(at("undo must be a string")),
    };

    let (lifecycle_state, replaced_by) = match obj.get("lifecycle") {
        Some(CValue::Obj(lc)) => {
            let state = match lc.get("state") {
                Some(CValue::Str(s)) => s.clone(),
                _ => return Err(at("lifecycle.state must be a string")),
            };
            let replaced = match lc.get("replaced_by") {
                None => None,
                Some(CValue::Str(s)) => {
                    let parsed = CommandId::parse(s).map_err(|_| at("lifecycle.replaced_by invalid CommandId"))?;
                    Some(parsed)
                }
                Some(_) => return Err(at("lifecycle.replaced_by must be a string")),
            };
            (state, replaced)
        }
        _ => return Err(at("lifecycle must be an object")),
    };

    let preconditions = parse_preconditions(idx, obj.get("preconditions"))?;

    let Some(params_schema) = obj.get("params_schema") else {
        return Err(at("missing params_schema"));
    };
    if !matches!(params_schema, CValue::Obj(_) | CValue::Bool(_)) {
        return Err(at("params_schema must be an object or boolean"));
    }
    let (required_params, requires_form) = extract_required_params(params_schema)?;
    let (x_ui_title_id, synonyms) = extract_x_ui_metadata(params_schema);

    let title_id = match x_ui_title_id {
        Some(id) => id,
        None => command_title_message_id(&command)?,
    };

    let aliases = build_command_aliases(&command, surf, &synonyms);

    Ok(PaletteCommandDef {
        command,
        namespace,
        title_id,
        fallback_title,
        description,
        class: surf.side_effect,
        human_only: surf.human_only,
        undo,
        exposure: surf.exposure.clone(),
        lifecycle_state,
        replaced_by,
        preconditions,
        params_schema: params_schema.clone(),
        required_params,
        requires_form,
        synonyms,
        aliases,
        definition_digest: surf.command_digest,
    })
}

fn parse_preconditions(idx: usize, val: Option<&CValue>) -> Result<Vec<PreconditionDecl>, PaletteError> {
    let at = |m: &str| PaletteError::ManifestInvalid(format!("commands[{idx}].preconditions: {m}"));
    let Some(CValue::Arr(items)) = val else {
        return Err(at("must be an array"));
    };
    if items.len() > MAX_PRECONDITIONS_PER_COMMAND {
        return Err(at("exceeds maximum preconditions per command"));
    }
    let mut out = Vec::with_capacity(items.len());
    for (pi, item) in items.iter().enumerate() {
        let CValue::Obj(obj) = item else {
            return Err(PaletteError::ManifestInvalid(format!(
                "commands[{idx}].preconditions[{pi}] must be an object"
            )));
        };
        if obj.len() != 3 || !obj.contains_key("expr") || !obj.contains_key("bound") || !obj.contains_key("message_key")
        {
            return Err(PaletteError::ManifestInvalid(format!(
                "commands[{idx}].preconditions[{pi}] must have strictly expr, bound, and message_key"
            )));
        }
        let Some(CValue::Str(expr)) = obj.get("expr") else {
            return Err(PaletteError::ManifestInvalid(format!(
                "commands[{idx}].preconditions[{pi}].expr must be a string"
            )));
        };
        if expr.is_empty() || expr.len() > MAX_PRECONDITION_EXPR_BYTES {
            return Err(PaletteError::ManifestInvalid(format!(
                "commands[{idx}].preconditions[{pi}].expr length out of bounds"
            )));
        }
        let Some(bound) = cvalue_as_u32(obj.get("bound")) else {
            return Err(PaletteError::ManifestInvalid(format!(
                "commands[{idx}].preconditions[{pi}].bound must be an integer"
            )));
        };
        if !(1..=MAX_DECLARED_PRECONDITION_BOUND).contains(&bound) {
            return Err(PaletteError::ManifestInvalid(format!(
                "commands[{idx}].preconditions[{pi}].bound {bound} outside 1..={MAX_DECLARED_PRECONDITION_BOUND}"
            )));
        }
        let Some(CValue::Str(message_key)) = obj.get("message_key") else {
            return Err(PaletteError::ManifestInvalid(format!(
                "commands[{idx}].preconditions[{pi}].message_key must be a string"
            )));
        };
        if !CommandName::is_valid(message_key) {
            return Err(PaletteError::ManifestInvalid(format!(
                "commands[{idx}].preconditions[{pi}].message_key is not a valid message key"
            )));
        }
        out.push(PreconditionDecl { expr: expr.clone(), bound, message_key: message_key.clone() });
    }
    Ok(out)
}

fn extract_required_params(params_schema: &CValue) -> Result<(Vec<String>, bool), PaletteError> {
    let CValue::Obj(obj) = params_schema else {
        return Ok((Vec::new(), false));
    };
    let mut required = BTreeSet::new();
    if let Some(req_val) = obj.get("required") {
        let CValue::Arr(items) = req_val else {
            return Err(PaletteError::ManifestInvalid("params_schema.required must be an array".to_string()));
        };
        for item in items {
            let CValue::Str(name) = item else {
                return Err(PaletteError::ManifestInvalid(
                    "params_schema.required entries must be strings".to_string(),
                ));
            };
            required.insert(name.clone());
        }
    }
    let has_min_props = cvalue_as_usize_pos(obj.get("minProperties"));
    let req_vec: Vec<String> = required.into_iter().collect();
    let requires_form = !req_vec.is_empty() || has_min_props;
    Ok((req_vec, requires_form))
}

fn extract_x_ui_metadata(params_schema: &CValue) -> (Option<MessageId>, Vec<String>) {
    let CValue::Obj(schema_obj) = params_schema else {
        return (None, Vec::new());
    };
    let Some(CValue::Obj(x_ui)) = schema_obj.get("x-ui") else {
        return (None, Vec::new());
    };
    let title_id = match x_ui.get("title_message_id") {
        Some(CValue::Str(raw)) => MessageId::parse(raw).ok(),
        _ => None,
    };
    let mut synonyms = Vec::new();
    let mut seen = BTreeSet::new();
    if let Some(CValue::Arr(items)) = x_ui.get("synonyms") {
        for item in items {
            if synonyms.len() >= MAX_SYNONYMS_PER_COMMAND {
                break;
            }
            if let CValue::Str(raw) = item {
                let clean = sanitize_untrusted_text(raw);
                let trimmed = clean.trim();
                if !trimmed.is_empty() && seen.insert(trimmed.to_string()) {
                    synonyms.push(trimmed.to_string());
                }
            }
        }
    }
    (title_id, synonyms)
}

fn build_command_aliases(command: &CommandId, surf: &SurfaceProjection, synonyms: &[String]) -> Vec<String> {
    let mut seen = BTreeSet::new();
    let mut out = Vec::new();
    let mut push = |raw: String| {
        let clean = sanitize_untrusted_text(&raw);
        let trimmed = clean.trim();
        if !trimmed.is_empty() && seen.insert(trimmed.to_string()) {
            out.push(trimmed.to_string());
        }
    };

    push(surf.mcp_name.clone());
    if !surf.cli_path.is_empty() {
        push(surf.cli_path.join(" "));
        push(surf.cli_path.join("-"));
    }
    if let Some((_, verb)) = command.name().split_once('.') {
        let hyphenated = verb.replace('_', "-");
        push(hyphenated);
        let spaced = verb.replace('_', " ");
        push(spaced);
    }
    for syn in synonyms {
        push(syn.clone());
    }
    out
}

// ------------------------------------------------------------------ Deterministic O(N) Scorer

/// Where a query has to be found in a text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Found {
    /// At the start of a word.
    AtWord,
    /// Anywhere, in one piece.
    Inside,
}

/// Scores `needle` (with precomputed `needle_mask`) against pre-lowercased `field` in `O(|hay|)`
/// with zero heap allocations and pure integer arithmetic (`D0`).
///
/// When `suffix_bonus` is `true`, an exact word/segment match that ends at the end of `hay`
/// (e.g. `"bestfit"` at the end of `"run_bestfit"`) receives an additional precision bonus.
fn score_field(
    needle: &[char],
    needle_mask: u64,
    field: &FieldHaystack,
    field_weight: i64,
    suffix_bonus: bool,
    found: Found,
) -> Option<i64> {
    if (field.mask & needle_mask) != needle_mask {
        return None;
    }
    let hay = &field.chars;
    if needle.is_empty() || hay.is_empty() || needle.len() > hay.len() {
        return None;
    }
    let hay_len = hay.len().min(MAX_CANDIDATE_TEXT_CHARS) as i64;

    // Tier 1: Exact match.
    if needle == hay.as_slice() {
        return Some(field_weight + 10_000);
    }

    // Fast path for single-character queries (avoids slice comparisons).
    if needle.len() == 1 {
        let target = needle[0];
        if hay[0] == target {
            return Some(field_weight + 7_500 - hay_len);
        }
        let mut best_boundary: Option<i64> = None;
        let mut first_substr: Option<usize> = None;
        for (pos, &ch) in hay.iter().enumerate() {
            if ch != target {
                continue;
            }
            if first_substr.is_none() {
                first_substr = Some(pos);
            }
            if pos > 0 && is_word_sep(hay[pos - 1]) {
                let end = pos + 1;
                let at_end = end == hay.len() || is_word_sep(hay[end]);
                let tier = if at_end { 6_500 } else { 5_500 };
                let sfx = if suffix_bonus && end == hay.len() { 250 } else { 0 };
                let candidate = field_weight + tier + sfx - (pos as i64) * 4 - hay_len;
                best_boundary = Some(match best_boundary {
                    Some(prev) => prev.max(candidate),
                    None => candidate,
                });
            }
        }
        if let Some(score) = best_boundary {
            return Some(score);
        }
        return first_substr
            .filter(|_| found == Found::Inside)
            .map(|pos| field_weight + 4_000 - (pos as i64) * 4 - hay_len);
    }

    // Tier 2: Prefix match.
    if hay.starts_with(needle) {
        return Some(field_weight + 7_500 - hay_len);
    }

    // Tier 3 & 4: Word/segment boundary match & contiguous substring match.
    let mut best_boundary: Option<i64> = None;
    let mut first_substr: Option<usize> = None;
    let max_start = hay.len() - needle.len();
    for pos in 0..=max_start {
        if hay[pos] != needle[0] {
            continue;
        }
        if hay[pos..pos + needle.len()] == *needle {
            if first_substr.is_none() {
                first_substr = Some(pos);
            }
            let at_start = pos == 0 || is_word_sep(hay[pos - 1]);
            if at_start {
                let end = pos + needle.len();
                let at_end = end == hay.len() || is_word_sep(hay[end]);
                let tier = if at_end { 6_500 } else { 5_500 };
                let sfx = if suffix_bonus && end == hay.len() { 250 } else { 0 };
                let candidate = field_weight + tier + sfx - (pos as i64) * 4 - hay_len;
                best_boundary = Some(match best_boundary {
                    Some(prev) => prev.max(candidate),
                    None => candidate,
                });
            }
        }
    }
    if let Some(score) = best_boundary {
        return Some(score);
    }
    if let Some(pos) = first_substr.filter(|_| found == Found::Inside) {
        return Some(field_weight + 4_000 - (pos as i64) * 4 - hay_len);
    }

    None
}

fn max_opt(a: Option<i64>, b: Option<i64>) -> Option<i64> {
    match (a, b) {
        (Some(x), Some(y)) => Some(x.max(y)),
        (Some(x), None) | (None, Some(x)) => Some(x),
        (None, None) => None,
    }
}

fn score_token_against_command(
    token: &[char],
    token_mask: u64,
    idx_cmd: &IndexedCommand,
    loc: &LocalizedHaystack,
    found: Found,
) -> Option<i64> {
    if ((idx_cmd.all_mask | loc.title.mask) & token_mask) != token_mask {
        return None;
    }

    let mut title_best = score_field(token, token_mask, &loc.title, WEIGHT_LOCALIZED_TITLE, false, found);
    title_best =
        max_opt(title_best, score_field(token, token_mask, &loc.title_compact, WEIGHT_LOCALIZED_COMPACT, false, found));
    if loc.differs_from_english {
        title_best = max_opt(
            title_best,
            score_field(token, token_mask, &idx_cmd.english_title, WEIGHT_ENGLISH_TITLE, false, found),
        );
        title_best = max_opt(
            title_best,
            score_field(token, token_mask, &idx_cmd.english_title_compact, WEIGHT_ENGLISH_COMPACT, false, found),
        );
    }

    let mut id_best = score_field(token, token_mask, &idx_cmd.verb, WEIGHT_VERB, true, found);
    id_best = max_opt(id_best, score_field(token, token_mask, &idx_cmd.verb_compact, WEIGHT_VERB_COMPACT, true, found));
    id_best = max_opt(id_best, score_field(token, token_mask, &idx_cmd.name, WEIGHT_NAME, false, found));
    id_best = max_opt(id_best, score_field(token, token_mask, &idx_cmd.id, WEIGHT_ID, false, found));
    for alias in &idx_cmd.aliases {
        id_best = max_opt(id_best, score_field(token, token_mask, alias, WEIGHT_ALIAS, false, found));
    }

    let primary = match (title_best, id_best) {
        (Some(t), Some(i)) => Some(t.max(i).saturating_add(i / 4)),
        (Some(t), None) => Some(t),
        (None, Some(i)) => Some(i),
        (None, None) => None,
    };
    // The words of a description say what a command is about, not what it is called.
    if primary.is_some() || found == Found::AtWord {
        return primary;
    }
    score_field(token, token_mask, &idx_cmd.description, WEIGHT_DESCRIPTION, false, Found::AtWord)
}

fn parse_query_tokens(query: &str) -> (Vec<Vec<char>>, Vec<char>, Vec<char>) {
    let mut tokens: Vec<Vec<char>> = Vec::new();
    let mut current: Vec<char> = Vec::new();
    let mut full: Vec<char> = Vec::new();

    for ch in query.chars() {
        for lc in ch.to_lowercase() {
            if full.len() < MAX_QUERY_CHARS {
                full.push(lc);
            }
            if lc.is_whitespace() {
                if !current.is_empty() {
                    if tokens.len() < MAX_QUERY_TOKENS {
                        tokens.push(std::mem::take(&mut current));
                    } else {
                        current.clear();
                    }
                }
            } else if current.len() < MAX_QUERY_CHARS {
                current.push(lc);
            }
        }
    }
    if !current.is_empty() && tokens.len() < MAX_QUERY_TOKENS {
        tokens.push(current);
    }

    // Trim leading/trailing whitespace from `full`.
    while full.first().is_some_and(|c| c.is_whitespace()) {
        full.remove(0);
    }
    while full.last().is_some_and(|c| c.is_whitespace()) {
        full.pop();
    }
    let compact = compact_text_chars(&full, MAX_QUERY_CHARS);
    (tokens, full, compact)
}

/// Less than what tells the kinds of matches apart.
const FITS_NOW: i64 = 600;

fn recency_bonus(rank: Option<usize>) -> i64 {
    match rank {
        Some(r) if r < MAX_RECENCY_ENTRIES => ((MAX_RECENCY_ENTRIES - r) as i64) * 2,
        _ => 0,
    }
}

fn is_non_refused_outcome(outcome: &Outcome) -> bool {
    matches!(outcome, Outcome::Committed | Outcome::Computed | Outcome::Accepted | Outcome::RequestFiled)
}

// ------------------------------------------------------------------ CommandPalette State Machine

/// What an application puts first, and what it leaves out until it is asked for
/// (REQ-VIZ.SHELL.PALETTE.SEARCH-007).
#[derive(Debug, Clone, Default)]
pub struct PaletteGuide {
    /// The commands that fit the present state, the most likely one first. Without a query those that
    /// can run stand above all others.
    pub first: Vec<CommandId>,
    /// Commands for whoever develops or operates the program: listed only for a query that begins their
    /// ID or is their title.
    pub by_name: BTreeSet<CommandId>,
}

impl PaletteGuide {
    fn hides(&self, def: &PaletteCommandDef, title: &str, query: &str) -> bool {
        let id = def.command.as_str();
        let area = def.command.name().split('.').next().unwrap_or_default();
        let named = (query.len() >= area.len() && id.starts_with(query)) || title.to_lowercase() == query;
        self.by_name.contains(&def.command) && !named
    }
}

/// Interactive command palette controller (`VIZ.SHELL.PALETTE.SEARCH`).
///
/// Holds the verified [`PaletteIndex`], local [`RecencyList`], memoised per-[`ContextGeneration`]
/// precondition verdicts, active search query, deterministic ranked [`PaletteEntry`] list,
/// keyboard selection cursor, and `PanelUi` / `AxTree` renderer.
pub struct CommandPalette {
    index: PaletteIndex,
    guide: PaletteGuide,
    recency: RecencyList,
    open: bool,
    query: String,
    cached_generation: Option<ContextGeneration>,
    raw_verdicts: Vec<Result<(), PreconditionFailure>>,
    cached_locale: Option<LanguageTag>,
    localized_haystacks: Vec<LocalizedHaystack>,
    resolved_verdicts: Vec<Result<(), ReasonMessage>>,
    results: Vec<PaletteEntry>,
    selected_index: Option<usize>,
}

impl fmt::Debug for CommandPalette {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CommandPalette")
            .field("visible_commands", &self.index.len())
            .field("open", &self.open)
            .field("query", &self.query)
            .field("cached_generation", &self.cached_generation)
            .field("results_len", &self.results.len())
            .field("selected_index", &self.selected_index)
            .finish()
    }
}

impl CommandPalette {
    /// Creates a closed [`CommandPalette`] over `index` and `recency`.
    pub fn new(index: PaletteIndex, recency: RecencyList) -> Self {
        let count = index.len();
        let localized_haystacks = index
            .commands()
            .iter()
            .map(|c| {
                let title_chars = normalize_text_chars(&c.fallback_title, MAX_CANDIDATE_TEXT_CHARS);
                let title_compact = compact_text_chars(&title_chars, MAX_CANDIDATE_TEXT_CHARS);
                LocalizedHaystack {
                    display_title: c.fallback_title.clone(),
                    title: FieldHaystack::from_chars(title_chars),
                    title_compact: FieldHaystack::from_chars(title_compact),
                    differs_from_english: false,
                }
            })
            .collect();
        let raw_verdicts = vec![Err(PreconditionFailure::Error(PreconditionError::EvaluatorMissing)); count];
        Self {
            index,
            guide: PaletteGuide::default(),
            recency,
            open: false,
            query: String::new(),
            cached_generation: None,
            raw_verdicts,
            cached_locale: None,
            localized_haystacks,
            resolved_verdicts: Vec::new(),
            results: Vec::new(),
            selected_index: None,
        }
    }

    /// Opens the palette, evaluates preconditions (memoised per `generation`), syncs localized
    /// titles and disabled reasons via `ui_text`, clears the query, and computes initial rankings.
    pub fn open(&mut self, generation: ContextGeneration, evaluator: &dyn PreconditionEvaluator, ui_text: &dyn UiText) {
        self.open = true;
        self.query.clear();
        self.refresh_context_inner(generation, evaluator, ui_text, true);
    }

    /// Opens the palette pre-populated with `initial_query` (supports contextual `···` handoff).
    pub fn open_with_query(
        &mut self,
        initial_query: &str,
        generation: ContextGeneration,
        evaluator: &dyn PreconditionEvaluator,
        ui_text: &dyn UiText,
    ) {
        self.open = true;
        self.query = sanitize_bounded_query(initial_query);
        self.refresh_context_inner(generation, evaluator, ui_text, true);
    }

    /// Closes the palette cleanly without emitting any bus command (`Esc`).
    pub fn close(&mut self) {
        self.open = false;
    }

    /// Returns `true` while the palette overlay is open.
    pub const fn is_open(&self) -> bool {
        self.open
    }

    /// Returns the reduced-motion-aware panel open transition (`REQ-VIZ.SHELL.THEME.SCALE-003`).
    pub fn open_transition(&self, tokens: &ThemeTokens, motion: MotionPolicy) -> Option<PanelTransition> {
        PanelTransition::panel_open(tokens, motion)
    }

    /// Refreshes precondition verdicts (strictly memoised per `generation`) and localized strings
    /// (strictly memoised per locale + generation), then recomputes ranked results.
    pub fn refresh_context(
        &mut self,
        generation: ContextGeneration,
        evaluator: &dyn PreconditionEvaluator,
        ui_text: &dyn UiText,
    ) {
        self.refresh_context_inner(generation, evaluator, ui_text, false);
    }

    fn refresh_context_inner(
        &mut self,
        generation: ContextGeneration,
        evaluator: &dyn PreconditionEvaluator,
        ui_text: &dyn UiText,
        reset_selection: bool,
    ) {
        let gen_changed = self.cached_generation != Some(generation);
        let locale_changed = self.cached_locale.as_ref() != Some(ui_text.locale());

        if gen_changed {
            self.raw_verdicts.clear();
            self.raw_verdicts.reserve(self.index.len());
            for cmd in self.index.commands() {
                self.raw_verdicts.push(evaluator.evaluate(cmd));
            }
            self.cached_generation = Some(generation);
        }

        if locale_changed {
            self.localized_haystacks.clear();
            self.localized_haystacks.reserve(self.index.len());
            for cmd in self.index.commands() {
                let display_title = resolve_message_or_fallback(ui_text, &cmd.title_id, &cmd.fallback_title);
                let differs_from_english = display_title != cmd.fallback_title;
                let title_chars = normalize_text_chars(&display_title, MAX_CANDIDATE_TEXT_CHARS);
                let title_compact = compact_text_chars(&title_chars, MAX_CANDIDATE_TEXT_CHARS);
                self.localized_haystacks.push(LocalizedHaystack {
                    display_title,
                    title: FieldHaystack::from_chars(title_chars),
                    title_compact: FieldHaystack::from_chars(title_compact),
                    differs_from_english,
                });
            }
            self.cached_locale = Some(ui_text.locale().clone());
        }

        if gen_changed || locale_changed || self.resolved_verdicts.len() != self.index.len() {
            self.resolved_verdicts.clear();
            self.resolved_verdicts.reserve(self.index.len());
            for (cmd, raw) in self.index.commands().iter().zip(self.raw_verdicts.iter()) {
                let resolved = match raw {
                    Ok(()) => Ok(()),
                    Err(failure) => Err(resolve_reason_message(failure, ui_text, &cmd.title_id)),
                };
                self.resolved_verdicts.push(resolved);
            }
        }

        self.recompute_results(reset_selection);
    }

    /// Forces the next [`Self::open`] or [`Self::refresh_context`] call to re-run preconditions,
    /// immediately clearing cached verdicts so `results()` and `execute_command()` stay fail-closed
    /// consistent until context is refreshed.
    pub fn invalidate_context(&mut self) {
        self.cached_generation = None;
        self.raw_verdicts.clear();
        self.resolved_verdicts.clear();
        if !self.results.is_empty() {
            self.recompute_results(false);
        }
    }

    /// Underlying verified [`PaletteIndex`].
    pub fn index(&self) -> &PaletteIndex {
        &self.index
    }

    /// Sets what comes first and what is left out, and ranks again.
    pub fn set_guide(&mut self, guide: PaletteGuide) {
        self.guide = guide;
        self.recompute_results(false);
    }

    /// Current local [`RecencyList`].
    pub fn recency(&self) -> &RecencyList {
        &self.recency
    }

    /// Mutable access to the local [`RecencyList`].
    pub fn recency_mut(&mut self) -> &mut RecencyList {
        &mut self.recency
    }

    /// Records a successfully executed command ID in local recency and updates ranking order.
    pub fn record_recency(&mut self, command: CommandId) {
        self.recency.record(command);
        self.recompute_results(false);
    }

    /// Current sanitized query text.
    pub fn query(&self) -> &str {
        &self.query
    }

    /// Replaces the active search query (UTF-8-safely bounded & C6-sanitized) and re-ranks cached
    /// entries with zero precondition evaluator calls (`REQ-003`, `REQ-005`).
    pub fn set_query(&mut self, query: &str) {
        self.query = sanitize_bounded_query(query);
        self.recompute_results(true);
    }

    /// Appends one typed character to the active search query and re-ranks (`AC-5`).
    pub fn push_char(&mut self, ch: char) {
        let mut next = self.query.clone();
        next.push(ch);
        self.query = sanitize_bounded_query(&next);
        self.recompute_results(true);
    }

    /// Removes the last Unicode scalar value from the query (`Backspace`) and re-ranks.
    pub fn pop_char(&mut self) {
        let _ = self.query.pop();
        self.recompute_results(true);
    }

    /// Current deterministically ranked results.
    pub fn results(&self) -> &[PaletteEntry] {
        &self.results
    }

    /// Active keyboard cursor index into [`Self::results`], if any.
    pub const fn selected_index(&self) -> Option<usize> {
        self.selected_index
    }

    /// Active keyboard-selected [`PaletteEntry`], if any (including disabled entries so users can
    /// inspect refusal reasons via keyboard per `UX.COMP.CMD` REQ-004).
    pub fn selected_entry(&self) -> Option<&PaletteEntry> {
        self.selected_index.and_then(|idx| self.results.get(idx))
    }

    /// Moves keyboard selection down by one entry (clamped safely at the last entry).
    pub fn move_selection_down(&mut self) {
        if self.results.is_empty() {
            self.selected_index = None;
            return;
        }
        let last = self.results.len() - 1;
        self.selected_index = Some(match self.selected_index {
            Some(idx) if idx < last => idx + 1,
            Some(_) => last,
            None => 0,
        });
    }

    /// Moves keyboard selection up by one entry (clamped safely at `0`).
    pub fn move_selection_up(&mut self) {
        if self.results.is_empty() {
            self.selected_index = None;
            return;
        }
        self.selected_index = Some(match self.selected_index {
            Some(idx) => idx.saturating_sub(1),
            None => 0,
        });
    }

    /// Moves keyboard selection to the first entry (`Home`).
    pub fn move_selection_first(&mut self) {
        self.selected_index = if self.results.is_empty() { None } else { Some(0) };
    }

    /// Moves keyboard selection to the last entry (`End`).
    pub fn move_selection_last(&mut self) {
        self.selected_index = self.results.len().checked_sub(1);
    }

    /// Executes the currently selected entry (if any) via [`Self::execute_command`].
    pub fn execute_selected(&mut self, bus: &mut ShellBus) -> Result<Option<PaletteExecution>, PaletteError> {
        let Some(cmd) = self.selected_entry().map(|e| e.command.clone()) else {
            return Ok(None);
        };
        self.execute_command(&cmd, bus).map(Some)
    }

    /// Executes `command` through the single [`ShellBus::submit`] path (`REQ-004`, `AC-4`):
    /// - Unknown / out-of-scope command -> `Err(PaletteError::UnknownCommand)` (0 bus calls).
    /// - Disabled command -> `Ok(PaletteExecution::Disabled { .. })` (0 bus calls, 0 recency update).
    /// - Enabled command requiring parameters -> `Ok(PaletteExecution::NeedsForm { .. })` (0 bus calls).
    /// - Enabled no-parameter command -> submits `{}` via [`ShellBus::submit`], updates local
    ///   [`RecencyList`] only on non-refused outcomes, and returns `PaletteExecution::Submitted`.
    pub fn execute_command(
        &mut self,
        command: &CommandId,
        bus: &mut ShellBus,
    ) -> Result<PaletteExecution, PaletteError> {
        let Some(&idx) = self.index.by_id.get(command) else {
            return Err(PaletteError::UnknownCommand(command.as_str().to_string()));
        };
        if self.cached_generation.is_none() {
            // Fail closed if context has not been evaluated (or was invalidated) for a command that declares preconditions.
            if let Some(def) = self.index.commands.get(idx) {
                if !def.preconditions.is_empty() {
                    let ui = crate::theme::CatalogUiText::bundled_english();
                    let reason = resolve_reason_message(
                        &PreconditionFailure::Error(PreconditionError::EvaluatorMissing),
                        &ui,
                        &def.title_id,
                    );
                    return Ok(PaletteExecution::Disabled { command: command.clone(), reason });
                }
            }
        } else if let Some(Err(reason)) = self.resolved_verdicts.get(idx) {
            return Ok(PaletteExecution::Disabled { command: command.clone(), reason: reason.clone() });
        }
        let Some(def) = self.index.commands.get(idx) else {
            return Err(PaletteError::UnknownCommand(command.as_str().to_string()));
        };
        if def.requires_form {
            return Ok(PaletteExecution::NeedsForm {
                command: def.command.clone(),
                params_schema: def.params_schema.clone(),
                required_params: def.required_params.clone(),
            });
        }

        let envelope = bus.submit(command.clone(), CValue::Obj(BTreeMap::new()));
        if is_non_refused_outcome(&envelope.outcome) {
            self.recency.record(command.clone());
            self.recompute_results(false);
        }
        Ok(PaletteExecution::Submitted(envelope))
    }

    /// Submits `command` with form-validated `params` through [`ShellBus::submit`] (continuation
    /// hook after `VIZ.SHELL.PALETTE.FORMS` completes argument entry), respecting enabled state.
    pub fn execute_with_params(
        &mut self,
        command: &CommandId,
        params: CValue,
        bus: &mut ShellBus,
    ) -> Result<PaletteExecution, PaletteError> {
        let Some(&idx) = self.index.by_id.get(command) else {
            return Err(PaletteError::UnknownCommand(command.as_str().to_string()));
        };
        if self.cached_generation.is_none() {
            if let Some(def) = self.index.commands.get(idx) {
                if !def.preconditions.is_empty() {
                    let ui = crate::theme::CatalogUiText::bundled_english();
                    let reason = resolve_reason_message(
                        &PreconditionFailure::Error(PreconditionError::EvaluatorMissing),
                        &ui,
                        &def.title_id,
                    );
                    return Ok(PaletteExecution::Disabled { command: command.clone(), reason });
                }
            }
        } else if let Some(Err(reason)) = self.resolved_verdicts.get(idx) {
            return Ok(PaletteExecution::Disabled { command: command.clone(), reason: reason.clone() });
        }
        let envelope = bus.submit(command.clone(), params);
        if is_non_refused_outcome(&envelope.outcome) {
            self.recency.record(command.clone());
            self.recompute_results(false);
        }
        Ok(PaletteExecution::Submitted(envelope))
    }

    /// Renders the palette through [`PanelUi`] with [`DEFAULT_MAX_VISIBLE_ROWS`] visible rows
    /// (`REQ-006`, `AC-5`, `L10N-001`).
    pub fn render_ui(&self, ui: &mut PanelUi) {
        self.render_ui_capped(ui, DEFAULT_MAX_VISIBLE_ROWS);
    }

    /// Renders the palette through [`PanelUi`] capped to `max_visible_rows.clamp(1, MAX_VISIBLE_ROWS_CAP)`.
    pub fn render_ui_capped(&self, ui: &mut PanelUi, max_visible_rows: usize) {
        let cap = max_visible_rows.clamp(1, MAX_VISIBLE_ROWS_CAP);

        if let Some(title_msg) = fallback_palette_msg_id(MSG_PALETTE_TITLE) {
            ui.heading("title", title_msg, None);
        }
        if let Some(search_msg) = fallback_palette_msg_id(MSG_PALETTE_SEARCH) {
            ui.ax_text_field("query", search_msg, &self.query, false, false, None);
        }

        // Polite live-region status announcing active disabled reason or result count.
        if let Some(Err(reason)) = self.selected_entry().map(|e| &e.enabled) {
            if let Some(dis_msg) = fallback_palette_msg_id(MSG_PALETTE_DISABLED) {
                let loc = ui.message(&dis_msg, &Args::new().with_text("reason", &reason.text));
                ui.ax_live_status("status", loc, LiveRegion::Polite);
            }
        } else if self.results.is_empty() {
            if let Some(none_msg) = fallback_palette_msg_id(MSG_PALETTE_NO_MATCHES) {
                ui.ax_live_status("status", none_msg, LiveRegion::Polite);
            }
        } else if let Some(matches_msg) = fallback_palette_msg_id(MSG_PALETTE_MATCHES) {
            let count_i64 = i64::try_from(self.results.len()).unwrap_or(i64::MAX);
            let loc = ui.message(&matches_msg, &Args::new().with_ui_number("count", UiNumber::Count(count_i64)));
            ui.ax_live_status("status", loc, LiveRegion::Polite);
        }

        let total = self.results.len();
        let list_state = if total == 0 { "empty".to_string() } else { format!("count={total}") };
        let Some(commands_msg) = fallback_palette_msg_id(MSG_PALETTE_COMMANDS) else {
            return;
        };

        let (start, end) = visible_window(total, self.selected_index, cap);
        ui.ax_list("list", commands_msg, &list_state, |ui| {
            if total == 0 {
                if let Some(none_msg) = fallback_palette_msg_id(MSG_PALETTE_NO_MATCHES) {
                    ui.text("no_matches", none_msg, UiStyleToken::TextPrimary, UiStyleToken::SurfaceRaised);
                }
                return;
            }
            for (offset, entry) in self.results[start..end].iter().enumerate() {
                let idx = start + offset;
                let is_enabled = entry.enabled.is_ok();
                let is_selected = self.selected_index == Some(idx);
                let description = entry.enabled.as_ref().err().map(|r| r.text.as_str());
                let reason_code = entry.enabled.as_ref().err().and_then(|r| r.reason_code.clone());
                let position = Some(AxPositionMeta {
                    position_in_set: Some(u32::try_from(idx.saturating_add(1)).unwrap_or(u32::MAX)),
                    size_of_set: Some(u32::try_from(total).unwrap_or(u32::MAX)),
                    ..AxPositionMeta::default()
                });
                let state = build_entry_state_summary(entry);
                let label = LocalizedText::new(entry.title.clone(), entry.display_title.as_str());
                ui.ax_list_item_described(
                    entry.command.as_str(),
                    label,
                    Some(entry.command.clone()),
                    is_enabled,
                    Some(is_selected),
                    description,
                    reason_code,
                    position,
                    &state,
                );
            }
        });
    }

    /// Creates a registerable [`PanelDecl`] (`viz.palette`) backed by a shared [`CommandPalette`]
    /// without altering [`crate::dock::DockHost::register_demo_panels`].
    pub fn panel_decl(palette: Arc<Mutex<CommandPalette>>, max_visible_rows: usize) -> Result<PanelDecl, DockError> {
        Ok(PanelDecl {
            id: PanelId::parse(PALETTE_PANEL_ID)?,
            owning_crate: "fid-shell".to_string(),
            title: MessageId::parse(MSG_PALETTE_TITLE)?,
            default_area: DockArea::Top,
            is_viewport: false,
            redact_in_capture: false,
            render: Box::new(move |ui| {
                let guard = palette.lock().unwrap_or_else(PoisonError::into_inner);
                guard.render_ui_capped(ui, max_visible_rows);
            }),
        })
    }

    fn build_recency_ranks(&self) -> Vec<usize> {
        let mut ranks = vec![usize::MAX; self.index.len()];
        for (rank, cmd) in self.recency.entries().iter().enumerate() {
            if let Some(&idx) = self.index.by_id.get(cmd) {
                if let Some(slot) = ranks.get_mut(idx) {
                    *slot = rank;
                }
            }
        }
        ranks
    }

    fn recompute_results(&mut self, reset_selection: bool) {
        let prev_selected_cmd = if reset_selection { None } else { self.selected_entry().map(|e| e.command.clone()) };
        let (tokens, full_query, compact_query) = parse_query_tokens(&self.query);
        let token_masks: Vec<u64> = tokens.iter().map(|t| compute_char_mask(t)).collect();
        let full_mask = compute_char_mask(&full_query);
        let compact_mask = compute_char_mask(&compact_query);
        let recency_ranks = self.build_recency_ranks();

        let mut scored: Vec<(i64, usize, usize)> = Vec::with_capacity(self.index.len());
        let cmds = self.index.commands();

        let asked: String = full_query.iter().collect();
        let hidden = |idx: usize| {
            let title = self.localized_haystacks.get(idx).map_or("", |h| h.display_title.as_str());
            cmds.get(idx).is_none_or(|def| self.guide.hides(def, title, &asked))
        };

        if tokens.is_empty() {
            let first = self.guide.first.iter().enumerate();
            let first: BTreeMap<&CommandId, usize> = first.rev().map(|(at, c)| (c, at)).collect();
            for (idx, &rank) in recency_ranks.iter().enumerate().filter(|(idx, _)| !hidden(*idx)) {
                let r_opt = if rank == usize::MAX { None } else { Some(rank) };
                let at = cmds.get(idx).and_then(|c| first.get(&c.command));
                let runs = self.resolved_verdicts.get(idx).is_some_and(Result::is_ok);
                // The next step stays the next step, whatever was run last.
                let ahead = at.filter(|_| runs).map(|&at| 1_000_000 - i64::try_from(at).unwrap_or(0));
                scored.push((ahead.unwrap_or_else(|| recency_bonus(r_opt)), rank, idx));
            }
        } else {
            // Words and names first. Only when nothing is called so, a part of a word or a word of a
            // description will do.
            for found in [Found::AtWord, Found::Inside] {
                for (idx, (&rank, (idx_cmd, loc))) in
                    recency_ranks.iter().zip(self.index.indexed.iter().zip(self.localized_haystacks.iter())).enumerate()
                {
                    if hidden(idx) {
                        continue;
                    }
                    let mut total_score: i64 = 0;
                    let mut all_matched = true;
                    for (tok, &tok_mask) in tokens.iter().zip(token_masks.iter()) {
                        if let Some(s) = score_token_against_command(tok, tok_mask, idx_cmd, loc, found) {
                            total_score = total_score.saturating_add(s);
                        } else {
                            all_matched = false;
                            break;
                        }
                    }
                    if !all_matched {
                        continue;
                    }

                    // Multi-token full-phrase bonus so contiguous multi-word matches beat scattered hits.
                    if tokens.len() > 1
                        && (score_field(&full_query, full_mask, &loc.title, 0, false, Found::Inside).is_some()
                            || (loc.differs_from_english
                                && score_field(
                                    &full_query,
                                    full_mask,
                                    &idx_cmd.english_title,
                                    0,
                                    false,
                                    Found::Inside,
                                )
                                .is_some())
                            || (!compact_query.is_empty()
                                && (score_field(
                                    &compact_query,
                                    compact_mask,
                                    &loc.title_compact,
                                    0,
                                    false,
                                    Found::Inside,
                                )
                                .is_some()
                                    || score_field(
                                        &compact_query,
                                        compact_mask,
                                        &idx_cmd.verb_compact,
                                        0,
                                        false,
                                        Found::Inside,
                                    )
                                    .is_some())))
                    {
                        total_score = total_score.saturating_add(500);
                    }

                    let r_opt = if rank == usize::MAX { None } else { Some(rank) };
                    total_score = total_score.saturating_add(recency_bonus(r_opt));
                    // Of what is called alike, the step that fits now comes first.
                    let step = cmds.get(idx).and_then(|c| self.guide.first.iter().position(|f| *f == c.command));
                    if let Some(step) = step {
                        let titled = |(tok, mask): (&Vec<char>, &u64)| {
                            score_field(tok, *mask, &loc.title, 0, false, Found::AtWord).is_some()
                        };
                        // One whose title has every word is what was asked for, before all that only sounds like it.
                        let is_titled = tokens.iter().zip(&token_masks).all(titled);
                        let ahead = if is_titled { 100_000 - i64::try_from(step).unwrap_or(0) } else { FITS_NOW };
                        total_score = total_score.saturating_add(ahead);
                    }
                    scored.push((total_score, rank, idx));
                }
                if !scored.is_empty() {
                    break;
                }
            }
        }

        let has_fresh_context = self.cached_generation.is_some();
        let resolved = &self.resolved_verdicts;
        scored.sort_by(|&(score_a, rank_a, idx_a), &(score_b, rank_b, idx_b)| {
            score_b
                .cmp(&score_a)
                .then_with(|| rank_a.cmp(&rank_b))
                .then_with(|| {
                    let en_a = if has_fresh_context {
                        resolved.get(idx_a).is_some_and(Result::is_ok)
                    } else {
                        cmds.get(idx_a).is_some_and(|c| c.preconditions.is_empty())
                    };
                    let en_b = if has_fresh_context {
                        resolved.get(idx_b).is_some_and(Result::is_ok)
                    } else {
                        cmds.get(idx_b).is_some_and(|c| c.preconditions.is_empty())
                    };
                    en_b.cmp(&en_a)
                })
                .then_with(|| {
                    let dep_a = cmds.get(idx_a).is_some_and(PaletteCommandDef::is_deprecated);
                    let dep_b = cmds.get(idx_b).is_some_and(PaletteCommandDef::is_deprecated);
                    dep_a.cmp(&dep_b)
                })
                .then_with(|| match (cmds.get(idx_a), cmds.get(idx_b)) {
                    (Some(a), Some(b)) => a
                        .command
                        .name()
                        .as_bytes()
                        .cmp(b.command.name().as_bytes())
                        .then_with(|| a.command.major().cmp(&b.command.major())),
                    _ => Ordering::Equal,
                })
        });

        self.results.clear();
        self.results.reserve(scored.len());
        let mut fallback_ui: Option<crate::theme::CatalogUiText> = None;
        for (score, _rank, idx) in scored {
            let Some(cmd) = cmds.get(idx) else {
                continue;
            };
            let display_title = self
                .localized_haystacks
                .get(idx)
                .map_or_else(|| cmd.fallback_title.clone(), |h| h.display_title.clone());
            let enabled = if has_fresh_context {
                match self.resolved_verdicts.get(idx) {
                    Some(Ok(())) => Ok(()),
                    Some(Err(reason)) => Err(reason.clone()),
                    None if cmd.preconditions.is_empty() => Ok(()),
                    None => {
                        let ui = fallback_ui.get_or_insert_with(crate::theme::CatalogUiText::bundled_english);
                        Err(resolve_reason_message(
                            &PreconditionFailure::Error(PreconditionError::EvaluatorMissing),
                            ui,
                            &cmd.title_id,
                        ))
                    }
                }
            } else if cmd.preconditions.is_empty() {
                Ok(())
            } else {
                let ui = fallback_ui.get_or_insert_with(crate::theme::CatalogUiText::bundled_english);
                Err(resolve_reason_message(
                    &PreconditionFailure::Error(PreconditionError::EvaluatorMissing),
                    ui,
                    &cmd.title_id,
                ))
            };
            self.results.push(PaletteEntry {
                command: cmd.command.clone(),
                title: cmd.title_id.clone(),
                display_title,
                class: cmd.class,
                enabled,
                deprecated: cmd.is_deprecated(),
                human_only: cmd.human_only,
                requires_form: cmd.requires_form,
                score,
            });
        }

        if self.results.is_empty() {
            self.selected_index = None;
        } else if let Some(prev_cmd) = prev_selected_cmd {
            if let Some(new_idx) = self.results.iter().position(|e| e.command == prev_cmd) {
                self.selected_index = Some(new_idx);
            } else {
                self.selected_index = Some(0);
            }
        } else {
            self.selected_index = Some(0);
        }
    }
}

fn visible_window(total: usize, selected: Option<usize>, cap: usize) -> (usize, usize) {
    if total <= cap {
        return (0, total);
    }
    let sel = selected.unwrap_or(0).min(total.saturating_sub(1));
    if sel < cap {
        (0, cap)
    } else {
        let end = sel + 1;
        (end - cap, end)
    }
}

fn build_entry_state_summary(entry: &PaletteEntry) -> String {
    let mut parts = Vec::with_capacity(4);
    parts.push(format!("class={}", entry.class.as_str()));
    parts.push(if entry.enabled.is_ok() { "enabled".to_string() } else { "disabled".to_string() });
    if entry.deprecated {
        parts.push("deprecated".to_string());
    }
    if entry.human_only {
        parts.push("human_only".to_string());
    }
    if entry.requires_form {
        parts.push("form".to_string());
    }
    parts.join(",")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn utf8_truncation_never_splits_multibyte_chars() {
        let s = "äöü日本語🎯";
        for cap in 0..=s.len() + 2 {
            let cut = truncate_utf8_bytes(s, cap);
            assert!(cut.len() <= cap);
            assert!(s.starts_with(cut));
        }
    }

    #[test]
    fn visible_window_keeps_selected_row_in_bounds() {
        assert_eq!(visible_window(0, None, 12), (0, 0));
        assert_eq!(visible_window(5, Some(2), 12), (0, 5));
        assert_eq!(visible_window(50, Some(0), 12), (0, 12));
        assert_eq!(visible_window(50, Some(11), 12), (0, 12));
        assert_eq!(visible_window(50, Some(12), 12), (1, 13));
        assert_eq!(visible_window(50, Some(49), 12), (38, 50));
    }

    #[test]
    fn normalize_precondition_message_id_handles_single_and_multi_segment() {
        assert_eq!(
            normalize_precondition_message_id("precondition.align.requires_selection").as_ref().map(MessageId::as_str),
            Some("precondition.align.requires_selection")
        );
        assert_eq!(
            normalize_precondition_message_id("unadopted_version").as_ref().map(MessageId::as_str),
            Some("precondition.unadopted_version")
        );
        assert!(normalize_precondition_message_id("Invalid.Key").is_none());
        assert!(normalize_precondition_message_id("").is_none());
    }
}
