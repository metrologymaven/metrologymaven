//! AC-12 and AC-13 of spec node AUTO.SURF.COMPOSE: the container, group and stage commands on a
//! real project, and the state that a later session replays from its journal.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use common::*;
use fid_bus::handler::{Event, EventType, Handler, HandlerCtx, HandlerError, StateView, ValidParams};
use fid_bus::pipeline::RecordJournal;
use fid_bus_api::PortKind;
use fid_canon::{parse, CValue, Digest};
use fid_compose::{host_time, unwired_list, Composition, HandlerSource, InProcessHost, ProjectRef, HANDLER_SOURCES};
use fid_journal::{
    AiAssistance, AppendRequest, CommandDraft, DraftBody, EntryDraft, HeadMove, Journal, Manifests, PrincipalDraft,
    PrincipalKind,
};
use fid_project::{tree_root_id, ElementTypeRegistry, Tree, Uuid};
use fid_registry::CommandDef;
use fid_store::{OpenMode, ProjectLocation, Store};
use fid_surface::{Envelope, ErrorCode, Outcome};
use fid_types::{Determinism, SideEffect};
use std::path::Path;
use std::sync::Arc;

fn s(text: &str) -> CValue {
    CValue::Str(text.to_string())
}

fn ids(list: &[&String]) -> CValue {
    CValue::Arr(list.iter().map(|id| s(id)).collect())
}

fn open(base: &Path, mode: OpenMode) -> Track {
    let mut h = host(plain_host(), PortKind::Cli, roots("work", "export", base));
    h.open_project(ProjectRef::Handle("root:work/p".to_string()), mode).unwrap();
    tracker(h.into_transport())
}

/// The result of a call that commits.
fn commit(t: &mut Track, command: &str, params: &[(&str, CValue)]) -> CValue {
    let envelope = send(t, command, obj(params));
    assert_eq!(envelope.outcome, Outcome::Committed, "{envelope:?}");
    envelope.result.unwrap_or_else(|| panic!("{command} has a result"))
}

/// The ID that a call which commits returns as `field`.
fn made(t: &mut Track, command: &str, field: &str, params: &[(&str, CValue)]) -> String {
    text_at(&commit(t, command, params), &[field]).unwrap()
}

/// The error code and the bus reason of a call that fails.
fn refused(t: &mut Track, command: &str, params: &[(&str, CValue)]) -> (ErrorCode, String) {
    let envelope = send(t, command, obj(params));
    assert_eq!(envelope.outcome, Outcome::Failed, "{envelope:?}");
    let reason = detail(&envelope, "bus_reason").unwrap();
    (envelope.error.unwrap().code, reason)
}

/// A run of a new part.
fn run(t: &mut Track) -> String {
    let part = made(t, "project.create_part@1", "part", &[("label", s("Bracket"))]);
    let of_part = [("part", s(&part)), ("label", s("A"))];
    let revision = made(t, "project.create_revision@1", "revision", &of_part);
    let plan = made(t, "project.create_plan@1", "plan", &[("revision", s(&revision))]);
    made(t, "project.create_run@1", "run", &[("plan", s(&plan)), ("revision", s(&revision))])
}

/// `(id, label, removed)` of the stages that `project.list_stages@1` lists, removed ones included.
fn stages(t: &mut Track) -> Vec<(String, String, bool)> {
    let envelope = send(t, "project.list_stages@1", obj(&[("include_removed", CValue::Bool(true))]));
    assert_eq!(envelope.outcome, Outcome::Computed, "{envelope:?}");
    let Some(CValue::Obj(result)) = envelope.result else { panic!() };
    let CValue::Arr(rows) = &result["stages"] else { panic!() };
    let row = |r: &CValue| {
        let CValue::Obj(o) = r else { panic!() };
        (text_at(r, &["id"]).unwrap(), text_at(r, &["label"]).unwrap(), o["removed"] == CValue::Bool(true))
    };
    rows.iter().map(row).collect()
}

