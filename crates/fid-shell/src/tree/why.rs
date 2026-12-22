//! Why? panel (`viz.why`): the provenance, uncertainty and decision behind one result
//! (`VIZ.SHELL.TREE.WHY`, REQ-001..REQ-005).
//!
//! The panel shows what the record says and what an [`ExplanationSource`] adds to it. It computes
//! nothing. Every sentence is a catalog message; values from the record are message arguments and
//! so are sanitised as untrusted text (C6). Standards appear only as designator, edition and clause.

use crate::a11y::{AxRole, InspectionNode, ReasonCode, StandardsRef};
use crate::error::DockError;
use crate::palette::{PaletteIndex, PreconditionEvaluator};
use crate::panel::{DockArea, MessageId, PanelDecl, PanelId, PanelUi, UiStyleToken};
use crate::theme::{Args, UiText};
use crate::tree::problems::{FixActivation, FixService};
use crate::tree::results::{ResultRow, ResultsPanel, WhyRequest};
use crate::ShellBus;
use fid_canon::CValue;
use fid_kunc::EvidenceClass;
use fid_types::CommandId;
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, PoisonError};

/// Panel ID of the Why? panel.
pub const WHY_PANEL_ID: &str = "viz.why";
/// The command that recomputes the recorded steps (`CORE.RPL.EXEC.REPORT`).
pub const REPLAY_RESULT_CMD: &str = "journal.replay_exact@1";
/// The most sections, and lines in one section, that one explanation shows.
pub const MAX_EXPLANATION_ITEMS: usize = 64;

/// The record an [`ExplanationSource`] explains.
pub type ResultRecordRef = ResultRow;

/// One sentence of an explanation: a catalog message, never prose.
#[derive(Debug, Clone, PartialEq)]
pub struct ExplanationLine {
    pub message: MessageId,
    /// Values for the message; text values are untrusted and sanitised when shown.
    pub args: Args,
    pub standards_ref: Option<StandardsRef>,
}

/// A titled group of sentences.
#[derive(Debug, Clone, PartialEq)]
pub struct ExplanationSection {
    pub title: MessageId,
    pub lines: Vec<ExplanationLine>,
}

/// What a domain says about one result.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Explanation {
    pub sections: Vec<ExplanationSection>,
}

/// A domain that can explain results (`UNC.UEC.EXPL`, `UNC.DEC.DEFAULT` and others).
pub trait ExplanationSource: Send + Sync {
    /// The explanation of `record`, or `None` when this source has nothing to say about it.
    fn explain(&self, record: &ResultRecordRef) -> Option<Explanation>;
}

/// The Why? panel.
pub struct WhyPanel {
    fixes: Arc<FixService>,
    sources: Vec<Arc<dyn ExplanationSource>>,
    record: Option<ResultRow>,
    explanations: Vec<Explanation>,
    branch: Option<String>,
}

impl WhyPanel {
    /// An empty panel that offers the fix actions of `fixes`.
    pub fn new(fixes: Arc<FixService>) -> Self {
        Self { fixes, sources: Vec::new(), record: None, explanations: Vec::new(), branch: None }
    }

    /// Adds a source of explanations. Sources are shown in the order they were added.
    pub fn add_source(&mut self, source: Arc<dyn ExplanationSource>) {
        self.sources.push(source);
        self.explain();
    }

    /// The journal branch that a replay form starts with.
    pub fn set_branch(&mut self, branch: Option<String>) {
        self.branch = branch;
    }

    /// Shows `record`.
    pub fn open(&mut self, record: ResultRow) {
        self.record = Some(record);
        self.explain();
    }

    /// Shows the result that a `Why?` action in `results` asked for. `false` when it is gone.
    pub fn open_request(&mut self, request: &WhyRequest, results: &ResultsPanel) -> bool {
        match results.row_by_id(request.characteristic_id.as_str()) {
            Some(row) => {
                self.open(row.clone());
                true
            }
            None => false,
        }
    }

