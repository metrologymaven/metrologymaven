//! Runs the commands of a branch again on another head (spec node `CORE.RPL.RETGT.REBASE`, decision
//! D-126).
//!
//! [`rebase`] finds the nearest common ancestor of the source and the target head, checks everything
//! that lies between it and the source head, and only then gives those entries one after the other to a
//! [`Target`], which holds a scratch copy of the project at the target head. The result has a draft for
//! each step and says which steps give something else on the target. Nothing here appends an entry or
//! moves a head.
//!
//! What the caller has to do with a result is in D-126: show the person who decides everything in it that is
//! no plain step ([`RebaseResult::to_show`] says if there is anything), have the confirmation name the
//! result ([`RebaseResult::digest`]), and write all drafts or none, only while the target head is still
//! [`RebaseResult::target`].

use crate::classify::ReplayOutcome;
use crate::run::CancelCheck;
use fid_canon::{digest_bytes, to_canonical_bytes, CValue};
use fid_journal::undo::UndoTree;
use fid_journal::{
    CommandDraft, CommandHeader, DraftBody, EntryDraft, EntryHeader, EventSource, Field, HeaderBody, OutputDigest,
    RecordedCall, ReplayRecord, TaggedDigest, VerifiedEntry, R1_RESULT_TAG,
};
use fid_types::{Determinism, Digest, SideEffect};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

/// The code of a step that read the journal itself.
pub const READS_THE_JOURNAL: &str = "reads_the_journal";
/// The code of a step that read something else on the target than what was recorded.
pub const OTHER_INPUTS: &str = "observation_mismatch";
/// The searches look for a cancel once in this many entries.
const CANCEL_EVERY: usize = 1024;
/// Observation kind of the newest journal entry.
const JOURNAL_TAIL: &str = "journal_tail";

/// How much one run may take.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    /// Commands on the path from the ancestor to the source head.
    pub steps: usize,
    /// Bytes of all drafts, in their canonical form.
    pub bytes: usize,
}

impl Default for Limits {
    /// 10,000 steps, as many as a promotion takes, and 256 MiB.
    fn default() -> Limits {
        Limits { steps: 10_000, bytes: 256 << 20 }
    }
}

/// What the headers of a journal say about its branches. It is as good as the headers: only verified ones
/// may be given.
#[derive(Debug, Default)]
pub struct History {
    tree: UndoTree,
    /// Every command that was undone on a branch at some time, also if it was redone since.
    undone: BTreeMap<String, BTreeSet<Digest>>,
    /// The first entry that a copy leads to along `promoted_entry`.
    origins: BTreeMap<Digest, Digest>,
}

impl History {
    /// Takes the next entry, in the order of the journal.
    pub fn push(&mut self, header: &EntryHeader) -> Result<(), RebaseError> {
        let damaged = |why: String| RebaseError::Damaged(format!("entry {}: {why}", header.seq));
        if let Some(promoted) = &header.promoted {
            let copied = types(&promoted.entry);
            for (what, entry) in [("a copy of", copied), ("from the branch at", types(&promoted.from))] {
                if self.tree.node(&entry).is_none() {
                    return Err(damaged(format!("it is {what} {entry}, which is no command before it")));
                }
            }
            self.origins.insert(types(&header.hash), self.origin(&copied));
        }
        let before = self.tree.head(&header.branch);
        self.tree.apply_header(header, |_, _| false).map_err(|e| damaged(e.detail()))?;
        if matches!(header.body, HeaderBody::HeadMove(_)) {
            let seq = |d: &Digest| self.tree.node(d).map_or(0, |n| n.seq);
            let to = self.tree.head(&header.branch).map_or(0, |d| seq(&d));
            let undone = self.undone.entry(header.branch.clone()).or_default();
            // A redo goes to a later one, so nothing is noted for it.
            let mut at = before;
            while let Some(state) = at.filter(|d| seq(d) > to) {
                undone.insert(state);
                at = self.tree.node(&state).and_then(|n| n.parent);
            }
        }
        Ok(())
    }

    /// What `entry` is a copy of in the end; itself if it is none.
    fn origin(&self, entry: &Digest) -> Digest {
        self.origins.get(entry).copied().unwrap_or(*entry)
    }

    /// The commands that lead to `head`, oldest first.
    pub fn path(&self, head: Option<&Digest>) -> Result<Vec<Digest>, RebaseError> {
        let Some(head) = head else { return Ok(Vec::new()) };
        self.tree.entry_path(*head).map_err(|e| RebaseError::Damaged(e.detail()))
    }