/// Every container command returns the ID that the next one needs, and the stages of the run are
/// the same in this session and in later ones.
#[test]
fn ac12_stages_are_kept() {
    let base = temp_dir("stages");
    new_project(&base);
    let mut t = open(&base, OpenMode::Write);
    let run = run(&mut t);
    let mut add = |label: &str| made(&mut t, "project.add_stage@1", "stage", &[("run", s(&run)), ("label", s(label))]);
    let (a, b, c) = (add("a"), add("b"), add("c"));
    let row = |id: &String, label: &str, removed| (id.clone(), label.to_string(), removed);
    assert_eq!(stages(&mut t), [row(&a, "a", false), row(&b, "b", false), row(&c, "c", false)]);

    // The first stage is the active one, so it cannot go before another one is.
    let active = refused(&mut t, "project.remove_stage@1", &[("stage", s(&a))]);
    assert_eq!(active, (ErrorCode::PreconditionFailed, "stage_active".to_string()));
    commit(&mut t, "project.set_active_stage@1", &[("stage", s(&b))]);
    commit(&mut t, "project.remove_stage@1", &[("stage", s(&a))]);
    let order = commit(&mut t, "project.reorder_stages@1", &[("run", s(&run)), ("order", ids(&[&c, &b]))]);
    assert_eq!(order, obj(&[("order", ids(&[&c, &b]))]));
    let now = stages(&mut t);
    assert_eq!(now.iter().filter(|r| r.2).collect::<Vec<_>>(), [&row(&a, "a", true)]);
    assert_eq!(now.iter().filter(|r| !r.2).map(|r| &r.0).collect::<Vec<_>>(), [&c, &b]);
    drop(t);

    for mode in [OpenMode::Read, OpenMode::Write] {
        let mut t = open(&base, mode);
        assert_eq!(stages(&mut t), now, "{mode:?}");
        // The active stage is replayed too: it is the one that cannot be removed.
        if mode == OpenMode::Write {
            let active = refused(&mut t, "project.remove_stage@1", &[("stage", s(&b))]);
            assert_eq!(active.1, "stage_active");
            commit(&mut t, "project.remove_stage@1", &[("stage", s(&c))]);
        }
    }
}

/// Groups: a later session knows which group is in which, and a refused commit changes nothing.
#[test]
fn ac12_groups_are_kept() {
    let base = temp_dir("groups");
    let dir = new_project(&base);
    let mut t = open(&base, OpenMode::Write);
    let outer = made(&mut t, "project.create_group@1", "group", &[("name", s("outer"))]);
    let inner = made(&mut t, "project.create_group@1", "group", &[("name", s("inner")), ("parent", s(&outer))]);
    let other = made(&mut t, "project.create_group@1", "group", &[("name", s("other"))]);
    let named = commit(&mut t, "project.rename_element@1", &[("id", s(&other)), ("name", s("Öse"))]);
    assert_eq!(named, obj(&[("id", s(&other)), ("name", s("Öse"))]));
    commit(&mut t, "project.move_element@1", &[("ids", ids(&[&outer])), ("to", s(&other))]);
    drop(t);

    // other > outer > inner. Neither of the first two fits into the last.
    let mut t = open(&base, OpenMode::Write);
    for group in [&other, &outer] {
        let into_itself = refused(&mut t, "project.move_element@1", &[("ids", ids(&[group])), ("to", s(&inner))]);
        assert_eq!(into_itself, (ErrorCode::ValidationError, "hierarchy".to_string()));
    }
    // Once `inner` is out of `outer`, `outer` fits into it.
    let root = root_group(&dir);
    commit(&mut t, "project.move_element@1", &[("ids", ids(&[&inner])), ("to", s(&root))]);
    commit(&mut t, "project.move_element@1", &[("ids", ids(&[&outer])), ("to", s(&inner))]);

    // An ID is taken by a group as by a container, in both directions.
    let part = made(&mut t, "project.create_part@1", "part", &[("label", s("P"))]);
    let group = refused(&mut t, "project.create_group@1", &[("name", s("x")), ("id", s(&part))]);
    assert_eq!(group, (ErrorCode::Conflict, "id_collision".to_string()));
    let part = refused(&mut t, "project.create_part@1", &[("label", s("x")), ("id", s(&outer))]);
    assert_eq!(part, (ErrorCode::Conflict, "id_collision".to_string()));
    // What is no element is neither shown nor hidden.
    let hidden =
        refused(&mut t, "project.set_visibility@1", &[("ids", ids(&[&outer])), ("visible", CValue::Bool(false))]);
    assert_eq!(hidden, (ErrorCode::ValidationError, "bad_reference".to_string()));
    let before = journal_headers(&dir).len();
    commit(&mut t, "project.rename_element@1", &[("id", s(&outer)), ("name", s("last"))]);
    assert_eq!(journal_headers(&dir).len(), before + 1);
}

