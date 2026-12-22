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
    let value =
        commands.dispatch(cmd, &to_canonical_bytes(args).map_err(invalid)?, actor, ids).map_err(|e| bad(e.code()))?;
    parse(&serde_json::to_vec(&value).map_err(invalid)?).map_err(invalid)
}
/// The projects that the user has registered, and the queries saved. Each command brings the index up to date
/// with every registered project. If the machine settings are not used, those in approved folders would only
/// look as if they were gone, so that is refused.
fn settings<'v>(
    events: impl Iterator<Item = Result<&'v V, BusError>>,
    user: &str,
    roots: &fid_bus::policy::fs::Roots,
) -> Result<(BTreeMap<Uuid, CatalogText>, Vec<&'v V>), BusError> {
    let mut registered = BTreeMap::new();
    let mut handles = BTreeMap::new();
    let mut saves = vec![];
    for old in events {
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
                let handle = fid_catalog::register::long_handle(handle);
                registered.entry(id).or_insert_with(|| CatalogText::new(&handle));
                handles.entry(id).or_insert_with(|| handle.into_owned());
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
    handles.into_values().try_for_each(|handle| roots.check_usable_for(&V::Str(handle)))?;
    Ok((registered, saves))
}

/// Every result that a saved query selects, for the statistics.
pub(crate) struct Selected {
    /// The query and the state of the projects it was run on.
    pub(crate) id: String,
    /// The journal head of each project that has a result in it.
    pub(crate) heads: BTreeMap<Uuid, fid_types::Digest>,
    /// By the time of the import, then as in the file.
    pub(crate) entries: Vec<Entry>,
}
pub(crate) struct Entry {
    /// The machine form of the entry, without its tags.
    pub(crate) value: V,
    /// The document of a transcription.
    pub(crate) document: Option<V>,
    pub(crate) status: fid_catalog::EntryStatus,
    pub(crate) record: fid_catalog::RecordStatus,
}

/// The catalog operations in the settings project of the user, which another bus writes.
fn kept(folder: &std::path::Path) -> Result<Vec<V>, BusError> {
    use fid_journal::entry::Field;
    let store = fid_store::Store::open(folder, fid_store::OpenMode::Read).map_err(invalid)?;
    let mut out = Vec::new();
    let visited = fid_journal::Journal::visit_verified_store(&store, crate::compose::RECORD_STREAM, |mut entry| {
        if let Some(V::Arr(events)) = entry.payload.values.remove(&Field::Events) {
            for event in events {
                let event = Event::from_value(event)?;
                if text(event.body(), "inspection") == Some("catalog") {
                    out.push(field(event.body(), "data")?.clone());
                }
            }
        }
        Ok::<_, BusError>(())
    });
    visited.map_err(invalid)??;
    Ok(out)
}

/// Run the newest version of the query that this user saved as `id`. `None` if there is none.
pub(crate) fn selected(
    free: &crate::sources::FreeParts,
    view: &dyn StateView,
    c: &HandlerCtx,
    id: &str,
) -> Result<Option<Selected>, BusError> {
    if c.principal().kind() == fid_types::PrincipalKind::Agent {
        return Err(closed_to_agents());
    }
    let kept = match free.catalog_settings.as_deref() {
        Some(folder) if folder.exists() => kept(folder)?,
        Some(_) => return Ok(None),
        None => history(view, "catalog").map(|e| e.cloned()).collect::<Result<_, _>>()?,
    };
    let (registered, saves) = settings(kept.iter().map(Ok), c.principal().id().as_str(), &free.roots)?;
    let mut saved = None;
    for old in saves {
        if text(field(old, "result")?, "id") == Some(id) {
            saved = Some(field(old, "canonical_query")?);
        }
    }
    let Some(saved) = saved else { return Ok(None) };
    let mut query = query::CatalogQuery::parse(&to_canonical_bytes(saved).map_err(invalid)?).map_err(invalid)?;
    // What a value was found to be must not decide whether it is among the values. The bad parts would be
    // gone, and nothing would say so.
    let f = &query.filters;
    let judged = [&f.decision_outcome, &f.evaluation_basis, &f.record_status, &f.entry_status];
    if judged.iter().any(|f| f.is_some()) {
        return Err(crate::uncertainty::not_now(
            "stats.query_selects_by_result: this saved query leaves values out by their verdict or their status, so it \
             is no basis for statistics; save it without decision_outcome, evaluation_basis, record_status and \
             entry_status",
        ));
    }
    query.page_size = 10_000;
    let fallback = CatalogHost::new(Arc::new(super::registered::Approved(free.roots.clone())));
    let host = free.inspection.catalog.as_ref().unwrap_or(&fallback);
    let mut guard = host.index.lock().map_err(|_| bad("catalog busy"))?;
    if guard.is_none() {
        *guard = Some(
            match &free.catalog_path {
                Some(path) => Catalog::open(path, fid_catalog::Mode::ReadWrite),
                None => Catalog::scratch(),
            }
            .map_err(invalid)?,
        );
    }
    let catalog = guard.as_mut().ok_or_else(|| bad("no catalog"))?;
    catalog.reconcile_projects(&registered).map_err(invalid)?;
    let mut settings = UserSettings::default();
    let mut entries = Vec::new();
    loop {
        if c.cancel().is_cancelled() {
            return Err(bad("cancelled"));
        }
        let mut commands = Commands { catalog, settings: &mut settings, sources: host.sources.as_ref() };
        let page = commands.query(&query).map_err(|e| bad(e.code()))?;
        entries.extend(page.entries);
        query.cursor = page.next;
        if query.cursor.is_none() {
            break;
        }
    }
    let used: std::collections::BTreeSet<_> = entries.iter().map(|e| e.project_id).collect();
    let mut heads = BTreeMap::new();
    for project in catalog.projects().map_err(invalid)? {
        if let (Some((_, head)), true) = (project.indexed, used.contains(&project.project_id)) {
            heads.insert(project.project_id, head);
        }
    }
    let state = obj([
        ("query", saved.clone()),
        ("heads", V::Obj(heads.iter().map(|(p, h)| (p.to_string(), V::Str(h.to_string()))).collect())),
    ]);
    let id = fid_canon::digest(&state).map_err(invalid)?.to_string();
    let mut documents = Vec::with_capacity(entries.len());
    for entry in entries {
        let document = catalog.transcription(&entry).map_err(invalid)?;
        documents.push((entry, document));
    }
    let row = |d: &Option<V>| {
        let result = d.as_ref().and_then(|d| field(d, "result").ok())?;
        match field(result, "source_row").ok()? {
            V::Str(n) => n.parse::<u64>().ok(),
            V::Num(n) => Some(*n as u64),
            _ => None,
        }
    };
    documents
        .sort_by_cached_key(|(e, d)| (e.timestamp.clone(), e.project_id, e.journal_seq, row(d), e.record_id.clone()));
    let entry = |(e, document): (fid_catalog::CatalogEntryRow, _)| Entry {
        value: fid_catalog::check::entry_value(&e, &[]),
        document,
        status: e.entry_status,
        record: e.record_status,
    };
    Ok(Some(Selected { id, heads, entries: documents.into_iter().map(entry).collect() }))
}

pub(super) fn dispatch(a: &Adapter, view: &dyn StateView, args: &V, c: &HandlerCtx, preview: bool) -> Reply {
    let fallback = CatalogHost::new(Arc::new(super::registered::Approved(a.roots.clone())));
    let host = a.inputs.catalog.as_ref().unwrap_or(&fallback);
    let cmd = a.command.as_str();
    let actor = match c.principal().kind() {
        fid_types::PrincipalKind::Human => Principal::Human,
        fid_types::PrincipalKind::Agent => Principal::Agent,
        _ => Principal::Script,
    };
    let user = c.principal().id().as_str();
    let (registered, saves) = settings(history(view, "catalog"), user, &a.roots)?;
    a.roots.check_usable_for(args)?;
    let mut guard = host.index.lock().map_err(|_| bad("catalog busy"))?;
    // This database is disposable. Always reconcile it with committed
    // settings before use, even after a crash during a registration change.
    let mut scratch = None;
    let target = if preview { &mut scratch } else { &mut *guard };
    if target.is_none() {
        *target = Some(
            match &a.catalog_path {
                Some(path) if !preview => Catalog::open(path, fid_catalog::Mode::ReadWrite),
                _ => Catalog::scratch(),
            }
            .map_err(invalid)?,
        );
    }
    let catalog = target.as_mut().ok_or_else(|| bad("no catalog"))?;
    catalog.reconcile_projects(&registered).map_err(invalid)?;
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
    let mut ids = Recording::new(SystemSource);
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
