//! `unc.propagate_commit@1`: attaches an uncertainty to its result. Spec node `UNC.PROP.SELECT`.
//!
//! **Nothing is kept between the calls.** The command gets the digest of the statement that
//! `unc.propagate_auto@1` or `unc.compare_methods@1` showed, with the same seed, and calculates it again. If anything
//! changed, the value, the model, its binding, another value or the kernel, another digest comes out and nothing is
//! committed (`stale_statement`).
//!
//! **Who answers.** The statement that is stored names who attached it, so its digest is another one; the event has
//! both. What an agent or a script attaches is a proposal, unless they attach it with `adopt`; the statement then
//! names them as who adopted it (D-072). A proposal is taken over by attaching the same as a person or with `adopt`.
//! Until then it does not push aside what somebody answers for.
//!
//! **How long it holds.** A host gives it to its result while the result, and every other result whose value the
//! model took, is stored as it was ([`Attached::of`]). A later binding changes nothing: the statement names its own.

use super::select::{bits, document, seed_of, select, Evaluation, Kind, Selection};
use super::{bad, object, only, texts, InForceRow, PropagateCtx, PropagateError};
use crate::model_store::command::branch_allowed;
use crate::model_store::{AuthorKind, StoreError};
use crate::results::MAX_ID_BYTES;
use crate::uec::{is_open, token};
use fid_canon::{parse_with_limits, to_canonical_bytes, CValue};
use fid_kunc::{EvidenceClass, Mark, PrincipalKind, Provenance, UncertaintyStatement};
use fid_registry::{fid_command, fid_commands, CommandDef, FidSchema};
use fid_replay::ReplayOutcome;
use fid_types::Digest;
use std::collections::BTreeMap;

/// `unc.propagate_commit@1`.
pub const PROPAGATE_COMMIT: &str = "unc.propagate_commit@1";
/// Largest event, in bytes: a statement and what is said beside it.
const MAX_EVENT_BYTES: usize = 2 * fid_kunc::statement::MAX_INPUT_BYTES;
const MAX_EVENT_DEPTH: usize = 8;

/// Takes the event of a call.
pub trait CommitJournal {
    /// Commits one event on the branch it names.
    fn commit(&mut self, event: &CommitEvent) -> Result<(), String>;
}

/// A committed statement.
#[derive(Debug, Clone, PartialEq)]
pub struct CommitEvent {
    /// The result, by its project-wide ID.
    pub result: String,
    /// The measurement it is of: a file imported twice gives two results with one ID.
    pub measurement: String,
    /// Digest of what was stored of it.
    pub result_digest: Digest,
    /// Its characteristic.
    pub characteristic: String,
    /// The results of the same measurement whose values the model took as well, with their digests.
    pub others: BTreeMap<String, Digest>,
    /// The value of every input of the model, in its order.
    pub estimates: Vec<f64>,
    /// The value of the model.
    pub y: f64,
    /// The seed.
    pub seed: u32,
    /// How the method was chosen.
    pub kind: Kind,
    /// Digest of the statement without a principal.
    pub calculated: Digest,
    /// The statement.
    pub statement: UncertaintyStatement,
    /// The author principal kind.
    pub author_kind: AuthorKind,
    /// The bus-derived principal identity.
    pub by: String,
    /// The branch.
    pub branch: String,
}

fn text(s: &str) -> CValue {
    CValue::Str(s.to_owned())
}

const BROKEN: PropagateError = PropagateError::BadEvent("missing or mistyped key");

impl CommitEvent {
    /// The JSON value.
    pub fn to_value(&self) -> Result<CValue, PropagateError> {
        let others = self.others.iter().map(|(id, d)| (id.clone(), text(d.as_str())));
        let pairs = [
            ("author_kind", text(self.author_kind.as_str())),
            ("branch", text(&self.branch)),
            ("by", text(&self.by)),
            ("calculated", text(self.calculated.as_str())),
            ("characteristic", text(&self.characteristic)),
            ("command", text(PROPAGATE_COMMIT)),
            ("estimates", CValue::Arr(self.estimates.iter().map(|x| text(&bits(*x))).collect())),
            ("kind", text(self.kind.as_str())),
            ("measurement", text(&self.measurement)),
            ("others", CValue::Obj(others.collect())),
            ("result", text(&self.result)),
            ("result_digest", text(self.result_digest.as_str())),
            ("seed", text(&self.seed.to_string())),
            ("statement", document(&self.statement)?),
            ("y", text(&bits(self.y))),
        ];
        Ok(CValue::Obj(pairs.map(|(k, v)| (k.to_owned(), v)).into()))
    }

