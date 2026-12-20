#![allow(clippy::unwrap_used, clippy::panic, clippy::expect_used)]
use fid_canon::CValue as V;
use fid_types::Digest;
use fid_uuid::Uuid;
use fid_view::{
    draw::*,
    multi::*,
    named,
    nav::CameraController,
    state::{self, LegendLayoutRef, References},
};
use std::collections::BTreeMap;
struct Doc;
impl References for Doc {
    fn has_entity(&self, _: &Uuid) -> bool {
        true
    }
    fn has_label_set(&self, _: &Uuid) -> bool {
        true
    }
    fn has_colormap(&self, _: &Digest) -> bool {
        true
    }
    fn has_legend_layout(&self, _: &LegendLayoutRef) -> bool {
        true
    }
}
fn starting() -> named::Store {
    let mut store = named::Store::default();
    store.viewports.insert(
        "main".into(),
        state::parse_canonical(include_bytes!("../../../fixtures/viz/golden-cube/view.json")).unwrap(),
    );
    store
}
#[test]
fn layout_replay_sync_and_restore() {
    let start = starting();
    let mut store = start.clone();
    let heads = Branches::new();
    let V::Obj(res) = invoke_cli(
        &mut store,
        &["fid", "view", "set-viewports", "--layout", "quad", "--sync", "full", "--json"],
        &heads,
    )
    .unwrap() else {
        panic!()
    };
    let named::Event::Layout { digest, bytes } = &store.journal()[0] else { panic!() };
    assert_eq!(res["layout_digest"], V::Str(digest.to_string()));
    let bytes = bytes.clone();
    assert_eq!(store.viewports.len(), 4);
    assert_eq!(start.replay(store.journal(), &Doc), fid_replay::ReplayOutcome::Identical);
    let mut layout = ViewportLayout::current(&store, &heads).unwrap();
    let mut controller = CameraController::new(layout.viewports["main"].camera);
    controller.orbit(0.1, 0.1);
    layout.set_camera("main", controller.live).unwrap();
    assert!(layout.viewports.values().all(|v| v.camera == controller.live));
    layout.sync[0].rotation_only = true;
    let second = &mut layout.viewports.get_mut("v2").unwrap().camera;
    second.target_m = [0.6, 0.1, 0.3];
    let target = second.target_m;
    controller.orbit(-0.2, 0.45);
    layout.set_camera("main", controller.live).unwrap();
    let b = layout.viewports["v2"].camera;
    let a = controller.live;
    assert_eq!(b.target_m, target);
    assert!((1. - dot(unit(sub(a.eye_m, a.target_m)), unit(sub(b.eye_m, b.target_m)))).abs() < 1e-12);
    let mut ids = || Ok(Uuid::from_u128(0x01900000000070008000000000000001));
    let mut ctx = named::Context { store: &mut store, refs: &Doc, allocate: &mut ids };
    let out = named::save_view(&mut ctx, named::Save { viewport: "main".into(), name: "Quad".into() }).unwrap();
    ctx.store.viewports.clear();
    ctx.store.layout = None;
    named::restore_view(&mut ctx, named::Restore { view_id: out.view_id, viewport: None }).unwrap();
    assert_eq!(ViewportLayout::current(ctx.store, &heads).unwrap().bytes().unwrap(), bytes);
}
#[test]
fn binding_and_decimal() {
    let mut s = starting();
    let heads = BTreeMap::from([
        ("working".into(), Digest::from_bytes([2; 32])),
        ("agent/x".into(), Digest::from_bytes([3; 32])),
    ]);
    let params = |ratio: &str| {
        V::Obj(BTreeMap::from([
            ("layout".into(), Layout::split(ratio).value()),
            ("bindings".into(), fid_canon::parse(br#"[{"viewport":"v2","source":"agent/x"}]"#).unwrap()),
        ]))
    };
    for r in ["0.95", "0.9000000000000000001", "0.09", "1", "-0.1", "NaN"] {
        assert_eq!(set_viewports(&mut s, &params(r), &heads), Err(Error::RatioOutOfRange));
    }
    assert_eq!(set_viewports(&mut s, &params("0.5"), &Branches::new()), Err(Error::UnknownBranch));
    assert!(s.journal().is_empty());
    set_viewports(&mut s, &params("0.500"), &heads).unwrap();
    let layout = ViewportLayout::current(&s, &heads).unwrap();
    let labels = layout.labels(&heads).unwrap();
    assert_eq!(labels["v2"], format!("agent/x {}", heads["agent/x"]));
    assert_eq!(labels["main"], format!("working {}", heads["working"]));
    assert_eq!(layout.tree, Layout::split("0.500"));
}
