//! The workflow rail (`viz.rail`, spec leaf `VIZ.SHELL.DOCK.RAIL`): the steps of a job, and how
//! far the project is. A step is done because the project holds what the step makes, so the rail is
//! right after an undo, a replay or a reopened project. It keeps no state of its own and runs
//! nothing: a press on a step asks for the form of the command that starts it.

use crate::error::DockError;
use crate::panel::{DockArea, MessageId, PanelDecl, PanelId, PanelUi, UiStyleToken};
use crate::theme::{Args, UiNumber};
use crate::tree::{ElementState, ProblemDiagnostic, ResultOutcome, TreeRowModel};
use fid_canon::CValue;
use fid_types::CommandId;
use fid_view_state::state::visib::{EntityFacts, EntityQuery};
use fid_view_state::state::EntityId;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex, PoisonError};

/// Panel ID of the rail.
pub const RAIL_PANEL_ID: &str = "viz.rail";
/// Format name of a rail description.
pub const RAIL_FORMAT: &str = "fid-rail@1";
/// Most steps of one rail.
pub const MAX_RAIL_STEPS: usize = 32;
/// Largest accepted description, in bytes.
pub const MAX_RAIL_BYTES: usize = 256 * 1024;

/// Why a description is refused.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RailError(pub String);
impl std::fmt::Display for RailError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "rail: {}", self.0)
    }
}
impl std::error::Error for RailError {}

/// One step of a job, as an application describes it.
#[derive(Debug, Clone, PartialEq)]
pub struct RailStep {
    pub id: String,
    pub title: MessageId,
    /// The elements that the step makes, or what is wrong with the query that names them.
    pub done_when: Result<EntityQuery, String>,
    /// The command whose form opens when the step is chosen.
    pub start: CommandId,
}

/// The steps of a job, in order.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct RailSpec {
    pub steps: Vec<RailStep>,
}

impl RailSpec {
    /// Reads a description. A step with a query that cannot be read is kept, and shown as
    /// unavailable; any other fault refuses the whole description.
    pub fn from_json_bytes(bytes: &[u8]) -> Result<Self, RailError> {
        let bad = |why: &str| RailError(why.to_string());
        let doc = fid_canon::parse_with_limits(bytes, MAX_RAIL_BYTES, 8).map_err(|e| RailError(e.to_string()))?;
        let CValue::Obj(doc) = doc else { return Err(bad("an object is expected")) };
        if doc.get("format") != Some(&CValue::Str(RAIL_FORMAT.into())) {
            return Err(bad("the format is not fid-rail@1"));
        }
        let Some(CValue::Arr(rows)) = doc.get("steps") else { return Err(bad("steps is a list")) };
        if rows.len() > MAX_RAIL_STEPS {
            return Err(bad("too many steps"));
        }
        let mut seen = BTreeSet::new();
        let mut steps = Vec::with_capacity(rows.len());
        for row in rows {
            let text = |key: &str| match row {
                CValue::Obj(o) => match o.get(key) {
                    Some(CValue::Str(s)) => Ok(s.as_str()),
                    _ => Err(RailError(format!("a step needs the text {key}"))),
                },
                _ => Err(bad("a step is an object")),
            };
            let id = text("id")?;
            let plain = !id.is_empty() && id.len() <= 64 && id.bytes().all(|b| b.is_ascii_lowercase() || b == b'_');
            if !plain || !seen.insert(id.to_string()) {
                return Err(RailError(format!("{id:?} is not a new step ID")));
            }
            steps.push(RailStep {
                id: id.to_string(),
                title: MessageId::parse(text("title")?).map_err(|e| RailError(e.to_string()))?,
                done_when: EntityQuery::parse(text("done_when")?).map_err(|e| e.to_string()),
                start: CommandId::parse(text("start")?).map_err(|e| RailError(e.to_string()))?,
            });
        }
        Ok(Self { steps })
    }
}

/// How far a step is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum StepState {
    /// The project holds nothing that the step makes.
    Todo,
    /// It holds something, and all of it has an up-to-date result.
    Done,
    /// It holds something that is out of date.
    Outdated,
    /// Something of it could not be computed.
    Failed,
    /// The query of the step cannot be read.
    Unavailable,
}

