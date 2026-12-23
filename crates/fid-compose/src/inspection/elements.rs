//! The elements of a project as the alignment solvers take them: point sets, imported and derived
//! scans, meshes, CAD bodies and features.
//!
//! What an element is now comes from its slot in the active stage; what it was when a command ran comes
//! from the digest the command recorded. Scans and CAD that the host opened, and what the scan commands
//! made of them, never change under one ID, so their digest is only checked.

use super::{text, V};
use crate::{
    assets::{self, Asset, Reference},
    sources::ProjectParts,
    TreeSnapshot,
};
use fid_align::{
    library::{Selector, ELEMENT_PARAMS},
    rps_run::{CadSource, Cloud, Feature, Sources, Surface},
    workspace::{MeasuredCloud, Workspace},
    ElementLookup,
};
use fid_bus::{
    error::{BusError, Detail, InternalReason, NotFoundReason, PreconditionReason, ValidationReason},
    handler::{EntityId, HandlerCtx, HandlerError, StateView},
};
use fid_fit::contract::FittedFeature;
use fid_fit_cmd::FEATURE_VALUE_KIND;
use fid_geo_cmd::{
    cad_topo::load_body,
    document::frames,
    geometry::bus::GeometryHost,
    given::{points_of, POINT_SET_VALUE_KIND},
    TreeEntry,
};
use fid_geo_frame::FrameId;
use fid_geo_index::PrimitiveBvh;
use fid_geo_types::{FrameRef, GeometryElement, Mesh, PointSet};
use fid_project::{Tree, Uuid};
use fid_scan_cmd::Element;
use fid_types::Digest;
use std::sync::Arc;

/// The parameters with a list of element names.
const LISTS: [&str; 3] = ["add", "members", "remove"];

pub(super) struct Elements {
    tree: Option<TreeSnapshot>,
    scan: Option<Arc<crate::scan::Host>>,
    geometry: Arc<dyn GeometryHost>,
}

/// One element, decoded.
enum Loaded {
    Points(PointSet),
    Mesh(Mesh),
    /// An imported mesh, searchable already.
    Surface(Arc<Surface>),
    Feature(FittedFeature, Option<f64>),
    Cad(Box<fid_geo_cad::Body>, FrameRef),
}

/// `code`, what it is about, and the words of the alignment commands for it.
fn worded(code: &str, about: &str) -> String {
    let parts = [Some(code), Some(about).filter(|a| !a.is_empty()), fid_align::words::words(code)];
    parts.into_iter().flatten().collect::<Vec<_>>().join(": ")
}

fn broken(why: &str) -> BusError {
    BusError::Internal(InternalReason::InvariantViolated, Detail::new(why))
}
fn unknown(key: &str) -> BusError {
    BusError::NotFound(NotFoundReason::UnknownEntity, Detail::new(&worded("element_not_found", key)))
}

/// How far the points of a fit reach from the place of the feature.
fn extent(feature: &FittedFeature, points: &PointSet) -> Option<f64> {
    let (FittedFeature::Plane { p, .. }
    | FittedFeature::Line3 { p, .. }
    | FittedFeature::Cylinder { p, .. }
    | FittedFeature::Cone { apex: p, .. }) = feature
    else {
        return None;
    };
    let mut reach = 0.0f64;
    for q in (0..points.len()).filter_map(|i| points.point(i)) {
        let d = fid_num::red::norm2(&[q[0] - p[0], q[1] - p[1], q[2] - p[2]]).ok()?;
        reach = fid_num::f::total_max(reach, d).ok()?;
    }
    (reach > 0.0).then_some(reach)
}

