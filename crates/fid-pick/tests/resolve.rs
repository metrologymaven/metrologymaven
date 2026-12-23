//! A real headless colour/ID frame, refined against the independent CPU mesh.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
use fid_canon::CValue as V;
use fid_geo_types::{FrameRef, GeometryElement, Mesh as CpuMesh, PointSet};
use fid_pick::{selset::args::*, *};
use fid_render::{
    headless::{HeadlessError, Options, Renderer},
    scene::idtab::*,
};
use fid_render_oracle::fixtures::{cube, ortho, plane};
use fid_shell::palette::forms::{CommandForm, FieldValue, FormSpec, QuantityCatalog};
use fid_types::CommandId;
use fid_view_state::{draw::*, state};
use std::collections::BTreeMap;

fn sphere() -> Mesh {
    let mut m = plane(1, 0., [0.8; 3]);
    m.vertices.clear();
    m.triangles.clear();
    for i in 0..=101 {
        let (v, z) = (f64::from(i) * std::f64::consts::PI / 101.).sin_cos();
        let meridians = if i == 0 || i == 101 { 1 } else { 100 };
        for j in 0..meridians {
            let (y, x) = (f64::from(j) * std::f64::consts::TAU / 100.).sin_cos();
            let n = [x * v, y * v, z];
            m.vertices.push(Vertex::at(n.map(|s| s * 0.05), n));
        }
    }
    let mut add = |corners| {
        m.triangles.push(Triangle {
            corners,
            id: [1, m.triangles.len() as u32],
            colour: [0.3, 0.7, 0.9],
            paint: Default::default(),
        })
    };
    for j in 0..100 {
        let k = (j + 1) % 100;
        add([0, 1 + j, 1 + k]);
        for i in 0..99 {
            let a = 1 + i * 100 + j;
            let b = 1 + i * 100 + k;
            add([a, a + 100, b]);
            add([b, a + 100, b + 100]);
        }
        add([9901 + k, 9901 + j, 10001]);
    }
    assert_eq!(m.triangles.len(), 20_000);
    m
}
fn software() -> Option<Renderer> {
    match Renderer::new(true) {
        Ok(g) => Some(g),
        Err(HeadlessError::NoAdapter) if !cfg!(windows) => {
            fid_render_oracle::gate::unchecked("a test of picking").unwrap();
            None
        }
        Err(e) => panic!("{e:?}"),
    }
}
#[test]
fn sphere_front_and_background() {
    let Some(mut gpu) = software() else { return };
    let mut scene = Scene::default();
    scene.meshes.push(sphere());
    let mut floor = plane(2, -0.05, [0.3; 3]);
    for v in &mut floor.vertices {
        v.position[0] *= 0.08;
        v.position[1] *= 0.08;
    }
    scene.meshes.push(floor);
    let view = state::parse_canonical(include_bytes!("../../../fixtures/viz/pick-sphere-plane/front.json")).unwrap();
    let mut table = IdTable::new();
    let mut session = Session::default();
    for mesh in &scene.meshes {
        let rid = table.register(Some(Identity::Entity(mesh.entity))).unwrap();
        assert_eq!(rid.get(), mesh.triangles[0].id[0]);
        let verts: Vec<_> = mesh.vertices.iter().map(|v| v.position).collect();
        let faces: Vec<_> = mesh.triangles.iter().map(|t| t.corners.map(u64::from)).collect();
        let cpu = CpuMesh::from_points(FrameRef::from_bytes([1; 16]), &verts, &faces).unwrap();
        session.targets.insert(mesh.entity, Target::new(GeometryElement::Mesh(cpu), false).unwrap());
    }
    let image =
        gpu.render(&scene, &view, [1920, 1080], Options { force_software: true, ..Default::default() }).unwrap();
    session.frames.insert("front".into(), Frame::capture(view, image, table).unwrap());
    let hit = session.pick("front", 960, 540, Neighbourhood::One).unwrap().unwrap();
    let m = &scene.meshes[0];
    assert_eq!(hit.entity, m.entity);
    let [a, b, c] = m.triangle(&m.triangles[hit.sub as usize]).unwrap().map(|v| v.position);
    let [u, v] = hit.uv.unwrap();
    assert!(u >= 0. && v >= 0. && u + v <= 1.);
    for i in 0..3 {
        assert!((hit.point_m[i] - (a[i] * (1. - u - v) + b[i] * u + c[i] * v)).abs() < 1e-9);
    }
    let result = session
        .invoke_cli(&["fid", "view", "pick-point", "--view", "front", "--x", "960", "--y", "540", "--json"])
        .unwrap();
    let V::Obj(o) = &result else { panic!() };
    assert_eq!(o.keys().map(String::as_str).collect::<Vec<_>>(), ["entity", "point_m", "sub", "uv"]);
    let args = fid_canon::parse(br#"{"view":"front","x":960,"y":540}"#).unwrap();
    assert_eq!(session.replay("view_pick_point", &args, &result), fid_replay::ReplayOutcome::Identical);
    assert_eq!(session.pick("front", 0, 0, Neighbourhood::Five).unwrap(), None);
    assert_eq!(session.pick("missing", 0, 0, Neighbourhood::One), Err(Error::UnknownView));
}
#[test]
fn generated_form_only_commits_to_the_draft() {
    let Some(mut gpu) = software() else { return };
    let mut view = ortho(301, 301);
    view.camera.projection = state::Projection::Ortho { height_m: 3.01 };
    let m = cube();
    let verts = [m.vertices[4].position, m.vertices[7].position];
    let scene = Scene {
        meshes: vec![],
        points: vec![(
            m.entity,
            verts
                .into_iter()
                .enumerate()
                .map(|(i, position)| Sprite { id: [1, i as u32], position, colour: [1.; 3], size_px: 4 })
                .collect(),
        )],
        lines: vec![],
    };
    let image = gpu.render(&scene, &view, [301, 301], Options { force_software: true, ..Default::default() }).unwrap();
    let mut ids = IdTable::new();
    ids.register(Some(Identity::Entity(m.entity))).unwrap();
    let mut session = Session::default();
    session.frames.insert("main".into(), Frame::capture(view, image, ids).unwrap());
    let target = Target::new(
        GeometryElement::PointSet(PointSet::from_points(FrameRef::from_bytes([0; 16]), &verts).unwrap()),
        false,
    )
    .unwrap();
    session.targets.insert(m.entity, target);
    let pair=fid_canon::parse(br#"{"x-ui":{"pick":"pick:point_pair"},"type":"array","maxItems":2,"items":{"type":"object","additionalProperties":false,"properties":{"entity":{"type":"string"},"point_m":{"type":"array","maxItems":3,"items":{"type":"number"}}}}}"#).unwrap();
    let feature = fid_canon::parse(br#"{"x-ui":{"pick":"pick:feature"},"type":"string"}"#).unwrap();
    let fields = V::Obj(BTreeMap::from([("pair".into(), pair.clone()), ("datum".into(), feature.clone())]));
    let schema = V::Obj(BTreeMap::from([
        ("type".into(), V::Str("object".into())),
        ("properties".into(), fields),
        ("additionalProperties".into(), V::Bool(false)),
    ]));
    let c = QuantityCatalog::geo_frame();
    let mut draft =
        CommandForm::new(FormSpec::from_schema(CommandId::parse("test.measure@1").unwrap(), &schema, &c).unwrap(), c);
    let mut binder = Binder::new(&draft, "pair", &pair).unwrap();
    assert_eq!(binder.click(&mut draft, &session, "main", 50, 250).unwrap(), Prompt::PickSecond);
    assert_eq!(binder.click(&mut draft, &session, "main", 250, 50).unwrap(), Prompt::Complete);
    for (i, p) in verts.iter().enumerate() {
        for (k, x) in p.iter().enumerate() {
            let Some(FieldValue::Number(value)) = draft.value_at(&format!("pair/{i}/point_m/{k}")) else { panic!() };
            assert!((value.parse::<f64>().unwrap() - x).abs() < 1e-9);
        }
    }
    let original = draft.value_at("datum").cloned();
    let mut b = Binder::new(&draft, "datum", &feature).unwrap();
    assert_eq!(b.click(&mut draft, &session, "main", 50, 250).unwrap().message(), "not a feature");
    assert_eq!(draft.value_at("datum"), original.as_ref());
}
