//! `fid_dep::recompute::pass`: order, scope, failures and the list of a preview (`CORE.DEP.RECOMP`).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fid_canon::CValue;
use fid_dep::edge::{EdgeIndex, EdgesSet, EntityId};
use fid_dep::prop::{ElementState, ElementStates};
use fid_dep::recompute::pass::{
    command_def, plan, run, Asked, Known, List, Outcome, Preview, Stopped, Worker, MAX_ELEMENTS,
};
use fid_dep::recompute::RecompError;
use fid_registry::schema::check_schema;
use fid_registry::{validate, Catalogue, CommandDecl};
use fid_types::Digest;
use std::cell::Cell;
use std::collections::BTreeSet;

fn id(n: u128) -> EntityId {
    EntityId::from_u128(0x0190_0000_0000_4000_8000_0000_0000_0000 + n)
}

fn digest(n: u8) -> Digest {
    Digest::from_bytes([n; 32])
}

/// 1 is given. 2 and 3 are made from it, 5 from both, 4 from 3; 9 stands alone.
fn graph() -> (EdgeIndex, ElementStates) {
    let mut graph = EdgeIndex::new();
    let mut states = ElementStates::new();
    for (n, inputs) in [(1, vec![]), (2, vec![1]), (3, vec![1]), (4, vec![3]), (5, vec![2, 3]), (9, vec![])] {
        graph.apply(&[EdgesSet::new(id(n), inputs.into_iter().map(id).collect()).unwrap()]).unwrap();
        states.insert(id(n), if [1, 9].contains(&n) { ElementState::Current } else { ElementState::Outdated });
    }
    (graph, states)
}

/// Gives each element the digest of its number, but `fails`.
#[derive(Default)]
struct Hand {
    asked: Vec<EntityId>,
    fails: BTreeSet<EntityId>,
    cancels: Option<EntityId>,
    other_program: bool,
    given: BTreeSet<EntityId>,
}

impl Worker for Hand {
    fn known(&mut self, element: &EntityId) -> Result<Known, RecompError> {
        let command = (!self.given.contains(element)).then(|| "fit.ls_plane@1".to_string());
        Ok(Known { name: "e".into(), command, old: Some(digest(0)), other_program: self.other_program })
    }

    fn compute(&mut self, element: &EntityId) -> Result<Digest, Stopped> {
        self.asked.push(*element);
        if self.cancels == Some(*element) {
            return Err(Stopped::Cancelled);
        }
        if self.fails.contains(element) {
            return Err(Stopped::Failed { code: "fit_failed".into(), why: "x".repeat(9999) });
        }
        Ok(digest(7))
    }
}

fn all() -> Asked {
    Asked { elements: None, preview: None }
}

fn named(ids: &[u128]) -> Asked {
    Asked { elements: Some(ids.iter().map(|n| id(*n)).collect()), preview: None }
}

fn pass(hand: &mut Hand) -> List {
    let (graph, states) = graph();
    let order = plan(&graph, &states, &all()).unwrap();
    run(&graph, &order, &all(), hand, &|| false).unwrap()
}

fn outcomes(list: &List) -> Vec<(EntityId, &Outcome)> {
    list.0.iter().map(|r| (r.element, &r.outcome)).collect()
}

#[test]
fn inputs_come_first_and_ties_go_by_id() {
    let (graph, states) = graph();
    assert_eq!(plan(&graph, &states, &all()).unwrap(), [2, 3, 4, 5].map(id));
    assert_eq!(plan(&graph, &states, &named(&[5, 3, 2])).unwrap(), [2, 3, 5].map(id));
    let mut hand = Hand::default();
    let list = pass(&mut hand);
    assert_eq!(hand.asked, [2, 3, 4, 5].map(id));
    assert!(list.0.iter().all(|r| r.outcome == Outcome::Done(digest(7))));
}

#[test]
fn an_input_that_is_not_named_is_a_refusal_that_lists_it() {
    let (graph, mut states) = graph();
    let missing = plan(&graph, &states, &named(&[4, 5])).unwrap_err();
    assert_eq!(missing, RecompError::MissingInputs(vec![id(2), id(3)]));
    assert!(missing.to_string().contains(&id(2).to_string()) && missing.code() == "validation");
    // One that failed before is as missing as an outdated one.
    states.insert(id(3), ElementState::Failed);
    assert_eq!(plan(&graph, &states, &named(&[4])).unwrap_err(), RecompError::MissingInputs(vec![id(3)]));
    assert_eq!(plan(&graph, &states, &named(&[1])).unwrap_err(), RecompError::NotOutdated(id(1)));
    assert_eq!(plan(&graph, &states, &named(&[77])).unwrap_err(), RecompError::UnknownElement(id(77)));
}

