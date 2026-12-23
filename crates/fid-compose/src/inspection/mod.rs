//! Composition of the inspection command families. Only the host can
//! supply a project snapshot. Callers cannot supply paths or identity
//! information in lieu of a verified document.
pub(crate) mod align;
mod elements;
mod kernel;
pub(crate) mod registered;
mod reports;
pub(crate) mod results;
pub(crate) const SETTINGS_COMMANDS: [&str; 5] = [
    fid_catalog::register::REGISTER,
    fid_catalog::register::UNREGISTER,
    fid_catalog::index::COMMAND,
    fid_catalog::query::COMMAND,
    fid_catalog::saved::COMMAND,
];

use crate::sources::ProjectParts;
use fid_align::{rps_run, workspace};
use fid_bus::{
    error::{BusError, Detail, ValidationReason},
    handler::{
        Event, EventType, ExecCaps, Handler, HandlerCtx, HandlerError, HandlerOutcome, HandlerSet, StateView,
        ValidParams,
    },
};
use fid_canon::{parse, to_canonical_bytes, CValue as V};
use fid_project::{Observation, ObservationSource, Recording, ReplaySource, SystemSource, Uuid};
use fid_registry::{CommandDef, DefError};
use fid_report::{doc, style, tmpl::ver};
use fid_report_forms::{layout::FormNumericFormatter, ppap};
pub use kernel::GeometryInputs;
pub(crate) use reports::book;
pub use results::CatalogHost;
use std::{collections::BTreeMap, fmt, sync::Arc};

#[derive(Default)]
pub struct Inputs {
    pub alignments: workspace::Workspace,
    pub measurements: rps_run::Sources,
    pub forms: ppap::Snapshot,
    pub formatter: Option<Arc<dyn FormNumericFormatter + Send + Sync>>,
    pub geometry: GeometryInputs,
    pub catalog: Option<CatalogHost>,
    /// The kernel, its release manifest, the devices and the reference suites.
    pub uncertainty: crate::uncertainty::Inputs,
}
impl fmt::Debug for Inputs {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Inputs").finish_non_exhaustive()
    }
}

fn bad(s: &str) -> BusError {
    BusError::Validation(ValidationReason::Schema, Detail::new(s))
}
fn invalid<T: fmt::Display>(e: T) -> BusError {
    bad(&escaped(&e.to_string()))
}
/// Text of a call can stand in the message of an error: signs that a person does not see are written out.
fn escaped(text: &str) -> String {
    let sign = |c: char| if doc::must_escape(c) { c.escape_unicode().to_string() } else { c.to_string() };
    text.chars().map(sign).collect()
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
    project: Uuid,
    namespace: Uuid,
    /// Reads the identity of the project.
    scan: Option<Arc<crate::scan::Host>>,
    entries: Arc<dyn fid_inbox::EntrySource>,
    roots: Arc<fid_bus::policy::fs::Roots>,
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
                project: p.project,
                namespace: p.namespace,
                scan: p.scan.clone(),
                entries: p.entries.clone(),
                roots: p.free.roots.clone(),
                catalog_path: p.free.catalog_path.clone(),
                execute,
            }),
        )?;
    }
    Ok(())
}
pub(crate) fn catalog(s: &mut HandlerSet, p: &ProjectParts) -> Result<(), BusError> {
    register(s, p, fid_catalog::commands::definitions(), own_catalog)
}
pub(crate) fn compound(s: &mut HandlerSet, p: &ProjectParts) -> Result<(), BusError> {
    register(s, p, fid_construct_cmd::compound::command_defs(), kernel::dispatch)
}
pub(crate) fn report(s: &mut HandlerSet, p: &ProjectParts) -> Result<(), BusError> {
    register(s, p, doc::command_defs(), reports::dispatch)?;
    register(s, p, ver::command_defs(), reports::dispatch)?;
    crate::reporting::generate(s, p)?;
    register(s, p, style::commands::command_defs(), reports::dispatch)
}
pub(crate) fn forms(s: &mut HandlerSet, p: &ProjectParts) -> Result<(), BusError> {
    register(s, p, ppap::command_defs(), reports::form)
}
fn closed_to_agents() -> BusError {
    BusError::Policy(
        fid_bus::error::PolicyReason::OutsideRoot,
        Detail::new("the results catalog covers all projects of the user and is not open to an agent"),
    )
}
/// The commands of the user's results catalog, which covers every project the user registered. An
/// agent works in one project, so it gets none of it, whichever surface it comes from.
fn own_catalog(a: &Adapter, v: &dyn StateView, args: &V, c: &HandlerCtx, dry_run: bool) -> Reply {
    if c.principal().kind() == fid_bus::principal::PrincipalKind::Agent {
        return Err(closed_to_agents());
    }
    results::dispatch(a, v, args, c, dry_run)
}
/// How many solved alignments of every kind these events of the project leave.
pub(crate) fn alignments(events: &[(fid_canon::Digest, std::sync::Arc<Event>)]) -> usize {
    align::entities(events).len()
}
