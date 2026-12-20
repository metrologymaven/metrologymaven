//! Interactive controls, sealed to the shell's human principal. All writes go through
//! the bus. In particular, no action constructs a local substitute for a promotion.
use crate::actions::reject;
use crate::gates::{
    lean::{DialogHost, LeanUi},
    plan::{
        self, CeremonyProvider, GatePlan, GateResult, GateRunner, GateStep, RunOutcome, StepOutcome, UnavailableReason,
    },
};
use crate::list::{ProposalSummary, State};
use crate::stale::{self, ApplyGate, DisabledReason};
use crate::{field, obj, panel::plain, text, Untrusted};
use fid_canon::CValue;
use fid_journal::{branch::BranchName, promote::Binding};
use fid_profile::ProfileDoc;
use fid_shell::{PanelUi, ShellBus, UiStyleToken as Style};
use fid_surface::{Envelope, Outcome};
use fid_types::{CommandId, Digest, PrincipalKind, SideEffect};
use std::collections::BTreeSet;

#[derive(Debug, Copy, Clone, PartialEq, Eq)]
pub enum Kind {
    Apply,
    ApplyAndNext,
    Edit,
    Reject,
    Explain,
}
impl Kind {
    pub fn label(self) -> &'static str {
        match self {
            Self::Apply => "Apply",
            Self::ApplyAndNext => "Apply and next",
            Self::Edit => "Edit",
            Self::Reject => "Reject",
            Self::Explain => "Explain",
        }
    }
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Chip {
    pub kind: Kind,
    pub enabled: Result<(), DisabledReason>,
    pub classes: BTreeSet<SideEffect>,
    pub count: usize,
}
impl Chip {
    pub fn render(&self, ui: &mut PanelUi) {
        let classes = self.classes.iter().map(|c| c.as_str()).collect::<Vec<_>>().join(", ");
        let label = format!("{} · {} · {classes}", self.kind.label(), self.count);
        let key = match self.kind {
            Kind::Apply => "apply",
            Kind::ApplyAndNext => "next",
            Kind::Explain => "explain",
            Kind::Edit => "edit",
            Kind::Reject => "reject",
        };
        match self.enabled {
            Ok(()) => ui.button(key, plain(label), None, "enabled"),
            Err(reason) => {
                ui.text(key, plain(format!("{label} · {}", reason.message())), Style::TextMuted, Style::SurfaceRaised)
            }
        }
    }
}

