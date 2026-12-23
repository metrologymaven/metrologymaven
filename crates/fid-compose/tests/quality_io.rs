//! Exercise the public CLI and bus projections against real journal storage.
#![allow(clippy::unwrap_used, clippy::panic, clippy::indexing_slicing)]
mod common;
use common::*;
use fid_bus::{handler::Event, policy::fs::Roots};
use fid_bus_api::PortKind;
use fid_canon::{
    to_canonical_bytes,
    CValue::{self, Arr, Obj, Str},
};
use fid_compose::{workspace_tree, HostConnector, ProjectRef};
use fid_io_mesh::{score_command, tmf};
use fid_io_reg::{Budget, Principal};
use fid_store::{OpenMode, Store};
use fid_surface::Outcome;
use std::{
    fs,
    path::{Path, PathBuf},
};

fn s(t: &str) -> CValue {
    Str(t.into())
}
fn root(dir: &Path, id: &str, kind: &str) -> CValue {
    obj(&[("id", s(id)), ("kind", s(kind)), ("path", s(dir.to_str().unwrap()))])
}
fn approved(base: &Path) -> Roots {
    Roots::from_value(&Arr(vec![root(base, "work", "export"), root(&base.join("in"), "src", "import")])).unwrap()
}
fn start(name: &str) -> PathBuf {
    let base = temp_dir(name);
    new_project(&base);
    fs::create_dir(base.join("in")).unwrap();
    base
}
fn project(base: &Path) -> Track {
    let mut h = host(plain_host(), PortKind::Cli, approved(base));
    h.open_project(ProjectRef::Handle("root:work/p".into()), OpenMode::Write).unwrap();
    tracker(h.into_transport())
}
fn fixture(base: &Path, path: &str) {
    let from = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/io").join(path);
    fs::copy(&from, base.join("in").join(from.file_name().unwrap())).unwrap();
}
fn operation(base: &Path, command: &str) -> CValue {
    let mut bodies = operations(base, command);
    assert_eq!(bodies.len(), 1);
    bodies.remove(0)
}
fn operations(base: &Path, command: &str) -> Vec<CValue> {
    use fid_journal::{Field, Journal};
    let store = Store::open(&base.join("p"), OpenMode::Write).unwrap();
    let mut bodies = vec![];
    Journal::on_store(&store, "record")
        .unwrap()
        .for_each_verified_entry::<()>(|entry| {
            let Some(Arr(events)) = entry.payload.values.get(&Field::Events) else { return Ok(()) };
            for item in events {
                let event = Event::from_value(item.clone()).unwrap();
                if event.type_id().as_str() == command {
                    bodies.push(event.body().clone());
                }
            }
            Ok(())
        })
        .unwrap()
        .unwrap();
    bodies
}

