//! Resolve each viewport at its bound journal head. R1 picking uses a fresh
//! ID table and frame so neither undo nor an earlier view can leave stale IDs.
use super::*;
use crate::inspection::align::Poses;
use fid_geo_cmd::{geometry::bus::GeometryHost, TreeEntry};
use fid_geo_frame::{Rigid, Transform};
use fid_geo_types::GeometryElement;
use fid_journal_cmd::BranchSource;
use fid_overlay::cmap::shade::{Shade, NEIGHBOUR_COLOUR};
use fid_pick::{
    readout::{About, Deviations},
    Frame, Target, Targets,
};
use fid_render::{
    headless::{render_offscreen, Options},
    scene::idtab::{IdTable, Identity},
};
use fid_scan_cmd::Element;
use fid_scan_cmp::DevStatus;
use fid_view::{
    clip,
    draw::{opacity, Mesh, MeshDisplayMode, NominalLines, Paint, Scene, Sprite, Triangle, Vertex},
    edit, interaction, multi,
    state::ViewState,
    transp,
    visib::{
        self,
        model::{EntityQuery, ExplorerFilter, FilterAction},
    },
};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{Mutex, PoisonError},
    time::Instant,
};

pub(crate) mod colour;
mod display;
mod document;
mod extreme;
mod moves;
mod nominal;
mod origin;
mod points;
mod shared;
pub use colour::{Applied, KeyRow, Made, MappedField};
pub use display::{DisplayFrame, Displays};
pub use extreme::Extreme;
pub use moves::{beginnings, Moves, Rooms};
pub use origin::Fit;
pub use shared::Facings;

pub(crate) struct Interactive {
    tool: String,
    initial: Arc<Store>,
    displays: Displays,
    namespace: Uuid,
    revisions: Option<Arc<dyn crate::RevisionSource>>,
    branches: Arc<dyn BranchSource>,
    geometry: Arc<dyn GeometryHost>,
    scan: Option<Arc<crate::scan::Host>>,
    poses: Arc<Poses>,
    nominal: Arc<nominal::Found>,
    imported: Arc<points::Imported>,
    place: Mutex<Option<LastPlace>>,
}
pub(crate) fn view_state(store: &Store, p: &CValue) -> Result<(String, ViewState), BusError> {
    let CValue::Obj(o) = p else { return Err(invalid("InvalidParams")) };
    let Some(CValue::Str(name)) = o.get("view") else { return Err(invalid("UnknownView")) };
    let view = store
        .viewports
        .get(name)
        .cloned()
        .or_else(|| {
            let element = store.views().values().find(|v| v.name == *name || v.id.to_string() == *name)?;
            fid_view::state::parse_canonical(&element.payload).ok()
        })
        .ok_or_else(|| invalid("UnknownView"))?;
    Ok((name.clone(), view))
}

pub(crate) fn samples(element: &GeometryElement) -> u64 {
    match element {
        GeometryElement::Mesh(m) => m.vertex_count(),
        GeometryElement::PointCloud(c) => c.len(),
        GeometryElement::PointSet(c) => c.len(),
        GeometryElement::CadBody(_) => 0,
    }
}

/// The colour of a body (linear RGB). Beside a mapped one it has `NEIGHBOUR_COLOUR`.
pub const BODY: [f32; 3] = [0.3, 0.65, 0.9];

/// The colour of a body beside a mapped one, as the scene has it.
pub fn neighbour_colour() -> [f32; 3] {
    colour::rgb(NEIGHBOUR_COLOUR)
}

