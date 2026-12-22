//! `GEO.TYPES.REG`, `GEO.SEL.CMD` and `GEO.FRAME.CMD` with the real `fid` program: every call is a
//! process of its own on a project on disk. Expected values come from the geometry libraries and
//! the independent fixtures, not from the program.
#![cfg(target_os = "linux")]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]

mod common;
mod computer;

use common::text_at;
use computer::Computer;
use fid_canon::CValue;
use fid_geo_frame::{FrameId, Rigid};
use fid_geo_types::{digest, FrameRef, GeometryElement, PointSet};
use fid_surface::ErrorCode;
use std::path::PathBuf;

fn fixture(path: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../fixtures").join(path)
}

fn hexf(s: &str) -> f64 {
    f64::from_bits(u64::from_str_radix(s, 16).unwrap())
}

fn small() -> Vec<[f64; 3]> {
    let text = std::fs::read_to_string(fixture("geo/types/pointset_small.txt")).unwrap();
    let rows = text.lines().filter_map(|l| l.strip_prefix("p "));
    rows.map(|r| r.split_whitespace().skip(1).map(hexf).collect::<Vec<_>>().try_into().unwrap()).collect()
}

fn set_of(points: &[[f64; 3]], frame: FrameRef) -> GeometryElement {
    GeometryElement::PointSet(PointSet::from_points(frame, points).unwrap())
}

const WORLD: FrameRef = FrameRef::from_bytes(FrameId::WORLD.to_bytes());

fn get<'v>(v: &'v CValue, key: &str) -> &'v CValue {
    let CValue::Obj(o) = v else { panic!("{v:?}") };
    o.get(key).unwrap_or_else(|| panic!("{key}: {v:?}"))
}

fn text(v: &CValue, key: &str) -> String {
    text_at(v, &[key]).unwrap_or_else(|| panic!("{key}: {v:?}"))
}

fn num(v: &CValue, key: &str) -> f64 {
    let CValue::Num(n) = get(v, key) else { panic!("{key}: {v:?}") };
    *n
}

/// The points in metres, as a user types them.
fn coordinates(points: &[[f64; 3]]) -> String {
    points.iter().map(|[x, y, z]| format!("{x} {y} {z}")).collect::<Vec<_>>().join(";")
}

fn make_points(pc: &Computer, name: &str, points: &[[f64; 3]]) -> String {
    let coordinates = coordinates(points);
    text(&pc.run(&["geo", "create-point-set", "--name", name, "--unit", "m", "--coordinates", &coordinates]), "element")
}

/// GEO.TYPES.REG AC-1, AC-2 and AC-3.
#[test]
fn elements_are_described() {
    let pc = Computer::with_project("geo-describe");
    let points = small();
    let id = make_points(&pc, "Scan", &points);

    let described = pc.run(&["geo", "describe-element", &id]);
    let expected = set_of(&points, WORLD);
    assert_eq!(text(&described, "kind"), "PointSet");
    assert_eq!(num(&described, "points"), 1000.0);
    assert_eq!(text(&described, "digest"), digest(&expected).to_digest().to_string());
    assert_eq!(text(&described, "origin"), "new");
    let aabb = expected.aabb().unwrap();
    for (key, corner) in [("min", aabb.min()), ("max", aabb.max())] {
        assert_eq!(get(get(&described, "aabb"), key), &CValue::Arr(corner.map(CValue::Num).to_vec()));
    }

    // A file with a mesh of the real importer: a cube of 12 triangles.
    std::fs::copy(fixture("io/mesh/tmf/cube_mm.3mf"), pc.base.join("in/cube.3mf")).unwrap();
    pc.run(&["import", "mesh-3mf", "--source", "root:in/cube.3mf"]);
    let listed = pc.run(&["project", "list-elements"]);
    let CValue::Arr(elements) = get(&listed, "elements") else { panic!("{listed:?}") };
    let cube = elements.iter().map(|e| text(e, "id")).find(|e| *e != id).unwrap();
    let mesh = pc.run(&["geo", "describe-element", &cube]);
    assert_eq!((text(&mesh, "kind").as_str(), num(&mesh, "triangles")), ("Mesh", 12.0));
    assert_eq!(get(get(&mesh, "topology"), "closed"), &CValue::Bool(true));
    assert_eq!(text(&mesh, "origin"), "imported");

    let nowhere = "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa";
    let entries = pc.entries();
    let (code, message) = pc.no(&["geo", "describe-element", nowhere]);
    assert!(
        code == ErrorCode::ValidationError && message.contains("list_elements") && message.contains(nowhere),
        "{code:?} {message}"
    );
    let group = text(&pc.run(&["project", "create-group", "--name", "g"]), "group");
    assert!(pc.no(&["geo", "describe-element", &group]).1.contains("not_geometry"));
    assert_eq!(pc.entries(), entries + 1, "only the group is new");
}