    /// Shows the result behind an accessibility node that carries a value of record or a
    /// NOT_DECIDABLE outcome. `false` for any other node, and for one that `results` does not hold.
    pub fn open_node(&mut self, node: &InspectionNode, results: &ResultsPanel) -> bool {
        if !matches!(node.role, AxRole::ValueOfRecord | AxRole::NotDecidable) {
            return false;
        }
        let Some(entity) = node.attrs.entity_id.as_deref() else { return false };
        // One entity can carry several characteristics; the widget path names the exact one.
        let mut same = results.visible_rows().filter(|r| r.entity_id().as_str() == entity);
        let first = same.next();
        let row = match (first, same.next()) {
            (Some(only), None) => Some(only),
            _ => results.visible_rows().find(|r| {
                r.entity_id().as_str() == entity && node.id.as_str().split('/').any(|part| part == r.stable_key())
            }),
        };
        match row.cloned() {
            Some(row) => {
                self.open(row);
                true
            }
            None => false,
        }
    }

    /// Empties the panel.
    pub fn close(&mut self) {
        self.record = None;
        self.explanations.clear();
    }

    /// The record on show.
    pub const fn record(&self) -> Option<&ResultRow> {
        self.record.as_ref()
    }

    fn explain(&mut self) {
        self.explanations = match &self.record {
            Some(record) => self.sources.iter().filter_map(|s| s.explain(record)).collect(),
            None => Vec::new(),
        };
    }

    /// The form a press on the replay action opens: always a form, because the span to recompute is
    /// the person's choice. `None` when no record is on show.
    pub fn activate_replay(&self, palette: Option<&PaletteIndex>) -> Option<FixActivation> {
        self.record.as_ref()?;
        let command = command(REPLAY_RESULT_CMD)?;
        let def = match palette {
            Some(index) => match index.get(&command) {
                Some(def) => Some(def),
                None => return Some(FixActivation::CommandNotInScope { command }),
            },
            None => None,
        };
        let mut prefilled_args = BTreeMap::new();
        if let Some(branch) = &self.branch {
            prefilled_args.insert("branch".to_string(), CValue::Str(branch.clone()));
        }
        let missing_required: Vec<String> = match def {
            Some(def) => def.required_params.iter().filter(|p| !prefilled_args.contains_key(*p)).cloned().collect(),
            None if self.branch.is_none() => vec!["branch".to_string()],
            None => Vec::new(),
        };
        Some(FixActivation::OpenForm {
            command,
            prefilled_args,
            incomplete_args: !missing_required.is_empty(),
            missing_required,
            requires_human: false,
            params_schema: def.map(|d| d.params_schema.clone()),
        })
    }

    /// Runs, or opens the form of, the `index`-th fix action on show.
    pub fn activate_fix(
        &self,
        index: usize,
        palette: Option<&PaletteIndex>,
        preconditions: Option<&dyn PreconditionEvaluator>,
        ui_text: &dyn UiText,
        bus: &mut ShellBus,
    ) -> Option<FixActivation> {
        let record = self.record.as_ref()?;
        let action = self.fixes.fixes(record.effective_reason_code()?.as_str()).get(index)?;
        let resolved = FixService::resolve_action_for_principal(
            action,
            &record.fix_context(),
            palette,
            bus.manifest(),
            bus.principal_kind(),
        );
        Some(FixService::execute_fix(&resolved, palette, preconditions, ui_text, bus))
    }

    /// Draws the panel.
    pub fn render_ui(&self, ui: &mut PanelUi) {
        ui.heading("title", msg("panel.viz.why.title"), None);
        let Some(record) = &self.record else {
            ui.text("empty", msg("why.empty"), UiStyleToken::TextSecondary, UiStyleToken::SurfaceRaised);
            return;
        };
        let args = Args::new()
            .with_text("name", record.name())
            .with_text("id", record.characteristic_id().as_str())
            .with_text("balloon", record.balloon().to_string());
        let subject = ui.message(&msg("why.subject"), &args);
        ui.text("subject", subject, UiStyleToken::TextPrimary, UiStyleToken::SurfaceRaised);
        self.decision(ui, record);
        uncertainty(ui, record);
        provenance(ui, record);
        self.explanation(ui, record);
        self.actions(ui, record);
    }

