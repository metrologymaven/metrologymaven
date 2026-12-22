//! End-to-end acceptance tests at the alignment project boundary.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
use fid_align::{rps_run::*, workspace::Workspace, Alignment, AlignmentStatus, PrincipalKind, SolverRegistry};
use fid_canon::CValue as V;
use fid_dep::{EdgesSet, ElementState};
use fid_geo_dist::MeshTarget;
use fid_geo_index::PrimitiveBvh;
use fid_geo_types::{FrameRef, Mesh};
use fid_types::Digest;
use fid_uuid::Uuid;
use std::{collections::BTreeMap, sync::Arc};
fn actor() -> Actor<'static> {
    Actor { principal: "operator:test", kind: PrincipalKind::Human, session: None }
}
fn uid(i: usize) -> Uuid {
    Uuid::from_u128(0x52bdf615_0153_7098_9000_000000000000 + i as u128)
}
fn object(v: &V) -> &BTreeMap<String, V> {
    let V::Obj(o) = v else { panic!() };
    o
}
fn values(v: &V) -> &[V] {
    let V::Arr(o) = v else { panic!() };
    o
}
fn num(v: &V) -> f64 {
    let V::Num(n) = v else { panic!() };
    *n
}
fn xyz(v: &V) -> [f64; 3] {
    let a = values(v);
    [num(&a[0]), num(&a[1]), num(&a[2])]
}
fn obj<const N: usize>(items: [(&str, V); N]) -> V {
    V::Obj(items.into_iter().map(|(k, v)| (k.into(), v)).collect())
}
fn s(x: &str) -> V {
    V::Str(x.into())
}
fn key(i: usize) -> V {
    s(&uid(i).to_string())
}
fn load(data: &[u8]) -> V {
    fid_canon::parse(data).unwrap()
}
fn register(w: &mut Workspace, i: usize) {
    w.edges.apply(&[EdgesSet::new(uid(i), vec![]).unwrap()]).unwrap();
    w.states.insert(uid(i), ElementState::Current);
}
fn replay(before: &Workspace, after: &Workspace, data: &Sources) {
    // The same call as version 1.0.0 recorded it (D-091): it opens with that rule and gives the same bytes.
    let recorded = include_str!("../../../fixtures/aln/model/recorded/rps-66993f337.jsonl");
    let params = |e: &[u8]| object(&load(e))["params"].clone();
    let now = params(after.journal().last().unwrap());
    let old: Vec<_> = recorded.lines().filter(|l| params(l.as_bytes()) == now).collect();
    assert_eq!(old.len(), 1);
    let mut then = before.clone();
    then.replay_rps(old[0].as_bytes(), data).unwrap();
    assert_eq!(then.journal().last().unwrap(), old[0].as_bytes());
    assert!(then.model.get(&uid(200)).unwrap().algorithm().to_string().ends_with("@1.0.0"));
    let mut registry = SolverRegistry::new();
    then.register_rps(&mut registry, Arc::new(data.clone())).unwrap();
    let digest = then.model.get(&uid(200)).unwrap().digest();
    let input = then.model.get(&uid(200)).unwrap().inputs()[0].id;
    then.model.recompute(&[input], &registry, data, &then.edges).unwrap();
    assert_eq!(then.model.get(&uid(200)).unwrap().digest(), digest, "solved again by its own rule");

    let mut same = before.clone();
    same.replay_rps(after.journal().last().unwrap(), data).unwrap();
    assert_eq!(after.journal(), same.journal());
    assert_eq!(after.model, same.model);
    assert_eq!(same.edges.digest(), after.edges.digest());
    let item = after.model.get(&uid(200)).unwrap();
    assert_eq!(Alignment::from_json(&item.to_json().unwrap()).unwrap(), *item);
    assert_eq!(after.reports.get(&item.report().id).unwrap().digest(), item.report().digest);
}
fn block(noisy: bool) -> (Workspace, Sources, BTreeMap<String, V>) {
    let mut data = Sources::default();
    let mut w = Workspace::default();
    let mut p = BTreeMap::new();
    let fixture = load(include_bytes!("../../../fixtures/aln/rps/iter/block_321.fidproj"));
    for (i, v) in values(&object(&fixture)["points"]).iter().enumerate() {
        let h = object(v);
        if !noisy && h["name"] == s("p4") {
            continue;
        }
        let V::Str(ref group) = h["group"] else { panic!() };
        let V::Arr(items) = p.entry(group.clone()).or_insert(V::Arr(vec![])) else { panic!() };
        items.push(obj([("point", key(i))]));
        data.hits.insert(
            uid(i),
            Hit {
                digest: Digest::from_bytes([i as u8; 32]),
                measured: xyz(&h[if noisy { "noisy" } else { "measured" }]),
                nominal: xyz(&h["nominal"]),
                direction: xyz(&h["direction"]),
            },
        );
        register(&mut w, i);
    }
    (w, data, p)
}
#[test]
fn iterative_block_and_noisy_overconstraint() {
    for noisy in [false, true] {
        let (mut w, data, p) = block(noisy);
        let before = w.clone();
        let result = w.run_rps(ITERATIVE, Some(uid(200)), &V::Obj(p), &data, actor()).unwrap();
        let r = object(&result);
        assert_eq!(r["status"], s("converged"));
        assert_eq!(r["rederive"], s("along_nominal"));
        assert_eq!(object(&r["rms"]).len(), 3);
        assert!(!values(&r["history"]).is_empty());
        assert_eq!(r["mode"], s(if noisy { "least_squares" } else { "exact" }));
        if !noisy {
            for d in values(&r["deviations"]) {
                assert!(num(d).abs() <= 1e-9)
            }
        }
        assert_eq!(w.journal().len(), 1);
        replay(&before, &w, &data);
        let mut registry = SolverRegistry::new();
        w.register_rps(&mut registry, Arc::new(data.clone())).unwrap();
        let prior = w.model.get(&uid(200)).unwrap().digest();
        w.model.recompute(&[uid(0)], &registry, &data, &w.edges).unwrap();
        assert_eq!(w.model.get(&uid(200)).unwrap().digest(), prior);
    }
}
/// The journal has a run below an alignment that counts as outdated only by the rules of today. The project
/// opens, and a new run there is refused.
#[test]
fn a_recorded_run_opens_below_an_outdated_parent() {
    let (mut w, data, mut p) = block(false);
    let identity = |i: usize, parent: V| {
        let rows = (0..16).map(|k| V::Num(if k % 5 == 0 { 1. } else { 0. })).collect();
        let v = obj([
            ("form", s("matrix4")),
            ("order", s("row_major")),
            ("length_unit", s("m")),
            ("direction", s("data_to_reference")),
            ("matrix", V::Arr(rows)),
            ("parent", parent),
        ]);
        (uid(i), v)
    };
    for (i, parent) in [(100, V::Null), (101, key(100)), (102, key(101))] {
        let (k, mut v) = identity(i, parent.clone());
        if let (V::Obj(o), V::Null) = (&mut v, &parent) {
            o.remove("parent");
        }
        w.run_solver(fid_align::SET_MATRIX, Some(k), &v, &Sources::default(), actor()).unwrap();
    }
    p.insert("parent".into(), key(102));
    let mut then = w.clone();
    then.run_rps(ITERATIVE, Some(uid(200)), &V::Obj(p.clone()), &data, actor()).unwrap();
    let delete = obj([("alignment", key(100)), ("mode", s("re_parent"))]);
    w.execute("align.delete_alignment@1", None, &delete).unwrap();
    assert_eq!(w.model.get(&uid(102)).unwrap().status(), AlignmentStatus::Outdated);
    let e = w.run_rps(ITERATIVE, Some(uid(200)), &V::Obj(p), &data, actor()).unwrap_err();
    assert_eq!(e.code, "parent_unusable");
    // The result gives the place in the root frame, the event does not: older projects have none there.
    assert!(!String::from_utf8_lossy(then.journal().last().unwrap()).contains("root_transform"));
    w.replay_rps(then.journal().last().unwrap(), &data).unwrap();
    assert!(w.model.get(&uid(200)).is_some());
}
#[test]
fn iterative_short_group_and_limit() {
    let (mut w, data, mut p) = block(false);
    let mut bad = p.clone();
    bad.insert("secondary".into(), V::Arr(vec![obj([("point", key(4))])]));
    let e = w.run_rps(ITERATIVE, Some(uid(200)), &V::Obj(bad), &data, actor()).unwrap_err();
    assert_eq!(e.code, "insufficient_group_points");
    assert_eq!(e.detail, s("secondary"));
    assert!(w.model.is_empty());
    assert!(w.journal().is_empty());
    p.insert("max_iterations".into(), V::Num(1.));
    let result = w.run_rps(ITERATIVE, Some(uid(200)), &V::Obj(p), &data, actor()).unwrap();
    assert_eq!(object(&result)["stop_reason"], s("max_iterations"));
    assert_eq!(w.model.get(&uid(200)).unwrap().status(), AlignmentStatus::NotConverged);
}
#[test]
fn panel_hits_error_preview_commit_replay() {
    let fixture = load(include_bytes!("../../../fixtures/aln/rps/vector/panel_hits.json"));
    let spec = load(include_bytes!("../../../fixtures/aln/rps/vector/panel_hits.fidproj"));
    let panel = object(&fixture);
    let case = object(values(&panel["cases"]).iter().find(|v| object(v)["name"] == object(&spec)["case"]).unwrap());
    let mut data = Sources::default();
    let mut w = Workspace::default();
    let mut points = vec![];
    for (i, v) in values(&panel["points"]).iter().enumerate() {
        let mut row = object(v).clone();
        register(&mut w, i);
        data.hits.insert(
            uid(i),
            Hit {
                digest: Digest::from_bytes([i as u8; 32]),
                measured: xyz(&values(&case["hits"])[i]),
                nominal: xyz(&row["nominal"]),
                direction: xyz(&row["vector"]),
            },
        );
        row.insert("locked".into(), values(&case["locked"])[i].clone());
        row.insert("source".into(), obj([("Hit", obj([("element", key(i))]))]));
        points.push(V::Obj(row));
    }
    let mut bad = points.clone();
    let V::Obj(first) = &mut bad[0] else { panic!() };
    first.insert("vector".into(), V::Arr(vec![V::Num(0.), V::Num(0.), V::Num(0.9)]));
    let err = w.run_rps(VECTOR, Some(uid(200)), &obj([("points", V::Arr(bad))]), &data, actor()).unwrap_err();
    assert_eq!(err.code, "invalid_vector");
    let preview = w
        .run_rps(VECTOR, None, &obj([("points", V::Arr(points.clone())), ("dry_run", V::Bool(true))]), &data, actor())
        .unwrap();
    assert!(w.model.is_empty());
    assert!(w.journal().is_empty());
    assert_eq!(values(&object(&preview)["deviations"]).len(), points.len());
    let before = w.clone();
    let result = w.run_rps(VECTOR, Some(uid(200)), &obj([("points", V::Arr(points))]), &data, actor()).unwrap();
    assert_eq!(object(&preview)["transform"], object(&result)["transform"]);
    assert_eq!(object(&result)["status"], s("converged"));
    assert_eq!(w.model.len(), 1);
    assert_eq!(w.journal().len(), 1);
    let t = w.model.get(&uid(200)).unwrap().transform();
    let origin = t.apply_point(&[0.; 3]).unwrap();
    for (x, y) in origin.into_iter().zip(xyz(&case["expected_translation"])) {
        assert!((x - y).abs() <= 1e-12)
    }
    for (row, expect) in t.rotation().into_iter().zip(values(&case["expected_rotation"])) {
        for (x, y) in row.into_iter().zip(xyz(expect)) {
            assert!((x - y).abs() <= 1e-12)
        }
    }
    replay(&before, &w, &data);
}
#[test]
fn surface_provider_and_iteration_limit() {
    let fixture = load(include_bytes!("../../../fixtures/aln/rps/vector/panel_mesh.json"));
    let panel = object(&fixture);
    let mut w = Workspace::default();
    let mut data = Sources::default();
    register(&mut w, 1);
    let points = values(&panel["points"])
        .iter()
        .map(|v| {
            let mut o = object(v).clone();
            o.insert("source".into(), obj([("Surface", obj([("mesh", key(1))]))]));
            V::Obj(o)
        })
        .collect();
    let params = obj([("points", V::Arr(points)), ("max_iterations", V::Num(1.))]);
    let err = w.run_rps(VECTOR, Some(uid(200)), &params, &data, actor()).unwrap_err();
    assert_eq!(err.code, "source_unavailable");
    assert!(w.journal().is_empty());
    let verts: Vec<_> = values(&panel["vertices"]).iter().map(xyz).collect();
    let tris: Vec<_> = values(&panel["triangles"]).iter().map(|v| xyz(v).map(|n| n as u64)).collect();
    let frame = FrameRef::from_bytes([7; 16]);
    let mesh = Mesh::from_points(frame, &verts, &tris).unwrap();
    let bvh = PrimitiveBvh::build(&mesh, &(0..tris.len() as u64).collect::<Vec<_>>(), 1).unwrap();
    MeshTarget::new(&mesh, &bvh).unwrap();
    data.surfaces =
        Some(BTreeMap::from([(uid(1), Arc::new(Surface { digest: Digest::from_bytes([9; 32]), frame, mesh, bvh }))]));
    let before = w.clone();
    let result = w.run_rps(VECTOR, Some(uid(200)), &params, &data, actor()).unwrap();
    let shown = object(&result);
    assert_eq!((&shown["status"], &shown["estimated_rest_m"]), (&s("not_converged"), &V::Null));
    assert!(matches!(&shown["advice"], V::Str(a) if a.contains("raise max_iterations")), "{:?}", shown["advice"]);
    assert_eq!(w.model.len(), 1);
    replay(&before, &w, &data);
    // On a surface the default leaves no more than 1e-9 m (D-091).
    let V::Obj(mut free) = params else { panic!() };
    free.remove("max_iterations");
    let mut w = before.clone();
    let result = w.run_rps(VECTOR, Some(uid(200)), &V::Obj(free), &data, actor()).unwrap();
    let shown = object(&result);
    assert_eq!((&shown["status"], &shown["advice"]), (&s("converged"), &V::Null));
    assert!(num(&shown["estimated_rest_m"]) <= 1e-9 && values(&shown["unsettled"]).is_empty());
    assert!(values(&shown["deviations"])
        .iter()
        .zip(values(&panel["points"]))
        .all(|(d, p)| { object(p)["locked"] != V::Bool(true) || num(d).abs() <= 1e-9 }));
    replay(&before, &w, &data);
}

