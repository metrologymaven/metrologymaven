//! Results that somebody left out of the reports (`RPT.MODEL.BIND.OMIT`). They stay in the project, and every report
//! names them on its first page.

use super::{fields, get, obj, text, Fields};
use fid_bus::{
    error::{BusError, Detail, PreconditionReason},
    handler::StateView,
    principal::{Principal, PrincipalRef},
};
use fid_canon::CValue::{self, Arr, Null, Str};
use fid_project::Uuid;
use fid_report::bind::{EXCLUDE_RESULT, INCLUDE_RESULT};
use fid_types::PrincipalKind;
use std::collections::{BTreeMap, BTreeSet};

/// `inspection` member of the events.
pub(super) const DOMAIN: &str = "report_omit";

/// Who left a result out, in words, and why.
struct Omission {
    by: String,
    reason: Option<String>,
}

/// What is left out at the head of a project.
#[derive(Default)]
pub(super) struct Omissions(BTreeMap<Uuid, Omission>);

/// A result that would be in the report, by its name there.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Shown {
    pub id: Uuid,
    pub name: String,
    /// Another name that a person can give it.
    pub also: Option<String>,
    /// Why a person should look at it, such as `outside its limits`.
    pub bad: Option<String>,
}

fn refused(why: String) -> BusError {
    BusError::Precondition(PreconditionReason::False, Detail::new(&why))
}

/// Who `principal` is, for the journal.
fn actor(principal: &Principal) -> CValue {
    let one =
        |who: &PrincipalRef| [("kind", Str(who.kind.as_str().to_owned())), ("id", Str(who.id.as_str().to_owned()))];
    let [kind, id] = one(&principal.reference());
    let other = principal.on_behalf_of().map_or(Null, |other| obj(one(other)));
    obj([kind, id, ("on_behalf_of", other)])
}

/// Who the journal names, in words. Nothing says that a person did what a script or an agent did.
fn in_words(by: &CValue) -> Result<String, BusError> {
    let by = fields(by)?;
    let kind = match text(by, "kind")? {
        kind if kind == PrincipalKind::Human.as_str() => "a person",
        kind if kind == PrincipalKind::Agent.as_str() => "an agent",
        kind if kind == PrincipalKind::Script.as_str() => "a script",
        _ => "another program",
    };
    let own = format!("{kind} ({})", text(by, "id")?);
    match by.get("on_behalf_of") {
        None | Some(Null) => Ok(own),
        Some(other) => Ok(format!("{own} on behalf of {}", in_words(other)?)),
    }
}

impl Omissions {
    pub fn read(view: &dyn StateView) -> Result<Self, BusError> {
        let mut now = BTreeMap::new();
        for (_, event) in view.project_events() {
            let Ok(body) = fields(event.body()) else { continue };
            if body.get("inspection") != Some(&Str(DOMAIN.to_owned())) {
                continue;
            }
            let data = fields(get(body, "data")?)?;
            let id = Uuid::parse(text(data, "result")?).map_err(super::bad)?;
            if text(data, "command")? == INCLUDE_RESULT {
                now.remove(&id);
                continue;
            }
            let reason = if let Some(Str(reason)) = data.get("reason") { Some(reason.clone()) } else { None };
            now.insert(id, Omission { by: in_words(get(data, "by")?)?, reason });
        }
        Ok(Self(now))
    }

    pub fn has(&self, id: &Uuid) -> bool {
        self.0.contains_key(id)
    }

    /// The sentences of the first page about `all`, which the report would have, one for each who left something out.
    pub fn lines(&self, all: &[Shown]) -> Vec<String> {
        // A value that was measured in several stages is one result.
        let mut one: BTreeMap<Uuid, Shown> = BTreeMap::new();
        for shown in all {
            let known = one.entry(shown.id).or_insert_with(|| shown.clone());
            known.bad = known.bad.take().or_else(|| shown.bad.clone());
        }
        let mut by: BTreeMap<&str, Vec<String>> = BTreeMap::new();
        for (id, Shown { name, bad, .. }) in &one {
            let Some(of) = self.0.get(id) else { continue };
            let why = of.reason.clone().unwrap_or_else(|| "no reason given".to_owned());
            let note = bad.iter().cloned().chain([why]).collect::<Vec<_>>().join("; ");
            by.entry(&of.by).or_default().push(format!("{name} ({note})"));
        }
        let line = |(by, mut names): (&str, Vec<String>)| {
            names.sort_by_cached_key(|name| super::data::natural(name));
            let were =
                if names.len() == 1 { "1 result was".to_owned() } else { format!("{} results were", names.len()) };
            format!("{were} left out of this report by {by}: {}.", names.join(", "))
        };
        by.into_iter().map(line).collect()
    }

