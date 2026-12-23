use super::support::*;
use fid_bus::principal::ChannelKind;
use fid_bus_api::{ApiError, ApiReply, ApiStage, BusCall, BusPort, ChannelInfo, PortKind};
use fid_canon::CValue;
use fid_inbox::{
    actions::{
        batch::PlanPreview,
        chips::{chips, ActionError, Kind, ReasonWriter, Reviewer},
        reject,
    },
    gates::{
        lean::{Dialog, DialogHost, Input, LeanUi},
        plan::{GatePlan, GateRunner, GateStep, RunOutcome, StepOutcome},
    },
    list::State,
    panel::InboxPanel,
    stale::DisabledReason,
};
use fid_journal::{
    branch::{self, Actor, BranchName, EntryOrigin},
    diff::{BranchDiff, BranchSide},
    promote::{self, Binding, PromoteOp},
    EventSource,
};
use fid_profile::{ProfileDoc, ProfileName};
use fid_shell::{PanelId, PanelUi, ShellBus};
use fid_types::{
    Digest, PrincipalKind,
    SideEffect::{W1, W2},
};
use std::{
    collections::{BTreeSet, VecDeque},
    sync::Arc,
};

/// Shell port backed by the journal fixture. CORE parses and validates every promotion
/// binding and computes the committed event. Only the diff input and failure are injected.
struct Port {
    source: Arc<Source>,
    kind: PrincipalKind,
    fail: Option<Digest>,
}
impl Port {
    fn diff(&self, source: &str, target: &str) -> BranchDiff {
        let j = self.source.0.lock().unwrap();
        let side = |name: &str| {
            let b = j.branches.get(name).unwrap();
            BranchSide { branch: name.to_owned(), head: Some(b.head), owner: b.owner() }
        };
        BranchDiff {
            source: side(source),
            target: side(target),
            ancestor: Some(j.main()),
            added: vec![],
            changed: vec![],
            removed: vec![],
            target_at_ancestor: true,
            source_at_ancestor: false,
        }
    }
    fn new(source: &Arc<Source>, kind: PrincipalKind, fail: Option<Digest>) -> Self {
        Self { source: source.clone(), kind, fail }
    }
    fn shell(self) -> ShellBus {
        ShellBus::new(Box::new(self))
    }
}
impl BusPort for Port {
    fn channel(&self) -> ChannelInfo {
        ChannelInfo { kind: PortKind::Cli, identity: "reviewer".into(), session: "test".into() }
    }
    fn principal_kind(&self) -> PrincipalKind {
        self.kind
    }
    fn confirm_human(&mut self) -> Result<(), ApiError> {
        Ok(())
    }
    fn call_cancellable(&mut self, call: &BusCall, _: std::sync::Arc<dyn fid_bus_api::CancelFlag>) -> ApiReply {
        assert_eq!(self.kind, PrincipalKind::Human);
        let params = &call.params;
        let name = call.command.name();
        let read = |v| ApiReply::Computed { result: Some(v) };
        let commit = |entry| ApiReply::Committed { entry, result: None };
        let arg = |key| str_of(get(params, key));
        match name {
            "journal.list_branches" => read(self.source.0.lock().unwrap().branches.to_value()),
            "journal.create_branch" => {
                let mut j = self.source.0.lock().unwrap();
                let create = branch::plan_create(&j.branches, arg("name"), arg("from"), &|h| {
                    j.entries.iter().any(|e| e.header().hash.0 == h.to_bytes())
                })
                .unwrap();
                j.branches
                    .apply(
                        &EntryOrigin {
                            kind: self.kind,
                            command: name.to_string(),
                            major: 1,
                            class: W2,
                            branch: "main".into(),
                            source: EventSource::Handler,
                            human_assertion: None,
                        },
                        &create,
                    )
                    .unwrap();
                commit(Digest::from_bytes([42; 32]))
            }
            "journal.diff_branch" => read(self.diff(arg("source"), arg("target")).to_value()),
            "journal.promote_branch" | "journal.promote_protected_branch" => {
                let op = if name == "journal.promote_branch" { PromoteOp::Promote } else { PromoteOp::Protected };
                let p = fid_journal_cmd::parse_params(op, params).unwrap();
                if self.fail == Some(p.source_head) {
                    return ApiReply::Failed(
                        ApiError::new("precondition", "divergent_step", "divergent_step", ApiStage::Handler).unwrap(),
                    );
                }
                let diff = self.diff(&p.source, &p.target);
                let mut j = self.source.0.lock().unwrap();
                let event = promote::plan(
                    op,
                    Actor::Human,
                    &j.branches,
                    &p,
                    &mut || Ok(diff.clone()),
                    None,
                    Some(&Ceremony),
                    &|| false,
                )
                .unwrap();
                let v = obj([("type", string(event.type_id())), ("body", event.body())]);
                commit(j.append("main", name, op.class(), "", params.clone(), vec![v]))
            }
            "view.reject_proposal" => {
                let (event, _) = reject::run(&self.source.rows(), params, &ctx(ChannelKind::Gui)).unwrap();
                commit(self.source.0.lock().unwrap().append(
                    "main",
                    name,
                    W2,
                    "",
                    params.clone(),
                    vec![event.to_value()],
                ))
            }
            "journal.replay_retargeted" => {
                assert_eq!(arg("branch"), "agent/alpha/1");
                assert_eq!(arg("base"), self.source.0.lock().unwrap().main().as_str());
                assert_eq!(get(params, "from_seq"), &CValue::Num(1.0));
                assert_eq!(get(params, "to_seq"), &CValue::Num(1.0));
                commit(Digest::from_bytes([30; 32]))
            }
            _ => panic!("unexpected call {name}"),
        }
    }
}