    fn decision(&self, ui: &mut PanelUi, record: &ResultRow) {
        section(ui, "decision", msg("why.section.decision"), |ui| {
            let outcome = record.effective_outcome();
            let label = msg(outcome.message_key());
            ui.status_chip("outcome", outcome.glyph(), label, outcome.style_token(), UiStyleToken::SurfaceRaised);
            if let Some(reason) = record.effective_reason_code() {
                line(ui, "reason", "why.decision.reason", "reason", reason.as_str());
            }
            match record.provenance().and_then(|p| p.decision_rule_id.as_deref()) {
                Some(rule) => line(ui, "rule", "why.decision.rule", "rule", rule),
                None => plain(ui, "rule", "why.decision.no_rule"),
            }
            match record.provenance().and_then(|p| p.spec_context.as_ref()) {
                Some(context) => {
                    let cited = context.standards_ref();
                    let id = msg("why.decision.spec_context");
                    let args = Args::new()
                        .with_text("dialect", context.dialect())
                        .with_text("citation", cited.citation_label());
                    let text = ui.message(&id, &args);
                    ui.ax_explanation("spec_context", text, cited.clone(), id, Some(record.entity_id().as_str()));
                }
                None => plain(ui, "spec_context", "why.decision.no_spec_context"),
            }
        });
    }

    fn explanation(&self, ui: &mut PanelUi, record: &ResultRow) {
        ui.with_scope("explanation", |ui| {
            let sections = self.explanations.iter().flat_map(|e| &e.sections);
            let mut any = false;
            for (index, part) in sections.take(MAX_EXPLANATION_ITEMS).enumerate() {
                any = true;
                section(ui, &format!("s{index}"), part.title.clone(), |ui| {
                    for (row, item) in part.lines.iter().take(MAX_EXPLANATION_ITEMS).enumerate() {
                        let text = ui.message(&item.message, &item.args);
                        let key = format!("l{row}");
                        match &item.standards_ref {
                            Some(cited) => {
                                let entity = Some(record.entity_id().as_str());
                                ui.ax_explanation(&key, text, cited.clone(), item.message.clone(), entity);
                                line(ui, &format!("{key}_ref"), "why.citation", "citation", &cited.citation_label());
                            }
                            None => ui.text(&key, text, UiStyleToken::TextPrimary, UiStyleToken::SurfaceRaised),
                        }
                    }
                });
            }
            if !any {
                plain(ui, "none", "why.no_explanation");
            }
        });
    }

    fn actions(&self, ui: &mut PanelUi, record: &ResultRow) {
        section(ui, "actions", msg("why.section.actions"), |ui| {
            if let Some(command) = command(REPLAY_RESULT_CMD) {
                ui.ax_action("replay", msg("why.action.replay"), command, "enabled");
            }
            let Some(reason) = record.effective_reason_code().map(ReasonCode::as_str) else { return };
            let fixes = self.fixes.fixes(reason);
            for (index, fix) in fixes.iter().enumerate() {
                ui.ax_action(&format!("fix_{index}"), fix.label_key.clone(), fix.command.clone(), "enabled");
            }
            if fixes.is_empty() {
                plain(ui, "no_fix", "problems.fix.none_available");
            }
        });
    }