#[test]
fn framed_item_reopens_and_exports_when_source_is_gone() {
    let base = start("quality-tmf");
    fixture(&base, "mesh/tmf/component.3mf");
    let params = obj(&[("source", s("root:src/component.3mf"))]);
    let import = send(&mut project(&base), tmf::IMPORT, params);
    assert_eq!(import.outcome, Outcome::Committed, "{import:?}");
    let Obj(imported) = operation(&base, tmf::IMPORT) else { panic!() };
    let record = fid_io_reg::env::import::ImportEvent::from_value(&imported["record"]).unwrap();
    assert_eq!(record.entities.len(), 1);
    let id = record.entities[0].to_string();
    fs::remove_file(base.join("in/component.3mf")).unwrap();
    let params = |target: &str| obj(&[("meshes", Arr(vec![s(&id)])), ("unit", s("mm")), ("target", s(target))]);
    let refused = send(&mut project(&base), tmf::EXPORT, params("root:work/copy.stl"));
    assert!(refused.error.is_some());
    let export = send(&mut project(&base), tmf::EXPORT, params("root:work/copy.3mf"));
    assert_eq!(export.outcome, Outcome::Committed, "{export:?}");
    let bytes = fs::read(base.join("copy.3mf")).unwrap();
    let mut b = Budget::new(Principal::Agent, &Default::default()).unwrap();
    let model = tmf::read(&bytes, None, false, &mut b).unwrap();
    let item = &model.items[0];
    assert_eq!(item.geometry.counts.faces, 12);
    assert_eq!(item.frames[0][10], 0.015);
    assert_eq!(item.frames[1][9], 0.01);
    // The component moves 10 mm along x, then the build turns it a quarter and moves it 15 mm along y.
    let placed = item.placed().unwrap();
    for v in 0..placed.vertex_count() {
        let (at, from) = (placed.vertex(v).unwrap(), item.geometry.mesh.vertex(v).unwrap());
        let want = [-from[1], from[0] + 0.025, from[2]];
        assert!((0..3).all(|k| (at[k] - want[k]).abs() < 1e-15), "{at:?} {from:?}");
    }
    // A frame that mirrors keeps the triangles facing out.
    let mut mirrored = item.clone();
    mirrored.frames[1][0] = -1.;
    let volume = |m: &fid_geo_types::Mesh| -> f64 {
        let six = |t: [u64; 3]| {
            let [a, b, c] = t.map(|v| m.vertex(v).unwrap());
            a[0] * (b[1] * c[2] - b[2] * c[1]) + a[1] * (b[2] * c[0] - b[0] * c[2]) + a[2] * (b[0] * c[1] - b[1] * c[0])
        };
        m.triangles().map(six).sum()
    };
    let (straight, turned) = (volume(&placed), volume(&mirrored.placed().unwrap()));
    assert!(straight > 0. && (turned - straight).abs() < 1e-18, "{straight} {turned}");
    assert_eq!(journal_headers(&base.join("p")).len(), 2);
    fs::remove_dir_all(base).unwrap();
}

#[test]
fn step_from_fitted_plane_checks_support_and_unsupported_ids() {
    let base = start("quality-step");
    let points = fid_canon::parse(b"[[0,0,0],[0.1,0,0],[0.1,0.05,0],[0,0.05,0]]").unwrap();
    let made = send(&mut project(&base), "geo.create_point_set@1", obj(&[("name", s("points")), ("points", points)]));
    assert_eq!(made.outcome, Outcome::Committed, "{made:?}");
    let id = text_at(&made.result.unwrap(), &["element"]).unwrap();
    let fit = send(&mut project(&base), "fit.ls_plane@1", obj(&[("name", s("O'Brien")), ("element", s(&id))]));
    assert_eq!(fit.outcome, Outcome::Committed, "{fit:?}");
    let fitted = text_at(&fit.result.unwrap(), &["element"]).unwrap();
    let params = |skip| {
        obj(&[
            ("elements", Arr(vec![s(&fitted), s(&id)])),
            ("target", s("root:work/plane.step")),
            ("unit", s("mm")),
            ("frame", s("world")),
            ("skip_unsupported", CValue::Bool(skip)),
        ])
    };
    let error = send(&mut project(&base), "export.cad_step@1", params(false));
    assert!(format!("{error:?}").contains("element_unsupported"), "{error:?}");
    assert!(!base.join("plane.step").exists());
    let exported = send(&mut project(&base), "export.cad_step@1", params(true));
    assert_eq!(exported.outcome, Outcome::Committed, "{exported:?}");
    assert!(format!("{:?}", exported.result).contains(&id));
    let doc = fs::read_to_string(base.join("plane.step")).unwrap();
    assert!(doc.contains("RECTANGULAR_TRIMMED_SURFACE") && doc.contains("O''Brien"), "{doc}");
    let event = operation(&base, "export.cad_step@1");
    let stamp = text_at(&event, &["options", "journal_timestamp"]).unwrap();
    assert!(doc.contains(&stamp));
    let before = journal_headers(&base.join("p"));
    assert_eq!(before.len(), 3);
    fs::copy(base.join("plane.step"), base.join("in/plane.step")).unwrap();
    let params = obj(&[("source", s("root:src/plane.step")), ("format", s("cad-step"))]);
    let score = send(&mut project(&base), score_command::COMMAND, params);
    assert_eq!(score.outcome, Outcome::Computed, "{score:?}");
    assert!(score.journal_entry_hash.is_none());
    let result = score.result.unwrap();
    assert_eq!(text_at(&result, &["roundtrip_score"]), Some("1.0".into()));
    let Obj(report) = result else { panic!() };
    let Arr(rows) = &report["files"] else { panic!() };
    for entity in ["plane", "rectangular_trimmed_surface", "cartesian_point"] {
        assert_eq!(text_at(&rows[0], &["entities", entity, "kept"]), Some("1".into()));
    }
    assert_eq!(journal_headers(&base.join("p")), before);
    fs::remove_dir_all(base).unwrap();
}

