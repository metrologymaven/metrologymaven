//! Runs the commands of a branch again on another head (spec node `CORE.RPL.RETGT.REBASE`, decision
//! D-124).
//!
//! [`rebase`] finds the nearest common ancestor of the source and the target head, checks everything
//! that lies between it and the source head, and only then gives those entries one after the other to a
//! [`Target`], which holds a scratch copy of the project at the target head. The result has a draft for
//! each step and says which steps give something else on the target. Nothing here appends an entry or
//! moves a head.
//!
//! What the caller has to do with a result is in D-124: show the steps with another result to the person
//! who decides ([`RebaseResult::changed`]), have the confirmation name the list
//! ([`RebaseResult::digest`]), and write all drafts or none, only while the target head is still
//! [`RebaseResult::target`].

use crate::classify::ReplayOutcome;
use crate::run::CancelCheck;
use fid_canon::{digest_bytes, to_canonical_bytes, CValue, Digest};
use fid_journal::{
    CommandDraft, DraftBody, EntryDraft, EntryKind, Field, HeaderBody, OutputDigest, RecordedCall, ReplayRecord,
    VerifiedEntry, GENESIS_PREV,
};
use fid_types::SideEffect;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

/// Most entries on the path from the ancestor to the source head; a promotion takes no more steps.
pub const MAX_STEPS: usize = 10_000;
/// The search looks for a cancel once in this many entries.
const CANCEL_EVERY: usize = 1024;
/// The code of a step that read the journal itself.
pub const READS_THE_JOURNAL: &str = "reads_the_journal";
/// Observation kind of the newest journal entry.
const JOURNAL_TAIL: &str = "journal_tail";

/// The entries of the project.
pub trait Entries {
    /// The logical parent of `entry`; `None` for one on the empty state. An entry that is not there is an
    /// error.
    fn parent(&self, entry: &Digest) -> Result<Option<Digest>, String>;
    /// The entry with its payload, verified.
    fn entry(&self, entry: &Digest) -> Result<VerifiedEntry, String>;
}

/// A scratch copy of the project at the target head.
pub trait Target {
    /// Runs the command of `entry` with its recorded inputs. If it succeeds, the copy is then where the
    /// draft leads.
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
    /// The digest of the events, outputs and decisions on the source branch.
    pub before: Digest,
    /// The same on the target.
    pub after: Digest,
}

/// An entry of the branch that changes nothing in the project, so that it has no draft.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LeftOut {
    pub source_entry: Digest,
    /// The command, `id@major`, or `head_move`.
    pub what: String,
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
    pub source: Digest,
    /// The head that the commands ran on; `None` for the empty state.
    pub target: Option<Digest>,
    /// `None` for the empty state.
    pub ancestor: Option<Digest>,
    pub steps: Vec<RebaseStep>,
    /// Undos, redos, new branches and requests for a promotion, which stay behind.
    pub left_out: Vec<LeftOut>,
    /// With one, `steps` are those before it, and nothing may be written.
    pub conflict: Option<Conflict>,
}

impl RebaseResult {
    /// The steps that give something else on the target, with their numbers from 1.
    pub fn changed(&self) -> impl Iterator<Item = (usize, &RebaseStep)> {
        (1..).zip(&self.steps).filter(|(_, s)| s.outcome != ReplayOutcome::Identical)
    }

    /// The digest of everything here but the drafts, whose result each step names. The confirmation of a
    /// person names it, so that it holds for this list only.
    pub fn digest(&self) -> Result<Digest, RebaseError> {
        let steps = self.steps.iter().map(|s| {
            object(vec![
                ("after", hash(&s.after)),
                ("before", hash(&s.before)),
                ("command", text(&s.command)),
                ("outcome", text(s.outcome.as_str())),
                ("source_entry", hash(&s.source_entry)),
            ])
        });
        let left_out = self
            .left_out
            .iter()
            .map(|l| object(vec![("source_entry", hash(&l.source_entry)), ("what", text(&l.what))]));
        let conflict = self.conflict.as_ref().map_or(CValue::Null, |c| {
            object(vec![
                ("code", text(&c.code)),
                ("command", text(&c.command)),
                ("source_entry", hash(&c.source_entry)),
                // At most `MAX_STEPS`, so the number is exact.
                ("step", CValue::Num(c.step as f64)),
                ("why", text(&c.why)),
            ])
        });
        let head = |d: &Option<Digest>| d.as_ref().map_or(CValue::Null, hash);
        digest_of(&object(vec![
            ("ancestor", head(&self.ancestor)),
            ("conflict", conflict),
            ("left_out", CValue::Arr(left_out.collect())),
            ("source", hash(&self.source)),
            ("steps", CValue::Arr(steps.collect())),
            ("target", head(&self.target)),
        ]))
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
    /// The path has more than [`MAX_STEPS`] entries. Nothing has run.
    Limit,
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
            RebaseError::Limit => "limit",
            RebaseError::Cancelled => "cancelled",
            RebaseError::Failed(_) => "failed",
        }
    }
}

