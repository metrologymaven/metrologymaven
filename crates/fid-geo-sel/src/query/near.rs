//! Distance predicates for point and triangle selections (GEO.SEL.QUERY.NEAR).
//! Resolve once per predicate. A restricted target is filtered before searching,
//! since the nearest unrestricted primitive may be outside the selection.

use super::eval::tri_centroid;
use super::{format_entity_id, parse_entity_id, EvalError, NearEvaluator, NearPred, NearRef, TopologyId};
use crate::{apply_with_count, Domain, EntityId, IndexSet, IndexSetBuilder, Selection};
use core::sync::atomic::AtomicBool;
use fid_geo_cad::{Body, EntityIx, Label, TopologyId as CadId};
use fid_geo_dist::{
    project_batch, BatchConfig, BodyTarget, FaceSetTarget, MeshTarget, Projection, ProjectionOptions, ProjectionTarget,
    SignTarget, TriangleSubset,
};
use fid_geo_frame::Unit;
use fid_geo_index::{PointIndex, PrimitiveBvh};
use fid_geo_types::{GeometryElement, PointBuffer, PointSet};

/// Geometry and, for a CAD reference, the decoded body held by the caller.
#[derive(Clone, Copy)]
pub struct ResolvedTarget<'a> {
    pub element: &'a GeometryElement,
    pub body: Option<&'a Body>,
}

pub trait ElementResolver {
    fn element(&self, id: EntityId) -> Option<ResolvedTarget<'_>>;
    fn selection(&self, id: EntityId) -> Option<&Selection>;

    /// Override when document IDs and body IDs use different namespaces.
    fn face(&self, body: EntityId, id: &TopologyId) -> Option<(ResolvedTarget<'_>, CadId)> {
        let target = self.element(body)?;
        let cad = target.body?;
        let label = Label::new(id.as_str()).map(CadId::Imported);
        let uuid = parse_entity_id(id.as_str()).map(|v| CadId::Derived(v.to_bytes()));
        let exists = |key: &CadId| cad.lookup(key).is_some();
        let face = match (label.filter(exists), uuid.filter(exists)) {
            (Some(face), None) | (None, Some(face)) => face,
            _ => return None,
        };
        matches!(cad.lookup(&face), Some(EntityIx::Face(_))).then_some((target, face))
    }
}

pub struct NearEvaluatorImpl<'a> {
    pub resolver: &'a dyn ElementResolver,
}

fn missing(detail: String) -> EvalError {
    EvalError::UnresolvedReference { channel: None, index: None, detail }
}

fn invalid(e: impl core::fmt::Display) -> EvalError {
    EvalError::InvalidPredicate { detail: format!("near: {e}") }
}

fn mismatch(domain: Domain) -> EvalError {
    EvalError::DomainMismatch { predicate: "near", domain }
}

fn points(element: &GeometryElement, domain: Domain) -> Result<PointSet, EvalError> {
    let positions = match (element, domain) {
        (GeometryElement::Mesh(mesh), Domain::Triangles) => {
            let vertex = |i| mesh.vertex(i).ok_or_else(|| invalid("missing vertex"));
            mesh.triangles()
                .map(|[a, b, c]| Ok(tri_centroid(vertex(a)?, vertex(b)?, vertex(c)?)))
                .collect::<Result<Vec<_>, EvalError>>()?
        }
        (_, Domain::Points) => {
            let (buf, _) = super::eval::point_data(element, domain, "near")?;
            (0..buf.len()).map(|i| buf.point(i).ok_or_else(|| invalid("missing point"))).collect::<Result<_, _>>()?
        }
        _ => return Err(mismatch(domain)),
    };
    PointSet::from_points(element.frame(), &positions).map_err(invalid)
}

impl NearEvaluator for NearEvaluatorImpl<'_> {
    fn near(&self, element: &GeometryElement, domain: Domain, pred: &NearPred<'_>) -> Result<IndexSet, EvalError> {
        self.near_with_config(element, domain, pred, &BatchConfig::default(), &AtomicBool::new(false))
    }
}

