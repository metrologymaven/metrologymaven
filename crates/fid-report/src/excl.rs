//! Results that somebody chose to leave out of the reports of a project. Spec node `RPT.MODEL.EXCL`.
//!
//! The commands are `report.exclude_result@1` and `report.include_result@1` (W2, one event each) and
//! `report.list_excluded_results@1` (R0). This module has their definitions, the check of a reason, the bodies of the
//! events and [`fold`], which makes the list of what is left out from them. Which results a project has, and what a
//! report says, is up to the host.
//!
//! An event names each result twice: by the ID of its element and by the ID that the result has in itself. The first
//! one counts the rows of a file, so it could stand for another row in a merged or a damaged state. A host leaves a
//! result out only if both match.

use crate::doc::model::obj;
use fid_canon::CValue::{self, Arr, Null, Obj, Str};
use fid_project::Uuid;
use fid_registry::{CommandDef, DefError};
use fid_types::text::is_forbidden_char;
use std::collections::BTreeMap;

pub const EXCLUDE: &str = "report.exclude_result@1";
pub const INCLUDE: &str = "report.include_result@1";
pub const LIST: &str = "report.list_excluded_results@1";
/// The events of this module.
pub const EVENTS: [&str; 2] = [EXCLUDE, INCLUDE];

/// Most results that one command names, and most of one page of the list.
pub const MAX_RESULTS: usize = 1_000;
/// Most characters of a reason.
pub const MAX_REASON: usize = 500;
/// Most characters of an argument that names a result.
const MAX_NAME: usize = 1_000;
/// What answers and reports say where nobody gave a reason.
pub const NO_REASON: &str = "no reason given";

const SINCE: &str = "2026-12-23";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ExclError {
    /// The reason is too long or has characters that a line of a report must not have.
    Reason(&'static str),
    /// An event that cannot be read.
    Event(&'static str),
}

impl std::fmt::Display for ExclError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ExclError::Reason(why) => write!(f, "report.reason_invalid: {why}"),
            ExclError::Event(what) => {
                write!(f, "report.store_invalid: a stored choice of results cannot be read: {what}")
            }
        }
    }
}

impl std::error::Error for ExclError {}

/// The kind of an account of the computer, of which nobody knows whether a person was there.
pub const ACCOUNT: &str = "account";

/// Who gave a command: `person`, `script` or `agent` with the ID of the account or the name of the agent, and for whom
/// it worked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Actor {
    pub kind: String,
    pub id: String,
    pub on_behalf_of: Option<Box<Actor>>,
}

impl Actor {
    pub fn to_value(&self) -> CValue {
        obj([
            ("id", Str(self.id.clone())),
            ("kind", Str(self.kind.clone())),
            ("on_behalf_of", self.on_behalf_of.as_ref().map_or(Null, |whom| whom.to_value())),
        ])
    }

    fn from_value(v: &CValue, depth: u8) -> Result<Actor, ExclError> {
        let bad = ExclError::Event("actor");
        let Obj(o) = v else { return Err(bad) };
        let word = |key: &str| match o.get(key) {
            Some(Str(s)) => Ok(s.clone()),
            _ => Err(ExclError::Event("actor")),
        };
        let on_behalf_of = match o.get("on_behalf_of") {
            None | Some(Null) => None,
            Some(whom) if depth == 0 => Some(Box::new(Actor::from_value(whom, 1)?)),
            Some(_) => return Err(bad),
        };
        Ok(Actor { kind: word("kind")?, id: word("id")?, on_behalf_of })
    }

    /// Says no more than is known: a person is named as one only if the app saw one.
    pub fn words(&self) -> String {
        let one = match self.kind.as_str() {
            "human" | ACCOUNT => self.id.clone(),
            // A command that somebody types looks the same.
            "script" => format!("{}, by command line or script", self.id),
            "agent" => format!("the assistant {}", self.id),
            kind => format!("{kind} {}", self.id),
        };
        match &self.on_behalf_of {
            Some(whom) => format!("{one}, for {}", whom.words()),
            None => one,
        }
    }
}

/// A result as an event names it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Named {
    /// The ID of the element, by which callers name it.
    pub id: Uuid,
    /// The ID of the result in itself.
    pub own: String,
    /// What the project called it.
    pub name: String,
}