    /// Canonical JSON bytes, no trailing newline.
    pub fn to_canonical_bytes(&self) -> Result<Vec<u8>, PropagateError> {
        to_canonical_bytes(&self.to_value()?).map_err(|_| PropagateError::Internal("no canonical form"))
    }

    /// Reads recorded bytes; they must be the canonical form of a valid event.
    pub fn from_canonical_bytes(bytes: &[u8]) -> Result<CommitEvent, PropagateError> {
        let bad = PropagateError::BadEvent;
        let Ok(CValue::Obj(o)) = parse_with_limits(bytes, MAX_EVENT_BYTES, MAX_EVENT_DEPTH) else {
            return Err(bad("not an object"));
        };
        let s = |k: &str| match o.get(k) {
            Some(CValue::Str(s)) => Ok(s.clone()),
            _ => Err(BROKEN),
        };
        let digest = |s: &str| Digest::parse(s).map_err(|_| bad("bad digest"));
        if s("command")? != PROPAGATE_COMMIT {
            return Err(bad("unknown command"));
        }
        let Some(CValue::Obj(rows)) = o.get("others") else { return Err(BROKEN) };
        let mut others = BTreeMap::new();
        for (id, value) in rows {
            let CValue::Str(value) = value else { return Err(BROKEN) };
            others.insert(id.clone(), digest(value)?);
        }
        let number = |s: &str| u64::from_str_radix(s, 16).map(f64::from_bits).map_err(|_| bad("bad number"));
        let Some(CValue::Arr(rows)) = o.get("estimates") else { return Err(BROKEN) };
        let estimates = rows.iter().map(|x| if let CValue::Str(x) = x { number(x) } else { Err(BROKEN) });
        let estimates = estimates.collect::<Result<_, _>>()?;
        let stored = to_canonical_bytes(o.get("statement").ok_or(BROKEN)?).map_err(|_| BROKEN)?;
        // An unknown mark is told in the words of the statement.
        let statement = UncertaintyStatement::parse_canonical(&stored)
            .map_err(|e| PropagateError::Statement(fid_kunc::uec::AssignError::Statement(e)))?;
        let event = CommitEvent {
            result: s("result")?,
            measurement: s("measurement")?,
            result_digest: digest(&s("result_digest")?)?,
            characteristic: s("characteristic")?,
            others,
            estimates,
            y: number(&s("y")?)?,
            seed: s("seed")?.parse().map_err(|_| bad("bad seed"))?,
            kind: Kind::parse(&s("kind")?).ok_or(bad("bad kind"))?,
            calculated: digest(&s("calculated")?)?,
            statement,
            author_kind: AuthorKind::parse(&s("author_kind")?).ok_or(bad("bad author_kind"))?,
            by: s("by")?,
            branch: s("branch")?,
        };
        let made = &event.statement;
        // Records of characterized sources do not exist yet, so nothing above UEC-1 can have been attached.
        if made.class() != EvidenceClass::Uec1 || made.is_claimed() || made.binding().is_none() {
            return Err(bad("the statement was not evaluated here"));
        }
        if with(
            made,
            Provenance {
                principal: None,
                principal_kind: None,
                proposal: false,
                adopted_by: None,
                supersedes: None,
                ..made.provenance().clone()
            },
        )?
        .digest()
            != event.calculated
        {
            return Err(bad("the statement is not the one that was calculated"));
        }
        let author = (event.author_kind, made.provenance().adopted_by.is_some());
        if *made.provenance() != signed(made.provenance(), &event.by, author, made.provenance().supersedes) {
            return Err(bad("the statement names another principal"));
        }
        let from = Evaluation {
            result: &event.result,
            measurement: &event.measurement,
            result_digest: &event.result_digest,
            others: &event.others,
            estimates: &event.estimates,
            y: event.y,
            seed: event.seed,
            kind: event.kind,
        };
        if made.evaluation() != Some(&from.digest()?) {
            return Err(bad("the statement was calculated from something else"));
        }
        if event.to_canonical_bytes()? != bytes {
            return Err(bad("not the canonical form of an event"));
        }
        Ok(event)
    }
}

/// `statement` with another provenance.
fn with(statement: &UncertaintyStatement, provenance: Provenance) -> Result<UncertaintyStatement, PropagateError> {
    let mut parts = statement.to_parts();
    parts.provenance = provenance;
    UncertaintyStatement::new(parts).map_err(|e| PropagateError::Statement(fid_kunc::uec::AssignError::Statement(e)))
}