impl NearEvaluatorImpl<'_> {
    pub fn near_with_config(
        &self,
        element: &GeometryElement,
        domain: Domain,
        pred: &NearPred<'_>,
        config: &BatchConfig,
        cancel: &AtomicBool,
    ) -> Result<IndexSet, EvalError> {
        let d = pred.distance.si();
        if !matches!(pred.distance.unit(), Unit::Length(_)) || !d.is_finite() || d < 0.0 {
            return Err(EvalError::BadQuantity);
        }
        if matches!(domain, Domain::Faces | Domain::Edges) {
            return Err(mismatch(domain));
        }
        let resolve =
            |id| self.resolver.element(id).ok_or_else(|| missing(format!("element {}", format_entity_id(id))));
        let (target, subset, face) = match pred.of {
            NearRef::Element(id) => (resolve(*id)?, None, None),
            NearRef::Selection(id) => {
                let sel = self
                    .resolver
                    .selection(*id)
                    .ok_or_else(|| missing(format!("selection {}", format_entity_id(*id))))?;
                let t = resolve(sel.target())?;
                let count = t.body.map_or(0, |b| b.faces().len() as u64);
                let set = apply_with_count(sel, t.element, count)?;
                (t, Some(set), None)
            }
            NearRef::Face { body, id } => {
                let (t, f) = self
                    .resolver
                    .face(*body, id)
                    .ok_or_else(|| missing(format!("face {} on {}", id.as_str(), format_entity_id(*body))))?;
                (t, None, Some(f))
            }
        };
        if element.frame() != target.element.frame() {
            return Err(EvalError::FrameMismatch { query: element.frame(), target: target.element.frame() });
        }
        let queries = points(element, domain)?;
        let mut output = IndexSetBuilder::new(domain, queries.len());
        let mut project = |surface: &dyn ProjectionTarget, tri: Option<&TriangleSubset<'_>>| -> Result<(), EvalError> {
            let opts = ProjectionOptions { max_distance: Some(d), subset: tri, direction: None };
            for (i, hit) in project_batch(&queries, surface, &opts, config, cancel).map_err(invalid)?.iter().enumerate()
            {
                if matches!(hit, Projection::Hit(_)) {
                    output.push(i as u64)?;
                }
            }
            Ok(())
        };
        match target.element {
            GeometryElement::CadBody(reference) => {
                let body = target.body.filter(|b| *b.id() == reference.body()).ok_or_else(|| {
                    missing(format!("body {}", format_entity_id(EntityId::from_bytes(reference.body()))))
                })?;
                let frame = reference.frame();
                if let Some(id) = face {
                    project(&FaceSetTarget::from_ids(body, frame, &[id]).map_err(invalid)?, None)?;
                } else if let Some(set) = subset {
                    if set.domain() != Domain::Faces {
                        return Err(mismatch(set.domain()));
                    }
                    let ids: Vec<_> =
                        set.iter().filter_map(|i| body.faces().get(i as usize).map(|f| f.id().clone())).collect();
                    if !ids.is_empty() {
                        project(&FaceSetTarget::from_ids(body, frame, &ids).map_err(invalid)?, None)?;
                    }
                } else {
                    project(&BodyTarget::new(body, frame).map_err(invalid)?, None)?;
                }
            }
            GeometryElement::Mesh(mesh) if subset.is_none_or(|s| s.domain() == Domain::Triangles) => {
                let bvh = PrimitiveBvh::build(mesh, &(0..mesh.triangle_count()).collect::<Vec<_>>(), config.threads)
                    .map_err(invalid)?;
                let target = SignTarget::new(MeshTarget::new(mesh, &bvh).map_err(invalid)?).map_err(invalid)?;
                let ids = subset.map(|s| s.iter().collect::<Vec<_>>());
                let triangles =
                    ids.as_ref().map(|v| TriangleSubset::new(v, mesh.triangle_count())).transpose().map_err(invalid)?;
                project(&target, triangles.as_ref())?;
            }
            _ => {
                let (buf, _) = super::eval::point_data(target.element, Domain::Points, "near")?;
                let selected;
                let data = if let Some(set) = subset {
                    let v: Vec<_> = set.iter().filter_map(|i| buf.point(i)).collect();
                    selected = PointBuffer::from_points(&v);
                    &selected
                } else {
                    buf
                };
                if data.is_empty() {
                    return Ok(IndexSet::empty(domain));
                }
                let index = PointIndex::build(data, config.threads).map_err(invalid)?;
                for i in 0..queries.len() {
                    if cancel.load(core::sync::atomic::Ordering::Acquire) {
                        return Err(invalid("cancelled"));
                    }
                    let p = queries.point(i).ok_or_else(|| invalid("missing query point"))?;
                    // The nearest one decides; a list of all within `d` can be as long as the element.
                    if index.knn(p, 1).map_err(invalid)?.first().is_some_and(|n| n.dist2 <= d * d) {
                        output.push(i)?;
                    }
                }
            }
        }
        Ok(output.finish())
    }
}
