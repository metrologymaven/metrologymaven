//! STEP, 3MF and the offline fidelity read. Inputs are selected against the
//! bus snapshot. IO.REG prepares writes and the commit hook publishes them.
mod features;
use crate::interop::target;
use crate::{
    assets::reference,
    interop::{bad, file, formats, register, root_set, staged_export, who, Fields, Host, Reply},
    FreeParts, ProjectParts,
};
use fid_bus::{
    error::BusError,
    handler::{Event, Handler, HandlerCtx, HandlerError, HandlerSet, StateView, ValidParams},
    policy::fs::Roots,
};
use fid_canon::CValue::{self, Bool, Obj, Str};
use fid_io_cad_export::stepw;
use fid_io_mesh::{score_command, tmf};
use fid_io_reg::{
    env::export::{ExportEnv, ExportRun},
    Budget, Registry,
};
use fid_io_score::formats::Formats;
use fid_project::{Tree, Uuid};
use fid_registry::CommandDef;
use std::sync::Arc;

pub(crate) fn cad(set: &mut HandlerSet, parts: &ProjectParts) -> Result<(), BusError> {
    register(set, parts, stepw::command_defs().map_err(bad)?, run)
}
pub(crate) fn mesh(set: &mut HandlerSet, parts: &ProjectParts) -> Result<(), BusError> {
    register(set, parts, tmf::command_defs().map_err(bad)?, run)?;
    crate::interop::formats::meshes(set, parts)?;
    score(set, &parts.free)
}
pub(crate) fn score(set: &mut HandlerSet, parts: &FreeParts) -> Result<(), BusError> {
    for def in score_command::command_defs().map_err(bad)? {
        set.register(def.clone(), Box::new(Read { roots: Arc::clone(&parts.roots), def }))?;
    }
    Ok(())
}
/// Also available without a working project. The file policy sees every
/// nested file handle, never just the manifest.
struct Read {
    roots: Arc<Roots>,
    def: CommandDef,
}
impl Handler for Read {
    fn run(&self, view: &dyn StateView, p: &ValidParams, ctx: &HandlerCtx) -> Result<Vec<Event>, HandlerError> {
        self.run_with_result(view, p, ctx).map(|r| r.0)
    }
    fn run_with_result(
        &self,
        _: &dyn StateView,
        p: &ValidParams,
        ctx: &HandlerCtx,
    ) -> Result<(Vec<Event>, Option<CValue>), HandlerError> {
        self.roots.check_usable_for(p.value())?;
        let roots = root_set(&self.roots)?;
        let result = fid_io_score::score::run_checked(&Formats, &roots, who(ctx), p.value(), |k, path| {
            file(&self.roots, ctx, &self.def, k, path).map(|_| ()).map_err(|_| "access_denied")
        })
        .map_err(bad)?;
        Ok((Vec::new(), Some(result)))
    }
}

pub(crate) fn diagnostic(e: tmf::Error) -> BusError {
    if let Some(text) = e.text {
        let text = format!("{}: {text}", e.code);
        let conflict = (e.code == "id_collision").then(|| BusError::from_wire("conflict", e.code, &text)).flatten();
        return conflict.unwrap_or_else(|| bad(&text));
    }
    match e.limit {
        Some(kind) => bad(match kind {
            "alloc" => {
                format!("{} {kind}: the parts that it places are larger than a file of this size may hold", e.code)
            }
            "compression_ratio" => format!("{} {kind}: it unpacks to more than 200 times its size", e.code),
            _ => format!("{} {kind}", e.code),
        }),
        None => bad(e.code),
    }
}
fn run(host: &Host, view: &dyn StateView, tree: &Tree, ctx: &HandlerCtx, args: &Fields, dry: bool) -> Reply {
    let roots = root_set(&host.roots)?;
    let mut reg = Registry::new();
    let mut params = args.clone();
    if dry {
        params.insert("dry_run".into(), Bool(true));
    }
    let key = if host.id == tmf::IMPORT { "source" } else { "target" };
    let overwrite = params.get("overwrite") == Some(&Bool(true));
    let dry = params.get("dry_run") == Some(&Bool(true));
    let Some(Str(path)) = params.get_mut(key) else { return Err(bad("missing file handle")) };
    *path = if key == "target" {
        target(&host.roots, ctx, &host.def, (key, path), overwrite, dry)?
    } else {
        file(&host.roots, ctx, &host.def, key, path)?
    };
    let value = Obj(params);
    if host.id == stepw::COMMAND {
        stepw::register(&mut reg).map_err(|e| bad(e.code))?;
        let env = ExportEnv::new(&reg, &roots, who(ctx));
        let (p, doc) = features::plan(host, view, tree, &value)?;
        return staged_export(stepw::command().map_err(|e| bad(e.code))?.prepare(&env, &p, &doc).map_err(bad)?);
    }
    tmf::register(&mut reg).map_err(bad)?;
    if host.id == tmf::IMPORT {
        return formats::import_3mf(host, view, tree, ctx, &value);
    }
    let p = tmf::export_params(&value).map_err(diagnostic)?;
    let mut env = ExportEnv::new(&reg, &roots, who(ctx));
    env.notes = formats::notes(view, &p.source)?;
    let mut budget = Budget::new(who(ctx), &Default::default()).map_err(bad)?;
    let mut items = vec![];
    for id in tmf::export_ids(&p) {
        let id = Uuid::parse(id).map_err(|_| bad("invalid mesh ID"))?;
        // What a scan command made has no payload of its own.
        let found = reference(view, &id, Some(&tree.active_stage()))?;
        let bytes = found.map(|found| formats::assets(host)?.payload(view, &found)).transpose()?;
        let Some(bytes) = bytes.filter(|b| b.starts_with(b"FID3MF01")) else {
            items.push(tmf::item_of(formats::geometry(host, view, tree, ctx, &id.to_string())?).map_err(diagnostic)?);
            continue;
        };
        budget.charge_bytes(bytes.len() as u64).map_err(bad)?;
        items.push(tmf::decode_item(&bytes, &mut budget).map_err(diagnostic)?);
    }
    staged_export(tmf::export_command().map_err(diagnostic)?.prepare(&env, &p, &items).map_err(bad)?)
}