struct Ceremony;
impl fid_inbox::gates::plan::CeremonyProvider for Ceremony {
    fn run(
        &self,
        pre_image: Digest,
        _: &[fid_profile::MeaningCode],
    ) -> Result<fid_inbox::gates::plan::AssertionRef, fid_inbox::gates::plan::CeremonyOutcome> {
        Ok(fid_inbox::gates::plan::AssertionRef::new(format!("signed-{}", pre_image.hex())).unwrap())
    }
}
impl promote::AssertionCheck for Ceremony {
    fn confirm(&self, pre_image: &Digest, assertion: &str) -> bool {
        assertion == format!("signed-{}", pre_image.hex())
    }
}

#[test]
fn protected_apply_uses_core_preimage_and_stale_reexecution_only_delegates() {
    let source = Source::new();
    {
        let mut j = source.0.lock().unwrap();
        let event = branch::plan_protect(&j.branches, Actor::Human, "main").unwrap().unwrap();
        j.branches
            .apply(
                &EntryOrigin {
                    kind: PrincipalKind::Human,
                    command: "journal.protect_branch".into(),
                    major: 1,
                    class: fid_types::SideEffect::W3,
                    branch: "main".into(),
                    source: EventSource::Handler,
                    human_assertion: None,
                },
                &event,
            )
            .unwrap();
    }
    let mut bus = Port::new(&source, PrincipalKind::Human, None).shell();
    let profile = ProfileDoc::builtin(ProfileName::Lean);
    let mut dialogs = Dialogs::default();
    let mut reviewer =
        Reviewer { bus: &mut bus, profile: &profile, provider: Some(&Ceremony), dialogs: &mut dialogs, reasons: None };
    let p = source.rows()[1].clone();
    assert!(p.protected);
    reviewer.apply(&p).unwrap();
    let stale = source.rows()[0].clone();
    assert!(stale.stale);
    fid_inbox::stale::re_execute(&mut bus, &stale).unwrap();
    assert!(source.rows()[0].stale);
    assert_eq!(
        bus.submitted_commands().iter().map(|c| c.name()).collect::<Vec<_>>(),
        ["journal.diff_branch", "journal.promote_protected_branch", "journal.replay_retargeted"]
    );
}

#[derive(Default)]
struct Dialogs {
    events: VecDeque<Input>,
    observed: Vec<Dialog>,
}
impl Dialogs {
    fn new(events: impl IntoIterator<Item = Input>) -> Self {
        Self { events: events.into_iter().collect(), observed: vec![] }
    }
}
impl DialogHost for Dialogs {
    fn next_input(&mut self, d: &Dialog) -> Option<Input> {
        self.observed.push(d.clone());
        self.events.pop_front()
    }
    fn second_person(&mut self) -> StepOutcome {
        StepOutcome::passed()
    }
}
fn typed(value: &str) -> Input {
    Input::Replace(value.to_string())
}