pub(crate) fn scene(targets: &Targets, colours: &colour::Colours) -> Result<(Scene, IdTable), BusError> {
    let mut table = IdTable::new();
    let mut scene = Scene::default();
    // A map that the view hides colours nothing.
    let mapped_view = targets.keys().any(|id| colours.contains_key(id));
    for (&entity, t) in targets {
        let rid = table.register(Some(Identity::Entity(entity))).map_err(|_| invalid("TooManyEntities"))?.get();
        let colour = if mapped_view { colour::rgb(NEIGHBOUR_COLOUR) } else { BODY };
        // A field measured on other samples than these is not drawn on them.
        let samples = samples(&t.geometry);
        let mapped = colours.get(&entity).filter(|c| c.len() as u64 == samples);
        let tint = |i: u64| mapped.and_then(|c| c.get(usize::try_from(i).ok()?)).copied();
        let point = |i: u64, position: Option<[f64; 3]>| -> Result<Sprite, BusError> {
            Ok(Sprite {
                id: [rid, u32::try_from(i).map_err(|_| invalid("TooManyPoints"))?],
                position: position.ok_or_else(|| invalid("InvalidGeometry"))?,
                colour: tint(i).map_or(colour, colour::point),
                // All of one size: a larger mark for no data would cover worse ones.
                size_px: 5,
            })
        };
        match &t.geometry {
            GeometryElement::Mesh(m) => {
                let points = (0..m.vertex_count())
                    .map(|i| m.vertex(i).ok_or_else(|| invalid("InvalidGeometry")))
                    .collect::<Result<Vec<_>, _>>()?;
                let narrow = |n: u64| u32::try_from(n).map_err(|_| invalid("MeshTooLarge"));
                let corners = m
                    .triangles()
                    .map(|[a, b, c]| Ok([narrow(a)?, narrow(b)?, narrow(c)?]))
                    .collect::<Result<Vec<_>, BusError>>()?;
                // One display vertex per vertex and normal, so that creases stay sharp.
                let mut index = std::collections::HashMap::new();
                let mut vertices = vec![];
                let mut triangles = vec![];
                for (i, (c, normals)) in corners.iter().zip(colour::corner_normals(&points, &corners)).enumerate() {
                    let mut shown = [0; 3];
                    for ((slot, &at), normal) in shown.iter_mut().zip(c).zip(normals) {
                        let position = points.get(at as usize).copied().ok_or_else(|| invalid("InvalidGeometry"))?;
                        let next = narrow(vertices.len() as u64)?;
                        *slot = *index.entry((at, normal.map(f64::to_bits))).or_insert_with(|| {
                            vertices.push(Vertex::at(position, normal));
                            next
                        });
                    }
                    // A triangle has one colour: that of its worst corner.
                    let worst = Shade::worst(c.iter().filter_map(|&at| tint(u64::from(at))));
                    triangles.push(Triangle {
                        corners: shown,
                        id: [rid, narrow(i as u64)?],
                        colour: worst.map_or(colour, |s| colour::rgb(s.colour)),
                        paint: worst.map_or(Paint::Lit, colour::paint),
                    });
                }
                scene.meshes.push(Mesh {
                    entity,
                    vertices,
                    triangles,
                    // Unlit colours show no shape: the creases and the outline do.
                    mode: if mapped.is_some() { MeshDisplayMode::ShadedEdges } else { MeshDisplayMode::Shaded },
                    exaggeration: 1,
                    cap_id: None,
                });
            }
            GeometryElement::PointCloud(c) => {
                scene.points.push((entity, (0..c.len()).map(|i| point(i, c.point(i))).collect::<Result<_, _>>()?))
            }
            GeometryElement::PointSet(c) => {
                scene.points.push((entity, (0..c.len()).map(|i| point(i, c.point(i))).collect::<Result<_, _>>()?))
            }
            GeometryElement::CadBody(_) => return Err(invalid("InvalidGeometry")),
        }
    }
    Ok((scene, table))
}
fn shown(
    elements: BTreeMap<Uuid, GeometryElement>,
    hidden: &BTreeMap<Uuid, String>,
    ctx: &HandlerCtx,
) -> Result<Targets, HandlerError> {
    let mut targets = Targets::new();
    for (id, element) in elements.into_iter().filter(|(id, _)| !hidden.contains_key(id)) {
        if ctx.cancel().is_cancelled() {
            return Err(HandlerError::Cancelled);
        }
        targets.insert(id, Target::new(element, false).map_err(|_| invalid("InvalidGeometry"))?);
    }
    Ok(targets)
}
/// What the last readout was made from: the head of the history with the entries that name an element, and the element.
type LastPlace = ((fid_canon::Digest, [Option<CValue>; 3]), Arc<fid_pick::Session>);

impl Interactive {
    pub(crate) fn new(parts: &ProjectParts, tool: String, poses: Arc<Poses>) -> Self {
        Interactive {
            tool,
            initial: parts.free.viewport.clone(),
            namespace: parts.namespace,
            displays: parts.free.displays.clone(),
            revisions: parts.revisions.clone(),
            branches: parts.branches.clone(),
            geometry: parts.geometry.clone(),
            scan: parts.scan.clone(),
            poses,
            nominal: Arc::default(),
            imported: Arc::default(),
            place: Mutex::default(),
        }
    }

