//! Acceptance and comparison-study adapters at the active project head.
//! The journal for timing records holds only a digest, count and flags.
//! The acceptance store references private content in the project's blob store.
use crate::observe;
use crate::sources::FreeParts;
use fid_accept::{
    commands::Approved,
    fixes, gate, package,
    report::AcceptanceStore,
    study::{
        records::{IMPORT, MAX_FILE, SHOW},
        ImportRoot, StudyError, StudyStore,
    },
};
use fid_bus::{
    error::{BusError, Detail, ValidationReason},
    handler::{
        Event, EventType, ExecCaps, Handler, HandlerCtx, HandlerError, HandlerOutcome, HandlerSet, StateView,
        ValidParams,
    },
    policy::fs::Roots,
};
use fid_canon::{parse_with_limits, to_canonical_bytes, CValue as V};
use fid_mig::study::proto;
use fid_store::cas::BlobStore;
use fid_types::{Digest, PrincipalKind};
use std::{
    collections::BTreeMap,
    fs,
    io::Read,
    path::{Path, PathBuf},
    sync::Arc,
};

fn bad(code: &str) -> BusError {
    BusError::Validation(ValidationReason::Schema, Detail::new(code))
}
fn study_error(e: StudyError) -> BusError {
    bad(&format!("{} {}", e.code, e.field))
}
fn text<'a>(v: &'a V, key: &str) -> Option<&'a str> {
    if let V::Obj(m) = v {
        if let Some(V::Str(s)) = m.get(key) {
            return Some(s);
        }
    }
    None
}
fn field<'a>(v: &'a V, key: &str) -> Result<&'a V, BusError> {
    if let V::Obj(m) = v {
        if let Some(x) = m.get(key) {
            return Ok(x);
        }
    }
    Err(bad("invalid_record"))
}
fn obj<const N: usize>(fields: [(&str, V); N]) -> V {
    V::Obj(fields.into_iter().map(|(k, v)| (k.into(), v)).collect::<BTreeMap<_, _>>())
}
fn parse(raw: &[u8]) -> Result<V, BusError> {
    parse_with_limits(raw, MAX_FILE, 32).map_err(|_| bad("invalid_record"))
}
fn bytes(v: &V) -> Result<Vec<u8>, BusError> {
    to_canonical_bytes(v).map_err(|_| bad("invalid_record"))
}
fn operation(command: &str, event: V, data: V) -> Result<Event, BusError> {
    let blobs = if command == IMPORT { vec![data.clone()] } else { vec![] };
    Ok(Event::new(
        EventType::new("ProjectOperation")?,
        obj([
            ("command", V::Str(command.into())),
            ("dispatch", event),
            ("content", data),
            ("blob_refs", V::Arr(blobs)),
        ]),
    ))
}
fn committed<'a>(state: &'a dyn StateView, command: &'static str) -> impl Iterator<Item = &'a V> {
    state.project_events().iter().filter_map(move |(_, e)| {
        (e.type_id().as_str() == "ProjectOperation" && text(e.body(), "command") == Some(command)).then_some(e.body())
    })
}

struct Adapter {
    command: String,
    project: Option<Arc<PathBuf>>,
    roots: Arc<Roots>,
}
pub fn accept(set: &mut HandlerSet, parts: &FreeParts, project: bool) -> Result<(), BusError> {
    for def in fid_accept::commands::command_defs().map_err(|_| bad("acceptance registry"))? {
        let command = format!("{}@{}", def.id, def.major);
        if project || command == fixes::COMMAND {
            set.register(
                def,
                Box::new(Adapter { command, project: parts.project_root.clone(), roots: parts.roots.clone() }),
            )?;
        }
    }
    Ok(())
}
pub fn declare(set: &mut HandlerSet, parts: &FreeParts) -> Result<(), BusError> {
    let def = proto::command_def().map_err(|_| bad("study registry"))?;
    set.register(
        def,
        Box::new(Adapter {
            command: proto::COMMAND.into(),
            project: parts.project_root.clone(),
            roots: parts.roots.clone(),
        }),
    )
}

fn config(root: &Path) -> Result<Vec<package::JobPackage>, BusError> {
    let file = root.join("suite.json");
    let invalid = || bad("GATE-PACKAGE");
    if !fs::symlink_metadata(&file).is_ok_and(|m| m.file_type().is_file()) {
        return Err(invalid());
    }
    let mut raw = Vec::new();
    fs::File::open(file)
        .map_err(|_| invalid())?
        .take(MAX_FILE as u64 + 1)
        .read_to_end(&mut raw)
        .map_err(|_| invalid())?;
    if raw.len() > MAX_FILE {
        return Err(invalid());
    }
    let datasets = package::Catalogue::parse_toml(include_str!("../../../datasets.toml")).map_err(|_| invalid())?;
    let report = package::validate_suite(root, &raw, &datasets);
    if !report.is_ok() {
        return Err(invalid());
    }
    report.packages.into_iter().map(|(_, v)| v.package.ok_or_else(invalid)).collect()
}

fn real_dir(path: &Path) -> Result<(), BusError> {
    if !fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_dir()) {
        return Err(bad("study.store_invalid"));
    }
    Ok(())
}
fn timing(state: &dyn StateView, root: &Path) -> Result<StudyStore, BusError> {
    let mut store = StudyStore::default();
    for entry in committed(state, IMPORT) {
        let Some(V::Str(hash)) = field(entry, "content").ok() else { return Err(bad("study.store_invalid")) };
        let digest = Digest::parse(hash).map_err(|_| bad("study.store_invalid"))?;
        let blobs = BlobStore::open_existing(&root.join(fid_store::layout::BLOBS_DIR))
            .map_err(|_| bad("study.store_invalid"))?;
        let raw = blobs.read_object(&digest, MAX_FILE as u64).map_err(|_| bad("study.store_invalid"))?;
        store.replay(&raw, &bytes(field(entry, "dispatch")?)?).map_err(study_error)?;
    }
    Ok(store)
}