    /// The origins of what was undone on `branch` and is not on `path`, its present one, in any copy.
    fn taken_out(&self, branch: &str, path: &[Digest]) -> BTreeSet<Digest> {
        let mut out: BTreeSet<Digest> = self.undone.get(branch).into_iter().flatten().map(|d| self.origin(d)).collect();
        for there in path {
            out.remove(&self.origin(there));
        }
        out
    }
}

/// The entries of the project.
pub trait Entries {
    /// The entry with its payload, verified.
    fn entry(&self, entry: &Digest) -> Result<VerifiedEntry, String>;
}

/// A branch and the head at which it is looked at.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Side<'a> {
    pub branch: &'a str,
    /// `None` for the empty state.
    pub head: Option<Digest>,
}

/// A scratch copy of the project at the target head.
pub trait Target {
    /// Runs the command of `entry` with its recorded inputs, for the principal of the entry. If it succeeds,
    /// the copy is then where the draft leads.
    ///
    /// The draft has the replay record of this run. If the command asked for other inputs than recorded, or
    /// for more or fewer, that is a [`Stop::Conflict`]; the record of the draft is compared as well.
    ///
    /// A new ID that is on the target already is a [`Stop::Conflict`], also if the command itself would
    /// not notice.
    fn run(&mut self, entry: &VerifiedEntry, call: &RecordedCall, cancel: &dyn CancelCheck)
        -> Result<EntryDraft, Stop>;
}

/// Why a [`Target`] has no draft for a step.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Stop {
    /// The command does not work on the target.
    Conflict {
        code: String,
        why: String,
    },
    Cancelled,
    /// The program or the disk failed, which says nothing about the branch.
    Failed(String),
}

/// One command, run again.
#[derive(Debug, Clone, PartialEq)]
pub struct RebaseStep {
    /// The entry on the source branch.
    pub source_entry: Digest,
    /// Its command, `id@major`.
    pub command: String,
    /// The entry for the target. The commit stage sets its time and its logical parent: the first belongs
    /// on the target head, each other on the one before it.
    pub draft: EntryDraft,
    /// `Identical`, or `Divergent` if the command gives something else on the target.
    pub outcome: ReplayOutcome,
    /// The digest of what the command did on the source branch (D-126, 10).
    pub before: Digest,
    /// The same on the target.
    pub after: Digest,
    /// Somebody has undone this command, or a copy of it, on the target. The promotion would bring it back.
    pub undone_on_target: bool,
    /// Its arguments were chosen after a reading of the branch, which the target may answer differently.
    pub used_a_reading: bool,
    /// For each element that this step writes and that the target has written since the ancestor, the last entry
    /// of the target that did: the step goes over what is there, also if its result is the same as on the branch.
    pub over: Vec<Digest>,
}

/// A command of the branch that changes nothing in the project, so that it has no draft.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LeftOut {
    pub source_entry: Digest,
    pub command: String,
}

/// A command that the target has and that was undone on the branch. A promotion does not undo it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Kept {
    pub on_target: Digest,
    pub command: String,
}

/// A command that the target has taken over before, so that it does not run again.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Taken {
    pub source_entry: Digest,
    /// The entry on the target that is a copy of it, or that both are copies of.
    pub on_target: Digest,
    pub command: String,
}

/// The step that does not work on the target.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Conflict {
    /// Its number, from 1.
    pub step: usize,
    pub source_entry: Digest,
    pub command: String,
    pub code: String,
    pub why: String,
}

/// What a branch gives on another head.
#[derive(Debug, Clone, PartialEq)]
pub struct RebaseResult {
    /// The source head.
    pub source: Digest,
    /// The head that the commands ran on; `None` for the empty state.
    pub target: Option<Digest>,
    /// `None` for the empty state.
    pub ancestor: Option<Digest>,
    pub steps: Vec<RebaseStep>,
    /// New branches and requests for a promotion, which stay behind.
    pub left_out: Vec<LeftOut>,
    /// What an earlier promotion has put on the target.
    pub taken: Vec<Taken>,
    /// What the branch has undone and the target still has.
    pub kept: Vec<Kept>,
    /// With one, `steps` are those before it, and nothing may be written.
    pub conflict: Option<Conflict>,
}

