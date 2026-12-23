//! One pass of `project.recompute_dependents@1` as [D-111] decides it: what the caller asked for, the
//! elements in order, and the list that a preview shows and a run commits.
//!
//! Nothing here computes a value or knows the project. A [`Worker`] of the host runs the recorded
//! command of an element on the values of its inputs as they are after the elements before it.
//!
//! [D-111]: ../../../../decisions/D-111-recompute-what-is-outdated.md

use std::collections::{BTreeMap, BTreeSet};

use fid_canon::{digest_bytes, to_canonical_bytes, CValue};
use fid_registry::{CommandDef, DefError};
use fid_types::Digest;
use fid_uuid::Uuid;

use super::{
    obj, order_induced_subgraph, strs, text, RecompError, DIGEST_PATTERN, RECOMPUTE_COMMAND_NAME, UUID_PATTERN,
};
use crate::edge::EntityId;
use crate::prop::{DepGraph, ElementState, ElementStates, RECOMPUTE_DEPENDENTS};

/// Most elements of one pass. The list of a pass is one answer, which has at most 1 MiB, and a row has up
/// to about 450 bytes.
pub const MAX_ELEMENTS: usize = 2000;
/// Longest reason of a failure that a list repeats, in characters.
const MAX_WHY_CHARS: usize = 100;

// ------------------------------------------------------------------ what is asked

/// The parameters of a call.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Asked {
    /// The named elements; `None` for everything that is outdated.
    pub elements: Option<BTreeSet<EntityId>>,
    /// The preview that the run was started from; `None` in a preview.
    pub preview: Option<Preview>,
}

/// What names a preview: the head it was made at and the digest of its list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Preview {
    pub head: Digest,
    pub list: Digest,
}

impl Asked {
    /// Reads `{elements?, head?, list?}`. A run has to name a preview; in a dry run both may be there.
    pub fn from_params(v: &CValue, dry_run: bool) -> Result<Asked, RecompError> {
        let CValue::Obj(o) = v else { return Err(RecompError::Validation("params must be an object")) };
        if o.keys().any(|k| !["elements", "head", "list"].contains(&k.as_str())) {
            return Err(RecompError::Validation("unknown parameter"));
        }
        let elements = match o.get("elements") {
            None => None,
            Some(CValue::Arr(ids)) if ids.is_empty() => {
                return Err(RecompError::Validation("elements must name an element; leave it out for all"));
            }
            Some(CValue::Arr(ids)) if ids.len() > MAX_ELEMENTS => {
                return Err(RecompError::InputLimit("elements"));
            }
            Some(CValue::Arr(ids)) => {
                let one = |v: &CValue| match v {
                    CValue::Str(s) => Uuid::parse(s).map_err(|_| RecompError::Validation("an element is not an ID")),
                    _ => Err(RecompError::Validation("an element is not an ID")),
                };
                Some(ids.iter().map(one).collect::<Result<BTreeSet<_>, _>>()?)
            }
            Some(_) => return Err(RecompError::Validation("elements must be a list")),
        };
        let digest = |k: &str| match o.get(k) {
            None => Ok(None),
            Some(CValue::Str(s)) => {
                Digest::parse(s).map(Some).map_err(|_| RecompError::Validation("head and list are digests"))
            }
            Some(_) => Err(RecompError::Validation("head and list are digests")),
        };
        let preview = match (digest("head")?, digest("list")?) {
            (Some(head), Some(list)) => Some(Preview { head, list }),
            (None, None) if dry_run => None,
            _ => {
                return Err(RecompError::Validation(
                    "a run names the head and the list of a preview; make one with a dry run first",
                ))
            }
        };
        Ok(Asked { elements, preview })
    }
}

fn is_work(state: Option<ElementState>) -> bool {
    matches!(state, Some(ElementState::Outdated | ElementState::Failed))
}

