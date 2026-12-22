//! CAD body reads (GEO.CAD.TOPO.CMD). Validate both the encoded payload and
//! the import's binding of its digest to the body ID before using any entity.

use crate::{adapter::*, ElementTree, TreeEntry};
use fid_geo_cad::{
    body_digest, decode, validate, Adjacency, Body, Defect, EntityIx, Label, TopologyId, ValidationReport,
    DEFAULT_VALID_TOL_M,
};
use fid_geo_types::{CadBodyRef, GeometryElement};
use fid_types::Digest;
use std::collections::BTreeMap;

pub const DESCRIBE_BODY: &str = "geo.describe_body";
pub const VALIDATE_BODY: &str = "geo.validate_body";
pub const PAGE_SIZE: usize = 10_000;
pub const MAX_BODY_BYTES: u64 = 512 * 1024 * 1024;

/// The import maps a CadBodyRef to the digest of its encoded body. An importer
/// retaining the source-file hash may override recorded_digest to use its table.
pub trait BodySource {
    fn recorded_digest(&self, reference: &CadBodyRef) -> Result<Digest> {
        Ok(reference.source_digest())
    }
    fn read_blob(&self, digest: &Digest) -> Result<Vec<u8>>;
}
#[cfg(not(target_family = "wasm"))]
impl BodySource for fid_store::BlobStore {
    fn read_blob(&self, digest: &Digest) -> Result<Vec<u8>> {
        self.read_object(digest, MAX_BODY_BYTES).map_err(|e| error("body_corrupt", e))
    }
}
impl BodySource for BTreeMap<Digest, Vec<u8>> {
    fn read_blob(&self, digest: &Digest) -> Result<Vec<u8>> {
        self.get(digest)
            .filter(|b| b.len() as u64 <= MAX_BODY_BYTES)
            .cloned()
            .ok_or_else(|| error("body_corrupt", digest))
    }
}
pub fn load_body<'a>(tree: &'a dyn ElementTree, source: &dyn BodySource, id: Uuid) -> Result<(&'a CadBodyRef, Body)> {
    let entry = tree.get(&id).ok_or_else(|| error("not_found", id))?;
    let TreeEntry::Geometry(geo) = entry else {
        return Err(error("not_cad_body", id));
    };
    let GeometryElement::CadBody(reference) = &geo.element else {
        return Err(error("not_cad_body", id));
    };
    let digest = source.recorded_digest(reference)?;
    let bytes = source.read_blob(&digest)?;
    if bytes.len() as u64 > MAX_BODY_BYTES {
        return Err(error("body_corrupt", id));
    }
    let body = decode(&bytes).map_err(|e| error("body_corrupt", e))?;
    if body_digest(&body) != digest || *body.id() != reference.body() {
        return Err(error("body_corrupt", id));
    }
    Ok((reference, body))
}

pub(crate) fn id_value(id: &TopologyId) -> V {
    match id {
        TopologyId::Imported(label) => text(label.as_str()),
        TopologyId::Derived(bytes) => text(Uuid::from_bytes(*bytes)),
    }
}
pub(crate) fn lookup(body: &Body, name: &str) -> Option<(TopologyId, EntityIx)> {
    let find = |id: TopologyId| body.lookup(&id).map(|ix| (id, ix));
    let imported = Label::new(name).map(TopologyId::Imported).and_then(find);
    let derived = Uuid::parse(name).ok().map(|u| TopologyId::Derived(*u.as_bytes())).and_then(find);
    match (imported, derived) {
        (Some(hit), None) | (None, Some(hit)) => Some(hit),
        _ => None,
    }
}
fn histogram(kinds: impl Iterator<Item = &'static str>) -> V {
    let mut counts = BTreeMap::new();
    for kind in kinds {
        *counts.entry(kind).or_insert(0u64) += 1;
    }
    V::Obj(counts.into_iter().map(|(kind, count)| (kind.into(), V::Num(count as f64))).collect())
}

pub fn describe_body(tree: &dyn ElementTree, source: &dyn BodySource, id: Uuid, page: u32) -> Result<V> {
    let (reference, body) = load_body(tree, source, id)?;
    let adj = Adjacency::build(&body);
    let counts = obj([
        ("body", V::Num(1.0)),
        ("shells", V::Num(body.shells().len() as f64)),
        ("faces", V::Num(adj.faces_of_body().len() as f64)),
        ("loops", V::Num(body.loops().len() as f64)),
        ("coedges", V::Num(body.coedges().len() as f64)),
        ("edges", V::Num(body.edges().len() as f64)),
        ("vertices", V::Num(body.vertices().len() as f64)),
    ]);
    let surfaces = histogram(body.faces().iter().map(|f| f.surface().as_analytic().map_or("nurbs", |a| a.kind())));
    let curves = histogram(
        body.edges().iter().map(|e| e.curve().map_or("none", |c| c.as_analytic().map_or("nurbs", |a| a.kind()))),
    );
    let ids = body.ids().keys().skip((page as usize).saturating_mul(PAGE_SIZE)).take(PAGE_SIZE).map(id_value).collect();
    let aabb = reference.aabb();
    let coordinates = |p: [f64; 3]| V::Arr(p.map(V::Num).to_vec());
    Ok(obj([
        ("counts", counts),
        ("surface_kinds", surfaces),
        ("curve_kinds", curves),
        ("aabb", obj([("min", coordinates(aabb.min())), ("max", coordinates(aabb.max()))])),
        ("body_digest", text(body_digest(&body))),
        ("ids", V::Arr(ids)),
        ("page", V::Num(page.into())),
    ]))
}

