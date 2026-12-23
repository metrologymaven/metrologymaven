//! `view.set_visibility@1` on the 16 entities of `fixtures/viz/scene-doc-small` (`VIZ.VIEW.VISIB.CMD`).
//! The project bus, the command line and the application are tested in `fid-compose` and `fid-desktop`.
// `fid_view::edit` is on the bus, which is not built for WebAssembly.
#![cfg(not(target_arch = "wasm32"))]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
use fid_bus::handler::Event;
use fid_canon::CValue as V;
use fid_view::edit::{fold_state, state_event, STATE_EVENT};
use fid_view::named::Store;
use fid_view::state::{default_view_state, EntityId};
use fid_view::visib::{cmd::*, model::*};

/// (ID, kind, status) of each entity, from the fixture's own text.
fn document() -> Vec<(EntityId, String, String)> {
    let doc = include_str!("../../../fixtures/viz/scene-doc-small/doc.txt");
    let entity = |line: &str| {
        let part: Vec<&str> = line.split(' ').collect();
        let status = part[3].strip_prefix("kernel:").map_or(part[3], |s| s.split([':', '(']).next().unwrap());
        (EntityId::parse(part[0]).unwrap(), part[1].to_string(), status.to_string())
    };
    doc.lines().map(entity).collect()
}
fn facts(doc: &[(EntityId, String, String)]) -> Vec<EntityFacts<'_>> {
    doc.iter().map(|e| EntityFacts { id: e.0, kind: &e.1, status: &e.2, name: "", tags: &[], bounds: None }).collect()
}
fn args(pairs: &[(&str, V)]) -> V {
    V::Obj(pairs.iter().map(|(k, v)| ((*k).to_string(), v.clone())).collect())
}
fn s(t: &str) -> V {
    V::Str(t.into())
}
fn ids(list: &[&str]) -> V {
    V::Arr(list.iter().map(|i| s(&format!("00000000-0000-4000-8000-0000000000{i}"))).collect())
}
fn store() -> Store {
    let mut store = Store::default();
    store.viewports.insert("main".into(), default_view_state(640, 480));
    store
}
/// One call as the bus runs it: the change, then the event to journal.
fn call(store: &mut Store, params: &V) -> Result<(Outcome, Event), Error> {
    let doc = document();
    let view = store.viewports.get_mut("main").unwrap();
    let done = set_visibility(view, &facts(&doc), params)?;
    Ok((done, state_event(store, "main").unwrap().0))
}
fn shown(store: &Store) -> Vec<String> {
    let doc = document();
    let seen = visible_entities(&store.viewports["main"], facts(&doc));
    seen.iter().map(|id| id.to_string()[34..].to_string()).collect()
}

#[test]
fn ac1_isolating_one_characteristic_leaves_one_entity() {
    let mut store = store();
    // c03 is the third characteristic of the fixture.
    let (done, event) = call(&mut store, &args(&[("op", s("isolate")), ("entities", ids(&["0d"]))])).unwrap();
    assert_eq!(done.visible_count, 1);
    assert_eq!(shown(&store), ["0d"]);
    assert_eq!(event.type_id().as_str(), STATE_EVENT);
    let V::Obj(body) = event.body() else { panic!() };
    assert_eq!(body["digest"], s(store.viewports["main"].digest().unwrap().as_str()));
}

#[test]
fn ac3_an_only_filter_leaves_the_nonconforming_characteristics() {
    let mut store = store();
    let params = [("op", s("add-filter")), ("query", s("status = NONCONFORMS")), ("action", s("only"))];
    let (done, _) = call(&mut store, &args(&params)).unwrap();
    assert_eq!((done.visible_count, done.id), (3, Some(1)));
    assert_eq!(shown(&store), ["0b", "10", "15"]);
}

