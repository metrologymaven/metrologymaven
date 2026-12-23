//! Drawings and their balloons (`fid_report::balloon`) on the open project.
//!
//! **State.** The drawings, the balloon register and the characteristics made from balloons are
//! rebuilt for each call from the committed events at its head, with the checks of the replay of
//! each part. An event that does not replay stops the command: a register with a balloon missing
//! would give its number away again.
//!
//! Each event is replayed on the state at its place, so a balloon is checked against the size that its
//! sheet had then.
//!
//! **The file of a drawing** is in the event that imports it, as base64, so that no file outside the
//! project is needed later and no copy survives a refused commit. The bound of a command's payload
//! is therefore the bound of a drawing. The sheets that the import made are in the event too, under the digest
//! of its result: a scan is not decoded again for each call.
//!
//! **Characteristics.** A balloon links to a characteristic that `report.add_char_balloon@1` made. The
//! results imported from files have no such characteristic and get no balloon, so an exported table
//! says that they are not evaluated.

use base64::prelude::*;
use fid_bus::error::BusError;
use fid_bus::handler::{
    EntityId, Event, EventType, ExecCaps, Handler, HandlerCtx, HandlerError, HandlerOutcome, HandlerSet, PreparedFile,
    StateView, ValidParams,
};
use fid_bus::policy::fs::{RootKind, Roots};
use fid_canon::{to_canonical_bytes, CValue};
use fid_gdt::chars::cmds::{CreateEnv, GdtState, PlanIndex};
use fid_gdt::chars::dprof::{Branch, KeyVocabulary};
use fid_gdt::chars::qpid::QpidAssigner;
use fid_gdt::chars::spec::PlanId;
use fid_io_reg::{RootId, RootSet};
use fid_project::id::IdIndex;
use fid_project::{uuid_v7, Container, ObservationSource as _, SystemSource, Uuid};
use fid_registry::{CommandDef, DefError};
use fid_replay::ReplayOutcome;
use fid_report::balloon::auto_export::{PackSources, EXPORT_BALLOON_PACK};
use fid_report::balloon::auto_propose::{carried, AtBalloon, Carried, ProposeEnv, PROPOSE_BALLOONS};
use fid_report::balloon::char::{self, CharBalloonEnv, CharsOn, ReplaySources, ADD_CHAR_BALLOON};
use fid_report::balloon::register::{self, BalloonEvent, BalloonRegister, RegisterEnv, RegisterSink};
use fid_report::balloon::sheet::{
    self, DrawingBlobBackend as _, DrawingEvent, DrawingRevId, DrawingSheet, DrawingStore, ImportEnv,
    MemoryDrawingBlobs, SheetError, UuidV7Gen, ADD_DRAWING_BALLOON, CARRY_DRAWING_BALLOON, LIST_DRAWING_BALLOON,
    SET_SIZE_DRAWING_BALLOON,
};
use fid_report::fmt::Catalog;
use fid_report_out::balloon_pack::{self, PackRequest, PreparedPack};
use fid_report_out::ExportSink;
use fid_types::Digest;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Display;
use std::sync::Arc;

use crate::interop::{file, root_set, who};
use crate::sources::ProjectParts;
use crate::uncertainty::{failed, invalid, not_now, unknown};

/// The events of this module, in [`crate::compose`]'s list of project operations.
pub(crate) const EVENTS: [&str; 9] = [
    register::ADD_BALLOON,
    ADD_CHAR_BALLOON,
    ADD_DRAWING_BALLOON,
    CARRY_DRAWING_BALLOON,
    register::MOVE_BALLOON,
    register::RELINK_BALLOON,
    register::REMOVE_BALLOON,
    register::RENUMBER_BALLOON,
    SET_SIZE_DRAWING_BALLOON,
];

/// Most bytes of a drawing. As base64 this is 8,000,000 bytes, and the rest of its event has to fit into the
/// 8 MiB of a journal entry too.
const MAX_DRAWING: u64 = 6_000_000;

/// The refusal of a drawing of `size` bytes.
fn too_large(size: u64) -> BusError {
    invalid(format!(
        "report.limit_exceeded: this drawing has {}.{} MB, and one of more than 6 MB cannot be kept in a project; export \
         it with a lower resolution, or each sheet as a file of its own, with a \
         revision label of its own",
        size / 1_000_000,
        size % 1_000_000 / 100_000
    ))
}

const OLD_DRAWING: &str = "a drawing in this project was stored by an earlier version of this program that was never \
                           released, and this version cannot read it; undo its import, or start a new project and \
                           import the drawing there";

