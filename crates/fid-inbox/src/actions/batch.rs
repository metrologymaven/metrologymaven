//! Checklist and sequential, prefix-safe application of a review selection.
use super::chips::{self, ActionError, ResultOf, Reviewer};
use crate::{
    gates::plan::{GatePlan, GateStep},
    list::ProposalSummary,
    panel::{plain, quoted},
    stale::DisabledReason,
    UntrustedText,
};
use fid_shell::{PanelUi, UiStyleToken as Style};
use fid_types::{Digest, SideEffect};
use std::collections::BTreeSet;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SpanGroup<'a> {
    pub proposal: &'a ProposalSummary,
    pub end_head: Digest,
    pub count: usize,
    pub classes: &'a BTreeSet<SideEffect>,
    pub titles: &'a [String],
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlanPreview<'a> {
    groups: Vec<SpanGroup<'a>>,
    classes: BTreeSet<SideEffect>,
    total: usize,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BatchReport {
    /// Stable IDs distinguish same-named spans on different branches.
    pub applied: Vec<String>,
    pub failed: Option<(String, ActionError)>,
    pub pending: Vec<String>,
}
impl<'a> PlanPreview<'a> {
    pub fn new(selection: &[&'a ProposalSummary]) -> ResultOf<Self> {
        let mut groups = vec![];
        let mut total = 0usize;
        let mut ids = BTreeSet::new();
        let mut classes = BTreeSet::new();
        let Some(first) = selection.first() else { return Err(ActionError::Disabled(DisabledReason::Empty)) };
        if selection.len() > 100_000 {
            return Err(ActionError::Unavailable("selection too large"));
        }
        for &p in selection {
            if !ids.insert(&p.id)
                || p.target != first.target
                || p.target_head != first.target_head
                || p.command_count != p.titles.len()
                || p.command_count == 0
            {
                return Err(ActionError::Unavailable("inconsistent selection"));
            }
            total = total.checked_add(p.command_count).ok_or(ActionError::Unavailable("command count overflow"))?;
            classes.extend(&p.classes);
            groups.push(SpanGroup {
                proposal: p,
                end_head: p.head,
                count: p.command_count,
                classes: &p.classes,
                titles: &p.titles,
            });
        }
        groups.sort_by_key(|g| (g.proposal.first_seq, &g.proposal.id));
        Ok(Self { groups, total, classes })
    }
    pub fn groups(&self) -> &[SpanGroup<'a>] {
        &self.groups
    }
    pub fn command_count(&self) -> usize {
        self.total
    }
    pub fn classes(&self) -> &BTreeSet<SideEffect> {
        &self.classes
    }

    pub fn render(&self, ui: &mut PanelUi) {
        ui.ax_list("preview", plain("Plan preview"), "checklist", |ui| {
            for group in &self.groups {
                ui.with_scope(&group.proposal.id, |ui| {
                    let name = group
                        .proposal
                        .span
                        .as_ref()
                        .map(quoted)
                        .unwrap_or_else(|| quoted(&UntrustedText::new(group.proposal.branch.to_string())));
                    let classes = group.classes.iter().map(|c| c.as_str()).collect::<Vec<_>>().join(", ");
                    ui.heading("span", plain(format!("{name} · {} · {classes}", group.count)), None);
                    for (i, title) in group.titles.iter().enumerate() {
                        ui.text(&format!("title{i}"), plain(title), Style::TextPrimary, Style::SurfaceBase);
                    }
                });
            }
        });
    }

    pub fn enabled(&self, reviewer: &Reviewer<'_>) -> Result<(), DisabledReason> {
        let mut prior = BTreeSet::new();
        for group in &self.groups {
            let p = group.proposal;
            chips::enabled(p, &reviewer.plan(p))?;
            if p.predecessor.is_some_and(|h| !prior.contains(&h)) {
                return Err(DisabledReason::PredecessorPending);
            }
            prior.insert(group.end_head);
        }
        Ok(())
    }

    pub fn apply_all(&self, reviewer: &mut Reviewer<'_>) -> ResultOf<BatchReport> {
        self.apply_by_span(reviewer, |_| true)
    }

    /// A false checklist decision stops before the indicated span. On an error the
    /// failing span is also pending. No later promotion or callback is attempted.
    pub fn apply_by_span(
        &self,
        reviewer: &mut Reviewer<'_>,
        mut proceed: impl FnMut(&SpanGroup<'_>) -> bool,
    ) -> ResultOf<BatchReport> {
        self.enabled(reviewer).map_err(ActionError::Disabled)?;
        let Some(first) = self.groups.first() else {
            return Err(ActionError::Disabled(DisabledReason::Empty));
        };
        let mut steps = vec![];
        if self.groups.len() > 1 || self.total > 1 {
            steps.push(GateStep::ConfirmCount { n: self.total });
        }
        for group in &self.groups {
            let GatePlan::Steps(span_steps) = reviewer.plan(group.proposal) else {
                return Err(ActionError::Unavailable("gate unavailable"));
            };
            for step in span_steps {
                if matches!(step, GateStep::Reason | GateStep::SecondPerson) && !steps.contains(&step) {
                    steps.push(step);
                }
            }
        }
        let gates = reviewer.gates(steps, &self.classes, first.end_head)?;
        let mut expected = first.proposal.target_head;
        let mut report = BatchReport { applied: vec![], failed: None, pending: vec![] };
        for group in &self.groups {
            if !proceed(group) {
                break;
            }
            match reviewer.promote(group.proposal, expected, &gates) {
                Ok(head) => {
                    expected = head;
                    report.applied.push(group.proposal.id.clone());
                }
                Err(error) => {
                    report.failed = Some((group.proposal.id.clone(), error));
                    break;
                }
            }
        }
        report.pending = self.groups.iter().skip(report.applied.len()).map(|g| g.proposal.id.clone()).collect();
        Ok(report)
    }
}