impl RebaseResult {
    /// The steps that give something else on the target, with their numbers from 1.
    pub fn changed(&self) -> impl Iterator<Item = (usize, &RebaseStep)> {
        (1..).zip(&self.steps).filter(|(_, s)| s.outcome != ReplayOutcome::Identical)
    }

    /// Whether a person has to be told more than that the commands run on the target: a step with another
    /// result, after a reading, over a change of the target, or one that was undone there, or anything in the other lists.
    pub fn to_show(&self) -> bool {
        self.changed().next().is_some()
            || self.steps.iter().any(|s| s.undone_on_target || s.used_a_reading || !s.over.is_empty())
            || !(self.left_out.is_empty() && self.taken.is_empty() && self.kept.is_empty())
            || self.conflict.is_some()
    }

    /// The digest of [`RebaseResult::to_value`]. Whoever confirms a promotion names it, so that the
    /// confirmation holds for this list only.
    pub fn digest(&self) -> Result<Digest, RebaseError> {
        digest_of(&self.to_value())
    }

    /// Everything here but the drafts, whose result each step names: what a surface shows before somebody
    /// confirms.
    pub fn to_value(&self) -> CValue {
        let steps = self.steps.iter().map(|s| {
            object(vec![
                ("after", hash(&s.after)),
                ("before", hash(&s.before)),
                ("command", text(&s.command)),
                ("outcome", text(s.outcome.as_str())),
                ("over", CValue::Arr(s.over.iter().map(hash).collect())),
                ("source_entry", hash(&s.source_entry)),
                ("undone_on_target", CValue::Bool(s.undone_on_target)),
                ("used_a_reading", CValue::Bool(s.used_a_reading)),
            ])
        });
        let left_out = self
            .left_out
            .iter()
            .map(|l| object(vec![("command", text(&l.command)), ("source_entry", hash(&l.source_entry))]));
        let kept =
            self.kept.iter().map(|k| object(vec![("command", text(&k.command)), ("on_target", hash(&k.on_target))]));
        let taken = self.taken.iter().map(|t| {
            object(vec![
                ("command", text(&t.command)),
                ("on_target", hash(&t.on_target)),
                ("source_entry", hash(&t.source_entry)),
            ])
        });
        let conflict = self.conflict.as_ref().map_or(CValue::Null, |c| {
            object(vec![
                ("code", text(&c.code)),
                ("command", text(&c.command)),
                ("source_entry", hash(&c.source_entry)),
                // Far below 2^53, so exact.
                ("step", CValue::Num(c.step as f64)),
                ("why", text(&c.why)),
            ])
        });
        let head = |d: &Option<Digest>| d.as_ref().map_or(CValue::Null, hash);
        object(vec![
            ("ancestor", head(&self.ancestor)),
            ("conflict", conflict),
            ("kept", CValue::Arr(kept.collect())),
            ("left_out", CValue::Arr(left_out.collect())),
            ("source", hash(&self.source)),
            ("steps", CValue::Arr(steps.collect())),
            ("taken", CValue::Arr(taken.collect())),
            ("target", head(&self.target)),
        ])
    }
}

/// Why there is no result.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RebaseError {
    /// The entries do not lead from the heads to the empty state.
    Damaged(String),
    /// An entry of the path is never run on another head. Nothing has run.
    Refused {
        entry: Digest,
        why: String,
    },
    /// More than [`Limits`] allows.
    Limit(String),
    Cancelled,
    /// The program or the disk failed, which says nothing about the branch.
    Failed(String),
}

impl RebaseError {
    /// Stable code.
    pub fn code(&self) -> &'static str {
        match self {
            RebaseError::Damaged(_) => "damaged",
            RebaseError::Refused { .. } => "refused",
            RebaseError::Limit(_) => "limit",
            RebaseError::Cancelled => "cancelled",
            RebaseError::Failed(_) => "failed",
        }
    }
}

impl fmt::Display for RebaseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: ", self.code())?;
        match self {
            RebaseError::Damaged(why) | RebaseError::Failed(why) | RebaseError::Limit(why) => f.write_str(why),
            RebaseError::Refused { entry, why } => write!(f, "entry {entry} {why}"),
            RebaseError::Cancelled => f.write_str("the run was cancelled"),
        }
    }
}

impl std::error::Error for RebaseError {}

fn text(s: &str) -> CValue {
    CValue::Str(s.to_string())
}

