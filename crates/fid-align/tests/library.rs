//! ALN.MODEL.LIB AC-1 to AC-6 on `fixtures/aln/model/recall-block`: the same named planes on a block and on
//! that block moved by a known transform.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fid_align::{
    library::{Selector, SAVE_ALIGNMENT},
    rps_run::{Actor, Cloud, Feature, Sources},
    runs::{self, PICK_PAIRS},
    workspace::{EditError, Workspace},
    PrincipalKind, RUN_321, SET_MATRIX,
};
use fid_canon::{digest_bytes, parse, to_canonical_bytes, CValue as V};
use fid_fit::contract::FittedFeature;
use fid_geo_types::{digest_point_set, FrameRef, PointSet};
use fid_uuid::Uuid;
use std::sync::Arc;

type P3 = [f64; 3];
const ACTOR: Actor<'static> = Actor { principal: "user:a", kind: PrincipalKind::Human, session: None };
const NAMES: [&str; 3] = ["top", "side", "end"];

fn key(n: u8) -> Uuid {
    Uuid::parse(&format!("0190a3b2-0000-7000-8000-0000000000{n:02x}")).unwrap()
}
fn at<'a>(v: &'a V, k: &str) -> &'a V {
    if let V::Obj(o) = v {
        &o[k]
    } else {
        panic!("{v:?}")
    }
}
fn arr(v: &V) -> &[V] {
    if let V::Arr(a) = v {
        a
    } else {
        panic!("{v:?}")
    }
}
fn points(v: &V) -> Vec<P3> {
    let num = |v: &V| if let V::Num(x) = v { *x } else { panic!("{v:?}") };
    arr(v).iter().map(|p| std::array::from_fn(|k| num(&arr(p)[k]))).collect()
}
/// The plane through the three farthest corners of the face would do; the centroid and the cross product
/// of two long chords of exact points are as good as a fit here.
fn plane(face: &[P3]) -> FittedFeature {
    let sub = |a: P3, b: P3| -> P3 { std::array::from_fn(|k| a[k] - b[k]) };
    let cross =
        |a: P3, b: P3| -> P3 { [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]] };
    let norm = |a: P3| (a[0] * a[0] + a[1] * a[1] + a[2] * a[2]).sqrt();
    let mut best = ([0.0; 3], 0.0);
    for a in face {
        for b in face {
            let c = cross(sub(*a, face[0]), sub(*b, face[0]));
            if norm(c) > best.1 {
                best = (c, norm(c));
            }
        }
    }
    let n = best.0.map(|x| x / best.1);
    let sign = if n.iter().sum::<f64>() < 0.0 { -1.0 } else { 1.0 };
    let p = std::array::from_fn(|k| face.iter().map(|p| p[k]).sum::<f64>() / face.len() as f64);
    FittedFeature::Plane { p, n: n.map(|x| x * sign) }
}

