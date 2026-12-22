//! Elements, selections and frames on the composed host: what is refused, what a project still
//! knows when it is opened again, and what is large.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]

mod common;

use common::*;
use fid_bus::policy::fs::Roots;
use fid_bus_api::PortKind;
use fid_canon::CValue;
use fid_compose::ProjectRef;
use fid_store::OpenMode;
use fid_surface::{Envelope, Outcome};
use std::path::{Path, PathBuf};

fn s(t: &str) -> CValue {
    CValue::Str(t.into())
}

fn nums(list: impl IntoIterator<Item = u64>) -> CValue {
    CValue::Arr(list.into_iter().map(|n| CValue::Num(n as f64)).collect())
}

fn fresh(name: &str) -> PathBuf {
    let base = temp_dir(name);
    new_project(&base);
    std::fs::create_dir(base.join("in")).unwrap();
    base
}

fn open(base: &Path, mode: OpenMode) -> Track {
    let root = |id: &str, kind: &str, path: &Path| {
        obj(&[("id", s(id)), ("kind", s(kind)), ("path", s(path.to_str().unwrap()))])
    };
    let list = vec![root("work", "export", base), root("in", "import", &base.join("in"))];
    let mut h = host(plain_host(), PortKind::Cli, Roots::from_value(&CValue::Arr(list)).unwrap());
    h.open_project(ProjectRef::Handle("root:work/p".into()), mode).unwrap();
    tracker(h.into_transport())
}

fn ok(t: &mut Track, command: &str, params: &[(&str, CValue)]) -> CValue {
    let e = send(t, &format!("{command}@1"), obj(params));
    assert!(e.error.is_none(), "{command}: {:?}", e.error);
    e.result.unwrap()
}

fn no(t: &mut Track, command: &str, params: &[(&str, CValue)]) -> String {
    let e: Envelope = send(t, &format!("{command}@1"), obj(params));
    assert_eq!(e.outcome, Outcome::Failed, "{command}: {e:?}");
    let error = e.error.unwrap();
    assert_ne!(error.code, fid_surface::ErrorCode::InternalError, "{command}: {error:?}");
    error.message
}

fn id(v: &CValue, key: &str) -> String {
    text_at(v, &[key]).unwrap_or_else(|| panic!("{key}: {v:?}"))
}

fn at(x: &str, unit: &str) -> CValue {
    let len = |t: &str, u: &str| obj(&[("text", s(t)), ("unit", s(u))]);
    CValue::Arr(vec![len(x, unit), len("0", "m"), len("0", "m")])
}

fn frame(t: &mut Track, name: &str, parent: &str, x: &str) -> String {
    let made = ok(t, "geo.create_frame", &[("name", s(name)), ("parent", s(parent)), ("translation", at(x, "mm"))]);
    id(&made, "id")
}

fn points(t: &mut Track, n: u64) -> String {
    let rows = (0..n).map(|i| CValue::Arr(vec![CValue::Num(i as f64), CValue::Num(0.0), CValue::Num(0.0)])).collect();
    id(&ok(t, "geo.create_point_set", &[("name", s("P")), ("points", CValue::Arr(rows))]), "element")
}