    fn source(&self, store: &Store, id: &str, heads: &multi::Branches) -> Result<Option<Digest>, BusError> {
        if store.layout.is_none() || !store.viewports.contains_key(id) {
            return Ok(None);
        }
        let layout = multi::ViewportLayout::current(store, heads).map_err(|_| invalid("InvalidLayout"))?;
        let source = layout.bindings.get(id).ok_or_else(|| invalid("UnknownViewport"))?;
        if source == "working" {
            return Ok(None);
        }
        heads
            .get(source)
            .copied()
            .or_else(|| Digest::parse(source).ok())
            .map(Some)
            .ok_or_else(|| invalid("UnknownBranch"))
    }

    /// The same as [`Self::at_place`], kept for the next readout: a pointer that goes over a part asks for one place
    /// after the other, and only a change of the project or another element makes it anew.
    fn last_place(
        &self,
        state: &dyn StateView,
        ctx: &HandlerCtx,
        args: &BTreeMap<String, CValue>,
    ) -> Result<Arc<fid_pick::Session>, HandlerError> {
        let of = (state.head(), ["entity", "frame", "field"].map(|name| args.get(name).cloned()));
        let kept = |place: &Mutex<Option<LastPlace>>| {
            let place = place.lock().unwrap_or_else(PoisonError::into_inner);
            place.as_ref().filter(|(was, _)| *was == of).map(|(_, session)| Arc::clone(session))
        };
        if let Some(session) = kept(&self.place) {
            return Ok(session);
        }
        let session = Arc::new(self.at_place(state, ctx, args)?);
        *self.place.lock().unwrap_or_else(PoisonError::into_inner) = Some((of, Arc::clone(&session)));
        Ok(session)
    }

    /// What a readout of one element needs: its geometry, its name, the frame and its deviations.
    fn at_place(
        &self,
        state: &dyn StateView,
        ctx: &HandlerCtx,
        args: &BTreeMap<String, CValue>,
    ) -> Result<fid_pick::Session, HandlerError> {
        let id = |key: &str| match args.get(key) {
            Some(CValue::Str(s)) => Some(Uuid::parse(s)),
            _ => None,
        };
        let entity = id("entity").and_then(Result::ok).ok_or_else(|| invalid("UnknownEntity"))?;
        let (mut elements, mapped, document, unread) = self.read(state, ctx, None, &[])?;
        if let Some(why) = unread.get(&entity) {
            crate::observe::cannot_read(why);
        }
        let geometry = elements.remove(&entity).ok_or_else(|| invalid("UnknownEntity"))?;
        let facts = document.facts();
        let row = facts.iter().find(|f| f.id.to_string() == entity.to_string());
        let frame = if args.get("frame") == Some(&CValue::Str("none".into())) {
            None
        } else {
            let asked = id("frame").transpose().map_err(|_| invalid("UnknownFrame"))?;
            let placed = self.poses.placed(state, ctx, asked, Some(entity))?;
            if asked.is_some() && placed.is_none() {
                return Err(invalid("UnknownFrame").into());
            }
            placed.map(|p| (p.id.to_string(), Transform::Rigid(p.pose)))
        };
        let asked = id("field").transpose().map_err(|_| invalid("UnknownField"))?;
        let shown = || mapped.fields.iter().rfind(|f| f.element == entity).map(|f| f.field);
        let mut deviations = None;
        if let Some((field, host)) = asked.or_else(shown).zip(self.scan.as_ref()) {
            let snapshot = host.snapshot(state, ctx.cancel())?;
            let Some(Element::Field { actual, field: values }) = snapshot.project.elements.get(&field) else {
                return Err(invalid("UnknownField").into());
            };
            if *actual != entity {
                return Err(invalid("UnknownField").into());
            }
            let of = |(value, status): (&f64, &DevStatus)| match status {
                DevStatus::Valid => Ok(*value),
                DevStatus::NoMatch => Err("NO_MATCH"),
                DevStatus::Excluded => Err("EXCLUDED"),
            };
            let limits = mapped.fields.iter().find(|f| f.field == field).map(|f| f.limits);
            deviations = Some(Deviations {
                field,
                digest: values.digest().to_string(),
                values: values.values().iter().zip(values.statuses()).map(of).collect(),
                limits: limits.map_or([None; 2], |l| [l.lower, l.upper]),
            });
        }
        let still = || ("none".to_string(), Transform::Rigid(Rigid::IDENTITY));
        let about = About {
            name: row.map(|r| r.name.to_string()).unwrap_or_default(),
            kind: row.map(|r| r.kind.to_string()).unwrap_or_default(),
            frame: frame.unwrap_or_else(still),
            deviations,
        };
        let target = Target::new(geometry, false).map_err(|_| invalid("InvalidGeometry"))?;
        Ok(fid_pick::Session {
            targets: BTreeMap::from([(entity, target)]),
            about: BTreeMap::from([(entity, about)]),
            ..Default::default()
        })
    }

