//! The rules chosen on a branch, and the events that choose them.

use crate::bind::MAX_REASON_CHARS;
use crate::command::{ADOPT_RULE, BIND_RULE, CHANGE_RULE, SET_DEFAULT_RULE};
use crate::resolve::RuleBook;
use crate::DecError;
use fid_canon::{parse_with_limits, to_canonical_bytes, CValue};
use fid_kdec::rule::RuleRef;
use fid_replay::ReplayOutcome;
use fid_store::settings::is_agent_branch;
use fid_types::Digest;
use fid_unc::model_store::{AuthorKind, RecordedEntry};
use fid_unc::results::plan_of;
use std::collections::{BTreeMap, BTreeSet};

/// Most characteristics one call binds.
pub const MAX_TARGETS: usize = 10_000;
/// Largest event, in bytes.
pub const MAX_EVENT_BYTES: usize = 12 * 1024 * 1024;
const MAX_EVENT_DEPTH: usize = 4;

/// What a rule is bound to.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum Target {
    /// Every characteristic of this plan ([`fid_unc::results::plan_of`]) without a binding of its own.
    Plan(String),
    /// One characteristic.
    Characteristic(String),
}

/// A binding in force.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Binding {
    /// Its ID.
    pub id: String,
    /// The rule.
    pub rule: RuleRef,
    /// What made it.
    pub author_kind: AuthorKind,
    /// Who made it: the bus-derived principal identity.
    pub by: String,
    /// Who adopted it.
    pub adopted_by: Option<String>,
}

impl Binding {
    /// Whether an agent or a script made it and nobody adopted it.
    pub fn is_proposal(&self) -> bool {
        self.author_kind != AuthorKind::Human && self.adopted_by.is_none()
    }
}

/// The mark `rule_changed_after_measurement` of a result (REQ-UNC.DEC.BIND-003). The time of the
/// change is that of its journal entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChangeMark {
    /// The characteristic.
    pub characteristic: String,
    /// The result.
    pub result: String,
    /// The rule before, if there was one.
    pub old_rule: Option<RuleRef>,
    /// The rule since.
    pub new_rule: RuleRef,
    /// Why. Untrusted text.
    pub reason: String,
    /// Who changed it.
    pub by: String,
    /// What the measurements under the ID were known as then. Empty in events from before this was recorded.
    pub digests: BTreeSet<Digest>,
}

/// One result a change concerns.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Marked {
    /// Its characteristic.
    pub characteristic: String,
    /// Its ID.
    pub result: String,
    /// The rule before.
    pub old_rule: Option<RuleRef>,
    /// What the measurements under the ID are known as. The same ID can come back with another value, which was not there at the change.
    pub digests: BTreeSet<Digest>,
}

/// A committed event.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DecEvent {
    /// `decide.bind_rule@1` or, with a reason, `decide.change_rule@1`.
    Bind {
        /// The new bindings: target and ID.
        bindings: Vec<(Target, String)>,
        /// The rule.
        rule: RuleRef,
        /// The reason and the marks of a change.
        change: Option<(String, Vec<Marked>)>,
        /// The author principal kind.
        author_kind: AuthorKind,
        /// The bus-derived principal identity.
        by: String,
        /// The branch.
        branch: String,
    },
    /// `decide.adopt_rule@1`.
    Adopt { binding: String, author_kind: AuthorKind, by: String, branch: String },
    /// `decide.set_default_rule@1`.
    Default {
        /// The default before.
        previous: Option<RuleRef>,
        /// The default since.
        rule: RuleRef,
        /// The reason, and the marks of the results it decides otherwise.
        change: Option<(String, Vec<Marked>)>,
        /// The author principal kind.
        author_kind: AuthorKind,
        /// The bus-derived principal identity.
        by: String,
        /// The branch.
        branch: String,
    },
}

fn text(s: &str) -> CValue {
    CValue::Str(s.to_owned())
}

fn obj<const N: usize>(pairs: [(&str, CValue); N]) -> CValue {
    CValue::Obj(pairs.into_iter().map(|(k, v)| (k.to_owned(), v)).collect())
}

fn rule_or_null(rule: &Option<RuleRef>) -> CValue {
    rule.as_ref().map_or(CValue::Null, |r| text(&r.to_string()))
}

