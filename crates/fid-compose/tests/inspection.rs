//! The real application host, reopened between commands. Rejecting a
//! command, a head move or a stale edit must not rewrite earlier results.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod common;
use common::{obj, plain_host, roots, send, temp_dir, text_at, tracker};
use fid_bus_api::PortKind;
use fid_canon::CValue as V;
use fid_compose::{inspection::Inputs, Composition, InProcessHost, ProjectRef};
use fid_store::{OpenMode, Store};
use fid_surface::{Envelope, Outcome};
use std::path::Path;
fn s(value: &str) -> V {
    V::Str(value.into())
}
fn call(base: &Path, inputs: Inputs, cmd: &str, params: V) -> Envelope {
    let mut h = InProcessHost::with_host(
        plain_host(),
        PortKind::Cli,
        roots("work", "export", base),
        Composition::workspace().unwrap().with_inspection(inputs),
    )
    .unwrap();
    h.open_project(ProjectRef::Handle("root:work/p".into()), OpenMode::Write).unwrap();
    send(&mut tracker(h.into_transport()), cmd, params)
}
fn run(base: &Path, cmd: &str, params: V) -> V {
    let env = call(base, Inputs::default(), cmd, params);
    assert!(matches!(env.outcome, Outcome::Committed | Outcome::Computed), "{cmd} {env:?}");
    env.result.unwrap_or(V::Null)
}
#[test]
fn active_report_style_survives_reopen_and_undo() {
    let base = temp_dir("styles");
    let id = Store::create(&base.join("p")).unwrap().location().uuid().to_owned();
    let value = run(&base, "report.create_report@1", obj(&[("title", s("Part A")), ("project", s(&id))]));
    let id = s(&text_at(&value, &["report_id"]).unwrap());
    let read = || run(&base, "report.show_style@1", obj(&[("report", id.clone())]));
    let initial = read();
    let changed =
        run(&base, "report.set_style@1", obj(&[("report", id.clone()), ("role", s("body")), ("size", s("9.5pt"))]));
    assert_ne!(initial, changed);
    assert_eq!(read(), changed);
    run(&base, "journal.undo@1", obj(&[]));
    assert_eq!(read(), initial);
    std::fs::remove_dir_all(base).unwrap();
}
#[test]
fn saved_filters_are_versioned_and_nested_frames_resolve_committed_parents() {
    let base = temp_dir("catalog");
    common::new_project(&base);
    let first = run(&base, "stats.save_query_catalog@1", obj(&[("name", s("First"))]));
    let id = s(&text_at(&first, &["id"]).unwrap());
    let second = run(&base, "stats.save_query_catalog@1", obj(&[("name", s("Second")), ("id", id)]));
    let V::Obj(fields) = second else { panic!() };
    assert_eq!(fields["version"], V::Num(2.0));
    let root = run(&base, "align.create_frame@1", obj(&[("mode", s("nested")), ("name", s("Fixture"))]));
    let id = text_at(&root, &["id"]).unwrap();
    let child = run(
        &base,
        "align.create_frame@1",
        obj(&[("mode", s("nested")), ("name", s("Part")), ("parent_frame", s(&id))]),
    );
    assert_ne!(text_at(&child, &["id"]).unwrap(), id);
    std::fs::remove_dir_all(base).unwrap();
}
#[test]
fn constructions_resolve_only_authorised_geometry() {
    use fid_construct::{compound::Geometry, contract::ElementId, deriv_sys::Frame};
    let base = temp_dir("construction");
    common::new_project(&base);
    let key = ElementId::from_bytes([1; 16]).unwrap();
    let params = obj(&[("inputs", V::Arr(vec![s(&key.to_text())])), ("kind", s("csys"))]);
    let cmd = "construct.create_system_element@1";
    let refused = call(&base, Inputs::default(), cmd, params.clone());
    assert_ne!(refused.outcome, Outcome::Committed);
    let mut inputs = Inputs::default();
    inputs.geometry.elements.insert(
        key,
        Geometry::Frame(Frame { origin: [0.; 3], columns: [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]] }).input(),
    );
    let created = call(&base, inputs, cmd, params);
    assert_eq!(created.outcome, Outcome::Committed, "{created:?}");
    assert!(text_at(&created.result.unwrap(), &["output_digest"]).is_some());
    std::fs::remove_dir_all(base).unwrap();
}
