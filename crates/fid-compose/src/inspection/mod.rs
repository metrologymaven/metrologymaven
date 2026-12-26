//! Composition of the inspection command families. Only the host can
//! supply a project snapshot. Callers cannot supply paths or identity
//! information in lieu of a verified document.
mod kernel;
pub(crate) mod registered;
mod reports;
mod results;
pub(crate) const SETTINGS_COMMANDS: [&str; 5] = [
    fid_catalog::register::REGISTER,
    fid_catalog::register::UNREGISTER,
    fid_catalog::index::COMMAND,
    fid_catalog::query::COMMAND,
    fid_catalog::saved::COMMAND,
];

use crate::sources::ProjectParts;
use fid_align::{
    rps_run::{self, Actor, ITERATIVE, VECTOR},
    workspace,
};
use fid_bus::{
    error::{BusError, Detail, ValidationReason},
    handler::{
        Event, EventType, ExecCaps, Handler, HandlerCtx, HandlerError, HandlerOutcome, HandlerSet, StateView,
        ValidParams,
    },
};
use fid_canon::{parse, to_canonical_bytes, CValue as V};
use fid_project::{uuid_v7, Observation, ObservationSource, Recording, ReplaySource, SystemSource, Uuid};
use fid_registry::{CommandDef, DefError};
use fid_report::{
    blocks::{chart, view},
    doc,
    layout::{edit, frame, page},
    style,
    tmpl::ver,
};
use fid_report_forms::{layout::FormNumericFormatter, ppap, rows};
pub use kernel::GeometryInputs;
pub use reports::{CaptureIndex, CaptureLoader};
pub use results::CatalogHost;
use std::{collections::BTreeMap, fmt, sync::Arc};

#[derive(Default)]
pub struct Inputs {
    /// Project and caller scoped report resolutions for sheet exports.
    pub sheets: Option<crate::sheet::Source>,
    pub alignments: workspace::Workspace,
    pub measurements: rps_run::Sources,
    pub forms: ppap::Snapshot,
    /// Approved FAI projections keyed by project namespace. Each source must
    /// resolve records, balloons, and run membership at the pinned head.
    pub fai: BTreeMap<Uuid, Arc<dyn rows::FaiSource + Send + Sync>>,
    pub formatter: Option<Arc<dyn FormNumericFormatter + Send + Sync>>,
    /// Series definitions at the host's inspection head, by project namespace.
    pub chart_series: BTreeMap<Uuid, BTreeMap<chart::SeriesRef, chart::ChartType>>,
    /// The trusted VIZ reader resolves captures at each call's project head.
    pub captures: Option<Arc<CaptureLoader>>,
    /// Resolved user setting, including any resolver error. None uses the declared default.
    pub grid_pitch: Option<frame::PitchSetting>,
    pub geometry: GeometryInputs,
    pub catalog: Option<CatalogHost>,
    /// Trusted project and saved-query sources. The loader sees the pinned
    /// project, branch head and authenticated user for each read.
    pub stats: Option<Arc<crate::StatsSource>>,
}
impl fmt::Debug for Inputs {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Inputs").finish_non_exhaustive()
    }
}