type Fields = BTreeMap<String, CValue>;

fn fields(v: &CValue) -> Result<&Fields, DecError> {
    match v {
        CValue::Obj(o) => Ok(o),
        _ => Err(DecError::BadEvent("not an object")),
    }
}

fn string(o: &Fields, k: &str) -> Result<String, DecError> {
    match o.get(k) {
        Some(CValue::Str(s)) => Ok(s.clone()),
        _ => Err(DecError::BadEvent("missing or mistyped key")),
    }
}

fn rule_of(o: &Fields, k: &str) -> Result<RuleRef, DecError> {
    RuleRef::parse(&string(o, k)?).map_err(|_| DecError::BadEvent("bad rule"))
}

fn optional_rule(o: &Fields, k: &str) -> Result<Option<RuleRef>, DecError> {
    if o.get(k) == Some(&CValue::Null) {
        Ok(None)
    } else {
        rule_of(o, k).map(Some)
    }
}

fn list<'a>(o: &'a Fields, k: &str) -> Result<&'a [CValue], DecError> {
    match o.get(k) {
        Some(CValue::Arr(a)) => Ok(a),
        _ => Err(DecError::BadEvent("missing or mistyped key")),
    }
}

fn marks_value(marks: &[Marked]) -> CValue {
    let row = |m: &Marked| {
        let mut row = BTreeMap::from([
            ("characteristic".to_owned(), text(&m.characteristic)),
            ("old_rule".to_owned(), rule_or_null(&m.old_rule)),
            ("result".to_owned(), text(&m.result)),
        ]);
        if !m.digests.is_empty() {
            let digests = m.digests.iter().map(|d| text(d.as_str()));
            row.insert("digests".to_owned(), CValue::Arr(digests.collect()));
        }
        CValue::Obj(row)
    };
    CValue::Arr(marks.iter().map(row).collect())
}

/// The reason and the marks of an event that has them.
fn change_of(o: &Fields) -> Result<(String, Vec<Marked>), DecError> {
    let mut marks = Vec::new();
    for row in list(o, "marks")? {
        let row = fields(row)?;
        let mut digests = BTreeSet::new();
        for d in if row.contains_key("digests") { list(row, "digests")? } else { &[] } {
            let CValue::Str(d) = d else { return Err(DecError::BadEvent("bad digest")) };
            digests.insert(Digest::parse(d).map_err(|_| DecError::BadEvent("bad digest"))?);
        }
        marks.push(Marked {
            characteristic: string(row, "characteristic")?,
            result: string(row, "result")?,
            old_rule: optional_rule(row, "old_rule")?,
            digests,
        });
    }
    Ok((string(o, "reason")?, marks))
}

/// Before D-072 only a person could adopt a rule or set the default, and the event did not say who it was. It does for
/// an agent or a script.
fn name_author(o: &mut Fields, kind: AuthorKind) {
    if kind != AuthorKind::Human {
        o.insert("author_kind".to_owned(), text(kind.as_str()));
    }
}

/// The reverse of [`name_author`].
fn author_of(o: &Fields) -> Result<AuthorKind, DecError> {
    if !o.contains_key("author_kind") {
        return Ok(AuthorKind::Human);
    }
    let kind = AuthorKind::parse(&string(o, "author_kind")?).filter(|k| *k != AuthorKind::Human);
    kind.ok_or(DecError::BadEvent("bad author_kind"))
}