/// The value the project keeps under `digest`.
fn value(view: &dyn StateView, digest: &Digest) -> Result<Option<Loaded>, BusError> {
    let Some(entity) = view.entity(&EntityId::new(digest.as_str())?) else { return Ok(None) };
    Ok(match entity.kind {
        POINT_SET_VALUE_KIND => {
            let rows = points_of(entity.body).map_err(|_| broken("point set"))?;
            let frame = text(entity.body, "frame").and_then(|s| Uuid::parse(s).ok());
            let frame = FrameRef::from_bytes(*frame.ok_or_else(|| broken("point set frame"))?.as_bytes());
            Some(Loaded::Points(PointSet::from_points(frame, &rows).map_err(|_| broken("point set"))?))
        }
        FEATURE_VALUE_KIND => {
            let V::Obj(o) = entity.body else { return Err(broken("feature")) };
            let feature = fid_fit_cmd::shape::feature_of(o.get("feature")).map_err(|_| broken("feature"))?;
            // A fit names the points it was made from; a constructed feature has none.
            let points = o.get("input").and_then(|i| text(i, "digest")).and_then(|d| Digest::parse(d).ok());
            let points = points.map(|d| value(view, &d)).transpose()?.flatten();
            let extent = match points {
                Some(Loaded::Points(points)) => extent(&feature, &points),
                _ => None,
            };
            Some(Loaded::Feature(feature, extent))
        }
        crate::scan_mesh::VALUE_KIND => Some(Loaded::Mesh(crate::scan_mesh::decode(entity.body)?)),
        _ => None,
    })
}

fn current(tree: &Tree, id: &Uuid) -> Option<Digest> {
    let slot = tree.element(id)?.slots().get(&tree.active_stage())?;
    if slot.state.as_str() == "current" {
        slot.digest
    } else {
        None
    }
}

/// What a scan element is to an alignment or a program.
fn scanned(element: &Element, derived: impl FnOnce() -> Result<Mesh, BusError>) -> Result<Option<Loaded>, BusError> {
    Ok(Some(match element {
        Element::Cloud(c) => {
            let points = PointSet::new(c.data.frame(), c.data.buffer().clone(), c.data.attributes().clone());
            Loaded::Points(points.map_err(|_| broken("cloud"))?)
        }
        Element::Mesh(m) => Loaded::Mesh((**m).clone()),
        Element::DerivedMesh(_) => Loaded::Mesh(derived()?),
        Element::Cad { body, frame } => Loaded::Cad(body.clone(), *frame),
        Element::Alignment { .. }
        | Element::Field { .. }
        | Element::Section(_)
        | Element::SectionComparison { .. }
        | Element::Slice(_)
        | Element::Thickness { .. }
        | Element::Record(_)
        | Element::Region(_) => return Ok(None),
    }))
}

impl Elements {
    pub(super) fn of(parts: &ProjectParts) -> Self {
        Self { tree: parts.tree.clone(), scan: parts.scan.clone(), geometry: Arc::clone(&parts.geometry) }
    }

    fn tree(&self, view: &dyn StateView) -> Result<Arc<fid_project_cmd::tree::TreeState>, BusError> {
        self.tree.as_ref().ok_or_else(|| broken("no element tree"))?(view)
    }

    /// Refuses a name that another frame of the project has, of the alignments (`aligned`) or of the geometry, and one
    /// that no frame can have.
    pub(super) fn free_for_a_frame(
        &self,
        view: &dyn StateView,
        name: &str,
        mut aligned: impl Iterator<Item = (Uuid, String)>,
    ) -> Result<(), BusError> {
        let no = |why: &str| Err(BusError::Precondition(PreconditionReason::False, Detail::new(why)));
        if !frames::is_a_name(name) {
            return no(
                "bad_frame_name: a frame name is not empty, not `world`, not an ID, has no control characters and \
                       is in Unicode form NFC",
            );
        }
        let geometry = self.geometry.snapshot(view)?;
        let own = geometry.frames.frames().find(|f| frames::same(name, &f.name));
        let there = own.map(|f| Uuid::from_bytes(f.id.to_bytes()));
        let there = there.or_else(|| aligned.find(|(_, other)| frames::same(name, other)).map(|(id, _)| id));
        match there {
            Some(id) => no(&format!("frame_name_exists: the frame {id} has this name")),
            None => Ok(()),
        }
    }

    /// Imported geometry, whose payload is in the project store. It is the same in every stage.
    fn imported(&self, view: &dyn StateView, ctx: &HandlerCtx, id: &Uuid) -> Result<Option<Loaded>, BusError> {
        let Some(found) = assets::reference(view, id, None)? else { return Ok(None) };
        self.load_stored(view, ctx, &found).map(Some)
    }

