//! Exercise the registered CAD handlers against the same immutable geometry
//! that the state hook sees. Committing and reopening both fold bus events.
#![cfg(not(target_family = "wasm"))]
#![allow(clippy::unwrap_used, clippy::panic)]
mod geo_common;

use fid_bus::{
    error::{BusError, Code},
    handler::{
        effects_check, CancelToken, EntityId, EntityRef, Event, EventType, HandlerCtx, HandlerSet, SettingKey,
        StateView,
    },
    principal::{Channel, ChannelKind, Identity, PrincipalId, SessionId, SessionKey, SessionTable},
    validate::{validate_params_json, CommandTable},
};
use fid_canon::{CValue as V, Digest};
use fid_geo_cmd::geometry::bus::{is_geometry_event, register, GeometryHost, GeometryState};
use fid_project_cmd::SharedSource;
use fid_uuid::Uuid;
use geo_common::*;
use std::sync::{Arc, Mutex};

struct Host(Mutex<Arc<GeometryState>>);
impl GeometryHost for Host {
    fn snapshot(&self, _: &dyn StateView) -> Result<Arc<GeometryState>, BusError> {
        Ok(Arc::clone(&self.0.lock().unwrap()))
    }
}

struct View(Option<Arc<GeometryState>>);
impl StateView for View {
    fn entity(&self, id: &EntityId) -> Option<EntityRef<'_>> {
        self.0.as_ref()?.entity(id)
    }
    fn head(&self) -> Digest {
        Digest([0; 32])
    }
    fn setting(&self, _: &SettingKey) -> Option<V> {
        None
    }
}

struct Desk(SessionKey);
impl Channel for Desk {
    fn kind(&self) -> ChannelKind {
        ChannelKind::Gui
    }
    fn authenticated_identity(&self) -> Option<Identity> {
        Some(Identity::new(PrincipalId::new("desk").unwrap()))
    }
    fn session(&self) -> &SessionKey {
        &self.0
    }
}

struct Bus {
    host: Arc<Host>,
    handlers: HandlerSet,
    ctx: HandlerCtx,
    table: CommandTable,
}

impl Bus {
    fn new(p: Project) -> Self {
        Self::with_token(p, CancelToken::never())
    }

    fn with_token(p: Project, token: CancelToken) -> Self {
        let namespace = Uuid::from_bytes([9; 16]);
        let mut state = GeometryState::new(namespace);
        state.tree = p.tree;
        state.source = Arc::new(p.blobs);
        state.topology = Arc::new(p.bodies);
        state.edges = p.edges;
        state.states = p.states;
        state.selections = p.selections;
        state.know_loaded([]).unwrap();
        let host = Arc::new(Host(Mutex::new(Arc::new(state))));
        let mut handlers = HandlerSet::new();
        let ids: SharedSource = Arc::new(Mutex::new(p.ids));
        register(&mut handlers, namespace, &ids, "main", host.clone()).unwrap();
        assert_eq!(handlers.len(), 14);
        let mut sessions = SessionTable::new();
        let desk = Desk(sessions.open_session(SessionId::new("desk").unwrap()).unwrap());
        let ctx = HandlerCtx::derive(&sessions, &desk, 0, token).unwrap();
        let defs = fid_geo_cmd::command_defs()
            .unwrap()
            .into_iter()
            .filter(|d| handlers.get(&format!("{}@1", d.id)).is_ok())
            .collect();
        let table = CommandTable::build(
            View(None).head(),
            defs,
            fid_registry::Catalogue::from_json(include_bytes!(
                "../../../fixtures/core/reg/def/schema/catalogue/workspace_units.json"
            ))
            .unwrap(),
            &Default::default(),
        )
        .unwrap();
        assert!(table.compile_errors().is_empty(), "{:?}", table.compile_errors());
        Self { host, handlers, ctx, table }
    }

    fn state(&self) -> Arc<GeometryState> {
        self.host.snapshot(&View(None)).unwrap()
    }