/// The ID of the root group of the project in `dir`.
fn root_group(dir: &Path) -> String {
    let store = Store::open(dir, OpenMode::Read).unwrap();
    tree_root_id(Uuid::parse(store.location().uuid()).unwrap()).unwrap().to_string()
}

// ------------------------------------------------------------------ what is not applied

const GROUP: &str = "0190a3b2-0000-7000-8000-000000000001";

fn event(kind: &str, body: CValue) -> CValue {
    obj(&[("type", s(kind)), ("body", body)])
}

/// Appends an entry to the journal of the project in `dir`, past the bus.
fn append(dir: &Path, body: DraftBody) -> Digest {
    let (location, lock) = ProjectLocation::open(dir, OpenMode::Write).unwrap();
    let journal = Journal::open(location, lock.unwrap(), "record").unwrap();
    let logical_parent = match &body {
        DraftBody::HeadMove(moved) => Some(moved.to),
        _ => RecordJournal::branch_head(&journal, "main").unwrap(),
    };
    let draft = EntryDraft {
        stream: "record".into(),
        branch: "main".into(),
        logical_parent,
        time: host_time(),
        principal: PrincipalDraft { kind: PrincipalKind::Script, identity: s("test"), on_behalf_of: None },
        ai_assistance: AiAssistance::None,
        manifests: Manifests { registry: Digest([1; 32]), kernel: fid_journal::NO_KERNEL_MANIFEST, kernel_state: None },
        reason: None,
        human_assertion: None,
        agent_coedited: false,
        promoted: None,
        body,
    };
    journal.append(AppendRequest::new(draft)).unwrap()
}

fn with_events(events: Vec<CValue>) -> DraftBody {
    DraftBody::Command(CommandDraft {
        id: "demo.write".into(),
        major: 1,
        class: SideEffect::W2,
        determinism: Determinism::D0,
        seed: 0,
        args: obj(&[]),
        events,
        inputs: Vec::new(),
        consumed_r1: Vec::new(),
        outputs: Vec::new(),
        algorithms: Vec::new(),
        event_sources: Vec::new(),
        replay: None,
    })
}

/// The body of a first stage that the tree of the project in `dir` takes, with `metadata`.
fn stage_added(dir: &Path, metadata: &[(&str, CValue)]) -> CValue {
    let store = Store::open(dir, OpenMode::Read).unwrap();
    let namespace = Uuid::parse(store.location().uuid()).unwrap();
    let tree = Tree::new(namespace, Arc::new(ElementTypeRegistry::new())).unwrap();
    obj(&[
        ("adopts", s(&tree.default_stage_id().to_string())),
        ("id", s(GROUP)),
        ("label", s("1")),
        ("metadata", obj(metadata)),
        ("run", s(GROUP)),
        ("serial", CValue::Null),
    ])
}