impl fmt::Display for RebaseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: ", self.code())?;
        match self {
            RebaseError::Damaged(why) | RebaseError::Failed(why) => f.write_str(why),
            RebaseError::Refused { entry, why } => write!(f, "entry {entry} {why}"),
            RebaseError::Limit => write!(f, "the branch has more than {MAX_STEPS} entries of its own"),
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

fn digest_of(value: &CValue) -> Result<Digest, RebaseError> {
    let bytes = to_canonical_bytes(value).map_err(|e| RebaseError::Failed(format!("a result: {e}")))?;
    Ok(digest_bytes(&bytes))
}

/// The digest of what a command gave.
fn result_digest(events: &[CValue], outputs: &[OutputDigest], decisions: &[String]) -> Result<Digest, RebaseError> {
    let outputs = outputs
        .iter()
        .map(|o| object(vec![("digest", hash(&o.digest)), ("entity", o.entity.as_deref().map_or(CValue::Null, text))]));
    digest_of(&object(vec![
        ("decisions", CValue::Arr(decisions.iter().map(|d| text(d)).collect())),
        ("events", CValue::Arr(events.to_vec())),
        ("outputs", CValue::Arr(outputs.collect())),
    ]))
}

/// The nearest common ancestor of `source` and `target`, and the entries from it (not included) to
/// `source`, oldest first.
fn path(
    entries: &dyn Entries,
    source: &Digest,
    target: Option<&Digest>,
    cancel: &dyn CancelCheck,
) -> Result<(Option<Digest>, Vec<Digest>), RebaseError> {
    let look = |n: usize| {
        if n % CANCEL_EVERY == 0 && cancel.is_cancelled() {
            return Err(RebaseError::Cancelled);
        }
        Ok(())
    };
    let cycle = |d: &Digest| RebaseError::Damaged(format!("entry {d} is its own ancestor"));
    let mut on_target = BTreeSet::new();
    let mut at = target.copied();
    while let Some(entry) = at {
        look(on_target.len())?;
        if !on_target.insert(entry.0) {
            return Err(cycle(&entry));
        }
        at = entries.parent(&entry).map_err(RebaseError::Damaged)?;
    }
    let mut seen = BTreeSet::new();
    let mut way = Vec::new();
    let mut at = Some(*source);
    while let Some(entry) = at.filter(|e| !on_target.contains(&e.0)) {
        look(way.len())?;
        if !seen.insert(entry.0) {
            return Err(cycle(&entry));
        }
        if way.len() >= MAX_STEPS {
            return Err(RebaseError::Limit);
        }
        way.push(entry);
        at = entries.parent(&entry).map_err(RebaseError::Damaged)?;
    }
    way.reverse();
    Ok((at, way))
}

/// Commands that change nothing in the project and nothing that the target would miss.
const LEFT_OUT: [&str; 2] = ["journal.create_branch@1", "journal.request_promote_branch@1"];

/// What there is to do for an entry.
enum Kind {
    Run(RecordedCall),
    /// It changes nothing in the project; with a name, the result lists it.
    Skip(Option<String>),
}

/// What there is to do for `entry`. What D-124 (3) excludes is an error.
fn kind_of(entry: &VerifiedEntry) -> Result<Kind, RebaseError> {
    let header = entry.header();
    let refused = |why: String| RebaseError::Refused { entry: header.hash, why };
    let command = match &header.body {
        HeaderBody::SessionHeader(_) | HeaderBody::PrincipalUpgrade(_) => return Ok(Kind::Skip(None)),
        HeaderBody::HeadMove(moved) if header.logical_parent.unwrap_or(GENESIS_PREV) == moved.to => {
            return Ok(Kind::Skip(Some(EntryKind::HeadMove.as_str().to_string())))
        }
        HeaderBody::HeadMove(_) => {
            return Err(RebaseError::Damaged(format!("entry {} moves a head past its own parent", header.hash)))
        }
        HeaderBody::Command(command) => command,
    };
    let name = format!("{}@{}", command.id, command.major);
    if LEFT_OUT.contains(&name.as_str()) {
        return Ok(Kind::Skip(Some(name)));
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
    Ok(Kind::Run(call))
}

/// The replay record of `entry`, which has one if its call is whole.
fn record_of(entry: &VerifiedEntry) -> Result<ReplayRecord, RebaseError> {
    let refused = |why: String| RebaseError::Refused { entry: entry.header().hash, why };
    let record = entry.payload().values.get(&Field::Replay);
    let record = record.ok_or_else(|| refused("has no replay record".to_string()))?;
    ReplayRecord::from_value(record).map_err(|e| refused(format!("has a bad replay record: {e}")))
}

/// What `entry` recorded.
fn recorded(entry: &VerifiedEntry, record: &ReplayRecord) -> Result<Digest, RebaseError> {
    let refused = |why: &str| RebaseError::Refused { entry: entry.header().hash, why: why.to_string() };
    let HeaderBody::Command(command) = &entry.header().body else { return Err(refused("records no command")) };
    let Some(CValue::Arr(events)) = entry.payload().values.get(&Field::Events) else {
        return Err(refused("has lost its events"));
    };
    result_digest(events, &command.outputs, &record.decisions)
}

/// The command of `draft`, if it is that of `entry` for the same principal.
fn made<'a>(draft: &'a EntryDraft, entry: &VerifiedEntry) -> Option<&'a CommandDraft> {
    let (DraftBody::Command(new), HeaderBody::Command(old)) = (&draft.body, &entry.header().body) else { return None };
    let values = &entry.payload().values;
    let same = new.id == old.id
        && new.major == old.major
        && new.class == old.class
        && new.seed == old.seed
        && draft.principal.kind == entry.header().principal.kind
        && Some(&draft.principal.identity) == values.get(&Field::Identity)
        && draft.human_assertion.is_none();
    same.then_some(new)
}