/// GEO.SEL.CMD AC-1 and AC-3.
#[test]
fn points_and_triangles_are_selected_and_combined() {
    let pc = Computer::with_project("geo-select");
    let points = small();
    let id = make_points(&pc, "Scan", &points);
    std::fs::copy(fixture("io/mesh/tmf/cube_mm.3mf"), pc.base.join("in/cube.3mf")).unwrap();
    pc.run(&["import", "mesh-3mf", "--source", "root:in/cube.3mf"]);
    let listed = pc.run(&["project", "list-elements"]);
    let CValue::Arr(elements) = get(&listed, "elements") else { panic!("{listed:?}") };
    let cube = elements.iter().map(|e| text(e, "id")).find(|e| *e != id).unwrap();
    let nowhere = "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa";
    let entries = pc.entries();

    // Select, and combine without changing what is combined.
    let a = pc.run(&["geo", "create-selection", &id, "--indices", "1-10,20"]);
    assert_eq!((num(&a, "count"), num(&a, "ranges_count")), (11.0, 2.0));
    assert_eq!(text(&a, "target"), id);
    assert_eq!(text(&a, "target_digest"), digest(&set_of(&points, WORLD)).to_digest().to_string());
    assert_eq!(pc.entries(), entries + 1, "one entry");
    let b = pc.run(&["geo", "create-selection", &id, "--indices", "5-15"]);
    let (a_id, b_id) = (text(&a, "id"), text(&b, "id"));
    for (op, count) in [("union", 16.0), ("intersection", 6.0), ("difference", 5.0), ("sym_difference", 10.0)] {
        assert_eq!(num(&pc.run(&["geo", "combine-selection", "--op", op, &a_id, &b_id]), "count"), count, "{op}");
    }
    let inverted = pc.run(&["geo", "combine-selection", "--op", "invert", &a_id]);
    assert_eq!(num(&inverted, "count"), 989.0);
    let read = pc.run(&["geo", "describe-selection", &a_id]);
    assert_eq!((num(&read, "count"), text(&read, "digest")), (11.0, text(&a, "digest")));
    assert_eq!(get(&read, "stale"), &CValue::Bool(false));

    // The mesh: grow one triangle by a ring; a selection of one element is not one of another.
    let one = text(&pc.run(&["geo", "create-selection", &cube, "--indices", "0"]), "id");
    let ring = pc.run(&["geo", "grow-selection", &one, "--rings", "1"]);
    assert_eq!((num(&ring, "count"), text(&ring, "domain").as_str()), (4.0, "triangles"));
    let shrunk = pc.run(&["geo", "grow-selection", &text(&ring, "id"), "--rings", "1", "--shrink"]);
    assert_eq!(num(&shrunk, "count"), 1.0);
    let near = pc.run(&["geo", "grow-selection", &a_id, "--radius", "5 mm"]);
    assert!(num(&near, "count") > 11.0);

    // Refusals change nothing.
    let entries = pc.entries();
    assert!(pc.no(&["geo", "combine-selection", "--op", "union", &a_id, &one]).1.contains("element_mismatch"));
    assert!(pc.no(&["geo", "create-selection", &id, "--indices", "1000"]).1.contains("1000"));
    assert!(pc
        .no(&["geo", "create-selection", nowhere, "--indices", "1"])
        .1
        .contains("the project has nothing with the ID"));
    assert!(pc.no(&["geo", "describe-selection", nowhere]).1.contains("not_found"));
    assert_eq!(pc.no(&["geo", "create-selection", &id, "--indices", "9-1"]).0, ErrorCode::UsageError);
    assert_eq!(pc.entries(), entries);

    // Undo takes the last selection away.
    pc.run(&["journal", "undo"]);
    assert!(pc.no(&["geo", "describe-selection", &text(&near, "id")]).1.contains("not_found"));
}