impl StepState {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Todo => "todo",
            Self::Done => "done",
            Self::Outdated => "outdated",
            Self::Failed => "failed",
            Self::Unavailable => "unavailable",
        }
    }
    const fn glyph(self) -> &'static str {
        match self {
            Self::Todo => "[ ]",
            Self::Done => "[x]",
            Self::Outdated => "[~]",
            Self::Failed => "[!]",
            Self::Unavailable => "[!]",
        }
    }
    const fn message(self) -> &'static str {
        match self {
            Self::Todo => "rail.state.todo",
            Self::Done => "rail.state.done",
            Self::Outdated => "rail.state.outdated",
            Self::Failed => "rail.state.failed",
            Self::Unavailable => "rail.state.unavailable",
        }
    }
    const fn token(self) -> UiStyleToken {
        match self {
            Self::Todo => UiStyleToken::TextSecondary,
            Self::Done => UiStyleToken::StatusConforms,
            Self::Outdated => UiStyleToken::StatusStale,
            Self::Failed | Self::Unavailable => UiStyleToken::StatusNonconforms,
        }
    }
}

/// A step with its state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StepStatus {
    pub state: StepState,
    /// A step before this one is not done yet. This is advice: the step can still be chosen.
    pub blocked: bool,
    /// It is done, and an earlier attempt failed.
    pub failed_before: bool,
    /// It was done for a part of what it is for; the state is [`StepState::Todo`].
    pub partly: bool,
}

/// What the elements of a project say about the steps beside their own states. It is worked out from the document
/// each time and never kept.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RailFacts {
    /// Elements that a later attempt replaced, which succeeded (REQ-VIZ.SHELL.DOCK.RAIL-005).
    pub replaced: BTreeSet<String>,
    /// Steps that have results, but none yet for something that the step before made: `Todo`; or only older ones:
    /// `Outdated` (REQ-VIZ.SHELL.DOCK.RAIL-006).
    pub behind: BTreeMap<String, StepState>,
}

/// The state of every step for the elements of a project (REQ-VIZ.SHELL.DOCK.RAIL-001, -002, -004).
pub fn evaluate(spec: &RailSpec, elements: &[TreeRowModel]) -> Vec<StepStatus> {
    evaluate_with(spec, elements, &RailFacts::default())
}

/// The same, where elements that were replaced say nothing about the state of their step, and a step that is behind
/// the one before it is not done.
pub fn evaluate_with(spec: &RailSpec, elements: &[TreeRowModel], more: &RailFacts) -> Vec<StepStatus> {
    let facts: Vec<_> = elements
        .iter()
        .filter_map(|row| Some((facts(row)?, row.state, more.replaced.contains(&row.entity_id))))
        .collect();
    let mut open = false;
    let mut out = Vec::with_capacity(spec.steps.len());
    for step in &spec.steps {
        let mut failed = false;
        let state = match &step.done_when {
            Err(_) => StepState::Unavailable,
            Ok(query) => {
                // An element that is out of date, failed or has no result yet counts for the step
                // whatever status the query asks for: the step was begun, and is not done.
                let any = query.for_any_status();
                let mut unfinished = false;
                let worst = facts.iter().fold(StepState::Todo, |worst, (e, state, is_replaced)| {
                    if *is_replaced {
                        failed |= *state == ElementState::Failed && any.matches(e);
                        return worst;
                    }
                    let now = match state {
                        ElementState::Failed if any.matches(e) => StepState::Failed,
                        ElementState::NotComputed if any.matches(e) => {
                            unfinished = true;
                            StepState::Todo
                        }
                        ElementState::Outdated if any.matches(e) => StepState::Outdated,
                        ElementState::Current if e.status == "stale" && any.matches(e) => StepState::Outdated,
                        ElementState::Current if e.status != "stale" && query.matches(e) => StepState::Done,
                        _ => StepState::Todo,
                    };
                    worst.max(now)
                });
                if unfinished && worst == StepState::Done {
                    StepState::Todo
                } else {
                    worst
                }
            }
        };
        let behind = more.behind.get(&step.id).filter(|_| state == StepState::Done);
        let state = behind.copied().unwrap_or(state);
        let partly = behind.is_some() && state == StepState::Todo;
        out.push(StepStatus { state, blocked: open, failed_before: failed && state == StepState::Done, partly });
        open |= state != StepState::Done;
    }
    out
}