fn cli(base: &Path) -> CValue {
    let reply = fid(base, &["import", "score-fidelity", "--manifest", "root:src/stl.toml"]);
    assert_eq!(reply.outcome, Outcome::Computed, "{reply:?}");
    reply.result.unwrap()
}

/// `fid` and `argv` as the program runs them, up to the roots, which the program takes from the
/// settings of the machine.
fn fid(base: &Path, argv: &[&str]) -> fid_surface::Envelope {
    use fid_cli::{
        args::{Args, HandleReader},
        dispatch::Dispatch,
        gate::PreSend,
        target,
    };
    use fid_surface::{
        jobs::{InstantClock, SystemKeySource},
        Envelope,
    };
    struct NoFiles;
    impl HandleReader for NoFiles {
        fn open(&mut self, _: &str) -> Result<Box<dyn std::io::Read + '_>, String> {
            Err("the command reads root handles".into())
        }
    }
    let argv: Vec<String> = argv.iter().chain(&["--json"]).map(|a| (*a).to_string()).collect();
    let tree = workspace_tree().unwrap();
    let mut args = Args { stdin: &mut std::io::empty(), handles: &mut NoFiles };
    let d = Dispatch {
        tree: &tree,
        version: "0.0.1",
        args: &mut args,
        gate: &PreSend,
        timeout: std::time::Duration::from_secs(60),
    };
    let (mut out, mut err) = (vec![], vec![]);
    let connector = Box::new(HostConnector::new(host(plain_host(), PortKind::Cli, approved(base))).unwrap());
    let exit = target::run(
        d,
        &argv,
        None,
        connector,
        InstantClock::new(),
        SystemKeySource::new(),
        &mut (),
        &mut out,
        &mut err,
    );
    Envelope::decode(out.strip_suffix(b"\n").unwrap_or(&out))
        .unwrap_or_else(|_| panic!("{exit:?} {:?} {:?}", String::from_utf8_lossy(&out), String::from_utf8_lossy(&err)))
}

/// The two sides of the one plane in a file that is written in millimetres.
fn sides(file: &Path) -> [f64; 2] {
    let doc = fs::read_to_string(file).unwrap();
    assert!(doc.contains("SI_UNIT(.MILLI.,.METRE.)"), "{doc}");
    let (_, rest) = doc.split_once("RECTANGULAR_TRIMMED_SURFACE(").unwrap();
    assert!(!rest.contains("RECTANGULAR_TRIMMED_SURFACE("), "{doc}");
    let at: Vec<f64> = rest.split(')').next().unwrap().split(',').filter_map(|x| x.parse().ok()).collect();
    let [a, b, c, d] = at[..] else { panic!("{doc}") };
    [b - a, d - c]
}

