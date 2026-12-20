#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
use fid_canon::CValue as V;
use fid_dep::{EdgeIndex, ElementStates, RecomputeMode};
use fid_geo_cmd::{self as geo, FramePrincipal, GeoTx, SelectionRegistry, TreeEntry};
use fid_geo_sel::ResolveMode;
use fid_geo_types::{FrameRef, GeometryElement, Mesh, PointSet};
use fid_pick::{lasso::*, *};
use fid_project::{Bits, Observation, ReplaySource};
use fid_types::Digest;
use fid_uuid::Uuid;
use fid_view_state::state::{self, ViewState};
use std::collections::{BTreeMap, BTreeSet};
fn view() -> ViewState {
    state::parse_canonical(include_bytes!("../../../fixtures/viz/pick/lasso-cloud/main.json")).unwrap()
}
fn polygon() -> Vec<Pixel> {
    vec![(120., 400.), (300., 120.), (670., 185.), (870., 505.), (750., 767.), (358., 870.)]
}
fn cloud(mut seed: u32, count: usize) -> GeometryElement {
    let mut jitter = || {
        seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
        0.1 + 0.8 * f64::from(seed) / 4294967296.
    };
    let points: Vec<_> = (0..count)
        .map(|i| [(i % 1000) as f64 + jitter() - 500., 500. - (i / 1000 % 1000) as f64 - jitter(), 0.])
        .collect();
    GeometryElement::PointSet(PointSet::from_points(FrameRef::from_bytes([1; 16]), &points).unwrap())
}
fn hash(indices: &[u64]) -> String {
    let raw: Vec<_> = indices.iter().flat_map(|i| i.to_le_bytes()).collect();
    Digest::from_bytes(fid_canon::digest_bytes(&raw).0).to_string()
}
#[test]
fn million_points_and_retarget() {
    let mut session = Session::default();
    let id = Uuid::from_u128(2);
    session.saved_views.insert("main".into(), view());
    let q = LassoQuery::new(&view(), Shape::Polygon(polygon()), ResolveMode::Through, BTreeSet::from([id])).unwrap();
    for (seed, expected) in [
        (31, include_str!("../../../fixtures/viz/pick/lasso-cloud/through.sha256")),
        (9, include_str!("../../../fixtures/viz/pick/lasso-cloud/through-v2.sha256")),
    ] {
        session.targets.insert(id, Target::new(cloud(seed, 1_000_000), false).unwrap());
        let rows = q.resolve(&session.targets).unwrap();
        let members = rows[0].indices.as_ref().unwrap();
        assert_eq!(hash(members), expected.trim());
        let GeometryElement::PointSet(points) = &session.targets[&id].geometry else { panic!() };
        let poly = polygon();
        // Independent convex half-space test for every original point.
        let mut selected = members.iter().copied().peekable();
        for i in 0..points.len() {
            let [x, y, _] = points.point(i).unwrap();
            let inside = poly
                .iter()
                .zip(poly.iter().cycle().skip(1))
                .all(|(&(ax, ay), &(bx, by))| (bx - ax) * (500. - y - ay) - (by - ay) * (x + 500. - ax) >= 0.);
            assert_eq!(selected.peek() == Some(&i), inside);
            if inside {
                selected.next();
            }
        }
        assert_eq!(rows, q.resolve(&session.targets).unwrap());
        if seed == 31 {
            let encoded = include_str!("../../../fixtures/viz/pick/lasso-cloud/polygon.json");
            let result = session
                .invoke_cli(&[
                    "fid",
                    "view",
                    "resolve-lasso",
                    "--view",
                    "main",
                    "--polygon",
                    encoded,
                    "--mode",
                    "through",
                    "--json",
                ])
                .unwrap();
            let V::Obj(o) = result else { panic!() };
            assert_eq!(o.len(), 2);
            assert_eq!(o["query"], q.value());
            let V::Arr(results) = &o["results"] else { panic!() };
            let [V::Obj(row)] = results.as_slice() else { panic!() };
            assert_eq!(row["entity"], V::Str(id.to_string()));
            assert_eq!(row["domain"], V::Str("points".into()));
            assert_eq!(row["digest"], V::Str(rows[0].digest.to_string()));
            assert_eq!(row["count"], V::Num(members.len() as f64));
            let V::Arr(indices) = &row["indices"] else { panic!() };
            assert_eq!(indices.len(), members.len());
            assert!(indices.iter().zip(members).all(|(i, &j)| *i == V::Num(j as f64)));
        }
    }
}
#[test]
fn visible_uses_cpu_occluders() {
    let mut targets = Targets::new();
    for (i, z) in [0., -1.].into_iter().enumerate() {
        let mesh = Mesh::from_points(
            FrameRef::from_bytes([1; 16]),
            &[[-100., -100., z], [100., -100., z], [0., 100., z]],
            &[[0, 1, 2]],
        )
        .unwrap();
        targets.insert(Uuid::from_u128(i as u128 + 1), Target::new(GeometryElement::Mesh(mesh), false).unwrap());
    }
    let q = LassoQuery::new(
        &view(),
        Shape::Rectangle((300., 300.), (700., 700.)),
        ResolveMode::visible_default(),
        targets.keys().copied().collect(),
    )
    .unwrap();
    let rows = q.resolve(&targets).unwrap();
    assert_eq!(rows[0].count, 1);
    assert_eq!(rows[1].count, 0);
    let mut hidden = view();
    hidden.visibility.push(fid_view_state::state::VisibilityRule { entity: Uuid::from_u128(1), visible: false });
    let session = Session { targets, saved_views: BTreeMap::from([("main".into(), hidden)]), ..Default::default() };
    let params =
        fid_canon::parse(br#"{"view":"main","polygon":[[300,300],[700,700]],"shape":"rectangle","mode":"visible"}"#)
            .unwrap();
    let response = session.invoke_mcp("view_resolve_lasso", &params).unwrap();
    let repeat = session.invoke_mcp("view_resolve_lasso", &params).unwrap();
    assert_eq!(fid_canon::to_canonical_bytes(&response).unwrap(), fid_canon::to_canonical_bytes(&repeat).unwrap());
    let V::Obj(o) = response else { panic!() };
    let V::Obj(query) = &o["query"] else { panic!() };
    let id = V::Str(Uuid::from_u128(2).to_string());
    assert_eq!(query["targets"], V::Arr(vec![id.clone()]));
    assert_eq!(query["mode"], V::Str("visible".into()));
    let V::Arr(results) = &o["results"] else { panic!() };
    let [V::Obj(row)] = results.as_slice() else { panic!() };
    assert_eq!(row["entity"], id);
    assert_eq!(row["domain"], V::Str("triangles".into()));
    assert_eq!(row["indices"], V::Arr(vec![V::Num(0.)]));
}
#[test]
fn visible_preview_commit_and_replay_share_the_same_scene() {
    for subset in [false, true] {
        let mut journal = vec![];
        let mut ids = vec![];
        for replay in [false, true] {
            let mut tree = BTreeMap::<Uuid, TreeEntry>::new();
            let mut edges = EdgeIndex::new();
            let mut states = ElementStates::new();
            let mut source = ReplaySource::new(
                (1..=16u64)
                    .flat_map(|i| {
                        [
                            Observation::NowMs(1_700_000_000_000 + i),
                            Observation::RandomBits(Bits::new(74, u128::from(i)).unwrap()),
                        ]
                    })
                    .collect(),
            );
            let mut tx = GeoTx {
                tree: &mut tree,
                edges: &mut edges,
                states: &mut states,
                source: &mut source,
                mode: RecomputeMode::Manual,
                namespace: Uuid::from_u128(123),
            };

            let mut targets = Targets::new();
            let mut layers = vec![];
            for z in [0., -1.] {
                let mesh = Mesh::from_points(
                    FrameRef::from_bytes([1; 16]),
                    &[[-100., -100., z], [100., -100., z], [0., 100., z]],
                    &[[0, 1, 2]],
                )
                .unwrap();
                let element = GeometryElement::Mesh(mesh);
                let id = geo::register_element(&mut tx, element.clone(), geo::IdOrigin::New).unwrap().id;
                targets.insert(id, Target::new(element, false).unwrap());
                layers.push(id);
            }
            let scene: BTreeSet<_> = targets.keys().copied().collect();
            let wanted = if subset { BTreeSet::from([layers[1]]) } else { scene.clone() };
            let query = LassoQuery::new(
                &view(),
                Shape::Rectangle((300., 300.), (700., 700.)),
                ResolveMode::visible_default(),
                wanted,
            )
            .unwrap()
            .with_occluders(scene)
            .unwrap();
            let preview = query.resolve(&targets).unwrap();
            let mut registry = SelectionRegistry::new();
            if replay {
                geo::replay_sel_journal(&mut registry, &mut tx, &journal).unwrap();
            } else {
                let committed = query
                    .commit(&mut registry, &mut tx, &mut journal, &FramePrincipal::Human { id: "user:alex".into() })
                    .unwrap();
                for (a, b) in preview.iter().zip(&committed) {
                    assert_eq!((a.entity, a.count, a.digest), (b.target, b.count, b.digest));
                    assert_eq!(b.count, u64::from(b.target == layers[0]));
                    ids.push(b.id);
                }
                let V::Obj(query) = query.value() else { panic!() };
                let V::Arr(polygons) = &query["polygons"] else { panic!() };
                for entry in &journal {
                    let V::Obj(args) = &entry.args else { panic!() };
                    assert_eq!(args["lasso"], polygons[0]);
                }
            }
            assert_eq!(ids.len(), preview.len());
            for (id, row) in ids.iter().zip(&preview) {
                let stored = &registry.get(id).unwrap().selection;
                assert_eq!(stored.content_digest().unwrap().to_digest(), row.digest);
            }
        }
    }
}

#[test]
fn brush_uses_native_geo_commands() {
    let mut tree = BTreeMap::<Uuid, TreeEntry>::new();
    let mut edges = EdgeIndex::new();
    let mut states = ElementStates::new();
    let mut source = ReplaySource::new(
        (1..=16u64)
            .flat_map(|i| {
                [
                    Observation::NowMs(1_700_000_000_000 + i),
                    Observation::RandomBits(Bits::new(74, u128::from(i)).unwrap()),
                ]
            })
            .collect(),
    );
    let mut tx = GeoTx {
        tree: &mut tree,
        edges: &mut edges,
        states: &mut states,
        source: &mut source,
        mode: RecomputeMode::Manual,
        namespace: Uuid::from_u128(123),
    };
    let elem = cloud(31, 10_000);
    let id = geo::register_element(&mut tx, elem, geo::IdOrigin::New).unwrap().id;
    let q = LassoQuery::new(
        &view(),
        Shape::Brush { centres: vec![(200., 5.), (500., 5.)], radius: 22. },
        ResolveMode::Through,
        BTreeSet::from([id]),
    )
    .unwrap();
    let mut journal = vec![];
    let result = q
        .commit(&mut SelectionRegistry::new(), &mut tx, &mut journal, &FramePrincipal::Human { id: "user:alex".into() })
        .unwrap();
    assert!(result[0].count > 0);
    let V::Obj(query) = q.value() else { panic!() };
    let V::Arr(polygons) = &query["polygons"] else { panic!() };
    assert_eq!(polygons.len(), 2);
    for (entry, poly) in journal.iter().zip(polygons) {
        let V::Obj(params) = &entry.args else { panic!() };
        assert_eq!(params["camera"], query["camera"]);
        assert_eq!(&params["lasso"], poly);
        assert_eq!(params["mode"], query["mode"]);
    }
    assert_eq!(
        journal.iter().map(|e| e.command.as_str()).collect::<Vec<_>>(),
        [geo::RESOLVE_SELECTION, geo::RESOLVE_SELECTION, geo::COMBINE_SELECTION]
    );
    let args = String::from_utf8(fid_canon::to_canonical_bytes(&journal[0].args).unwrap()).unwrap();
    assert!(args.contains("camera") && args.contains("lasso"));
    assert!(!args.contains("render_id") && !args.contains("buffer"));
}
#[test]
#[ignore = "requires reference hardware and memory for 100 million points"]
fn lasso_1e8_through() {
    let id = Uuid::from_u128(1);
    let targets = Targets::from([(id, Target::new(cloud(31, 100_000_000), false).unwrap())]);
    let q = LassoQuery::new(&view(), Shape::Polygon(polygon()), ResolveMode::Through, BTreeSet::from([id])).unwrap();
    let start = std::time::Instant::now();
    let rows = q.resolve(&targets).unwrap();
    eprintln!("lasso_1e8_through {:?}, {} selected", start.elapsed(), rows[0].count);
}