fn facts(row: &TreeRowModel) -> Option<EntityFacts<'_>> {
    Some(EntityFacts {
        id: EntityId::parse(&row.entity_id).ok()?,
        kind: &row.kind,
        status: match row.status {
            ResultOutcome::Stale => "stale",
            ResultOutcome::NotEvaluated => "not_evaluated",
            other => other.as_str(),
        },
        name: &row.name,
        tags: &[],
        bounds: None,
    })
}

/// The rail panel.
#[derive(Debug, Clone, Default)]
pub struct WorkflowRail {
    spec: RailSpec,
    statuses: Vec<StepStatus>,
}

impl WorkflowRail {
    /// A rail for a job, with nothing done yet.
    pub fn new(spec: RailSpec) -> Self {
        let statuses = evaluate(&spec, &[]);
        Self { spec, statuses }
    }
    pub const fn spec(&self) -> &RailSpec {
        &self.spec
    }
    pub fn statuses(&self) -> &[StepStatus] {
        &self.statuses
    }
    /// Reads the steps from the elements of the project again.
    pub fn update(&mut self, elements: &[TreeRowModel]) {
        self.update_with(elements, &RailFacts::default());
    }
    /// The same, with what else the document says about the steps.
    pub fn update_with(&mut self, elements: &[TreeRowModel], more: &RailFacts) {
        self.statuses = evaluate_with(&self.spec, elements, more);
    }

    /// The command whose form to open for a step. The rail submits nothing itself (REQ-003).
    pub fn start_of(&self, step: &str) -> Option<&CommandId> {
        self.spec.steps.iter().find(|s| s.id == step).map(|s| &s.start)
    }

    /// Steps that cannot be read, for the problems panel.
    pub fn diagnostics(&self) -> Vec<ProblemDiagnostic> {
        let fault = |s: &RailStep| {
            let why = s.done_when.as_ref().err()?;
            Some(ProblemDiagnostic::new("QueryInvalid", "viz.rail", format!("{}: {why}", s.id)))
        };
        self.spec.steps.iter().filter_map(fault).collect()
    }

    pub fn render_ui(&self, ui: &mut PanelUi) {
        ui.heading("title", msg("panel.viz.rail.title"), None);
        let count = i64::try_from(self.spec.steps.len()).unwrap_or(i64::MAX);
        for (index, (step, status)) in self.spec.steps.iter().zip(&self.statuses).enumerate() {
            let number = i64::try_from(index).unwrap_or(i64::MAX).saturating_add(1);
            let title = ui.message(&step.title, &Args::empty());
            let args = Args::new()
                .with_ui_number("number", UiNumber::Count(number))
                .with_ui_number("count", UiNumber::Count(count))
                .with_text("title", title.as_str());
            let label = ui.message(&msg("rail.step"), &args);
            ui.with_scope(&step.id, |ui| {
                let state = match (status.state, status.blocked) {
                    (StepState::Todo, true) => "todo, blocked".to_string(),
                    (state, _) => state.as_str().to_string(),
                };
                ui.ax_action("start", label, step.start.clone(), &state);
                let word = msg(match status {
                    s if s.failed_before => "rail.state.done_again",
                    s if s.partly => "rail.state.partly",
                    s => s.state.message(),
                });
                ui.ax_status_chip(
                    "state",
                    status.state.glyph(),
                    word.clone(),
                    status.state.token(),
                    UiStyleToken::SurfaceRaised,
                    Some(word),
                    None,
                );
            });
        }
    }

    /// Creates a registerable [`PanelDecl`] (`viz.rail`) backed by a shared rail.
    pub fn panel_decl(rail: Arc<Mutex<Self>>) -> Result<PanelDecl, DockError> {
        Ok(PanelDecl {
            id: PanelId::parse(RAIL_PANEL_ID)?,
            owning_crate: "fid-shell".to_string(),
            title: MessageId::parse("panel.viz.rail.title")?,
            default_area: DockArea::Top,
            is_viewport: false,
            redact_in_capture: false,
            render: Box::new(move |ui| rail.lock().unwrap_or_else(PoisonError::into_inner).render_ui(ui)),
        })
    }
}

fn msg(id: &'static str) -> MessageId {
    MessageId::parse(id).unwrap_or_else(|_| MessageId::fallback_form_error())
}