/// The bounds and the margin are lengths: each with its unit, whatever `unit` says of the file, and
/// a plain number is refused, by the command line and on the bus.
#[test]
fn step_extents_and_margin_are_lengths_with_a_unit() {
    let base = start("quality-step-lengths");
    let points = fid_canon::parse(b"[[0,0,0],[0.1,0,0],[0.1,0.05,0],[0,0.05,0]]").unwrap();
    let made = send(&mut project(&base), "geo.create_point_set@1", obj(&[("name", s("points")), ("points", points)]));
    let id = text_at(&made.result.unwrap(), &["element"]).unwrap();
    let fit = send(&mut project(&base), "fit.ls_plane@1", obj(&[("name", s("top")), ("element", s(&id))]));
    let plane = text_at(&fit.result.unwrap(), &["element"]).unwrap();
    let export = |to: &str, more: &[&str]| {
        let target = format!("root:work/{to}");
        let argv = ["export", "cad-step", "--project", "root:work/p", "--elements", &plane, "--unit", "mm"];
        fid(&base, &[&argv[..], &["--target", &target], more].concat())
    };
    let near = |got: [f64; 2], want: [f64; 2]| (0..2).all(|i| (got[i] - want[i]).abs() < 1e-9);
    let bounds = |values: &str| format!("{{\"{plane}\":[{values}]}}");

    let mm = |v: &str| format!("{{\"unit\":\"mm\",\"value\":\"{v}\"}}");
    let with_unit = bounds(&["-5", "105", "-5", "55"].map(mm).join(","));
    let ok = export("bounds.step", &["--extents", &with_unit]);
    assert_eq!(ok.outcome, Outcome::Committed, "{ok:?}");
    let got = sides(&base.join("bounds.step"));
    assert!(near(got, [110.0, 60.0]), "{got:?}");

    let ok = export("margin.step", &["--margin", "5mm"]);
    assert_eq!(ok.outcome, Outcome::Committed, "{ok:?}");
    let got = sides(&base.join("margin.step"));
    assert!(near(got, [110.0, 60.0]) || near(got, [60.0, 110.0]), "{got:?}");

    let plain = bounds("-5,105,-5,55");
    let one_plain = bounds(&format!("{},105", mm("-5")));
    for (more, at) in [(["--extents", &plain], "/extents/"), (["--extents", &one_plain], "/extents/")] {
        let no = export("no.step", &more);
        assert!(no.error.is_some(), "{no:?}");
        assert!(format!("{no:?}").contains(at), "{no:?}");
    }
    assert!(export("no.step", &["--margin", "5"]).error.is_some());
    // The same on the bus, where a script or another program sends JSON.
    for (key, value) in [("margin", "5".to_string()), ("extents", plain)] {
        let value = fid_canon::parse(value.as_bytes()).unwrap();
        let elements = Arr(vec![s(&plane)]);
        let params =
            obj(&[("elements", elements), ("target", s("root:work/no.step")), ("unit", s("mm")), (key, value)]);
        let no = send(&mut project(&base), "export.cad_step@1", params);
        assert!(no.error.is_some(), "{no:?}");
        assert!(format!("{no:?}").contains(&format!("/{key}")), "{no:?}");
    }
    assert!(!base.join("no.step").exists());
    fs::remove_dir_all(base).unwrap();
}
#[test]
fn score_from_cli_matches_the_project_bus_without_moving_its_head() {
    let base = start("quality-score");
    for name in ["stl.toml", "cube_ascii.stl", "cube_binary.stl", "short.stl"] {
        fixture(&base, &format!("corp/score/{name}"));
    }
    let expected = cli(&base);
    assert_eq!(text_at(&expected, &["roundtrip_score"]), Some("1.0".into()));
    let points = fid_canon::parse(b"[[0,0,1]]").unwrap();
    let made = send(&mut project(&base), "geo.create_point_set@1", obj(&[("name", s("point")), ("points", points)]));
    assert_eq!(made.outcome, Outcome::Committed, "{made:?}");
    let before = journal_headers(&base.join("p"));
    let params = obj(&[("manifest", s("root:src/stl.toml"))]);
    for _ in 0..2 {
        let score = send(&mut project(&base), score_command::COMMAND, params.clone());
        assert_eq!(score.outcome, Outcome::Computed, "{score:?}");
        assert!(score.journal_entry_hash.is_none());
        assert_eq!(to_canonical_bytes(&score.result.unwrap()).unwrap(), to_canonical_bytes(&expected).unwrap());
    }
    let error = send(&mut project(&base), score_command::COMMAND, obj(&[("manifest", s("root:work/in/stl.toml"))]));
    assert!(error.error.is_some());
    assert_eq!(journal_headers(&base.join("p")), before);
    fs::remove_dir_all(base).unwrap();
}