fn hash(d: &Digest) -> CValue {
    CValue::Str(d.to_string())
}

fn object(fields: Vec<(&str, CValue)>) -> CValue {
    CValue::Obj(fields.into_iter().map(|(k, v)| (k.to_string(), v)).collect::<BTreeMap<_, _>>())
}

fn types(d: &fid_canon::Digest) -> Digest {
    Digest::from_bytes(d.0)
}

fn canonical(value: &CValue) -> Result<Vec<u8>, RebaseError> {
    to_canonical_bytes(value).map_err(|e| RebaseError::Failed(format!("a value has no canonical form: {e}")))
}

fn digest_of(value: &CValue) -> Result<Digest, RebaseError> {
    Ok(types(&digest_bytes(&canonical(value)?)))
}

/// All that an entry says of what its command did, but for the readings, which come from the caller.
struct Did<'a> {
    determinism: Determinism,
    events: &'a [CValue],
    /// Empty if the handler made every event. The events of [`EventSource::BusRoute`] are left out: they made
    /// the branch of an agent with its first command, and are nothing that the command did (D-126, 10).
    sources: &'a [EventSource],
    inputs: Vec<&'a TaggedDigest>,
    outputs: &'a [OutputDigest],
    algorithms: Vec<String>,
    record: &'a ReplayRecord,
}

impl Did<'_> {
    fn to_value(&self) -> Result<CValue, RebaseError> {
        let outputs = self.outputs.iter().map(|o| {
            object(vec![
                ("digest", hash(&types(&o.digest))),
                ("entity", o.entity.as_deref().map_or(CValue::Null, text)),
            ])
        });
        let inputs =
            self.inputs.iter().map(|i| object(vec![("digest", hash(&types(&i.digest))), ("tag", text(&i.tag))]));
        let routed = |n: usize| self.sources.get(n) == Some(&EventSource::BusRoute);
        let events = self.events.iter().enumerate().filter(|(n, _)| !routed(*n)).map(|(_, e)| e.clone()).collect();
        let sources: Vec<_> = self.sources.iter().filter(|s| **s != EventSource::BusRoute).collect();
        let sources = if sources.iter().all(|s| **s == EventSource::Handler) { Vec::new() } else { sources };
        // Decisions and values; what it read is compared on its own.
        let given = ReplayRecord {
            decisions: self.record.decisions.clone(),
            values: self.record.values.clone(),
            ..ReplayRecord::default()
        };
        let given = given.to_value().map_err(|e| RebaseError::Failed(format!("a replay record: {e}")))?;
        Ok(object(vec![
            ("algorithms", CValue::Arr(self.algorithms.iter().map(|a| text(a)).collect())),
            ("determinism", text(self.determinism.as_str())),
            ("event_sources", CValue::Arr(sources.iter().map(|s| text(s.as_str())).collect())),
            ("events", CValue::Arr(events)),
            ("given", given),
            ("inputs", CValue::Arr(inputs.collect())),
            ("outputs", CValue::Arr(outputs.collect())),
        ]))
    }
}

/// Commands that change nothing in the project and nothing that the target would miss.
const LEFT_OUT: [&str; 2] = ["journal.create_branch@1", "journal.request_promote_branch@1"];

/// The call that `entry` records, or `None` for a command that is left out. What D-126 (3) excludes is an
/// error.
fn call_of(entry: &VerifiedEntry) -> Result<Option<RecordedCall>, RebaseError> {
    let header = entry.header();
    let refused = |why: String| RebaseError::Refused { entry: types(&header.hash), why };
    let HeaderBody::Command(command) = &header.body else {
        return Err(RebaseError::Damaged(format!("entry {} is no command, but a state is", header.hash)));
    };
    let name = format!("{}@{}", command.id, command.major);
    if LEFT_OUT.contains(&name.as_str()) {
        return Ok(None);
    }
    if command.id.starts_with("journal.") {
        return Err(refused(format!("is {name}, which changes the journal and not the project")));
    }
    if !matches!(command.class, SideEffect::W1 | SideEffect::W2) {
        return Err(refused(format!("is {name} of class {}, which is never run again", command.class.as_str())));
    }
    if header.human_assertion.is_some() {
        return Err(refused(format!("is {name}, which a person has confirmed for that entry only")));
    }
    let call = RecordedCall::from_entry(entry).map_err(|e| refused(format!("cannot be read: {e}")))?;
    if !call.whole {
        return Err(refused(format!("is {name}, and not everything it took is recorded")));
    }
    Ok(Some(call))
}

