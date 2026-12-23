//! `construct.sample_surface_points@1` and `construct.extract_edge@1` through the real host: on a mesh
//! that the project imported, and on a CAD body that the host loads. Expected values are read off the
//! definitions of a box.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod common;

use common::*;
use fid_bus_api::PortKind;
use fid_canon::CValue::{self, Arr, Bool, Null, Num, Obj, Str};
use fid_compose::{Composition, InProcessHost, ProjectRef};
use fid_geo_cad::{
    body_digest, encode, Body, BodyBuilder, CurveDef, CurveParams, Frame, Sense, SurfaceDef, SurfaceParams,
};
use fid_geo_cmd::{ElementFacts, GeoEntry, OriginKind, TreeEntry};
use fid_geo_types::{Aabb, CadBodyRef, FrameRef, GeometryElement};
use fid_io_mesh::tmf;
use fid_store::OpenMode;
use fid_surface::{Envelope, Outcome};
use std::{collections::BTreeMap, f64::consts::TAU, fs, path::Path, sync::Arc};

const SAMPLE: &str = "construct.sample_surface_points@1";
const EXTRACT: &str = "construct.extract_edge@1";
const PLATE: &str = "01900000-0000-4000-8000-0000000000a1";

fn s(t: &str) -> CValue {
    Str(t.into())
}
fn json(t: &str) -> CValue {
    fid_canon::parse(t.as_bytes()).unwrap()
}
fn get<'v>(v: &'v CValue, path: &[&str]) -> &'v CValue {
    path.iter().fold(v, |v, k| match v {
        Obj(o) => o.get(*k).unwrap_or_else(|| panic!("no {k} in {v:?}")),
        Arr(a) => &a[k.parse::<usize>().unwrap()],
        _ => panic!("no {k}"),
    })
}
fn list(v: &CValue) -> &[CValue] {
    if let Arr(a) = v {
        a
    } else {
        panic!("{v:?}")
    }
}
fn xyz(v: &CValue) -> [f64; 3] {
    let a: Vec<f64> = list(v).iter().map(|x| if let Num(x) = x { *x } else { panic!() }).collect();
    a.try_into().unwrap()
}
fn near(v: &CValue, want: [f64; 3]) {
    let got = xyz(v);
    assert!(got.iter().zip(want).all(|(a, b)| (a - b).abs() <= 1e-15), "{got:?} {want:?}");
}

/// A round plate of radius 40 mm with a square hole, normal +z, in a frame of its own.
fn plate() -> Body {
    let mut b = BodyBuilder::new([0xa1; 16]);
    let frame = Frame { origin: [0.0; 3], axis: [0.0, 0.0, 1.0], ref_dir: [1.0, 0.0, 0.0] };
    let rim = CurveDef::analytic(CurveParams::Circle { frame, radius: 0.04 }).unwrap();
    let v = b.add_vertex([0.04, 0.0, 0.0], None);
    let e = b.add_edge(Some(rim), v, v, [0.0, TAU], Some("rim"));
    let c = b.add_coedge(e, Sense::Same, None, None);
    let outer = b.add_loop(vec![c], true, Some("outer"));
    let p = [[-0.01, -0.01, 0.0], [-0.01, 0.01, 0.0], [0.01, 0.01, 0.0], [0.01, -0.01, 0.0]];
    let d = [[0.0, 1.0, 0.0], [1.0, 0.0, 0.0], [0.0, -1.0, 0.0], [-1.0, 0.0, 0.0]];
    let v: Vec<usize> = p.iter().map(|p| b.add_vertex(*p, None)).collect();
    let co = (0..4)
        .map(|k| {
            let frame = Frame { origin: p[k], axis: [0.0, 0.0, 1.0], ref_dir: d[k] };
            let line = CurveDef::analytic(CurveParams::Line { frame }).unwrap();
            let e = b.add_edge(Some(line), v[k], v[(k + 1) % 4], [0.0, 0.02], Some(&format!("side{k}")));
            b.add_coedge(e, Sense::Same, None, None)
        })
        .collect();
    let hole = b.add_loop(co, false, Some("hole"));
    let s = SurfaceDef::analytic(SurfaceParams::Plane { frame }).unwrap();
    let f = b.add_face(s, Sense::Same, vec![outer, hole], Some("top"));
    b.add_shell(vec![f], false);
    b.build().unwrap()
}