/// One run of the fixture: its planes under the keys `first`, `first + 1` and `first + 2`.
struct Run {
    first: u8,
    names: Vec<&'static str>,
    sources: Sources,
    corners: Vec<P3>,
}
impl Run {
    fn new(n: usize) -> Run {
        let file = concat!(env!("CARGO_MANIFEST_DIR"), "/../../fixtures/aln/model/recall-block/block.json");
        let doc = parse(&std::fs::read(file).unwrap()).unwrap();
        let run = &arr(at(&doc, "runs"))[n];
        let first = 0x20 + 0x10 * n as u8;
        let mut sources = Sources::default();
        for (k, name) in NAMES.iter().enumerate() {
            let feature = plane(&points(at(at(run, "faces"), name)));
            let digest = digest_bytes(format!("{feature:?}").as_bytes()).0.into();
            sources.features.insert(key(first + k as u8), Feature { digest, feature, extent: None });
        }
        Run { first, names: NAMES.to_vec(), sources, corners: points(at(run, "corners")) }
    }
    fn key(&self, name: &str) -> Uuid {
        key(self.first + NAMES.iter().position(|n| *n == name).unwrap() as u8)
    }
    fn describe(&self, id: &Uuid) -> Option<Selector> {
        let name = NAMES.iter().find(|n| self.key(n) == *id)?;
        Some(Selector::Named { name: (*name).into(), kind: "fit.plane".into() })
    }
    fn resolve(&self, s: &Selector) -> Vec<Uuid> {
        match s {
            Selector::Named { name, kind } if kind == "fit.plane" => {
                self.names.iter().filter(|n| *n == name).map(|n| self.key(n)).collect()
            }
            _ => vec![],
        }
    }
}
/// The event with which an earlier build saved the only run of `w`.
fn old_save(w: &Workspace, params: &str) -> Vec<u8> {
    let a = w.model.iter().next().unwrap();
    let V::Obj(run) = parse(&w.journal()[0]).unwrap() else { panic!() };
    let text = |t: &str| V::Str(t.into());
    let mut definition = std::collections::BTreeMap::from([
        ("name".to_string(), text("typed")),
        ("command".into(), run["command"].clone()),
        ("algorithm".into(), text(&a.algorithm().to_string())),
        ("params".into(), run["params"].clone()),
        ("inputs".into(), V::Arr(vec![])),
        ("parent".into(), text("root")),
        ("source".into(), text(&a.id().to_string())),
        ("source_digest".into(), text(a.digest().as_str())),
    ]);
    let digest = text(&digest_bytes(&to_canonical_bytes(&V::Obj(definition.clone())).unwrap()).to_string());
    definition.insert("digest".into(), digest.clone());
    let result = [("name".to_string(), text("typed")), ("digest".into(), digest), ("inputs".into(), V::Num(0.0))];
    let event = [
        ("command".to_string(), text(SAVE_ALIGNMENT)),
        ("entity".into(), V::Null),
        ("params".into(), json(params)),
        ("result".into(), V::Obj(result.into())),
        ("definition".into(), V::Obj(definition)),
    ];
    to_canonical_bytes(&V::Obj(event.into())).unwrap()
}
fn json(s: &str) -> V {
    parse(s.as_bytes()).unwrap()
}
/// The project after A1 on run 1 was saved as `block321`.
fn saved(run: &Run) -> Workspace {
    let mut w = Workspace::default();
    let [top, side, end] = NAMES.map(|n| run.key(n));
    let p = json(&format!(r#"{{"primary":"{top}","secondary":"{side}","tertiary":"{end}"}}"#));
    w.run_solver(RUN_321, Some(key(1)), &p, &run.sources, ACTOR).unwrap();
    save(&mut w, run, 1, "block321").unwrap();
    w
}
fn save(w: &mut Workspace, run: &Run, of: u8, name: &str) -> Result<V, EditError> {
    w.save_alignment(&json(&format!(r#"{{"alignment":"{}","name":"{name}"}}"#, key(of))), &ACTOR, &|id| {
        run.describe(id)
    })
}
fn recall(w: &mut Workspace, run: &Run, as_: u8, params: &str) -> Result<V, EditError> {
    let plan = w.plan_recall(&json(params), &|s| run.resolve(s))?;
    w.recall(&plan, Some(key(as_)), &run.sources, ACTOR)
}
fn placed(w: &Workspace, a: u8, corners: &[P3]) -> Vec<P3> {
    let t = *w.model.get(&key(a)).unwrap().transform();
    corners.iter().map(|p| t.apply_point(p).unwrap()).collect()
}
/// An event with its command, as `replay_all` tells them apart.
fn replay_all(w: &Workspace, sources: &Sources) -> Workspace {
    let mut again = Workspace::default();
    for event in w.journal() {
        let command = at(&parse(event).unwrap(), "command").clone();
        let V::Str(command) = command else { panic!() };
        if runs::is_run(&command) {
            again.replay_run(event, sources).unwrap();
        } else {
            again.replay(event).unwrap();
        }
    }
    again
}

#[test]
fn a_saved_321_recovers_the_move_of_the_next_part() {
    let (one, two) = (Run::new(0), Run::new(1));
    let mut w = saved(&one);
    let made = recall(&mut w, &two, 2, r#"{"name":"block321"}"#).unwrap();

    // AC-1: both alignments put the corners at the same place, so between them lies the known move. The
    // corners span 0.2 m, so 1e-13 m on them is less than 1e-12 rad.
    for (a, b) in placed(&w, 1, &one.corners).iter().zip(placed(&w, 2, &two.corners)) {
        assert!((0..3).all(|k| (a[k] - b[k]).abs() <= 1e-13), "{a:?} {b:?}");
    }
    let d = w.definitions()["block321"].clone();
    let link = at(&made, "recalled_from");
    assert_eq!(at(link, "name"), &V::Str("block321".into()));
    assert_eq!(at(link, "digest"), &V::Str(d.digest.as_str().into()));
    let shown = w.read("align.get_alignment@1", &json(&format!(r#"{{"id":"{}"}}"#, key(2)))).unwrap();
    assert_eq!(at(&shown, "recalled_from"), link);
    let shown = w.read("align.get_alignment@1", &json(&format!(r#"{{"id":"{}"}}"#, key(1)))).unwrap();
    assert_eq!(at(&shown, "recalled_from"), &V::Null);

    // AC-2, REQ-006: on the data it came from, every bit is the same.
    recall(&mut w, &one, 3, r#"{"name":"block321"}"#).unwrap();
    let t = |n: u8| to_canonical_bytes(at(&w.model.get(&key(n)).unwrap().to_value(), "transform")).unwrap();
    assert_eq!(t(1), t(3));
    assert_ne!(t(1), t(2));

    // AC-6: solving every run again gives the same journal.
    let mut all = one.sources.clone();
    all.features.extend(two.sources.features.clone());
    let again = replay_all(&w, &all);
    assert_eq!((again.journal(), again.definitions()), (w.journal(), w.definitions()));
    assert_eq!(again.recalled_from(key(2)), Some(link));

    // A save or a recall that was changed is refused, and the unchanged one is taken.
    for n in [1, 3] {
        let mut other = Workspace::default();
        other.replay_run(&w.journal()[0], &all).unwrap();
        if n == 3 {
            other.replay(&w.journal()[1]).unwrap();
            other.replay_run(&w.journal()[2], &all).unwrap();
        }
        let text = String::from_utf8(w.journal()[n].clone()).unwrap();
        let changed = text.replace(d.digest.as_str(), &format!("sha256:{}", "0".repeat(64)));
        assert_ne!(text, changed);
        assert_eq!(other.replay(changed.as_bytes()).unwrap_err().code, "replay_mismatch");
        other.replay(text.as_bytes()).unwrap();
    }
    // The alignment goes, the definition stays.
    w.execute("align.delete_alignment@1", None, &json(&format!(r#"{{"alignment":"{}"}}"#, key(2)))).unwrap();
    assert_eq!((w.recalled_from(key(2)), w.definitions().len()), (None, 1));
}

#[test]
fn refusals_store_nothing() {
    let (one, mut two) = (Run::new(0), Run::new(1));
    let mut w = saved(&one);
    let events = w.journal().len();
    // AC-3: all that is missing or doubtful is named.
    two.names = vec!["top", "side", "side"];
    let e = recall(&mut w, &two, 2, r#"{"name":"block321"}"#).unwrap_err();
    assert_eq!(e.code, "selector_unresolved");
    let roles: Vec<_> = arr(&e.detail).iter().map(|x| (at(x, "selector").clone(), at(x, "found").clone())).collect();
    assert_eq!(roles, [(V::Str("side".into()), V::Num(2.0)), (V::Str("end".into()), V::Num(0.0))]);
    // AC-4.
    assert_eq!(save(&mut w, &one, 1, "block321").unwrap_err().code, "name_exists");
    for (name, code) in [("", "invalid_name"), ("a b", "invalid_name"), ("root", "invalid_name")] {
        assert_eq!(save(&mut w, &one, 1, name).unwrap_err().code, code);
    }
    assert_eq!(save(&mut w, &one, 9, "x").unwrap_err().code, "not_found");
    let e = recall(&mut w, &one, 2, r#"{"name":"nobody"}"#).unwrap_err();
    assert!(e.code == "not_found" && format!("{:?}", e.detail).contains("block321"));
    let e = recall(
        &mut w,
        &one,
        2,
        &format!(r#"{{"name":"block321","bindings":[{{"role":"x","element":"{}"}}]}}"#, key(1)),
    );
    assert_eq!(e.unwrap_err().code, "invalid_params");
    assert_eq!((w.journal().len(), w.model.len()), (events, 1));

    // A binding stands in for a selector.
    let bind = |role: &str, name: &str| format!(r#"{{"role":"{role}","element":"{}"}}"#, two.key(name));
    let p = format!(r#"{{"name":"block321","bindings":[{},{}]}}"#, bind("secondary", "side"), bind("tertiary", "end"));
    recall(&mut w, &two, 2, &p).unwrap();
    for (a, b) in placed(&w, 1, &one.corners).iter().zip(placed(&w, 2, &two.corners)) {
        assert!((0..3).all(|k| (a[k] - b[k]).abs() <= 1e-13));
    }
    // With `replace` the name takes the new definition.
    let p = json(&format!(r#"{{"alignment":"{}","name":"block321","replace":true}}"#, key(2)));
    let before = w.definitions()["block321"].digest;
    w.save_alignment(&p, &ACTOR, &|id| two.describe(id)).unwrap();
    assert_ne!(w.definitions()["block321"].digest, before);
}

/// REQ-001, REQ-005, AC-5: what is kept is the method, not the data.
#[test]
fn a_definition_holds_no_measured_data() {
    let one = Run::new(0);
    let mut w = saved(&one);
    let kept = w.definitions()["block321"].to_value();
    let mut keys = vec![];
    fn walk(v: &V, keys: &mut Vec<String>) {
        match v {
            V::Obj(o) => o.iter().for_each(|(k, v)| {
                keys.push(k.clone());
                walk(v, keys);
            }),
            V::Arr(a) => a.iter().for_each(|v| walk(v, keys)),
            V::Num(_) | V::F64Bits(_) => panic!("a number in {v:?}"),
            _ => {}
        }
    }
    walk(&kept, &mut keys);
    for gone in ["transform", "report", "points", "result", "place"] {
        assert!(!keys.iter().any(|k| k == gone), "{gone}");
    }
    for name in NAMES {
        assert!(!format!("{kept:?}").contains(&one.key(name).to_string()));
    }

    // A pick by index means nothing on the next part.
    let set = PointSet::from_points(FrameRef::from_bytes([0; 16]), &[[0.; 3], [1., 0., 0.], [0., 1., 0.]]).unwrap();
    let mut s = Sources::default();
    s.points.insert(key(9), Arc::new(Cloud { digest: digest_point_set(&set).into(), points: set }));
    let pair =
        |i: usize, at: &str| format!(r#"{{"measured":{{"element":"{}","index":{i}}},"reference":{at}}}"#, key(9));
    let p = format!(r#"{{"pairs":[{},{},{}]}}"#, pair(0, "[0,0,0]"), pair(1, "[1,0,0]"), pair(2, "[0,1,0]"));
    w.run_solver(PICK_PAIRS, Some(key(4)), &json(&p), &s, ACTOR).unwrap();
    assert_eq!(save(&mut w, &one, 4, "picked").unwrap_err().code, "index_selection");

    // Nor do coordinates of the first part, a region of its scan, or the choice of one of its candidates.
    let literal = r#"{"pairs":[{"measured":[0,0,0],"reference":[0,0,0]},{"measured":[1,0,0],"reference":[1,0,0]},{"measured":[0,1,0],"reference":[0,1,0]}]}"#;
    w.run_solver(PICK_PAIRS, Some(key(5)), &json(literal), &s, ACTOR).unwrap();
    assert_eq!(save(&mut w, &one, 5, "typed").unwrap_err().code, "measured_literal");
    let three = r#"{"mode":"three_points","points":[[0,0,0],[1,0,0],[0,1,0]]}"#;
    w.run_solver(RUN_321, Some(key(6)), &json(three), &s, ACTOR).unwrap();
    assert_eq!(save(&mut w, &one, 6, "typed").unwrap_err().code, "measured_literal");

    // A project in which an earlier build saved such a definition still opens.
    let run = w.journal().iter().find(|e| String::from_utf8_lossy(e).contains("three_points")).unwrap().clone();
    let mut old = Workspace::default();
    old.replay_run(&run, &s).unwrap();
    let params = format!(r#"{{"alignment":"{}","name":"typed"}}"#, key(6));
    old.replay(&old_save(&old, &params)).unwrap();
    assert!(old.definitions().contains_key("typed"));

    // Data that have no name are always the same data, so the next part has to be bound.
    let top = one.key("top");
    let p = json(&format!(r#"{{"alignment":"{}","name":"unnamed"}}"#, key(1)));
    let describe = |id: &Uuid| if *id == top { Some(Selector::Id(top)) } else { one.describe(id) };
    w.save_alignment(&p, &ACTOR, &describe).unwrap();
    let all = |s: &Selector| if let Selector::Id(id) = s { vec![*id] } else { one.resolve(s) };
    let plan = |more: &str| w.plan_recall(&json(&format!(r#"{{"name":"unnamed"{more}}}"#)), &all).map(|_| ());
    assert_eq!(plan("").unwrap_err().code, "selector_unresolved");
    plan(&format!(r#","bindings":[{{"role":"primary","element":"{top}"}}]"#)).unwrap();

    // REQ-005: a definition of a version that this build does not have is not run with another one.
    let saved = w.journal().iter().find(|e| String::from_utf8_lossy(e).contains(SAVE_ALIGNMENT)).unwrap().clone();
    assert!(String::from_utf8(saved).unwrap().contains("@1.0.0"));
}

/// A definition below another one: the parent is recalled first, and is found by its definition.
#[test]
fn the_parent_is_found_by_its_definition() {
    let (one, two) = (Run::new(0), Run::new(1));
    let mut w = Workspace::default();
    let shift = r#"{"form":"matrix4","direction":"data_to_reference","order":"row_major","length_unit":"mm","matrix":["1","0","0","7","0","1","0","0","0","0","1","0","0","0","0","1"]}"#;
    w.run_solver(SET_MATRIX, Some(key(5)), &json(shift), &Sources::default(), ACTOR).unwrap();
    let [top, side, end] = NAMES.map(|n| one.key(n));
    let p = format!(r#"{{"primary":"{top}","secondary":"{side}","tertiary":"{end}","parent":"{}"}}"#, key(5));
    w.run_solver(RUN_321, Some(key(1)), &json(&p), &one.sources, ACTOR).unwrap();
    assert_eq!(save(&mut w, &one, 1, "child").unwrap_err().code, "parent_not_saved");
    save(&mut w, &one, 5, "machine").unwrap();
    save(&mut w, &one, 1, "child").unwrap();
    assert_eq!(w.definitions()["child"].parent.as_deref(), Some("machine"));
    recall(&mut w, &two, 2, r#"{"name":"child"}"#).unwrap();
    assert_eq!(w.model.get(&key(2)).unwrap().parent().unwrap().id, key(5));
    // Two alignments stand for `machine` now: the call has to say which.
    recall(&mut w, &two, 6, r#"{"name":"machine"}"#).unwrap();
    let e = recall(&mut w, &two, 3, r#"{"name":"child"}"#).unwrap_err();
    assert!(e.code == "selector_unresolved" && format!("{:?}", e.detail).contains("machine"), "{e:?}");
    recall(&mut w, &two, 3, &format!(r#"{{"name":"child","parent":"{}"}}"#, key(6))).unwrap();
    assert_eq!(w.model.get(&key(3)).unwrap().parent().unwrap().id, key(6));
}

/// ALN.MODEL.ADOPT REQ-008: what the source of a definition stood on is not in the definition. Recalled below
/// another parent, a person's method is sound, though its first run stands on a proposal.
#[test]
fn a_definition_does_not_bring_the_parent_of_its_source() {
    let run = Run::new(0);
    let mut w = Workspace::default();
    let unit = r#"{"form":"matrix4","order":"row_major","length_unit":"mm","direction":"data_to_reference",
        "matrix":[1,0,0,0,0,1,0,0,0,0,1,0,0,0,0,1]}"#;
    let agent = Actor { principal: "agent:b", kind: PrincipalKind::Agent, session: Some(1) };
    w.run_solver(SET_MATRIX, Some(key(8)), &json(unit), &run.sources, agent).unwrap();
    w.run_solver(SET_MATRIX, Some(key(9)), &json(unit), &run.sources, ACTOR).unwrap();
    let [top, side, end] = NAMES.map(|n| run.key(n));
    let p = format!(r#"{{"primary":"{top}","secondary":"{side}","tertiary":"{end}","parent":"{}"}}"#, key(8));
    w.run_solver(RUN_321, Some(key(1)), &json(&p), &run.sources, ACTOR).unwrap();
    save(&mut w, &run, 8, "base").unwrap();
    save(&mut w, &run, 1, "block321").unwrap();
    recall(&mut w, &run, 2, &format!(r#"{{"name":"block321","parent":"{}"}}"#, key(9))).unwrap();
    let blocks = |n: u8| w.release_block(key(n)).unwrap().iter().map(|b| b.alignment).collect::<Vec<_>>();
    assert_eq!((blocks(1), blocks(2)), (vec![key(8)], vec![]));
}

/// A recalled alignment is called after the saved method, or as the call says.
#[test]
fn a_recalled_alignment_is_called_after_the_method() {
    let run = &Run::new(1);
    let mut w = saved(run);
    let name = |v: V| at(&v, "name").clone();
    assert_eq!(name(recall(&mut w, run, 2, r#"{"name":"block321"}"#).unwrap()), V::Str("block321 1".into()));
    let asked = r#"{"name":"block321","new_name":"Part 7"}"#;
    assert_eq!(name(recall(&mut w, run, 3, asked).unwrap()), V::Str("Part 7".into()));
    assert_eq!(recall(&mut w, run, 4, asked).unwrap_err().code, "name_exists");
    let again = replay_all(&w, &run.sources);
    assert_eq!([1, 2, 3].map(|n| again.alignment_name(key(n)).unwrap()), ["3-2-1 alignment 1", "block321 1", "Part 7"]);
}
