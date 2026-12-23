//! The solver commands of a project workspace: exact replay, restoring without solving, reports on demand
//! and recompute in place (ALN.BFIT.ICP.CMD, ALN.PRE.PAIRS, ALN.XFM.PAIRS, ALN.RPS.CLASSIC,
//! ALN.XFM.MATRIX). The project tests are in `fid-compose/tests/alignment.rs`.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;
use fid_align::{
    rps_run::{Actor, Cloud, Feature, Sources, Surface},
    runs::{self, BESTFIT_CMD, PICK_PAIRS},
    workspace::Workspace,
    AlignmentStatus, PrincipalKind, RUN_321, RUN_POINT_PAIRS, SET_MATRIX,
};
use fid_canon::{parse, to_canonical_bytes, CValue as V};
use fid_fit::contract::FittedFeature;
use fid_geo_index::PrimitiveBvh;
use fid_geo_types::{digest_mesh, digest_point_set, FrameRef, Mesh, PointSet};
use fid_uuid::Uuid;
use std::sync::Arc;

type P3 = [f64; 3];
const ACTOR: Actor<'static> = Actor { principal: "user:a", kind: PrincipalKind::Human, session: None };

fn key(n: u8) -> Uuid {
    Uuid::parse(&format!("0190a3b2-0000-7000-8000-0000000000{n:02x}")).unwrap()
}
fn world() -> FrameRef {
    FrameRef::from_bytes([0; 16])
}
fn json(s: &str) -> V {
    parse(s.as_bytes()).unwrap()
}
fn at<'a>(v: &'a V, k: &str) -> &'a V {
    if let V::Obj(o) = v {
        &o[k]
    } else {
        panic!("{v:?}")
    }
}
fn cloud(points: &[P3]) -> Arc<Cloud> {
    let points = PointSet::from_points(world(), points).unwrap();
    Arc::new(Cloud { digest: digest_point_set(&points).into(), points })
}

const BOX: [P3; 8] = [
    [0., 0., 0.],
    [0.12, 0., 0.],
    [0.12, 0.07, 0.],
    [0., 0.07, 0.],
    [0., 0., 0.03],
    [0.12, 0., 0.045],
    [0.11, 0.065, 0.06],
    [0.005, 0.07, 0.038],
];
const FACES: [[u64; 3]; 12] = [
    [0, 2, 1],
    [0, 3, 2],
    [4, 5, 6],
    [4, 6, 7],
    [0, 1, 5],
    [0, 5, 4],
    [1, 2, 6],
    [1, 6, 5],
    [2, 3, 7],
    [2, 7, 6],
    [3, 0, 4],
    [3, 4, 7],
];
/// Points on every face, moved by a small shift.
fn scan(shift: P3) -> Vec<P3> {
    let mut out = Vec::new();
    for f in FACES {
        let [a, b, c] = f.map(|i| BOX[i as usize]);
        for (u, v) in [(0.2, 0.2), (0.6, 0.2), (0.2, 0.6), (0.4, 0.3)] {
            out.push(std::array::from_fn(|k| a[k] + u * (b[k] - a[k]) + v * (c[k] - a[k]) + shift[k]));
        }
    }
    out
}
/// 1: the scan, 2: the mesh, 3 and 4: features, 5: a point.
fn sources(shift: P3) -> Sources {
    let mesh = Mesh::from_points(world(), &BOX, &FACES).unwrap();
    let bvh = PrimitiveBvh::build(&mesh, &(0..12).collect::<Vec<_>>(), 1).unwrap();
    let surface = Surface { digest: digest_mesh(&mesh).into(), mesh, bvh, frame: world() };
    let mut s = Sources { surfaces: Some([(key(2), Arc::new(surface))].into()), ..Default::default() };
    s.points.insert(key(1), cloud(&scan(shift)));
    s.points.insert(key(5), cloud(&[[0.5, 0., 0.]]));
    let digest = s.points[&key(5)].digest;
    for (n, feature) in [
        (3, FittedFeature::Plane { p: [0., 0., 0.25], n: [0., 0., 1.] }),
        (4, FittedFeature::Line3 { p: [0., 0.125, 0.], d: [1., 0., 0.] }),
    ] {
        s.features.insert(key(n), Feature { digest, feature, extent: None });
    }
    s
}