#[test]
fn cli_and_mcp_record_the_same_alignment() {
    use fid_align::workspace::adapter::Invocation;
    let (mut cli, data, params) = block(false);
    let labels = BTreeMap::from([
        ("p1".into(), uid(0)),
        ("p2".into(), uid(1)),
        ("p3".into(), uid(2)),
        ("s1".into(), uid(4)),
        ("s2".into(), uid(5)),
        ("t1".into(), uid(6)),
    ]);
    let input = Invocation {
        entity: Some(uid(200)),
        actor: actor(),
        sources: &data,
        labels: &labels,
        documents: &BTreeMap::new(),
    };
    let mut mcp = cli.clone();
    let a = input
        .cli(
            &mut cli,
            &["run-321-iterative", "--primary", "p1,p2,p3", "--secondary", "s1,s2", "--tertiary", "t1", "--json"],
        )
        .unwrap();
    let b = input.mcp(&mut mcp, "align_run_321_iterative", &V::Obj(params)).unwrap();
    assert_eq!(a, b);
    assert_eq!(cli.journal(), mcp.journal());
}

/// The transform of an RPS run is relative to its parent, and the result also gives it in the root frame.
#[test]
fn a_run_below_a_parent_gives_both_places() {
    let (mut w, data, mut p) = block(false);
    let rows = (0..16).map(|k| V::Num(if k == 3 { 2. } else { f64::from(u8::from(k % 5 == 0)) })).collect();
    let shift = obj([
        ("form", s("matrix4")),
        ("order", s("row_major")),
        ("length_unit", s("mm")),
        ("direction", s("data_to_reference")),
        ("matrix", V::Arr(rows)),
    ]);
    w.run_solver(fid_align::SET_MATRIX, Some(uid(100)), &shift, &Sources::default(), actor()).unwrap();
    p.insert("parent".into(), key(100));
    let result = w.run_rps(ITERATIVE, Some(uid(200)), &V::Obj(p), &data, actor()).unwrap();
    let written = load(&fid_canon::to_canonical_bytes(&result).unwrap());
    let place = |k: &str| fid_align::element::transform_from(&object(&written)[k]).unwrap();
    assert_eq!(place("transform"), *w.model.get(&uid(200)).unwrap().transform());
    assert_eq!(place("root_transform"), fid_align::compose_to_root(&w.model, uid(200)).unwrap());
    assert_ne!(place("transform"), place("root_transform"));
}