    /// Creates a registerable [`PanelDecl`] (`viz.why`) backed by a shared [`WhyPanel`].
    pub fn panel_decl(panel: Arc<Mutex<Self>>) -> Result<PanelDecl, DockError> {
        Ok(PanelDecl {
            id: PanelId::parse(WHY_PANEL_ID)?,
            owning_crate: "fid-shell".to_string(),
            title: MessageId::parse("panel.viz.why.title")?,
            default_area: DockArea::Right,
            is_viewport: false,
            redact_in_capture: false,
            render: Box::new(move |ui| panel.lock().unwrap_or_else(PoisonError::into_inner).render_ui(ui)),
        })
    }
}

fn uncertainty(ui: &mut PanelUi, record: &ResultRow) {
    section(ui, "uncertainty", msg("why.section.uncertainty"), |ui| {
        if record.uec() == EvidenceClass::Uec0 {
            plain(ui, "statement", "why.uncertainty.not_evaluated");
            line(ui, "level", "why.uncertainty.level", "level", level(record.uec()));
            return;
        }
        match record.expanded_u() {
            Some(u) => {
                let args = Args::new().with_kernel_value("u", u.formatted().clone()).with_text("unit", record.unit());
                let text = ui.message(&msg("why.uncertainty.expanded"), &args);
                ui.text("statement", text, UiStyleToken::TextPrimary, UiStyleToken::SurfaceRaised);
            }
            None => plain(ui, "statement", "why.uncertainty.no_value"),
        }
        line(ui, "level", "why.uncertainty.level", "level", level(record.uec()));
    });
}

const fn level(uec: EvidenceClass) -> &'static str {
    match uec {
        EvidenceClass::Uec0 => "UEC-0",
        EvidenceClass::Uec1 => "UEC-1",
        EvidenceClass::Uec2 => "UEC-2",
        EvidenceClass::Uec3 => "UEC-3",
    }
}

fn provenance(ui: &mut PanelUi, record: &ResultRow) {
    section(ui, "provenance", msg("why.section.provenance"), |ui| {
        line(ui, "basis", "why.provenance.basis", "basis", record.evaluation_basis().as_str());
        let Some(origin) = record.provenance() else {
            plain(ui, "none", "why.provenance.none");
            return;
        };
        let args = Args::new().with_text("id", &origin.algorithm_id).with_text("version", &origin.algorithm_version);
        let text = ui.message(&msg("why.provenance.algorithm"), &args);
        ui.text("algorithm", text, UiStyleToken::TextPrimary, UiStyleToken::SurfaceRaised);
        line(ui, "kernel", "why.provenance.kernel", "version", &origin.kernel_version);
        if origin.input_digests.is_empty() {
            plain(ui, "input", "why.provenance.no_inputs");
        }
        for (index, digest) in origin.input_digests.iter().enumerate() {
            line(ui, &format!("input_{index}"), "why.provenance.input", "digest", digest.as_ref());
        }
        match &origin.journal_entry_hash {
            Some(hash) => line(ui, "journal", "why.provenance.journal", "hash", hash.as_ref()),
            None => plain(ui, "journal", "why.provenance.no_journal"),
        }
    });
}

fn section(ui: &mut PanelUi, key: &str, title: MessageId, body: impl FnOnce(&mut PanelUi)) {
    ui.with_scope(key, |ui| {
        ui.heading("title", title, None);
        body(ui);
    });
}

/// One catalog sentence with one text argument.
fn line(ui: &mut PanelUi, key: &str, id: &'static str, arg: &str, value: &str) {
    let text = ui.message(&msg(id), &Args::new().with_text(arg, value));
    ui.text(key, text, UiStyleToken::TextPrimary, UiStyleToken::SurfaceRaised);
}

fn plain(ui: &mut PanelUi, key: &str, id: &'static str) {
    ui.text(key, msg(id), UiStyleToken::TextSecondary, UiStyleToken::SurfaceRaised);
}

fn msg(id: &'static str) -> MessageId {
    MessageId::parse(id).unwrap_or_else(|_| MessageId::fallback_form_error())
}

fn command(id: &'static str) -> Option<CommandId> {
    CommandId::parse(id).ok()
}