/// The elements to compute, inputs first and ties by ascending ID.
pub fn plan<G: DepGraph + ?Sized>(
    graph: &G,
    states: &ElementStates,
    asked: &Asked,
) -> Result<Vec<EntityId>, RecompError> {
    let scope: BTreeSet<EntityId> = match &asked.elements {
        None => graph.elements_ascending().into_iter().filter(|id| is_work(states.get(id))).collect(),
        Some(named) => {
            let mut missing = BTreeSet::new();
            for id in named {
                if !graph.contains(id) {
                    return Err(RecompError::UnknownElement(*id));
                }
                if !is_work(states.get(id)) {
                    return Err(RecompError::NotOutdated(*id));
                }
                let inputs = graph.inputs_of(id).into_iter().flatten();
                missing.extend(inputs.filter(|i| is_work(states.get(i)) && !named.contains(i)).copied());
            }
            if !missing.is_empty() {
                return Err(RecompError::MissingInputs(missing.into_iter().collect()));
            }
            named.clone()
        }
    };
    if scope.len() > MAX_ELEMENTS {
        return Err(RecompError::InputLimit("a pass has at most 2000 elements; name some of them, inputs first"));
    }
    Ok(order_induced_subgraph(graph, &scope)?.order)
}

// ------------------------------------------------------------------ the pass

/// What the host knows of an element before it is computed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Known {
    pub name: String,
    /// The recorded command, `name@major`; `None` if the value was given or imported.
    pub command: Option<String>,
    /// The value that is there now; `None` if there is none.
    pub old: Option<Digest>,
    /// Whether the kernel or the registry of its original entry is another one than now.
    pub other_program: bool,
}

/// Why an element has no new value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Stopped {
    /// The caller cancelled: the whole pass ends and nothing of it stays.
    Cancelled,
    /// This element failed. `code` is that of its command.
    Failed { code: String, why: String },
}

/// Computes the elements, one after the other, in the order that it is asked.
///
/// What it gives has to follow from the project alone, because the list of a run has to equal that of its
/// preview: no digest, code or text may hold an ID or a time that the inner command drew.
pub trait Worker {
    fn known(&mut self, element: &EntityId) -> Result<Known, RecompError>;
    /// Runs the recorded command of `element` and keeps its value for the elements after it. Gives the
    /// digest of the value.
    fn compute(&mut self, element: &EntityId) -> Result<Digest, Stopped>;
}

/// What became of an element.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    /// It has this value now; the old one if nothing changed.
    Done(Digest),
    Failed {
        code: String,
        why: String,
    },
    /// Its value was given or imported, so no command makes it again. It stays as it is.
    Given,
    /// Not run, because this input failed, was given and is outdated, or was not run.
    Blocked(EntityId),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    pub element: EntityId,
    pub known: Known,
    pub outcome: Outcome,
}

/// What a preview shows and a run commits, in the order of the run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct List(pub Vec<Row>);

/// Runs a pass over `order` ([`plan`]) for what was `asked`. A named element that no command made is a
/// refusal; in a pass over everything it is left as it is.
pub fn run<G: DepGraph + ?Sized>(
    graph: &G,
    order: &[EntityId],
    asked: &Asked,
    worker: &mut dyn Worker,
    cancelled: &dyn Fn() -> bool,
) -> Result<List, RecompError> {
    let mut rows = Vec::with_capacity(order.len());
    let mut without: BTreeSet<EntityId> = BTreeSet::new();
    for element in order {
        if cancelled() {
            return Err(RecompError::Cancelled);
        }
        let known = worker.known(element)?;
        let blocked = graph.inputs_of(element).into_iter().flatten().find(|i| without.contains(i));
        let outcome = match (blocked, &known.command) {
            (Some(input), _) => Outcome::Blocked(*input),
            (None, None) if asked.elements.is_some() => return Err(RecompError::NotComputed(*element)),
            (None, None) => Outcome::Given,
            (None, Some(_)) => match worker.compute(element) {
                Ok(digest) => Outcome::Done(digest),
                Err(Stopped::Cancelled) => return Err(RecompError::Cancelled),
                Err(Stopped::Failed { code, why }) => {
                    let code = if code.is_empty() { "failed".to_string() } else { code };
                    Outcome::Failed { code, why: why.chars().take(MAX_WHY_CHARS).collect() }
                }
            },
        };
        if !matches!(outcome, Outcome::Done(_)) {
            without.insert(*element);
        }
        rows.push(Row { element: *element, known, outcome });
    }
    // Also a cancel during the last one ends in nothing.
    if cancelled() {
        return Err(RecompError::Cancelled);
    }
    Ok(List(rows))
}

