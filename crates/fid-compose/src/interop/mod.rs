//! Adapters from approved bus capabilities to IO.REG. Readers prepare against
//! the active head; only the staged journal hook changes the tree. Writers
//! provide PreparedFile so a failed commit never publishes a destination.
mod forms;
pub(crate) mod history;
pub(crate) mod imports;
mod readings;
pub(crate) mod records;
pub(crate) mod unchecked;
use crate::ProjectParts;
use fid_bus::{
    error::{BusError, Detail, InternalReason, PreconditionReason, ValidationReason},
    handler::{
        EntityId, Event, EventType, ExecCaps, Handler, HandlerCtx, HandlerError, HandlerOutcome, HandlerSet,
        PreparedFile, StateView, ValidParams,
    },
    policy::fs::{self, RootKind, Roots},
    principal::PrincipalKind,
};
use fid_canon::{
    to_canonical_bytes,
    CValue::{self, Arr, Bool, Obj, Str},
};
use fid_io_reg::{
    env::{
        export::{ExportEnv, ExportParams, ExportRun, PreparedExport, SourceRef},
        import::{ImportEnv, ImportParams, ImportRun, MemoryBlobs},
    },
    Principal, RootAccess, RootId, RootSet,
};
use fid_io_res::{
    aqdef,
    csv::{map::Field, out::ResultRow},
    exchange::{self, command},
    piweb,
};
use fid_project::{Tree, Uuid};
use fid_project_cmd::tree::TreeState;
use fid_qif::json::cmd;
use fid_registry::CommandDef;
pub(crate) use imports::{import_record, into_values, register_types, values, IMPORTS};
/// The kind of a value that a file import brings.
pub(crate) const IMPORTED_VALUE: &str = "ImportedValue";
/// The kind of the record of a file import, found by the digest of its provenance.
pub(crate) const IMPORT_RECORD: &str = "ImportRecord";
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};

pub type TreeSnapshot = Arc<dyn Fn(&dyn StateView) -> Result<Arc<TreeState>, BusError> + Send + Sync>;
pub(crate) type Fields = BTreeMap<String, CValue>;
pub(crate) type Reply = Result<HandlerOutcome, BusError>;

pub(crate) fn bad(text: impl std::fmt::Display) -> BusError {
    BusError::Validation(ValidationReason::Schema, Detail::new(&text.to_string()))
}
fn failure(text: impl std::fmt::Display) -> BusError {
    BusError::Internal(InternalReason::InvariantViolated, Detail::new(&text.to_string()))
}
fn missing(text: &str) -> BusError {
    BusError::Precondition(PreconditionReason::False, Detail::new(text))
}
fn obj<const N: usize>(pairs: [(&str, CValue); N]) -> CValue {
    Obj(pairs.into_iter().map(|(k, v)| (k.into(), v)).collect())
}
pub(crate) fn fields(v: &CValue) -> Result<&Fields, BusError> {
    if let Obj(o) = v {
        Ok(o)
    } else {
        Err(bad("object required"))
    }
}
pub(crate) fn get<'a>(o: &'a Fields, k: &str) -> Result<&'a CValue, BusError> {
    o.get(k).ok_or_else(|| bad(format!("missing {k}")))
}
pub(crate) fn text<'a>(o: &'a Fields, k: &str) -> Result<&'a str, BusError> {
    if let Str(s) = get(o, k)? {
        Ok(s)
    } else {
        Err(bad(format!("expected text in {k}")))
    }
}
fn wire(v: &CValue) -> Result<CValue, BusError> {
    let bytes = to_canonical_bytes(v).map_err(failure)?;
    fid_canon::parse_with_limits(&bytes, 16 << 20, 96).map_err(bad)
}
pub(crate) fn who(ctx: &HandlerCtx) -> Principal {
    match ctx.principal().kind() {
        PrincipalKind::Human => Principal::Human,
        PrincipalKind::Agent => Principal::Agent,
        _ => Principal::Script,
    }
}
pub(crate) fn root_set(roots: &Roots) -> Result<RootSet, BusError> {
    let mut io = RootSet::new();
    for r in roots.iter() {
        let access = match r.kind() {
            RootKind::Import => RootAccess::Import,
            RootKind::Export => RootAccess::Export,
        };
        io.insert(RootId::new(r.id().as_str()).ok_or_else(|| bad("invalid root ID"))?, access, r.path());
    }
    if let Some(guard) = roots.guard().cloned() {
        let told = guard.clone();
        io.guard_reads(move |handle, file| guard.pass(&handle.replacen("root://", "root:", 1), file));
        io.tell_lost_reads(move |handle, why| told.lost(&handle.replacen("root://", "root:", 1), why));
    }
    Ok(io)
}
/// Direct IO.REG uses root://id/..., while policy::fs uses root:id/....
pub(crate) fn file(roots: &Roots, ctx: &HandlerCtx, def: &CommandDef, k: &str, path: &str) -> Result<String, BusError> {
    let path = path.replacen("root://", "root:", 1);
    fs::resolve(ctx.principal(), def, k, &path, roots)?;
    Ok(if path.starts_with("root:") { path.replacen("root:", "root://", 1) } else { path })
}
pub(crate) fn payload<'a>(view: &'a dyn StateView, key: &fid_types::Digest) -> Result<&'a CValue, BusError> {
    view.entity(&EntityId::new(key.as_str())?)
        .filter(|v| v.kind == IMPORTED_VALUE)
        .map(|v| v.body)
        .ok_or_else(|| missing("import payload unavailable"))
}

