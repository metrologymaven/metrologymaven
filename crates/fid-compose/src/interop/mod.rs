//! Adapters from approved bus capabilities to IO.REG. Readers prepare against
//! the active head; only the staged journal hook changes the tree. Writers
//! provide PreparedFile so a failed commit never publishes a destination.
mod forms;
pub(crate) mod imports;
pub(crate) mod records;
use crate::observe::{self, Files};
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
pub(crate) use imports::{import_record, register_types, source_file_key, source_files, values, IMPORTS};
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
/// An export that failed. A disk that is full or closed, and a name that is taken, are no fault of what was asked: a
/// program that writes the file can do so once they are as they should be ([`fid_run::RunRecord::could_not_write`]).
pub(crate) fn not_exported(e: fid_io_reg::env::export::ExportError) -> BusError {
    let text = Detail::new(&e.to_string());
    match e.bus_code() {
        ("internal", "storage") => BusError::Internal(InternalReason::Storage, text),
        ("policy", "would_overwrite") => BusError::Policy(fid_bus::error::PolicyReason::WouldOverwrite, text),
        _ => bad(e),
    }
}
/// An import that failed. That the project has no room for what it brings is no fault of the file.
fn not_imported(e: fid_io_reg::env::import::ImportError) -> BusError {
    match e.bus_code() {
        ("internal", "storage") => BusError::Internal(InternalReason::Storage, Detail::new(&e.to_string())),
        _ => bad(e),
    }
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
    if let Some(folders) = observe::replay_roots() {
        for (id, folder) in folders {
            io.insert(RootId::new(&id).ok_or_else(|| bad("invalid root ID"))?, RootAccess::Export, folder);
        }
        io.seal();
        return Ok(io);
    }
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
    // The recorded call has passed the policy, and a replay reaches no root of this computer.
    if observe::replay_roots().is_none() {
        fs::resolve(ctx.principal(), def, k, &path, roots)?;
    } else if let Some(name) = path.strip_prefix(fid_types::FILE_LABEL) {
        // What the entry has kept of the path of a person. The record has the file under this name.
        return Ok(name.to_string());
    }
    Ok(if path.starts_with("root:") { path.replacen("root:", "root://", 1) } else { path })
}
/// The kind of the state entity that holds an imported value. `project.show_value@1` shows it.
pub(crate) const VALUE_KIND: &str = "value.imported";
/// An imported value that is no document but bytes, such as a mesh. Nothing shows it.
pub(crate) const BYTES_KIND: &str = "imported.bytes";

pub(crate) fn payload<'a>(view: &'a dyn StateView, key: &fid_types::Digest) -> Result<&'a CValue, BusError> {
    view.entity(&EntityId::new(key.as_str())?)
        .filter(|v| [VALUE_KIND, BYTES_KIND].contains(&v.kind))
        .map(|v| v.body)
        .ok_or_else(|| missing("import payload unavailable"))
}

pub(crate) struct Host {
    pub(crate) geometry: Arc<dyn fid_geo_cmd::geometry::bus::GeometryHost>,
    pub(crate) roots: Arc<Roots>,
    ids: fid_project_cmd::SharedSource,
    tree: Option<TreeSnapshot>,
    pub(crate) namespace: Uuid,
    project_root: Option<Arc<std::path::PathBuf>>,
    pub(crate) def: CommandDef,
    pub(crate) id: String,
    version: Arc<str>,
}
impl Host {
    /// The version of the program, for a file that names it.
    pub(crate) fn version(&self) -> String {
        observe::program_version(&self.version)
    }

    /// Records the files with these handles before the command reads them. A dry run keeps no copy.
    pub(crate) fn files(
        &self,
        roots: &RootSet,
        principal: Principal,
        handles: &[&str],
        dry: bool,
    ) -> Result<Files, BusError> {
        let store = if dry { None } else { Some(observe::blobs(self.project_root.as_deref().map(|p| p.as_path()))?) };
        Files::observe(roots, principal, handles, store)
    }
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
            project_root: parts.free.project_root.clone(),
            def: def.clone(),
            id,
            version: Arc::clone(&parts.free.version),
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
    if dry {
        values.insert("dry_run".into(), Bool(true));
    }
    if IMPORTS.contains(&host.id.as_str()) {
        for k in ["source", "map"] {
            if values.contains_key(k) {
                let translated = file(&host.roots, ctx, &host.def, k, text(&values, k)?)?;
                values.insert(k.into(), Str(translated));
            }
        }
        let handles: Vec<&str> = ["source", "map"].into_iter().filter_map(|k| text(&values, k).ok()).collect();
        let files = host.files(&roots, who(ctx), &handles, dry)?;
        let env = ImportEnv::new(&reg, &roots, who(ctx), ctx.entry_principal()?, tree, host.namespace);
        let mut blobs = MemoryBlobs::default();
        let plan = if host.id == cmd::IMPORT {
            let params = ImportParams::from_value(&Obj(values), false).map_err(bad)?;
            cmd::import_command().map_err(|e| bad(e.code))?.prepare(&env, &params, Some(&mut blobs))
        } else {
            let now = observe::utc_now()?;
            let known = records::characteristics(tree, view, args)?;
            let input = exchange::Input {
                project: host.namespace,
                imported_at: &now,
                software: None,
                version: None,
                by_id: known.by_id,
                by_name: known.by_name,
                ambiguous: known.ambiguous,
                plan: known.plan,
                create_missing: false,
            };
            command::prepare(&host.id, &env, &Obj(values), input, Some(&mut blobs))
        }
        .map_err(not_imported)?;
        files.keep(&roots)?;
        return imports::staged_import(&plan, blobs);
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
        cmd::export_command().map_err(|e| bad(e.code))?.prepare(&env, &params, &model).map_err(not_exported)?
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
        writer.prepare(&env, &params, &rows).map_err(not_exported)?
    };
    staged_export(plan)
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use fid_io_reg::{env::export::ExportError, IoError};
    use std::io::ErrorKind;

    /// A batch that is resumed measures a part again whose file could not be written, by these two codes.
    #[test]
    fn a_full_disk_and_a_name_that_is_taken_have_their_own_codes() {
        let at = Default::default();
        let full = not_exported(ExportError::Io(IoError::Io { kind: ErrorKind::StorageFull, at }));
        assert_eq!(full.to_string(), "internal/storage");
        assert_eq!(not_exported(ExportError::Io(IoError::TargetExists)).to_string(), "policy/would_overwrite");
        assert_eq!(not_exported(ExportError::BadOptions("x")).to_string(), "validation/schema");
        // An import keeps what it reads, for which there has to be room.
        use fid_io_reg::env::import::ImportError;
        let at = Default::default();
        let full = not_imported(ImportError::Io(IoError::Io { kind: ErrorKind::StorageFull, at }));
        assert_eq!(full.to_string(), "internal/storage");
        assert_eq!(not_imported(ImportError::BadOptions("x")).to_string(), "validation/schema");
    }
}