impl Preview {
    /// Whether the project is still where the preview was made. Asked before anything is computed.
    pub fn check_head(&self, head: &Digest) -> Result<(), RecompError> {
        if *head == self.head {
            Ok(())
        } else {
            Err(RecompError::OtherPreview("the project has changed since the preview"))
        }
    }
}

impl Row {
    fn to_value(&self) -> CValue {
        let digest = |d: &Digest| text(d.as_str());
        let mut o = BTreeMap::from([
            ("element".to_string(), text(&self.element.to_string())),
            ("name".to_string(), text(&self.known.name)),
            ("command".to_string(), self.known.command.as_deref().map_or(CValue::Null, text)),
            ("old".to_string(), self.known.old.as_ref().map_or(CValue::Null, digest)),
            ("other_program".to_string(), CValue::Bool(self.known.other_program)),
        ]);
        let mut say = |k: &str, v: CValue| o.insert(k.to_string(), v);
        match &self.outcome {
            Outcome::Done(new) => {
                let same = self.known.old.as_ref() == Some(new);
                say("outcome", text(if same { "unchanged" } else { "recomputed" }));
                say("new", digest(new));
            }
            Outcome::Failed { code, why } => {
                say("outcome", text("failed"));
                say("code", text(code));
                say("why", text(why));
            }
            Outcome::Given => {
                say("outcome", text("given"));
            }
            Outcome::Blocked(input) => {
                say("outcome", text("not_run"));
                say("because", text(&input.to_string()));
            }
        }
        CValue::Obj(o)
    }
}

impl List {
    /// The rows, in the order of the run.
    pub fn to_value(&self) -> CValue {
        CValue::Arr(self.0.iter().map(Row::to_value).collect())
    }

    /// The digest that names the list.
    pub fn digest(&self) -> Result<Digest, RecompError> {
        let bytes = to_canonical_bytes(&self.to_value()).map_err(|e| RecompError::Internal(e.to_string()))?;
        Ok(Digest::from_bytes(digest_bytes(&bytes).0))
    }

    /// Whether this is the list of the preview, made at `head`.
    pub fn check(&self, head: &Digest, preview: &Preview) -> Result<(), RecompError> {
        preview.check_head(head)?;
        if self.digest()? != preview.list {
            return Err(RecompError::OtherPreview("this run would give another list than the preview"));
        }
        Ok(())
    }

    /// The result of the command. How many failed comes first, so that a part does not look like all.
    pub fn result(&self, head: &Digest) -> Result<CValue, RecompError> {
        let count = |want: fn(&Outcome) -> bool| CValue::Num(self.0.iter().filter(|r| want(&r.outcome)).count() as f64);
        let mut rows: Vec<&Row> = self.0.iter().collect();
        // Failures first; within each part the order of the run.
        rows.sort_by_key(|r| match r.outcome {
            Outcome::Failed { .. } => 0,
            Outcome::Blocked(_) | Outcome::Given => 1,
            Outcome::Done(_) => 2,
        });
        Ok(obj([
            ("done", count(|o| matches!(o, Outcome::Done(_)))),
            ("elements", CValue::Arr(rows.into_iter().map(Row::to_value).collect())),
            ("failed", count(|o| matches!(o, Outcome::Failed { .. }))),
            ("head", text(head.as_str())),
            ("list", text(self.digest()?.as_str())),
            ("not_run", count(|o| matches!(o, Outcome::Blocked(_) | Outcome::Given))),
        ]))
    }
}

// ------------------------------------------------------------------ definition

