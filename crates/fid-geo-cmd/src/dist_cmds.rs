//! Read-only projection of inline points, element positions and selections (GEO.DIST.CMD).
use crate::{
    adapter::*,
    cad_topo::{load_body, BodySource},
    ConversionRecord, ElementTree, SelectionRegistry, TreeEntry,
};
use fid_geo_dist::{
    batch::project_batch_checked, summary, BatchConfig, BatchSummary, BodyTarget, FaceSetTarget, HitSign, MeshTarget,
    Projection, ProjectionOptions, ProjectionTarget, SignStatus, SignTarget, TriangleSubset,
};
use fid_geo_frame::{AuthoredQuantity, Unit};
use fid_geo_index::PrimitiveBvh;
use fid_geo_sel::{apply, apply_with_count, Domain, IndexSet};
use fid_geo_types::{FrameRef, GeometryElement, PointSet};
use std::sync::atomic::AtomicBool;

pub const PROJECT_POINTS: &str = "geo.project_points";
pub const MAX_RESULTS: u64 = 100_000;

/// Read-only cancellation, shared by direct callers and the bus.
pub trait Cancellation: Sync {
    fn is_cancelled(&self) -> bool;
}
impl Cancellation for AtomicBool {
    fn is_cancelled(&self) -> bool {
        self.load(std::sync::atomic::Ordering::Acquire)
    }
}
#[cfg(not(target_family = "wasm"))]
impl Cancellation for fid_bus::handler::CancelToken {
    fn is_cancelled(&self) -> bool {
        fid_bus::handler::CancelToken::is_cancelled(self)
    }
}

pub struct ProjectionInputs<'a> {
    pub tree: &'a dyn ElementTree,
    pub selections: &'a SelectionRegistry,
    pub bodies: &'a dyn BodySource,
    pub config: BatchConfig,
    pub cancel: &'a dyn Cancellation,
}

#[derive(Debug, PartialEq)]
pub struct Projected {
    pub summary: BatchSummary,
    pub results: Option<Vec<Projection>>,
    /// Logged by the calling surface, never part of the journal.
    pub conversion: Option<ConversionRecord>,
}

/// Why a hit has no sign (a stable code), or `None` when it has one.
fn no_sign(sign: HitSign) -> Option<&'static str> {
    match sign {
        HitSign::Mesh(SignStatus::Undefined(why)) | HitSign::Cad(SignStatus::Undefined(why)) => Some(why.code()),
        HitSign::Mesh(SignStatus::Undecidable) | HitSign::Cad(SignStatus::Undecidable) => Some("undecidable"),
        HitSign::Mesh(SignStatus::Outside | SignStatus::Inside | SignStatus::OnSurface)
        | HitSign::Cad(SignStatus::Outside | SignStatus::Inside | SignStatus::OnSurface)
        | HitSign::Along
        | HitSign::PointNormal => None,
    }
}

impl Projected {
    pub fn to_value(&self) -> V {
        let s = self.summary;
        let optional = |x: Option<f64>| x.map_or(V::Null, V::Num);
        let summary = obj([
            ("points", V::Num(s.points as f64)),
            ("hits", V::Num(s.hits as f64)),
            ("no_hits", V::Num(s.no_hits as f64)),
            ("sign_undefined", V::Num(s.sign_undefined as f64)),
            ("min_signed", optional(s.min_signed)),
            ("max_signed", optional(s.max_signed)),
            ("mean_signed", optional(s.mean_signed)),
        ]);
        let Some(rows) = &self.results else {
            return obj([("summary", summary)]);
        };
        let results = rows
            .iter()
            .map(|r| match r {
                Projection::NoHit => text("no_hit"),
                Projection::Hit(h) => {
                    let reason = no_sign(h.sign);
                    obj([
                        ("foot", V::Arr(h.foot.map(V::Num).to_vec())),
                        ("distance_m", V::Num(h.distance)),
                        // Without a sign of record the kernel's field holds the unsigned distance.
                        ("signed_distance_m", if reason.is_none() { V::Num(h.signed_distance) } else { V::Null }),
                        ("sign_defined", V::Bool(reason.is_none())),
                        ("sign_undefined_reason", reason.map_or(V::Null, text)),
                        ("entity_id", V::Num(h.entity_id as f64)),
                    ])
                }
            })
            .collect();
        obj([("summary", summary), ("results", V::Arr(results))])
    }
}