#[test]
fn keyboard_count_reason_escape_and_window_close() {
    let source = Source::new();
    let bus = Port::new(&source, PrincipalKind::Human, None).shell();
    let classes = BTreeSet::from([W1, W2]);
    let mut dialogs = Dialogs::new([
        typed("11"),
        Input::Enter,
        typed("12"),
        Input::Enter,
        Input::Confirm,
        typed(&"é".repeat(2001)),
        Input::Enter,
    ]);
    let mut ui = LeanUi::open(&bus, &mut dialogs, &classes).unwrap();
    let plan = GatePlan::Steps(vec![GateStep::ConfirmCount { n: 12 }, GateStep::Reason]);
    let result = GateRunner::run(&plan, &mut ui, |v| Ok::<_, ()>(v.reason));
    assert_eq!(result, RunOutcome::Promoted(Some("é".repeat(2000))));
    assert!(!dialogs.observed[1].can_confirm());
    assert!(dialogs.observed[3].can_confirm());
    assert!(!dialogs.observed[4].can_confirm());
    let mut panel = PanelUi::new(PanelId::parse("view.inbox").unwrap());
    dialogs.observed[1].render(&mut panel);
    assert!(panel.finish()[0].children[0].label.contains("W1, W2"));
    for close in [Input::Escape, Input::Cancel, Input::WindowClosed] {
        let mut dialogs = Dialogs::new([typed("12"), close]);
        let mut ui = LeanUi::open(&bus, &mut dialogs, &classes).unwrap();
        let out = GateRunner::run(&plan, &mut ui, |_| -> Result<(), ()> { panic!() });
        assert!(matches!(out, RunOutcome::Cancelled { .. }));
    }
    let agent = Port::new(&source, PrincipalKind::Agent, None).shell();
    assert!(LeanUi::open(&agent, &mut dialogs, &classes).is_none());
}

#[test]
fn apply_next_and_edit_use_pinned_human_branches() {
    let source = Source::new();
    let mut bus = Port::new(&source, PrincipalKind::Human, None).shell();
    let profile = ProfileDoc::builtin(ProfileName::Lean);
    let mut dialogs = Dialogs::default();
    let mut reviewer =
        Reviewer { bus: &mut bus, profile: &profile, provider: None, dialogs: &mut dialogs, reasons: None };
    let rows = source.rows();
    let mut panel = InboxPanel::new(source.clone(), source.clone(), BranchName::parse("main").unwrap());
    panel.refresh().unwrap();
    panel.select(&rows[1].id, &profile, PrincipalKind::Human, false, None).unwrap();
    panel.click(Kind::Edit, &mut reviewer).unwrap();
    assert_eq!(panel.working.as_str(), format!("review/{}", rows[1].id));
    assert_eq!(source.0.lock().unwrap().branches.head(panel.working.as_str()), Some(rows[1].head));
    assert_eq!(source.rows()[1].state, State::Open);
    panel.click(Kind::ApplyAndNext, &mut reviewer).unwrap();
    assert_eq!(source.rows()[1].state, State::Applied);
    assert_eq!(panel.detail().unwrap().summary.id, rows[2].id);
    assert!(panel.detail().unwrap().stale());
    assert_eq!(
        bus.submitted_commands().iter().map(|c| c.name()).collect::<Vec<_>>(),
        ["journal.create_branch", "journal.diff_branch", "journal.promote_branch"]
    );
}