/// `rules` of a statement, attached by `by`, who is of this kind and answers for it or not.
fn signed(rules: &Provenance, by: &str, (kind, adopt): (AuthorKind, bool), supersedes: Option<Digest>) -> Provenance {
    Provenance {
        rule_sets: rules.rule_sets.clone(),
        principal: Some(token("", by)),
        principal_kind: Some(match kind {
            AuthorKind::Human => PrincipalKind::Human,
            AuthorKind::Agent => PrincipalKind::Agent,
            AuthorKind::Script => PrincipalKind::Script,
        }),
        proposal: kind != AuthorKind::Human,
        adopted_by: (adopt && kind != AuthorKind::Human).then(|| token("", by)),
        supersedes,
    }
}

/// The statements that are attached to the results of one branch, rebuilt from its committed events.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Attached {
    /// By result and measurement, the oldest first.
    events: BTreeMap<(String, String), Vec<CommitEvent>>,
    /// Why the last event for a result and measurement cannot be read.
    unreadable: BTreeMap<(String, String), String>,
    /// Every statement there was: a decision or a report names one by its digest.
    all: BTreeMap<Digest, UncertaintyStatement>,
}

impl Attached {
    /// Takes over a committed event.
    pub fn restore(&mut self, event: CommitEvent) {
        self.all.insert(event.statement.digest(), event.statement.clone());
        let key = (event.result.clone(), event.measurement.clone());
        self.unreadable.remove(&key);
        self.events.entry(key).or_default().push(event);
    }

    /// Notes an event that this version cannot read, such as one with a mark of a later version. Only its result has
    /// no uncertainty that can be told then.
    pub fn restore_unreadable(&mut self, result: &str, measurement: &str, why: String) {
        self.unreadable.insert((result.to_owned(), measurement.to_owned()), why);
    }

    /// The statement attached to `result` of `measurement`: the last one that somebody answers for, else the last
    /// proposal, or why it cannot be read. `is_stored` says whether a result of that measurement is
    /// stored with this digest; if one of those that were used is not, the statement is of something else.
    pub fn of(
        &self,
        result: &str,
        measurement: &str,
        is_stored: &dyn Fn(&str, &Digest) -> bool,
    ) -> Result<Option<&UncertaintyStatement>, &str> {
        let key = (result.to_owned(), measurement.to_owned());
        if let Some(why) = self.unreadable.get(&key) {
            return Err(why);
        }
        let holds =
            |e: &&CommitEvent| is_stored(result, &e.result_digest) && e.others.iter().all(|(id, d)| is_stored(id, d));
        let all = || self.events.get(&key).into_iter().flatten().rev().filter(holds).map(|e| &e.statement);
        Ok(all().find(|s| !is_open(s)).or_else(|| all().next()))
    }

    /// The statement with this digest, also one that another one replaced.
    pub fn by_digest(&self, digest: &Digest) -> Option<&UncertaintyStatement> {
        self.all.get(digest)
    }
}

/// Parameters of `unc.propagate_commit@1`.
#[derive(FidSchema, Debug, Clone, PartialEq, Eq)]
pub struct CommitParams {
    #[fid(description = "The ID of the result, as the command that calculated the statement was given it.", min_length = 1, max_length = MAX_ID_BYTES)]
    pub result: String,
    #[fid(description = "The seed that command was given.")]
    pub seed: u32,
    #[fid(
        description = "auto for a statement of unc.propagate_auto, compared for one of unc.compare_methods. By default auto.",
        min_length = 1,
        max_length = 16
    )]
    pub kind: Option<String>,
    #[fid(description = "The statement_digest that command gave.", pattern = Digest::PATTERN)]
    pub statement: String,
    #[fid(
        description = "For an agent or a script: true answers for it at once, so that results under it can be released. Without it, it is a proposal. Anybody may answer, and the record names who did. A person always does."
    )]
    pub adopt: Option<bool>,
}