/// What does not depend on a failure goes on; what does is not run and names the input.
#[test]
fn a_failure_stops_only_what_depends_on_it() {
    let mut hand = Hand { fails: [id(2)].into(), ..Hand::default() };
    let list = pass(&mut hand);
    assert_eq!(hand.asked, [2, 3, 4].map(id));
    let Outcome::Failed { code, why } = &list.0[0].outcome else { panic!() };
    assert_eq!((code.as_str(), why.len()), ("fit_failed", 100));
    assert_eq!(
        outcomes(&list)[1..],
        [(id(3), &Outcome::Done(digest(7))), (id(4), &Outcome::Done(digest(7))), (id(5), &Outcome::Blocked(id(2))),]
    );
    let CValue::Obj(result) = list.result(&digest(1)).unwrap() else { panic!() };
    assert_eq!(
        (&result["failed"], &result["not_run"], &result["done"]),
        (&CValue::Num(1.0), &CValue::Num(1.0), &CValue::Num(2.0))
    );
    let CValue::Arr(rows) = &result["elements"] else { panic!() };
    let first: Vec<_> =
        rows.iter().map(|r| if let CValue::Obj(r) = r { r["outcome"].clone() } else { panic!() }).collect();
    assert_eq!(first, ["failed", "not_run", "recomputed", "recomputed"].map(|s| CValue::Str(s.into())));
    // A failure along a chain blocks the whole rest of it.
    let mut hand = Hand { fails: [id(3)].into(), ..Hand::default() };
    let list = pass(&mut hand);
    assert_eq!(
        (list.0[2].outcome.clone(), list.0[3].outcome.clone()),
        (Outcome::Blocked(id(3)), Outcome::Blocked(id(3)))
    );
}

#[test]
fn what_was_given_is_not_computed() {
    let mut hand = Hand { given: [id(3)].into(), ..Hand::default() };
    let list = pass(&mut hand);
    // It is no failure, and what is made from it waits.
    assert_eq!(list.0[1].outcome, Outcome::Given);
    assert_eq!((&list.0[2].outcome, &list.0[3].outcome), (&Outcome::Blocked(id(3)), &Outcome::Blocked(id(3))));
    assert_eq!(hand.asked, [id(2)]);
    // Named, it is a refusal.
    let (graph, states) = graph();
    let asked = named(&[3]);
    let order = plan(&graph, &states, &asked).unwrap();
    let e = run(&graph, &order, &asked, &mut hand, &|| false).unwrap_err();
    assert!(e == RecompError::NotComputed(id(3)) && e.code() == "validation");
}

/// The longest list there can be fits into one answer.
#[test]
fn a_pass_has_an_answer_that_can_be_read() {
    let mut graph = EdgeIndex::new();
    let mut states = ElementStates::new();
    for n in 0..=MAX_ELEMENTS as u128 {
        graph.apply(&[EdgesSet::new(id(n), Vec::new()).unwrap()]).unwrap();
        states.insert(id(n), ElementState::Outdated);
    }
    assert!(plan(&graph, &states, &all()).unwrap_err().to_string().contains("name some of them"));
    states.insert(id(0), ElementState::Current);
    let order = plan(&graph, &states, &all()).unwrap();
    let mut hand = Hand { fails: order.iter().copied().collect(), ..Hand::default() };
    let list = run(&graph, &order, &all(), &mut hand, &|| false).unwrap();
    let bytes = fid_canon::to_canonical_bytes(&list.result(&digest(1)).unwrap()).unwrap().len();
    assert!(list.0.len() == MAX_ELEMENTS && bytes < 1_000_000, "{bytes}");
}