    /// The drawable elements of a revision, their colours and the entities of its document, and the results that it
    /// lacks because they cannot be read. A caller that uses all of them says so ([`Interactive::whole`]).
    fn read(
        &self,
        active: &dyn StateView,
        ctx: &HandlerCtx,
        source: Option<Digest>,
        views: &[&ViewState],
    ) -> Result<(BTreeMap<Uuid, GeometryElement>, colour::Mapped, document::Document, Unread), HandlerError> {
        let revision = source
            .map(|head| self.revisions.as_ref().ok_or_else(|| invalid("UnknownRevision"))?.revision(head))
            .transpose()?;
        let (state, geometry) = match revision.as_ref() {
            Some(revision) => (revision.view.as_ref(), Arc::clone(&revision.geometry)),
            None => (active, self.geometry.snapshot(active)?),
        };
        let mut elements = BTreeMap::new();
        for (&id, e) in &geometry.tree {
            if let TreeEntry::Geometry(g) = e {
                if !matches!(g.element, GeometryElement::CadBody(_)) {
                    elements.insert(id, g.element.clone());
                }
            }
        }
        let mut colours = colour::Mapped::default();
        let mut unread = Unread::new();
        if let Some(host) = &self.scan {
            let mut snapshot = host.snapshot_for_some(state, ctx.cancel())?;
            unread = std::mem::take(&mut snapshot.unread);
            colours = colour::of(&snapshot, &|| ctx.cancel().is_cancelled())?;
            colours.nominal = self.nominal.of(&snapshot, &colours.fields);
            for field in &mut colours.fields {
                field.unsigned_edge = self.nominal.has_unsigned_edge(&snapshot, field);
            }
            colours.made = colour::made(&snapshot.project);
            colour::follow(&mut colours.made, &crate::scan::alignment_records(state), || {
                self.poses.states(state, ctx)
            })?;
            for (id, e) in snapshot.project.elements {
                let element = match e {
                    Element::Cloud(c) => GeometryElement::PointCloud(std::sync::Arc::unwrap_or_clone(c.data)),
                    Element::Mesh(m) => GeometryElement::Mesh(*m),
                    Element::DerivedMesh(m) => GeometryElement::Mesh(m.mesh().clone()),
                    _ => continue,
                };
                elements.insert(id, element);
            }
        }
        colours.fits = self.poses.fits(state, ctx)?;
        if !(colours.fits.is_empty() && colours.fields.is_empty()) {
            let places = origin::places(state);
            let at = |id: &Uuid| places.get(id).copied().unwrap_or_default();
            colours.fits.iter_mut().for_each(|f| f.at = at(&f.id));
            colours.fields.iter_mut().for_each(|f| f.at = at(&f.field));
            // By the history and not by the clock of the computer, which the IDs carry.
            colours.fits.sort_by_key(|f| f.at);
        }
        colours.files = origin::files(state, self.namespace)?;
        colours.reports = crate::inspection::list_reports(state)?;
        colours.units = origin::units(state, colours.files.keys().copied());
        colours.saved = origin::saved_report(state);
        points::read(state, self.namespace, ctx, &mut elements)?;
        let assets = self.scan.as_ref().map(|scan| scan.assets());
        points::read_imported(state, self.namespace, ctx, &mut elements, &self.imported, assets.as_deref())?;
        let document = document::Document::read(state, self.namespace, ctx, &elements, views)?;
        Ok((elements, colours, document, unread))
    }

    /// [`Interactive::read`] for a picture, which lacks everything that cannot be read.
    fn whole(
        &self,
        active: &dyn StateView,
        ctx: &HandlerCtx,
        source: Option<Digest>,
        views: &[&ViewState],
    ) -> Result<(BTreeMap<Uuid, GeometryElement>, colour::Mapped, document::Document), HandlerError> {
        let (elements, colours, document, unread) = self.read(active, ctx, source, views)?;
        if let Some(why) = unread.values().next() {
            crate::observe::cannot_read(why);
        }
        Ok((elements, colours, document))
    }