pub fn validate_body(
    tree: &dyn ElementTree,
    source: &dyn BodySource,
    id: Uuid,
    tolerance_m: Option<f64>,
    cap: Option<u64>,
) -> Result<ValidationReport> {
    let (_, body) = load_body(tree, source, id)?;
    validate(&body, tolerance_m.unwrap_or(DEFAULT_VALID_TOL_M), cap)
        .map_err(|e| error(if e.code() == "BadTolerance" { "bad_quantity" } else { "body_corrupt" }, e))
}
/// What [`defect`] makes. Which members are there depends on `kind`.
fn defect_schema() -> V {
    let or_null = obj([("oneOf", V::Arr(vec![length_schema(), ty("null")]))]);
    schema(
        &["kind"],
        obj([
            ("kind", ty("string")),
            ("loop", ty("string")),
            ("edge", ty("string")),
            ("coedge", ty("string")),
            ("face", ty("string")),
            ("gap_m", length_schema()),
            ("deviation_m", length_schema()),
            ("best_deviation_m", or_null),
            ("reason", ty("string")),
            ("uses", ty("integer")),
            ("periods", array_of(ty("integer"))),
        ]),
    )
}
fn defect(d: &Defect) -> V {
    let kind = text(d.kind().code());
    let id = id_value(d.entity());
    match d {
        Defect::OpenLoop { gap_m, .. } => obj([("kind", kind), ("loop", id), ("gap_m", V::Num(*gap_m))]),
        Defect::SelfIntersectingLoop { .. } => obj([("kind", kind), ("loop", id)]),
        Defect::DanglingEdge { uses, .. } | Defect::NonManifoldEdge { uses, .. } => {
            obj([("kind", kind), ("edge", id), ("uses", V::Num(*uses as f64))])
        }
        Defect::InconsistentOrientation { .. } => obj([("kind", kind), ("edge", id)]),
        Defect::EdgeOffSurface { face, deviation_m, .. } => {
            obj([("kind", kind), ("edge", id), ("face", id_value(face)), ("deviation_m", V::Num(*deviation_m))])
        }
        Defect::PcurveMismatch { deviation_m, .. } => {
            obj([("kind", kind), ("coedge", id), ("deviation_m", V::Num(*deviation_m))])
        }
        Defect::PcurveFailed { reason, best_deviation_m, .. } => obj([
            ("kind", kind),
            ("coedge", id),
            ("reason", text(format!("{reason:?}"))),
            ("best_deviation_m", if best_deviation_m.is_finite() { V::Num(*best_deviation_m) } else { V::Null }),
        ]),
        Defect::SeamWinding { periods, .. } => {
            obj([("kind", kind), ("loop", id), ("periods", V::Arr(periods.map(|p| V::Num(p as f64)).to_vec()))])
        }
    }
}
pub fn execute(tree: &dyn ElementTree, source: &dyn BodySource, command: &str, params: &V) -> Result<V> {
    match command {
        DESCRIBE_BODY => {
            let m = only(params, &["body", "page"])?;
            let page = m.get("page").map(uint).transpose()?.unwrap_or(0);
            describe_body(tree, source, uuid(get(m, "body")?)?, u32::try_from(page).map_err(bad)?)
        }
        VALIDATE_BODY => {
            let m = only(params, &["body", "tolerance", "cap"])?;
            let tolerance = m.get("tolerance").map(length).transpose()?.map(|q| q.metres);
            let report =
                validate_body(tree, source, uuid(get(m, "body")?)?, tolerance, m.get("cap").map(uint).transpose()?)?;
            let unchecked = report
                .unchecked
                .iter()
                .map(|u| {
                    obj([("check", text(u.check.code())), ("entity", id_value(&u.entity)), ("reason", text(u.reason))])
                })
                .collect();
            Ok(obj([
                ("tolerance_m", V::Num(report.tolerance_m)),
                ("defects", V::Arr(report.defects.iter().map(defect).collect())),
                ("truncated", V::Num(report.truncated as f64)),
                ("unchecked", V::Arr(unchecked)),
            ]))
        }
        _ => Err(error("unknown_command", command)),
    }
}
pub fn command_defs() -> std::result::Result<Vec<CommandDef>, DefError> {
    let describe = schema(&["body"], obj([("body", ty("string")), ("page", ty("integer"))]));
    let validate =
        schema(&["body"], obj([("body", ty("string")), ("tolerance", ty("string")), ("cap", ty("integer"))]));
    let counted = || obj([("type", text("object")), ("additionalProperties", ty("integer"))]);
    let description = schema(
        &["counts", "body_digest", "ids"],
        obj([
            ("counts", counted()),
            ("surface_kinds", counted()),
            ("curve_kinds", counted()),
            ("aabb", lengths(&[], &["max", "min"], obj([]))),
            ("body_digest", ty("string")),
            ("ids", array_of(ty("string"))),
            ("page", ty("integer")),
        ]),
    );
    let unchecked = schema(
        &["check", "entity", "reason"],
        obj([("check", ty("string")), ("entity", ty("string")), ("reason", ty("string"))]),
    );
    let report = schema(
        &["defects", "unchecked", "truncated", "tolerance_m"],
        obj([
            ("defects", array_of(defect_schema())),
            ("unchecked", array_of(unchecked)),
            ("truncated", ty("integer")),
            ("tolerance_m", length_schema()),
        ]),
    );
    Ok(vec![
        build_cmd(
            DESCRIBE_BODY,
            "Describe CAD body",
            "Read counts, bounds, geometry kinds, digest and a zero-based page of 10,000 IDs.",
            "R0",
            "not_undoable",
            &[],
            describe,
            description,
        )?,
        build_cmd(
            VALIDATE_BODY,
            "Validate CAD body",
            "Inspect topology defects at an authored length tolerance, optionally capping reported defects.",
            "R1",
            "not_undoable",
            &[],
            validate,
            report,
        )?,
    ])
}
