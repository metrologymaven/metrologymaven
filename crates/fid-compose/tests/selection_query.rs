//! `GEO.SEL.QUERY.CMD` on the composed host and with the real `fid` program: selections that a query
//! makes, and the same question asked of the next part. The expected members are found by looking at
//! every point, not by the evaluator.
#![cfg(target_os = "linux")]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]

mod common;
mod computer;
#[path = "../../fid-geo-cad/tests/common/mod.rs"]
mod fixture;

use common::*;
use computer::Computer;
use fid_bus_api::PortKind;
use fid_canon::{parse, CValue};
use fid_compose::{Composition, InProcessHost, ProjectRef};
use fid_geo_cad::{body_digest, encode, Body};
use fid_geo_cmd::{ElementFacts, GeoEntry, OriginKind, TreeEntry};
use fid_geo_types::{Aabb, CadBodyRef, FrameRef, GeometryElement};
use fid_project::Uuid;
use fid_store::OpenMode;
use fid_surface::Outcome;
use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;

fn s(t: &str) -> CValue {
    CValue::Str(t.into())
}

fn json(text: &str) -> CValue {
    parse(text.as_bytes()).unwrap_or_else(|e| panic!("{text}: {e:?}"))
}

fn count(v: &CValue) -> f64 {
    let CValue::Obj(o) = v else { panic!("{v:?}") };
    let CValue::Num(n) = o["count"] else { panic!("{v:?}") };
    n
}

fn at(v: &CValue, key: &str) -> String {
    text_at(v, &[key]).unwrap_or_else(|| panic!("{key}: {v:?}"))
}

/// A grid of points, 1 mm apart, with the height `z` above the middle.
fn grid(z: f64) -> Vec<[f64; 3]> {
    (0..100).map(|i| [f64::from(i % 10), f64::from(i / 10), if i % 10 == 5 { z } else { 0.0 }]).collect()
}

fn give(pc: &Computer, name: &str, points: &[[f64; 3]]) -> String {
    let c: Vec<String> = points.iter().map(|[x, y, z]| format!("{x} {y} {z}")).collect();
    let args = ["geo", "create-point-set", "--name", name, "--unit", "mm", "--coordinates", &c.join(";")];
    at(&pc.run(&args), "element")
}

