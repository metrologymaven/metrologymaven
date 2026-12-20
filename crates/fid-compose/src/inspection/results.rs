//! Project-authorised catalog sources. Settings are reconstructed from
//! committed events only. A dry run gets a disposable index, never the
//! incremental one, and never changes the set of registered projects.
use super::*;
use fid_catalog::{
    index::{JournalView, Sources},
    query,
    register::{Commands, UserSettings, REGISTER, UNREGISTER},
    saved, Availability, Catalog, CatalogText, ProjectRow,
};
use fid_io_reg::Principal;
use std::sync::Mutex;
pub struct CatalogHost {
    sources: Arc<dyn Sources + Send + Sync>,
    index: Mutex<Option<Catalog>>,
}
impl CatalogHost {
    pub fn new(sources: Arc<dyn Sources + Send + Sync>) -> Self {
        Self { sources, index: Mutex::default() }
    }
}
struct Closed;
impl Sources for Closed {
    fn open_approved(&self, _: &str) -> Option<Box<dyn JournalView + '_>> {
        None
    }
}
fn send(
    commands: &mut Commands<'_>,
    cmd: &str,
    args: &V,
    actor: Principal,
    ids: &mut dyn ObservationSource,
) -> Result<V, BusError> {
    let value =
        commands.dispatch(cmd, &to_canonical_bytes(args).map_err(invalid)?, actor, ids).map_err(|e| bad(e.code()))?;
    parse(&serde_json::to_vec(&value).map_err(invalid)?).map_err(invalid)
}
pub(super) fn dispatch(a: &Adapter, view: &dyn StateView, args: &V, c: &HandlerCtx, preview: bool) -> Reply {
    let fallback = CatalogHost::new(Arc::new(Closed));
    let host = a.inputs.catalog.as_ref().unwrap_or(&fallback);
    let cmd = a.command.as_str();
    let actor = match c.principal().kind() {
        fid_types::PrincipalKind::Human => Principal::Human,
        fid_types::PrincipalKind::Agent => Principal::Agent,
        _ => Principal::Script,
    };
    let user = c.principal().id().as_str();
    let mut registered = BTreeMap::new();
    let mut saves = vec![];
    for old in history(view, "catalog") {
        let old = old?;
        if text(old, "actor") != Some(user) {
            continue;
        }
        let data = field(old, "operation")?;
        let params = field(data, "params")?;
        match text(data, "command") {
            Some(REGISTER) => {
                let response = field(data, "result")?;
                let id =
                    Uuid::parse(text(response, "project_id").ok_or_else(|| bad("project id"))?).map_err(invalid)?;
                let handle = text(params, "project").ok_or_else(|| bad("handle"))?;
                registered.entry(id).or_insert_with(|| CatalogText::new(handle));
            }
            Some(UNREGISTER) => {
                let id = Uuid::parse(text(params, "project_id").ok_or_else(|| bad("project id"))?).map_err(invalid)?;
                registered.remove(&id);
            }
            Some(saved::COMMAND) => saves.push(data),
            Some(fid_catalog::index::COMMAND) => {}
            _ => return Err(bad("bad catalog operation")),
        }
    }
    let mut guard = host.index.lock().map_err(|_| bad("catalog busy"))?;
    // Apply registration changes only after they appear at the active head.
    // An aborted or rejected edit cannot leak through the cache.
    let transient = preview || matches!(cmd, REGISTER | UNREGISTER);
    let mut scratch = None;
    let target = if transient { &mut scratch } else { &mut *guard };
    if let Some(index) = target {
        let rows = index.projects().map_err(invalid)?;
        if rows.len() != registered.len() || rows.iter().any(|r| registered.get(&r.project_id) != Some(&r.handle)) {
            *target = None
        }
    }
    if target.is_none() {
        let mut index = Catalog::scratch().map_err(invalid)?;
        for (project_id, handle) in registered {
            index
                .insert_project(&ProjectRow {
                    project_id,
                    handle,
                    indexed: None,
                    availability: Availability::Available,
                })
                .map_err(invalid)?;
        }
        *target = Some(index);
    }
    let catalog = target.as_mut().ok_or_else(|| bad("no catalog"))?;
    let mut settings = UserSettings::default();
    let mut commands = Commands { catalog, settings: &mut settings, sources: host.sources.as_ref() };
    if cmd == saved::COMMAND {
        for old in saves {
            let mut ids = replay(old)?;
            let result = send(&mut commands, cmd, field(old, "params")?, actor, &mut ids)?;
            verify(old, &result, &ids)?;
        }
    }
    let mut ids = Recording::new(SystemSource);
    let value = send(&mut commands, cmd, args, actor, &mut ids)?;
    let events = if cmd == query::COMMAND {
        vec![]
    } else {
        let data = record(cmd, args, &value, ids.observations());
        vec![event("ProjectOperation", "catalog", obj([("actor", V::Str(user.into())), ("operation", data)]))?]
    };
    Ok((events, value))
}