    /// The event and the answer of `command`, which takes the result out or puts it back. `shown` is what the reports
    /// have now, and `out` what they would have.
    pub fn change(
        &self,
        command: &str,
        args: &Fields,
        [shown, out]: [&[Shown]; 2],
        who: &Principal,
    ) -> Result<(CValue, CValue), BusError> {
        let given = text(args, "result")?.trim();
        let (from, other) = if command == EXCLUDE_RESULT { (shown, out) } else { (out, shown) };
        let found = found(given, from);
        let result = match found.as_slice() {
            [one] => *one,
            [] if !self::found(given, other).is_empty() => {
                let is = if command == EXCLUDE_RESULT { "is left out already" } else { "is not left out" };
                return Err(refused(format!("report.result_state: {given} {is}")));
            }
            [] => {
                return Err(refused(format!(
                    "report.result_not_found: no result in the reports of this project has the name or the ID {given}"
                )))
            }
            several => {
                let each: Vec<String> = several.iter().map(|s| format!("{} ({})", s.name, s.id)).collect();
                return Err(refused(format!(
                    "report.result_ambiguous: {given} is the name of {} results. Give the ID of one: {}",
                    each.len(),
                    each.join(", ")
                )));
            }
        };
        // It stands in a sentence, so it is one line.
        let reason = text(args, "reason").map(|r| r.split_whitespace().collect::<Vec<_>>().join(" "));
        let reason = reason.ok().map(|r| r.trim_end_matches('.').to_owned()).filter(|r| !r.is_empty());
        let mut now: BTreeSet<Uuid> = self.0.keys().copied().collect();
        if command == EXCLUDE_RESULT {
            now.insert(result.id);
        } else {
            now.remove(&result.id);
        }
        let id = Str(result.id.to_string());
        let event = obj([
            ("command", Str(command.to_owned())),
            ("result", id.clone()),
            ("name", Str(result.name.clone())),
            ("reason", reason.map_or(Null, Str)),
            ("by", actor(who)),
        ]);
        let excluded = Arr(now.iter().map(|id| Str(id.to_string())).collect());
        Ok((event, obj([("result", id), ("name", Str(result.name.clone())), ("excluded", excluded)])))
    }
}

/// The results of `all` with the ID `given`, or else with the name.
fn found<'a>(given: &str, all: &'a [Shown]) -> Vec<&'a Shown> {
    let by = |is: &dyn Fn(&Shown) -> bool| {
        let mut seen = BTreeSet::new();
        all.iter().filter(|one| is(one) && seen.insert(one.id)).collect::<Vec<_>>()
    };
    let id = by(&|one| Uuid::parse(given).is_ok_and(|id| id == one.id));
    if id.is_empty() {
        by(&|one| one.name == given || one.also.as_deref() == Some(given))
    } else {
        id
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    fn shown(id: u128, name: &str, bad: Option<&str>) -> Shown {
        Shown { id: Uuid::from_u128(id), name: name.to_owned(), also: None, bad: bad.map(str::to_owned) }
    }

    #[test]
    fn what_was_left_out_is_said_for_each_who_did_it() {
        let of = |by: &str, reason: Option<&str>| Omission { by: by.to_owned(), reason: reason.map(str::to_owned) };
        let out = Omissions(BTreeMap::from([
            (Uuid::from_u128(1), of("an agent (a)", Some("wrong file"))),
            (Uuid::from_u128(2), of("a script (uid:7)", None)),
            (Uuid::from_u128(3), of("an agent (a)", None)),
            (Uuid::from_u128(9), of("a person (uid:1)", None)),
        ]));
        // The second one was measured in two stages, and nothing in the report has the last ID.
        let all = [
            shown(3, "Bore", Some("outside its limits")),
            shown(1, "Slot 2", None),
            shown(2, "Pin", None),
            shown(2, "Pin", Some("outside its limits")),
        ];
        assert_eq!(
            out.lines(&all),
            [
                "1 result was left out of this report by a script (uid:7): Pin (outside its limits; no reason given).",
                "2 results were left out of this report by an agent (a): Bore (outside its limits; no reason given), \
                 Slot 2 (wrong file).",
            ]
        );
        assert!(out.lines(&[]).is_empty());
    }

    #[test]
    fn who_did_it_is_never_called_a_person_without_being_one() {
        let one = |kind: PrincipalKind, id: &str, other: CValue| {
            obj([("kind", Str(kind.as_str().to_owned())), ("id", Str(id.to_owned())), ("on_behalf_of", other)])
        };
        let person = one(PrincipalKind::Human, "uid:1", Null);
        assert_eq!(in_words(&person).unwrap(), "a person (uid:1)");
        assert_eq!(in_words(&one(PrincipalKind::Agent, "ctrl", Null)).unwrap(), "an agent (ctrl)");
        assert_eq!(in_words(&one(PrincipalKind::Script, "uid:1", Null)).unwrap(), "a script (uid:1)");
        let sent = one(PrincipalKind::Agent, "ctrl", person);
        assert_eq!(in_words(&sent).unwrap(), "an agent (ctrl) on behalf of a person (uid:1)");
        for kind in PrincipalKind::ALL.iter().filter(|kind| **kind != PrincipalKind::Human) {
            assert!(!in_words(&one(*kind, "x", Null)).unwrap().contains("person"), "{kind}");
        }
    }

    #[test]
    fn a_result_is_found_by_its_id_before_its_name() {
        let first = Uuid::from_u128(1).to_string();
        let all = [shown(1, "A", None), shown(2, &first, None), shown(3, "A", None), shown(3, "A", None)];
        let ids = |given: &str| found(given, &all).iter().map(|s| s.id).collect::<Vec<_>>();
        assert_eq!(ids(&first), [Uuid::from_u128(1)]);
        assert_eq!(ids("A"), [1, 3].map(Uuid::from_u128));
        assert!(ids("a").is_empty());
    }
}