/// The refusals of the frame commands; none leaves an entry.
#[test]
fn frame_refusals_say_why_and_write_nothing() {
    let base = fresh("geo-refusals");
    let mut t = open(&base, OpenMode::Write);
    let table = frame(&mut t, "table", "world", "1");
    let fixture = frame(&mut t, "fixture", "table", "2");
    let element = points(&mut t, 3);
    let before = journal_headers(&base.join("p")).len();
    let zero = || at("0", "mm");
    let mut create = |more: &[(&str, CValue)]| {
        let mut params = vec![("parent", s("world"))];
        params.extend(more.iter().cloned());
        no(&mut t, "geo.create_frame", &params)
    };
    let euler = |angles: &str| obj(&[("kind", s("euler")), ("angles", s(angles))]);
    for (name, more, why) in [
        ("a", vec![("translation", zero()), ("rotation", euler("ZYX:0,0,90"))], "no unit"),
        // The advice can be typed, and a number that only rounds to zero is not zero.
        ("a", vec![("translation", zero()), ("rotation", euler("ZYX:.5,0,0"))], "Say the unit: 90deg"),
        ("a", vec![("translation", zero()), ("rotation", euler("ZYX:1e-400,0,0"))], "Say the unit"),
        ("a", vec![("translation", zero()), ("rotation", euler("ZYX:0-0,0,0"))], "bad_quantity"),
        ("a", vec![("translation", zero()), ("rotation", euler("ZYX:0e,0.0.0,--0"))], "bad_quantity"),
        ("a", vec![("translation", zero()), ("rotation", euler("ZYX:0+-.,0,0"))], "bad_quantity"),
        ("a", vec![("translation", zero()), ("rotation", euler("ZYX:nan,0,0"))], "bad_quantity"),
        ("a", vec![("translation", zero()), ("rotation", euler("ZZZ:0,0,0"))], "euler"),
        ("a", vec![("translation", at("1", "deg"))], "bad_quantity"),
        ("a", vec![("translation", at("1,5", "mm"))], "bad_quantity"),
        ("a", vec![("translation", zero()), ("scale", s("0"))], "bad scale"),
        ("a", vec![("translation", zero()), ("scale", s("nan"))], "bad scale"),
        ("table", vec![("translation", zero())], "duplicate frame name"),
        ("World", vec![("translation", zero())], "bad frame name"),
        ("", vec![("translation", zero())], "bad frame name"),
        ("a\u{202e}b", vec![("translation", zero())], "bad frame name"),
        (element.as_str(), vec![("translation", zero())], "bad frame name"),
        (&"x".repeat(5000), vec![("translation", zero())], "bad frame name"),
    ] {
        let mut params = more;
        params.push(("name", s(name)));
        let message = create(&params);
        assert!(message.contains(why), "{name:?} {why}: {message}");
    }
    let skewed = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.1], [0.0, 0.0, 1.0]];
    let rows = skewed.iter().map(|r| CValue::Arr(r.iter().map(|x| CValue::Num(*x)).collect())).collect();
    let skewed = obj(&[("kind", s("matrix")), ("rows", CValue::Arr(rows))]);
    assert!(create(&[("name", s("a")), ("translation", zero()), ("rotation", skewed)]).contains("not_orthonormal"));

    let into_itself = [("frame", s("table")), ("parent", s("fixture")), ("translation", zero())];
    assert!(no(&mut t, "geo.set_transform", &into_itself).contains("cycle"));
    assert!(no(&mut t, "geo.set_transform", &[("frame", s("nope")), ("translation", zero())]).contains("unknown_frame"));
    let message = no(&mut t, "geo.delete_frame", &[("frame", s("table"))]);
    assert!(message.contains("frame_in_use") && message.contains(&fixture), "{message}");
    assert!(no(&mut t, "geo.delete_frame", &[("frame", s("world"))]).contains("frame_in_use"));
    assert!(no(&mut t, "geo.apply_transform", &[("element", s(&table)), ("to", s("table"))]).contains("not_geometry"));
    assert!(no(&mut t, "geo.apply_transform", &[("element", s(&element)), ("to", s("nope"))]).contains("unknown_frame"));
    assert_eq!(journal_headers(&base.join("p")).len(), before);
    ok(&mut t, "geo.delete_frame", &[("frame", s("fixture"))]);
    assert!(no(&mut t, "geo.delete_frame", &[("frame", s(&fixture))]).contains("unknown_frame"));
    ok(&mut t, "geo.delete_frame", &[("frame", s(&table))]);
    // Undo brings a deleted frame back.
    ok(&mut t, "journal.undo", &[]);
    ok(&mut t, "geo.resolve_transform", &[("from", s("table")), ("to", s("world"))]);
}