pub(crate) struct Host {
    pub(crate) geometry: Arc<dyn fid_geo_cmd::geometry::bus::GeometryHost>,
    pub(crate) roots: Arc<Roots>,
    ids: fid_project_cmd::SharedSource,
    tree: Option<TreeSnapshot>,
    pub(crate) namespace: Uuid,
    pub(crate) def: CommandDef,
    pub(crate) id: String,
    /// The folder of the open project.
    project: Option<Arc<std::path::PathBuf>>,
}
pub(crate) type Run = fn(&Host, &dyn StateView, &Tree, &HandlerCtx, &Fields, bool) -> Reply;
struct Adapter(Host, Run);
impl Handler for Adapter {
    fn run(&self, _: &dyn StateView, _: &ValidParams, _: &HandlerCtx) -> Result<Vec<Event>, HandlerError> {
        Err(HandlerError::Refused(failure("file operations require the extended bus")))
    }
    fn run_extended(
        &self,
        view: &dyn StateView,
        params: &ValidParams,
        ctx: &HandlerCtx,
        caps: &ExecCaps<'_, '_>,
    ) -> Result<HandlerOutcome, HandlerError> {
        let host = &self.0;
        let tree = host.tree.as_ref().ok_or_else(|| missing("no project tree"))?(view)?;
        let values = fields(params.value())?;
        (self.1)(host, view, tree.tree(), ctx, values, caps.dry_run()).map_err(HandlerError::Refused)
    }
    /// An import that only shows how it reads a table.
    fn unchanged(&self, result: &CValue) -> bool {
        matches!(result, Obj(o) if o.get("dry_run") == Some(&Bool(true)))
    }
    /// The imports of results: their reports have no ID but those that follow from the file.
    fn answers_dry_run(&self) -> bool {
        let id = self.0.id.as_str();
        id == fid_catalog::import::batch::COMMAND || crate::statistics::IMPORTS.contains(&id)
    }
}
pub(crate) fn register(
    set: &mut HandlerSet,
    parts: &ProjectParts,
    defs: Vec<CommandDef>,
    run: Run,
) -> Result<(), BusError> {
    for def in defs {
        let id = format!("{}@{}", def.id, def.major);
        let host = Host {
            geometry: Arc::clone(&parts.geometry),
            roots: Arc::clone(&parts.free.roots),
            ids: Arc::clone(&parts.ids),
            tree: parts.tree.clone(),
            namespace: parts.namespace,
            def: def.clone(),
            id,
            project: parts.free.project_root.clone(),
        };
        set.register(def, Box::new(Adapter(host, run)))?;
    }
    Ok(())
}
pub(crate) fn forms(set: &mut HandlerSet, parts: &ProjectParts) -> Result<(), BusError> {
    register(set, parts, fid_mig::templ::command_defs().map_err(failure)?, forms::run)
}
pub(crate) fn results(set: &mut HandlerSet, parts: &ProjectParts) -> Result<(), BusError> {
    register(set, parts, exchange::command_defs().map_err(failure)?, run)
}
pub(crate) fn qif(set: &mut HandlerSet, parts: &ProjectParts) -> Result<(), BusError> {
    register(set, parts, cmd::command_defs().map_err(failure)?, run)
}

struct Deferred(PreparedExport);
impl PreparedFile for Deferred {
    fn place(self: Box<Self>) -> Result<(), BusError> {
        self.0.place().map(|_| ()).map_err(|e| BusError::Internal(InternalReason::Storage, Detail::new(&e.to_string())))
    }
    fn discard(self: Box<Self>) {
        self.0.discard();
    }
}
pub(crate) fn staged_export(plan: PreparedExport) -> Reply {
    let event = Event::new(EventType::new(plan.event().command.as_str())?, plan.event().to_value());
    let mut outcome = HandlerOutcome::with_result(vec![event], Some(wire(&plan.report().to_cvalue())?));
    if plan.journal().is_some() {
        outcome.prepared.push(Box::new(Deferred(plan)));
    }
    Ok(outcome)
}

