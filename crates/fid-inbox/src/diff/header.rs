//! The only Inbox view of confidence. Agent fields are carried unchanged until
//! rendered as non-interactive, escaped plain text.
use crate::{field, text, UntrustedText};
#[cfg(feature = "gui")]
use crate::{
    obj,
    panel::{plain, quoted},
};
use fid_agent::propose::{Confidence, ProposalBrief};
use fid_canon::CValue;
#[cfg(feature = "gui")]
use fid_shell::{PanelUi, ShellBus, UiStyleToken as Style};
#[cfg(feature = "gui")]
use fid_types::CommandId;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Verdict {
    Complete,
    BriefMissing,
    Stale,
    FieldsMissing(Vec<UntrustedText>),
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MismatchKind {
    ClaimedNotChanged,
    ChangedNotClaimed,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Mismatch {
    pub kind: MismatchKind,
    pub id: UntrustedText,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BriefView {
    pub goal: UntrustedText,
    pub rationale: Vec<UntrustedText>,
    pub assumptions: Vec<UntrustedText>,
    pub confidence: Confidence,
    pub confidence_reasons: Vec<UntrustedText>,
    pub client: UntrustedText,
    pub model: UntrustedText,
}
impl From<ProposalBrief> for BriefView {
    fn from(b: ProposalBrief) -> Self {
        let items = |v: Vec<String>| v.into_iter().map(UntrustedText::new).collect();
        Self {
            goal: UntrustedText::new(b.goal),
            rationale: items(b.rationale),
            assumptions: items(b.assumptions),
            confidence: b.confidence,
            confidence_reasons: items(b.confidence_reasons),
            client: UntrustedText::new(b.client),
            model: UntrustedText::new(b.model),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProposalHeader {
    pub verdict: Verdict,
    pub mismatches: Vec<Mismatch>,
    pub brief: Option<BriefView>,
    pub expanded: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HeaderError {
    InvalidResult,
    Command(String),
}

fn bounded(v: &CValue) -> Result<UntrustedText, HeaderError> {
    match v {
        CValue::Str(s) if !s.is_empty() && s.len() <= 256 => Ok(UntrustedText::new(s.clone())),
        _ => Err(HeaderError::InvalidResult),
    }
}

impl ProposalHeader {
    /// Read the typed bus result before the separate MCP taint rendering stage.
    pub fn from_show_brief(value: &CValue) -> Result<Self, HeaderError> {
        use HeaderError::InvalidResult;
        let verdict = match text(value, "verdict") {
            Some("complete") => Verdict::Complete,
            Some("brief_missing") => Verdict::BriefMissing,
            Some("stale") => Verdict::Stale,
            Some("fields_missing") => {
                let Some(CValue::Arr(fields)) = field(value, "fields").or_else(|| field(value, "missing_fields"))
                else {
                    return Err(InvalidResult);
                };
                if fields.is_empty() || fields.len() > 64 {
                    return Err(InvalidResult);
                }
                Verdict::FieldsMissing(fields.iter().map(bounded).collect::<Result<_, _>>()?)
            }
            _ => return Err(InvalidResult),
        };
        let brief = match (field(value, "brief"), &verdict) {
            (Some(CValue::Null), Verdict::BriefMissing | Verdict::FieldsMissing(_)) => None,
            (_, Verdict::BriefMissing) => return Err(InvalidResult),
            (Some(raw), _) => {
                // Use the same schema and word enum as agent.attach_brief.
                match ProposalBrief::from_value(raw) {
                    Ok(b) => Some(BriefView::from(b)),
                    Err(_) if matches!(verdict, Verdict::FieldsMissing(_)) => None,
                    Err(_) => return Err(InvalidResult),
                }
            }
            _ => return Err(InvalidResult),
        };
        let Some(CValue::Arr(items)) = field(value, "mismatches") else { return Err(InvalidResult) };
        if items.len() > 10_000 {
            return Err(InvalidResult);
        }
        let mut mismatches = Vec::with_capacity(items.len());
        for m in items {
            let kind = match text(m, "kind") {
                Some("claimed_not_changed") => MismatchKind::ClaimedNotChanged,
                Some("changed_not_claimed") => MismatchKind::ChangedNotClaimed,
                _ => return Err(InvalidResult),
            };
            mismatches.push(Mismatch { kind, id: bounded(field(m, "id").ok_or(InvalidResult)?)? });
        }
        Ok(Self { verdict, mismatches, brief, expanded: false })
    }

    #[cfg(feature = "gui")]
    pub fn load(bus: &mut ShellBus, branch: &fid_journal::branch::BranchName) -> Result<Self, HeaderError> {
        let command = CommandId::parse("agent.show_brief@1").map_err(|_| HeaderError::InvalidResult)?;
        let reply = bus.submit(command, obj([("branch", CValue::Str(branch.to_string()))]));
        if let Some(error) = reply.error {
            return Err(HeaderError::Command(error.message));
        }
        Self::from_show_brief(reply.result.as_ref().ok_or(HeaderError::InvalidResult)?)
    }

    pub fn explain(&mut self) {
        self.expanded = true;
    }
    #[cfg(feature = "gui")]
    pub fn render(&self, ui: &mut PanelUi) {
        let label = match self.verdict {
            Verdict::Complete => "complete",
            Verdict::Stale => "stale",
            Verdict::BriefMissing => "brief_missing",
            Verdict::FieldsMissing(_) => "fields_missing",
        };
        ui.text(
            "verdict",
            plain(label),
            if self.verdict == Verdict::Stale { Style::StatusStale } else { Style::TextPrimary },
            Style::SurfaceBase,
        );
        if let Verdict::FieldsMissing(fields) = &self.verdict {
            for (i, f) in fields.iter().enumerate() {
                ui.text(&format!("missing{i}"), quoted(f), Style::TextPrimary, Style::SurfaceBase);
            }
        }
        for (i, m) in self.mismatches.iter().enumerate() {
            let kind = match m.kind {
                MismatchKind::ClaimedNotChanged => "claimed_not_changed",
                MismatchKind::ChangedNotClaimed => "changed_not_claimed",
            };
            ui.status_chip(
                &format!("mismatch{i}"),
                "!",
                plain(format!("{kind} {}", quoted(&m.id))),
                Style::TextPrimary,
                Style::SurfaceBase,
            );
        }
        let Some(b) = &self.brief else {
            return;
        };
        let mut label =
            |key: &str, value: &UntrustedText| ui.text(key, quoted(value), Style::AgentText, Style::AgentSurface);
        label("goal", &b.goal);
        label("client", &b.client);
        label("model", &b.model);
        label("confidence", &UntrustedText::new(b.confidence.as_str().to_owned()));
        for (i, r) in b.confidence_reasons.iter().enumerate() {
            label(&format!("confidence_reason{i}"), r);
        }
        for (i, a) in b.assumptions.iter().enumerate() {
            label(&format!("assumption{i}"), a);
        }
        for (i, r) in b.rationale.iter().enumerate().take(if self.expanded { b.rationale.len() } else { 1 }) {
            label(&format!("rationale{i}"), r);
        }
    }
}