#[test]
fn cancelling_gives_nothing() {
    let (graph, states) = graph();
    let order = plan(&graph, &states, &all()).unwrap();
    let calls = Cell::new(0);
    let after_two = || calls.replace(calls.get() + 1) == 2;
    let mut hand = Hand::default();
    assert_eq!(run(&graph, &order, &all(), &mut hand, &after_two).unwrap_err(), RecompError::Cancelled);
    assert_eq!(hand.asked.len(), 2);
    // During the last one too.
    let calls = Cell::new(0);
    let at_the_end = || calls.replace(calls.get() + 1) == 4;
    assert_eq!(run(&graph, &order, &all(), &mut Hand::default(), &at_the_end).unwrap_err(), RecompError::Cancelled);
    // Also inside the command of an element: it is no failure of that element.
    let mut hand = Hand { cancels: Some(id(3)), ..Hand::default() };
    assert_eq!(run(&graph, &order, &all(), &mut hand, &|| false).unwrap_err(), RecompError::Cancelled);
}

#[test]
fn a_run_is_the_preview_it_names() {
    let list = pass(&mut Hand::default());
    let preview = Preview { head: digest(1), list: list.digest().unwrap() };
    assert_eq!(pass(&mut Hand::default()).check(&digest(1), &preview), Ok(()));
    assert_eq!(preview.check_head(&digest(1)), Ok(()));
    assert_eq!(preview.check_head(&digest(2)).unwrap_err().code(), "conflict");
    let moved = list.check(&digest(2), &preview).unwrap_err();
    assert!(moved.code() == "conflict" && moved.to_string().contains("has changed"), "{moved}");
    // Another outcome, and another program, are another list.
    for mut hand in [Hand { fails: [id(5)].into(), ..Hand::default() }, Hand { other_program: true, ..Hand::default() }]
    {
        let other = pass(&mut hand).check(&digest(1), &preview).unwrap_err();
        assert!(other.code() == "conflict" && other.to_string().contains("another list"), "{other}");
    }
}

#[test]
fn parameters_are_read_strictly() {
    let read = |text: &str, dry_run| Asked::from_params(&fid_canon::parse(text.as_bytes()).unwrap(), dry_run);
    let d = digest(1);
    let both = format!(r#"{{"head":"{d}","list":"{d}"}}"#);
    assert_eq!(read("{}", true).unwrap(), all());
    assert_eq!(read(&both, false).unwrap().preview, Some(Preview { head: d, list: d }));
    let one = format!(r#"{{"elements":["{0}","{0}"]}}"#, id(2));
    assert_eq!(read(&one, true).unwrap(), named(&[2]));
    let e = read("{}", false).unwrap_err().to_string();
    assert!(e.contains("dry run first"), "{e}");
    for (bad, dry_run) in [
        (format!(r#"{{"head":"{d}"}}"#), true),
        (r#"{"head":"x","list":"y"}"#.to_string(), true),
        (r#"{"elements":[]}"#.to_string(), true),
        (r#"{"elements":["x"]}"#.to_string(), true),
        (r#"{"elements":"all"}"#.to_string(), true),
        (r#"{"scope":"all_outdated"}"#.to_string(), true),
        ("[]".to_string(), true),
    ] {
        assert_eq!(read(&bad, dry_run).unwrap_err().code(), "validation", "{bad}");
    }
}

#[test]
fn the_definition_passes_the_registry_and_says_no_more_than_the_result_has() {
    let def = command_def().unwrap();
    let catalogue = Catalogue::geo_frame().unwrap();
    assert_eq!(check_schema(&def.params_schema, &catalogue), vec![]);
    assert_eq!(check_schema(&def.result_schema, &catalogue), vec![]);
    assert_eq!(validate(&[CommandDecl::from_def(&def)]), vec![]);
    let CValue::Obj(schema) = &def.result_schema else { panic!() };
    let mut hand = Hand { fails: [id(2)].into(), ..Hand::default() };
    let CValue::Obj(result) = pass(&mut hand).result(&digest(1)).unwrap() else { panic!() };
    let members =
        |v: &CValue| if let CValue::Obj(o) = v { o.keys().cloned().collect::<BTreeSet<_>>() } else { panic!() };
    assert_eq!(members(&schema["properties"]), result.keys().cloned().collect());
    let CValue::Obj(p) = &schema["properties"] else { panic!() };
    let CValue::Obj(rows) = &p["elements"] else { panic!() };
    let CValue::Obj(row) = &rows["items"] else { panic!() };
    let CValue::Arr(shown) = &result["elements"] else { panic!() };
    let all: BTreeSet<String> = shown.iter().flat_map(members).collect();
    assert_eq!(all, members(&row["properties"]));
}