/// The refusal of a command, by its stable code.
fn refused(code: &str, e: impl Display) -> BusError {
    match code {
        "report.not_found" => unknown(e),
        "report.store_invalid" => failed(e),
        "report.balloon_number_taken"
        | "report.char_already_ballooned"
        | "report.sheet_not_ready"
        | "report.sheet_has_balloons"
        | "report.drawing_revision_exists"
        | "report.no_balloons"
        | "report.drawing_not_pdf"
        | "report.export_exists"
        | "report.callout_changed"
        | "report.carry_target_invalid" => not_now(e),
        _ => invalid(e),
    }
}

/// `refused` for each error type of the library.
macro_rules! refuse {
    ($result:expr) => {
        $result.map_err(|e| refused(e.code(), &e))
    };
}

struct NewIds;
impl UuidV7Gen for NewIds {
    fn next_v7(&mut self) -> Result<Uuid, SheetError> {
        let drawn = SystemSource.draw_v7().map_err(|e| e.to_string());
        drawn.and_then(|(ms, bits)| uuid_v7(ms, &bits).map_err(|e| e.to_string())).map_err(SheetError::Store)
    }
}

/// The plans and the taken IDs of the project.
struct InProject<'a>(&'a dyn StateView);
impl InProject<'_> {
    fn container(&self, id: &str) -> Option<Container> {
        Container::from_value(self.0.entity(&EntityId::new(id).ok()?)?.body).ok()
    }
}
impl PlanIndex for InProject<'_> {
    fn has_plan(&self, plan: &PlanId) -> bool {
        matches!(self.container(plan.as_str()), Some(Container::Plan(_)))
    }
}
impl IdIndex for InProject<'_> {
    fn contains_id(&self, id: &Uuid) -> bool {
        EntityId::new(&id.to_string()).is_ok_and(|id| self.0.entity(&id).is_some())
    }
}

/// The drawings and balloons at the head of a call.
pub(crate) struct State {
    pub(crate) drawings: DrawingStore,
    pub(crate) blobs: MemoryDrawingBlobs,
    pub(crate) register: BalloonRegister,
    pub(crate) gdt: GdtState,
}

fn stored(e: impl Display) -> BusError {
    failed(format!("a stored drawing or balloon cannot be read: {e}"))
}

impl State {
    pub(crate) fn read(view: &dyn StateView, ctx: &HandlerCtx) -> Result<State, HandlerError> {
        let mut blobs = MemoryDrawingBlobs::default();
        let mut drawings = DrawingStore::new();
        let mut register = BalloonRegister::new();
        let mut gdt = GdtState::default();
        // No event of GDT.CHAR.DPROF is among these, so nothing asks for a profile or a vocabulary.
        let content = BTreeMap::<Digest, (Vec<u8>, Digest)>::new();
        let vocabs = BTreeMap::<Digest, KeyVocabulary>::new();
        for (_, event) in view.project_events() {
            let kind = event.type_id().as_str();
            if !EVENTS.contains(&kind) {
                continue;
            }
            if ctx.cancel().is_cancelled() {
                return Err(HandlerError::Cancelled);
            }
            let CValue::Obj(body) = event.body() else { return Err(stored("no object").into()) };
            let whole = body.get("event").ok_or_else(|| stored("no event"))?;
            if [ADD_DRAWING_BALLOON, SET_SIZE_DRAWING_BALLOON, CARRY_DRAWING_BALLOON].contains(&kind) {
                let done = match DrawingEvent::from_value(whole).map_err(stored)? {
                    DrawingEvent::AddDrawingBalloon(add) => {
                        let (Some(CValue::Str(source)), Some(CValue::Arr(sheets))) =
                            (body.get("source"), body.get("sheets"))
                        else {
                            return Err(failed(OLD_DRAWING).into());
                        };
                        let source = BASE64_STANDARD.decode(source).map_err(stored)?;
                        if blobs.put_blob(&source).map_err(stored)?.digest != add.source_digest {
                            return Err(stored("the drawing is another").into());
                        }
                        let sheets = sheets.iter().map(DrawingSheet::from_value).collect::<Result<_, _>>();
                        sheet::restore_added(&mut drawings, &add, sheets.map_err(stored)?)
                    }
                    event => sheet::replay_next(&mut drawings, &blobs, &event),
                };
                done.map_err(|_| stored("the drawings do not replay"))?;
            }
            if ![ADD_DRAWING_BALLOON, SET_SIZE_DRAWING_BALLOON].contains(&kind) {
                let sources = ReplaySources { sheets: &drawings, content: &content, vocabs: &vocabs };
                let whole = to_canonical_bytes(whole).map_err(stored)?;
                if char::replay_next(&mut gdt, &mut register, &whole, sources) != ReplayOutcome::Identical {
                    return Err(stored("the balloons do not replay").into());
                }
            }
        }
        Ok(State { drawings, blobs, register, gdt })
    }
}