fn geometry(tree: &dyn ElementTree, id: Uuid) -> Result<&GeometryElement> {
    match tree.get(&id) {
        Some(TreeEntry::Geometry(g)) => Ok(&g.element),
        Some(_) => Err(error("unsupported_target", id)),
        None => Err(error("not_found", id)),
    }
}
fn positions(input: &ProjectionInputs<'_>, points: &V, frame: FrameRef) -> Result<PointSet> {
    if let V::Arr(rows) = points {
        if rows.len() > crate::MAX_INLINE_QUERIES {
            return Err(error("too_many_queries", rows.len()));
        }
        let coords = rows.iter().map(xyz).collect::<Result<Vec<_>>>()?;
        return PointSet::from_points(frame, &coords).map_err(bad);
    }
    let id = uuid(points)?;
    let (element, set) = if let Some(stored) = input.selections.get(&id) {
        let sel = &stored.selection;
        let element = geometry(input.tree, Uuid::from_bytes(sel.target().to_bytes()))?;
        let set = apply(sel, element).map_err(|e| error(e.code(), e))?;
        if set.domain() != Domain::Points {
            return Err(error("domain_mismatch", id));
        }
        (element, Some(set))
    } else {
        (geometry(input.tree, id)?, None)
    };
    let buf = match element {
        GeometryElement::PointSet(p) => p.buffer(),
        GeometryElement::PointCloud(p) => p.buffer(),
        GeometryElement::Mesh(mesh) => mesh.vertices(),
        _ => return Err(error("domain_mismatch", id)),
    };
    let mut coords = Vec::new();
    if let Some(set) = set {
        for i in set.iter() {
            coords.push(buf.point(i).ok_or_else(|| bad("invalid point index"))?);
        }
    } else {
        return PointSet::new(element.frame(), buf.clone(), Default::default()).map_err(bad);
    }
    PointSet::from_points(element.frame(), &coords).map_err(bad)
}
fn subset<'a>(
    registry: &'a SelectionRegistry,
    id: Uuid,
    target: Uuid,
    element: &GeometryElement,
    domain: Domain,
    n: u64,
) -> Result<&'a IndexSet> {
    let sel = &registry.get(&id).ok_or_else(|| error("not_found", id))?.selection;
    if sel.target().to_bytes() != *target.as_bytes() {
        return Err(error("element_mismatch", id));
    }
    let set = apply_with_count(sel, element, n).map_err(|e| error(e.code(), e))?;
    if set.domain() != domain {
        return Err(error("domain_mismatch", id));
    }
    Ok(set)
}

