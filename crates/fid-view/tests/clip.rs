//! `view.set_clip@1` (`VIZ.VIEW.CLIP`, AC-1..AC-5) on the view of `fixtures/viz/golden-cube`.
//! The image of AC-5 is the path `cube-clipbox` of the display reference gate (`fid-golden`).
// `fid_view::edit` is on the bus, which is not built for WebAssembly.
#![cfg(not(target_arch = "wasm32"))]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
use fid_bus::handler::Event;
use fid_canon::CValue as V;
use fid_view::clip::{set_clip, Error, MAX_PLANES};
use fid_view::edit::{fold_state, state_event};
use fid_view::named::Store;
use fid_view::state::{parse_canonical, ViewState};

fn view() -> ViewState {
    parse_canonical(include_bytes!("../../../fixtures/viz/golden-cube/view.json")).unwrap()
}
fn store() -> Store {
    let mut store = Store::default();
    store.viewports.insert("main".into(), view());
    store
}
fn params(pairs: &[(&str, &str)]) -> V {
    let value = |k: &str, v: &str| if k == "id" { V::Num(v.parse().unwrap()) } else { V::Str(v.into()) };
    V::Obj(pairs.iter().map(|(k, v)| ((*k).to_string(), value(k, v))).collect())
}
fn plane(point: &str, normal: &str) -> V {
    params(&[("op", "add"), ("shape", "plane"), ("point", point), ("normal", normal)])
}
fn call(store: &mut Store, params: &V) -> Result<(Option<u32>, Event), Error> {
    let id = set_clip(store.viewports.get_mut("main").unwrap(), params)?;
    Ok((id, state_event(store, "main").unwrap().0))
}
/// The box of the reference image.
fn boxed() -> V {
    params(&[
        ("op", "add"),
        ("shape", "box"),
        ("centre", "0.4,0.3,0.5"),
        ("half", "0.9,0.6,0.8"),
        ("rotation", "0,0,0.3826834323650898,0.9238795325112867"),
    ])
}

#[test]
fn ac1_a_plane_is_in_the_state_that_is_journaled() {
    let mut store = store();
    let (id, event) = call(&mut store, &plane("0,0,0.5", "0,0,2")).unwrap();
    assert_eq!(id, Some(1));
    let view = &store.viewports["main"];
    assert_eq!((view.clips.len(), view.clips[0].normal, view.clips[0].offset_m), (1, [0., 0., 1.], 0.5));
    let V::Obj(body) = event.body() else { panic!() };
    assert_eq!(body["digest"], V::Str(view.digest().unwrap().as_str().into()));
    // The state says nothing of a section (REQ-005).
    assert!(!String::from_utf8(view.to_canonical_bytes().unwrap()).unwrap().contains("section"));
}

#[test]
fn ac2_six_planes_are_kept_in_canonical_order() {
    let mut store = store();
    for (i, normal) in ["1,0,0", "-1,0,0", "0,1,0", "0,-1,0", "0,0,1", "3,4,0"].into_iter().enumerate() {
        assert_eq!(call(&mut store, &plane("-1,-1,-1", normal)).unwrap().0, Some(i as u32 + 1));
    }
    let clips = &store.viewports["main"].clips;
    assert_eq!(clips.len(), 6);
    assert!(clips.windows(2).all(|w| w[0].id < w[1].id));
    assert_eq!(clips[5].normal, [0.6, 0.8, 0.]);
    // Two more fit; a ninth does not, and a box beside three planes does not.
    call(&mut store, &plane("0,0,0", "1,1,0")).unwrap();
    call(&mut store, &plane("0,0,0", "1,0,1")).unwrap();
    assert_eq!(store.viewports["main"].clips.len(), MAX_PLANES);
    assert_eq!(call(&mut store, &plane("0,0,0", "1,0,0")), Err(Error::LimitExceeded));
}