/// The project in `base`, whose host has the plate.
fn open(base: &Path) -> Track {
    let composition = Composition::workspace().unwrap().with_geometry_loader(|_, state| {
        let body = plate();
        let reference = CadBodyRef::new(
            FrameRef::from_bytes([5; 16]),
            *body.id(),
            body_digest(&body),
            Aabb::new([-0.04, -0.04, 0.0], [0.04, 0.04, 0.0]).unwrap(),
        );
        state.source = Arc::new(BTreeMap::from([(body_digest(&body), encode(&body))]));
        let element = GeometryElement::CadBody(reference);
        let facts = ElementFacts::of(&element).unwrap();
        let entry = GeoEntry { element, facts, origin: OriginKind::Imported, source_id: None };
        state.tree.insert(fid_project::Uuid::parse(PLATE).unwrap(), TreeEntry::Geometry(Box::new(entry)));
        Ok(())
    });
    let root =
        |dir: &Path, id: &str, kind: &str| obj(&[("id", s(id)), ("kind", s(kind)), ("path", s(dir.to_str().unwrap()))]);
    let roots = Arr(vec![root(base, "work", "export"), root(&base.join("in"), "src", "import")]);
    let roots = fid_bus::policy::fs::Roots::from_value(&roots).unwrap();
    let mut h = InProcessHost::with_host(plain_host(), PortKind::Cli, roots, composition).unwrap();
    h.open_project(ProjectRef::Handle("root:work/p".into()), OpenMode::Write).unwrap();
    tracker(h.into_transport())
}
fn start(name: &str) -> std::path::PathBuf {
    let base = temp_dir(name);
    new_project(&base);
    fs::create_dir(base.join("in")).unwrap();
    base
}
fn call(t: &mut Track, command: &str, nominal: &str, more: &[(&str, CValue)]) -> Envelope {
    send(t, command, obj(&[&[("name", s("nominal")), ("nominal", s(nominal))], more].concat()))
}
fn made(e: Envelope) -> CValue {
    assert_eq!(e.outcome, Outcome::Committed, "{e:?}");
    e.result.unwrap()
}
fn refused(e: &Envelope) -> String {
    assert!(e.error.is_some() && e.journal_entry_hash.is_none(), "{e:?}");
    format!("{:?}", e.error)
}

/// The points and the edges of a face, and what the element says it was made from.
#[test]
fn a_cad_body_of_the_project() {
    let base = start("nominal-body");
    let mut t = open(&base);
    let r = made(call(
        &mut t,
        SAMPLE,
        PLATE,
        &[
            ("variant", s("project")),
            ("face", s("top")),
            ("locations", json("[[0.02,0.01,0.003],[0.001,0,0.003],[0,0.03,-0.001],[0.05,0,0]]")),
        ],
    ));
    let points = list(get(&r, &["points"]));
    assert_eq!((points.len(), get(&r, &["undefined"])), (4, &Num(2.0)));
    near(get(&points[0], &["c"]), [0.02, 0.01, 0.0]);
    near(get(&points[0], &["n"]), [0.0, 0.0, 1.0]);
    assert_eq!(get(&points[0], &["face", "label"]), &s("top"));
    assert_eq!(points[1], obj(&[("detail", Null), ("reason", s("outside_trim"))]));
    near(get(&points[2], &["c"]), [0.0, 0.03, 0.0]);
    assert_eq!(get(&points[3], &["reason"]), &s("outside_trim"));
    assert_eq!(get(&r, &["algorithm"]), &s("construct.sample_surface_points.project@1.0.0"));
    assert_eq!(get(&r, &["inputs", "0", "element"]), &s(PLATE));
    assert_eq!(get(&r, &["inputs", "0", "digest"]), &s(body_digest(&plate()).as_str()));
    assert_eq!(get(&r, &["frame"]), &s("05050505-0505-0505-0505-050505050505"));

    let r = made(call(
        &mut t,
        SAMPLE,
        PLATE,
        &[("variant", s("uv")), ("face", s("top")), ("uv", json("[[0.02,-0.02],[0,0]]"))],
    ));
    near(get(&r, &["points", "0", "c"]), [0.02, -0.02, 0.0]);
    assert_eq!(get(&r, &["points", "1", "reason"]), &s("outside_trim"));

    let r = made(call(
        &mut t,
        EXTRACT,
        PLATE,
        &[("variant", s("face_loops")), ("face", s("top")), ("chord_tol", Num(1e-6))],
    ));
    let curves = list(get(&r, &["curves"]));
    assert_eq!(curves.len(), 2);
    assert_eq!(
        (get(&curves[0], &["source", "loop", "label"]), get(&curves[0], &["source", "outer"])),
        (&s("outer"), &Bool(true))
    );
    assert_eq!(get(&curves[1], &["source", "loop", "label"]), &s("hole"));
    assert_eq!(list(get(&curves[1], &["points"])).len(), 4);
    assert!(list(get(&curves[0], &["points"])).iter().all(|p| (xyz(p)[0].hypot(xyz(p)[1]) - 0.04).abs() < 1e-15));

    let r = made(call(
        &mut t,
        EXTRACT,
        PLATE,
        &[("variant", s("brep_edge")), ("edge", s("side0")), ("chord_tol", Num(1e-6))],
    ));
    let points = list(get(&r, &["curves", "0", "points"]));
    assert_eq!(points.len(), 2);
    near(&points[0], [-0.01, -0.01, 0.0]);
    near(&points[1], [-0.01, 0.01, 0.0]);

    // A dry run computes the same and journals nothing.
    let params = [
        ("name", s("nominal")),
        ("nominal", s(PLATE)),
        ("variant", s("brep_edge")),
        ("edge", s("side0")),
        ("chord_tol", Num(1e-6)),
    ];
    let id = t
        .submit_dry_run(fid_types::CommandId::parse(EXTRACT).unwrap(), obj(&params), std::time::Duration::from_secs(60))
        .unwrap();
    t.pump(&mut ());
    let dry = t.take(id).unwrap().envelope;
    assert!(dry.error.is_none() && dry.journal_entry_hash.is_none(), "{dry:?}");
    assert_eq!(
        get(&dry.result.unwrap(), &["events", "0", "body", "value", "output_digest"]),
        get(&r, &["output_digest"])
    );

    // One entry for each call, and the project opens again on them: every value is checked anew.
    assert_eq!(journal_headers(&base.join("p")).len(), 4);
    drop(t);
    let mut t = open(&base);
    let again = made(call(
        &mut t,
        EXTRACT,
        PLATE,
        &[("variant", s("brep_edge")), ("edge", s("side0")), ("chord_tol", Num(1e-6))],
    ));
    assert_eq!(get(&again, &["output_digest"]), get(&r, &["output_digest"]));
    fs::remove_dir_all(base).unwrap();
}

