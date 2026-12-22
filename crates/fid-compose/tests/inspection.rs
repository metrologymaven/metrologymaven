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
    .unwrap()
    .with_catalog_settings(base.join("settings"));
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

#[test]
fn ppap_resolves_the_entry_position_after_intervening_project_writes() {
    use fid_project::Uuid;
    use fid_report_forms::hdr::PartRevisionId;
    let base = temp_dir("form-reopen");
    common::new_project(&base);
    let part = Uuid::parse("0190a3b2-0000-7000-8000-000000000013").unwrap();
    let rev = Uuid::parse("0190a3b2-0000-7000-8000-000000000012").unwrap();
    let draft = run(
        &base,
        "report.create_ppap@1",
        obj(&[("part_rev", s(&rev.to_string())), ("drawing_rev", s("0190a3b2-0000-7000-8000-000000000014"))]),
    );
    let id = text_at(&draft, &["ppap"]).unwrap();
    run(&base, "project.create_part@1", obj(&[("label", s("P")), ("id", s(&part.to_string()))]));
    let mut inputs = Inputs::default();
    inputs.forms.revisions.insert(part, PartRevisionId::new(rev).unwrap());
    let env = call(
        &base,
        inputs,
        "report.set_header_ppap@1",
        obj(&[
            ("ppap", s(&id)),
            ("parts", V::Arr(vec![s(&part.to_string())])),
            ("header", obj(&[("part_name", s("Plate"))])),
        ]),
    );
    assert_eq!(env.outcome, Outcome::Committed, "{env:?}");
    assert_eq!(env.result, Some(draft));
    std::fs::remove_dir_all(base).unwrap();
}

#[test]
fn catalog_follows_user_across_projects_and_registration_is_a_noop_on_repeat() {
    let root = temp_dir("user-settings");
    let source = common::new_project(&root);
    let other = root.join("second");
    drop(Store::create(&other).unwrap());
    run(
        &root,
        "project.create_part@1",
        obj(&[("label", s("part")), ("id", s("0190a3b2-0000-7000-8000-000000000013"))]),
    );
    let before = common::journal_headers(&source);
    let first = run(&root, "stats.save_query_catalog@1", obj(&[("name", s("Original"))]));
    let id = s(&text_at(&first, &["id"]).unwrap());
    assert_eq!(common::journal_headers(&source), before);
    let session = |open: bool| {
        let mut host = InProcessHost::with_host(
            plain_host(),
            PortKind::Cli,
            roots("work", "export", &root),
            Composition::workspace().unwrap(),
        )
        .unwrap()
        .with_catalog_settings(root.join("settings"));
        if open {
            host.open_project(ProjectRef::Handle("root:work/second".into()), OpenMode::Write).unwrap();
        }
        tracker(host.into_transport())
    };
    let updated = send(&mut session(true), "stats.save_query_catalog@1", obj(&[("name", s("Updated")), ("id", id)]));
    assert_eq!(updated.outcome, Outcome::Committed, "{updated:?}");
    let Some(V::Obj(updated)) = updated.result else { panic!() };
    assert_eq!(updated["version"], V::Num(2.));
    assert!(common::journal_headers(&other).is_empty());
    let register = || send(&mut session(false), "stats.register_catalog@1", obj(&[("project", s("root://work/p"))]));
    let created = register();
    assert_eq!(created.outcome, Outcome::Committed, "{created:?}");
    let user_dir = root.join("settings");
    let after = common::journal_headers(&user_dir);
    assert_eq!(after.len(), 3);
    let duplicate = register();
    assert_eq!(duplicate.outcome, Outcome::Computed, "{duplicate:?}");
    assert_eq!(text_at(&duplicate.result.unwrap(), &["status"]).as_deref(), Some("already_registered"));
    assert_eq!(common::journal_headers(&user_dir), after);
    let refreshed = send(&mut session(false), "stats.reindex_catalog@1", obj(&[]));
    assert_eq!(refreshed.outcome, Outcome::Committed, "{refreshed:?}");
    let Some(V::Obj(body)) = refreshed.result else { panic!() };
    let V::Arr(rows) = &body["per_project"] else { panic!() };
    assert_eq!(text_at(&rows[0], &["status"]).as_deref(), Some("AVAILABLE"));
    let page = send(&mut session(false), "stats.query_results@1", obj(&[]));
    assert_eq!(page.outcome, Outcome::Computed, "{page:?}");
    assert_eq!(common::journal_headers(&source), before);

    // If the machine settings are not used, the catalog must not answer as if the project were gone
    // (D-101). An empty catalog needs no approved folder and goes on.
    let why = "/etc/fiducial/settings.json is not used: users who are not administrators can change it.";
    let refused = |settings: &str, command: &str, params: V| {
        let host = InProcessHost::with_host(
            plain_host(),
            PortKind::Cli,
            fid_bus::policy::fs::Roots::refused(why),
            Composition::workspace().unwrap(),
        )
        .unwrap()
        .with_catalog_settings(root.join(settings));
        send(&mut tracker(host.into_transport()), command, params)
    };
    let journal = common::journal_headers(&user_dir);
    for (command, params) in [
        ("stats.register_catalog@1", obj(&[("project", s("root://work/p"))])),
        ("stats.reindex_catalog@1", obj(&[])),
        ("stats.query_results@1", obj(&[])),
        ("stats.save_query_catalog@1", obj(&[("name", s("No"))])),
    ] {
        let e = refused("settings", command, params).error.unwrap();
        assert_eq!(e.code, fid_surface::ErrorCode::PolicyRefused, "{command}: {e:?}");
        assert!(e.message.contains(why), "{command}: {e:?}");
    }
    assert_eq!(common::journal_headers(&user_dir), journal);
    let empty = refused("settings-2", "stats.query_results@1", obj(&[]));
    assert_eq!(empty.outcome, Outcome::Computed, "{empty:?}");
    let e = refused("settings-2", "stats.register_catalog@1", obj(&[("project", s("root://work/p"))])).error.unwrap();
    assert!(e.message.contains(why), "{e:?}");
    std::fs::remove_dir_all(root).unwrap();
}