struct Adapter {
    /// The definition, with `file` as a path ([`with_file`]).
    def: CommandDef,
    id: String,
    roots: Arc<Roots>,
    namespace: Uuid,
}

/// The two files of an export, under temporary names until the commit.
struct Files(PreparedPack);
impl PreparedFile for Files {
    fn place(self: Box<Self>) -> Result<(), BusError> {
        self.0.place().map(drop).map_err(|e| refused(e.code(), &e))
    }
    fn discard(self: Box<Self>) {}
}

/// The library keeps what agents and scripts create apart from the work of people. Here the branch of the
/// journal does that: only its own events are at the head of a call, and all of them count.
const SEEN: Branch = Branch::Agent;

fn wire(value: &CValue) -> Result<CValue, BusError> {
    let bytes = to_canonical_bytes(value).map_err(failed)?;
    fid_canon::parse_with_limits(&bytes, bytes.len(), 96).map_err(failed)
}

fn text<'a>(params: &'a CValue, key: &str) -> Option<&'a str> {
    match params {
        CValue::Obj(o) => match o.get(key) {
            Some(CValue::Str(s)) => Some(s),
            _ => None,
        },
        _ => None,
    }
}

/// What the new drawing says at the balloons that were carried to it.
fn add_compared(done: &mut CValue, state: &State, params: &CValue) -> Result<(), BusError> {
    let to = Uuid::parse(text(params, "to").unwrap_or_default()).map_err(failed)?;
    let to = DrawingRevId::new(to).ok_or_else(|| failed("no drawing revision"))?;
    let all = carried(&state.drawings, &state.blobs, &state.register, to);
    let rows =
        |of: &dyn Fn(&Carried) -> bool| CValue::Arr(all.iter().filter(|c| of(c)).map(Carried::to_value).collect());
    if let CValue::Obj(done) = done {
        done.insert("changed".into(), rows(&|c| c.is_changed()));
        done.insert("not_compared".into(), rows(&|c| matches!(c.at, AtBalloon::NotCompared(_))));
    }
    Ok(())
}

impl Adapter {
    /// Runs the command on `state`, which is a copy in memory, also in a dry run. What it changed is in
    /// the journals of `state`.
    fn execute(
        &self,
        state: &mut State,
        view: &dyn StateView,
        params: &CValue,
        ctx: &HandlerCtx,
    ) -> Result<CValue, BusError> {
        let who = who(ctx);
        let project = InProject(view);
        match self.id.as_str() {
            ADD_DRAWING_BALLOON => {
                let part = text(params, "part_rev").unwrap_or_default();
                if !matches!(project.container(part), Some(Container::Revision(_))) {
                    return Err(unknown("report.not_found{part revision}"));
                }
                let mut given = params.clone();
                if let CValue::Obj(given) = &mut given {
                    let path = text(params, "file").unwrap_or_default();
                    given.insert("file".into(), CValue::Str(file(&self.roots, ctx, &self.def, "file", path)?));
                }
                let roots = root_set(&self.roots)?;
                let opened = roots.resolve_import(who, text(&given, "file").unwrap_or_default()).map_err(invalid)?;
                let size = opened.file.metadata().map_err(failed)?.len();
                if size > MAX_DRAWING {
                    return Err(too_large(size));
                }
                let sink = RegisterSink { register: &mut state.register, chars: &CharsOn(&state.gdt, SEEN) };
                let mut env = ImportEnv { roots: &roots, principal: who, blobs: &mut state.blobs, ids: &mut NewIds };
                refuse!(sheet::execute(&self.id, &given, &mut state.drawings, &sink, &mut env))
            }
            LIST_DRAWING_BALLOON | SET_SIZE_DRAWING_BALLOON => {
                let roots = RootSet::new();
                let sink = RegisterSink { register: &mut state.register, chars: &CharsOn(&state.gdt, SEEN) };
                let mut env = ImportEnv { roots: &roots, principal: who, blobs: &mut state.blobs, ids: &mut NewIds };
                refuse!(sheet::execute(&self.id, params, &mut state.drawings, &sink, &mut env))
            }
            CARRY_DRAWING_BALLOON => {
                let mut sink = RegisterSink { register: &mut state.register, chars: &CharsOn(&state.gdt, SEEN) };
                let mut done = refuse!(sheet::execute_carry(params, &mut state.drawings, &mut sink, &mut NewIds))?;
                add_compared(&mut done, state, params)?;
                Ok(done)
            }
            ADD_CHAR_BALLOON => {
                let mut source = SystemSource;
                let mut ids = QpidAssigner::new(self.namespace, &mut source, &project);
                let mut env = CharBalloonEnv {
                    gdt: CreateEnv { ids: &mut ids, plans: &project },
                    sheets: &state.drawings,
                    balloon_ids: &mut NewIds,
                };
                let done = char::execute(&mut state.gdt, &mut state.register, &mut env, who, params, false);
                let mut done = refuse!(done)?.to_value();
                // [`SEEN`] is no place that the user knows.
                if let (CValue::Obj(done), false) = (&mut done, who == fid_io_reg::Principal::Agent) {
                    done.insert("branch".into(), CValue::Str(Branch::Working.as_str().to_owned()));
                }
                Ok(done)
            }
            _ => {
                let env = RegisterEnv { sheets: &state.drawings, chars: &CharsOn(&state.gdt, SEEN) };
                refuse!(register::execute(&self.id, params, &mut state.register, &env, &mut NewIds))
            }
        }
    }