pub fn enabled(p: &ProposalSummary, plan: &GatePlan) -> Result<(), DisabledReason> {
    if p.state != State::Open {
        return Err(DisabledReason::Closed);
    }
    if let ApplyGate::Disabled { reason } = stale::gate(p, p.target_head) {
        return Err(reason);
    }
    if p.command_count == 0 {
        return Err(DisabledReason::Empty);
    }
    match plan {
        GatePlan::Unavailable { reason: UnavailableReason::HumanRequired } => Err(DisabledReason::HumanRequired),
        GatePlan::Unavailable { reason: UnavailableReason::CeremonyUnavailable } => {
            Err(DisabledReason::CeremonyUnavailable)
        }
        GatePlan::Steps(_) => Ok(()),
    }
}
pub fn chips(p: &ProposalSummary, plan: &GatePlan) -> [Chip; 5] {
    [Kind::Apply, Kind::ApplyAndNext, Kind::Edit, Kind::Reject, Kind::Explain].map(|kind| {
        let enabled = match kind {
            Kind::Apply | Kind::ApplyAndNext => enabled(p, plan).and_then(|_| {
                if p.predecessor.is_some() {
                    Err(DisabledReason::PredecessorPending)
                } else {
                    Ok(())
                }
            }),
            Kind::Reject | Kind::Edit if p.state != State::Open => Err(DisabledReason::Closed),
            Kind::Reject | Kind::Edit
                if matches!(plan, GatePlan::Unavailable { reason: UnavailableReason::HumanRequired }) =>
            {
                Err(DisabledReason::HumanRequired)
            }
            _ => Ok(()),
        };
        Chip { kind, enabled, count: p.command_count, classes: p.classes.clone() }
    })
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ActionError {
    Disabled(DisabledReason),
    Cancelled,
    Failed(String),
    Unavailable(&'static str),
}
impl ActionError {
    pub fn message(&self) -> &str {
        match self {
            Self::Disabled(reason) => reason.message(),
            Self::Cancelled => "cancelled",
            Self::Failed(s) => s,
            Self::Unavailable(s) => s,
        }
    }
}
pub type ResultOf<T> = Result<T, ActionError>;

/// The current CORE promotion schema has no reason parameter. A regulated host
/// must supply a bus-backed audit writer, tied to the approved promotion binding.
/// Refuse to apply if it cannot record the human text.
pub trait ReasonWriter {
    fn record(&mut self, bus: &mut ShellBus, binding: &Binding, reason: &str) -> ResultOf<()>;
}

pub struct Reviewer<'a> {
    pub bus: &'a mut ShellBus,
    pub profile: &'a ProfileDoc,
    pub provider: Option<&'a dyn CeremonyProvider>,
    pub dialogs: &'a mut dyn DialogHost,
    pub reasons: Option<&'a mut dyn ReasonWriter>,
}

fn submit(bus: &mut ShellBus, name: &str, params: CValue) -> ResultOf<Envelope> {
    let id = CommandId::parse(name).map_err(|_| ActionError::Unavailable("invalid command"))?;
    let reply = bus.submit(id, params);
    if let Some(error) = reply.error {
        return Err(ActionError::Failed(error.message));
    }
    Ok(reply)
}
fn committed(reply: Envelope) -> ResultOf<Digest> {
    if reply.outcome != Outcome::Committed {
        return Err(ActionError::Unavailable("operation was not committed"));
    }
    reply
        .journal_entry_hash
        .as_deref()
        .and_then(|h| Digest::parse(h).ok())
        .ok_or(ActionError::Unavailable("missing commit"))
}

impl Reviewer<'_> {
    fn human(&self) -> ResultOf<()> {
        if self.bus.principal_kind() == PrincipalKind::Human {
            Ok(())
        } else {
            Err(ActionError::Disabled(DisabledReason::HumanRequired))
        }
    }
    pub fn plan(&self, p: &ProposalSummary) -> GatePlan {
        plan::plan_with_provider(self.profile, p.protected, p.command_count, self.bus.principal_kind(), self.provider)
    }

    /// Dialog steps produce no journal writes. The signature is verified against the
    /// exact binding later by CORE and is never accepted from dialog text.
    pub(crate) fn gates(
        &mut self,
        steps: Vec<GateStep>,
        classes: &BTreeSet<SideEffect>,
        pre_image: Digest,
    ) -> ResultOf<GateResult> {
        let mut ui = LeanUi::open(self.bus, self.dialogs, classes)
            .ok_or(ActionError::Disabled(DisabledReason::HumanRequired))?;
        match GateRunner::run_with_ceremony(
            &GatePlan::Steps(steps),
            pre_image,
            self.provider,
            &mut ui,
            Ok::<_, ActionError>,
        ) {
            RunOutcome::Promoted(values) => Ok(values),
            RunOutcome::Cancelled { .. } => Err(ActionError::Cancelled),
            RunOutcome::StepFailed { reason, .. } => Err(ActionError::Failed(reason)),
            RunOutcome::Unavailable { reason } => Err(ActionError::Unavailable(reason.as_str())),
            RunOutcome::PromotionFailed(error) => Err(error),
        }
    }

    fn create_branch(&mut self, p: &ProposalSummary) -> ResultOf<(BranchName, Digest)> {
        self.human()?;
        let name = BranchName::parse(&format!("review/{}", p.id))
            .map_err(|_| ActionError::Unavailable("invalid review branch"))?;
        let entry = committed(submit(
            self.bus,
            "journal.create_branch@1",
            obj([("name", CValue::Str(name.to_string())), ("from", CValue::Str(p.head.to_string()))]),
        )?)?;
        Ok((name, entry))
    }

    pub fn edit(&mut self, p: &ProposalSummary, working: &mut BranchName) -> ResultOf<()> {
        if p.state != State::Open {
            return Err(ActionError::Disabled(DisabledReason::Closed));
        }
        *working = self.create_branch(p)?.0;
        Ok(())
    }

    pub fn reject(&mut self, p: &ProposalSummary) -> ResultOf<Digest> {
        self.human()?;
        if p.state != State::Open {
            return Err(ActionError::Disabled(DisabledReason::Closed));
        }
        let mut ui = LeanUi::open(self.bus, self.dialogs, &p.classes)
            .ok_or(ActionError::Disabled(DisabledReason::HumanRequired))?;
        let StepOutcome::Passed { reason: Some(reason), .. } = ui.reject_reason() else {
            return Err(ActionError::Cancelled);
        };
        self.human()?;
        let params = reject::params(p, Untrusted::new(reason)).map_err(|_| ActionError::Unavailable("ReasonLength"))?;
        committed(submit(self.bus, "view.reject_proposal@1", params)?)
    }

    fn binding(&mut self, p: &ProposalSummary, expected: Digest) -> ResultOf<Binding> {
        // CORE only promotes a branch tip. For a prefix, pin an independent human
        // review ref at its end. The review can never include a later span.
        let mut pin_entry = None;
        let source = if p.head == p.branch_head {
            p.branch.clone()
        } else {
            let review = format!("review/{}", p.id);
            let list = submit(self.bus, "journal.list_branches@1", obj([]))?
                .result
                .ok_or(ActionError::Unavailable("missing branches"))?;
            let Some(CValue::Arr(branches)) = field(&list, "branches") else {
                return Err(ActionError::Unavailable("missing branches"));
            };
            if !branches
                .iter()
                .any(|b| text(b, "name") == Some(p.target.as_str()) && text(b, "head") == Some(expected.as_str()))
            {
                return Err(ActionError::Disabled(DisabledReason::TargetMoved));
            }
            match branches.iter().find(|b| text(b, "name") == Some(review.as_str())) {
                Some(b) if text(b, "head") == Some(p.head.as_str()) => {
                    BranchName::parse(&review).map_err(|_| ActionError::Unavailable("invalid review branch"))?
                }
                Some(_) => return Err(ActionError::Unavailable("review branch changed")),
                None => {
                    let (branch, entry) = self.create_branch(p)?;
                    // A host journaling the newly pinned ref on the target moves it by
                    // exactly this metadata-only entry. Do not accept any other move.
                    pin_entry = Some(entry);
                    branch
                }
            }
        };
        let result = submit(
            self.bus,
            "journal.diff_branch@1",
            obj([("source", CValue::Str(source.to_string())), ("target", CValue::Str(p.target.to_string()))]),
        )?
        .result
        .ok_or(ActionError::Unavailable("missing diff"))?;
        let side = |key: &str, name: &BranchName| -> ResultOf<Option<Digest>> {
            let v = field(&result, key)
                .filter(|v| text(v, "branch") == Some(name.as_str()))
                .ok_or(ActionError::Unavailable("wrong branch"))?;
            match field(v, "head") {
                Some(CValue::Null) => Ok(None),
                Some(CValue::Str(h)) => {
                    Digest::parse(h).map(Some).map_err(|_| ActionError::Unavailable("invalid head"))
                }
                _ => Err(ActionError::Unavailable("missing head")),
            }
        };
        if side("source", &source)? != Some(p.head) {
            return Err(ActionError::Unavailable("HeadMismatch"));
        }
        let target_head = side("target", &p.target)?;
        if target_head.unwrap_or(Digest::TOMBSTONE) != expected && (pin_entry.is_none() || target_head != pin_entry) {
            return Err(ActionError::Disabled(DisabledReason::TargetMoved));
        }
        let diff =
            Digest::from_bytes(fid_canon::digest(&result).map_err(|_| ActionError::Unavailable("invalid diff"))?.0);
        Ok(Binding { source, source_head: p.head, target: p.target.clone(), target_head, diff })
    }

    pub fn apply(&mut self, p: &ProposalSummary) -> ResultOf<Digest> {
        if p.predecessor.is_some() {
            return Err(ActionError::Disabled(DisabledReason::PredecessorPending));
        }
        let plan = self.plan(p);
        enabled(p, &plan).map_err(ActionError::Disabled)?;
        let GatePlan::Steps(steps) = plan else { return Err(ActionError::Unavailable("gates unavailable")) };
        let gates = self.gates(
            steps.into_iter().filter(|s| !matches!(s, GateStep::Signature { .. })).collect(),
            &p.classes,
            p.head,
        )?;
        self.promote(p, p.target_head, &gates)
    }

    /// Shared final path for one chip or a fully counted batch. Never synthesize a
    /// signature or reuse one across different source heads.
    pub(crate) fn promote(&mut self, p: &ProposalSummary, expected: Digest, gates: &GateResult) -> ResultOf<Digest> {
        self.human()?;
        if gates.reason.is_some() && self.reasons.is_none() {
            return Err(ActionError::Unavailable("reason writer unavailable"));
        }
        let binding = self.binding(p, expected)?;
        let mut params = obj([
            ("source", CValue::Str(binding.source.to_string())),
            ("source_head", CValue::Str(binding.source_head.to_string())),
            ("target", CValue::Str(binding.target.to_string())),
            ("target_head", binding.target_head.map_or(CValue::Null, |d| CValue::Str(d.to_string()))),
            ("diff", CValue::Str(binding.diff.to_string())),
        ]);
        let command = if p.protected {
            let GatePlan::Steps(steps) = self.plan(p) else {
                return Err(ActionError::Disabled(DisabledReason::CeremonyUnavailable));
            };
            let signed = self.gates(
                steps.into_iter().filter(|s| matches!(s, GateStep::Signature { .. })).collect(),
                &p.classes,
                binding.pre_image(),
            )?;
            let assertion = signed.assertion.ok_or(ActionError::Disabled(DisabledReason::CeremonyUnavailable))?;
            if let CValue::Obj(map) = &mut params {
                map.insert("assertion".to_owned(), CValue::Str(assertion.as_str().to_owned()));
            }
            "journal.promote_protected_branch@1"
        } else {
            "journal.promote_branch@1"
        };
        self.human()?;
        if let (Some(reason), Some(writer)) = (&gates.reason, self.reasons.as_mut()) {
            writer.record(self.bus, &binding, reason)?;
        }
        self.human()?;
        committed(submit(self.bus, command, params)?)
    }
}
