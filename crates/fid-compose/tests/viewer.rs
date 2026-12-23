//! Viewport reads must agree with their pinned logical path through the journal.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod common;

use common::*;
use fid_bus_api::PortKind;
use fid_canon::CValue as V;
use fid_compose::{Composition, InProcessHost, ProjectRef};
use fid_geo_cmd::scan_def::text;
use fid_journal::branch::BranchName;
use fid_project::Uuid;
use fid_store::{OpenMode, ProjectLocation};
use fid_surface::Outcome;
use fid_view::{named::Store, state};
use std::path::Path;

fn initial() -> Store {
    let mut initial = Store::default();
    let mut view =
        state::parse_canonical(include_bytes!("../../../fixtures/viz/pick-sphere-plane/front.json")).unwrap();
    view.viewport.width_px = 320;
    view.viewport.height_px = 240;
    initial.viewports.insert("main".into(), view);
    initial
}
fn open(base: &Path, kind: PortKind, mode: OpenMode) -> (InProcessHost, fid_compose::Displays) {
    let composition = Composition::workspace().unwrap().with_viewports(initial());
    let displays = composition.free_parts().displays.clone();
    let mut session = InProcessHost::with_host(plain_host(), kind, roots("work", "export", base), composition).unwrap();
    session.open_project(ProjectRef::Handle("root:work/p".into()), mode).unwrap();
    (session, displays)
}
fn point(t: &mut Track, name: &str, coordinates: &str) -> (String, String) {
    let params = obj(&[("name", text(name)), ("coordinates", text(coordinates)), ("unit", text("mm"))]);
    let reply = send(t, "geo.create_point_set@1", params);
    assert_eq!(reply.outcome, Outcome::Committed, "{reply:?}");
    (text_at(&reply.result.unwrap(), &["element"]).unwrap(), reply.journal_entry_hash.unwrap().to_string())
}
fn read(t: &mut Track, command: &str, params: V) -> V {
    let reply = send(t, command, params);
    assert_eq!(reply.outcome, Outcome::Computed, "{reply:?}");
    assert!(reply.journal_entry_hash.is_none());
    reply.result.unwrap()
}