#[test]
fn ac3_replaying_the_journal_is_identical() {
    let mut calls: Vec<V> = ["1,0,0", "-1,0,0", "0,1,0", "0,-1,0", "0,0,1", "1,2,3"].map(|n| plane("0,1,0", n)).into();
    calls.push(params(&[("op", "remove"), ("id", "3")]));
    calls.push(params(&[("op", "replace"), ("id", "1"), ("shape", "plane"), ("point", "0,0,0"), ("normal", "0,0,1")]));
    calls.push(params(&[("op", "clear")]));
    calls.push(boxed());
    let mut live = store();
    let journal: Vec<V> = calls.iter().map(|c| call(&mut live, c).unwrap().1.to_value()).collect();
    let (mut again, mut opened) = (store(), store());
    for (params, recorded) in calls.iter().zip(&journal) {
        let event = call(&mut again, params).unwrap().1;
        assert_eq!(&event.to_value(), recorded);
        fold_state(&mut opened, &event).unwrap();
    }
    assert_eq!(opened.viewports["main"].digest(), live.viewports["main"].digest());
}

#[test]
fn ac4_a_faulty_call_changes_nothing() {
    let mut store = store();
    call(&mut store, &plane("0,0,0", "0,0,1")).unwrap();
    let before = store.viewports.clone();
    let boxed = |half: &str, turn: &str| {
        params(&[("op", "add"), ("shape", "box"), ("centre", "0,0,0"), ("half", half), ("rotation", turn)])
    };
    for (params, code) in [
        (plane("0,0,0", "0,0,0"), "InvalidNormal"),
        (plane("0,0,0", "0,-0,0"), "InvalidNormal"),
        (plane("0,0,0", "0,0,NaN"), "NonFiniteNumber"),
        (plane("0,inf,0", "0,0,1"), "NonFiniteNumber"),
        (plane("1e999,0,0", "0,0,1"), "NonFiniteNumber"),
        (plane("1.5e308,1.5e308,0", "1,1,0"), "non_finite_number"),
        (plane("0,0", "0,0,1"), "InvalidParams"),
        (plane("0,0,0,0", "0,0,1"), "InvalidParams"),
        (boxed("1,0,1", "0,0,0,1"), "InvalidSize"),
        (boxed("1,1,1", "0,0,0,0"), "InvalidRotation"),
        (params(&[("op", "remove"), ("id", "5")]), "UnknownClip"),
        (params(&[("op", "remove")]), "InvalidParams"),
        (params(&[("op", "clear"), ("point", "0,0,0")]), "InvalidParams"),
        (params(&[("op", "cut")]), "InvalidParams"),
    ] {
        let error = call(&mut store, &params).unwrap_err().to_string();
        assert!(error.starts_with(code), "{params:?}: {error}");
        assert_eq!(store.viewports, before);
    }
    // Lengths that square to zero or infinity are normals all the same.
    for (normal, unit) in [("1e-200,0,0", [1., 0., 0.]), ("0,3e200,4e200", [0., 0.6, 0.8])] {
        let mut view = view();
        set_clip(&mut view, &plane("0,0,0", normal)).unwrap();
        assert_eq!(view.clips[0].normal, unit);
    }
}

#[test]
fn ac5_a_box_keeps_its_inside_and_is_the_view_of_the_reference_image() {
    let mut view = view();
    assert_eq!(set_clip(&mut view, &boxed()).unwrap(), Some(1));
    assert_eq!(view.clips.len(), 6);
    let stays = |p: [f64; 3]| {
        view.clips.iter().all(|c| c.normal.iter().zip(p).map(|(n, p)| n * p).sum::<f64>() >= c.offset_m - 1e-12)
    };
    let half = std::f64::consts::FRAC_1_SQRT_2;
    // The box is turned by 45 degrees about z: its first half size runs along (1,1,0).
    let along = |a: f64, b: f64, c: f64| [0.4 + half * (a - b), 0.3 + half * (a + b), 0.5 + c];
    for (p, inside) in [
        (along(0., 0., 0.), true),
        (along(0.89, 0., 0.), true),
        (along(0.91, 0., 0.), false),
        (along(-0.89, 0.59, -0.79), true),
        (along(0., 0.61, 0.), false),
        (along(0., 0., 0.81), false),
    ] {
        assert_eq!(stays(p), inside, "{p:?}");
    }
    let stored = include_bytes!("../../../fixtures/viz/golden-cube/clipbox.json");
    assert_eq!(String::from_utf8(view.to_canonical_bytes().unwrap()).unwrap(), String::from_utf8_lossy(stored));
    // The box is one clip: it goes away as one.
    set_clip(&mut view, &params(&[("op", "remove"), ("id", "1")])).unwrap();
    assert!(view.clips.is_empty());
}