    fn invoke(&self, command: &str, json: &str) -> Result<(Vec<Event>, V), BusError> {
        let key = format!("geo.{command}@1");
        let handler = self.handlers.get(&key)?;
        let def = self.handlers.def(&key)?;
        let resolved = self.table.resolve(&def.id, 1, self.ctx.principal())?;
        let view = View(Some(self.state()));
        let params = validate_params_json(&resolved, json.as_bytes(), &view)?.into_params();
        let (events, result) = handler.run_with_result(&view, &params, &self.ctx).map_err(|e| e.into_bus_error())?;
        effects_check(def, &events)?;
        let result = result.unwrap();
        resolved.validate_result(&result)?;
        Ok((events, result))
    }

    fn apply(&self, event: &Event) -> Result<(), BusError> {
        Arc::make_mut(&mut *self.host.0.lock().unwrap()).apply(event)
    }

    fn commit(&self, command: &str, json: &str) -> Event {
        let before = self.state();
        let (mut events, result) = self.invoke(command, json).unwrap();
        assert!(Arc::ptr_eq(&before, &self.state()));
        assert_eq!(events.len(), 1);
        let proposal = events.pop().unwrap();
        assert!(is_geometry_event(proposal.type_id().as_str()));
        assert_eq!(field(proposal.body(), "result"), &result);
        let event = Event::from_value(proposal.to_value()).unwrap();
        self.apply(&event).unwrap();
        event
    }
}

// The topology script stores the line direction in axis. The distance kernel
// evaluates a line along ref_dir, as in the GEO.DIST.FACE.BODY cube tests.
fn unit_cube() -> fid_geo_cad::Body {
    fixture::builder_with(&fixture::load("cube_labelled.json"), true).build().unwrap()
}