    /// The events that the command added to the journals of `state`.
    fn events(&self, state: &State, drawings: usize, balloons: usize, dry_run: bool) -> Result<Vec<Event>, BusError> {
        let mut bodies = Vec::new();
        for event in state.drawings.journal().iter().skip(drawings) {
            let mut body = BTreeMap::from([("event".to_string(), wire(&event.to_value())?)]);
            match event {
                DrawingEvent::AddDrawingBalloon(add) => {
                    let source = state.blobs.get_blob(&add.source_blob_digest).map_err(failed)?;
                    let source = source.ok_or_else(|| failed("the drawing is not at hand"))?;
                    if source.len() as u64 > MAX_DRAWING {
                        return Err(too_large(source.len() as u64));
                    }
                    let sheets = add.sheet_ids.iter().filter_map(|id| state.drawings.sheet(*id));
                    let sheets = sheets.map(|s| wire(&s.to_value())).collect::<Result<_, _>>()?;
                    body.insert("sheets".into(), CValue::Arr(sheets));
                    if !dry_run {
                        body.insert("source".into(), CValue::Str(BASE64_STANDARD.encode(source)));
                    }
                }
                // The register has the same event, and one is enough.
                DrawingEvent::CarryDrawingBalloon(_) => continue,
                DrawingEvent::SetSizeDrawingBalloon { .. } => {}
            }
            bodies.push((event.kind(), body));
        }
        for event in state.register.journal().iter().skip(balloons) {
            let body = BTreeMap::from([("event".to_string(), wire(&BalloonEvent::to_value(event))?)]);
            bodies.push((event.kind(), body));
        }
        bodies.into_iter().map(|(kind, body)| Ok(Event::new(EventType::new(kind)?, CValue::Obj(body)))).collect()
    }

    fn propose(&self, state: &State, params: &CValue) -> Result<HandlerOutcome, BusError> {
        let env = ProposeEnv { drawings: &state.drawings, blobs: &state.blobs, register: &state.register };
        let (proposals, event) = refuse!(fid_report::balloon::auto_propose::execute(&env, params))?;
        let event = Event::new(EventType::new(PROPOSE_BALLOONS)?, wire(&event.to_value())?);
        Ok(HandlerOutcome::with_result(vec![event], Some(wire(&proposals.to_value())?)))
    }

    /// An approved export folder, written `root:work` or `root://work`, as the library wants it.
    fn folder(&self, given: &str) -> Result<String, BusError> {
        let name = given.strip_prefix("root:").map(|n| n.strip_prefix("//").unwrap_or(n).trim_end_matches('/'));
        let roots = self.roots.iter().filter(|r| r.kind() == RootKind::Export);
        let folders: Vec<_> = roots.map(|r| r.id().as_str()).collect();
        if let Some(name) = name.filter(|n| folders.contains(n)) {
            return Ok(format!("root://{name}"));
        }
        let example = folders.first().copied().unwrap_or("work");
        let known = if folders.is_empty() {
            "no folder is approved for export yet".to_owned()
        } else {
            format!("approved for export: {}", folders.join(", "))
        };
        Err(invalid(format!(
            "out_dir: name an approved folder and nothing below it, for example root:{example}; {known}"
        )))
    }