fn bad(s: &str) -> BusError {
    BusError::Validation(ValidationReason::Schema, Detail::new(s))
}
fn invalid<T: fmt::Debug>(e: T) -> BusError {
    bad(&format!("{e:?}"))
}
fn text<'a>(v: &'a V, k: &str) -> Option<&'a str> {
    match field(v, k).ok()? {
        V::Str(s) => Some(s),
        _ => None,
    }
}
fn field<'a>(v: &'a V, k: &str) -> Result<&'a V, BusError> {
    if let V::Obj(m) = v {
        if let Some(v) = m.get(k) {
            return Ok(v);
        }
    }
    Err(bad("missing inspection field"))
}
fn obj<const N: usize>(pairs: [(&str, V); N]) -> V {
    V::Obj(pairs.into_iter().map(|(k, v)| (k.into(), v)).collect())
}
// The bus accepts JSON values. Exact integer and IEEE bit fields cross
// that boundary in their canonical string forms, as they do on reopen.
fn wire(value: &V) -> Result<V, BusError> {
    let raw = to_canonical_bytes(value).map_err(invalid)?;
    fid_canon::parse_with_limits(&raw, raw.len(), 128).map_err(invalid)
}
fn event(name: &str, domain: &str, data: V) -> Result<Event, BusError> {
    Ok(Event::new(EventType::new(name)?, obj([("inspection", V::Str(domain.into())), ("data", wire(&data)?)])))
}
fn history<'a>(v: &'a dyn StateView, domain: &'static str) -> impl Iterator<Item = Result<&'a V, BusError>> {
    v.project_events()
        .iter()
        .filter(move |(_, e)| text(e.body(), "inspection") == Some(domain))
        .map(|(_, e)| field(e.body(), "data"))
}
fn record(command: &str, params: &V, output: &V, obs: &[Observation]) -> V {
    obj([
        ("command", V::Str(command.into())),
        ("params", params.clone()),
        ("result", output.clone()),
        ("ids", V::Arr(obs.iter().map(Observation::to_cvalue).collect())),
    ])
}
fn replay(raw: &V) -> Result<ReplaySource, BusError> {
    let V::Arr(ids) = field(raw, "ids")? else { return Err(bad("bad observations")) };
    Ok(ReplaySource::new(ids.iter().map(Observation::from_cvalue).collect::<Result<Vec<_>, _>>().map_err(invalid)?))
}
fn verify(raw: &V, result: &V, ids: &ReplaySource) -> Result<(), BusError> {
    if ids.remaining() != 0
        || to_canonical_bytes(field(raw, "result")?).map_err(invalid)? != to_canonical_bytes(result).map_err(invalid)?
    {
        return Err(bad("inspection replay mismatch"));
    }
    Ok(())
}
type Reply = Result<(Vec<Event>, V), BusError>;
type Execute = fn(&Adapter, &dyn StateView, &V, &HandlerCtx, bool) -> Reply;
struct Adapter {
    command: String,
    inputs: Arc<Inputs>,
    namespace: Uuid,
    entries: Arc<dyn fid_inbox::EntrySource>,
    roots: Arc<fid_bus::policy::fs::Roots>,
    project_root: Option<Arc<std::path::PathBuf>>,
    catalog_path: Option<std::path::PathBuf>,
    execute: Execute,
}
impl Handler for Adapter {
    fn unchanged(&self, result: &V) -> bool {
        self.command == fid_catalog::register::REGISTER && text(result, "status") == Some("already_registered")
    }
    fn run(&self, v: &dyn StateView, p: &ValidParams, c: &HandlerCtx) -> Result<Vec<Event>, HandlerError> {
        self.run_with_result(v, p, c).map(|(e, _)| e)
    }
    fn run_with_result(
        &self,
        v: &dyn StateView,
        p: &ValidParams,
        c: &HandlerCtx,
    ) -> Result<(Vec<Event>, Option<V>), HandlerError> {
        if c.cancel().is_cancelled() {
            return Err(HandlerError::Cancelled);
        }
        let (events, output) = (self.execute)(self, v, p.value(), c, false)?;
        Ok((events, Some(wire(&output)?)))
    }
    fn run_extended(
        &self,
        v: &dyn StateView,
        p: &ValidParams,
        c: &HandlerCtx,
        caps: &ExecCaps<'_, '_>,
    ) -> Result<HandlerOutcome, HandlerError> {
        if c.cancel().is_cancelled() {
            return Err(HandlerError::Cancelled);
        }
        let (events, output) = (self.execute)(self, v, p.value(), c, caps.dry_run())?;
        Ok(HandlerOutcome::with_result(events, Some(wire(&output)?)))
    }
}
fn register(
    set: &mut HandlerSet,
    p: &ProjectParts,
    defs: Result<Vec<CommandDef>, DefError>,
    execute: Execute,
) -> Result<(), BusError> {
    for d in defs.map_err(invalid)? {
        let command = format!("{}@{}", d.id, d.major);
        set.register(
            d,
            Box::new(Adapter {
                command,
                inputs: p.free.inspection.clone(),
                namespace: p.namespace,
                entries: p.entries.clone(),
                roots: p.free.roots.clone(),
                project_root: p.free.project_root.clone(),
                catalog_path: p.free.catalog_path.clone(),
                execute,
            }),
        )?;
    }
    Ok(())
}
pub(crate) fn align(s: &mut HandlerSet, p: &ProjectParts) -> Result<(), BusError> {
    register(s, p, workspace::command_defs(), alignment)
}
pub(crate) fn catalog(s: &mut HandlerSet, p: &ProjectParts) -> Result<(), BusError> {
    register(s, p, fid_catalog::commands::definitions(), results::dispatch)
}
pub(crate) fn compound(s: &mut HandlerSet, p: &ProjectParts) -> Result<(), BusError> {
    register(s, p, fid_construct_cmd::compound::command_defs(), kernel::dispatch)
}
pub(crate) fn report(s: &mut HandlerSet, p: &ProjectParts) -> Result<(), BusError> {
    register(s, p, doc::command_defs(), reports::dispatch)?;
    register(s, p, chart::command_defs(), reports::dispatch)?;
    register(s, p, view::command_defs(), reports::dispatch)?;
    register(s, p, page::command_defs(), reports::layout)?;
    register(s, p, frame::command_defs(), reports::layout)?;
    register(s, p, edit::command_defs(), reports::layout)?;
    register(s, p, ver::command_defs(), reports::dispatch)?;
    register(s, p, style::commands::command_defs(), reports::dispatch)
}
pub(crate) fn forms(s: &mut HandlerSet, p: &ProjectParts) -> Result<(), BusError> {
    register(s, p, ppap::command_defs(), reports::form)?;
    register(s, p, rows::command_defs(), reports::fai)
}
fn alignment(a: &Adapter, v: &dyn StateView, args: &V, c: &HandlerCtx, _: bool) -> Reply {
    let mut ws = a.inputs.alignments.clone();
    let sources = &a.inputs.measurements;
    for entry in history(v, "alignment") {
        let data = entry?;
        let bytes = to_canonical_bytes(data).map_err(invalid)?;
        if matches!(text(data, "command"), Some(ITERATIVE | VECTOR)) {
            ws.replay_rps(&bytes, sources)
        } else {
            ws.replay(&bytes)
        }
        .map_err(|e| bad(&e.code))?;
    }
    let command = a.command.as_str();
    let id = if matches!(command, ITERATIVE | VECTOR | "align.create_frame@1" | "align.create_group@1") {
        let (ms, bits) = SystemSource.draw_v7().map_err(invalid)?;
        Some(uuid_v7(ms, &bits).map_err(invalid)?)
    } else {
        None
    };
    let start = ws.journal().len();
    let result = if matches!(command, ITERATIVE | VECTOR) {
        let actor = Actor {
            principal: c.principal().id().as_str(),
            kind: fid_align::PrincipalKind::parse(c.principal().kind().as_str()).map_err(invalid)?,
        };
        ws.run_rps(command, id, args, sources, actor)
    } else {
        ws.execute(command, id, args)
    }
    .map_err(|e| bad(&e.code))?;
    let events = ws.journal()[start..]
        .iter()
        .map(|raw| event("ProjectOperation", "alignment", parse(raw).map_err(invalid)?))
        .collect::<Result<_, _>>()?;
    Ok((events, result))
}