#[test]
fn step_lifts_projected_features_and_uses_the_host_frame_tree() {
    use fid_compose::{Composition, InProcessHost};
    use fid_geo_frame::{Frame, FrameId, FrameKind, Rigid, Transform};
    let base = start("step-projected");
    let mut selected = Vec::new();
    let normal = fid_canon::parse(b"[0,1,0]").unwrap();
    let origin = fid_canon::parse(b"[0,0.02,0]").unwrap();
    for (name, cmd, raw) in [
        ("Round", "fit.ls_circle2@1", "[[0.01,0.02,0],[0,0.02,0.01],[-0.01,0.02,0],[0,0.02,-0.01]]"),
        ("Straight", "fit.ls_line2@1", "[[0,0.02,0],[0.01,0.02,0],[0.02,0.02,0]]"),
    ] {
        let points = fid_canon::parse(raw.as_bytes()).unwrap();
        let made = send(
            &mut project(&base),
            "geo.create_point_set@1",
            obj(&[("name", s(&format!("{name} points"))), ("points", points)]),
        );
        assert_eq!(made.outcome, Outcome::Committed, "{made:?}");
        let id = text_at(&made.result.unwrap(), &["element"]).unwrap();
        let fit = send(
            &mut project(&base),
            cmd,
            obj(&[
                ("element", s(&id)),
                ("name", s(name)),
                ("plane_point", origin.clone()),
                ("plane_normal", normal.clone()),
            ]),
        );
        assert_eq!(fit.outcome, Outcome::Committed, "{fit:?}");
        selected.push(s(&text_at(&fit.result.unwrap(), &["element"]).unwrap()));
    }
    let id = FrameId::from_bytes([3; 16]);
    let composition = Composition::workspace().unwrap().with_geometry_loader(move |_, state| {
        state
            .frames
            .insert(Frame {
                id,
                name: "Fixture".into(),
                kind: FrameKind::User,
                parent: Some(FrameId::WORLD),
                to_parent: Transform::Rigid(Rigid::new(fid_geo_frame::xform::IDENTITY, [0., 0.005, 0.]).unwrap()),
            })
            .unwrap();
        Ok(())
    });
    let mut h = InProcessHost::with_host(plain_host(), PortKind::Cli, approved(&base), composition).unwrap();
    h.open_project(ProjectRef::Handle("root:work/p".into()), OpenMode::Write).unwrap();
    let params = obj(&[
        ("elements", Arr(selected)),
        ("target", s("root:work/projected.step")),
        ("unit", s("mm")),
        ("frame", s(&id.to_string())),
    ]);
    let export = send(&mut tracker(h.into_transport()), "export.cad_step@1", params);
    assert_eq!(export.outcome, Outcome::Committed, "{export:?}");
    let doc = fs::read_to_string(base.join("projected.step")).unwrap();
    assert!(doc.contains("CIRCLE(") && doc.contains("LINE("), "{doc}");
    assert!(doc.lines().any(|l| l.contains("CARTESIAN_POINT(") && l.contains(",15.")), "{doc}");
    fs::remove_dir_all(base).unwrap();
}

