//! Project-authorised catalog sources. Settings are reconstructed from
//! committed events only. A dry run gets a disposable index, never the
//! incremental one, and never changes the set of registered projects.
use super::*;
use fid_catalog::{
    index::Sources,
    query,
    register::{Commands, UserSettings, REGISTER, UNREGISTER},
    saved, Catalog, CatalogText,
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
fn send(
    commands: &mut Commands<'_>,
    cmd: &str,
    args: &V,
    actor: Principal,
    ids: &mut dyn ObservationSource,
) -> Result<V, BusError> {
    let value = commands
        .dispatch(cmd, &to_canonical_bytes(args).map_err(invalid)?, actor, ids)
        .map_err(|e| bad(&e.to_string()))?;
    parse(&serde_json::to_vec(&value).map_err(invalid)?).map_err(invalid)
}
/// The code of a catalog that cannot be used, and what can be done about it.
fn of_catalog(e: fid_catalog::CatalogError) -> BusError {
    bad(&e.to_string())
}
pub(super) fn dispatch(a: &Adapter, view: &dyn StateView, args: &V, c: &HandlerCtx, preview: bool) -> Reply {
    let fallback = CatalogHost::new(Arc::new(super::registered::Approved(a.roots.clone(), a.warnings.clone())));
    let host = a.inputs.catalog.as_ref().unwrap_or(&fallback);
    let cmd = a.command.as_str();
    let actor = match c.principal().kind() {
        fid_types::PrincipalKind::Human => Principal::Human,
        fid_types::PrincipalKind::Agent => Principal::Agent,
        _ => Principal::Script,
    };
    let user = c.principal().id().as_str();
    let mut registered = BTreeMap::new();
    let mut handles = BTreeMap::new();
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
                // The catalog keeps `root://id/..` and finds a project by nothing else; people write `root:id/..` too.
                let short = handle.strip_prefix("root:").filter(|rest| !rest.starts_with("//"));
                let kept = short.map_or_else(|| handle.to_owned(), |rest| format!("root://{rest}"));
                registered.entry(id).or_insert_with(|| CatalogText::new(&kept));
                handles.entry(id).or_insert(handle);
            }
            Some(UNREGISTER) => {
                let id = Uuid::parse(text(params, "project_id").ok_or_else(|| bad("project id"))?).map_err(invalid)?;
                registered.remove(&id);
                handles.remove(&id);
            }
            Some(saved::COMMAND) => saves.push(data),
            Some(fid_catalog::index::COMMAND) => {}
            _ => return Err(bad("bad catalog operation")),
        }
    }
    // Each command brings the index up to date with every registered project. If the machine settings are
    // not used, those in approved folders would only look as if they were gone.
    a.roots.check_usable_for(args)?;
    for handle in handles.into_values() {
        a.roots.check_usable_for(&V::Str(handle.to_owned()))?;
    }
    let mut guard = host.index.lock().map_err(|_| bad("catalog busy"))?;
    // This database is disposable. Always reconcile it with committed
    // settings before use, even after a crash during a registration change.
    let mut scratch = None;
    let target = if preview { &mut scratch } else { &mut *guard };
    if let Some(Err(why)) = &a.catalog_path {
        return Err(bad(why));
    }
    if target.is_none() {
        *target = Some(
            match &a.catalog_path {
                Some(Ok(path)) if !preview => Catalog::open(path, fid_catalog::Mode::ReadWrite),
                _ => Catalog::scratch(),
            }
            .map_err(of_catalog)?,
        );
    }
    let catalog = target.as_mut().ok_or_else(|| bad("no catalog"))?;
    catalog.reconcile_projects(&registered).map_err(of_catalog)?;
    let mut settings = UserSettings::default();
    let mut commands = Commands { catalog, settings: &mut settings, sources: host.sources.as_ref() };
    if cmd == saved::COMMAND {
        for old in saves {
            let mut ids = replay(old)?;
            let result = send(&mut commands, cmd, field(old, "params")?, actor, &mut ids)?;
            verify(old, &result, &ids)?;
            let saved = commands.settings.saved_queries.journal().last().ok_or_else(|| bad("missing saved query"))?;
            if to_canonical_bytes(field(old, "canonical_query")?).map_err(invalid)? != saved.query {
                return Err(bad("saved query digest mismatch"));
            }
        }
    }
    // Every command but a query brings the index up to date with the registered projects first, and
    // an index on disk may hold what an earlier command read from them.
    if cmd != query::COMMAND {
        crate::observe::gap(crate::observe::OTHER_PROJECTS)?;
    }
    let mut ids = Recording::new(crate::observe::ids());
    let value = send(&mut commands, cmd, args, actor, &mut ids)?;
    let events = if cmd == query::COMMAND || (cmd == REGISTER && text(&value, "status") == Some("already_registered")) {
        vec![]
    } else {
        let mut data = record(cmd, args, &value, ids.observations());
        if cmd == saved::COMMAND {
            let query = commands.settings.saved_queries.journal().last().ok_or_else(|| bad("missing saved query"))?;
            if let V::Obj(fields) = &mut data {
                fields.insert("canonical_query".into(), parse(&query.query).map_err(invalid)?);
            }
        }
        vec![event("ProjectOperation", "catalog", obj([("actor", V::Str(user.into())), ("operation", data)]))?]
    };
    Ok((events, value))
}