/// A mesh from a 3MF file, where the transforms of the file put it: a box, read off its definition.
#[test]
fn an_imported_mesh_of_the_project() {
    let base = start("nominal-mesh");
    let from = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/io/mesh/tmf/component.3mf");
    fs::copy(from, base.join("in/component.3mf")).unwrap();
    let mut t = open(&base);
    made(send(&mut t, tmf::IMPORT, obj(&[("source", s("root:src/component.3mf"))])));
    drop(t);
    let mesh = imported(&base);
    fs::remove_file(base.join("in/component.3mf")).unwrap();
    let mut t = open(&base);

    // The file turns a unit cube of millimetres by a quarter and puts it at x -1..0, y 25..26, z 0..1 mm.
    let at = json("[[-0.0005,0.0255,0.003],[0.001,0.0255,0.0005],[0.001,0.027,0.002],[-0.0005,0.0255,0.02]]");
    let more = [("variant", s("mesh")), ("locations", at), ("max_distance", Num(0.01))];
    let r = made(call(&mut t, SAMPLE, &mesh, &more));
    let points = list(get(&r, &["points"]));
    let third = (1.0f64 / 3.0).sqrt();
    for (p, (c, n)) in points.iter().zip([
        ([-0.0005, 0.0255, 0.001], [0.0, 0.0, 1.0]),
        ([0.0, 0.0255, 0.0005], [1.0, 0.0, 0.0]),
        ([0.0, 0.026, 0.001], [third; 3]),
    ]) {
        near(get(p, &["c"]), c);
        near(get(p, &["n"]), n);
        assert_eq!((get(p, &["face"]), get(p, &["uv"])), (&Null, &Null));
    }
    assert_eq!(get(&points[3], &["reason"]), &s("no_projection"));
    assert_eq!((get(&r, &["undefined"]), get(&r, &["frame"])), (&Num(1.0), &Null));

    // The twelve edges of the cube; its corners are where three of them meet.
    let more = [("variant", s("mesh_edges")), ("dihedral_min", Num(0.5))];
    let r = made(call(&mut t, EXTRACT, &mesh, &more));
    let curves = list(get(&r, &["curves"]));
    assert_eq!((curves.len(), get(&r, &["undecided"])), (12, &Num(0.0)));
    for c in curves {
        let p: Vec<_> = list(get(c, &["points"])).iter().map(xyz).collect();
        let along: f64 = p[0].iter().zip(p[1]).map(|(a, b)| (a - b).abs()).sum();
        assert_eq!(p.len(), 2);
        assert!((along - 0.001).abs() < 1e-15 && get(c, &["source", "kind"]) == &s("feature"), "{c:?}");
    }
    // The result is an element of the project: its value in the journal is read again on opening.
    drop(t);
    drop(open(&base));
    fs::remove_dir_all(base).unwrap();
}