/// A circle at 20 mm whose call names the normal only is exported at 20 mm. One whose plane the call puts somewhere else
/// stays there, and whoever shows it hears how far it is from its points.
#[test]
fn a_projected_circle_is_exported_at_the_height_of_its_points() {
    let base = start("step-height");
    let points = fid_canon::parse(b"[[0.01,0.02,0],[0,0.02,0.01],[-0.01,0.02,0],[0,0.02,-0.01]]").unwrap();
    let made =
        send(&mut project(&base), "geo.create_point_set@1", obj(&[("name", s("Round points")), ("points", points)]));
    let id = text_at(&made.result.unwrap(), &["element"]).unwrap();
    let export = |given: Option<&str>, file: &str| {
        let mut call =
            vec![("element", s(&id)), ("name", s(file)), ("plane_normal", fid_canon::parse(b"[0,1,0]").unwrap())];
        call.extend(given.map(|p| ("plane_point", fid_canon::parse(p.as_bytes()).unwrap())));
        let fit = send(&mut project(&base), "fit.ls_circle2@1", obj(&call));
        assert_eq!(fit.outcome, Outcome::Committed, "{fit:?}");
        let element = text_at(&fit.result.unwrap(), &["element"]).unwrap();
        let shown = send(&mut project(&base), "project.show_value@1", obj(&[("id", s(&element))]));
        assert_eq!(shown.outcome, Outcome::Computed, "{shown:?}");
        let Obj(shown) = shown.result.unwrap() else { panic!() };
        let target = format!("root:work/{file}.step");
        let params = obj(&[("elements", Arr(vec![s(&element)])), ("target", s(&target)), ("unit", s("mm"))]);
        let out = send(&mut project(&base), "export.cad_step@1", params);
        assert_eq!(out.outcome, Outcome::Committed, "{out:?}");
        let doc = fs::read_to_string(base.join(format!("{file}.step"))).unwrap();
        let at = |y: &str| doc.lines().any(|l| l.contains("CARTESIAN_POINT(") && l.contains(y));
        ([at(",20."), at(",5.")], shown.get("warnings").cloned())
    };
    assert_eq!(export(None, "own"), ([true, false], None));
    let ([own, given], said) = export(Some("[0,0.005,0]"), "given");
    assert!(given && !own);
    assert!(format!("{said:?}").contains("the points are 15 to 15 mm from it"), "{said:?}");
    fs::remove_dir_all(base).unwrap();
}

/// Circle, line, ellipse, slot and rectangle in a plane that is none of the axes', the call naming the normal only: each
/// is exported where its points are, or refused by its kind, and never lands in the plane through the origin.
#[test]
fn features_in_a_leaning_plane_are_exported_where_they_are() {
    let base = start("step-leaning");
    // Two unit vectors and the normal, and a place that is far from the origin along it.
    let (u, v, n) = ([0.6, 0.0, -0.8], [0.0, 1.0, 0.0], [0.8, 0.0, 0.6]);
    let at = [0.05, 0.02, 0.07];
    let place = |[x, y]: [f64; 2]| CValue::Arr((0..3).map(|j| CValue::Num(at[j] + x * u[j] + y * v[j])).collect());
    let turn = |i: usize, count: usize| (core::f64::consts::TAU * i as f64 / count as f64).sin_cos();
    let round = |a: f64, b: f64| (0..24).map(|i| turn(i, 24)).map(|(s, c)| [a * c, b * s]).collect::<Vec<_>>();
    let mut slot: Vec<[f64; 2]> =
        (0..9).flat_map(|i| [-1.0, 1.0].map(|s| [-0.02 + 0.005 * f64::from(i), s * 0.01])).collect();
    slot.extend(round(0.01, 0.01).into_iter().map(|[x, y]| [x + if x > 0.0 { 0.02 } else { -0.02 }, y]));
    let mut frame: Vec<[f64; 2]> =
        (0..9).flat_map(|i| [-1.0, 1.0].map(|s| [-0.02 + 0.005 * f64::from(i), s * 0.01])).collect();
    frame.extend((0..5).flat_map(|i| [-1.0, 1.0].map(|s| [s * 0.025, -0.008 + 0.004 * f64::from(i)])));
    let kinds = [
        ("fit.ls_circle2@1", round(0.01, 0.01), vec![]),
        ("fit.ls_line2@1", vec![[-0.01, 0.0], [0.0, 0.0], [0.01, 0.0]], vec![]),
        ("fit.ls_ellipse@1", round(0.02, 0.01), vec![]),
        ("fit.ls_slot@1", slot, vec![]),
        ("fit.ls_rectangle@1", frame, vec![("corner", s("sharp"))]),
    ];
    let mut exported = 0;
    for (k, (command, flat, more)) in kinds.into_iter().enumerate() {
        let points = CValue::Arr(flat.into_iter().map(place).collect());
        let set = obj(&[("name", s(&format!("points {k}"))), ("points", points)]);
        let made = send(&mut project(&base), "geo.create_point_set@1", set);
        let id = text_at(&made.result.unwrap(), &["element"]).unwrap();
        let mut call =
            vec![("element", s(&id)), ("name", s(command)), ("plane_normal", CValue::Arr(n.map(CValue::Num).to_vec()))];
        call.extend(more);
        let fit = send(&mut project(&base), command, obj(&call));
        assert_eq!(fit.outcome, Outcome::Committed, "{command}: {fit:?}");
        let element = text_at(&fit.result.unwrap(), &["element"]).unwrap();
        let target = format!("root:work/leaning{k}.step");
        let params = obj(&[("elements", Arr(vec![s(&element)])), ("target", s(&target)), ("unit", s("mm"))]);
        let out = send(&mut project(&base), "export.cad_step@1", params);
        if out.outcome != Outcome::Committed {
            let says = format!("{out:?}");
            assert!(k > 1 && says.contains("unsupported") && says.contains(&element), "{command}: {says}");
            continue;
        }
        exported += 1;
        // Every point of the file that is not the origin of the world is in the plane of the points.
        let doc = fs::read_to_string(base.join(format!("leaning{k}.step"))).unwrap();
        let mut seen = 0;
        for line in doc.lines().filter(|l| l.contains("CARTESIAN_POINT(")) {
            let inside = line.rsplit_once('(').unwrap().1.split(')').next().unwrap();
            let p: Vec<f64> = inside.split(',').map(|x| x.trim().parse().unwrap()).collect();
            if p.iter().all(|x| *x == 0.0) {
                continue;
            }
            let height: f64 = (0..3).map(|j| (p[j] - 1000.0 * at[j]) * n[j]).sum();
            assert!(height.abs() < 1e-6, "{command}: {line}");
            seen += 1;
        }
        assert!(seen > 0, "{command}: {doc}");
    }
    assert!(exported >= 2);
    fs::remove_dir_all(base).unwrap();
}