/// Result of `unc.propagate_commit@1`.
#[derive(FidSchema, Debug, Clone, PartialEq, Eq)]
pub struct CommitResult {
    #[fid(description = "The result.")]
    pub result: String,
    #[fid(
        description = "What every surface has to show in the same place as the numbers. Missing if there is nothing to say."
    )]
    pub notice: Option<String>,
    #[fid(description = "Its characteristic.")]
    pub characteristic: String,
    #[fid(description = "The unit code of the numbers.")]
    pub unit: Option<String>,
    #[fid(
        description = "The statement that is attached now. Its digest is another one, because it names who attached it."
    )]
    pub attached: InForceRow,
    #[fid(description = "True when an agent or a script attached it.")]
    pub proposal: bool,
    #[fid(
        description = "Who answered for the proposal at once (adopt). While it is missing for a proposal, no release can rest on it: attach the same with adopt."
    )]
    pub adopted_by: Option<String>,
    #[fid(description = "Everything else that keeps a release from resting on this uncertainty.")]
    pub held_back_by: Vec<String>,
    #[fid(
        description = "False when another uncertainty goes before it: one that somebody answers for before a proposal, and a declared one before that of a version that is not released."
    )]
    pub in_force: bool,
    #[fid(description = "That other uncertainty.")]
    pub goes_before: Option<InForceRow>,
    #[fid(description = "SHA-256 of the statement that it replaces.", pattern = Digest::PATTERN)]
    pub supersedes: Option<String>,
}

impl CommitResult {
    /// The JSON value.
    pub fn to_value(&self) -> CValue {
        let mut out = object(
            &[("result", &self.result), ("characteristic", &self.characteristic)],
            &[
                ("adopted_by", &self.adopted_by),
                ("notice", &self.notice),
                ("unit", &self.unit),
                ("supersedes", &self.supersedes),
            ],
        );
        out.insert("attached".to_owned(), self.attached.to_value());
        out.insert("proposal".to_owned(), CValue::Bool(self.proposal));
        out.insert("held_back_by".to_owned(), texts(&self.held_back_by));
        out.insert("in_force".to_owned(), CValue::Bool(self.in_force));
        out.extend(self.goes_before.as_ref().map(|d| ("goes_before".to_owned(), d.to_value())));
        CValue::Obj(out)
    }
}

/// The event for `made`, attached by `by`.
fn event(
    made: &Selection,
    seed: u32,
    kind: Kind,
    by: &str,
    (author_kind, adopt): (AuthorKind, bool),
    branch: &str,
) -> Result<CommitEvent, PropagateError> {
    let answers = adopt || author_kind == AuthorKind::Human;
    // A proposal takes the place of nothing that somebody answers for. What was not evaluated is no uncertainty.
    let before = made.prepared.attached.as_ref();
    let before = before.filter(|s| s.class() != EvidenceClass::Uec0 && (answers || is_open(s)));
    let before = before.map(UncertaintyStatement::digest);
    let inputs = &made.prepared.inputs;
    Ok(CommitEvent {
        result: inputs.result.clone(),
        measurement: made.prepared.measurement.clone(),
        result_digest: made.prepared.result_digest,
        characteristic: inputs.characteristic.clone(),
        others: made.prepared.others(),
        estimates: made.prepared.estimates.values().to_vec(),
        y: made.y,
        seed,
        kind,
        calculated: made.statement.digest(),
        statement: with(&made.statement, signed(made.statement.provenance(), by, (author_kind, adopt), before))?,
        author_kind,
        by: by.to_owned(),
        branch: branch.to_owned(),
    })
}