    fn load_stored(&self, view: &dyn StateView, ctx: &HandlerCtx, found: &Reference) -> Result<Loaded, BusError> {
        let store = self.scan.as_ref().ok_or_else(|| broken("no project store"))?.assets();
        Ok(match store.load(view, found, ctx.cancel())? {
            Asset::Mesh(_) => Loaded::Surface(store.surface(view, found, ctx.cancel())?),
            Asset::Cloud(c) => {
                let points = PointSet::new(c.frame(), c.buffer().clone(), c.attributes().clone());
                Loaded::Points(points.map_err(|_| broken("cloud"))?)
            }
            Asset::Cad(body) => Loaded::Cad(Box::new((*body).clone()), assets::WORLD),
        })
    }

    /// The digest of what an element is now, `None` when it is gone from the active stage.
    pub(super) fn digest(&self, view: &dyn StateView, id: &Uuid, host: &Sources) -> Option<Digest> {
        let tree = self.tree(view).ok()?;
        if tree.tree().element(id).is_some() {
            return current(tree.tree(), id);
        }
        host.digest_of(id).or_else(|| self.outside(view, None, id).ok().flatten().map(|(digest, _)| digest))
    }

    /// Whether an element still has the content that `r` names: one of the tree in any stage that is not removed.
    pub(super) fn holds(&self, view: &dyn StateView, r: &fid_align::ElementRef, host: &Sources) -> bool {
        let Ok(tree) = self.tree(view) else { return false };
        let Some(element) = tree.tree().element(&r.id) else {
            return self.digest(view, &r.id, host) == Some(r.digest);
        };
        let live = tree.tree().live_stages();
        let same = |slot: &fid_project::Slot| slot.state.as_str() == "current" && slot.digest == Some(r.digest);
        element.slots().iter().any(|(stage, slot)| live.contains(stage) && same(slot))
    }

    /// A scan, a mesh or a body that is not in the element tree.
    fn outside(
        &self,
        view: &dyn StateView,
        ctx: Option<&HandlerCtx>,
        id: &Uuid,
    ) -> Result<Option<(Digest, Loaded)>, HandlerError> {
        let geometry = self.geometry.snapshot(view)?;
        if let Some(TreeEntry::Geometry(entry)) = geometry.tree.get(id) {
            let digest = |e: &GeometryElement| -> Digest { fid_geo_types::digest(e).into() };
            return Ok(Some(match &entry.element {
                e @ GeometryElement::PointSet(p) => (digest(e), Loaded::Points(p.clone())),
                e @ GeometryElement::PointCloud(c) => {
                    let points = PointSet::new(c.frame(), c.buffer().clone(), c.attributes().clone());
                    (digest(e), Loaded::Points(points.map_err(|_| broken("cloud"))?))
                }
                e @ GeometryElement::Mesh(m) => (digest(e), Loaded::Mesh(m.clone())),
                GeometryElement::CadBody(_) => {
                    let (reference, body) = load_body(&geometry.tree, geometry.source.as_ref(), *id).map_err(|e| {
                        BusError::Precondition(PreconditionReason::False, Detail::new(&worded(e.code, "")))
                    })?;
                    (fid_geo_cad::body_digest(&body), Loaded::Cad(Box::new(body), reference.frame()))
                }
            }));
        }
        let Some(scan) = &self.scan else { return Ok(None) };
        let idle = fid_bus::handler::CancelToken::never();
        let snapshot = scan.snapshot_for_some(view, ctx.map_or(&idle, HandlerCtx::cancel))?;
        if let Some(why) = snapshot.unread.get(id) {
            crate::observe::cannot_read(why);
            return Err(BusError::Precondition(PreconditionReason::False, Detail::new(why)).into());
        }
        let Some(element) = snapshot.project.elements.get(id) else { return Ok(None) };
        let loaded = scanned(element, || {
            let mesh = snapshot.project.mesh(*id).map_err(|_| broken("derived mesh"))?;
            Ok(mesh.mesh().clone())
        })?;
        Ok(loaded.map(|loaded| (element.digest(), loaded)))
    }

    /// The digest of one content that a deleted result of a scan command had.
    fn buried_as(&self, view: &dyn StateView, ctx: &HandlerCtx, id: &Uuid) -> Result<Option<Digest>, HandlerError> {
        let Some(scan) = self.scan.as_ref() else { return Ok(None) };
        let snapshot = scan.snapshot(view, ctx.cancel())?;
        Ok(snapshot.buried.keys().find(|(buried, _)| buried == id).map(|(_, digest)| *digest))
    }