/// A result that is left out, by the entry `E`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Excluded<E> {
    pub named: Named,
    pub reason: Option<String>,
    pub by: Actor,
    pub entry: E,
}

/// The reason without blanks around it, or none.
pub fn reason(text: Option<&str>) -> Result<Option<String>, ExclError> {
    let Some(text) = text.map(str::trim).filter(|text| !text.is_empty()) else { return Ok(None) };
    if text.chars().any(|c| c.is_control() || is_forbidden_char(c)) {
        return Err(ExclError::Reason("it has a control character or one that changes the direction of writing"));
    }
    if text.chars().count() > MAX_REASON {
        return Err(ExclError::Reason("it has more than 500 characters"));
    }
    Ok(Some(text.to_owned()))
}

pub fn exclude_body(results: &[Named], reason: Option<&str>, by: &Actor) -> CValue {
    let one =
        |r: &Named| obj([("id", Str(r.id.to_string())), ("name", Str(r.name.clone())), ("result", Str(r.own.clone()))]);
    obj([
        ("by", by.to_value()),
        ("reason", reason.map_or(Null, |text| Str(text.to_owned()))),
        ("results", Arr(results.iter().map(one).collect())),
    ])
}

pub fn include_body(results: &[Uuid], by: &Actor) -> CValue {
    let results = results.iter().map(|id| obj([("id", Str(id.to_string()))])).collect();
    obj([("by", by.to_value()), ("results", Arr(results))])
}

/// What is left out after `events`, in the order in which it was.
pub fn fold<'a, E: Clone>(
    events: impl Iterator<Item = (E, &'a str, &'a CValue)>,
) -> Result<Vec<Excluded<E>>, ExclError> {
    // By the place in the order.
    let mut all: BTreeMap<usize, Excluded<E>> = BTreeMap::new();
    let mut at: BTreeMap<Uuid, usize> = BTreeMap::new();
    let mut next = 0;
    for (entry, kind, body) in events {
        if !EVENTS.contains(&kind) {
            continue;
        }
        let Obj(body) = body else { return Err(ExclError::Event("body")) };
        let Some(Arr(results)) = body.get("results") else { return Err(ExclError::Event("results")) };
        let by = Actor::from_value(body.get("by").unwrap_or(&Null), 0)?;
        for result in results {
            let Obj(result) = result else { return Err(ExclError::Event("result")) };
            let word = |key: &str| match result.get(key) {
                Some(Str(s)) => Ok(s.clone()),
                _ => Err(ExclError::Event("result")),
            };
            let id = Uuid::parse(&word("id")?).map_err(|_| ExclError::Event("ID"))?;
            if let Some(before) = at.remove(&id) {
                all.remove(&before);
            }
            if kind == INCLUDE {
                continue;
            }
            let reason = match body.get("reason") {
                Some(Str(text)) => Some(text.clone()),
                None | Some(Null) => None,
                Some(_) => return Err(ExclError::Event("reason")),
            };
            let named = Named { id, own: word("result")?, name: word("name")? };
            all.insert(next, Excluded { named, reason, by: by.clone(), entry: entry.clone() });
            at.insert(id, next);
            next += 1;
        }
    }
    Ok(all.into_values().collect())
}

fn text(s: &str) -> CValue {
    Str(s.to_owned())
}

fn strs(items: &[&str]) -> CValue {
    Arr(items.iter().map(|s| text(s)).collect())
}

fn num(n: usize) -> CValue {
    crate::json_num::num_usize(n)
}

fn string(description: &str) -> CValue {
    obj([("type", text("string")), ("description", text(description))])
}

fn nullable(description: &str) -> CValue {
    obj([("type", strs(&["string", "null"])), ("description", text(description))])
}

fn number(description: &str) -> CValue {
    obj([("type", text("integer")), ("minimum", num(0)), ("description", text(description))])
}

fn array(items: CValue, description: &str) -> CValue {
    obj([("type", text("array")), ("maxItems", num(MAX_RESULTS)), ("items", items), ("description", text(description))])
}