/// The definition of the command. A dry run is the preview.
pub fn command_def() -> Result<CommandDef, DefError> {
    let said = |ty: &str, d: &str| obj([("type", text(ty)), ("description", text(d))]);
    let id = |d: &str| obj([("type", text("string")), ("pattern", text(UUID_PATTERN)), ("description", text(d))]);
    let digest = |d: &str| obj([("type", text("string")), ("pattern", text(DIGEST_PATTERN)), ("description", text(d))]);
    // A text that somebody wrote.
    let foreign =
        |d: &str| obj([("type", text("string")), ("x-untrusted", CValue::Bool(true)), ("description", text(d))]);
    let or_null = |mut v: CValue| {
        if let CValue::Obj(o) = &mut v {
            if let Some(t) = o.get("type").cloned() {
                o.insert("type".to_string(), CValue::Arr(vec![t, text("null")]));
            }
        }
        v
    };
    let object = |required: &[&str], properties: CValue| {
        obj([
            ("type", text("object")),
            ("additionalProperties", CValue::Bool(false)),
            ("required", strs(required)),
            ("properties", properties),
        ])
    };
    let elements = obj([
        ("type", text("array")),
        ("items", id("An element.")),
        ("minItems", CValue::Num(1.0)),
        ("maxItems", CValue::Num(MAX_ELEMENTS as f64)),
        ("description", text("The elements to compute again; everything that is outdated if omitted. An outdated input of a named element has to be named too.")),
    ]);
    let params = object(
        &[],
        obj([
            ("elements", elements),
            ("head", digest("The head of the preview. Required, but not in a dry run.")),
            ("list", digest("The list of the preview. Required, but not in a dry run.")),
        ]),
    );
    let outcome = obj([
        ("type", text("string")),
        ("enum", strs(&["recomputed", "unchanged", "failed", "given", "not_run"])),
        ("description", text("`given`: its value was given or imported, so nothing computes it again. `not_run`: an input has no value to compute with. Both stay outdated.")),
    ]);
    let row = object(
        &["command", "element", "name", "old", "other_program", "outcome"],
        obj([
            ("because", id("The input for which it was not run.")),
            ("code", said("string", "The code of the failure.")),
            (
                "command",
                or_null(said(
                    "string",
                    "The recorded command that computes the element; null if its value was given or imported.",
                )),
            ),
            ("element", id("The element. It keeps this ID.")),
            ("name", foreign("Its name.")),
            ("new", digest("The digest of the new value.")),
            ("old", or_null(digest("The digest of the value before."))),
            (
                "other_program",
                said(
                    "boolean",
                    "Whether the value before was made with another kernel or registry than this program has.",
                ),
            ),
            ("outcome", outcome),
            ("why", foreign("Why it failed; it can repeat names.")),
        ]),
    );
    let result = object(
        &["done", "elements", "failed", "head", "list", "not_run"],
        obj([
            ("done", said("integer", "How many elements have a value on their present inputs.")),
            ("elements", obj([("type", text("array")), ("items", row), ("description", text("The elements: those that failed first, then those not run, then the others, each part in the order of the run."))])),
            ("failed", said("integer", "How many failed.")),
            ("head", digest("The head this was computed at. The run names it.")),
            ("list", digest("The digest of the list. The run names it.")),
            ("not_run", said("integer", "How many were given or not run and stay outdated.")),
        ]),
    );
    CommandDef::from_value(obj([
        ("algorithms", CValue::Arr(Vec::new())),
        ("cli_bare", CValue::Bool(false)),
        ("description", text("Computes outdated elements again, each with its own recorded command, parameters and seed on the present values of its inputs. They keep their IDs. A dry run shows what would come out; the run names that preview and is refused if anything is different since. One entry, one undo.")),
        ("determinism", text("D0")),
        ("effects", strs(&[RECOMPUTE_DEPENDENTS])),
        ("exposure", strs(&["cli", "mcp"])),
        ("fs_effect", text("none")),
        ("human_only", CValue::Bool(false)),
        ("id", text(RECOMPUTE_COMMAND_NAME)),
        ("idempotency", text("none")),
        ("lifecycle", obj([("since", text("2026-12-22")), ("state", text("active"))])),
        ("major", CValue::Num(1.0)),
        ("mcp_projection", text("exposed")),
        ("network", text("none")),
        ("params_schema", params),
        ("preconditions", CValue::Arr(Vec::new())),
        ("result_schema", result),
        ("side_effect", text("W2")),
        ("title", text("Recompute what is outdated")),
        ("undo", text("head_move")),
        ("web", text("available")),
    ]))
}