    /// A result of a scan command that was deleted, with the content it had.
    fn buried(
        &self,
        view: &dyn StateView,
        ctx: &HandlerCtx,
        key: (Uuid, Digest),
    ) -> Result<Option<(Digest, Loaded)>, HandlerError> {
        let deleted = view.project_events().iter().any(|(_, e)| e.type_id().as_str() == fid_project::ELEMENTS_DELETED);
        let Some(scan) = self.scan.as_ref().filter(|_| deleted) else { return Ok(None) };
        let snapshot = scan.snapshot(view, ctx.cancel())?;
        let Some(element) = snapshot.buried.get(&key) else { return Ok(None) };
        let loaded = scanned(element, || match element {
            Element::DerivedMesh(m) => Ok(m.mesh().clone()),
            _ => Err(broken("derived mesh")),
        })?;
        Ok(loaded.map(|loaded| (key.1, loaded)))
    }

    /// Adds `id` to `sources`, as it is now or as it was with the digest `at`.
    fn load(
        &self,
        view: &dyn StateView,
        ctx: &HandlerCtx,
        id: Uuid,
        at: Option<Digest>,
        sources: &mut Sources,
    ) -> Result<(), HandlerError> {
        if let Some(held) = sources.digest_of(&id) {
            return match at {
                Some(at) if at != held => Err(broken("a recorded input differs from the one the host supplies").into()),
                _ => Ok(()),
            };
        }
        let tree = self.tree(view)?;
        let (digest, loaded) = if let Some(element) = tree.tree().element(&id) {
            let digest = at.or_else(|| current(tree.tree(), &id)).ok_or_else(|| {
                let why = format!("element {id} has no current value in the active stage; run what makes it again, or choose another element");
                BusError::Precondition(PreconditionReason::False, Detail::new(&why))
            })?;
            let why = || {
                let why = worded("element_unsupported", &format!("{id} is of type {}", element.type_id()));
                BusError::Precondition(PreconditionReason::False, Detail::new(&why))
            };
            let loaded = match self.imported(view, ctx, &id)? {
                Some(loaded) => Some(loaded),
                None => value(view, &digest)?,
            };
            (digest, loaded.ok_or_else(why)?)
        } else if let (Some(at), Some(gone)) = (at, tree.tree().deleted().get(&id)) {
            // An entry from before the deletion has its input as it was then.
            let gone = gone.element();
            let loaded = match assets::reference_as(view, gone.type_id(), gone.body(), at)? {
                Some(found) => Some(self.load_stored(view, ctx, &found)?),
                None => value(view, &at)?,
            };
            (at, loaded.ok_or_else(|| broken("the value of a deleted element"))?)
        } else if let Some(buried) = at.map(|at| self.buried(view, ctx, (id, at))).transpose()?.flatten() {
            buried
        } else {
            let found = self.outside(view, Some(ctx), &id)?.ok_or_else(|| unknown(&id.to_string()))?;
            if at.is_some_and(|at| at != found.0) {
                return Err(broken("a recorded input differs from the one the host supplies").into());
            }
            found
        };
        let surfaces = sources.surfaces.get_or_insert_default();
        match loaded {
            Loaded::Points(points) => {
                sources.points.insert(id, Arc::new(Cloud { digest, points }));
            }
            Loaded::Mesh(mesh) => {
                let all: Vec<u64> = (0..mesh.triangle_count()).collect();
                let bvh = PrimitiveBvh::build(&mesh, &all, 1).map_err(|_| {
                    BusError::Precondition(
                        PreconditionReason::False,
                        Detail::new(
                            "the mesh has no surface to search, because it has no usable triangle; import it again",
                        ),
                    )
                })?;
                let (frame, points) = (mesh.frame(), mesh.vertices_to_point_set());
                sources.points.insert(id, Arc::new(Cloud { digest, points }));
                surfaces.insert(id, Arc::new(Surface { digest, mesh, bvh, frame }));
            }
            Loaded::Surface(surface) => {
                let points = surface.mesh.vertices_to_point_set();
                sources.points.insert(id, Arc::new(Cloud { digest, points }));
                surfaces.insert(id, surface);
            }
            Loaded::Feature(feature, extent) => {
                sources.features.insert(id, Feature { digest, feature, extent });
            }
            Loaded::Cad(body, frame) => {
                sources.bodies.insert(id, Arc::new(CadSource { digest, body, frame }));
            }
        }
        Ok(())
    }

