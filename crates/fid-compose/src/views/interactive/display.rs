//! Composed viewport layers for the shell, kept outside the project journal.
use super::*;
use fid_render::scene::idtab::{DerivedId, ViewOp};
use fid_view::{
    camera::PrincipalKind,
    hilite::{Context, ProposalLabel},
};
use std::time::Duration;

/// The frame and the mandatory proposal annotations belong together.
pub struct DisplayFrame {
    pub scene: Scene,
    pub view: ViewState,
    pub labels: Vec<ProposalLabel>,
    pub table: IdTable,
    /// The deviation fields whose colour maps the scene shows.
    pub fields: Arc<[MappedField]>,
    /// The entities that the view hides, with their types.
    pub hidden: Arc<BTreeMap<Uuid, String>>,
    /// What the scan commands of the project made, in order.
    pub made: Arc<[Made]>,
    /// The alignments of the project, the newest last.
    pub fits: Arc<[Fit]>,
    /// The name of the file that each imported element was read from.
    pub files: Arc<BTreeMap<Uuid, String>>,
    /// The unit in which it was read, by its sign, such as `in`.
    pub units: Arc<BTreeMap<Uuid, String>>,
    /// The reports of the project with their titles, the newest last.
    pub reports: Arc<[(Uuid, String)]>,
    /// The normals of the clouds that have them, in the order of their points and as they were measured.
    pub facings: Arc<Facings>,
    /// The place in the history of the project where a report was written into a file last.
    pub saved: Option<usize>,
}

/// What a frame holds besides the drawn layers.
#[derive(Clone)]
pub(super) struct Extras {
    pub table: IdTable,
    pub fields: Arc<[MappedField]>,
    pub hidden: Arc<BTreeMap<Uuid, String>>,
    pub made: Arc<[Made]>,
    pub fits: Arc<[Fit]>,
    pub files: Arc<BTreeMap<Uuid, String>>,
    pub units: Arc<BTreeMap<Uuid, String>>,
    /// The reports of the project with their titles, the newest last.
    pub reports: Arc<[(Uuid, String)]>,
    /// The normals of the clouds that have them, in the order of their points and as they were measured.
    pub facings: Arc<Facings>,
    /// The place in the history of the project where a report was written into a file last.
    pub saved: Option<usize>,
}

/// What a drawn revision depends on: its head and the state of the view.
pub(super) type Drawn = (Digest, ViewState);

struct Published {
    drawn: Drawn,
    session: interaction::Session,
    actor: PrincipalKind,
    client: String,
    extras: Extras,
    frame: Arc<DisplayFrame>,
}

fn compose(
    session: &mut interaction::Session,
    actor: PrincipalKind,
    client: &str,
    viewport: &str,
    now: Duration,
    Extras { mut table, fields, hidden, made, fits, files, units, reports, facings, saved }: Extras,
) -> Result<Arc<DisplayFrame>, BusError> {
    let context = Context {
        store: &session.store,
        working: &session.working,
        branches: &session.branches,
        branch: session.active_branches.get(client).map(String::as_str),
        client,
        principal: actor,
        now,
    };
    let (scene, view, labels) = session
        .highlights
        .compose(&context, viewport, |_, source| {
            table.register(Some(Identity::Derived(DerivedId { source, op: ViewOp::Ghost }))).ok().map(|rid| rid.get())
        })
        .map_err(|e| invalid(&format!("{e:?}")))?;
    Ok(Arc::new(DisplayFrame {
        scene,
        view,
        labels,
        table,
        fields,
        hidden,
        made,
        fits,
        files,
        units,
        reports,
        facings,
        saved,
    }))
}

type Surfaces = BTreeMap<(Uuid, String), Published>;

/// One monotonic expiry clock and one isolated scene per project and viewport.
#[derive(Clone)]
pub struct Displays {
    epoch: Instant,
    surfaces: Arc<Mutex<Surfaces>>,
}
impl Default for Displays {
    fn default() -> Self {
        Self { epoch: Instant::now(), surfaces: Arc::default() }
    }
}
impl std::fmt::Debug for Displays {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Displays")
    }
}
impl Displays {
    /// Called only on installation of a committed layout or head move.
    pub(crate) fn retain_open(&self, namespace: Uuid, open: &BTreeSet<String>) -> Result<(), BusError> {
        let mut surfaces = self.surfaces.lock().map_err(|_| invalid("ViewportUnavailable"))?;
        surfaces.retain(|(ns, id), _| *ns != namespace || open.contains(id));
        Ok(())
    }

    /// A redraw also expires timed layers, even with no further commands.
    pub fn frame(&self, namespace: Uuid, viewport: &str) -> Result<Option<Arc<DisplayFrame>>, BusError> {
        let mut surfaces = self.surfaces.lock().map_err(|_| invalid("ViewportUnavailable"))?;
        let Some(item) = surfaces.get_mut(&(namespace, viewport.to_owned())) else { return Ok(None) };
        let now = self.epoch.elapsed();
        let count = item.session.highlights.count(viewport);
        item.session.highlights.tick(now);
        if item.session.highlights.count(viewport) != count {
            item.frame = compose(&mut item.session, item.actor, &item.client, viewport, now, item.extras.clone())?;
        }
        Ok(Some(Arc::clone(&item.frame)))
    }

    /// The scene that a viewport shows, without its highlights, if it was drawn from the same
    /// revision and view. To highlight something else then reads nothing again.
    pub(super) fn drawn(&self, namespace: Uuid, viewport: &str, drawn: &Drawn) -> Option<(Scene, Extras)> {
        let surfaces = self.surfaces.lock().ok()?;
        let shown = surfaces.get(&(namespace, viewport.to_owned())).filter(|s| s.drawn == *drawn)?;
        Some((shown.session.working.clone(), shown.extras.clone()))
    }

    pub(super) fn publish(
        &self,
        (namespace, viewport): (Uuid, &str),
        drawn: Drawn,
        mut session: interaction::Session,
        extras: Extras,
        params: &CValue,
        ctx: &HandlerCtx,
    ) -> Result<CValue, BusError> {
        let mut surfaces = self.surfaces.lock().map_err(|_| invalid("ViewportUnavailable"))?;
        let key = (namespace, viewport.to_owned());
        let who = ctx.principal();
        let actor = PrincipalKind::parse(who.kind().as_str()).ok_or_else(|| invalid("UnknownPrincipal"))?;
        let client = who.id().as_str();
        if let Some(previous) = surfaces.get(&key) {
            session.highlights = previous.session.highlights.clone();
            if matches!(params,CValue::Obj(p) if matches!(p.get("mode"), Some(CValue::Str(s)) if s=="add")) {
                for (name, branch) in &previous.session.branches {
                    if previous.session.heads.get(name) == session.heads.get(name) {
                        session.branches.entry(name.clone()).or_insert_with(|| branch.clone());
                    }
                }
            }
        }
        let now = self.epoch.elapsed();
        let result = session.invoke_mcp("view_highlight", params, actor, client, now)?;
        let frame = compose(&mut session, actor, client, viewport, now, extras.clone())?;
        surfaces.retain(|(ns, id), _| *ns != namespace || session.store.viewports.contains_key(id));
        surfaces.insert(key, Published { drawn, session, actor, client: client.to_owned(), extras, frame });
        Ok(result)
    }
}