/// Runs the commands of the branch at `source` since its nearest common ancestor with `target` on a copy
/// of the project at `target` (`None`: the empty state).
///
/// The whole path is checked before the first command runs. A command that does not work on the target
/// ends the run with [`RebaseResult::conflict`]; one that gives something else there does not.
pub fn rebase(
    entries: &dyn Entries,
    source: &Digest,
    target: Option<&Digest>,
    on_target: &mut dyn Target,
    cancel: &dyn CancelCheck,
) -> Result<RebaseResult, RebaseError> {
    let (ancestor, way) = path(entries, source, target, cancel)?;
    let read = |entry: &Digest| {
        if cancel.is_cancelled() {
            return Err(RebaseError::Cancelled);
        }
        let found = entries.entry(entry).map_err(RebaseError::Damaged)?;
        if found.header().hash != *entry {
            return Err(RebaseError::Damaged(format!("entry {entry} was asked for and another one given")));
        }
        Ok(found)
    };
    // The entries are read again for the run: a branch may hold more than fits in memory.
    let mut parent = ancestor;
    for hash in &way {
        let entry = read(hash)?;
        // The search may have used an index that nothing protects.
        if entry.header().logical_parent != parent {
            return Err(RebaseError::Damaged(format!("entry {hash} has another parent than the search was told")));
        }
        kind_of(&entry)?;
        parent = Some(*hash);
    }
    let mut result = RebaseResult {
        source: *source,
        target: target.copied(),
        ancestor,
        steps: Vec::new(),
        left_out: Vec::new(),
        conflict: None,
    };
    for hash in &way {
        let entry = read(hash)?;
        let call = match kind_of(&entry)? {
            Kind::Run(call) => call,
            Kind::Skip(what) => {
                result.left_out.extend(what.map(|what| LeftOut { source_entry: *hash, what }));
                continue;
            }
        };
        let record = record_of(&entry)?;
        let before = recorded(&entry, &record)?;
        let command = call.command.to_string();
        let run = if record.observations.iter().any(|o| o.kind() == JOURNAL_TAIL) {
            let why = "the command read the journal, which is another one on the target".to_string();
            Err(Stop::Conflict { code: READS_THE_JOURNAL.to_string(), why })
        } else {
            on_target.run(&entry, &call, cancel)
        };
        let draft = match run {
            Ok(draft) => draft,
            Err(Stop::Cancelled) => return Err(RebaseError::Cancelled),
            Err(Stop::Failed(why)) => return Err(RebaseError::Failed(why)),
            Err(Stop::Conflict { code, why }) => {
                let step = result.steps.len() + 1;
                result.conflict = Some(Conflict { step, source_entry: *hash, command, code, why });
                return Ok(result);
            }
        };
        let new = made(&draft, &entry)
            .ok_or_else(|| RebaseError::Failed(format!("the draft for {hash} is not of the same command")))?;
        let decisions = new.replay.as_ref().map(|r| r.decisions.as_slice()).unwrap_or_default();
        let after = result_digest(&new.events, &new.outputs, decisions)?;
        let outcome = if before == after { ReplayOutcome::Identical } else { ReplayOutcome::Divergent };
        result.steps.push(RebaseStep { source_entry: *hash, command, draft, outcome, before, after });
    }
    Ok(result)
}