/// The replay record of `entry`, which has one if its call is whole.
fn record_of(entry: &VerifiedEntry) -> Result<ReplayRecord, RebaseError> {
    let refused = |why: String| RebaseError::Refused { entry: types(&entry.header().hash), why };
    let record = entry.payload().values.get(&Field::Replay);
    let record = record.ok_or_else(|| refused("has no replay record".to_string()))?;
    ReplayRecord::from_value(record).map_err(|e| refused(format!("has a bad replay record: {e}")))
}

/// Whether `copy` records the call `call` of `entry`, as a copy of it does.
fn same_call(entry: &VerifiedEntry, call: &RecordedCall, copy: &VerifiedEntry) -> Result<bool, RebaseError> {
    let hash = types(&copy.header().hash);
    let other = RecordedCall::from_entry(copy)
        .map_err(|e| RebaseError::Refused { entry: hash, why: format!("is on the target and cannot be read: {e}") })?;
    Ok(other.command == call.command
        && other.params == call.params
        && other.seed == call.seed
        && copy.header().principal.kind == entry.header().principal.kind)
}

/// What `entry` recorded.
fn recorded(entry: &VerifiedEntry, record: &ReplayRecord) -> Result<Digest, RebaseError> {
    let refused = |why: &str| RebaseError::Refused { entry: types(&entry.header().hash), why: why.to_string() };
    let HeaderBody::Command(command) = &entry.header().body else { return Err(refused("records no command")) };
    let Some(CValue::Arr(events)) = entry.payload().values.get(&Field::Events) else {
        return Err(refused("has lost its events"));
    };
    let did = Did {
        determinism: command.determinism,
        events,
        sources: command.event_sources.as_deref().unwrap_or_default(),
        inputs: command.inputs.iter().filter(|i| i.tag != R1_RESULT_TAG).collect(),
        outputs: &command.outputs,
        algorithms: command.algorithms.iter().map(ToString::to_string).collect(),
        record,
    };
    digest_of(&did.to_value()?)
}

/// The readings that `command` names.
fn readings(command: &CommandHeader) -> impl Iterator<Item = &fid_canon::Digest> {
    command.inputs.iter().filter(|i| i.tag == R1_RESULT_TAG).map(|i| &i.digest)
}

/// What `new`, a command with the replay record `record`, did, and how many bytes `draft` takes.
fn drafted(draft: &EntryDraft, new: &CommandDraft, record: &ReplayRecord) -> Result<(Digest, usize), RebaseError> {
    let did = Did {
        determinism: new.determinism,
        events: &new.events,
        sources: &new.event_sources,
        inputs: new.inputs.iter().collect(),
        outputs: &new.outputs,
        algorithms: new.algorithms.iter().map(ToString::to_string).collect(),
        record,
    };
    let did = canonical(&did.to_value()?)?;
    let read = record.to_value().map_err(|e| RebaseError::Failed(format!("a replay record: {e}")))?;
    let mut bytes = did.len().saturating_add(draft.reason.as_ref().map_or(0, String::len));
    let on_behalf_of = draft.principal.on_behalf_of.as_ref();
    for value in [&new.args, &read, &draft.principal.identity].into_iter().chain(on_behalf_of) {
        bytes = bytes.saturating_add(canonical(value)?.len());
    }
    // As a text of the header.
    bytes = bytes.saturating_add(new.consumed_r1.len().saturating_mul(71));
    Ok((types(&digest_bytes(&did)), bytes))
}