#[test]
fn picks_and_lassos_follow_branch_and_entry_bindings_after_reopen() {
    let base = temp_dir("bound-viewports");
    let project = new_project(&base);
    let mut writer = tracker(open(&base, PortKind::Cli, OpenMode::Write).0.into_transport());
    let (back, head) = point(&mut writer, "back", "0 0 0;20 0 0");
    let branch = send(&mut writer, "journal.create_branch@1", obj(&[("name", text("trial")), ("from", text(&head))]));
    assert_eq!(branch.outcome, Outcome::Committed, "{branch:?}");
    let (front, _) = point(&mut writer, "front", "0 0 20;20 0 20");
    let undo = send(&mut writer, "journal.undo@1", obj(&[]));
    assert_eq!(undo.outcome, Outcome::Committed, "{undo:?}");
    let moved = undo.journal_entry_hash.unwrap().to_string();
    let redo = send(&mut writer, "journal.redo@1", obj(&[("steps", V::Num(1.))]));
    assert_eq!(redo.outcome, Outcome::Committed, "{redo:?}");
    let bindings = V::Arr(vec![
        obj(&[("viewport", text("v2")), ("source", text("trial"))]),
        obj(&[("viewport", text("v3")), ("source", text(&head))]),
        obj(&[("viewport", text("v4")), ("source", text(&moved))]),
    ]);
    let layout = send(&mut writer, "view.set_viewports@1", obj(&[("layout", text("quad")), ("bindings", bindings)]));
    assert_eq!(layout.outcome, Outcome::Committed, "{layout:?}");
    drop(writer);
    let before = journal_headers(&project);
    let mut reader = tracker(open(&base, PortKind::Cli, OpenMode::Read).0.into_transport());
    for (viewport, expected, count) in [("main", &front, 2), ("v2", &back, 1), ("v3", &back, 1), ("v4", &back, 1)] {
        let outline = fid_canon::parse(br#"[[100,50],[220,50],[220,190],[100,190]]"#).unwrap();
        let lasso = read(
            &mut reader,
            "view.resolve_lasso@1",
            obj(&[("view", text(viewport)), ("polygon", outline), ("mode", text("through"))]),
        );
        let V::Obj(doc) = lasso else { panic!() };
        let V::Arr(rows) = &doc["results"] else { panic!() };
        assert_eq!(rows.len(), count);
        assert!(rows.iter().any(|row| text_at(row, &["entity"]).as_ref() == Some(expected)));
        let hit = send(
            &mut reader,
            "view.pick_point@1",
            obj(&[("view", text(viewport)), ("x", V::Num(160.)), ("y", V::Num(120.))]),
        );
        if cfg!(windows) || hit.outcome == Outcome::Computed {
            assert_eq!(hit.outcome, Outcome::Computed, "{hit:?}");
            assert_eq!(text_at(&hit.result.unwrap(), &["entity"]).as_ref(), Some(expected));
        }
    }
    drop(reader);
    assert_eq!(before, journal_headers(&project));
    std::fs::remove_dir_all(base).unwrap();
}

// Commit a routed agent branch through the journal's normal salt, payload,
// branch replay and logical-parent checks. Its parent still contains the
// proposed point set, which the reviewer undoes on main before reading it.
fn proposal(project: &Path, parent: &str) -> Uuid {
    use fid_journal::{
        AiAssistance, AppendRequest, CommandDraft, DraftBody, EntryDraft, EventSource, Journal, Manifests,
        PrincipalDraft,
    };
    use fid_types::{Determinism, Digest, PrincipalKind, SideEffect};
    let (location, lock) = ProjectLocation::open(project, OpenMode::Write).unwrap();
    let namespace = Uuid::parse(location.uuid()).unwrap();
    let journal = Journal::open(location, lock.unwrap(), fid_compose::RECORD_STREAM).unwrap();
    let branches = journal.replay_branches().unwrap();
    let parent = Digest::parse(parent).unwrap();
    let route = fid_journal::branch::plan_agent_branch(&branches, "review", 1, parent, &|d| *d == parent).unwrap();
    let create = obj(&[("type", text(route.type_id())), ("body", route.body())]);
    let mut view = initial();
    let args = obj(&[("layout", text("single"))]);
    fid_view::multi::set_viewports(&mut view, &args, &Default::default()).unwrap();
    let layout = fid_view::interaction::layout_event(&view).unwrap();
    let registry = Composition::workspace().unwrap().manifests().registry;
    let draft = EntryDraft {
        stream: fid_compose::RECORD_STREAM.into(),
        branch: "agent/review/1".into(),
        logical_parent: Some(fid_canon::Digest(parent.to_bytes())),
        time: fid_compose::host_time(),
        principal: PrincipalDraft {
            kind: PrincipalKind::Agent,
            identity: obj(&[("client_id", text("review"))]),
            on_behalf_of: None,
        },
        ai_assistance: AiAssistance::Authored,
        manifests: Manifests { registry, kernel: fid_journal::NO_KERNEL_MANIFEST, kernel_state: None },
        reason: None,
        human_assertion: None,
        agent_coedited: false,
        promoted: None,
        body: DraftBody::Command(CommandDraft {
            id: "view.set_viewports".into(),
            major: 1,
            class: SideEffect::W2,
            determinism: Determinism::D0,
            seed: 0,
            args,
            events: vec![create, layout.to_value()],
            inputs: vec![],
            consumed_r1: vec![],
            outputs: vec![],
            algorithms: vec![],
            event_sources: vec![EventSource::BusRoute, EventSource::Handler],
            replay: None,
        }),
    };
    journal.append(AppendRequest::new(draft)).unwrap();
    assert!(journal.replay_branches().unwrap().get("agent/review/1").is_some());
    namespace
}

#[test]
fn explicit_and_session_bound_ghosts_publish_derived_display_ids_only() {
    use fid_render::scene::idtab::{DerivedId, Identity, RenderId, Slot, ViewOp};
    let base = temp_dir("view-proposals");
    let project = new_project(&base);
    let mut writer = tracker(open(&base, PortKind::Cli, OpenMode::Write).0.into_transport());
    let _ = point(&mut writer, "original", "0 0 0;20 0 0");
    let (entity, head) = point(&mut writer, "proposal", "0 0 20;20 0 20");
    drop(writer);
    let namespace = proposal(&project, &head);
    let mut writer = tracker(open(&base, PortKind::Cli, OpenMode::Write).0.into_transport());
    let undo = send(&mut writer, "journal.undo@1", obj(&[]));
    assert_eq!(undo.outcome, Outcome::Committed, "{undo:?}");
    drop(writer);
    let before = journal_headers(&project);
    let implicit = obj(&[("viewport", text("main")), ("ghost", text(&entity))]);
    let explicit = obj(&[
        ("viewport", text("main")),
        ("ghosts", V::Arr(vec![obj(&[("branch", text("agent/review/1")), ("entity", text(&entity))])])),
    ]);
    for selected in [false, true] {
        let (mut host, displays) = open(&base, PortKind::Mcp, OpenMode::Read);
        if selected {
            host.set_review_branch(Some(BranchName::parse("agent/review/1").unwrap())).unwrap();
        }
        let actor = host.channel().identity;
        let mut reader = tracker(host.into_transport());
        if !selected {
            let no_context = send(&mut reader, "view.highlight@1", implicit.clone());
            assert_eq!(no_context.outcome, Outcome::Failed);
        }
        let result = read(&mut reader, "view.highlight@1", if selected { implicit.clone() } else { explicit.clone() });
        let V::Obj(doc) = result else { panic!() };
        assert_eq!(doc["resolved"], V::Arr(vec![text(&entity)]));
        let frame = displays.frame(namespace, "main").unwrap().unwrap();
        let label = &frame.labels[0];
        let source = Uuid::parse(&entity).unwrap();
        assert_eq!(label.entity, source);
        assert_eq!(label.text, format!("proposal · {actor}"));
        assert!(frame.scene.points.iter().all(|(id, _)| *id != source));
        let rid = RenderId::new(label.render_id).unwrap();
        assert_eq!(
            frame.table.resolve(rid.get()).unwrap(),
            Some(Slot::Live(Identity::Derived(DerivedId { source, op: ViewOp::Ghost })))
        );
        read(&mut reader, "view.highlight@1", obj(&[("viewport", text("main")), ("mode", text("clear"))]));
        let cleared = displays.frame(namespace, "main").unwrap().unwrap();
        assert_eq!(cleared.scene.points.len(), 1);
        assert!(cleared.labels.is_empty());
    }
    assert_eq!(before, journal_headers(&project));
    std::fs::remove_dir_all(base).unwrap();
}

#[test]
fn closing_a_pane_discards_its_ghosts_before_any_other_highlight() {
    let base = temp_dir("closed-viewports");
    let project = new_project(&base);
    let mut writer = tracker(open(&base, PortKind::Cli, OpenMode::Write).0.into_transport());
    let (entity, head) = point(&mut writer, "proposal", "0 0 20;20 0 20");
    drop(writer);
    let namespace = proposal(&project, &head);
    let (host, displays) = open(&base, PortKind::Cli, OpenMode::Write);
    let mut writer = tracker(host.into_transport());
    let layout = |t: &mut Track, value: &str| {
        let reply = send(t, "view.set_viewports@1", obj(&[("layout", text(value))]));
        assert_eq!(reply.outcome, Outcome::Committed, "{reply:?}");
    };
    layout(&mut writer, "split");
    let saved = send(&mut writer, "view.save_view@1", obj(&[("viewport", text("main")), ("name", text("Two panes"))]));
    assert_eq!(saved.outcome, Outcome::Committed, "{saved:?}");
    let view_id = text_at(&saved.result.unwrap(), &["view_id"]).unwrap();
    layout(&mut writer, "quad");
    for viewport in ["main", "v2", "v3"] {
        let ghost = obj(&[("branch", text("agent/review/1")), ("entity", text(&entity))]);
        read(&mut writer, "view.highlight@1", obj(&[("viewport", text(viewport)), ("ghosts", V::Arr(vec![ghost]))]));
        assert_eq!(displays.frame(namespace, viewport).unwrap().unwrap().labels.len(), 1);
    }
    let restored = send(&mut writer, "view.restore_view@1", obj(&[("view_id", text(&view_id))]));
    assert_eq!(restored.outcome, Outcome::Committed, "{restored:?}");
    assert!(displays.frame(namespace, "v3").unwrap().is_none());
    assert_eq!(displays.frame(namespace, "v2").unwrap().unwrap().labels.len(), 1);
    layout(&mut writer, "quad");
    assert!(displays.frame(namespace, "v3").unwrap().is_none());
    layout(&mut writer, "single");
    assert!(displays.frame(namespace, "v2").unwrap().is_none());
    layout(&mut writer, "quad");
    assert!(displays.frame(namespace, "v2").unwrap().is_none());
    assert_eq!(displays.frame(namespace, "main").unwrap().unwrap().labels.len(), 1);
    read(
        &mut writer,
        "view.highlight@1",
        obj(&[("viewport", text("v2")), ("mode", text("add")), ("entities", V::Arr(vec![text(&entity)]))]),
    );
    assert!(displays.frame(namespace, "v2").unwrap().unwrap().labels.is_empty());
    drop(writer);
    std::fs::remove_dir_all(base).unwrap();
}