fn object<const N: usize>(required: &[&str], properties: [(&str, CValue); N]) -> CValue {
    obj([
        ("type", text("object")),
        ("additionalProperties", CValue::Bool(false)),
        ("required", strs(required)),
        ("properties", obj(properties)),
    ])
}

fn excluded_schema() -> CValue {
    object(
        &["at", "by", "gone", "id", "kind", "name", "outcome", "reason", "stages"],
        [
            ("at", nullable("When it was left out, in UTC; null in the answer of the command that does it.")),
            ("by", string("Who left it out: a person, a script or an assistant, and for whom.")),
            (
                "gone",
                obj([
                    ("type", text("boolean")),
                    ("description", text("Whether the project has no value of it any more in a stage that is there.")),
                ]),
            ),
            ("id", string("ID of the result.")),
            ("kind", string("`imported_result`: a result from the file of another program.")),
            ("name", string("Name of the result; of one that is gone the name that it had.")),
            ("outcome", nullable("Where the value is in its limits, as a report says it; null if it is gone.")),
            ("reason", nullable("Why it was left out; null if nobody gave a reason.")),
            ("stages", array(string("Name of a stage."), "The stages in which the result has a value.")),
        ],
    )
}

fn results_param(description: &str) -> CValue {
    let one = obj([("type", text("string")), ("minLength", num(1)), ("maxLength", num(MAX_NAME))]);
    obj([
        ("type", text("array")),
        ("minItems", num(1)),
        // One more passes, so that the answer can say what the limit is.
        ("maxItems", num(MAX_RESULTS + 1)),
        ("items", one),
        ("description", text(description)),
    ])
}

struct Texts<'a> {
    id: &'a str,
    title: &'a str,
    description: &'a str,
    writes: bool,
}

fn def(texts: &Texts<'_>, params: CValue, result: CValue) -> Result<CommandDef, DefError> {
    let own = format!("{}@1", texts.id);
    CommandDef::from_value(obj([
        ("id", text(texts.id)),
        ("major", num(1)),
        ("title", text(texts.title)),
        ("description", text(texts.description)),
        ("params_schema", params),
        ("result_schema", result),
        ("side_effect", text(if texts.writes { "W2" } else { "R0" })),
        ("mcp_projection", text("exposed")),
        ("determinism", text("D0")),
        ("idempotency", text(if texts.writes { "none" } else { "natural" })),
        ("fs_effect", text("none")),
        ("undo", text(if texts.writes { "head_move" } else { "not_undoable" })),
        ("preconditions", Arr(Vec::new())),
        ("effects", if texts.writes { strs(&[&own]) } else { Arr(Vec::new()) }),
        ("algorithms", Arr(Vec::new())),
        ("exposure", strs(&["cli", "mcp"])),
        ("lifecycle", obj([("state", text("active")), ("since", text(SINCE))])),
        ("human_only", CValue::Bool(false)),
        ("network", text("none")),
        ("web", text("available")),
        ("cli_bare", CValue::Bool(false)),
    ]))
}