fn run(host: &Host, view: &dyn StateView, tree: &Tree, ctx: &HandlerCtx, args: &Fields, dry: bool) -> Reply {
    let mut reg = fid_io_reg::Registry::new();
    cmd::register(&mut reg).map_err(|e| bad(e.code()))?;
    exchange::register(&mut reg, aqdef::kset::TABLE).map_err(|e| bad(e.code))?;
    let roots = root_set(&host.roots)?;
    let mut values = args.clone();
    let import = IMPORTS.contains(&host.id.as_str());
    // The bus commits nothing in a dry run, and shows the events of an import (REQ-CORE.BUS.PIPE.STAGE-008).
    // An export has none before its file is written.
    if dry && !import {
        values.insert("dry_run".into(), Bool(true));
    }
    if import {
        for k in ["source", "map"] {
            if values.contains_key(k) {
                let translated = file(&host.roots, ctx, &host.def, k, text(&values, k)?)?;
                values.insert(k.into(), Str(translated));
            }
        }
        let env = ImportEnv::new(&reg, &roots, who(ctx), ctx.entry_principal()?, tree, host.namespace);
        let mut blobs = MemoryBlobs::default();
        let earlier;
        let earlier_limits;
        let plan = if host.id == cmd::IMPORT {
            let params = ImportParams::from_value(&Obj(values), false).map_err(bad)?;
            cmd::import_command().map_err(|e| bad(e.code))?.prepare(&env, &params, Some(&mut blobs))
        } else {
            let time = crate::host_time();
            let found = records::characteristics(tree, view, args)?;
            earlier_limits = readings::earlier_limits(view)?;
            let input = exchange::Input {
                project: host.namespace,
                imported_at: &time.utc,
                software: None,
                version: None,
                by_id: found.ids,
                by_name: found.names,
                create_missing: false,
                file: None,
                unit: None,
                limit_unit: None,
                earlier_limits: &earlier_limits,
            };
            earlier = readings::earlier(view)?;
            command::prepare(&host.id, &env, &Obj(values), input, &earlier, Some(&mut blobs))
        }
        .map_err(|e| match e.to_string() {
            again if again.starts_with("id_collision") => bad(format!(
                "{again}: this file is in this stage already; undo that import first if you want to repeat it"
            )),
            other => {
                let all = [other.clone()];
                let command = ("import results-csv", "source");
                bad(readings::with_command(host, args, command, other, all.iter().map(String::as_str)))
            }
        })?;
        if let Some(shown) = readings::shown(host, &plan, args)? {
            return Ok(shown);
        }
        return imports::staged_import(&plan, blobs).map(|o| if dry { imports::dry(o) } else { o });
    }
    let env = ExportEnv::new(&reg, &roots, who(ctx));
    let plan = if host.id == cmd::EXPORT {
        let mut params = ExportParams::from_value(&Obj(values), false).map_err(bad)?;
        params.target = file(&host.roots, ctx, &host.def, "target", &params.target)?;
        let SourceRef::One(id) = &params.source else { return Err(bad("one QIF document required")) };
        let id = Uuid::parse(id).map_err(|_| bad("bad document ID"))?;
        let element = tree
            .element(&id)
            .filter(|e| e.type_id() == "qif.document")
            .ok_or_else(|| missing("QIF document not found"))?;
        let digest = element
            .slots()
            .get(&tree.active_stage())
            .and_then(|s| s.digest)
            .ok_or_else(|| missing("no QIF document in selected stage"))?;
        let model = fid_qif::json::proj::from_json(payload(view, &digest)?).map_err(|e| bad(e.code))?;
        cmd::export_command().map_err(|e| bad(e.code))?.prepare(&env, &params, &model).map_err(bad)?
    } else {
        let input = records::rows(tree, view)?;
        let range = text(args, "stages")?;
        let (stages, run) = records::stages(host.namespace, tree, &input, range)?;
        let (writer, params, rows) = command::export_plan(&host.id, &Obj(values), &run, &stages)
            .map_err(|e| bad(format!("{} {} {}", e.code, e.at, e.column)))?;
        // PiWeb names a directory. Authorize the exact, derived DFQ against
        // the shared DFQ target extension policy and the root's own whitelist.
        let def = if host.id == piweb::COMMAND {
            exchange::command_defs()
                .map_err(failure)?
                .into_iter()
                .find(|d| d.id == "export.results_aqdef")
                .ok_or_else(|| failure("DFQ not registered"))?
        } else {
            host.def.clone()
        };
        file(&host.roots, ctx, &def, "target", &params.target)?;
        writer.prepare(&env, &params, &rows).map_err(bad)?
    };
    staged_export(plan)
}