/// What is wrong with a draft.
enum Unfit {
    /// It is not of this command for this principal: the program is wrong, not the branch.
    Other(&'static str),
    /// The command read something else.
    Inputs,
}

/// The command of `draft` and its replay record, if it is that of `entry` with the recorded inputs.
fn made<'a>(
    draft: &'a EntryDraft,
    entry: &VerifiedEntry,
    record: &ReplayRecord,
) -> Result<(&'a CommandDraft, &'a ReplayRecord), Unfit> {
    let header = entry.header();
    let (DraftBody::Command(new), HeaderBody::Command(old)) = (&draft.body, &header.body) else {
        return Err(Unfit::Other("kind"));
    };
    let values = &entry.payload().values;
    let same = |new: Option<&CValue>, field: Field| match (new, values.get(&field)) {
        (None, None) => true,
        (Some(new), Some(old)) => matches!((canonical(new), canonical(old)), (Ok(a), Ok(b)) if a == b),
        _ => false,
    };
    let reason = draft.reason.as_deref().map(text);
    let checks = [
        ("command", new.id == old.id && new.major == old.major && new.class == old.class),
        ("seed", new.seed == old.seed),
        ("consumed_r1", new.consumed_r1.iter().eq(readings(old))),
        ("arguments", same(Some(&new.args), Field::Args)),
        ("principal", draft.principal.kind == header.principal.kind),
        ("identity", same(Some(&draft.principal.identity), Field::Identity)),
        ("on_behalf_of", same(draft.principal.on_behalf_of.as_ref(), Field::OnBehalfOf)),
        ("ai_assistance", draft.ai_assistance == header.ai_assistance),
        ("reason", same(reason.as_ref(), Field::Reason)),
        ("agent_coedited", draft.agent_coedited == header.agent_coedited),
        // Both come from the commit stage, and only for a promotion that a person has confirmed.
        ("human_assertion", draft.human_assertion.is_none()),
        // The target is there, and an agent has its branch.
        ("route", !new.event_sources.contains(&EventSource::BusRoute)),
        ("promoted", draft.promoted.is_none()),
    ];
    if let Some((what, _)) = checks.iter().find(|(_, fits)| !fits) {
        return Err(Unfit::Other(what));
    }
    match &new.replay {
        None => Err(Unfit::Other("replay record")),
        Some(read)
            if !read.gaps.is_empty() || read.observations != record.observations || others(read) != others(record) =>
        {
            Err(Unfit::Inputs)
        }
        Some(read) => Ok((new, read)),
    }
}

/// The context of a record without the channel of the call: a command that runs again comes on another one.
fn others(record: &ReplayRecord) -> Vec<(&String, &String)> {
    record.context.iter().filter(|(name, _)| name.as_str() != "channel").collect()
}