pub fn command_defs() -> Result<Vec<CommandDef>, DefError> {
    let which = "The results, each by its ID or by its name as project.list_elements shows it. At most 1000.";
    let exclude = def(
        &Texts {
            id: "report.exclude_result",
            title: "Leave results out of the reports",
            description: "Leaves the named results out of every report of the project that is made from now on, in \
                          every format. The results do not change, and the exports for other programs and the \
                          statistics keep them. Each report says how many results are missing and how many of them are \
                          outside their limits, and lists them with the reason and with who left them out. No template \
                          can take that away.",
            writes: true,
        },
        object(
            &["results"],
            [
                ("reason", nullable("Why, in at most 500 characters. The reports show it. Without it they say so.")),
                ("results", results_param(which)),
            ],
        ),
        object(
            &["excluded", "total"],
            [
                ("excluded", array(excluded_schema(), "The results that this command left out.")),
                ("total", number("How many results the reports leave out now.")),
            ],
        ),
    )?;
    let include = def(
        &Texts {
            id: "report.include_result",
            title: "Put results back into the reports",
            description: "Puts results that were left out with report.exclude_result back into the reports that are \
                          made from now on. A result that the project does not have any more is taken off the list by \
                          its ID.",
            writes: true,
        },
        object(&["results"], [("results", results_param(which))]),
        object(
            &["included", "total"],
            [
                (
                    "included",
                    array(
                        object(
                            &["id", "name"],
                            [("id", string("ID of the result.")), ("name", string("Name of the result."))],
                        ),
                        "The results that are in the reports again.",
                    ),
                ),
                ("total", number("How many results the reports still leave out.")),
            ],
        ),
    )?;
    let list = def(
        &Texts {
            id: "report.list_excluded_results",
            title: "List the results that the reports leave out",
            description: "Lists the results that were left out of the reports of the project, in the order in which \
                          they were, with the reason, who left them out and when. At most 1000 at a time.",
            writes: false,
        },
        object(&[], [("after", nullable("Go on behind the result with this ID, the `next` of the last answer."))]),
        object(
            &["next", "results", "total"],
            [
                ("next", nullable("What to give as `after` for more; null if these were the last.")),
                ("results", array(excluded_schema(), "The results.")),
                ("total", number("How many there are.")),
            ],
        ),
    )?;
    Ok(vec![exclude, include, list])
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    fn named(n: u8, own: &str) -> Named {
        let id = Uuid::parse(&format!("018ee362-73fa-7000-8000-0000000000{n:02x}")).unwrap();
        Named { id, own: own.to_owned(), name: format!("Bore {n}") }
    }

    fn ada() -> Actor {
        Actor { kind: "human".into(), id: "ada".into(), on_behalf_of: None }
    }

    #[test]
    fn events_make_the_list_in_their_order() {
        let agent = Actor { kind: "agent".into(), id: "helper".into(), on_behalf_of: Some(Box::new(ada())) };
        let events = [
            (1, EXCLUDE, exclude_body(&[named(1, "a"), named(2, "b")], Some("burr"), &ada())),
            (2, "report.create_report@1", Null),
            (3, EXCLUDE, exclude_body(&[named(3, "c")], None, &agent)),
            (4, INCLUDE, include_body(&[named(1, "a").id], &ada())),
            (5, EXCLUDE, exclude_body(&[named(1, "a")], None, &ada())),
        ];
        let all = fold(events.iter().map(|(n, kind, body)| (*n, *kind, body))).unwrap();
        let shown: Vec<_> = all.iter().map(|e| (e.named.own.as_str(), e.reason.as_deref(), e.entry)).collect();
        assert_eq!(shown, [("b", Some("burr"), 1), ("c", None, 3), ("a", None, 5)]);
        assert_eq!(all[1].by.words(), "the assistant helper, for ada");
    }

    #[test]
    fn a_damaged_event_is_refused() {
        for body in [Null, obj([]), obj([("results", Arr(vec![Null])), ("by", ada().to_value())])] {
            assert!(fold([((), EXCLUDE, &body)].into_iter()).is_err(), "{body:?}");
        }
        let mut deep = ada();
        for _ in 0..3 {
            deep = Actor { on_behalf_of: Some(Box::new(deep)), ..ada() };
        }
        let body = exclude_body(&[named(1, "a")], None, &deep);
        assert!(fold([((), EXCLUDE, &body)].into_iter()).is_err());
    }

    #[test]
    fn the_definitions_are_good() {
        let all = command_defs().unwrap();
        let ids: Vec<_> = all.iter().map(|def| format!("{}@{}", def.id, def.major)).collect();
        assert_eq!(ids, [EXCLUDE, INCLUDE, LIST]);
    }

    #[test]
    fn a_reason_is_one_short_line_or_none() {
        assert_eq!(reason(None), Ok(None));
        assert_eq!(reason(Some(" \u{a0} ")), Ok(None));
        assert_eq!(reason(Some(" clamped badly ")), Ok(Some("clamped badly".to_owned())));
        assert!(reason(Some(&"\u{e4}".repeat(500))).is_ok());
        for bad in ["a\nb", "a\u{202e}b", "a\u{0}b"] {
            assert!(reason(Some(bad)).is_err(), "{bad:?}");
        }
        assert!(reason(Some(&"\u{e4}".repeat(501))).is_err());
    }
}