/// The detail of the refusal to open the project in `base`, the same in both modes. The lock of
/// the write mode is free again.
fn not_opened(base: &Path, dir: &Path) -> String {
    let refusal = |mode| {
        let mut h = host(plain_host(), PortKind::Cli, roots("work", "export", base));
        let e = h.open_project(ProjectRef::Handle("root:work/p".to_string()), mode).unwrap_err();
        assert!(!h.has_project());
        assert_eq!(e.code(), "internal", "{e}");
        e.to_string()
    };
    let detail = refusal(OpenMode::Read);
    assert_eq!(refusal(OpenMode::Write), detail);
    assert_eq!(lock_record(dir).trim(), "");
    detail
}

/// A journal with what the state cannot show is not opened: an element, metadata, tags, a head
/// moved from where it was not, and an event that the tree refuses.
#[test]
fn ac13_an_unknown_state_is_not_opened() {
    for kind in ["ElementCreated", "ElementSlotSet", "MetadataSet", "TagsSet"] {
        let base = temp_dir("unfolded");
        let dir = new_project(&base);
        append(&dir, with_events(vec![event(kind, obj(&[]))]));
        assert!(not_opened(&base, &dir).contains(kind));
    }

    let base = temp_dir("moved");
    let dir = new_project(&base);
    let first = append(&dir, with_events(Vec::new()));
    let second = append(&dir, with_events(Vec::new()));
    append(&dir, DraftBody::HeadMove(HeadMove { from: second, to: first }));
    open(&base, OpenMode::Read);
    append(&dir, DraftBody::HeadMove(HeadMove { from: second, to: first }));
    assert!(not_opened(&base, &dir).contains("does not match branch main head"));

    let base = temp_dir("no-group");
    let dir = new_project(&base);
    append(&dir, with_events(vec![event("Renamed", obj(&[("id", s(GROUP)), ("name", s("x"))]))]));
    assert!(not_opened(&base, &dir).contains(GROUP));

    // An error of the journal, whatever the rule says of the parameter of a call.
    let base = temp_dir("no-parent");
    let dir = new_project(&base);
    let orphan = obj(&[("id", s(GROUP)), ("name", s("g")), ("parent", s(GROUP))]);
    append(&dir, with_events(vec![event("GroupCreated", orphan)]));
    assert!(not_opened(&base, &dir).contains(GROUP));

    // A stage whose metadata nothing has checked.
    let base = temp_dir("stage-plain");
    let dir = new_project(&base);
    let plain = event("StageAdded", stage_added(&dir, &[]));
    append(&dir, with_events(vec![plain]));
    open(&base, OpenMode::Read);
    let base = temp_dir("stage-metadata");
    let dir = new_project(&base);
    append(&dir, with_events(vec![event("StageAdded", stage_added(&dir, &[("note", s("x"))]))]));
    assert!(not_opened(&base, &dir).contains("metadata in StageAdded"));

    // One ID for a container and a group.
    let base = temp_dir("both");
    let dir = new_project(&base);
    let root = root_group(&dir);
    let group = obj(&[("id", s(GROUP)), ("name", s("g")), ("parent", s(&root))]);
    append(&dir, with_events(vec![event("GroupCreated", group)]));
    open(&base, OpenMode::Read);
    append(&dir, with_events(vec![event("ContainerCreated", obj(&[("id", s(GROUP)), ("kind", s("project.part"))]))]));
    assert!(not_opened(&base, &dir).contains("is a container and an entity"));
}

/// A handler that returns the event that its parameters name, after the group if they have one.
struct Two;

impl Handler for Two {
    fn run(&self, _: &dyn StateView, params: &ValidParams, _: &HandlerCtx) -> Result<Vec<Event>, HandlerError> {
        let CValue::Obj(p) = params.value() else { panic!() };
        let CValue::Str(kind) = &p["kind"] else { panic!() };
        let mut events = Vec::new();
        if let Some(group) = p.get("group") {
            events.push(Event::new(EventType::new("GroupCreated")?, group.clone()));
        }
        events.push(Event::new(EventType::new(kind)?, p["body"].clone()));
        Ok(events)
    }
}