impl Handler for Adapter {
    fn run(&self, v: &dyn StateView, p: &ValidParams, c: &HandlerCtx) -> Result<Vec<Event>, HandlerError> {
        self.run_with_result(v, p, c).map(|(e, _)| e)
    }
    fn run_with_result(
        &self,
        state: &dyn StateView,
        params: &ValidParams,
        ctx: &HandlerCtx,
    ) -> Result<(Vec<Event>, Option<V>), HandlerError> {
        self.dispatch(state, params, ctx, true)
    }
    fn run_extended(
        &self,
        state: &dyn StateView,
        params: &ValidParams,
        ctx: &HandlerCtx,
        caps: &ExecCaps<'_, '_>,
    ) -> Result<HandlerOutcome, HandlerError> {
        let (events, result) = self.dispatch(state, params, ctx, !caps.dry_run())?;
        Ok(HandlerOutcome::with_result(events, result))
    }
}
impl Adapter {
    fn dispatch(
        &self,
        state: &dyn StateView,
        params: &ValidParams,
        ctx: &HandlerCtx,
        publish: bool,
    ) -> Result<(Vec<Event>, Option<V>), HandlerError> {
        if ctx.cancel().is_cancelled() {
            return Err(HandlerError::Cancelled);
        }
        let args = params.value();
        self.roots.check_usable_for(args)?;
        let mut events = Vec::new();
        let root = || self.project.as_deref().ok_or_else(|| bad("no project"));
        let result = match self.command.as_str() {
            fixes::COMMAND => fixes::check_fixes().map_err(bad)?.result,
            proto::COMMAND => {
                let mut store = proto::StudyStore::default();
                for entry in committed(state, proto::COMMAND) {
                    store
                        .replay(&bytes(field(entry, "content")?)?, &bytes(field(entry, "dispatch")?)?)
                        .map_err(|e| bad(e.code()))?;
                }
                let failed = |e: proto::DeclarationError| bad(&format!("{} {e:?}", e.code()));
                let raw = match observe::replay_file()? {
                    Some(raw) => raw.to_vec(),
                    None => proto::StudyStore::read(ctx.principal(), &self.roots, args).map_err(failed)?,
                };
                let result = store.declare_bytes(&raw).map_err(failed)?;
                let blobs =
                    if publish { Some(observe::blobs(self.project.as_deref().map(|p| p.as_path()))?) } else { None };
                observe::record_file(&raw, blobs.as_ref())?;
                let id = text(&result, "study_id").ok_or_else(|| bad("missing study id"))?;
                let declaration = store.get(id).ok_or_else(|| bad("missing study"))?;
                let event = store.journal().last().ok_or_else(|| bad("missing study event"))?;
                events.push(operation(proto::COMMAND, parse(event)?, parse(declaration.canonical_bytes())?)?);
                result
            }
            IMPORT => {
                if ctx.principal().kind() != PrincipalKind::Human {
                    return Err(bad("human_only").into());
                }
                let base = root()?;
                let mut store = timing(state, base)?;
                let handle = text(args, "source").ok_or_else(|| bad("invalid_params"))?;
                let source = Approved { actor: ctx.principal(), roots: &self.roots };
                let raw = match observe::replay_file()? {
                    Some(raw) => raw.to_vec(),
                    None => source.read(handle, MAX_FILE).map_err(study_error)?,
                };
                let result = store.import_timing(PrincipalKind::Human, &Contents(&raw), handle).map_err(study_error)?;
                let event = store.journal().last().ok_or_else(|| bad("missing study event"))?;
                let blobs = if publish { Some(observe::blobs(Some(base))?) } else { None };
                let hash = observe::record_file(&raw, blobs.as_ref())?.to_string();
                events.push(operation(IMPORT, parse(event)?, V::Str(hash))?);
                result
            }
            SHOW => {
                timing(state, root()?)?.show_study(text(args, "job"), text(args, "release")).map_err(study_error)?
            }
            gate::COMMAND => {
                let base = root()?.join("acceptance");
                real_dir(&base)?;
                let packages = config(&base)?;
                let release = env!("CARGO_PKG_VERSION");
                let now = observe::utc_now()?;
                let today = now.get(..10).ok_or_else(|| bad("GATE-PARAM"))?;
                let history = gate::nights(&AcceptanceStore::new(base.join("store"))).map_err(bad)?;
                let aggregates = timing(state, root()?)?
                    .aggregates(None, Some(release))
                    .iter()
                    .map(|v| v.to_value())
                    .collect::<Result<Vec<_>, _>>()
                    .map_err(study_error)?;
                gate::evaluate(
                    &gate::Evidence { packages: &packages, history: &history, aggregates: &aggregates, today, release },
                    args,
                )
                .map_err(bad)?
            }
            _ => return Err(bad("unknown command").into()),
        };
        Ok((events, Some(result)))
    }
}
struct Contents<'a>(&'a [u8]);
impl ImportRoot for Contents<'_> {
    fn read(&self, _: &str, _: usize) -> Result<Vec<u8>, StudyError> {
        Ok(self.0.to_vec())
    }
}