#[test]
fn frame_diagnostic_includes_both_uuids() {
    use fid_geo_types::{FrameRef, GeometryElement, PointSet};
    let mut p = Project::new();
    let target = p.body(unit_cube());
    let other = FrameRef::from_bytes([3; 16]);
    let points = p.add(GeometryElement::PointSet(PointSet::from_points(other, &[[0.; 3]]).unwrap()));
    let bus = Bus::new(p);
    let args = format!(r#"{{"target":"{target}","points":"{points}"}}"#);
    let error = bus.invoke("project_points", &args).unwrap_err();
    let detail = error.detail().as_untrusted_str();
    assert!(detail.contains("frame_mismatch"));
    for frame in [FRAME, other] {
        assert!(detail.contains(&Uuid::from_bytes(frame.to_bytes()).to_string()));
    }
}

#[test]
fn cancellation_requested_during_a_projection_returns_no_partial_result() {
    use fid_bus::handler::CancelSource;
    use fid_geo_cmd::cad_topo::BodySource;
    struct CancelOnRead {
        blobs: Arc<dyn BodySource + Send + Sync>,
        stop: CancelSource,
    }
    impl BodySource for CancelOnRead {
        fn read_blob(&self, digest: &fid_types::Digest) -> Result<Vec<u8>, fid_geo_cmd::CommandError> {
            let bytes = self.blobs.read_blob(digest)?;
            self.stop.cancel();
            Ok(bytes)
        }
    }
    let mut p = Project::new();
    let id = p.body(unit_cube());
    let stop = CancelSource::new();
    let bus = Bus::with_token(p, stop.token());
    let blobs = Arc::clone(&bus.state().source);
    Arc::make_mut(&mut *bus.host.0.lock().unwrap()).source = Arc::new(CancelOnRead { blobs, stop });
    let error = bus.invoke("project_points", &format!(r#"{{"target":"{id}","points":[[0.5,0.5,2]]}}"#)).unwrap_err();
    assert_eq!(error.code(), Code::Cancelled);
    assert!(bus.state().document.journal.is_empty());
}

/// `I18N.UNITS.EVERY.RESULT` AC-4: the report on a body with defects is what its schema says, which
/// [`Bus::invoke`] checks, and the gap is a length there.
#[test]
fn a_report_of_defects_is_what_its_schema_says() {
    let mut p = Project::new();
    let name = fixture::load("proj_defects/project.json");
    let id = p.body(fixture::build(name.get("body").str()));
    let bus = Bus::new(p);
    let (_, report) = bus.invoke("validate_body", &format!(r#"{{"body":"{id}","tolerance":"0.1um"}}"#)).unwrap();
    let defects = rows(field(&report, "defects"));
    let gap = defects.iter().find(|d| s(field(d, "kind")) == "OpenLoop").unwrap();
    assert!(matches!(field(gap, "gap_m"), V::Num(gap) if *gap > 1e-7), "{gap:?}");
}

#[test]
fn stored_body_commands_read_without_writing_and_extract_replays() {
    let mut p = Project::new();
    let id = p.body(unit_cube());
    let expected = p.cli(&["validate-body", &id.to_string()]).unwrap();
    let bus = Bus::new(p);
    let body = format!(r#"{{"body":"{id}"}}"#);
    let (events, values) = bus.invoke("describe_body", &body).unwrap();
    assert!(events.is_empty());
    assert!(!rows(field(&values, "ids")).is_empty());
    let (events, report) = bus.invoke("validate_body", &body).unwrap();
    assert!(events.is_empty());
    assert_eq!(report, expected);
    let (events, results) =
        bus.invoke("project_points", &format!(r#"{{"target":"{id}","points":[[0.5,0.5,2]]}}"#)).unwrap();
    assert!(events.is_empty());
    let hits = rows(field(&results, "results"));
    assert_eq!(hits.len(), 1);
    assert_eq!(field(&hits[0], "foot"), &V::Arr(vec![V::Num(0.5), V::Num(0.5), V::Num(1.0)]));
    assert_eq!(field(&hits[0], "signed_distance_m"), &V::Num(1.0));
    let before = bus.state();
    let args = format!(r##"{{"body":"{id}","vertices":["#1","#2"]}}"##);
    let event = bus.commit("extract_nominal", &args);
    assert_eq!(event.type_id().as_str(), "CadNominalsExtracted");
    assert_eq!(bus.state().document.nominals.elements().len(), 2);
    assert_eq!(bus.state().edges.edge_count(), 2);
    assert_eq!(bus.state().entities().count(), 2);
    for (id, body) in bus.state().entities() {
        let key = EntityId::new(&id.to_string()).unwrap();
        assert_eq!(bus.state().entity(&key).unwrap().kind, "cad_nominal");
        assert_eq!(bus.state().body(&id), Some(body));
    }
    let mut reopened = (*before).clone();
    reopened.apply(&event).unwrap();
    assert_eq!(reopened.document.nominals, bus.state().document.nominals);
    assert_eq!(reopened.edges, bus.state().edges);
    let missing = Bus::new(Project::new());
    let err = missing.invoke("describe_body", &body).unwrap_err();
    // The bus sees it before the command does, and says as much.
    assert_eq!(err.code(), Code::Validation);
    assert!(err.detail().as_untrusted_str().contains(&id.to_string()));
    assert!(missing.apply(&event).is_err());
    assert!(missing.state().document.journal.is_empty());
}

#[test]
fn refusals_keep_bounded_diagnostics_without_echoing_labels_or_names() {
    let mut p = Project::new();
    let id = p.body(fixture::build("../nominal/proj_block/body"));
    let bus = Bus::new(p);
    let event = bus.commit("create_group", r#"{"name":"private name"}"#);
    let gid = Uuid::parse(s(field(field(event.body(), "result"), "id"))).unwrap();
    let deps =
        (1..=25).map(|n| fid_dep::EdgesSet::new(Uuid::from_bytes([n; 16]), vec![gid]).unwrap()).collect::<Vec<_>>();
    Arc::make_mut(&mut *bus.host.0.lock().unwrap()).edges.apply(&deps).unwrap();
    let e = bus.invoke("delete_group", r#"{"group":"private name"}"#).unwrap_err();
    let message = e.detail().as_untrusted_str();
    assert!(message.contains("in_use") && !message.contains("private name"));
    for n in 1..=25 {
        assert_eq!(message.contains(&Uuid::from_bytes([n; 16]).to_string()), n <= 20);
    }
    let e = bus.invoke("extract_nominal", &format!(r#"{{"body":"{id}","faces":["f.freeform"]}}"#)).unwrap_err();
    let message = e.detail().as_untrusted_str();
    assert!(message.contains("nothing_recognised") && message.contains("best_deviation_m="));
    assert!(message.contains(&fid_project::value_digest(b"f.freeform").to_string()));
    assert!(!message.contains("f.freeform"));
    assert_eq!(bus.state().document.journal.len(), 1);
}

#[test]
fn all_collection_commands_replay_exactly_and_bad_proposals_do_not_publish() {
    let mut p = Project::new();
    let body = p.body(unit_cube());
    let bus = Bus::new(p);
    let mut reopened = (*bus.state()).clone();
    let commands = [
        ("create_group", r#"{"name":"one"}"#.into()),
        ("create_layer", r#"{"name":"two"}"#.into()),
        ("assign_group", format!(r#"{{"group":"one","add":[{{"body":"{body}"}}]}}"#)),
        ("assign_layer", format!(r#"{{"layer":"two","add":[{{"body":"{body}"}}]}}"#)),
        ("rename_group", r#"{"group":"one","name":"new group"}"#.into()),
        ("rename_layer", r#"{"layer":"two","name":"new layer"}"#.into()),
        ("hide_layer", r#"{"layer":"new layer"}"#.into()),
        ("show_layer", r#"{"layer":"new layer"}"#.into()),
        ("delete_group", r#"{"group":"new group"}"#.into()),
        ("delete_layer", r#"{"layer":"new layer"}"#.into()),
    ];
    for (cmd, args) in commands {
        let event = bus.commit(cmd, &args);
        assert_eq!(event.type_id().as_str(), "CadCollectionsChanged");
        if cmd == "create_group" {
            let mut body = event.body().clone();
            let V::Obj(fields) = &mut body else { panic!() };
            let V::Obj(result) = fields.get_mut("result").unwrap() else { panic!() };
            result.insert("digest".into(), V::Str("wrong".into()));
            assert!(reopened.apply(&Event::new(event.type_id().clone(), body)).is_err());
            assert!(reopened
                .apply(&Event::new(EventType::new("CadNominalsExtracted").unwrap(), event.body().clone()))
                .is_err());
            assert!(reopened.document.collections.groups().is_empty());
            assert!(reopened.document.journal.is_empty());
            assert_eq!(reopened.tree.len(), 1);
        }
        reopened.apply(&event).unwrap();
        assert_eq!(reopened.document.collections, bus.state().document.collections);
        assert_eq!(reopened.document.journal, bus.state().document.journal);
        assert_eq!(reopened.edges, bus.state().edges);
    }
    assert_eq!(reopened.tree.len(), 1);
    assert!(reopened.document.journal.iter().all(|entry| entry.principal.principal_id() == "desk"));
}

/// `all` through the schema, in the form that `--faces all` of the terminal has.
#[test]
fn every_face_can_be_named_with_one_word() {
    let mut p = Project::new();
    let id = p.body(unit_cube());
    let bus = Bus::new(p);
    let run = |faces: &str| bus.invoke("extract_nominal", &format!(r#"{{"body":"{id}","faces":{faces}}}"#));
    let (events, result) = run(r#"["all"]"#).unwrap();
    assert_eq!((events.len(), rows(field(&result, "created")).len()), (1, 6));
    for refused in [r#""all""#, r#"["all","all"]"#, r#"["every"]"#] {
        assert!(run(refused).is_err(), "{refused}");
    }
}