fn demo_def() -> CommandDef {
    let json = r#"{"id":"demo.write","major":1,"title":"Demo","description":"A test-only command.",
"params_schema":{"type":"object","additionalProperties":false,"required":["body","kind"],
"properties":{"body":{"type":"object"},"group":{"type":"object"},"kind":{"type":"string"}}},
"result_schema":{"type":"object"},"side_effect":"W2","mcp_projection":"exposed","determinism":"D0",
"idempotency":"none","fs_effect":"none","undo":"head_move","preconditions":[],
"effects":["ContainerCreated","ElementCreated","ElementSlotSet","GroupCreated","HeadMoved","MetadataSet","Renamed","StageAdded","TagsSet"],
"algorithms":[],"exposure":["cli","gui","mcp"],"human_only":false,"network":"none","cli_bare":false,
"lifecycle":{"state":"active","since":"2026-12-15"},"web":"available"}"#;
    CommandDef::from_value(parse(json.as_bytes()).unwrap()).unwrap()
}

/// A commit that the state cannot take is refused whole, before anything is written.
#[test]
fn ac13_a_commit_that_is_not_applied_is_not_written() {
    let base = temp_dir("refused");
    let dir = new_project(&base);
    let mut defs = fid_compose::workspace_defs().unwrap();
    defs.push(demo_def());
    let demo = HandlerSource { krate: "demo", project: |set, _| set.register(demo_def(), Box::new(Two)), free: None };
    let sources = HANDLER_SOURCES.into_iter().chain([demo]).collect();
    let catalogue = fid_registry_build::workspace_catalogue().unwrap();
    let comp = Composition::new(defs, catalogue, sources, unwired_list()).unwrap();
    let mut h = InProcessHost::with_host(plain_host(), PortKind::Cli, roots("work", "export", &base), comp).unwrap();
    h.open_project(ProjectRef::Handle("root:work/p".into()), OpenMode::Write).unwrap();
    let mut t = tracker(h.into_transport());

    for kind in ["ElementCreated", "ElementSlotSet", "MetadataSet", "TagsSet"] {
        let envelope = send(&mut t, "demo.write@1", obj(&[("kind", s(kind)), ("body", obj(&[]))]));
        assert_eq!(envelope.outcome, Outcome::Failed, "{kind}: {envelope:?}");
    }
    let stage = [("kind", s("StageAdded")), ("body", stage_added(&dir, &[("note", s("x"))]))];
    assert_eq!(send(&mut t, "demo.write@1", obj(&stage)).outcome, Outcome::Failed);
    let group = obj(&[("id", s(GROUP)), ("name", s("g")), ("parent", s(&root_group(&dir)))]);
    let mut write = |kind: &str, body: CValue| -> Envelope {
        send(&mut t, "demo.write@1", obj(&[("group", group.clone()), ("kind", s(kind)), ("body", body)]))
    };
    let part = obj(&[("id", s(GROUP)), ("kind", s("project.part"))]);
    let unknown = obj(&[("id", s("0190a3b2-0000-7000-8000-000000000009")), ("name", s("x"))]);
    for (kind, body) in [("ElementCreated", obj(&[])), ("ContainerCreated", part), ("Renamed", unknown)] {
        let envelope = write(kind, body);
        assert_eq!(envelope.outcome, Outcome::Failed, "{kind}: {envelope:?}");
        assert!(journal_headers(&dir).is_empty(), "{kind}");
    }
    // The group was in each of them. It is still free.
    let envelope = write("Renamed", obj(&[("id", s(GROUP)), ("name", s("y"))]));
    assert_eq!(envelope.outcome, Outcome::Committed, "{envelope:?}");
    commit(&mut t, "project.rename_element@1", &[("id", s(GROUP)), ("name", s("z"))]);
    // A move from a state that is not the head, and one to a state that does not exist.
    let hashes: Vec<String> = journal_headers(&dir).iter().map(|h| text_at(h, &["hash"]).unwrap()).collect();
    let nowhere = fid_canon::digest_bytes(b"nowhere").to_string();
    for (from, to) in [(&hashes[0], &hashes[0]), (&hashes[1], &nowhere)] {
        let body = obj(&[("branch", s("main")), ("from", s(from)), ("to", s(to))]);
        let envelope = send(&mut t, "demo.write@1", obj(&[("kind", s("HeadMoved")), ("body", body)]));
        assert_eq!(envelope.outcome, Outcome::Failed, "{envelope:?}");
        assert_eq!(journal_headers(&dir).len(), 2);
    }
    let body = obj(&[("branch", s("main")), ("from", s(&hashes[1])), ("to", s(&hashes[0]))]);
    let moved = send(&mut t, "demo.write@1", obj(&[("kind", s("HeadMoved")), ("body", body)]));
    assert_eq!(moved.outcome, Outcome::Committed, "{moved:?}");
    drop(t);
    commit(&mut open(&base, OpenMode::Write), "project.rename_element@1", &[("id", s(GROUP)), ("name", s("w"))]);
}