#[test]
fn disabled_errors_no_mutation_and_human_reject() {
    let source = Source::new();
    let mut row = source.rows()[1].clone();
    let mut bus = Port::new(&source, PrincipalKind::Human, Some(row.head)).shell();
    let profile = ProfileDoc::builtin(ProfileName::Lean);
    let mut dialogs = Dialogs::new([typed("wrong datum"), Input::Confirm]);
    let mut reviewer =
        Reviewer { bus: &mut bus, profile: &profile, provider: None, dialogs: &mut dialogs, reasons: None };
    row.protected = true;
    let controls = chips(&row, &reviewer.plan(&row));
    assert!(controls.iter().all(|c| c.classes == row.classes && c.count == 1));
    assert_eq!(controls[0].enabled.unwrap_err().message(), "signature ceremony unavailable");
    row.target_head = Digest::TOMBSTONE;
    assert_eq!(chips(&row, &reviewer.plan(&row))[1].enabled, Err(DisabledReason::TargetMoved));
    let mut panel = InboxPanel::new(source.clone(), source.clone(), BranchName::parse("main").unwrap());
    panel.refresh().unwrap();
    panel.select(&row.id, &profile, PrincipalKind::Human, false, None).unwrap();
    assert!(panel.click(Kind::Apply, &mut reviewer).is_err());
    assert!(panel.error().unwrap().message().contains("divergent_step"));
    assert_eq!(source.rows()[1].state, State::Open);
    panel.click(Kind::Reject, &mut reviewer).unwrap();
    assert_eq!(source.rows()[1].state, State::Rejected);
}

#[test]
fn batch_order_count_failure_and_explicit_stop() {
    for case in ["success", "failure", "stop"] {
        let source = Source::new();
        let rows = source.rows();
        let preview = PlanPreview::new(&[&rows[3], &rows[2]]).unwrap();
        assert_eq!(preview.groups().iter().map(|g| g.count).collect::<Vec<_>>(), [3, 4]);
        assert_eq!(preview.command_count(), 7);
        assert_eq!(preview.classes(), &BTreeSet::from([W1, W2]));
        let mut bus = Port::new(&source, PrincipalKind::Human, (case == "failure").then_some(rows[3].head)).shell();
        let profile = ProfileDoc::builtin(ProfileName::Lean);
        let mut dialogs = Dialogs::new([typed("6"), Input::Enter, typed("7"), Input::Enter]);
        let mut reviewer =
            Reviewer { bus: &mut bus, profile: &profile, provider: None, dialogs: &mut dialogs, reasons: None };
        let mut stale = rows[2].clone();
        stale.base_head = Digest::TOMBSTONE;
        assert_eq!(PlanPreview::new(&[&stale, &rows[3]]).unwrap().enabled(&reviewer), Err(DisabledReason::TargetMoved));
        let report = if case == "stop" {
            preview.apply_by_span(&mut reviewer, |g| g.count == 3)
        } else {
            preview.apply_all(&mut reviewer)
        }
        .unwrap();
        assert!(!dialogs.observed[1].can_confirm());
        assert_eq!(dialogs.observed.len(), 4);
        assert_eq!(report.applied.first(), Some(&rows[2].id));
        assert_eq!(report.applied.len(), if case == "success" { 2 } else { 1 });
        assert_eq!(report.failed.is_some(), case == "failure");
        assert_eq!(report.pending.len(), usize::from(case != "success"));
        let history = source.rows();
        assert_eq!(history[2].state, State::Applied);
        assert_eq!(history[3].state, if case == "success" { State::Applied } else { State::Open });
    }
}

#[derive(Default)]
struct Writer(String);
impl ReasonWriter for Writer {
    fn record(&mut self, _: &mut ShellBus, _: &Binding, reason: &str) -> Result<(), ActionError> {
        self.0 = reason.to_string();
        Ok(())
    }
}
#[test]
fn regulated_reason_is_unchanged_or_apply_fails_closed() {
    let source = Source::new();
    let p = source.rows()[0].clone();
    let profile = ProfileDoc::builtin(ProfileName::Regulated);
    let raw = " Ångström\n ";
    for present in [false, true] {
        let mut writer = Writer::default();
        let mut bus = Port::new(&source, PrincipalKind::Human, None).shell();
        let mut dialogs = Dialogs::new([typed(raw), Input::Enter]);
        let reasons = present.then_some(&mut writer as &mut dyn ReasonWriter);
        let mut reviewer =
            Reviewer { bus: &mut bus, profile: &profile, provider: None, dialogs: &mut dialogs, reasons };
        let result = reviewer.apply(&p);
        if present {
            assert!(result.is_ok());
            assert_eq!(writer.0, raw);
        } else {
            assert_eq!(result, Err(ActionError::Unavailable("reason writer unavailable")));
            assert_eq!(source.rows()[0].state, State::Open);
        }
    }
}