    /// What `view` shows of a revision, and the entities it hides.
    fn targets(
        &self,
        active: &dyn StateView,
        ctx: &HandlerCtx,
        source: Option<Digest>,
        view: &ViewState,
    ) -> Result<(Targets, colour::Mapped, BTreeMap<Uuid, String>), HandlerError> {
        let (elements, colours, document) = self.whole(active, ctx, source, &[view])?;
        let hidden = document.hidden(view);
        Ok((shown(elements, &hidden, ctx)?, colours, hidden))
    }

    /// What all of `views` show of the project, for a picture. A sequence has one scene, so views that
    /// hide different elements are refused.
    pub(crate) fn pictured(
        &self,
        active: &dyn StateView,
        ctx: &HandlerCtx,
        views: &[ViewState],
    ) -> Result<(Targets, colour::Colours), HandlerError> {
        let views: Vec<_> = views.iter().collect();
        let (elements, mapped, document) = self.whole(active, ctx, None, &views)?;
        let mut hidden = views.iter().map(|v| document.hidden(v));
        let first = hidden.next().unwrap_or_default();
        if hidden.any(|other| other != first) {
            return Err(invalid("the views hide different elements").into());
        }
        Ok((shown(elements, &first, ctx)?, mapped.colours))
    }

    /// The scene of a revision as `view` shows it, and what the frame says about it.
    fn draw(
        &self,
        active: &dyn StateView,
        ctx: &HandlerCtx,
        source: Option<Digest>,
        view: &ViewState,
    ) -> Result<(Scene, display::Extras), HandlerError> {
        let (targets, mapped, hidden) = self.targets(active, ctx, source, view)?;
        let (mut working, table) = scene(&targets, &mapped.colours)?;
        // A field that is not drawn on its element has no key either.
        let count = |id: &Uuid| mapped.colours.get(id).map(|c| c.len() as u64);
        let drawn =
            |f: &MappedField| targets.get(&f.element).is_none_or(|t| Some(samples(&t.geometry)) == count(&f.element));
        let mut fields: Vec<_> = mapped.fields.iter().filter(|f| drawn(f)).cloned().collect();
        for field in &mut fields {
            if let Some(target) = targets.get(&field.element) {
                extreme::place(field, &target.geometry);
            }
        }
        // Lines belong to colours that are seen, on an opaque body: the key names both.
        let is_seen = |n: &&nominal::Nominal| {
            fields.iter().any(|f| f.field == n.field)
                && opacity(view, n.element) == 1.
                && working.meshes.iter().any(|m| m.entity == n.element)
        };
        let lines = mapped.nominal.iter().filter(is_seen).map(|n| self.nominal.lines(n, ctx));
        let lines: Vec<Option<NominalLines>> = lines.collect::<Result<_, _>>()?;
        working.lines = lines.into_iter().flatten().collect();
        let made = mapped.made.clone().into();
        let (fits, files, reports) = (mapped.fits.into(), mapped.files.into(), mapped.reports.into());
        let facings = targets.iter().filter_map(|(id, t)| {
            let GeometryElement::PointCloud(cloud) = &t.geometry else { return None };
            let normals: Option<Vec<_>> = (0..cloud.len()).map(|i| cloud.attributes().normal_at(i)).collect();
            Some((*id, normals?))
        });
        let facings = Arc::new(facings.collect());
        Ok((
            working,
            display::Extras {
                table,
                fields: fields.into(),
                hidden: hidden.into(),
                made,
                fits,
                files,
                reports,
                facings,
                units: Arc::new(mapped.units),
                saved: mapped.saved,
            },
        ))
    }
}
/// The results that cannot be read, with the reason.
type Unread = BTreeMap<Uuid, String>;