    /// The elements of `[{"id", "digest"}]`, with the content they had then.
    pub(super) fn recorded(
        &self,
        view: &dyn StateView,
        ctx: &HandlerCtx,
        inputs: &V,
        host: &Sources,
    ) -> Result<Sources, HandlerError> {
        let V::Arr(inputs) = inputs else { return Err(broken("inputs of an alignment").into()) };
        let mut sources = host.clone();
        for input in inputs {
            let id = text(input, "id").and_then(|s| Uuid::parse(s).ok());
            let digest = text(input, "digest").and_then(|s| Digest::parse(s).ok());
            let (Some(id), Some(digest)) = (id, digest) else { return Err(broken("inputs of an alignment").into()) };
            self.load(view, ctx, id, Some(digest), &mut sources)?;
        }
        Ok(sources)
    }

    /// `params` with the ID of every element they name, whose content goes into `sources`.
    pub(super) fn resolve(
        &self,
        view: &dyn StateView,
        ctx: &HandlerCtx,
        params: &V,
        sources: &mut Sources,
    ) -> Result<V, HandlerError> {
        Ok(match params {
            V::Obj(o) => {
                let mut out = std::collections::BTreeMap::new();
                for (key, v) in o {
                    let v = match v {
                        V::Str(name) if ELEMENT_PARAMS.contains(&key.as_str()) => {
                            let id = self.named(view, name)?;
                            self.load(view, ctx, id, None, sources)?;
                            V::Str(id.to_string())
                        }
                        V::Arr(list) if LISTS.contains(&key.as_str()) => {
                            let id = |v: &V| match v {
                                V::Str(name) => Ok(V::Str(self.named(view, name)?.to_string())),
                                v => Ok(v.clone()),
                            };
                            V::Arr(list.iter().map(id).collect::<Result<_, BusError>>()?)
                        }
                        v => self.resolve(view, ctx, v, sources)?,
                    };
                    out.insert(key.clone(), v);
                }
                V::Obj(out)
            }
            V::Arr(items) => {
                V::Arr(items.iter().map(|v| self.resolve(view, ctx, v, sources)).collect::<Result<_, _>>()?)
            }
            other => other.clone(),
        })
    }

    /// The parameters of an edit of a group with the ID of every member that `remove` names. Whoever takes a
    /// member out means the one in the group, also if it has no value in the active stage any more.
    pub(super) fn members(&self, view: &dyn StateView, ws: &Workspace, params: &V) -> Result<Option<V>, BusError> {
        let V::Obj(o) = params else { return Ok(None) };
        let group = text(params, "group").and_then(|g| Uuid::parse(g).ok()).and_then(|g| ws.group(g));
        let (Some(group), Some(V::Arr(names))) = (group, o.get("remove")) else { return Ok(None) };
        let tree = self.tree(view)?;
        let id = |v: &V| {
            let V::Str(name) = v else { return Ok(v.clone()) };
            let called = |id: &&Uuid| tree.tree().element(id).is_some_and(|e| e.name().as_untrusted_str() == name);
            let mut found = group.members.iter().filter(called);
            match (Uuid::parse(name).is_ok(), found.next(), found.next()) {
                (true, ..) => Ok(v.clone()),
                (_, Some(id), None) => Ok(V::Str(id.to_string())),
                (_, None, _) => Err(unknown("no member of the group has this name")),
                _ => {
                    let why = "ambiguous_name: more than one member of the group has this name; give the ID, which \
                               `fid project list-elements` shows";
                    Err(BusError::Validation(ValidationReason::BadReference, Detail::new(why)))
                }
            }
        };
        let ids = V::Arr(names.iter().map(id).collect::<Result<_, _>>()?);
        let mut out = o.clone();
        out.insert("remove".to_owned(), ids);
        Ok(Some(V::Obj(out)))
    }

