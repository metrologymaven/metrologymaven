//! `view.set_transparency@1` (`VIZ.VIEW.TRANSP`, AC-1..AC-4) on the cube of `fixtures/viz/golden-cube`.
// `fid_view::edit` is on the bus, which is not built for WebAssembly.
#![cfg(not(target_arch = "wasm32"))]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
use fid_bus::handler::Event;
use fid_canon::CValue as V;
use fid_view::edit::{fold_state, state_event};
use fid_view::named::Store;
use fid_view::state::{parse_canonical, EntityId};
use fid_view::transp::{opacity, set_transparency, Error};
use fid_view::visib::model::EntityFacts;

const CUBE: &str = "00000000-0000-0000-0000-000000000001";

fn document() -> Vec<EntityFacts<'static>> {
    let one = |id: &str, kind| EntityFacts {
        id: EntityId::parse(id).unwrap(),
        kind,
        status: "not_evaluated",
        name: "",
        tags: &[],
        bounds: None,
    };
    vec![one(CUBE, "mesh"), one("00000000-0000-0000-0000-000000000002", "point_set")]
}
fn store() -> Store {
    let mut store = Store::default();
    let view = parse_canonical(include_bytes!("../../../fixtures/viz/golden-cube/view.json")).unwrap();
    store.viewports.insert("main".into(), view);
    store
}
fn params(target: (&str, V), opacity: &str) -> V {
    let s = |t: &str| V::Str(t.into());
    V::Obj([("viewport".into(), s("main")), (target.0.into(), target.1), ("opacity".into(), s(opacity))].into())
}
fn cube(opacity: &str) -> V {
    params(("entities", V::Arr(vec![V::Str(CUBE.into())])), opacity)
}
fn call(store: &mut Store, params: &V) -> Result<Event, Error> {
    set_transparency(store.viewports.get_mut("main").unwrap(), &document(), params)?;
    Ok(state_event(store, "main").unwrap().0)
}

#[test]
fn ac1_ac2_an_opacity_is_one_entry_and_opaque_is_none() {
    let mut store = store();
    let event = call(&mut store, &cube("0.4")).unwrap();
    let view = &store.viewports["main"];
    assert_eq!(view.transparency.len(), 1);
    // The state holds the number that was typed, digit for digit.
    let text = String::from_utf8(view.to_canonical_bytes().unwrap()).unwrap();
    assert!(text.contains(&format!(r#""transparency":[{{"alpha":0.4,"entity":"{CUBE}"}}]"#)), "{text}");
    let V::Obj(body) = event.body() else { panic!() };
    assert_eq!(body["digest"], V::Str(view.digest().unwrap().as_str().into()));
    call(&mut store, &cube("0.25")).unwrap();
    assert_eq!(store.viewports["main"].transparency.len(), 1);
    call(&mut store, &cube("1.0")).unwrap();
    assert!(store.viewports["main"].transparency.is_empty());
}

#[test]
fn a_query_names_the_entities_too() {
    let mut store = store();
    let query = |q: &str| params(("query", V::Str(q.into())), "0.5");
    call(&mut store, &query("type = mesh, point_set")).unwrap();
    assert_eq!(store.viewports["main"].transparency.len(), 2);
    let before = store.viewports["main"].clone();
    for (params, code) in [
        (query("type ="), "InvalidQuery"),
        (query("type = plane"), "InvalidParams"),
        (params(("entities", V::Arr(vec![V::Str("x".into())])), "0.5"), "UnknownEntity"),
        (params(("other", V::Null), "0.5"), "InvalidParams"),
    ] {
        let error = call(&mut store, &params).unwrap_err().to_string();
        assert!(error.starts_with(code), "{error}");
        assert_eq!(store.viewports["main"], before);
    }
}

#[test]
fn ac3_replaying_the_journal_is_identical() {
    let mut live = store();
    let journal: Vec<_> =
        ["0.4", "0.125", "1", "0", "0.7"].map(|o| (cube(o), call(&mut live, &cube(o)).unwrap().to_value())).into();
    let mut again = store();
    let mut opened = store();
    for (params, recorded) in &journal {
        assert_eq!(&call(&mut again, params).unwrap().to_value(), recorded);
        fold_state(&mut opened, &call(&mut again.clone(), params).unwrap()).unwrap();
    }
    assert_eq!(opened.viewports, live.viewports);
}

#[test]
fn ac4_an_opacity_out_of_range_changes_nothing() {
    let mut store = store();
    let before = store.viewports.clone();
    for bad in ["1.5", "1.001", "-0.1", "0.1234", "", ".5", "0.", "1e-1", "NaN", "+0.5", "00.5", " 0.5", "0,5"] {
        assert_eq!(call(&mut store, &cube(bad)), Err(Error::OpacityOutOfRange(bad.into())), "{bad}");
        assert_eq!(store.viewports, before);
    }
    for i in 0..=1000 {
        let text = format!("{}.{:03}", i / 1000, i % 1000);
        let value = opacity(&text).unwrap();
        assert_eq!(value.to_string(), (f64::from(i) / 1000.).to_string());
    }
}