/// The ID of the one mesh that the project imported.
fn imported(base: &Path) -> String {
    use fid_journal::{Field, Journal};
    let store = fid_store::Store::open(&base.join("p"), OpenMode::Write).unwrap();
    let mut found = Vec::new();
    Journal::on_store(&store, "record")
        .unwrap()
        .for_each_verified_entry::<()>(|entry| {
            let Some(Arr(events)) = entry.payload().values.get(&Field::Events) else { return Ok(()) };
            for item in events {
                let event = fid_bus::handler::Event::from_value(item.clone()).unwrap();
                if event.type_id().as_str() == tmf::IMPORT {
                    let record = get(event.body(), &["record"]);
                    let record = fid_io_reg::env::import::ImportEvent::from_value(record).unwrap();
                    found.extend(record.entities.iter().map(ToString::to_string));
                }
            }
            Ok(())
        })
        .unwrap()
        .unwrap();
    assert_eq!(found.len(), 1);
    found.remove(0)
}

/// What cannot be is refused with the reason, and nothing is journalled.
#[test]
fn a_faulty_call_is_refused_and_leaves_no_trace() {
    let base = start("nominal-refused");
    let mut t = open(&base);
    let one = || json("[[0.02,0,0]]");
    let (project, loops) = (("variant", s("project")), ("variant", s("face_loops")));
    let brep = ("variant", s("brep_edge"));
    let tol = || ("chord_tol", Num(1e-6));
    type Call<'c> = (&'c str, Vec<(&'c str, CValue)>, &'c str);
    let calls: Vec<Call> = vec![
        // A parameter that the variant does not use, or lacks.
        (
            SAMPLE,
            vec![("variant", s("uv")), ("face", s("top")), ("uv", json("[[0,0]]")), ("max_distance", Num(1.0))],
            "does not use max_distance",
        ),
        (SAMPLE, vec![project.clone(), ("locations", one()), ("uv", json("[[0,0]]"))], "does not use uv"),
        (SAMPLE, vec![("variant", s("uv")), ("uv", json("[[0,0]]"))], "needs face"),
        (EXTRACT, vec![loops.clone(), ("face", s("top"))], "needs chord_tol"),
        (
            EXTRACT,
            vec![brep.clone(), ("edge", s("rim")), tol(), ("dihedral_min", Num(0.5))],
            "does not use dihedral_min",
        ),
        // Things that the body does not have, or that are of another kind.
        (EXTRACT, vec![brep.clone(), ("edge", s("nowhere")), tol()], "unknown_edge"),
        (EXTRACT, vec![brep.clone(), ("edge", s("top")), tol()], "is no edge"),
        (EXTRACT, vec![loops, ("face", s("nowhere")), tol()], "unknown_face"),
        (EXTRACT, vec![("variant", s("mesh_edges")), ("dihedral_min", Num(0.5))], "takes a mesh"),
        (SAMPLE, vec![("variant", s("mesh")), ("locations", one())], "takes a mesh"),
        // Below what the rounding of the coordinates leaves.
        (EXTRACT, vec![brep, ("edge", s("rim")), ("chord_tol", Num(1e-17))], "chord_depth"),
    ];
    for (command, more, why) in calls {
        let e = refused(&call(&mut t, command, PLATE, &more));
        assert!(e.contains(why), "{why}: {e}");
    }
    let nobody = "01900000-0000-4000-8000-0000000000ff";
    let e = refused(&call(&mut t, SAMPLE, nobody, &[project.clone(), ("locations", one())]));
    assert!(e.contains("not an element"), "{e}");
    let points = made(send(&mut t, "geo.create_point_set@1", obj(&[("name", s("p")), ("points", json("[[0,0,0]]"))])));
    let points = text_at(&points, &["element"]).unwrap();
    let e = refused(&call(&mut t, SAMPLE, &points, &[project, ("locations", one())]));
    assert!(e.contains("neither a CAD body nor a mesh"), "{e}");
    assert_eq!(journal_headers(&base.join("p")).len(), 1);
    fs::remove_dir_all(base).unwrap();
}