/// Import, clean, compare: every step on the bus of `fid`, in sessions of their own.
#[test]
fn an_imported_mesh_can_be_cleaned_and_compared() {
    let number = CValue::Num;
    for file in ["cube_mm.3mf", "component.3mf"] {
        let base = start("mesh-clean");
        fixture(&base, &format!("mesh/tmf/{file}"));
        let import = send(&mut project(&base), tmf::IMPORT, obj(&[("source", s(&format!("root:src/{file}")))]));
        assert_eq!(import.outcome, Outcome::Committed, "{import:?}");
        let Obj(imported) = operation(&base, tmf::IMPORT) else { panic!() };
        let record = fid_io_reg::env::import::ImportEvent::from_value(&imported["record"]).unwrap();
        let mesh = record.entities[0].to_string();
        fs::remove_file(base.join("in").join(file)).unwrap();
        let run = |command: &str, params: &[(&str, CValue)]| {
            let out = send(&mut project(&base), command, obj(params));
            assert_eq!(out.outcome, Outcome::Committed, "{command}: {out:?}");
            let Obj(result) = out.result.unwrap() else { panic!() };
            let Arr(rows) = &result["outputs"] else { panic!() };
            (text_at(&rows[0], &["element"]).unwrap(), result["report"].clone())
        };
        let on = |mesh: &str| ("mesh", s(mesh));
        let clean = run("mesh.remove_noise@1", &[on(&mesh), ("min_triangles", number(4.))]).0;
        let smooth = run("mesh.smooth@1", &[on(&mesh), ("max_displacement", number(0.001))]).0;
        run("mesh.thin@1", &[on(&mesh), ("max_deviation", number(1e-5))]);
        run("mesh.repair@1", &[on(&clean)]);
        let (inverted, report) = run("mesh.invert_normals@1", &[on(&mesh)]);
        let Obj(report) = report else { panic!() };
        let CValue::Num(turned) = report["inverted_triangles"] else { panic!() };
        assert!(turned >= 12.);
        run("mesh.invert_normals@1", &[on(&inverted)]);
        let compare =
            [("actual", s(&clean)), ("reference", s(&mesh)), ("method", s("shortest")), ("max_distance", number(0.01))];
        let Obj(report) = run("compare.surface_actual@1", &compare).1 else { panic!() };
        assert_eq!(report["no_match"], number(0.));
        // The file explains where the mesh is from, so its history is not unknown.
        let Arr(origins) = &report["origins"] else { panic!() };
        // No noise was there to remove.
        let want = format!("imported from {file}, earlier processing unknown, nothing changed since");
        assert_eq!(text_at(&origins[0], &["origin"]).unwrap(), want);
        assert!(!report.contains_key("history_not_known"));
        let compare = [
            ("actual", s(&smooth)),
            ("reference", s(&mesh)),
            ("method", s("shortest")),
            ("max_distance", number(0.01)),
        ];
        let Obj(report) = run("compare.surface_actual@1", &compare).1 else { panic!() };
        let Arr(origins) = &report["origins"] else { panic!() };
        let want = format!("imported from {file}, earlier processing unknown, changed_inputs says what was done since");
        assert_eq!(text_at(&origins[0], &["origin"]).unwrap(), want);
        fs::remove_dir_all(base).unwrap();
    }
}