/// Every state is the same in a later session, one that only reads included.
#[test]
fn a_project_opened_again_knows_it_all() {
    let base = fresh("geo-reopen");
    let mut t = open(&base, OpenMode::Write);
    let element = points(&mut t, 10);
    frame(&mut t, "a", "world", "1");
    let moved = id(&ok(&mut t, "geo.apply_transform", &[("element", s(&element)), ("to", s("a"))]), "id");
    let selection = ok(&mut t, "geo.create_selection", &[("target", s(&moved)), ("indices", nums([9, 0, 1, 2, 2]))]);
    let selection = id(&selection, "id");
    let read = |t: &mut Track| {
        [
            ok(t, "geo.describe_element", &[("element", s(&moved))]),
            ok(t, "geo.describe_selection", &[("selection", s(&selection))]),
            ok(t, "geo.resolve_transform", &[("from", s("world")), ("to", s("a"))]),
            ok(t, "project.describe_element", &[("id", s(&moved))]),
        ]
    };
    let known = read(&mut t);
    drop(t);
    for mode in [OpenMode::Read, OpenMode::Write] {
        assert_eq!(read(&mut open(&base, mode)), known, "{mode:?}");
    }
    let message = no(
        &mut open(&base, OpenMode::Read),
        "geo.create_selection",
        &[("target", s(&element)), ("indices", nums([1]))],
    );
    assert!(message.contains("read-only"), "{message}");

    // The frame moves away and back: the element that was right is right again, under its ID.
    let mut t = open(&base, OpenMode::Write);
    let there = |t: &mut Track, x: &str| ok(t, "geo.set_transform", &[("frame", s("a")), ("translation", at(x, "mm"))]);
    there(&mut t, "2");
    there(&mut t, "1");
    assert!(no(&mut t, "geo.describe_element", &[("element", s(&moved))]).contains("no current value"));
    let again = ok(&mut t, "geo.apply_transform", &[("element", s(&element)), ("to", s("a"))]);
    assert_eq!(id(&again, "id"), moved);
    assert_eq!(read(&mut t), known);
    drop(t);
    assert_eq!(read(&mut open(&base, OpenMode::Read)), known);

    // A dry run names what it would make and makes nothing.
    let mut t = open(&base, OpenMode::Write);
    let entries = journal_headers(&base.join("p")).len();
    ok(&mut t, "journal.verify_chain", &[]);
    assert_eq!(journal_headers(&base.join("p")).len(), entries);
}

/// A removed stage keeps its data and does not stand in the way of a frame.
#[test]
fn a_frame_moves_after_a_stage_was_removed() {
    let base = fresh("geo-stages");
    let mut t = open(&base, OpenMode::Write);
    let mut make = |command: &str, key: &str, params: &[(&str, CValue)]| id(&ok(&mut t, command, params), key);
    let part = make("project.create_part", "part", &[("label", s("P"))]);
    let revision = make("project.create_revision", "revision", &[("part", s(&part)), ("label", s("A"))]);
    let plan = make("project.create_plan", "plan", &[("revision", s(&revision))]);
    let run = make("project.create_run", "run", &[("plan", s(&plan)), ("revision", s(&revision))]);
    let one = make("project.add_stage", "stage", &[("run", s(&run)), ("label", s("1"))]);
    let two = make("project.add_stage", "stage", &[("run", s(&run)), ("label", s("2"))]);
    ok(&mut t, "project.set_active_stage", &[("stage", s(&one))]);
    let element = points(&mut t, 4);
    frame(&mut t, "a", "world", "1");
    let moved = id(&ok(&mut t, "geo.apply_transform", &[("element", s(&element)), ("to", s("a"))]), "id");
    ok(&mut t, "project.set_active_stage", &[("stage", s(&two))]);
    assert!(no(&mut t, "geo.describe_element", &[("element", s(&moved))]).contains("no current value"));
    ok(&mut t, "project.remove_stage", &[("stage", s(&one))]);
    ok(&mut t, "geo.set_transform", &[("frame", s("a")), ("translation", at("2", "mm"))]);
    drop(t);
    open(&base, OpenMode::Read);
}

/// REQ-GEO.SEL.CMD-005 at its limit, and a project with the largest selection still opens and
/// verifies.
#[test]
fn a_selection_of_a_million_indexes_is_kept() {
    let base = fresh("geo-million");
    let mut t = open(&base, OpenMode::Write);
    let element = points(&mut t, 10_000);
    let many = |n: u64| nums((0..n).map(|i| i % 10_000));
    let made = ok(&mut t, "geo.create_selection", &[("target", s(&element)), ("indices", many(1_000_000))]);
    let CValue::Obj(o) = &made else { panic!() };
    assert_eq!(o["count"], CValue::Num(10_000.0));
    let odd = ok(
        &mut t,
        "geo.create_selection",
        &[("target", s(&element)), ("indices", nums((0..10_000).filter(|i| i % 2 == 1)))],
    );
    let params = [("target", s(&element)), ("indices", many(1_000_001))];
    no(&mut t, "geo.create_selection", &params);
    drop(t);
    let mut t = open(&base, OpenMode::Read);
    let read = ok(&mut t, "geo.describe_selection", &[("selection", s(&id(&odd, "id")))]);
    let CValue::Obj(o) = &read else { panic!() };
    assert_eq!((&o["count"], &o["ranges_count"]), (&CValue::Num(5000.0), &CValue::Num(5000.0)));
    ok(&mut t, "journal.verify_chain", &[]);
}