#[fid_command(
    id = "unc.propagate_commit",
    major = 1,
    title = "Attach uncertainty",
    description = "Attaches the statement that unc.propagate_auto or unc.compare_methods calculated to its result, so that explanations and decisions use it. Give the same result and seed and the digest of the statement: it is calculated again, and refused as stale_statement if anything has changed. What an agent or a script attaches is a proposal, unless it is attached with adopt. An earlier statement is superseded, not removed.",
    side_effect = W2,
    mcp_projection = Exposed,
    determinism = D2,
    idempotency = None,
    fs_effect = None,
    undo = HeadMove,
    preconditions = [],
    effects = [PROPAGATE_COMMIT],
    algorithms = ["unc.prop.lpu@1.0.0", "unc.prop.assess_nonlinearity@1.0.0", "unc.prop.mcm_block@1.0.0", "unc.prop.mcm_adapt@1.0.0", "unc.prop.mcm_interval@1.0.0", "unc.prop.validate_lpu@1.0.0", "unc.prop.rank@1.0.0", "unc.uec.assign@1.0.0"],
    exposure = [Cli, Gui, Mcp],
    lifecycle(state = "active", since = "2026-12-22"),
    web = Available,
)]
pub fn propagate_commit(ctx: &mut PropagateCtx<'_>, params: CommitParams) -> Result<CommitResult, PropagateError> {
    fid_bus::policy::class::authorise_class(ctx.principal, &__fid_command_propagate_commit().def)
        .map_err(|e| PropagateError::PolicyRefused { reason: e.reason() })?;
    let refused = |reason| PropagateError::PolicyRefused { reason };
    let author_kind = AuthorKind::of(ctx.principal.kind()).ok_or(refused("author_kind"))?;
    branch_allowed(author_kind, ctx.branch).map_err(|e| match e {
        StoreError::PolicyRefused { reason } => refused(reason),
        _ => PropagateError::Internal("branch rule"),
    })?;
    let Some(kind) = Kind::parse(params.kind.as_deref().unwrap_or(Kind::Auto.as_str())) else {
        return bad("kind is auto or compared");
    };
    let made = select(ctx, &params.result, params.seed, kind)?;
    let now = made.statement.digest();
    if now.as_str() != params.statement {
        return Err(PropagateError::StaleStatement { now });
    }
    let adopt = params.adopt.unwrap_or(false);
    if let Some(attached) = &made.prepared.attached {
        let taken_over = is_open(attached) && (adopt || author_kind == AuthorKind::Human);
        // Only an evaluated one of this program can be the same.
        let same = attached.class() == EvidenceClass::Uec1
            && with(attached, made.statement.provenance().clone())?.digest() == now;
        if same && !taken_over {
            return Err(PropagateError::AlreadyAttached);
        }
    }
    let event = event(&made, params.seed, kind, ctx.principal.id().as_str(), (author_kind, adopt), ctx.branch)?;
    let bytes = event.to_canonical_bytes()?;
    // What could not be read back would take the uncertainty of this result away.
    CommitEvent::from_canonical_bytes(&bytes)?;
    ctx.go_on()?;
    ctx.journal.commit(&event).map_err(PropagateError::Journal)?;
    let statement = &event.statement;
    let open = is_open(statement);
    let kept = made.prepared.attached.as_ref();
    let kept = kept.filter(|s| open && s.class() != EvidenceClass::Uec0 && !s.is_claimed() && !is_open(s));
    let declared = ctx.declarations.get(&event.characteristic).map(|d| &d.statement);
    let marked = statement.marks().contains(&Mark::KernelUnreleased);
    let declared = declared.filter(|d| (marked || open) && !is_open(d));
    let before = kept.or(declared);
    let attached = InForceRow::of(statement);
    Ok(CommitResult {
        result: event.result.clone(),
        notice: attached.notice.clone(),
        characteristic: event.characteristic.clone(),
        unit: statement.unit().map(str::to_owned),
        attached,
        proposal: statement.provenance().proposal,
        adopted_by: statement.provenance().adopted_by.clone(),
        held_back_by: made.held_back_by(),
        in_force: before.is_none(),
        goes_before: before.map(InForceRow::of),
        supersedes: statement.provenance().supersedes.map(|d| d.as_str().to_owned()),
    })
}

fid_commands![propagate_commit];

pub(super) fn command_defs() -> Vec<CommandDef> {
    declarations().into_iter().map(|d| d.def).collect()
}

/// The parameters of a call.
pub(super) fn params(o: &BTreeMap<String, CValue>) -> Result<CommitParams, PropagateError> {
    only(o, &["adopt", "kind", "result", "seed", "statement"])?;
    let Some(statement) = super::text_of(o, "statement")? else { return bad("the digest of the statement is needed") };
    if Digest::parse(&statement).is_err() {
        return bad("statement is a digest, sha256: and 64 digits");
    }
    let adopt = match o.get("adopt") {
        None => None,
        Some(CValue::Bool(b)) => Some(*b),
        Some(_) => return bad("adopt is true or false"),
    };
    let kind = super::text_of(o, "kind")?;
    Ok(CommitParams { result: super::result_of(o)?, seed: seed_of(o)?, kind, statement, adopt })
}

/// Exact replay of a recorded event with the state before it in `ctx`: the statement is calculated again, and the
/// event has to come out byte for byte.
pub fn replay(ctx: &PropagateCtx<'_>, bytes: &[u8]) -> ReplayOutcome {
    let Ok(recorded) = CommitEvent::from_canonical_bytes(bytes) else { return ReplayOutcome::NotReplayable };
    let Ok(made) = select(ctx, &recorded.result, recorded.seed, recorded.kind) else {
        return ReplayOutcome::NotReplayable;
    };
    let author = (recorded.author_kind, recorded.statement.provenance().adopted_by.is_some());
    let again = event(&made, recorded.seed, recorded.kind, &recorded.by, author, &recorded.branch);
    match again.and_then(|e| e.to_canonical_bytes()) {
        Ok(again) if again == bytes => ReplayOutcome::Identical,
        _ => ReplayOutcome::Divergent,
    }
}