pub fn project_points(input: &ProjectionInputs<'_>, params: &V) -> Result<Projected> {
    let m = only(params, &["target", "points", "max_distance", "direction", "subset", "summary"])?;
    let id = uuid(get(m, "target")?)?;
    let target = geometry(input.tree, id)?;
    let points = positions(input, get(m, "points")?, target.frame())?;
    if target.frame() != points.frame() {
        let (expected, found) = (target.frame(), points.frame());
        let ids = [expected, found].map(|frame| text(Uuid::from_bytes(frame.to_bytes())));
        return Err(CommandError::from(crate::GeoCmdError::FrameMismatch { expected, found }).with_items(ids.into()));
    }
    let summary_only = m.get("summary").map(flag).transpose()?.unwrap_or(points.len() > MAX_RESULTS);
    if points.len() > MAX_RESULTS && !summary_only {
        return Err(error("result_too_large", points.len()));
    }
    let distance = m.get("max_distance").map(length).transpose()?;
    let conversion = distance
        .as_ref()
        .map(|q| {
            AuthoredQuantity::parse(&q.text, Unit::Length(q.unit))
                .map(|a| ConversionRecord::from_authored(&a))
                .map_err(|e| error("bad_quantity", e))
        })
        .transpose()?;
    let direction = m.get("direction").map(xyz).transpose()?;
    let selection = m.get("subset").map(uuid).transpose()?;
    let project = |t: &dyn ProjectionTarget, triangles: Option<&TriangleSubset<'_>>| {
        let opts =
            ProjectionOptions { direction, max_distance: distance.as_ref().map(|q| q.metres), subset: triangles };
        let cancel = input.cancel;
        project_batch_checked(&points, t, &opts, &input.config, &|| cancel.is_cancelled())
            .map_err(|e| error(e.code(), e))
    };
    let rows = match target {
        GeometryElement::Mesh(mesh) => {
            let n = mesh.triangle_count();
            let ids = selection
                .map(|s| {
                    subset(input.selections, s, id, target, Domain::Triangles, n)
                        .map(|set| set.iter().collect::<Vec<_>>())
                })
                .transpose()?;
            let tri = ids.as_ref().map(|ids| TriangleSubset::new(ids, n)).transpose().map_err(bad)?;
            let bvh = PrimitiveBvh::build(mesh, &(0..n).collect::<Vec<_>>(), input.config.threads).map_err(bad)?;
            let sign = SignTarget::of_surface(MeshTarget::new(mesh, &bvh).map_err(bad)?).map_err(bad)?;
            project(&sign, tri.as_ref())?
        }
        GeometryElement::CadBody(reference) => {
            let (_, body) = load_body(input.tree, input.bodies, id)?;
            if let Some(s) = selection {
                let set = subset(input.selections, s, id, target, Domain::Faces, body.faces().len() as u64)?;
                let ids =
                    set.iter().filter_map(|i| body.faces().get(i as usize).map(|f| f.id().clone())).collect::<Vec<_>>();
                if ids.is_empty() {
                    vec![Projection::NoHit; points.x().len()]
                } else {
                    project(&FaceSetTarget::from_ids(&body, reference.frame(), &ids).map_err(bad)?, None)?
                }
            } else {
                project(&BodyTarget::new(&body, reference.frame()).map_err(bad)?, None)?
            }
        }
        _ => return Err(error("unsupported_target", id)),
    };
    Ok(Projected {
        summary: summary(&rows).map_err(|e| error(e.code(), e))?,
        results: (!summary_only).then_some(rows),
        conversion,
    })
}

pub fn command_defs() -> std::result::Result<Vec<CommandDef>, DefError> {
    let points = obj([
        ("oneOf", V::Arr(vec![entity(), array_of(array_of(length_schema()))])),
        (
            "description",
            text("Point element or selection UUID, or at most 10,000 points in metres in the target frame."),
        ),
    ]);
    let params = schema(
        &["points", "target"],
        obj([
            ("points", points),
            ("target", entity()),
            ("max_distance", ty("string")),
            ("direction", array_of(scalar_schema())),
            ("subset", entity()),
            ("summary", ty("boolean")),
        ]),
    );
    let counts = obj([
        ("hits", ty("integer")),
        ("no_hits", ty("integer")),
        ("points", ty("integer")),
        ("sign_undefined", ty("integer")),
    ]);
    let described = |mut schema: V, what: &str| {
        if let V::Obj(fields) = &mut schema {
            fields.insert("description".to_owned(), text(what));
        }
        schema
    };
    let or_null = |schema: V| obj([("oneOf", V::Arr(vec![schema, ty("null")]))]);
    let hit = schema(
        &["foot", "distance_m", "signed_distance_m", "sign_defined", "sign_undefined_reason", "entity_id"],
        obj([
            ("foot", array_of(length_schema())),
            ("distance_m", described(length_schema(), "The distance to the foot point, without a sign.")),
            (
                "signed_distance_m",
                described(or_null(length_schema()), "Positive outside, negative inside. Null if no sign is defined."),
            ),
            ("sign_defined", ty("boolean")),
            (
                "sign_undefined_reason",
                described(or_null(ty("string")), "Why there is no sign, for example degenerate at the tip of a cone."),
            ),
            ("entity_id", ty("integer")),
        ]),
    );
    let result = schema(
        &["summary"],
        obj([
            ("summary", lengths(&["max_signed", "mean_signed", "min_signed"], &[], counts)),
            ("results", array_of(obj([("oneOf", V::Arr(vec![hit, ty("string")]))]))),
        ]),
    );
    Ok(vec![build_cmd(PROJECT_POINTS,"Project points","Project points onto a mesh or CAD body. Return foot points and signed distances, or a summary for large inputs.","R1","not_undoable",&[],params,result)?])
}