    /// The element with this ID or, when only one has it, with this name. A name means an element that has
    /// a value in the active stage: the one of another part, with the same name, is never meant.
    fn named(&self, view: &dyn StateView, name: &str) -> Result<Uuid, BusError> {
        if let Ok(id) = Uuid::parse(name) {
            return Ok(id);
        }
        let tree = self.tree(view)?;
        let all: Vec<Uuid> =
            tree.tree().elements().filter(|e| e.name().as_untrusted_str() == name).map(|e| e.id()).collect();
        let mut here = all.iter().filter(|id| current(tree.tree(), id).is_some());
        match (here.next(), here.next()) {
            (Some(id), None) => Ok(*id),
            (None, _) if all.is_empty() => Err(unknown("no element has this name")),
            (None, _) => {
                let why =
                    "element_not_current: an element has this name, but no current value in the active stage; run \
                           what makes it again";
                Err(BusError::Precondition(PreconditionReason::False, Detail::new(why)))
            }
            _ => {
                let why = "ambiguous_name: more than one element has this name; give the ID, which \
                           `fid project list-elements` shows";
                Err(BusError::Validation(ValidationReason::BadReference, Detail::new(why)))
            }
        }
    }

    /// The element whose points a feature was fitted to; `None` for anything that is no fit.
    pub(super) fn fitted_to(&self, view: &dyn StateView, r: &fid_align::ElementRef) -> Option<Uuid> {
        let entity = view.entity(&EntityId::new(r.digest.as_str()).ok()?)?;
        let V::Obj(o) = entity.body else { return None };
        if entity.kind != FEATURE_VALUE_KIND {
            return None;
        }
        o.get("input").and_then(|i| text(i, "element")).and_then(|s| Uuid::parse(s).ok())
    }

    /// How a definition finds `id` again: by name and type, or by its ID when it is not in the tree.
    pub(super) fn describe(&self, view: &dyn StateView, id: &Uuid) -> Option<Selector> {
        let tree = self.tree(view).ok()?;
        Some(match tree.tree().element(id) {
            Some(e) => Selector::Named { name: e.name().as_untrusted_str().into(), kind: e.type_id().into() },
            None => Selector::Id(*id),
        })
    }

    /// The elements that fit `selector` and have a value in the active stage.
    pub(super) fn fitting(&self, view: &dyn StateView, selector: &Selector, host: &Sources) -> Vec<Uuid> {
        match selector {
            Selector::Id(id) => self.digest(view, id, host).map(|_| *id).into_iter().collect(),
            Selector::Named { name, kind } => {
                let Ok(tree) = self.tree(view) else { return Vec::new() };
                let fits = |e: &&fid_project::Element| e.name().as_untrusted_str() == name && e.type_id() == kind;
                let elements = tree.tree().elements().filter(fits).map(|e| e.id());
                elements.filter(|id| current(tree.tree(), id).is_some()).collect()
            }
        }
    }

    /// The members a group command names, as measured clouds of the workspace.
    pub(super) fn clouds(
        &self,
        view: &dyn StateView,
        ctx: &HandlerCtx,
        params: &V,
        ws: &mut Workspace,
    ) -> Result<(), HandlerError> {
        let V::Obj(o) = params else { return Ok(()) };
        for v in LISTS.iter().filter_map(|k| o.get(*k)) {
            let V::Arr(list) = v else { continue };
            for id in list.iter().filter_map(|v| if let V::Str(s) = v { Uuid::parse(s).ok() } else { None }) {
                if ws.clouds.contains_key(&id) {
                    continue;
                }
                // Membership does not depend on the stage: any value of the element tells its frame.
                let tree = self.tree(view)?;
                let any = tree
                    .tree()
                    .element(&id)
                    .or_else(|| tree.tree().deleted().get(&id).map(|gone| gone.element()))
                    .and_then(|e| current(tree.tree(), &id).or_else(|| e.slots().values().find_map(|s| s.digest)));
                let mut sources = Sources::default();
                let any = match any {
                    None if self.digest(view, &id, &sources).is_none() => self.buried_as(view, ctx, &id)?,
                    any => any,
                };
                self.load(view, ctx, id, any, &mut sources)?;
                let Some(cloud) = sources.points.get(&id) else { continue };
                let points = (0..cloud.points.len()).filter_map(|i| cloud.points.point(i)).collect();
                ws.clouds
                    .insert(id, MeasuredCloud { frame: FrameId::from_bytes(cloud.points.frame().to_bytes()), points });
            }
        }
        Ok(())
    }
}