/// Why a change of a view cannot use something, if it uses a result of `unread`: it names that, or it writes down what a
/// query finds. The visibility keeps a query as it is.
fn uses<'a>(tool: &str, params: &CValue, unread: &'a Unread) -> Option<&'a str> {
    let CValue::Obj(args) = params else { return None };
    if tool == "view_set_transparency" && args.contains_key("query") {
        return unread.values().next().map(String::as_str);
    }
    let Some(CValue::Arr(entities)) = args.get("entities") else { return None };
    let named = |id: &CValue| if let CValue::Str(id) = id { unread.get(&Uuid::parse(id).ok()?) } else { None };
    entities.iter().find_map(named).map(String::as_str)
}
impl Interactive {
    /// Runs a command that changes one view, and gives the members of its result.
    fn edit(
        &self,
        state: &dyn StateView,
        c: &HandlerCtx,
        (store, viewport, heads): (&Store, &str, &multi::Branches),
        next: &mut ViewState,
        params: &CValue,
    ) -> Result<BTreeMap<String, CValue>, HandlerError> {
        let fault = |e: &dyn std::fmt::Display| invalid(&e.to_string());
        let number = |n: u32| CValue::Num(f64::from(n));
        if self.tool == "view_set_clip" {
            let id = clip::set_clip(next, params).map_err(|e| fault(&e))?;
            return Ok(id.map(|id| ("clip_id".to_string(), number(id))).into_iter().collect());
        }
        // What the call adds may ask for more of the document than the view does so far: a view
        // with its query, applied to no document, says what to read. A fault shows again below.
        let mut asked = next.clone();
        if self.tool == "view_set_visibility" {
            let _ = visib::cmd::set_visibility(&mut asked, &[], params);
        } else if let CValue::Obj(args) = params {
            let query = args.get("query").and_then(|v| if let CValue::Str(t) = v { Some(t) } else { None });
            if let Some(Ok(query)) = query.map(|t| EntityQuery::parse(t)) {
                asked.filters = vec![ExplorerFilter { id: 1, query, action: FilterAction::Hide }];
            }
        }
        let source = self.source(store, viewport, heads)?;
        let (_, _, document, unread) = self.read(state, c, source, &[&*next, &asked])?;
        if let Some(why) = uses(&self.tool, params, &unread) {
            crate::observe::cannot_read(why);
        }
        if self.tool == "view_set_transparency" {
            transp::set_transparency(next, &document.facts(), params).map_err(|e| fault(&e))?;
            return Ok(BTreeMap::new());
        }
        let done = visib::cmd::set_visibility(next, &document.facts(), params).map_err(|e| fault(&e))?;
        let mut out: BTreeMap<_, _> = done.id.map(|id| ("id".to_string(), number(id))).into_iter().collect();
        out.insert("visible_count".into(), CValue::Num(document.visible_count(next) as f64));
        Ok(out)
    }
}
impl Handler for Interactive {
    fn run(&self, state: &dyn StateView, p: &ValidParams, c: &HandlerCtx) -> Result<Vec<Event>, HandlerError> {
        self.run_with_result(state, p, c).map(|(events, _)| events)
    }
    fn run_with_result(
        &self,
        state: &dyn StateView,
        p: &ValidParams,
        c: &HandlerCtx,
    ) -> Result<(Vec<Event>, Option<CValue>), HandlerError> {
        if c.cancel().is_cancelled() {
            return Err(HandlerError::Cancelled);
        }
        let mut store = snapshot(state, &self.initial)?;
        let branches = self.branches.branches()?;
        let heads: multi::Branches = branches.list().into_iter().map(|b| (b.name.to_string(), b.head)).collect();
        match self.tool.as_str() {
            "view_set_viewports" => {
                let result =
                    multi::set_viewports(&mut store, p.value(), &heads).map_err(|e| invalid(&format!("{e:?}")))?;
                let event = interaction::layout_event(&store)?;
                Ok((vec![event], Some(result)))
            }
            "view_set_visibility" | "view_set_transparency" | "view_set_clip" => {
                let CValue::Obj(args) = p.value() else { return Err(invalid("InvalidParams").into()) };
                let Some(CValue::Str(viewport)) = args.get("viewport") else {
                    return Err(invalid("UnknownViewport").into());
                };
                let view = store.viewports.get(viewport).ok_or_else(|| invalid("UnknownViewport"))?;
                let mut next = view.clone();
                let mut result = self.edit(state, c, (&store, viewport, &heads), &mut next, p.value())?;
                store.viewports.insert(viewport.clone(), next);
                let (event, digest) = edit::state_event(&store, viewport)?;
                result.insert("view_state_digest".into(), CValue::Str(digest.as_str().into()));
                Ok((vec![event], Some(CValue::Obj(result))))
            }
            "view_highlight" => {
                let CValue::Obj(args) = p.value() else { return Err(invalid("InvalidParams").into()) };
                let Some(CValue::Str(viewport)) = args.get("viewport") else {
                    return Err(invalid("UnknownViewport").into());
                };
                let source = self.source(&store, viewport, &heads)?;
                let view = store.viewports.get(viewport).cloned().ok_or_else(|| invalid("UnknownViewport"))?;
                let drawn = (source.unwrap_or_else(|| Digest::from_bytes(state.head().0)), view.clone());
                let (working, extras) = match self.displays.drawn(self.namespace, viewport, &drawn) {
                    Some(same) => same,
                    None => self.draw(state, c, source, &view)?,
                };
                let mut session = interaction::Session { store, heads, working, ..Default::default() };
                let mut names = BTreeSet::new();
                if let Some(CValue::Arr(rows)) = args.get("ghosts") {
                    for row in rows {
                        let CValue::Obj(o) = row else { return Err(invalid("InvalidParams").into()) };
                        let Some(CValue::Str(name)) = o.get("branch") else {
                            return Err(invalid("UnknownBranch").into());
                        };
                        names.insert(name.as_str());
                    }
                }
                if args.contains_key("ghost") {
                    let branch = c.review_branch().ok_or_else(|| invalid("UnknownBranch"))?;
                    session.active_branches.insert(c.principal().id().as_str().into(), branch.to_owned());
                    names.insert(branch);
                }
                for name in names {
                    let head = session.heads.get(name).copied().ok_or_else(|| invalid("UnknownBranch"))?;
                    let (targets, colours, _) = self.targets(state, c, Some(head), &view)?;
                    let (branch, _) = scene(&targets, &colours.colours)?;
                    session.branches.insert(name.to_owned(), branch);
                }
                let result = self.displays.publish((self.namespace, viewport), drawn, session, extras, p.value(), c)?;
                // It is on the screen, so a late cancellation does not say otherwise.
                c.acted_outside();
                Ok((vec![], Some(result)))
            }
            "view_get_readout" => {
                let CValue::Obj(args) = p.value() else { return Err(invalid("InvalidParams").into()) };
                let session = self.last_place(state, c, args)?;
                let value = session.invoke_mcp(&self.tool, p.value()).map_err(|e| invalid(&format!("{e:?}")))?;
                Ok((vec![], Some(value)))
            }
            _ => {
                let (id, view) = view_state(&store, p.value())?;
                let source = self.source(&store, &id, &heads)?;
                let (targets, colours, _) = self.targets(state, c, source, &view)?;
                let mut session = fid_pick::Session { targets, ..Default::default() };
                if self.tool == "view_pick_point" {
                    let (scene, table) = scene(&session.targets, &colours.colours)?;
                    let size = [view.viewport.width_px, view.viewport.height_px];
                    let frame = render_offscreen(&scene, &view, size, Options::default())
                        .map_err(|_| invalid("RenderUnavailable"))?;
                    session.frames.insert(id, Frame::capture(view, frame, table).map_err(|_| invalid("StaleFrame"))?);
                } else {
                    session.saved_views.insert(id, view);
                }
                let value = session.invoke_mcp(&self.tool, p.value()).map_err(|e| invalid(&format!("{e:?}")))?;
                Ok((vec![], Some(value)))
            }
        }
    }
}
fn install(set: &mut HandlerSet, parts: &ProjectParts, defs: Vec<fid_registry::CommandDef>) -> Result<(), BusError> {
    let poses = Arc::new(Poses::of(parts));
    let (nominal, imported) = (Arc::default(), Arc::default());
    for def in defs {
        let tool = def.id.to_string().replace('.', "_");
        let interactive = Interactive {
            nominal: Arc::clone(&nominal),
            imported: Arc::clone(&imported),
            ..Interactive::new(parts, tool, Arc::clone(&poses))
        };
        set.register(def, Box::new(interactive))?;
    }
    Ok(())
}
pub(super) fn views(set: &mut HandlerSet, parts: &ProjectParts) -> Result<(), BusError> {
    install(set, parts, interaction::command_defs().map_err(|_| invalid("ViewportSchema"))?)?;
    install(set, parts, edit::command_defs().map_err(|_| invalid("ViewportSchema"))?)
}
pub(crate) fn picks(set: &mut HandlerSet, parts: &ProjectParts) -> Result<(), BusError> {
    install(set, parts, fid_pick::command_defs().map_err(|_| invalid("PickSchema"))?)
}