impl DecEvent {
    /// The command ID with major, which is the event type.
    pub fn command(&self) -> &'static str {
        match self {
            DecEvent::Bind { change: None, .. } => BIND_RULE,
            DecEvent::Bind { change: Some(_), .. } => CHANGE_RULE,
            DecEvent::Adopt { .. } => ADOPT_RULE,
            DecEvent::Default { .. } => SET_DEFAULT_RULE,
        }
    }

    /// The JSON value.
    pub fn to_value(&self) -> CValue {
        let command = ("command", text(self.command()));
        match self {
            DecEvent::Bind { bindings, rule, change, author_kind, by, branch } => {
                let rows = bindings.iter().map(|(target, id)| {
                    let mut o = Fields::from([("binding".to_owned(), text(id))]);
                    match target {
                        Target::Characteristic(c) => o.insert("characteristic".to_owned(), text(c)),
                        Target::Plan(p) => o.insert("plan".to_owned(), text(p)),
                    };
                    CValue::Obj(o)
                });
                let bindings = CValue::Arr(rows.collect());
                let kind = ("author_kind", text(author_kind.as_str()));
                let who = [("by", text(by)), ("branch", text(branch))];
                let [by, branch] = who;
                let rule = ("rule", text(&rule.to_string()));
                match change {
                    None => obj([kind, ("bindings", bindings), branch, by, command, rule]),
                    Some((reason, marks)) => {
                        let marks = ("marks", marks_value(marks));
                        obj([kind, ("bindings", bindings), branch, by, command, marks, ("reason", text(reason)), rule])
                    }
                }
            }
            DecEvent::Adopt { binding, author_kind, by, branch } => {
                let mut o = Fields::from([
                    ("binding".to_owned(), text(binding)),
                    ("branch".to_owned(), text(branch)),
                    ("by".to_owned(), text(by)),
                    (command.0.to_owned(), command.1),
                ]);
                name_author(&mut o, *author_kind);
                CValue::Obj(o)
            }
            DecEvent::Default { previous, rule, change, author_kind, by, branch } => {
                let (name, id) = command;
                let mut o = Fields::from([
                    ("branch".to_owned(), text(branch)),
                    ("by".to_owned(), text(by)),
                    (name.to_owned(), id),
                    ("previous".to_owned(), rule_or_null(previous)),
                    ("rule".to_owned(), text(&rule.to_string())),
                ]);
                name_author(&mut o, *author_kind);
                if let Some((reason, marks)) = change {
                    o.insert("marks".to_owned(), marks_value(marks));
                    o.insert("reason".to_owned(), text(reason));
                }
                CValue::Obj(o)
            }
        }
    }

    /// Canonical JSON bytes, no trailing newline.
    pub fn to_canonical_bytes(&self) -> Result<Vec<u8>, DecError> {
        to_canonical_bytes(&self.to_value()).map_err(|_| DecError::Internal("no canonical form"))
    }

    /// Reads recorded bytes; they must be the canonical form of a valid event.
    pub fn from_canonical_bytes(bytes: &[u8]) -> Result<DecEvent, DecError> {
        let v =
            parse_with_limits(bytes, MAX_EVENT_BYTES, MAX_EVENT_DEPTH).map_err(|_| DecError::BadEvent("not JSON"))?;
        let o = fields(&v)?;
        let command = string(o, "command")?;
        let (by, branch) = (string(o, "by")?, string(o, "branch")?);
        let event = match command.as_str() {
            BIND_RULE | CHANGE_RULE => {
                let mut bindings = Vec::new();
                for row in list(o, "bindings")? {
                    let row = fields(row)?;
                    let target = match row.get("characteristic") {
                        None => Target::Plan(string(row, "plan")?),
                        Some(_) => Target::Characteristic(string(row, "characteristic")?),
                    };
                    bindings.push((target, string(row, "binding")?));
                }
                let change = if command == CHANGE_RULE { Some(change_of(o)?) } else { None };
                DecEvent::Bind {
                    bindings,
                    rule: rule_of(o, "rule")?,
                    change,
                    author_kind: AuthorKind::parse(&string(o, "author_kind")?)
                        .ok_or(DecError::BadEvent("bad author_kind"))?,
                    by,
                    branch,
                }
            }
            ADOPT_RULE => DecEvent::Adopt { binding: string(o, "binding")?, author_kind: author_of(o)?, by, branch },
            SET_DEFAULT_RULE => DecEvent::Default {
                previous: optional_rule(o, "previous")?,
                rule: rule_of(o, "rule")?,
                change: if o.contains_key("marks") { Some(change_of(o)?) } else { None },
                author_kind: author_of(o)?,
                by,
                branch,
            },
            _ => return Err(DecError::BadEvent("unknown command")),
        };
        if event.to_canonical_bytes()? != bytes {
            return Err(DecError::BadEvent("not the canonical form of an event"));
        }
        Ok(event)
    }
}

/// A change of the rule of a characteristic that had results.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Change {
    /// The rule before.
    pub old_rule: Option<RuleRef>,
    /// The rule since.
    pub new_rule: RuleRef,
    /// Why. Untrusted text.
    pub reason: String,
    /// How many results it had that the old rule decided.
    pub results: usize,
}

