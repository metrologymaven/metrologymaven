#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
use fid_canon::CValue as V;
use fid_render::{
    headless::{HeadlessError, Options, Renderer},
    scene::idtab::*,
};
use fid_render_oracle::{
    fixtures::ortho,
    probe::{probe, ResultPixel},
};
use fid_uuid::Uuid;
use fid_view::{camera::PrincipalKind, draw::*, hilite::*, named::Store};
use std::{collections::BTreeMap, time::Duration};
#[test]
fn resolve_and_draw_without_mutation() {
    let mut table = IdTable::new();
    let mut working = Scene::default();
    let mut branch = Scene::default();
    let mut ids = vec![];
    for (i, row) in include_str!("../../../fixtures/viz/scene-doc-small/doc.txt")
        .lines()
        .filter(|r| r.contains(" characteristic "))
        .take(2)
        .enumerate()
    {
        let id = Uuid::parse(row.split_whitespace().next().unwrap()).unwrap();
        ids.push(id);
        let rid = table.register(Some(Identity::Entity(id))).unwrap();
        let mut p = [0.; 3];
        for (v, x) in p.iter_mut().zip(row.split_whitespace().skip(5)) {
            *v = x.parse().unwrap();
        }
        working.points.push((id, vec![Sprite { id: [rid.get(), 0], position: p, colour: [0.2; 3], size_px: 7 }]));
        assert_eq!(i + 1, rid.get() as usize);
    }
    let datum = Uuid::from_u128(1024);
    branch.points.push((datum, vec![Sprite { id: [8, 0], position: [0.; 3], colour: [0.3; 3], size_px: 9 }]));
    let branches = BTreeMap::from([("agent/a".into(), branch)]);
    let before = working.digest();
    let mut store = Store::default();
    let mut view = ortho(256, 256);
    view.camera.projection = fid_view::state::Projection::Ortho { height_m: 0.15 };
    store.viewports.insert("main".into(), view);
    let mut overlay = Highlights::default();
    let mut ctx = Context {
        store: &store,
        working: &working,
        branches: &branches,
        principal: PrincipalKind::Human,
        client: "Maven",
        branch: Some("agent/a"),
        now: Duration::ZERO,
    };
    let keys = format!("{},{},{}", ids[0], ids[1], Uuid::NIL);
    let V::Obj(res) = overlay
        .invoke_cli(
            &ctx,
            &["fid", "view", "highlight", "--viewport", "main", "--entities", &keys, "--expiry-s", "2", "--json"],
        )
        .unwrap()
    else {
        panic!()
    };
    assert_eq!(res["unresolved"], V::Arr(vec![V::Str(Uuid::NIL.to_string())]));
    assert_eq!(overlay.count("main"), 2);
    ctx.principal = PrincipalKind::Agent;
    let request = V::Obj(BTreeMap::from([
        ("viewport".into(), V::Str("main".into())),
        ("ghost".into(), V::Str(datum.to_string())),
        ("mode".into(), V::Str("add".into())),
        ("expiry_s".into(), V::Num(2.)),
    ]));
    overlay.highlight(&ctx, &request).unwrap();
    let (scene, view, labels) = overlay
        .compose(&ctx, "main", |_, source| {
            table.register(Some(Identity::Derived(DerivedId { source, op: ViewOp::Ghost }))).ok().map(|r| r.get())
        })
        .unwrap();
    assert_eq!(labels[0].text, "proposal · Maven");
    assert_eq!(working.digest(), before);
    assert!(store.journal().is_empty());
    overlay.tick(Duration::from_secs(2));
    assert_eq!(overlay.count("main"), 0);
    let mut renderer = match Renderer::new(true) {
        Ok(g) => g,
        Err(HeadlessError::NoAdapter) if !cfg!(windows) => {
            return fid_render_oracle::gate::unchecked("the highlight on the GPU").unwrap()
        }
        Err(e) => panic!("{e:?}"),
    };
    let image =
        renderer.render(&scene, &view, [256, 256], Options { force_software: true, ..Options::default() }).unwrap();
    let samples = probe([256, 256], &image.rgba, &image.ids, &[[1, 0], [2, 0], [labels[0].render_id, 0]]).unwrap();
    for sample in &samples[..2] {
        let ResultPixel::Visible { colour, .. } = sample else { panic!() };
        assert_eq!(colour[0], 255);
        assert!(colour[1] > 180 && colour[2] < 80);
    }
    assert!(matches!(samples[2], ResultPixel::Visible { .. }));
}