/// A file that this project wrote and reads again is no new measurement.
#[test]
fn an_own_export_that_comes_back_is_recognised() {
    let base = start("mesh-back");
    fixture(&base, "mesh/tmf/cube_mm.3mf");
    let import = |file: &str| {
        let made = send(&mut project(&base), tmf::IMPORT, obj(&[("source", s(file))]));
        assert_eq!(made.outcome, Outcome::Committed, "{made:?}");
        let Some(Obj(imported)) = operations(&base, tmf::IMPORT).pop() else { panic!() };
        fid_io_reg::env::import::ImportEvent::from_value(&imported["record"]).unwrap().entities[0].to_string()
    };
    let origins = |command: &str, params: CValue| {
        let out = send(&mut project(&base), command, params);
        assert_eq!(out.outcome, Outcome::Committed, "{out:?}");
        let Obj(result) = out.result.unwrap() else { panic!() };
        let Obj(report) = &result["report"] else { panic!() };
        let Arr(rows) = &report["origins"] else { panic!() };
        let mut said: Vec<_> = rows.iter().map(|r| text_at(r, &["origin"]).unwrap()).collect();
        said.sort();
        said
    };
    let compare = |actual: &str, reference: &str| {
        let on = [("actual", s(actual)), ("reference", s(reference)), ("method", s("shortest"))];
        let params: Vec<_> = on.into_iter().chain([("max_distance", CValue::Num(0.01))]).collect();
        origins("compare.surface_actual@1", obj(&params))
    };
    let first = import("root:src/cube_mm.3mf");
    let target = obj(&[("meshes", Arr(vec![s(&first)])), ("unit", s("mm")), ("target", s("root:work/in/back.3mf"))]);
    let export = send(&mut project(&base), tmf::EXPORT, target);
    assert_eq!(export.outcome, Outcome::Committed, "{export:?}");
    let back = import("root:src/back.3mf");
    let foreign = "imported from cube_mm.3mf, earlier processing unknown, nothing changed since";
    let own =
        "imported from back.3mf, which this project itself wrote: it is no new measurement, nothing changed since";
    // Alone it is a file like any other but for these words; beside what it was written from it has the
    // history of that.
    let alone = obj(&[("source", s(&back)), ("max_thickness", CValue::Num(0.1))]);
    assert_eq!(origins("compare.thickness_wall@1", alone), [own]);
    assert_eq!(compare(&first, &back), [own, foreign]);
    assert_eq!(compare(&back, &first), [own, foreign]);
    fs::remove_dir_all(base).unwrap();
}