/// GEO.SEL.CMD AC-2: the camera and the lasso from files, against the independent fixture.
#[test]
fn a_lasso_is_resolved_and_only_its_indexes_are_kept() {
    let text_of = std::fs::read_to_string(fixture("geo/sel/lasso_cases/cases.txt")).unwrap();
    // The first case with some of the points inside, but not all.
    let some =
        |l: &&str| l.starts_with("lasso ") && l.contains(" persp ") && l.split('|').nth(2).unwrap().contains("1:3 ");
    let case = text_of.lines().find(some).unwrap();
    let parts: Vec<Vec<&str>> = case.split('|').map(|s| s.split_whitespace().collect()).collect();
    let quoted = |hex: &str| format!(r#""0x{hex}""#);
    let row = |a: &[&str]| format!("[{}]", a.iter().map(|h| quoted(h)).collect::<Vec<_>>().join(","));
    let c = &parts[0];
    assert_eq!(c[3], "persp");
    let camera = format!(
        r#"{{"projection":"perspective","fov_y":{},"aspect":{},"near":{},"far":{},"viewport":[{},{}],"view_r":[{},{},{}],"view_t":{}}}"#,
        quoted(c[6]),
        quoted(c[7]),
        quoted(c[8]),
        quoted(c[9]),
        c[4],
        c[5],
        row(&c[10..13]),
        row(&c[13..16]),
        row(&c[16..19]),
        row(&c[19..22])
    );
    let corners: Vec<String> = parts[1][1..].chunks(2).map(row).collect();
    let pc = Computer::with_project("geo-lasso");
    std::fs::write(pc.base.join("in/cam.json"), &camera).unwrap();
    std::fs::write(pc.base.join("in/poly.json"), format!(r#"{{"pixels":[{}]}}"#, corners.join(","))).unwrap();

    let id = make_points(&pc, "Scan", &small());
    let args = ["geo", "resolve-selection", &id, "--camera", "root:in/cam.json", "--lasso", "root:in/poly.json"];
    let made = pc.run(&args);
    let inside: usize = parts[2]
        .iter()
        .filter_map(|r| r.split_once(':').map(|(a, b)| b.parse::<usize>().unwrap() - a.parse::<usize>().unwrap()))
        .sum();
    assert!(inside > 0, "{:?}", parts[2]);
    assert_eq!(num(&made, "count"), inside as f64);
    // The same call again is the same selection, and a raw path is no file of an agent.
    assert_eq!(pc.run(&args), made);
    let raw = ["geo", "resolve-selection", &id, "--camera", "cam.json", "--lasso", "root:in/poly.json"];
    assert_eq!(pc.no(&raw).0, ErrorCode::UsageError);
    let inline = ["geo", "resolve-selection", &id, "--camera", &camera, "--lasso", "root:in/poly.json"];
    assert_eq!(pc.run(&inline), made);
}

/// GEO.FRAME.CMD AC-1, AC-2, AC-3, with a frame below another and a mesh.
#[test]
fn frames_are_made_moved_and_elements_follow() {
    let pc = Computer::with_project("geo-frames");
    let entries = pc.entries();
    let made = pc.run(&[
        "geo",
        "create-frame",
        "--name",
        "part_a",
        "--parent",
        "world",
        "--translation",
        "10 mm,0 mm,5 mm",
        "--rotation-euler",
        "ZYX:0,0,90deg",
    ]);
    assert_eq!(pc.entries(), entries + 1);
    let CValue::Arr(records) = get(&made, "translation_records") else { panic!("{made:?}") };
    let written: Vec<(String, f64)> =
        records.iter().map(|r| (text(r, "text"), hexf(text(r, "si_hex").trim_start_matches("0x")))).collect();
    assert_eq!(written, [("10".into(), 0.01), ("0".into(), 0.0), ("5".into(), 0.005)]);
    let part_a = text(&made, "id");

    let points = small();
    let id = make_points(&pc, "Scan", &points);
    let moved = pc.run(&["geo", "apply-transform", &id, "--to", "part_a"]);
    let moved_id = text(&moved, "id");
    // ZYX intrinsic with only the last angle: a quarter turn about x. The library gives the matrix.
    let turn = fid_geo_frame::Euler {
        seq: fid_geo_frame::EulerSeq::from_name("ZYX").unwrap(),
        kind: fid_geo_frame::EulerKind::Intrinsic,
        angles: [0.0, 0.0, 90.0_f64.to_radians()],
    };
    let mut tree = fid_geo_frame::FrameTree::new();
    let frame = FrameId::from_bytes(*fid_project::Uuid::parse(&part_a).unwrap().as_bytes());
    tree.insert(fid_geo_frame::Frame {
        id: frame,
        name: "part_a".into(),
        kind: fid_geo_frame::FrameKind::User,
        parent: Some(tree.world()),
        to_parent: fid_geo_frame::Transform::Rigid(Rigid::new(turn.to_matrix().unwrap(), [0.01, 0.0, 0.005]).unwrap()),
    })
    .unwrap();
    let to = tree.resolve(tree.world(), frame).unwrap();
    let expected =
        fid_geo_frame::transform_element(&set_of(&points, WORLD), &to, FrameRef::from_bytes(frame.to_bytes()));
    let expected = digest(&expected.unwrap()).to_digest().to_string();
    assert_eq!(text(&moved, "digest"), expected, "bit for bit");
    let described = pc.run(&["geo", "describe-element", &moved_id]);
    assert_eq!((text(&described, "digest"), text(&described, "frame")), (expected, part_a.clone()));
    assert_eq!(text(&described, "origin"), "derived");
    // It is an element of the project, and selections work on it.
    let selected = pc.run(&["geo", "create-selection", &moved_id, "--indices", "0-4"]);
    let entries = pc.entries();
    assert_eq!(pc.run(&["geo", "apply-transform", &id, "--to", "part_a"]), moved, "the same again");

    // A frame in use stays, and the refusal says what uses it.
    let (_, message) = pc.no(&["geo", "delete-frame", "part_a"]);
    assert!(message.contains("frame_in_use") && message.contains(&moved_id), "{message}");
    assert_eq!(pc.entries(), entries + 1, "the call again is an entry without an event");

    // What was placed in a frame is outdated when that frame moves, and is not used any more.
    let set = pc.run(&["geo", "set-transform", "part_a", "--translation", "11 mm,0 mm,5 mm"]);
    assert_eq!(num(&set, "marked_outdated"), 2.0, "the element and its selection");
    let (code, message) = pc.no(&["geo", "describe-element", &moved_id]);
    assert!(code == ErrorCode::PreconditionFailed && message.contains("no current value"), "{message}");
    let state = pc.run(&["geo", "describe-selection", &text(&selected, "id")]);
    assert_eq!(get(&state, "stale"), &CValue::Bool(true));
    let again = pc.run(&["geo", "apply-transform", &id, "--to", "part_a"]);
    assert_ne!(text(&again, "id"), moved_id);
    // Undo brings it back as it was.
    pc.run(&["journal", "undo", "--steps", "2"]);
    assert_eq!(text(&pc.run(&["geo", "describe-element", &moved_id]), "digest"), text(&moved, "digest"));
}

/// A frame moves with the frame above it, and a mesh keeps its shape on the way.
#[test]
fn a_mesh_follows_the_frame_above_its_own() {
    let pc = Computer::with_project("geo-below");
    let create = |name: &str, parent: &str, at: &str| {
        pc.run(&["geo", "create-frame", "--name", name, "--parent", parent, "--translation", at]);
    };
    create("table", "world", "0 mm,0 mm,1 m");
    create("fixture", "table", "1 in,0 mm,0 mm");
    std::fs::copy(fixture("io/mesh/tmf/two_items_transformed.3mf"), pc.base.join("in/two.3mf")).unwrap();
    pc.run(&["import", "mesh-3mf", "--source", "root:in/two.3mf"]);
    let listed = pc.run(&["project", "list-elements"]);
    let CValue::Arr(elements) = get(&listed, "elements") else { panic!("{listed:?}") };
    let cubes: Vec<String> = elements.iter().map(|e| text(e, "id")).collect();
    assert_eq!(cubes.len(), 2);
    let cube = pc.run(&["geo", "describe-element", &cubes[0]]);
    let seated = pc.run(&["geo", "apply-transform", &cubes[0], "--to", "fixture"]);
    let seated = pc.run(&["geo", "describe-element", &text(&seated, "id")]);
    let corner = |v: &CValue| {
        let CValue::Arr(c) = get(get(v, "aabb"), "min") else { panic!("{v:?}") };
        c.iter().map(|c| if let CValue::Num(n) = c { *n } else { panic!() }).collect::<Vec<_>>()
    };
    for ((new, old), shift) in corner(&seated).iter().zip(corner(&cube)).zip([0.0254, 0.0, 1.0]) {
        assert!((new - (old - shift)).abs() < 1e-15, "{new} {old} {shift}");
    }
    // A mesh in a frame moves on to another one, and back to where it was.
    let back = pc.run(&["geo", "apply-transform", &text(&seated, "id"), "--to", "world"]);
    assert_eq!(num(&pc.run(&["geo", "describe-element", &text(&back, "id")]), "triangles"), 12.0);
    let set = pc.run(&["geo", "set-transform", "table", "--translation", "0 mm,0 mm,2 m"]);
    assert_eq!(num(&set, "marked_outdated"), 2.0);
    assert!(pc.no(&["geo", "describe-element", &text(&seated, "id")]).1.contains("no current value"));
}

/// GEO.FRAME.CMD AC-4 with the independent fixture `tree_7`, and the unit conversion, which needs
/// no project.
#[test]
fn a_transform_between_two_frames_is_that_of_the_fixture() {
    let pc = Computer::with_project("geo-tree7");
    let doc = std::fs::read(fixture("geo/frame/tree_7.json")).unwrap();
    let doc = fid_canon::parse(&doc).unwrap();
    let CValue::Arr(records) = get(&doc, "records") else { panic!() };
    let floats = |r: &CValue, k: &str| text(r, k).split_whitespace().map(hexf).collect::<Vec<_>>();
    let mut units = std::collections::BTreeMap::new();
    for r in records.iter().filter(|r| text(r, "rec") == "frame" && text(r, "name") != "world") {
        let m = floats(r, "r");
        let rows: Vec<String> = m.chunks(3).map(|r| format!("[{},{},{}]", r[0], r[1], r[2])).collect();
        let rotation = format!(r#"{{"kind":"matrix","rows":[{}]}}"#, rows.join(","));
        let own = floats(r, "s")[0];
        let (name, parent, kind) = (text(r, "name"), text(r, "parent"), text(r, "frame_kind"));
        // The fixture has the place in the units of the parent; typed is a length of the part. This is
        // the one that gives the same bits when the program divides it by the scale again.
        let metres = units.get(&parent).copied().unwrap_or(1.0);
        let typed = |t: f64| {
            let about = (t * metres).to_bits();
            let mut near = (0..8u64).flat_map(|i| [about.wrapping_add(i), about.wrapping_sub(i)]).map(f64::from_bits);
            near.find(|x| x / metres == t).unwrap()
        };
        let at = floats(r, "t").iter().map(|t| format!("{} m", typed(*t))).collect::<Vec<_>>().join(",");
        units.insert(name.clone(), own * metres);
        let scale = own.to_string();
        let mut args = vec!["geo", "create-frame", "--name", &name, "--parent", &parent, "--kind", &kind];
        args.extend(["--rotation", &rotation, "--translation", &at]);
        if text(r, "xkind") == "similarity" {
            args.extend(["--scale", &scale]);
        }
        pc.run(&args);
    }
    let entries = pc.entries();
    let got = pc.run(&["geo", "resolve-transform", "--from", "align_1", "--to", "inst_2"]);
    assert_eq!(pc.entries(), entries);
    let pair = |r: &&CValue| text(r, "rec") == "pair" && text(r, "a") == "align_1" && text(r, "b") == "inst_2";
    let want = records.iter().find(pair).unwrap();
    let (r, t, s) = (floats(want, "r"), floats(want, "t"), floats(want, "s")[0]);
    let CValue::Arr(rows) = get(&got, "matrix_hex") else { panic!("{got:?}") };
    for (i, row) in rows.iter().take(3).enumerate() {
        let CValue::Arr(cells) = row else { panic!() };
        for (j, cell) in cells.iter().enumerate() {
            let CValue::Str(cell) = cell else { panic!() };
            let want = if j == 3 { t[i] } else { r[3 * i + j] * s };
            assert_eq!(cell, &format!("0x{:016x}", want.to_bits()), "{i} {j}");
        }
    }
    assert!(pc.no(&["geo", "resolve-transform", "--from", "nope", "--to", "inst_2"]).1.contains("unknown_frame"));

    let convert = ["geo", "convert-units", "--text", "1", "--unit", "in", "--to-unit", "mm", "--digits", "3"];
    let inch = pc.done(None, &convert).1;
    assert_eq!((text(&inch, "si"), text(&inch, "formatted")), ("0.0254".into(), "25.400".into()));
    assert_eq!(pc.run(&convert), inch);
    assert!(pc.refused(None, &["geo", "convert-units", "--text", "1", "--unit", "parsec"]).1.contains("bad_quantity"));
}
