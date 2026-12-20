//! Project each read from the active journal head. R1 picking uses a fresh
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

/// The shell reads the volatile highlight session for the opened namespace.
#[derive(Clone, Default)]
pub struct Displays(Arc<Mutex<BTreeMap<Uuid, interaction::Shared>>>);
impl std::fmt::Debug for Displays {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Displays")
    }
}
impl Displays {
    pub fn session(&self, namespace: Uuid) -> Result<interaction::Shared, BusError> {
        Ok(self.0.lock().map_err(|_| invalid("ViewportUnavailable"))?.entry(namespace).or_default().clone())
    }
}
struct Interactive {
    tool: String,
    initial: Arc<Store>,
    session: interaction::Shared,
    branches: Arc<dyn BranchSource>,
    geometry: Arc<dyn GeometryHost>,
    scan: Option<Arc<crate::scan::Host>>,
    start: Instant,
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
    fn targets(&self, state: &dyn StateView, ctx: &HandlerCtx) -> Result<Targets, HandlerError> {
        let mut elements = BTreeMap::new();
        let geometry = self.geometry.snapshot(state)?;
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
                    Element::Cloud(c) => GeometryElement::PointCloud(c.data),
                    Element::Mesh(m) => GeometryElement::Mesh(*m),
                    Element::DerivedMesh(m) => GeometryElement::Mesh(m.mesh().clone()),
                    _ => continue,
                };
                elements.insert(id, element);
            }
        }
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
        match self.tool.as_str() {
            "view_set_viewports" => {
                let branches = self.branches.branches()?;
                let heads = branches.list().into_iter().map(|b| (b.name.to_string(), b.head)).collect();
                let result =
                    multi::set_viewports(&mut store, p.value(), &heads).map_err(|e| invalid(&format!("{e:?}")))?;
                let event = interaction::layout_event(&store)?;
                Ok((vec![event], Some(result)))
            }
            "view_highlight" => {
                let (working, _) = scene(&self.targets(state, c)?)?;
                let mut session = self.session.lock().map_err(|_| invalid("ViewportUnavailable"))?;
                let removed: Vec<_> =
                    session.store.viewports.keys().filter(|key| !store.viewports.contains_key(*key)).cloned().collect();
                for key in removed {
                    session.highlights.close(&key);
                }
                session.store = store;
                session.working = working;
                let who = c.principal();
                let actor = fid_view::camera::PrincipalKind::parse(who.kind().as_str())
                    .ok_or_else(|| invalid("UnknownPrincipal"))?;
                let result =
                    session.invoke_mcp(&self.tool, p.value(), actor, who.id().as_str(), self.start.elapsed())?;
                Ok((vec![], Some(result)))
            }
            _ => {
                let (id, view) = view_state(&store, p.value())?;
                let mut session = fid_pick::Session { targets: self.targets(state, c)?, ..Default::default() };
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
    let session = parts.free.displays.session(parts.namespace)?;
    let start = Instant::now();
    for def in defs {
        let tool = def.id.to_string().replace('.', "_");
        set.register(
            def,
            Box::new(Interactive {
                tool,
                initial: parts.free.viewport.clone(),
                session: session.clone(),
                branches: parts.branches.clone(),
                geometry: parts.geometry.clone(),
                scan: parts.scan.clone(),
                start,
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