    fn export(
        &self,
        state: &State,
        params: &CValue,
        ctx: &HandlerCtx,
        dry_run: bool,
    ) -> Result<HandlerOutcome, BusError> {
        let mut request = refuse!(PackRequest::from_value(params))?;
        request.out_dir = self.folder(&request.out_dir)?;
        let roots = root_set(&self.roots)?;
        // Each export root of the machine settings is meant as a local folder. The sink itself refuses
        // one that lies on a network file system.
        let local = self.roots.iter().filter(|r| r.kind() == RootKind::Export);
        let local: BTreeSet<RootId> = local.filter_map(|r| RootId::new(r.id().as_str())).collect();
        let sink = ExportSink::new(&roots, &local);
        let (results, catalog) = (BTreeMap::new(), Catalog::english());
        let from = PackSources {
            drawings: &state.drawings,
            blobs: &state.blobs,
            register: &state.register,
            characteristics: &state.gdt,
            branch: SEEN,
            results: &results,
            catalog: &catalog,
        };
        if dry_run {
            let result = refuse!(balloon_pack::check(&request, from, &sink, who(ctx)))?;
            return Ok(HandlerOutcome::with_result(vec![], Some(wire(&result.to_value())?)));
        }
        let pack = refuse!(balloon_pack::prepare(&request, from, &sink, who(ctx)))?;
        let event = Event::new(EventType::new(EXPORT_BALLOON_PACK)?, wire(pack.event())?);
        let mut outcome = HandlerOutcome::with_result(vec![event], Some(wire(&pack.result().to_value())?));
        outcome.prepared.push(Box::new(Files(pack)));
        Ok(outcome)
    }
}

impl Handler for Adapter {
    fn run(&self, _: &dyn StateView, _: &ValidParams, _: &HandlerCtx) -> Result<Vec<Event>, HandlerError> {
        Err(failed("balloon commands require the extended bus").into())
    }

    fn run_extended(
        &self,
        view: &dyn StateView,
        params: &ValidParams,
        ctx: &HandlerCtx,
        caps: &ExecCaps<'_, '_>,
    ) -> Result<HandlerOutcome, HandlerError> {
        let mut state = State::read(view, ctx)?;
        let params = params.value();
        match self.id.as_str() {
            PROPOSE_BALLOONS => return Ok(self.propose(&state, params)?),
            EXPORT_BALLOON_PACK => return Ok(self.export(&state, params, ctx, caps.dry_run())?),
            _ => {}
        }
        let (drawings, balloons) = (state.drawings.journal().len(), state.register.journal().len());
        let result = self.execute(&mut state, view, params, ctx)?;
        let events = self.events(&state, drawings, balloons, caps.dry_run())?;
        Ok(HandlerOutcome::with_result(events, Some(wire(&result)?)))
    }
}

/// The definition of the import does not say that `file` is a path. The checks of the bus need it.
fn with_file(mut def: CommandDef) -> CommandDef {
    if let CValue::Obj(schema) = &mut def.params_schema {
        if let Some(CValue::Obj(properties)) = schema.get_mut("properties") {
            if let Some(CValue::Obj(file)) = properties.get_mut("file") {
                let kinds = ["pdf", "png", "tif", "tiff"].map(|e| CValue::Str(e.to_owned()));
                file.insert("path_like".to_owned(), CValue::Bool(true));
                file.insert("x-extensions".to_owned(), CValue::Arr(kinds.into()));
            }
        }
    }
    def
}

fn definitions() -> Result<Vec<CommandDef>, DefError> {
    let mut defs = register::command_defs()?;
    defs.extend(char::command_defs()?);
    defs.extend(sheet::command_defs()?);
    defs.extend(fid_report::balloon::auto_propose::command_defs()?);
    defs.extend(fid_report::balloon::auto_export::command_defs()?);
    Ok(defs)
}

/// The commands of `RPT.BALLOON` on drawings and balloons.
pub(crate) fn register(set: &mut HandlerSet, parts: &ProjectParts) -> Result<(), BusError> {
    for def in definitions().map_err(failed)? {
        let id = format!("{}@{}", def.id, def.major);
        let roots = Arc::clone(&parts.free.roots);
        let adapter = Adapter { def: with_file(def.clone()), id, roots, namespace: parts.namespace };
        set.register(def, Box::new(adapter))?;
    }
    Ok(())
}
