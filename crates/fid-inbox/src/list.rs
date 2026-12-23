//! Deterministic fold of the verified Record Journal into the Inbox read model.
use crate::{
    actions::reject::{self, Rejection},
    field, journal_error, obj, text, UntrustedText,
};
use fid_bus::error::{BusError, Detail, ValidationReason};
use fid_bus::handler::StateView;
use fid_canon::CValue;
use fid_journal::{
    branch::{BranchName, Branches, Owner},
    promote::{PromoEvent, BRANCH_PROMOTED, PROTECTED_BRANCH_PROMOTED},
    EventSource, Field, HeaderBody, VerifiedEntry,
};
use fid_types::{Digest, PrincipalKind, SideEffect};
use std::collections::{BTreeMap, BTreeSet};

/// The host streams verified payload openings, never fabricated events from a command's arguments.
/// By default a span tag comes from a committed command's optional `span_id` metadata.
/// A host with a separate journal tag index may resolve that index by entry hash instead.
pub trait EntrySource: Send + Sync {
    fn visit(&self, visit: &mut dyn FnMut(VerifiedEntry) -> Result<(), BusError>) -> Result<(), BusError>;
    /// Read an immutable ResultRecord by its content address, respecting the fetch bound.
    fn read_object(&self, _digest: &Digest, _max_len: usize) -> crate::ObjectRead {
        crate::ObjectRead::Missing
    }
    /// The project as it is at `head`, `None` where the host has none. The journal names an entity by the digest
    /// of its body, which no store holds.
    fn state(&self, _head: Digest) -> Result<Option<Box<dyn StateView>>, BusError> {
        Ok(None)
    }
    /// Optional read-only index of agent.show_brief responses pinned to a head.
    fn show_brief(&self, _head: Digest) -> Result<Option<CValue>, BusError> {
        Ok(None)
    }
    fn bounds(&self, _head: Digest, _id: &str) -> Option<crate::diff::visual::Bounds> {
        None
    }
    fn span(&self, entry: &VerifiedEntry) -> Result<Option<String>, BusError> {
        let Some(tag) = entry.payload().values.get(&Field::Args).and_then(|args| field(args, "span_id")) else {
            return Ok(None);
        };
        match tag {
            CValue::Str(s) if !s.is_empty() && s.len() <= 512 => Ok(Some(s.clone())),
            _ => Err(journal_error()),
        }
    }
    /// Registry title, falling back to the exact command ID when the build no longer offers it.
    fn title(&self, command: &str) -> String {
        command.to_owned()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Author {
    pub client_id: UntrustedText,
    pub declared_model: UntrustedText,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    Open,
    Applied,
    Rejected,
}
impl State {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Open => "open",
            Self::Applied => "applied",
            Self::Rejected => "rejected",
        }
    }
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProposalSummary {
    pub id: String,
    pub branch: BranchName,
    pub span: Option<UntrustedText>,
    pub author: Author,
    pub command_count: usize,
    pub classes: BTreeSet<SideEffect>,
    pub base_head: Digest,
    pub created_at: String,
    pub state: State,
    pub stale: bool,
    pub head: Digest,
    pub target: BranchName,
    pub target_head: Digest,
    pub protected: bool,
    pub first_seq: u64,
    pub last_seq: u64,
    pub titles: Vec<String>,
    /// The physical branch may contain later spans beyond this review boundary.
    pub branch_head: Digest,
    /// An earlier unpromoted span on the same physical branch.
    pub predecessor: Option<Digest>,
}
impl ProposalSummary {
    pub fn to_value(&self) -> CValue {
        obj([
            ("id", CValue::Str(self.id.clone())),
            ("branch", CValue::Str(self.branch.to_string())),
            ("span", self.span.as_ref().map_or(CValue::Null, |s| CValue::Str(s.as_untrusted().clone()))),
            (
                "author",
                obj([
                    ("client_id", CValue::Str(self.author.client_id.as_untrusted().clone())),
                    ("declared_model", CValue::Str(self.author.declared_model.as_untrusted().clone())),
                ]),
            ),
            ("command_count", CValue::Num(self.command_count as f64)),
            ("classes", CValue::Arr(self.classes.iter().map(|c| CValue::Str(c.as_str().into())).collect())),
            ("base_head", CValue::Str(self.base_head.to_string())),
            ("head", CValue::Str(self.head.to_string())),
            ("created_at", CValue::Str(self.created_at.clone())),
            ("state", CValue::Str(self.state.as_str().into())),
            ("stale", CValue::Bool(self.stale)),
        ])
    }
}

pub fn list_proposals(rows: &[ProposalSummary], include_closed: bool) -> CValue {
    CValue::Arr(
        rows.iter().filter(|p| include_closed || p.state == State::Open).map(ProposalSummary::to_value).collect(),
    )
}

pub(crate) fn proposal_id(branch: &str, span: Option<&str>) -> Result<String, BusError> {
    let key =
        CValue::Arr(vec![CValue::Str(branch.to_owned()), span.map_or(CValue::Null, |s| CValue::Str(s.to_owned()))]);
    Ok(Digest::from_bytes(fid_canon::digest(&key).map_err(|_| journal_error())?.0).hex().to_owned())
}

fn limit() -> BusError {
    BusError::Validation(ValidationReason::InputLimit, Detail::new("Inbox journal budget exceeded"))
}

#[derive(Default)]
struct Reviews {
    rejected: BTreeSet<Rejection>,
    applied: BTreeSet<(String, Digest)>,
}
impl Reviews {
    fn read(&mut self, e: &VerifiedEntry) -> Result<(), BusError> {
        let h = &e.header();
        let HeaderBody::Command(c) = &h.body else { return Ok(()) };
        let event_type = match (c.id.as_str(), c.major, c.class) {
            ("view.reject_proposal", 1, SideEffect::W2) => reject::EVENT,
            ("journal.promote_branch", 1, SideEffect::W2) => BRANCH_PROMOTED,
            ("journal.promote_protected_branch", 1, SideEffect::W3) => PROTECTED_BRANCH_PROMOTED,
            _ => return Ok(()),
        };
        // Nobody else gets such an entry into the journal (D-072).
        if !matches!(h.principal.kind, PrincipalKind::Human | PrincipalKind::Agent | PrincipalKind::Script) {
            return Err(journal_error());
        }
        let Some(CValue::Arr(events)) = e.payload().values.get(&Field::Events) else { return Err(journal_error()) };
        let mut found = false;
        for (i, event) in events.iter().enumerate() {
            if text(event, "type") != Some(event_type) {
                continue;
            }
            if found || h.event_source(i).map_err(|_| journal_error())? != EventSource::Handler {
                return Err(journal_error());
            }
            found = true;
            let body = field(event, "body").ok_or_else(journal_error)?;
            if event_type == reject::EVENT {
                self.rejected.insert(Rejection::from_entry(body)?);
            } else {
                let PromoEvent::Promoted(p) = PromoEvent::from_parts(event_type, body).map_err(|_| journal_error())?
                else {
                    return Err(journal_error());
                };
                if p.binding.target.as_str() != h.branch {
                    return Err(journal_error());
                }
                self.applied.insert((p.binding.source.to_string(), p.binding.source_head));
            }
        }
        if !found {
            return Err(journal_error());
        }
        Ok(())
    }
}

fn model(e: &VerifiedEntry) -> Result<Option<UntrustedText>, BusError> {
    let identity = e.payload().values.get(&Field::Identity);
    let declared = identity
        .and_then(|v| text(v, "declared_model").or_else(|| text(v, "model")))
        .or_else(|| identity.and_then(|v| field(v, "self_asserted")).and_then(|v| text(v, "model")));
    let brief = if matches!(&e.header().body, HeaderBody::Command(c) if c.id=="agent.attach_brief" && c.major==1) {
        e.payload().values.get(&Field::Args).and_then(|v| field(v, "brief")).and_then(|v| text(v, "model"))
    } else {
        None
    };
    let Some(raw) = brief.or(declared) else { return Ok(None) };
    if raw.len() > 800 || raw.chars().count() > 200 {
        return Err(limit());
    }
    Ok(Some(UntrustedText::new(raw.to_owned())))
}

/// Fold one consistent snapshot. History order determines span boundaries. Distinct tags
/// cannot interleave on a branch: promoting a discontiguous range would approve hidden work.
pub fn snapshot(
    branches: &Branches,
    entries: &dyn EntrySource,
    target_name: &str,
) -> Result<Vec<ProposalSummary>, BusError> {
    let target = branches.get(target_name).filter(|b| b.owner() == Owner::Human).ok_or_else(journal_error)?;
    let mut rows = BTreeMap::<String, ProposalSummary>::new();
    let mut latest = BTreeMap::<String, String>::new();
    let mut reviews = Reviews::default();
    let mut last = 0;
    let mut bytes = 0usize;
    entries.visit(&mut |e| {
        let h = &e.header();
        if h.seq <= last {
            return Err(journal_error());
        }
        last = h.seq;
        if last > 1_000_000 || rows.len() > 100_000 {
            return Err(limit());
        }
        if h.branch == target_name {
            reviews.read(&e)?;
        }
        let Some(b) = branches.get(&h.branch).filter(|b| b.owner() == Owner::Agent) else {
            return Ok(());
        };
        let HeaderBody::Command(c) = &h.body else { return Ok(()) };
        let span = entries.span(&e)?;
        if span.as_ref().is_some_and(|s| s.is_empty() || s.len() > 512 || s.chars().count() > 128) {
            return Err(limit());
        }
        let id = proposal_id(&h.branch, span.as_deref())?;
        if rows.contains_key(&id) && latest.get(&h.branch) != Some(&id) {
            return Err(journal_error());
        }
        let prev = latest.insert(h.branch.clone(), id.clone());
        let predecessor = prev.and_then(|key| rows.get(&key)).map(|r| r.head);
        if fid_journal::utc_instant(&h.time.utc).is_none() {
            return Err(journal_error());
        }
        let base = b.created_from.ok_or_else(journal_error)?;
        let p = rows.entry(id.clone()).or_insert_with(|| ProposalSummary {
            id,
            branch: b.name.clone(),
            span: span.map(UntrustedText::new),
            author: Author {
                client_id: UntrustedText::new(b.name.as_str().split('/').nth(1).unwrap_or_default().to_owned()),
                declared_model: UntrustedText::default(),
            },
            command_count: 0,
            classes: BTreeSet::new(),
            base_head: base,
            created_at: h.time.utc.clone(),
            state: State::Open,
            stale: false,
            head: b.head,
            target: target.name.clone(),
            target_head: target.head,
            protected: target.protected,
            first_seq: h.seq,
            last_seq: h.seq,
            titles: vec![],
            branch_head: b.head,
            predecessor,
        });
        if let Some(name) = model(&e)? {
            p.author.declared_model = name;
        }
        let title = entries.title(&format!("{}@{}", c.id, c.major));
        bytes = bytes.saturating_add(title.len());
        if title.len() > 2048 || bytes > 64 * 1024 * 1024 {
            return Err(limit());
        }
        p.titles.push(title);
        p.classes.insert(c.class);
        p.command_count += 1;
        p.last_seq = h.seq;
        p.head = Digest::from_bytes(h.hash.0);
        Ok(())
    })?;
    if rows.len() > 100_000 {
        return Err(limit());
    }
    let mut proposals = Vec::with_capacity(rows.len());
    for mut p in rows.into_values() {
        if latest.get(p.branch.as_str()) == Some(&p.id) {
            p.head = p.branch_head;
        }
        p.stale = crate::stale::is_stale(&p, p.target_head);
        if reviews.applied.contains(&(p.branch.to_string(), p.head))
            || reviews.applied.contains(&(format!("review/{}", p.id), p.head))
            || target.head == p.head
        {
            p.state = State::Applied;
        } else if reject::is_rejected(&p, &reviews.rejected) {
            p.state = State::Rejected;
        }
        proposals.push(p);
    }
    let applied: BTreeSet<_> = proposals.iter().filter(|p| p.state == State::Applied).map(|p| p.head).collect();
    for p in &mut proposals {
        if p.predecessor.is_some_and(|h| applied.contains(&h)) {
            p.predecessor = None;
        }
    }
    proposals.sort_by_cached_key(|p| (fid_journal::utc_instant(&p.created_at), p.id.clone()));
    Ok(proposals)
}