/// A point set in a frame of its own is not taken for one in world: the viewer, the fits and a
/// visible lasso either leave it out or refuse it. Back in world it is an ordinary one.
#[test]
fn what_is_in_another_frame_is_not_mixed_with_world() {
    let base = fresh("geo-mixed");
    let mut t = open(&base, OpenMode::Write);
    let rows = fid_canon::parse(b"[[0,0,0],[0.1,0,0],[0.1,0.05,0],[0,0.05,0]]").unwrap();
    let element = id(&ok(&mut t, "geo.create_point_set", &[("name", s("P")), ("points", rows)]), "element");
    let fit = |t: &mut Track, of: &str| {
        send(t, "fit.ls_plane@1", obj(&[("name", s("F")), ("element", s(of))])).error.map(|e| (e.code, e.message))
    };
    let pick = |t: &mut Track| {
        let polygon = fid_canon::parse(b"[[0,0],[1,0],[1,1]]").unwrap();
        let e =
            send(t, "view.resolve_lasso@1", obj(&[("view", s("main")), ("polygon", polygon), ("mode", s("through"))]));
        format!("{:?} {:?}", e.outcome, e.error)
    };
    let before = pick(&mut t);
    assert!(before.starts_with("Computed"), "{before}");
    frame(&mut t, "a", "world", "1");
    let apply = |t: &mut Track, of: &str, to: &str| {
        id(&ok(t, "geo.apply_transform", &[("element", s(of)), ("to", s(to))]), "id")
    };
    let moved = apply(&mut t, &element, "a");
    assert_eq!(pick(&mut t), before);
    let (code, message) = fit(&mut t, &moved).unwrap();
    assert_eq!(code, fid_surface::ErrorCode::ValidationError, "{message}");
    let back = apply(&mut t, &moved, "world");
    assert_eq!(fit(&mut t, &back), None);

    // Another frame does not make another element of the same transform.
    frame(&mut t, "other", "world", "7");
    assert_eq!(apply(&mut t, &element, "a"), moved);

    let camera = fid_canon::parse(
        br#"{"projection":"ortho","height":1,"aspect":1,"near":0.001,"far":10,"viewport":[100,100],
            "view_r":[[1,0,0],[0,1,0],[0,0,1]],"view_t":[0,0,-1]}"#,
    )
    .unwrap();
    let lasso = |with: &[&String]| {
        let pixels = fid_canon::parse(b"[[0,0],[100,0],[100,100],[0,100]]").unwrap();
        obj(&[("occluders", CValue::Arr(with.iter().map(|i| s(i)).collect())), ("pixels", pixels)])
    };
    let mut visible = |with: &[&String]| {
        let params =
            [("target", s(&moved)), ("camera", camera.clone()), ("lasso", lasso(with)), ("mode", s("visible"))];
        send(&mut t, "geo.resolve_selection@1", obj(&params)).error.map(|e| e.message)
    };
    assert_eq!(visible(&[&moved]), None);
    assert!(visible(&[&moved, &element]).unwrap().contains("frame_mismatch"));

    // GEO.SEL.CMD AC-4: what was selected on is not current any more.
    let chosen = ok(&mut t, "geo.create_selection", &[("target", s(&moved)), ("indices", nums([1]))]);
    let chosen = s(&id(&chosen, "id"));
    ok(&mut t, "geo.set_transform", &[("frame", s("a")), ("translation", at("2", "mm"))]);
    let entries = journal_headers(&base.join("p")).len();
    let invert = [("a", chosen.clone()), ("op", s("invert"))];
    assert!(no(&mut t, "geo.combine_selection", &invert).contains("stale_selection"));
    assert!(no(&mut t, "geo.grow_selection", &[("selection", chosen), ("rings", CValue::Num(1.0))])
        .contains("stale_selection"));
    assert_eq!(journal_headers(&base.join("p")).len(), entries);
}