#[test]
fn ac4_a_call_that_names_nothing_known_changes_nothing() {
    let mut store = store();
    call(&mut store, &args(&[("op", s("hide")), ("entities", ids(&["01"]))])).unwrap();
    let before = store.viewports["main"].clone();
    let one = |v: f64| V::Num(v);
    for (params, code) in [
        (vec![("op", s("toggle-layer")), ("id", one(7.))], "UnknownLayer: 7"),
        (vec![("op", s("set-layer")), ("id", one(7.))], "UnknownLayer: 7"),
        (vec![("op", s("remove-filter")), ("id", one(7.))], "UnknownFilter: 7"),
        (vec![("op", s("hide")), ("entities", ids(&["ff"]))], "UnknownEntity: "),
        (vec![("op", s("isolate")), ("entities", ids(&[]))], "InvalidParams: "),
        (vec![("op", s("isolate"))], "InvalidParams: "),
        (vec![("op", s("show-only")), ("query", s("colour = red"))], "QueryInvalid: "),
        (vec![("op", s("show-only")), ("query", s(&format!("name = {}", "a".repeat(300))))], "PatternTooLong: "),
        (vec![("op", s("add-filter")), ("query", s("type = mesh"))], "InvalidParams: "),
        (vec![("op", s("show-all")), ("query", s("type = mesh"))], "InvalidParams: show-all takes no query"),
        (vec![("op", s("set-layer")), ("query", s("type = mesh"))], "InvalidParams: "),
        (vec![("op", s("paint"))], "InvalidParams: "),
    ] {
        let error = call(&mut store, &args(&params)).unwrap_err().to_string();
        assert!(error.starts_with(code), "{params:?}: {error}");
        assert_eq!(store.viewports["main"], before);
    }
}

/// The calls of AC-1 and AC-3 and one of every other operation.
fn session() -> Vec<V> {
    vec![
        args(&[("op", s("isolate")), ("entities", ids(&["0d"]))]),
        args(&[("op", s("add-filter")), ("query", s("status = NONCONFORMS")), ("action", s("only"))]),
        args(&[("op", s("show")), ("entities", ids(&["02", "03"]))]),
        args(&[("op", s("hide")), ("entities", ids(&["03"]))]),
        args(&[("op", s("set-layer")), ("name", s("Scans")), ("query", s("type = point_set, mesh"))]),
        args(&[("op", s("toggle-layer")), ("id", V::Num(1.))]),
        args(&[("op", s("remove-filter")), ("id", V::Num(2.))]),
        args(&[("op", s("remove-filter")), ("id", V::Num(1.))]),
        args(&[("op", s("set-layer")), ("id", V::Num(1.)), ("name", s("Mesh")), ("entities", ids(&["02", "04"]))]),
        args(&[("op", s("show-only")), ("query", s("type = characteristic and status = CONFORMS"))]),
        args(&[("op", s("show-all"))]),
    ]
}

#[test]
fn every_operation_does_what_its_name_says() {
    let mut store = store();
    let all = 16;
    let mut counts = Vec::new();
    for params in session() {
        counts.push(call(&mut store, &params).unwrap().0.visible_count);
        assert_eq!(shown(&store).len(), *counts.last().unwrap());
    }
    // isolate 1; only nonconforming 3; + mesh and points 5; - points 4; a shown layer changes
    // nothing 4; hidden, but the mesh is shown by its rule 4; back to the isolate filter: c03 and
    // the mesh 2; no filter: all but points 03 (rule) and 04 (layer) 14; the layer by list holds
    // the mesh (shown by its rule) and 04: 14; the four conforming characteristics; everything.
    assert_eq!(counts, [1, 3, 5, 4, 4, 4, 2, all - 2, all - 2, 4, all]);
    assert!(store.viewports["main"].layers[0].visible);
}

#[test]
fn ac5_replaying_the_journal_is_identical() {
    let mut live = store();
    let journal: Vec<(V, Event)> = session().into_iter().map(|p| (p.clone(), call(&mut live, &p).unwrap().1)).collect();
    // Exact replay: the same calls against the same states give the same events, byte for byte.
    let mut again = store();
    for (params, recorded) in &journal {
        let (_, event) = call(&mut again, params).unwrap();
        let bytes = |e: &Event| fid_canon::to_canonical_bytes(&e.to_value()).unwrap();
        assert_eq!(bytes(&event), bytes(recorded));
    }
    // Opening the project folds the events alone and gives the same view.
    let mut opened = store();
    journal.iter().for_each(|(_, event)| fold_state(&mut opened, event).unwrap());
    assert_eq!(opened.viewports["main"].digest(), live.viewports["main"].digest());
}

#[test]
fn an_altered_event_does_not_fold() {
    let mut live = store();
    let (_, event) = call(&mut live, &session()[0]).unwrap();
    let V::Obj(body) = event.body().clone() else { panic!() };
    let with = |key: &str, value: V| {
        let mut body = body.clone();
        body.insert(key.into(), value);
        Event::new(event.type_id().clone(), V::Obj(body))
    };
    let other = live.viewports["main"].digest().unwrap().as_str().replace(['1', '2', '3'], "0");
    for bad in [with("viewport", s("v9")), with("digest", s(&other)), with("state", V::Null)] {
        let mut store = store();
        let before = store.viewports.clone();
        assert!(fold_state(&mut store, &bad).is_err());
        assert_eq!(store.viewports, before);
    }
}