fn calls() -> Vec<(&'static str, V)> {
    let (a, b, c, d, e) = (key(1), key(2), key(3), key(4), key(5));
    let pair = |m: &str, r: &str| format!(r#"{{"measured":{m},"reference":{r}}}"#);
    let pairs = [
        pair("[0,0,0]", "[1,0,0]"),
        pair("[1,0,0]", "[1,1,0]"),
        pair("[0,1,0]", "[0,0,0]"),
        pair(&format!(r#"{{"element":"{e}"}}"#), "[1,0.5,0]"),
    ]
    .join(",");
    vec![
        (BESTFIT_CMD, json(&format!(r#"{{"measured":"{a}","reference":"{b}","metric":"point_to_plane"}}"#))),
        (
            BESTFIT_CMD,
            json(&format!(
                r#"{{"measured":"{a}","reference":"{b}","metric":"point_to_point","dof_locks":["rx"],"max_iterations":2}}"#
            )),
        ),
        (RUN_321, json(&format!(r#"{{"primary":"{c}","secondary":"{d}","tertiary":"{e}"}}"#))),
        (RUN_321, json(r#"{"mode":"three_points","points":[[0,0,0],[1,0,0],[0,1,0]]}"#)),
        (PICK_PAIRS, json(&format!(r#"{{"pairs":[{pairs}]}}"#))),
        (RUN_POINT_PAIRS, json(&format!(r#"{{"pairs":[{pairs}],"dof_locks":["tz"]}}"#))),
        (
            SET_MATRIX,
            json(
                r#"{"form":"trs","direction":"data_to_reference","length_unit":"in","translation":["1","0.5","0"],"rotation":{"kind":"euler","sequence":"XYZ","convention":"intrinsic","angles":["10","20","30"],"angle_unit":"deg"}}"#,
            ),
        ),
    ]
}

/// Every command: solving the event again gives the same bytes; taking it from the event gives the same
/// alignment, and its report comes back; an event that was changed is refused.
#[test]
fn exact_replay_restore_and_reports_on_demand() {
    let sources = sources([1e-4, -2e-4, 3e-4]);
    let mut live = Workspace::default();
    let calls = calls();
    for (i, (command, params)) in calls.iter().enumerate() {
        assert!(runs::is_run(command));
        let id = key(0x40 + i as u8);
        let made =
            live.run_solver(command, Some(id), params, &sources, ACTOR).unwrap_or_else(|e| panic!("{command}: {e:?}"));
        assert_eq!(at(&made, "alignment"), &V::Str(id.to_string()));
        // A preview is the same run with nothing kept.
        let mut other = live.clone();
        let preview = other.run_solver(command, None, params, &sources, ACTOR).unwrap();
        assert_eq!((at(&preview, "transform"), other.journal().len()), (at(&made, "transform"), i + 1));
    }
    let (mut replayed, mut restored) = (Workspace::default(), Workspace::default());
    for event in live.journal() {
        replayed.replay_run(event, &sources).unwrap();
        restored.restore_run(event).unwrap();
    }
    assert_eq!(replayed.journal(), live.journal());
    // The same bytes on another platform: written on x86-64, checked on aarch64 too.
    let written: Vec<u8> = live.journal().iter().flat_map(|e| common::unnamed(e)).collect();
    assert_eq!(
        fid_canon::digest_bytes(&written).to_string(),
        "sha256:0ce45ad4d8f5df7c622b13d77e05d6324e1d3cc2e06c1bcabe1c94370dcffa54"
    );
    assert_eq!(restored.journal(), live.journal());
    assert!(restored.reports.is_empty());
    for a in live.model.iter() {
        assert_eq!(replayed.model.get(&a.id()), Some(a));
        assert_eq!(restored.model.get(&a.id()), Some(a));
        restored.rehydrate(a.id(), &sources).unwrap();
        assert_eq!(restored.reports.get(&a.report().id).unwrap().digest(), a.report().digest);
        assert_eq!(restored.reports.diagnostics(&a.report().id), live.reports.diagnostics(&a.report().id));
    }

    let event = String::from_utf8(live.journal()[0].clone()).unwrap();
    let recorded = "\"iterations\":";
    let forged = event.replacen(recorded, "\"iterations\":1", 1);
    assert_ne!(event, forged);
    let mut w = Workspace::default();
    assert!(w.replay_run(forged.as_bytes(), &sources).is_err());
    let swapped = event.replace("point_to_plane\",\"reference", "point_to_point\",\"reference");
    assert_ne!(event, swapped);
    assert_eq!(w.restore_run(swapped.as_bytes()).unwrap_err().code, "replay_mismatch");
    assert!(w.journal().is_empty() && w.model.is_empty());
    // Other geometry under the same ID gives another result.
    let moved = self::sources([1e-4, -2e-4, 4e-4]);
    assert_eq!(w.replay_run(event.as_bytes(), &moved).unwrap_err().code, "replay_mismatch");
    let mut fresh = Workspace::default();
    fresh.restore_run(event.as_bytes()).unwrap();
    assert_eq!(fresh.rehydrate(key(0x40), &moved).unwrap_err().code, "report_changed");
}

/// The events of a project whose best-fits are of version 1.1.0 (recorded at commit 5d69d1289): solved again, they give the
/// same bytes, and nothing of what version 1.2.0 does besides.
#[test]
fn best_fits_of_version_1_1_are_solved_as_they_were() {
    let recorded = include_str!("../../../fixtures/aln/model/recorded/runs-5d69d1289.jsonl");
    let s = sources([1e-4, -2e-4, 3e-4]);
    let mut w = Workspace::default();
    for line in recorded.lines() {
        w.replay_run(line.as_bytes(), &s).unwrap();
    }
    let mut opened = Workspace::default();
    for line in recorded.lines() {
        opened.restore_run(line.as_bytes()).unwrap();
    }
    for a in opened.model.clone().iter() {
        opened.rehydrate(a.id(), &s).unwrap();
    }
    assert_eq!(recorded.matches("align.bestfit.point_to_plane@1.1.0").count(), 2);
}

/// The events of a project from before D-092 (recorded at commit 366946e56): it opens with the same bytes and the
/// same places. The residuals of a method that has changed since are refused by name, the others come back.
#[test]
fn a_project_of_an_earlier_version_opens() {
    let recorded = include_str!("../../../fixtures/aln/model/recorded/runs-366946e56.jsonl");
    let sources = sources([1e-4, -2e-4, 3e-4]);
    let mut w = Workspace::default();
    for line in recorded.lines() {
        w.restore_run(line.as_bytes()).unwrap();
    }
    assert_eq!(
        w.journal().iter().map(Vec::as_slice).collect::<Vec<_>>(),
        recorded.lines().map(str::as_bytes).collect::<Vec<_>>()
    );
    assert_eq!(w.model.len(), 7);
    let mut refused = 0;
    let statuses: Vec<_> = w.model.iter().map(|a| a.status().as_str()).collect();
    assert_eq!(statuses.iter().filter(|s| **s == "ok").count(), 6, "one fit was stopped early: {statuses:?}");
    for a in w.model.clone().iter() {
        match w.rehydrate(a.id(), &sources) {
            Ok(()) => assert_eq!(w.reports.get(&a.report().id).unwrap().digest(), a.report().digest),
            Err(e) => {
                let V::Str(why) = &e.detail else { panic!("{e:?}") };
                assert_eq!(e.code, "algorithm_changed");
                assert!(
                    a.algorithm().to_string().ends_with("@1.0.0")
                        && (why.contains("@1.1.0") || why.contains("classic@1.2.0")),
                    "{why}"
                );
                refused += 1;
            }
        }
    }
    assert_eq!(refused, 4, "two best-fits (D-092) and two 3-2-1 (the origin)");
    // Another scan: a fit of the earlier version is not solved by this one under the old name, and says why.
    let mut now = sources.clone();
    now.points.insert(key(1), cloud(&scan([5e-4, 0., 0.])));
    let entry = w.recompute(&[key(1)], Arc::new(now)).unwrap();
    let old = |i: &&fid_align::RecomputeItem| {
        let command = w.typed_command(i.id).unwrap();
        command.contains("run-bestfit")
    };
    let why: Vec<_> = entry.items.iter().filter(old).map(|i| (i.status, i.failure.as_deref())).collect();
    assert!(!why.is_empty(), "{entry:?}");
    assert!(why.iter().all(|w| *w == (AlignmentStatus::Failed, Some("algorithm_changed"))), "{why:?}");
}

/// A 3-2-1 of version 1.0.0 keeps the place that it had, and all that uses it says that its origin can be wrong. One of
/// three points was right, and so is one of this version.
#[test]
fn an_old_321_says_that_its_origin_can_be_wrong() {
    let recorded = include_str!("../../../fixtures/aln/model/recorded/runs-366946e56.jsonl");
    let mut w = Workspace::default();
    for line in recorded.lines() {
        w.restore_run(line.as_bytes()).unwrap();
    }
    let of = |mode: &str| {
        let line = recorded.lines().find(|l| l.contains("align.run_321@1") && l.contains(mode)).unwrap();
        let V::Obj(o) = parse(line.as_bytes()).unwrap() else { panic!() };
        let V::Str(id) = &o["entity"] else { panic!() };
        Uuid::parse(id).unwrap()
    };
    let (elements, points) = (of("\"primary\":"), of("three_points"));
    assert!(w.has_old_origin(elements) && !w.has_old_origin(points));
    let all = w.model.iter().filter(|a| w.has_old_origin(a.id())).count();
    assert_eq!(all, 1);
    assert_eq!(w.stamp(elements).unwrap().warnings(), [fid_align::OLD_321_ORIGIN]);
    let read = |w: &Workspace, id: Uuid| {
        let p = parse(format!(r#"{{"id":"{id}"}}"#).as_bytes()).unwrap();
        let V::Obj(o) = w.read(fid_align::GET_ALIGNMENT, &p).unwrap() else { panic!() };
        o.get(fid_align::OLD_321_ORIGIN).cloned()
    };
    assert!(matches!(read(&w, elements), Some(V::Str(why)) if why.contains("1.0.0") && why.contains("run-321")));
    assert_eq!(read(&w, points), None);
    // What is placed by it, a frame, and that frame after the alignment is deleted.
    let below = format!(
        r#"{{"form":"matrix4","order":"row_major","length_unit":"m","direction":"data_to_reference",
            "matrix":[1,0,0,0,0,1,0,0,0,0,1,0,0,0,0,1],"parent":"{elements}"}}"#
    );
    w.run_solver(SET_MATRIX, Some(key(0x60)), &parse(below.as_bytes()).unwrap(), &Sources::default(), ACTOR).unwrap();
    let frame = format!(r#"{{"name":"part","mode":"from_alignment","source":"{elements}"}}"#);
    w.execute("align.create_frame@1", Some(key(0x61)), &parse(frame.as_bytes()).unwrap()).unwrap();
    assert!(w.has_old_origin(key(0x60)) && w.frame_doubt(key(0x61)).old_origin);
    let gone = format!(r#"{{"alignment":"{elements}","mode":"re_parent"}}"#);
    w.execute("align.delete_alignment@1", None, &parse(gone.as_bytes()).unwrap()).unwrap();
    assert!(w.has_old_origin(key(0x60)) && w.frame_doubt(key(0x61)).old_origin);
    // A comparison that was made in the deleted one asks for it still.
    assert!(w.had_old_origin(elements) && !w.had_old_origin(points) && w.had_old_origin(key(0x61)));
}

/// A 3-2-1 of version 1.0.0 is not solved again by this version under the old name: another input leaves the place as it
/// was, and the recompute says that it failed.
#[test]
fn an_old_321_gets_no_new_place_from_a_recompute() {
    let recorded = include_str!("../../../fixtures/aln/model/recorded/runs-366946e56.jsonl");
    let mut w = Workspace::default();
    for line in recorded.lines().filter(|l| l.contains("align.run_321@1")) {
        w.restore_run(line.as_bytes()).unwrap();
    }
    let old = w.model.iter().find(|a| w.has_old_origin(a.id())).unwrap().clone();
    let mut now = sources([1e-4, -2e-4, 3e-4]);
    now.points.insert(key(5), cloud(&[[0.75, 0., 0.]]));
    let entry = w.recompute(&[key(5)], Arc::new(now)).unwrap();
    let items: Vec<_> = entry.items.iter().map(|i| (i.id, i.status, i.failure.as_deref())).collect();
    assert_eq!(items, [(old.id(), AlignmentStatus::Failed, Some("algorithm_changed"))]);
    let new = w.model.get(&old.id()).unwrap();
    assert_eq!((new.transform(), new.algorithm()), (old.transform(), old.algorithm()));
    assert!(w.has_old_origin(old.id()));
}

/// A changed input outdates what was solved with it and what hangs below; a recompute solves both again
/// and keeps their IDs, parameters and provenance (REQ-ALN.BFIT.ICP.CMD-006).
#[test]
fn a_changed_scan_recomputes_its_alignment_in_place() {
    let before = sources([1e-4, -2e-4, 3e-4]);
    let mut w = Workspace::default();
    let calls = calls();
    let (command, params) = &calls[0];
    let (top, below) = (key(0x50), key(0x51));
    w.run_solver(command, Some(top), params, &before, ACTOR).unwrap();
    let V::Obj(mut with_parent) = params.clone() else { panic!() };
    with_parent.insert("parent".into(), V::Str(top.to_string()));
    w.run_solver(command, Some(below), &V::Obj(with_parent), &before, ACTOR).unwrap();
    let old = [w.model.get(&top).unwrap().clone(), w.model.get(&below).unwrap().clone()];

    let mut now = before.clone();
    now.points.insert(key(1), cloud(&scan([5e-4, 0., 0.])));
    let digest =
        |id: &Uuid| now.points.get(id).map(|c| c.digest).or_else(|| Some(now.surfaces.as_ref()?.get(id)?.digest));
    let mut stale = w.clone();
    stale.mark_outdated(digest).unwrap();
    assert!(stale.model.iter().all(|a| a.status() == AlignmentStatus::Outdated));
    let mut same = w.clone();
    same.mark_outdated(|id| before.points.get(id).map(|c| c.digest).or(Some(old[0].inputs()[1].digest))).unwrap();
    assert!(same.model.iter().all(|a| a.status() == AlignmentStatus::Ok));

    let entry = w.recompute(&[key(1)], Arc::new(now.clone())).unwrap();
    assert_eq!(entry.items.iter().map(|i| i.id).collect::<Vec<_>>(), [top, below]);
    for a in &old {
        let new = w.model.get(&a.id()).unwrap().clone();
        assert_eq!((new.status(), new.params(), new.provenance()), (AlignmentStatus::Ok, a.params(), a.provenance()));
        assert_ne!(new.digest(), a.digest());
        w.rehydrate(a.id(), &now).unwrap_or_else(|e| panic!("{} of {top}: {e:?}", a.id()));
        assert!(w.reports.get(&new.report().id).is_some());
    }
    let t = w.model.get(&top).unwrap().transform().translation();
    assert!((t[0] + 5e-4).abs() < 1e-9 && t[1].abs() < 1e-9 && t[2].abs() < 1e-9, "{t:?}");
    // The one below starts from its parent, which is already there.
    assert!(w.model.get(&below).unwrap().transform().translation().iter().all(|x| x.abs() < 1e-9));

    now.points.remove(&key(1));
    let entry = w.recompute(&[key(1)], Arc::new(now)).unwrap();
    assert_eq!(entry.items[0].failure.as_deref(), Some("input_missing"));
    assert_eq!(entry.items[1].status, AlignmentStatus::Outdated);
}

/// The definitions name every stopping criterion with its default (REQ-ALN.BFIT.ICP.CMD-006).
#[test]
fn the_definitions_are_sorted_and_state_the_stopping_criteria() {
    let defs = runs::command_defs().unwrap();
    let ids: Vec<String> = defs.iter().map(|d| format!("{}@{}", d.id, d.major)).collect();
    // Every definition is that of a solver command or of one of the six that have no solver of their own.
    use fid_align::library::{RECALL_ALIGNMENT, SAVE_ALIGNMENT};
    let others = [
        fid_align::ADOPT_ALIGNMENT,
        fid_align::LIST_FRAMES,
        fid_align::COMPARE_ALIGNMENTS,
        fid_align::SET_ACTIVE,
        RECALL_ALIGNMENT,
        SAVE_ALIGNMENT,
    ];
    let solvers: Vec<&str> = ids.iter().map(String::as_str).filter(|id| !others.contains(id)).collect();
    assert_eq!(solvers, runs::COMMANDS);
    let fit = defs.iter().find(|d| d.id == "align.run_bestfit").unwrap();
    let properties = at(&fit.params_schema, "properties");
    for c in fid_align_solve::STOP_CRITERIA_DECL {
        let V::Str(text) = at(at(properties, c.name), "description") else { panic!() };
        assert!(text.contains(&format!("Default {}", c.default)), "{}: {text}", c.name);
    }
    let bytes = to_canonical_bytes(&fit.params_schema).unwrap();
    assert!(String::from_utf8(bytes).unwrap().contains(&format!("default {}", runs::POLICY_FRACTION)));
}

/// ALN.PRE.PAIRS AC-1, AC-2, AC-5 and AC-6 on `fixtures/aln/pre/pairs-block`.
#[test]
fn picked_pairs_bring_the_block_back() {
    let file = concat!(env!("CARGO_MANIFEST_DIR"), "/../../fixtures/aln/pre/pairs-block/pairs.json");
    let doc = parse(&std::fs::read(file).unwrap()).unwrap();
    let points = |v: &V| -> Vec<P3> {
        let V::Arr(rows) = v else { panic!() };
        rows.iter()
            .map(|r| {
                let V::Arr(r) = r else { panic!() };
                std::array::from_fn(|k| if let V::Num(x) = r[k] { x } else { panic!() })
            })
            .collect()
    };
    let run = |pairs: &V, preset: &str| {
        let params = V::Obj([("pairs".into(), pairs.clone()), ("preset".into(), V::Str(preset.into()))].into());
        let mut w = Workspace::default();
        w.run_solver(PICK_PAIRS, Some(key(1)), &params, &Sources::default(), ACTOR).unwrap();
        w
    };
    let exact = run(at(&doc, "exact"), "standard");
    let a = exact.model.get(&key(1)).unwrap();
    for (from, to) in points(at(&doc, "moved")).iter().zip(points(at(&doc, "corners"))) {
        let p = a.transform().apply_point(from).unwrap();
        assert!((0..3).all(|k| (p[k] - to[k]).abs() < 1e-12), "{p:?} {to:?}");
    }
    let report = exact.reports.get(&a.report().id).unwrap();
    assert_eq!(report.len(), 4);
    assert!(report.entries(0, 4).all(|e| e.residual.value().abs() < 1e-12));

    // The report of the noisy pairs is that of the solver, and its RMS that of the residuals.
    let noisy = run(at(&doc, "noisy"), "quick");
    let a = noisy.model.get(&key(1)).unwrap();
    let V::Arr(pairs) = at(&doc, "noisy") else { panic!() };
    let side = |k: &str| points(&V::Arr(pairs.iter().map(|p| at(p, k).clone()).collect()));
    let (measured, reference) = (side("measured"), side("reference"));
    let solved = fid_align_solve::point_pairs_rigid(&measured, &reference, None, None).unwrap();
    let report = noisy.reports.get(&a.report().id).unwrap();
    assert_eq!((report.digest(), report.len()), (solved.report.digest(), 4));
    let squares: f64 = measured
        .iter()
        .zip(&reference)
        .map(|(m, r)| {
            let p = a.transform().apply_point(m).unwrap();
            (0..3).map(|k| (p[k] - r[k]).powi(2)).sum::<f64>()
        })
        .sum();
    let rms = report.stats().rms().unwrap().value();
    assert!((rms - (squares / 4.0).sqrt()).abs() < 1e-15 && (2e-5..3e-4).contains(&rms), "{rms:e}");

    // Coarse shows on the alignment and on everything stamped with it.
    let read = |w: &Workspace| w.read("align.get_alignment@1", &json(&format!(r#"{{"id":"{}"}}"#, key(1)))).unwrap();
    assert_eq!((at(&read(&exact), "coarse"), at(&read(&noisy), "coarse")), (&V::Bool(false), &V::Bool(true)));
    assert_eq!(noisy.stamp(key(1)).unwrap().warnings(), ["coarse_alignment"]);
    assert!(exact.stamp(key(1)).unwrap().warnings().is_empty());
    let mut again = Workspace::default();
    again.replay_run(&noisy.journal()[0], &Sources::default()).unwrap();
    assert_eq!(again.journal(), noisy.journal());
}

/// ALN.BFIT.ICP.CMD AC-2: the digests of a local scope are those of ALN.BFIT.LOCAL.
#[test]
fn a_local_scope_records_the_digests_of_the_scope_resolution() {
    use fid_align::{resolve_scope, BestfitScope, ScopeSide, ScopeView, Selector};
    use fid_geo_sel::{Domain, EntityId, Selection};
    use fid_geo_types::GeometryElement;
    struct View(GeometryElement, GeometryElement);
    impl ScopeView for View {
        fn measured(&self) -> ScopeSide<'_> {
            ScopeSide { id: EntityId::from_bytes(*key(1).as_bytes()), element: &self.0, topology_count: None }
        }
        fn reference(&self) -> Option<ScopeSide<'_>> {
            Some(ScopeSide { id: EntityId::from_bytes(*key(2).as_bytes()), element: &self.1, topology_count: None })
        }
        fn selection(&self, _: EntityId) -> Option<&Selection> {
            None
        }
    }
    let sources = sources([1e-4, -2e-4, 3e-4]);
    // All but the last face, on both sides.
    let (points, faces) = ((0..44).collect::<Vec<u64>>(), (0..11).collect::<Vec<u64>>());
    let list = |v: &[u64]| v.iter().map(u64::to_string).collect::<Vec<_>>().join(",");
    let params = json(&format!(
        r#"{{"measured":"{}","reference":"{}","metric":"point_to_plane","scope":"local","measured_selection":[{}],"reference_selection":[{}]}}"#,
        key(1),
        key(2),
        list(&points),
        list(&faces)
    ));
    let made = Workspace::default().run_solver(BESTFIT_CMD, Some(key(9)), &params, &sources, ACTOR).unwrap();
    let mesh = sources.surfaces.as_ref().unwrap()[&key(2)].mesh.clone();
    let view = View(GeometryElement::PointSet(sources.points[&key(1)].points.clone()), GeometryElement::Mesh(mesh));
    let scope = BestfitScope::Local {
        measured: vec![Selector::indices(Domain::Points, &points).unwrap()],
        reference: vec![Selector::indices(Domain::Triangles, &faces).unwrap()],
    };
    let expected = resolve_scope(&view, &scope).unwrap();
    let record = at(&made, "record");
    for (k, digest) in [
        ("selector_digest", expected.selector_digest()),
        ("measured_set_digest", expected.measured_digest()),
        ("reference_set_digest", expected.reference_digest().unwrap()),
    ] {
        assert_eq!(at(record, k), &V::Str(digest.to_string()), "{k}");
    }
}

/// Noise on faces along the axes does not turn the part round: the fit gives either sign of a normal whose
/// first component is noise, and the alignment is the same but for that noise.
#[test]
fn the_sign_of_a_fitted_direction_does_not_flip_a_321() {
    let run = |e: f64, sign: f64| {
        let mut s = sources([0.0; 3]);
        let digest = s.points[&key(5)].digest;
        let plane = |n: P3, p: P3| FittedFeature::Plane { p, n: n.map(|x| x * sign) };
        for (n, feature) in [
            (3, plane([e, 0., 1.], [0., 0., 0.25])),
            (4, plane([e, 1., 0.], [0.1, 0., 0.1])),
            (6, plane([1., e, 0.], [0., 0.1, 0.1])),
        ] {
            s.features.insert(key(n), Feature { digest, feature, extent: None });
        }
        let p = format!(r#"{{"primary":"{}","secondary":"{}","tertiary":"{}"}}"#, key(3), key(4), key(5));
        let mut w = Workspace::default();
        w.run_solver(RUN_321, Some(key(7)), &json(&p), &s, ACTOR).unwrap();
        *w.model.get(&key(7)).unwrap().transform()
    };
    let exact = run(0.0, 1.0);
    for t in [run(1e-9, 1.0), run(-1e-9, 1.0), run(1e-9, -1.0), run(-1e-9, -1.0)] {
        for p in BOX {
            let (a, b) = (exact.apply_point(&p).unwrap(), t.apply_point(&p).unwrap());
            assert!((0..3).all(|k| (a[k] - b[k]).abs() < 1e-8), "{a:?} {b:?}");
        }
    }
}

/// A 3-2-1 can always be built from three elements that do not run the same way, and is not always what was meant.
#[test]
fn a_321_says_what_is_doubtful_about_it() {
    let run = |of: [&FittedFeature; 3], more: &str| {
        let mut s = Sources::default();
        for (n, feature) in of.into_iter().enumerate() {
            let digest = fid_types::Digest::from([n as u8 + 1; 32]);
            s.features.insert(key(n as u8 + 1), Feature { digest, feature: feature.clone(), extent: None });
        }
        let p = format!(r#"{{"primary":"{}","secondary":"{}","tertiary":"{}"{more}}}"#, key(1), key(2), key(3));
        let mut w = Workspace::default();
        let made = w.run_solver(RUN_321, Some(key(7)), &json(&p), &s, ACTOR)?;
        let mut again = Workspace::default();
        again.replay_run(&w.journal()[0], &s).unwrap();
        assert_eq!(again.journal(), w.journal());
        let V::Arr(doubts) = at(&made, "doubts") else { panic!() };
        let said: Vec<(String, String)> = doubts
            .iter()
            .map(|d| match (at(d, "code"), at(d, "text")) {
                (V::Str(c), V::Str(t)) => (c.clone(), t.clone()),
                other => panic!("{other:?}"),
            })
            .collect();
        let origin: P3 = {
            let V::Arr(o) = at(&made, "origin_world") else { panic!() };
            std::array::from_fn(|k| if let V::Num(x) = o[k] { x } else { panic!() })
        };
        Ok::<_, fid_align::workspace::EditError>((said, origin, *w.model.get(&key(7)).unwrap().transform()))
    };
    let plane = |p: P3, n: P3| {
        let l = n.iter().map(|x| x * x).sum::<f64>().sqrt();
        FittedFeature::Plane { p, n: n.map(|x| x / l) }
    };
    let top = plane([0.04, 0.02, 0.006], [0., 0., 1.]);
    let front = plane([0.03, 0., 0.003], [0., 1., 0.]);
    let end = plane([0.08, 0.02, 0.003], [1., 0., 0.]);
    let (said, origin, _) = run([&top, &front, &end], "").unwrap();
    assert!(said.is_empty() && (0..3).all(|k| (origin[k] - [0.08, 0., 0.006][k]).abs() < 1e-15), "{said:?} {origin:?}");

    // The back taken for the end by mistake: it runs along the front but for 0.2 degrees.
    let back = plane([0.04, 0.03, 0.003], [0.0035, 1., 0.]);
    let (said, origin, _) = run([&top, &front, &back], "").unwrap();
    assert!(origin[0] > 5.0);
    assert!(said.len() == 2 && said.iter().all(|s| s.0 == "unsure_origin"), "{said:?}");
    assert!(
        said[0].1.contains("tertiary") && said[0].1.contains("286 times") && said[1].1.contains("mm from"),
        "{said:?}"
    );

    // Elements whose place is not used.
    let bore = FittedFeature::Cylinder { p: [0.05, 0.02, 0.003], d: [0., 0., 1.], r: 0.004 };
    let (said, ..) = run([&bore, &front, &top], "").unwrap();
    assert!(
        said.len() == 1 && said[0].0 == "place_ignored" && said[0].1.contains("20.000 mm beside the secondary"),
        "{said:?}"
    );
    let middle = plane([0.03, 0.02, 0.003], [0., 1., 0.]);
    assert!(run([&bore, &middle, &top], "").unwrap().0.is_empty(), "the plane goes through the axis");
    let hole = FittedFeature::Circle3 { c: [0.05, 0.02, 0.006], n: [0., 0., 1.], r: 0.004 };
    let (said, ..) = run([&hole, &front, &end], "").unwrap();
    assert!(said.len() == 1 && said[0].0 == "place_ignored" && said[0].1.contains("primary element"), "{said:?}");

    // A line that passes the open direction: the origin is where both are nearest, and the gap is said.
    let edge = FittedFeature::Line3 { p: [0.08, 0.02, 0.0055], d: [0., 1., 0.] };
    let (said, origin, _) = run([&top, &front, &edge], "").unwrap();
    assert!(
        (origin[0] - 0.08).abs() < 1e-15 && said.len() == 1 && said[0].1.contains("0.500 mm"),
        "{said:?} {origin:?}"
    );

    // At 45 degrees between two axes a tilt of a millionth decides which way a plane looks, unless the call says it.
    let slope = |tilt: f64| plane([0.03, 0., 0.003], [1., -1. + tilt, 0.]);
    let [a, b] = [1e-6, -1e-6].map(|t| run([&top, &slope(t), &end], "").unwrap());
    assert!(a.0.iter().chain(&b.0).all(|s| s.0 == "unsure_direction" && s.1.contains("--secondary-direction")));
    assert!(
        (a.2.apply_point(&[0.; 3]).unwrap()[0] - b.2.apply_point(&[0.; 3]).unwrap()[0]).abs() > 1e-2,
        "turned round"
    );
    let looks = r#","secondary_direction":[1,-1,0]"#;
    let [a, b] = [1e-6, -1e-6].map(|t| run([&top, &slope(t), &end], looks).unwrap());
    assert!(a.0.is_empty() && b.0.is_empty());
    let (p, q) = (a.2.apply_point(&[0.; 3]).unwrap(), b.2.apply_point(&[0.; 3]).unwrap());
    assert!((0..3).all(|k| (p[k] - q[k]).abs() < 1e-6), "{p:?} {q:?}");
    let e = run([&top, &slope(0.0), &end], r#","secondary_direction":[1,1,0]"#).unwrap_err();
    assert!(e.code == "invalid_params" && format!("{e:?}").contains("secondary_direction"), "{e:?}");
}