/// GEO.INDEX.CMD on the host: the index is kept for the next call, a selection of an element that
/// has changed gives no points, and an answer that is too large for the way back is refused.
#[test]
fn indexes_are_kept_and_large_answers_are_refused() {
    let base = fresh("index-host");
    let mut t = open(&base, OpenMode::Write);
    let element = points(&mut t, 5000);
    let build = [("element", s(&element)), ("kind", s("point"))];
    let hit = |v: CValue| matches!(v, CValue::Obj(o) if o["hit"] == CValue::Bool(true));
    assert!(!hit(ok(&mut t, "geo.build_index", &build)));
    assert!(hit(ok(&mut t, "geo.build_index", &build)));

    let far = |count: usize| {
        let queries = CValue::Arr(vec![CValue::Arr(vec![CValue::Num(0.123_456_789_012_345_6); 3]); count]);
        [("element", s(&element)), ("points", queries), ("radius", s("10000m"))]
    };
    let CValue::Obj(all) = ok(&mut t, "geo.query_radius", &far(40)) else { panic!() };
    let CValue::Arr(rows) = &all["results"] else { panic!() };
    assert!(rows.len() == 40 && rows.iter().all(|r| matches!(r, CValue::Arr(hits) if hits.len() == 5000)));
    assert_eq!(all["truncated"], CValue::Bool(false));
    // More come in several answers, a million at most.
    let (mut start, mut seen, mut answers) = (0.0, vec![0usize; 210], 0);
    let (mut indexes, mut state) = (Vec::new(), None);
    loop {
        let mut ask = far(210).to_vec();
        ask.push(("start", CValue::Num(start)));
        ask.extend(state.clone().map(|state| ("state", state)));
        let CValue::Obj(o) = ok(&mut t, "geo.query_radius", &ask) else { panic!() };
        let CValue::Arr(rows) = &o["results"] else { panic!() };
        for (row, seen) in rows.iter().zip(&mut seen) {
            let CValue::Arr(hits) = row else { panic!() };
            *seen += hits.len();
            indexes
                .extend(hits.iter().map(|h| id(&CValue::Obj([("i".to_string(), s(&format!("{h:?}")))].into()), "i")));
        }
        answers += 1;
        assert_eq!(o["truncated"], CValue::Bool(true));
        match o.get("next") {
            Some(CValue::Num(next)) => (start, state) = (*next, Some(o["state"].clone())),
            _ => break,
        }
        assert!(state.is_some());
    }
    assert_eq!((answers, seen.iter().sum::<usize>(), seen[0], seen[199]), (5, 1_000_000, 5000, 5000));
    // All queries are the same point, so together the parts are one row again and again, in one order.
    let row = &indexes[..5000];
    assert!(indexes.chunks(5000).all(|r| r == row));
    assert_eq!(row.iter().collect::<std::collections::BTreeSet<_>>().len(), 5000);

    let many = CValue::Arr(vec![CValue::Arr(vec![CValue::Num(0.0); 3]); 10_001]);
    let refusal = no(&mut t, "geo.query_knn", &[("element", s(&element)), ("k", CValue::Num(1.0)), ("points", many)]);
    assert!(refusal.contains("too_many_queries"), "{refusal}");

    // A selection on what was placed in a frame that has moved gives no points.
    let part = frame(&mut t, "part", "world", "1");
    let placed = id(&ok(&mut t, "geo.apply_transform", &[("element", s(&element)), ("to", s("part"))]), "id");
    let chosen = [("domain", s("points")), ("indices", nums([1, 2])), ("target", s(&placed))];
    let chosen = id(&ok(&mut t, "geo.create_selection", &chosen), "id");
    let by = |element: &str| [("element", s(element)), ("k", CValue::Num(1.0)), ("selection", s(&chosen))];
    ok(&mut t, "geo.query_knn", &by(&placed));
    assert!(no(&mut t, "geo.query_knn", &by(&element)).contains("frame_mismatch"));
    ok(&mut t, "geo.set_transform", &[("frame", s(&part)), ("translation", at("2", "mm"))]);
    assert!(no(&mut t, "geo.query_knn", &by(&element)).contains("stale_selection"));
}

