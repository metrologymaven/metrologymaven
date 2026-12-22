//! Resolve each viewport at its bound journal head. R1 picking uses a fresh
//! ID table and frame so neither undo nor an earlier view can leave stale IDs.
use super::*;
use fid_geo_cmd::{geometry::bus::GeometryHost, TreeEntry};
use fid_geo_types::GeometryElement;
use fid_journal_cmd::BranchSource;
use fid_pick::{Frame, Target, Targets};
use fid_render::{
    headless::{render_offscreen, Options},
    scene::idtab::{IdTable, Identity},
};
use fid_scan_cmd::Element;
use fid_view::{
    draw::{Mesh, MeshDisplayMode, Scene, Sprite, Triangle, Vertex},
    interaction, multi,
    state::ViewState,
};
use std::{collections::BTreeMap, sync::Mutex, time::Instant};

mod display;
mod points;
pub use display::{DisplayFrame, Displays};

struct Interactive {
    tool: String,
    initial: Arc<Store>,
    displays: Displays,
    namespace: Uuid,
    revisions: Option<Arc<dyn crate::RevisionSource>>,
    branches: Arc<dyn BranchSource>,
    geometry: Arc<dyn GeometryHost>,
    scan: Option<Arc<crate::scan::Host>>,
}
fn view_state(store: &Store, p: &CValue) -> Result<(String, ViewState), BusError> {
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

fn scene(targets: &Targets) -> Result<(Scene, IdTable), BusError> {
    let mut table = IdTable::new();
    let mut scene = Scene::default();
    for (&entity, t) in targets {
        let rid = table.register(Some(Identity::Entity(entity))).map_err(|_| invalid("TooManyEntities"))?.get();
        let colour = [0.3, 0.65, 0.9];
        let point = |i: u64, position: Option<[f64; 3]>| -> Result<Sprite, BusError> {
            Ok(Sprite {
                id: [rid, u32::try_from(i).map_err(|_| invalid("TooManyPoints"))?],
                position: position.ok_or_else(|| invalid("InvalidGeometry"))?,
                colour,
                size_px: 5,
            })
        };
        match &t.geometry {
            GeometryElement::Mesh(m) => {
                let vertices = (0..m.vertex_count())
                    .map(|i| m.vertex(i).map(|p| Vertex::at(p, [0., 0., 1.])).ok_or_else(|| invalid("InvalidGeometry")))
                    .collect::<Result<_, _>>()?;
                let mut triangles = vec![];
                for (i, c) in m.triangles().enumerate() {
                    let narrow = |n: u64| u32::try_from(n).map_err(|_| invalid("MeshTooLarge"));
                    triangles.push(Triangle {
                        corners: [narrow(c[0])?, narrow(c[1])?, narrow(c[2])?],
                        id: [rid, narrow(i as u64)?],
                        colour,
                    });
                }
                scene.meshes.push(Mesh {
                    entity,
                    vertices,
                    triangles,
                    mode: MeshDisplayMode::Shaded,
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
impl Interactive {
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

    fn targets(
        &self,
        active: &dyn StateView,
        ctx: &HandlerCtx,
        source: Option<Digest>,
    ) -> Result<Targets, HandlerError> {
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
        if let Some(host) = &self.scan {
            let snapshot = host.snapshot(state, ctx.cancel())?;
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
        points::read(state, self.namespace, ctx, &mut elements)?;
        let mut targets = Targets::new();
        for (id, element) in elements {
            if ctx.cancel().is_cancelled() {
                return Err(HandlerError::Cancelled);
            }
            targets.insert(id, Target::new(element, false).map_err(|_| invalid("InvalidGeometry"))?);
        }
        Ok(targets)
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
            "view_highlight" => {
                let CValue::Obj(args) = p.value() else { return Err(invalid("InvalidParams").into()) };
                let Some(CValue::Str(viewport)) = args.get("viewport") else {
                    return Err(invalid("UnknownViewport").into());
                };
                let source = self.source(&store, viewport, &heads)?;
                let (working, table) = scene(&self.targets(state, c, source)?)?;
                let mut session = interaction::Session { store, heads, working, ..Default::default() };
                let mut names = std::collections::BTreeSet::new();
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
                    let (branch, _) = scene(&self.targets(state, c, Some(head))?)?;
                    session.branches.insert(name.to_owned(), branch);
                }
                let result = self.displays.publish(self.namespace, viewport, session, table, p.value(), c)?;
                // It is on the screen, so a late cancellation does not say otherwise.
                c.acted_outside();
                Ok((vec![], Some(result)))
            }
            _ => {
                let (id, view) = view_state(&store, p.value())?;
                let source = self.source(&store, &id, &heads)?;
                let mut session = fid_pick::Session { targets: self.targets(state, c, source)?, ..Default::default() };
                if self.tool == "view_pick_point" {
                    let (scene, table) = scene(&session.targets)?;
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
    for def in defs {
        let tool = def.id.to_string().replace('.', "_");
        set.register(
            def,
            Box::new(Interactive {
                tool,
                initial: parts.free.viewport.clone(),
                namespace: parts.namespace,
                displays: parts.free.displays.clone(),
                revisions: parts.revisions.clone(),
                branches: parts.branches.clone(),
                geometry: parts.geometry.clone(),
                scan: parts.scan.clone(),
            }),
        )?;
    }
    Ok(())
}
pub(super) fn views(set: &mut HandlerSet, parts: &ProjectParts) -> Result<(), BusError> {
    install(set, parts, interaction::command_defs().map_err(|_| invalid("ViewportSchema"))?)
}
pub(crate) fn picks(set: &mut HandlerSet, parts: &ProjectParts) -> Result<(), BusError> {
    install(set, parts, fid_pick::command_defs().map_err(|_| invalid("PickSchema"))?)
}