/// The rules chosen on one branch, rebuilt from its committed events.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Rules {
    bindings: BTreeMap<Target, Binding>,
    tenant: Option<RuleRef>,
    /// Who chose the default of the tenant.
    tenant_author: Option<(AuthorKind, String)>,
    marks: BTreeMap<String, Vec<ChangeMark>>,
    changes: BTreeMap<String, Vec<Change>>,
}

impl Rules {
    /// The binding of a characteristic.
    pub fn of_characteristic(&self, id: &str) -> Option<&Binding> {
        self.bindings.get(&Target::Characteristic(id.to_owned()))
    }

    /// The default of the plan of `characteristic`.
    pub fn plan_default(&self, characteristic: &str) -> Option<&Binding> {
        self.bindings.get(&Target::Plan(plan_of(characteristic).to_owned()))
    }

    /// The binding of a target.
    pub fn of(&self, target: &Target) -> Option<&Binding> {
        self.bindings.get(target)
    }

    /// The default of the tenant.
    pub fn tenant_default(&self) -> Option<&RuleRef> {
        self.tenant.as_ref()
    }

    /// Who chose the default of the tenant, by kind and name.
    pub fn tenant_author(&self) -> Option<&(AuthorKind, String)> {
        self.tenant_author.as_ref()
    }

    /// The marks of a result with this ID that is known by one of `digests`, oldest first.
    pub fn marks<'a>(&'a self, result: &str, digests: &'a [Digest]) -> impl Iterator<Item = &'a ChangeMark> + 'a {
        let all = self.marks.get(result).into_iter().flatten();
        all.filter(move |m| m.digests.is_empty() || digests.iter().any(|d| m.digests.contains(d)))
    }

    /// The changes of the rule of a characteristic that had results then, oldest first. They stand whatever is stored
    /// or imported later.
    pub fn changes(&self, characteristic: &str) -> &[Change] {
        self.changes.get(characteristic).map_or(&[], Vec::as_slice)
    }

    /// The binding in force with this ID.
    pub fn binding(&self, id: &str) -> Option<&Binding> {
        self.bindings.values().find(|b| b.id == id)
    }

    /// What the rules say themselves about a change: that it has a reason, and the old rule of each
    /// mark where a binding or a default gave it. Which results there were, the rules do not know.
    fn check_change(&self, (reason, marks): &(String, Vec<Marked>), rule: &RuleRef) -> Result<(), DecError> {
        if reason.trim().is_empty() || reason.chars().count() > MAX_REASON_CHARS {
            return Err(DecError::BadEvent("a change without a usable reason"));
        }
        for Marked { characteristic, result, old_rule: old, .. } in marks {
            if plan_of(characteristic) != plan_of(result) {
                return Err(DecError::BadEvent("a mark is on a result of another plan"));
            }
            let general = self.plan_default(characteristic).map(|b| &b.rule).or(self.tenant.as_ref());
            let chosen = self.of_characteristic(characteristic).map(|b| &b.rule).or(general);
            if chosen.is_some_and(|c| old.as_ref() != Some(c)) || old.as_ref() == Some(rule) {
                return Err(DecError::BadEvent("the old rule of a mark is not the one that was in force"));
            }
        }
        Ok(())
    }

    fn mark(&mut self, change: &Option<(String, Vec<Marked>)>, rule: &RuleRef, by: &str) {
        let Some((reason, marks)) = change else { return };
        let mut counted: BTreeMap<(&String, Option<String>), Change> = BTreeMap::new();
        for m in marks {
            let key = (&m.characteristic, m.old_rule.as_ref().map(RuleRef::to_string));
            let row = counted.entry(key).or_insert_with(|| Change {
                old_rule: m.old_rule.clone(),
                new_rule: rule.clone(),
                reason: reason.clone(),
                results: 0,
            });
            row.results += 1;
        }
        for ((characteristic, _), row) in counted {
            self.changes.entry(characteristic.clone()).or_default().push(row);
        }
        for Marked { characteristic, result, old_rule, digests } in marks {
            self.marks.entry(result.clone()).or_default().push(ChangeMark {
                characteristic: characteristic.clone(),
                result: result.clone(),
                old_rule: old_rule.clone(),
                new_rule: rule.clone(),
                reason: reason.clone(),
                by: by.to_owned(),
                digests: digests.clone(),
            });
        }
    }

    /// Takes over a committed event, whole or not at all.
    pub fn restore(&mut self, event: &DecEvent) -> Result<(), DecError> {
        match event {
            DecEvent::Bind { bindings, rule, change, author_kind, by, .. } => {
                let targets: BTreeSet<&Target> = bindings.iter().map(|(t, _)| t).collect();
                let ids: BTreeSet<&String> = bindings.iter().map(|(_, id)| id).collect();
                if bindings.is_empty() || targets.len() != bindings.len() || ids.len() != bindings.len() {
                    return Err(DecError::BadEvent("targets and binding IDs must be distinct"));
                }
                if self.bindings.values().any(|b| ids.contains(&b.id)) {
                    return Err(DecError::BadEvent("a binding ID is used again"));
                }
                if let Some(change) = change {
                    self.check_change(change, rule)?;
                    let named = |c: &String| targets.contains(&Target::Characteristic(c.clone()));
                    let plan = |c: &String| {
                        targets.contains(&Target::Plan(plan_of(c).to_owned())) && self.of_characteristic(c).is_none()
                    };
                    if change.1.iter().any(|m| !named(&m.characteristic) && !plan(&m.characteristic)) {
                        return Err(DecError::BadEvent("a mark is on a characteristic the change does not reach"));
                    }
                }
                for (target, id) in bindings {
                    let binding = Binding {
                        id: id.clone(),
                        rule: rule.clone(),
                        author_kind: *author_kind,
                        by: by.clone(),
                        adopted_by: None,
                    };
                    self.bindings.insert(target.clone(), binding);
                }
                self.mark(change, rule, by);
            }
            DecEvent::Adopt { binding, by, .. } => {
                let found = self.bindings.values_mut().find(|b| b.id == *binding);
                let found = found.ok_or(DecError::BindingNotFound)?;
                if !found.is_proposal() {
                    return Err(DecError::NotAProposal);
                }
                found.adopted_by = Some(by.clone());
            }
            DecEvent::Default { previous, rule, change, author_kind, by, .. } => {
                if *previous != self.tenant {
                    return Err(DecError::BadEvent("the previous default is not the one in force"));
                }
                let bound = |c: &str| self.of_characteristic(c).is_some() || self.plan_default(c).is_some();
                if change.iter().flat_map(|(_, marks)| marks).any(|m| bound(&m.characteristic)) {
                    return Err(DecError::BadEvent("the default does not decide a marked result"));
                }
                if let Some(change) = change {
                    self.check_change(change, rule)?;
                }
                self.mark(change, rule, by);
                self.tenant = Some(rule.clone());
                self.tenant_author = Some((*author_kind, by.clone()));
            }
        }
        Ok(())
    }
}