/// GEO.INDEX.CMD AC-2: an answer in parts goes on only while it would still be the same answer.
#[test]
fn the_parts_of_an_answer_belong_together() {
    let base = fresh("index-parts");
    let mut t = open(&base, OpenMode::Write);
    let element = points(&mut t, 5000);
    let part = frame(&mut t, "part", "world", "1");
    let placed = id(&ok(&mut t, "geo.apply_transform", &[("element", s(&element)), ("to", s("part"))]), "id");
    let origin = CValue::Arr(vec![CValue::Arr(vec![CValue::Num(0.0); 3]); 50]);
    let ask = |radius: &str, more: &[(&'static str, CValue)]| {
        let ask = [("element", s(&placed)), ("points", origin.clone()), ("radius", s(radius))];
        [&ask[..], more].concat()
    };
    let first = ok(&mut t, "geo.query_radius", &ask("10000m", &[]));
    let CValue::Obj(first) = first else { panic!() };
    let on = [("start", first["next"].clone()), ("state", first["state"].clone())];
    ok(&mut t, "geo.query_radius", &ask("10000m", &on));
    // An answer in one part has neither.
    let CValue::Obj(short) = ok(&mut t, "geo.query_radius", &ask("0m", &[])) else { panic!() };
    assert!(!short.contains_key("next") && !short.contains_key("state"));

    let refused =
        |t: &mut Track, radius: &str, more: &[(&'static str, CValue)]| no(t, "geo.query_radius", &ask(radius, more));
    assert!(refused(&mut t, "10000m", &on[..1]).contains("needs the state"));
    assert!(refused(&mut t, "9000m", &on).contains("changed_between_pages"));
    let shown = |t: &mut Track| ok(t, "project.show_value", &[("id", s(&placed))]);
    let null = |v: &CValue| matches!(v, CValue::Obj(o) if o.get("metres_per_unit") == Some(&CValue::Null));
    assert!(!null(&shown(&mut t)));
    // Another scale of the frame would make every distance another one: the element is outdated with it.
    ok(&mut t, "geo.set_transform", &[("frame", s(&part)), ("scale", s("2")), ("translation", at("1", "mm"))]);
    let refusal = refused(&mut t, "10000m", &on);
    assert!(refusal.contains("no current value"), "{refusal}");
    // The old points were not made with the new scale, and the answer does not say they were.
    assert!(null(&shown(&mut t)));
}

/// A length is never read as an angle, and what is not zero is not shown as zero.
#[test]
fn units_of_two_kinds_are_not_converted() {
    let base = fresh("units-kind");
    let mut t = open(&base, OpenMode::Write);
    let convert = |text: &str, unit: &str, to: &str| [("text", s(text)), ("unit", s(unit)), ("to_unit", s(to))];
    for (text, unit, to) in [("25.4", "mm", "deg"), ("90", "deg", "mm"), ("1", "rad", "m"), ("1", "m", "rad")] {
        let refusal = no(&mut t, "geo.convert_units", &convert(text, unit, to));
        assert!(
            refusal.contains("bad_quantity") && refusal.contains("length") && refusal.contains("angle"),
            "{refusal}"
        );
    }
    let shown = |t: &mut Track, text: &str, unit: &str, to: &str| {
        let made = ok(t, "geo.convert_units", &convert(text, unit, to));
        let of = |k: &str| id(&made, k);
        (of("formatted"), of("to_unit"), of("si_unit"))
    };
    let three = |a: &str, b: &str, c: &str| (a.to_string(), b.to_string(), c.to_string());
    assert_eq!(shown(&mut t, "1", "in", "mm"), three("25.400000", "mm", "m"));
    assert_eq!(shown(&mut t, "0.1", "um", "m"), three("0.0000001", "m", "m"));
    assert_eq!(shown(&mut t, "0.1234", "um", "m"), three("0.0000001234", "m", "m"));
    assert_eq!(shown(&mut t, "1.49", "um", "m"), three("0.00000149", "m", "m"));
    assert_eq!(shown(&mut t, "1", "in", "m"), three("0.025400", "m", "m"));
    assert_eq!(shown(&mut t, "0", "um", "m"), three("0.000000", "m", "m"));
    assert_eq!(shown(&mut t, "180", "deg", "rad").2, "rad");
    // Too small for any number of digits there is.
    assert!(no(&mut t, "geo.convert_units", &convert("1e-300", "m", "m")).contains("bad_quantity"));
}

/// What somebody types or reads as a length is one of the part, also where the frame has a scale.
#[test]
fn lengths_in_a_scaled_frame_are_those_of_the_part() {
    let base = fresh("units-scale");
    let mut t = open(&base, OpenMode::Write);
    let results = fid_compose::workspace_tree().unwrap().results;
    // Eleven points, 1 mm apart, on the x axis.
    let rows =
        (0..11).map(|i| CValue::Arr(vec![CValue::Num(f64::from(i) * 0.001), CValue::Num(0.0), CValue::Num(0.0)]));
    let given = [("name", s("P")), ("points", CValue::Arr(rows.collect()))];
    let element = id(&ok(&mut t, "geo.create_point_set", &given), "element");
    let scaled = |t: &mut Track, name: &str, parent: &str, scale: &str| {
        let made = [("name", s(name)), ("parent", s(parent)), ("scale", s(scale)), ("translation", at("0", "mm"))];
        ok(t, "geo.create_frame", &made);
    };
    scaled(&mut t, "small", "world", "0.001");
    scaled(&mut t, "inch", "world", "25.4");
    scaled(&mut t, "chain", "small", "25.4");
    let num = |v: &CValue| if let CValue::Num(n) = v { *n } else { panic!("{v:?}") };
    let get = |v: &CValue, k: &str| if let CValue::Obj(o) = v { o[k].clone() } else { panic!("{v:?}") };
    let first = |v: CValue| if let CValue::Arr(a) = v { a } else { panic!("{v:?}") };
    let near = |a: f64, b: f64| assert!((a - b).abs() < 1e-12, "{a} instead of {b}");
    for frame in ["world", "small", "inch", "chain"] {
        let placed = match frame {
            "world" => element.clone(),
            _ => id(&ok(&mut t, "geo.apply_transform", &[("element", s(&element)), ("to", s(frame))]), "id"),
        };
        let aabb = get(&ok(&mut t, "geo.describe_element", &[("element", s(&placed))]), "aabb");
        near(num(&first(get(&aabb, "max"))[0]), 0.01);
        // The stored coordinates come back as they are, with their scale, and a person reads the part.
        let shown = ok(&mut t, "project.show_value", &[("id", s(&placed))]);
        let scale = text_at(&shown, &["metres_per_unit"]).map(|m| m.parse::<f64>().unwrap());
        assert_eq!(scale.is_none(), frame == "world");
        let points = first(get(&get(&shown, "value"), "points"));
        near(num(&first(points[10].clone())[0]) * scale.unwrap_or(1.0), 0.01);
        let schema = results.get("project.show_value@1");
        let read = fid_cli::units::readable(&shown, schema, fid_cli::units::Units::default());
        let CValue::Str(last) = &first(get(&get(&read, "value"), "points"))[10] else { panic!("{read:?}") };
        let (x, rest) = last.trim_start_matches('[').split_once(',').unwrap();
        assert!((x.parse::<f64>().unwrap() - 10.0).abs() < 1e-9 && rest == " 0, 0] mm", "{frame}: {last}");

        // 2.5 mm around the first point: 0, 1 and 2 mm.
        let one = [("domain", s("points")), ("indices", nums([0])), ("target", s(&placed))];
        let one = id(&ok(&mut t, "geo.create_selection", &one), "id");
        let radius = obj(&[("text", s("2.5")), ("unit", s("mm"))]);
        let grown = ok(&mut t, "geo.grow_selection", &[("radius", radius), ("selection", s(&one))]);
        assert_eq!(num(&get(&grown, "count")), 3.0, "{frame}");

        let at = |x: f64| CValue::Arr(vec![CValue::Num(x), CValue::Num(0.0), CValue::Num(0.0)]);
        let asked = [("element", s(&placed)), ("points", CValue::Arr(vec![at(0.0041)])), ("radius", s("1.5mm"))];
        let hits = first(first(get(&ok(&mut t, "geo.query_radius", &asked), "results"))[0].clone());
        assert_eq!(hits.iter().map(|h| num(&get(h, "index"))).collect::<Vec<_>>(), [4.0, 5.0, 3.0], "{frame}");
        near(num(&get(&hits[1], "distance_m")), 0.0009);
        let near_two = [("element", s(&placed)), ("k", CValue::Num(2.0)), ("selection", s(&one))];
        let hits = first(first(get(&ok(&mut t, "geo.query_knn", &near_two), "results"))[0].clone());
        near(num(&get(&hits[1], "distance_m")), 0.001);
        let boxed = [("element", s(&placed)), ("max", at(0.0061)), ("min", at(0.0039))];
        let hits = first(first(get(&ok(&mut t, "geo.query_box", &boxed), "results"))[0].clone());
        assert_eq!(hits.len(), 3, "{frame}");
    }
}

/// A scale far from 1 is still said, in digits that fit.
#[test]
fn a_value_in_a_very_small_or_large_frame_is_shown() {
    let base = fresh("scale-far");
    let mut t = open(&base, OpenMode::Write);
    let element = points(&mut t, 2);
    for scale in ["1.2345678901234567e-16", "1e25"] {
        let made = [("name", s(scale)), ("parent", s("world")), ("scale", s(scale)), ("translation", at("0", "mm"))];
        let frame = id(&ok(&mut t, "geo.create_frame", &made), "id");
        let placed = id(&ok(&mut t, "geo.apply_transform", &[("element", s(&element)), ("to", s(&frame))]), "id");
        let said = id(&ok(&mut t, "project.show_value", &[("id", s(&placed))]), "metres_per_unit");
        assert_eq!(said.parse::<f64>().unwrap(), scale.parse::<f64>().unwrap());
    }
}

/// What is typed for the place of a frame is a length of the part too, and a point on the edge of a box
/// is in it, whatever the scale.
#[test]
fn places_and_edges_in_a_scaled_frame() {
    let base = fresh("scale-place");
    let mut t = open(&base, OpenMode::Write);
    let made = |t: &mut Track, name: &str, parent: &str, scale: &str, x: &str| {
        let made = [("name", s(name)), ("parent", s(parent)), ("scale", s(scale)), ("translation", at(x, "mm"))];
        id(&ok(t, "geo.create_frame", &made), "id")
    };
    made(&mut t, "moved", "world", "0.001", "10");
    let child = made(&mut t, "child", "moved", "1", "10");
    made(&mut t, "inch", "world", "25.4", "0");
    let resolve = |t: &mut Track, from: &str, to: &str| {
        let CValue::Obj(o) = ok(t, "geo.resolve_transform", &[("from", s(from)), ("to", s(to))]) else { panic!() };
        let (CValue::Arr(rows), CValue::Str(metres)) = (&o["matrix"], &o["to_metres_per_unit"]) else { panic!() };
        let CValue::Arr(row) = &rows[0] else { panic!() };
        let CValue::Str(x) = &row[3] else { panic!() };
        x.parse::<f64>().unwrap() * metres.parse::<f64>().unwrap()
    };
    let near = |a: f64, b: f64| assert!((a - b).abs() < 1e-12, "{a} instead of {b}");
    near(resolve(&mut t, "child", "world"), 0.02);
    near(resolve(&mut t, "world", "moved"), -0.01);
    ok(&mut t, "geo.set_transform", &[("frame", s(&child)), ("translation", at("5", "mm"))]);
    near(resolve(&mut t, "child", "world"), 0.015);

    let points: Vec<[f64; 3]> =
        (0..100u32).map(|i| [f64::from(i) * 0.0007, f64::from(i * i % 13) * 0.0003, 0.0011]).collect();
    let v = |p: &[f64; 3]| CValue::Arr(p.map(CValue::Num).to_vec());
    let given = [("name", s("P")), ("points", CValue::Arr(points.iter().map(v).collect()))];
    let element = id(&ok(&mut t, "geo.create_point_set", &given), "element");
    let count = |t: &mut Track, element: &str, min: CValue, max: CValue| {
        let CValue::Obj(o) = ok(t, "geo.query_box", &[("element", s(element)), ("max", max), ("min", min)]) else {
            panic!()
        };
        let CValue::Arr(rows) = &o["results"] else { panic!() };
        let CValue::Arr(hits) = &rows[0] else { panic!() };
        hits.len()
    };
    for frame in ["inch", "moved", "child"] {
        let placed = id(&ok(&mut t, "geo.apply_transform", &[("element", s(&element)), ("to", s(frame))]), "id");
        let CValue::Obj(o) = ok(&mut t, "geo.describe_element", &[("element", s(&placed))]) else { panic!() };
        let CValue::Obj(aabb) = &o["aabb"] else { panic!() };
        assert_eq!(count(&mut t, &placed, aabb["min"].clone(), aabb["max"].clone()), 100, "{frame}");
        if frame == "inch" {
            for p in &points {
                assert_eq!(count(&mut t, &placed, v(p), v(p)), 1, "{p:?}");
            }
        }
    }
}