/// Runs the commands of `source` since its nearest common ancestor with `target` on a copy of the project
/// at the head of `target`. `history` holds the whole journal.
///
/// The whole path is checked before the first command runs. A command that the target has taken over
/// already does not run ([`RebaseResult::taken`]). A command that does not work on the target ends the run
/// with [`RebaseResult::conflict`]; one that gives something else there does not.
pub fn rebase(
    history: &History,
    entries: &dyn Entries,
    source: Side<'_>,
    target: Side<'_>,
    on_target: &mut dyn Target,
    limits: Limits,
    cancel: &dyn CancelCheck,
) -> Result<RebaseResult, RebaseError> {
    let look = || if cancel.is_cancelled() { Err(RebaseError::Cancelled) } else { Ok(()) };
    let Some(source_head) = source.head else {
        return Err(RebaseError::Damaged(format!("the branch {} has no entry", source.branch)));
    };
    look()?;
    let ours = history.path(source.head.as_ref())?;
    let theirs = history.path(target.head.as_ref())?;
    let shared = ours.iter().zip(&theirs).take_while(|(a, b)| a == b).count();
    let (common, way) = ours.split_at(shared);
    if way.len() > limits.steps {
        return Err(RebaseError::Limit(format!(
            "the branch has more than {} commands since the ancestor, with those that the target has taken over",
            limits.steps
        )));
    }
    let read = |entry: &Digest| {
        look()?;
        let found = entries.entry(entry).map_err(RebaseError::Damaged)?;
        if types(&found.header().hash) != *entry {
            return Err(RebaseError::Damaged(format!("entry {entry} was asked for and another one given")));
        }
        Ok(found)
    };

    let mut result = RebaseResult {
        source: source_head,
        target: target.head,
        ancestor: common.last().copied(),
        steps: Vec::new(),
        left_out: Vec::new(),
        taken: Vec::new(),
        kept: Vec::new(),
        conflict: None,
    };
    let undone_here = history.taken_out(source.branch, &ours);
    let undone_there = history.taken_out(target.branch, &theirs);
    // Everything on the target since the ancestor, by the entry that it leads to.
    let mut there = BTreeMap::new();
    for (n, entry) in theirs.iter().enumerate() {
        if n % CANCEL_EVERY == 0 {
            look()?;
        }
        let origin = history.origin(entry);
        if undone_here.contains(&origin) {
            let command = history.tree.node(entry).map(|n| n.command.clone()).unwrap_or_default();
            result.kept.push(Kept { on_target: *entry, command });
        }
        if n >= shared {
            there.insert(origin, *entry);
        }
    }

    // The entries are read again for the run, so that only the drafts are in memory.
    let mut taken = BTreeMap::new();
    for hash in way {
        let entry = read(hash)?;
        let Some(call) = call_of(&entry)? else { continue };
        if let Some(on_target) = there.get(&history.origin(hash)) {
            if !same_call(&entry, &call, &read(on_target)?)? {
                let why = format!("entry {on_target} is no copy of {hash}, although it says so");
                return Err(RebaseError::Damaged(why));
            }
            taken.insert(*hash, *on_target);
        }
    }

    // The last change of each element on the target that is no work of the branch.
    let own: BTreeSet<Digest> = way.iter().map(|entry| history.origin(entry)).collect();
    let mut changed_there: BTreeMap<String, Digest> = BTreeMap::new();
    for entry in theirs.get(shared..).unwrap_or_default() {
        if own.contains(&history.origin(entry)) {
            continue;
        }
        let there = read(entry)?;
        let HeaderBody::Command(command) = &there.header().body else { continue };
        changed_there.extend(command.outputs.iter().filter_map(|o| Some((o.entity.clone()?, *entry))));
    }

    let mut bytes = 0usize;
    for hash in way {
        let entry = read(hash)?;
        let Some(call) = call_of(&entry)? else {
            let command = history.tree.node(hash).map(|n| n.command.clone()).unwrap_or_default();
            result.left_out.push(LeftOut { source_entry: *hash, command });
            continue;
        };
        let command = call.command.to_string();
        if let Some(on_target) = taken.get(hash) {
            result.taken.push(Taken { source_entry: *hash, on_target: *on_target, command });
            continue;
        }
        let record = record_of(&entry)?;
        let before = recorded(&entry, &record)?;
        let run = if record.observations.iter().any(|o| o.kind() == JOURNAL_TAIL) {
            let why = "the command read the journal, which is another one on the target".to_string();
            Err(Stop::Conflict { code: READS_THE_JOURNAL.to_string(), why })
        } else {
            on_target.run(&entry, &call, cancel)
        };
        let (draft, after, size) = match run.map(|draft| {
            let sized = made(&draft, &entry, &record).map(|(new, read)| drafted(&draft, new, read));
            (draft, sized)
        }) {
            Ok((draft, Ok(sized))) => {
                let (after, size) = sized?;
                (draft, after, size)
            }
            Ok((_, Err(Unfit::Other(what)))) => {
                return Err(RebaseError::Failed(format!("the draft for {hash} has another {what}")));
            }
            Err(Stop::Cancelled) => return Err(RebaseError::Cancelled),
            Err(Stop::Failed(why)) => return Err(RebaseError::Failed(why)),
            stopped @ (Ok((_, Err(Unfit::Inputs))) | Err(Stop::Conflict { .. })) => {
                let (code, why) = match stopped {
                    Err(Stop::Conflict { code, why }) => (code, why),
                    _ => {
                        let why = "the command read other inputs on the target than were recorded".to_string();
                        (OTHER_INPUTS.to_string(), why)
                    }
                };
                let step = result.steps.len() + 1;
                result.conflict = Some(Conflict { step, source_entry: *hash, command, code, why });
                return Ok(result);
            }
        };
        let outcome = if before == after { ReplayOutcome::Identical } else { ReplayOutcome::Divergent };
        bytes = bytes.saturating_add(size);
        if bytes > limits.bytes {
            return Err(RebaseError::Limit(format!("the new entries take more than {} bytes", limits.bytes)));
        }
        let used_a_reading = matches!(&entry.header().body, HeaderBody::Command(c) if readings(c).next().is_some());
        let undone_on_target = undone_there.contains(&history.origin(hash));
        let over: BTreeSet<Digest> = match &draft.body {
            DraftBody::Command(new) => {
                let written = new.outputs.iter().filter_map(|o| o.entity.as_ref());
                written.filter_map(|id| changed_there.get(id)).copied().collect()
            }
            _ => BTreeSet::new(),
        };
        result.steps.push(RebaseStep {
            source_entry: *hash,
            command,
            draft,
            outcome,
            before,
            after,
            undone_on_target,
            used_a_reading,
            over: over.into_iter().collect(),
        });
    }
    Ok(result)
}