/// Exact replay of recorded entries from `start`: each must hold the canonical form of an event that
/// names rules of `book`, fits the rules before it and was written by the kind of principal of its
/// entry, where that kind may write. Whether a change marked every result there was is not checked:
/// the entries do not say which results there were.
pub fn replay(start: &Rules, book: &RuleBook, entries: &[RecordedEntry]) -> (ReplayOutcome, Rules) {
    let mut state = start.clone();
    for entry in entries {
        let Ok(event) = DecEvent::from_canonical_bytes(&entry.event) else {
            return (ReplayOutcome::NotReplayable, state);
        };
        let (says, branch) = match &event {
            DecEvent::Bind { author_kind, branch, .. } => (*author_kind, branch),
            DecEvent::Adopt { author_kind, branch, .. } | DecEvent::Default { author_kind, branch, .. } => {
                (*author_kind, branch)
            }
        };
        let agent = says == AuthorKind::Agent;
        if AuthorKind::of(entry.principal_kind) != Some(says) || (!agent && is_agent_branch(branch)) {
            return (ReplayOutcome::Divergent, state);
        }
        let known = match &event {
            DecEvent::Bind { rule, .. } | DecEvent::Default { rule, .. } => book.named(&rule.to_string()).is_ok(),
            DecEvent::Adopt { .. } => true,
        };
        if !known || state.restore(&event).is_err() {
            return (ReplayOutcome::Divergent, state);
        }
    }
    (ReplayOutcome::Identical, state)
}