/// AC-1 to AC-3 with points: every kind of answer that is not taken in silence.
#[test]
fn a_question_is_kept_and_asked_again_of_the_next_part() {
    let pc = Computer::with_project("query-points");
    let first = give(&pc, "first", &grid(1.0));
    let second = give(&pc, "second", &grid(1.0));
    let third = give(&pc, "third", &grid(9.0));
    let datum = give(&pc, "datum", &[[0.0, 0.0, 0.0], [9.0, 9.0, 0.0]]);
    // Within 3.5 mm of a point in the middle.
    let ball = r#"{"v":1,"domain":"points","where":{"in_sphere":{
        "centre":[{"text":"5","unit":"mm"},{"text":"5","unit":"mm"},{"text":"0","unit":"mm"}],"radius":{"text":"3.5","unit":"mm"}}}}"#;
    let inside = |z: f64| {
        let near = |p: &&[f64; 3]| ((p[0] - 5.0).powi(2) + (p[1] - 5.0).powi(2) + p[2].powi(2)).sqrt() <= 3.5;
        grid(z).iter().filter(near).count() as f64
    };
    let query = |target: &str, query: &str, more: &[&str]| -> Vec<String> {
        ["geo", "query-selection", target, "--query", query].iter().chain(more).map(ToString::to_string).collect()
    };
    fn args(v: &[String]) -> Vec<&str> {
        v.iter().map(String::as_str).collect()
    }

    let before = pc.entries();
    let made = pc.run(&args(&query(&first, ball, &[])));
    assert_eq!(count(&made), inside(1.0));
    let selection = at(&made, "selection");
    assert_eq!(pc.entries(), before + 1);
    // The same question again gives the same selection.
    assert_eq!(pc.run(&args(&query(&first, ball, &[]))), made);
    let told = pc.run(&["geo", "describe-selection", &selection]);
    assert_eq!(at(&told, "query_digest"), at(&made, "query_digest"));
    let CValue::Obj(told) = &told else { panic!() };
    assert_eq!(told["stale"], CValue::Bool(false));
    assert_eq!(text_at(&told["query"], &["domain"]).as_deref(), Some("points"));
    // It is a selection like any other.
    pc.run(&["geo", "query-knn", &first, "--k", "1", "--selection", &selection]);

    // The next part has as many there, the third one has not.
    let again = |target: &str| ["geo", "reevaluate-selection", &selection, "--target", target].map(str::to_string);
    let next = pc.run(&args(&again(&second)));
    assert_eq!((count(&next), at(&next, "target")), (inside(1.0), second.clone()));
    assert_ne!(at(&next, "selection"), selection);
    assert_ne!(inside(9.0), inside(1.0));
    let entries = pc.entries();
    let (_, message) = pc.no(&args(&again(&third)));
    let both = [inside(9.0), inside(1.0)].map(|n| n.to_string());
    assert!(message.contains("count_changed") && both.iter().all(|n| message.contains(n)), "{message}");
    let number = inside(9.0).to_string();
    let allowed: Vec<String> = again(&third).into_iter().chain(["--expected-count".into(), number]).collect();
    assert_eq!(count(&pc.run(&args(&allowed))), inside(9.0));

    // Nothing, and another number than expected.
    let far = ball.replace("\"5\"", "\"500\"");
    assert!(pc.no(&args(&query(&first, &far, &[]))).1.contains("empty_answer"));
    assert_eq!(count(&pc.run(&args(&query(&first, &far, &["--expected-count", "0"])))), 0.0);
    assert!(pc.no(&args(&query(&first, ball, &["--expected-count", "3"]))).1.contains("count_changed"));
    // What is wrong with a query is said with its place, and nothing is written.
    assert_eq!(pc.entries(), entries + 2);
    for (bad, said) in [
        (ball.replace("\"where\"", "\"extra\":1,\"where\""), "/query"),
        (ball.replace("in_sphere", "in_cube"), "/query/where"),
        (ball.replace("\"3.5\"", "\"long\""), "bad_quantity"),
        (ball.replace("\"3.5\"", "\"-1\""), "must be non-negative"),
        (r#"{"v":1,"domain":"faces","where":{"all":{}}}"#.to_string(), "element_mismatch"),
        (r#"{"v":1,"domain":"points","where":{"attr_range":{"channel":"intensity","min":0}}}"#.into(), "intensity"),
        (
            format!(r#"{{"v":1,"domain":"points","where":{{"in_group":{{"group":"{datum}"}}}}}}"#),
            "unsupported_predicate",
        ),
        (
            format!(
                r#"{{"v":1,"domain":"points","where":{{"near":{{"of":{{"selection":"{datum}"}},"distance":{{"text":"1","unit":"mm"}}}}}}}}"#
            ),
            "unresolved_reference",
        ),
    ] {
        let (_, message) = pc.no(&args(&query(&first, &bad, &[])));
        assert!(message.contains(said), "{bad}: {message}");
    }
    let by_hand = pc.run(&["geo", "create-selection", &first, "--domain", "points", "--indices", "1-3"]);
    let (_, message) = pc.no(&["geo", "reevaluate-selection", &at(&by_hand, "id")]);
    assert!(message.contains("no_query"), "{message}");
    assert_eq!(pc.entries(), entries + 3);
    // Undoing takes the selection away. The question that was asked twice counts twice: the second time
    // wrote an entry without a change.
    for _ in 0..6 {
        pc.run(&["journal", "undo"]);
    }
    assert!(pc.no(&["geo", "describe-selection", &selection]).1.contains("not_found"));
}

/// AC-2: a selection is stale when its element has moved, and is asked again of another one.
#[test]
fn what_the_answer_was_made_from_makes_it_stale() {
    let pc = Computer::with_project("query-stale");
    let element = give(&pc, "part", &grid(0.0));
    let frame = |scale: &str, x: &str| {
        let made = ["geo", "create-frame", "--name", scale, "--parent", "world", "--scale", scale, "--translation", x];
        at(&pc.run(&made), "id")
    };
    let part = frame("1", "1 mm,0 mm,0 mm");
    let placed = at(&pc.run(&["geo", "apply-transform", &element, "--to", &part]), "id");
    let some = r#"{"v":1,"domain":"points","where":{"ids":{"ids":[4,5,6]}}}"#;
    let made = at(&pc.run(&["geo", "query-selection", &placed, "--query", some]), "selection");
    let stale = |id: &str| {
        let CValue::Obj(o) = pc.run(&["geo", "describe-selection", id]) else { panic!() };
        o["stale"] == CValue::Bool(true)
    };
    assert!(!stale(&made));
    pc.run(&["geo", "set-transform", &part, "--translation", "2 mm,0 mm,0 mm"]);
    assert!(stale(&made));
    let grow = ["geo", "grow-selection", &made, "--radius", "1 mm"];
    assert!(pc.no(&grow).1.contains("stale_selection"));
    let (_, message) = pc.no(&["geo", "reevaluate-selection", &made]);
    assert!(message.contains("no current value"), "{message}");
    // On the element that did not move, the same question holds.
    pc.run(&["geo", "reevaluate-selection", &made, "--target", &element]);
    // A length in a frame with a scale would be another length.
    let small = frame("0.001", "0 mm,0 mm,0 mm");
    let tiny = at(&pc.run(&["geo", "apply-transform", &element, "--to", &small]), "id");
    let near = r#"{"v":1,"domain":"points","where":{"in_sphere":{"centre":[{"text":"0","unit":"mm"},{"text":"0","unit":"mm"},{"text":"0","unit":"mm"}],"radius":{"text":"1","unit":"mm"}}}}"#;
    assert!(pc.no(&["geo", "query-selection", &tiny, "--query", near]).1.contains("without a scale"));
}

fn near(of: &str, id: &str, mm: &str) -> String {
    format!(
        r#"{{"v":1,"domain":"points","where":{{"near":{{"of":{{"{of}":"{id}"}},"distance":{{"text":"{mm}","unit":"mm"}}}}}}}}"#
    )
}

/// A question that names a selection on the old part would measure the new part against the old one.
#[test]
fn a_question_that_names_the_old_part_is_not_asked_of_the_next() {
    let pc = Computer::with_project("query-old-part");
    let (first, second) = (give(&pc, "first", &grid(0.0)), give(&pc, "second", &grid(0.5)));
    let corner = pc.run(&["geo", "create-selection", &first, "--domain", "points", "--indices", "0"]);
    let made = pc.run(&["geo", "query-selection", &first, "--query", &near("selection", &at(&corner, "id"), "1.2")]);
    assert_eq!(count(&made), 3.0);
    let (_, message) = pc.no(&["geo", "reevaluate-selection", &at(&made, "selection"), "--target", &second]);
    assert!(message.contains("names_old_part") && message.contains(&at(&corner, "id")), "{message}");
    // The same behind another selection: one on the second part, near the first.
    let third = give(&pc, "third", &grid(0.2));
    let datum = pc.run(&["geo", "query-selection", &third, "--query", &near("element", &first, "0.3")]);
    let asked = near("selection", &at(&datum, "selection"), "0.3");
    let made_by = pc.run(&["geo", "query-selection", &first, "--query", &asked]);
    let (_, message) = pc.no(&["geo", "reevaluate-selection", &at(&made_by, "selection"), "--target", &second]);
    assert!(message.contains("names_old_part"), "{message}");
    // What the program shows of a query can be asked again as it stands.
    let CValue::Obj(told) = pc.run(&["geo", "describe-selection", &at(&made, "selection")]) else { panic!() };
    let shown = String::from_utf8(fid_canon::to_canonical_bytes(&told["query"]).unwrap()).unwrap();
    assert!(shown.contains("\"si\""));
    assert_eq!(pc.run(&["geo", "query-selection", &first, "--query", &shown]), made);

    // A query whose canonical form is too long is refused as such.
    let ball = r#"{"in_sphere":{"centre":[{"text":"0","unit":"mm"},{"text":"0","unit":"mm"},{"text":"0","unit":"mm"}],"radius":{"text":"R","unit":"mm"}}}"#;
    let many: Vec<String> = (1..=300).map(|i| ball.replace('R', &i.to_string())).collect();
    let long = format!(r#"{{"v":1,"domain":"points","where":{{"or":[{}]}}}}"#, many.join(","));
    let (code, message) = pc.no(&["geo", "query-selection", &first, "--query", &long]);
    assert!(code != fid_surface::ErrorCode::InternalError && message.contains("canonical form"), "{message}");
    // The parts of an answer: an element that is not there is not one that has changed.
    let nowhere = "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa";
    let state = format!("sha256:{}", "a".repeat(64));
    let gone = ["geo", "query-knn", nowhere, "--k", "1", "--points", "[0,0,0]", "--start", "5", "--state", &state];
    let (code, message) = pc.no(&gone);
    assert!(code == fid_surface::ErrorCode::ValidationError && message.contains(nowhere), "{message}");
}

/// Step by step for a long time, as somebody does who adds one place after the other.
#[test]
fn a_selection_can_be_made_in_many_steps() {
    let base = temp_dir("query-steps");
    new_project(&base);
    let mut h = host(plain_host(), PortKind::Cli, roots("work", "export", &base));
    h.open_project(ProjectRef::Handle("root:work/p".to_string()), OpenMode::Write).unwrap();
    let mut t = tracker(h.into_transport());
    let mut ok = |command: &str, params: &[(&str, CValue)]| {
        let e = send(&mut t, command, obj(params));
        assert!(e.error.is_none(), "{command}: {:?}", e.error);
        e.result.unwrap()
    };
    let rows: Vec<String> = (0..300).map(|i| format!("[{i},0,0]")).collect();
    let points = [("name", s("line")), ("points", json(&format!("[{}]", rows.join(","))))];
    let element = at(&ok("geo.create_point_set@1", &points), "element");
    let mut one = |i: usize, last: Option<&str>| {
        let hand = [("domain", s("points")), ("indices", json(&format!("[{i}]"))), ("target", s(&element))];
        let new = at(&ok("geo.create_selection@1", &hand), "id");
        let Some(last) = last else { return new };
        at(&ok("geo.combine_selection@1", &[("a", s(last)), ("b", s(&new)), ("op", s("union"))]), "id")
    };
    let mut last = one(0, None);
    for i in 1..200 {
        last = one(i, Some(&last));
    }
    let told = send(&mut t, "geo.describe_selection@1", obj(&[("selection", s(&last))])).result.unwrap();
    assert_eq!(count(&told), 200.0);
    assert!(matches!(&told, CValue::Obj(o) if o["stale"] == CValue::Bool(false)));
}

/// Selections that lead to one another in many ways are each looked at once.
#[test]
fn a_net_of_selections_is_checked_in_time() {
    let pc = Computer::with_project("query-net");
    let element = give(&pc, "part", &grid(0.0));
    let ask = |query: &str| at(&pc.run(&["geo", "query-selection", &element, "--query", query]), "selection");
    let mut below: Vec<String> = Vec::new();
    for level in 0..14 {
        below = (0..3)
            .map(|i| {
                if below.is_empty() {
                    return ask(&format!(r#"{{"v":1,"domain":"points","where":{{"ids":{{"ids":[{i}]}}}}}}"#));
                }
                let all: Vec<String> = below
                    .iter()
                    .map(|id| format!(r#"{{"near":{{"of":{{"selection":"{id}"}},"distance":{{"text":"{level}.{i}","unit":"mm"}}}}}}"#))
                    .collect();
                ask(&format!(r#"{{"v":1,"domain":"points","where":{{"or":[{}]}}}}"#, all.join(",")))
            })
            .collect();
    }
    // Three to the power of thirteen ways lead down; the time of one call must not grow with them.
    let start = std::time::Instant::now();
    pc.run(&["geo", "describe-selection", &below[0]]);
    assert!(start.elapsed().as_secs() < 20, "{:?}", start.elapsed());
}

/// The cube of the CAD fixtures with labelled faces, as the body `id`.
fn cube(id: &str) -> Body {
    let mut script = fixture::load("cube_labelled.json");
    let fixture::J::Obj(o) = &mut script else { panic!() };
    o.insert("body_id".to_string(), fixture::J::Str(id.replace('-', "")));
    fixture::builder_with(&script, true).build().unwrap()
}

const PARTS: [&str; 2] = ["0190b2c4-5d6e-7f80-9a1b-2c3d4e5f6071", "0190b2c4-5d6e-7f80-9a1b-2c3d4e5f6072"];
/// The bodies stand in the project under IDs of their own.
const ELEMENTS: [&str; 2] = ["0190b2c4-0000-7000-8000-0000000000a1", "0190b2c4-0000-7000-8000-0000000000a2"];

/// A project whose host brings two cubes.
fn with_cubes(base: &Path) -> Track {
    let composition = Composition::workspace().unwrap().with_geometry_loader(|_, state| {
        let (mut blobs, mut bodies) = (BTreeMap::new(), BTreeMap::new());
        for (part, element) in PARTS.into_iter().zip(ELEMENTS) {
            let body = cube(part);
            let of = Aabb::new([0.0; 3], [1.0; 3]).unwrap();
            let reference = CadBodyRef::new(FrameRef::from_bytes([0; 16]), *body.id(), body_digest(&body), of);
            let shown = GeometryElement::CadBody(reference);
            let facts = ElementFacts::of(&shown).unwrap();
            let origin = OriginKind::Imported;
            let entry = GeoEntry { element: shown, facts, origin, source_id: None };
            state.tree.insert(Uuid::parse(element).unwrap(), TreeEntry::Geometry(Box::new(entry)));
            blobs.insert(body_digest(&body), encode(&body));
            bodies.insert(Uuid::parse(part).unwrap(), body);
        }
        state.source = Arc::new(blobs);
        state.topology = Arc::new(bodies);
        Ok(())
    });
    let mut h =
        InProcessHost::with_host(plain_host(), PortKind::Cli, roots("work", "export", base), composition).unwrap();
    h.open_project(ProjectRef::Handle("root:work/p".to_string()), OpenMode::Write).unwrap();
    tracker(h.into_transport())
}

fn labels() -> Vec<String> {
    let script = fixture::load("cube_labelled.json");
    script.get("faces").arr().iter().map(|f| f.get("label").str().to_string()).collect()
}

/// AC-4: faces by their names, by tangent growth, by group and by layer, and on the next part.
#[test]
fn faces_of_a_cad_body() {
    let base = temp_dir("query-cad");
    new_project(&base);
    let mut t = with_cubes(&base);
    let mut ask = |command: &str, params: &[(&str, CValue)]| {
        let e = send(&mut t, command, obj(params));
        match e.error {
            Some(error) => Err(error.message),
            None => Ok(e.result.unwrap()),
        }
    };
    let faces = |expr: String| json(&format!(r#"{{"v":1,"domain":"faces","where":{expr}}}"#));
    let query = |target: &str, query: CValue| [("target", s(target)), ("query", query)];
    let (a, b) = (labels()[0].clone(), labels()[1].clone());
    let named = format!(r#"{{"face_ids":{{"body":"{}","ids":["{a}","{b}"]}}}}"#, ELEMENTS[0]);
    let made = ask("geo.query_selection@1", &query(ELEMENTS[0], faces(named.clone()))).unwrap();
    assert_eq!((count(&made), at(&made, "domain").as_str()), (2.0, "faces"));
    // The faces of a cube meet at 90 degrees.
    let grown =
        |angle: &str| format!(r#"{{"tangent_grow":{{"seed":{named},"angle":{{"text":"{angle}","unit":"deg"}}}}}}"#);
    for (angle, faces_found) in [("5", 2.0), ("91", 6.0)] {
        let found = ask("geo.query_selection@1", &query(ELEMENTS[0], faces(grown(angle)))).unwrap();
        assert_eq!(count(&found), faces_found, "{angle}");
    }

    // The next part has faces of the same names; the query names the new body by itself.
    let next = [("selection", s(&at(&made, "selection"))), ("target", s(ELEMENTS[1]))];
    let next = ask("geo.reevaluate_selection@1", &next).unwrap();
    assert_eq!((count(&next), at(&next, "target").as_str()), (2.0, ELEMENTS[1]));
    let wrong = ask("geo.query_selection@1", &query(ELEMENTS[1], faces(named.clone()))).unwrap_err();
    assert!(wrong.contains("unresolved_reference"), "{wrong}");
    // Named by the ID of the body itself, it goes to the next part too; so do all faces, and all but two.
    let own = named.replace(ELEMENTS[0], PARTS[0]);
    let made_own = ask("geo.query_selection@1", &query(ELEMENTS[0], faces(own.clone()))).unwrap();
    let next_own = [("selection", s(&at(&made_own, "selection"))), ("target", s(ELEMENTS[1]))];
    assert_eq!(count(&ask("geo.reevaluate_selection@1", &next_own).unwrap()), 2.0);
    for (expr, found) in [(r#"{"all":{}}"#.to_string(), 6.0), (format!(r#"{{"not":{own}}}"#), 4.0)] {
        let some = ask("geo.query_selection@1", &query(ELEMENTS[0], faces(expr))).unwrap();
        assert_eq!(count(&some), found);
    }
    let layer = at(&ask("geo.create_layer@1", &[("name", s("tooling"))]).unwrap(), "id");
    let on_layer = [("layer", s(&layer)), ("add", json(&format!(r#"[{{"body":"{}","face":"{a}"}}]"#, PARTS[0])))];
    ask("geo.assign_layer@1", &on_layer).unwrap();
    let of_layer = faces(format!(r#"{{"in_layer":{{"layer":"{layer}"}}}}"#));
    assert_eq!(count(&ask("geo.query_selection@1", &query(ELEMENTS[0], of_layer)).unwrap()), 1.0);
    let grow = [("selection", s(&at(&made, "selection"))), ("rings", CValue::Num(1.0))];
    let refused = ask("geo.grow_selection@1", &grow).unwrap_err();
    assert!(refused.contains("cannot be done with a selection of faces"), "{refused}");
    let lost = format!(r#"{{"face_ids":{{"body":"{}","ids":["no such face"]}}}}"#, ELEMENTS[0]);
    assert!(ask("geo.query_selection@1", &query(ELEMENTS[0], faces(lost)))
        .unwrap_err()
        .contains("unresolved_reference"));

    // A group: the selection is stale when the group has other faces, and holds the group.
    let group = at(&ask("geo.create_group@1", &[("name", s("bores"))]).unwrap(), "id");
    let member = |face: &str| json(&format!(r#"{{"body":"{}","face":"{face}"}}"#, PARTS[0]));
    let assign = |face: &str| [("group", s(&group)), ("add", CValue::Arr(vec![member(face)]))];
    ask("geo.assign_group@1", &assign(&a)).unwrap();
    let of_group = faces(format!(r#"{{"in_group":{{"group":"{group}"}}}}"#));
    let bores = ask("geo.query_selection@1", &query(ELEMENTS[0], of_group)).unwrap();
    assert_eq!(count(&bores), 1.0);
    let bores = s(&at(&bores, "selection"));
    // Fresh, it is a selection like any other: a union with faces chosen by hand.
    let by_hand = [("domain", s("faces")), ("indices", json("[2]")), ("target", s(ELEMENTS[0]))];
    let by_hand = ask("geo.create_selection@1", &by_hand);
    let more = by_hand.map_or_else(|_| s(&at(&made, "selection")), |v| s(&at(&v, "id")));
    let both = ask("geo.combine_selection@1", &[("a", bores.clone()), ("b", more), ("op", s("union"))]).unwrap();
    let both = s(&at(&both, "id"));
    let told = ask("geo.describe_selection@1", &[("selection", both.clone())]).unwrap();
    assert!(matches!(&told, CValue::Obj(o) if o["stale"] == CValue::Bool(false)));
    ask("geo.assign_group@1", &assign(&b)).unwrap();
    let told = ask("geo.describe_selection@1", &[("selection", bores.clone())]).unwrap();
    assert!(matches!(&told, CValue::Obj(o) if o["stale"] == CValue::Bool(true)));
    let (mine, other) = (bores.clone(), s(&at(&made, "selection")));
    let union = |a: &CValue| [("a", a.clone()), ("b", other.clone()), ("op", s("union"))];
    // No command uses it, also none that only reads, and nothing that was made from it is fresh.
    assert!(ask("geo.combine_selection@1", &union(&bores)).unwrap_err().contains("stale_selection"));
    assert!(ask("geo.combine_selection@1", &union(&both)).unwrap_err().contains("stale_selection"));
    let stale = |v: CValue| matches!(&v, CValue::Obj(o) if o["stale"] == CValue::Bool(true));
    assert!(stale(ask("geo.describe_selection@1", &[("selection", both.clone())]).unwrap()));
    let nominal = [("body", s(ELEMENTS[0])), ("selection", mine.clone())];
    let refused = ask("geo.extract_nominal@1", &nominal).unwrap_err();
    assert!(refused.contains("stale_selection"), "{refused}");
    let points = json("[[0.5,0.5,2]]");
    let project = [("target", s(ELEMENTS[0])), ("points", points), ("subset", mine)];
    assert!(ask("geo.project_points@1", &project).unwrap_err().contains("stale_selection"));
    let changed = ask("geo.reevaluate_selection@1", &[("selection", bores.clone())]).unwrap_err();
    assert!(changed.contains("finds 2, expected were 1"), "{changed}");
    let again = [("selection", bores.clone()), ("expected_count", CValue::Num(2.0))];
    assert_eq!(count(&ask("geo.reevaluate_selection@1", &again).unwrap()), 2.0);
    let told = ask("geo.describe_selection@1", &[("selection", bores)]).unwrap();
    assert!(matches!(&told, CValue::Obj(o) if o["stale"] == CValue::Bool(false)));
    // The union was made from the one face of before, so it stays stale.
    assert!(stale(ask("geo.describe_selection@1", &[("selection", both)]).unwrap()));
    assert!(ask("geo.delete_group@1", &[("group", s(&group))]).unwrap_err().contains("in_use"));
    drop(t);

    // What was asked and found is still there after the project is opened again.
    let mut t = with_cubes(&base);
    let told = send(&mut t, "geo.describe_selection@1", obj(&[("selection", s(&at(&next, "selection")))]));
    assert_eq!(told.outcome, Outcome::Computed, "{told:?}");
    assert_eq!(count(&told.result.unwrap()), 2.0);
}

/// AC-6: the schema of the command takes every query that the grammar takes.
#[test]
fn the_schema_takes_every_valid_query() {
    let text = std::fs::read(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/geo/sel/query/valid_v1.json"));
    let CValue::Obj(all) = parse(&text.unwrap()).unwrap() else { panic!() };
    let CValue::Arr(cases) = &all["cases"] else { panic!() };
    let base = temp_dir("query-schema");
    new_project(&base);
    let mut t = with_cubes(&base);
    for case in cases {
        let CValue::Obj(case) = case else { panic!() };
        // Its index is above 2^53, which no JSON number of the bus can say exactly.
        if case["name"] == s("ids_large_u64") {
            continue;
        }
        let e =
            send(&mut t, "geo.query_selection@1", obj(&[("target", s(ELEMENTS[0])), ("query", case["query"].clone())]));
        let Some(error) = e.error else { continue };
        // Refused is only the answer, for what the cube does not have; never the form.
        let form = ["additionalProperties", "required", "type at", "minItems", "pattern", "bad_query", "Properties at"];
        assert!(!form.iter().any(|f| error.message.contains(f)), "{:?}: {}", case["name"], error.message);
    }
}