/// A session that only reads shows what another one has written since, also after its own calls.
#[test]
fn ac12_a_reader_follows_a_writer() {
    let base = temp_dir("reader");
    new_project(&base);
    let mut writer = open(&base, OpenMode::Write);
    let mut reader = open(&base, OpenMode::Read);
    let stages = |t: &mut Track| {
        let listed = send(t, "project.list_stages@1", obj(&[]));
        assert_eq!(listed.outcome, Outcome::Computed, "{listed:?}");
        listed.result.unwrap()
    };
    let none = stages(&mut reader);
    assert_eq!(none, stages(&mut writer));
    let mut made = |command: &str, field: &str, params: &[(&str, CValue)]| {
        let envelope = send(&mut writer, command, obj(params));
        assert_eq!(envelope.outcome, Outcome::Committed, "{envelope:?}");
        text_at(&envelope.result.unwrap(), &[field]).unwrap()
    };
    let part = made("project.create_part@1", "part", &[("label", s("P"))]);
    let revision = made("project.create_revision@1", "revision", &[("part", s(&part)), ("label", s("A"))]);
    let plan = made("project.create_plan@1", "plan", &[("revision", s(&revision))]);
    let run = made("project.create_run@1", "run", &[("plan", s(&plan)), ("revision", s(&revision))]);
    made("project.add_stage@1", "stage", &[("run", s(&run)), ("label", s("1"))]);
    let one = stages(&mut reader);
    assert_ne!(one, none);
    assert_eq!(one, stages(&mut writer));
    let of_run = send(&mut reader, "project.list_stages@1", obj(&[("run", s(&run))]));
    assert_eq!(of_run.outcome, Outcome::Computed, "{of_run:?}");
}

/// `CORE.DEP.DELETE.STATE` AC-5: a deletion of something that the project does not have stops the opening,
/// whichever list has it.
#[test]
fn a_deletion_of_what_is_not_there_is_not_passed_over() {
    for list in ["elements", "scans", "selections"] {
        let base = temp_dir("deleted-unknown");
        let dir = new_project(&base);
        let ids = |of: &str| CValue::Arr(if of == list { vec![s(GROUP)] } else { Vec::new() });
        let body = obj(&[
            ("elements", ids("elements")),
            ("reason", CValue::Null),
            ("scans", ids("scans")),
            ("selections", ids("selections")),
        ]);
        append(&dir, with_events(vec![event("ElementsDeleted", body)]));
        let why = not_opened(&base, &dir);
        assert!(why.contains(GROUP), "{list}: {why}");
    }
}
