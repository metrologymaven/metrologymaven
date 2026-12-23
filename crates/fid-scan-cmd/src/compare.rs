//! Resolve immutable targets and provenance, then invoke the CPU primitives.
use super::*;
use fid_geo_cad::EntityIx;
use fid_geo_dist::{BatchConfig, FaceSetTarget, MeshTarget, SignTarget};
use fid_geo_frame::{Rigid, Transform};
use fid_geo_index::PrimitiveBvh;
use fid_geo_types::{FrameRef, Mesh, PointBuffer, PointSource};
use fid_scan_cmp::dev::{deviation, deviation_and_normal, DevParams, DevResult, NoMatchReason};
use fid_scan_cmp::DevStatus;
use fid_scan_cmp::{
    band,
    dev::stream::{surface, Actual, Alignment, OrientedCloud},
    DeviationField, FieldProvenance, Method, NominalRef,
};
use std::{num::NonZeroUsize, sync::atomic::AtomicBool};

pub const SPECS: &[Spec] = &[
    Spec {
        id: "compare.surface_cad",
        title: "Compare actual points with a CAD or mesh nominal",
        fields: &[
            ("actual", "id"),
            ("nominal", "id"),
            ("alignment?", "alignment|active"),
            ("method", "normal|shortest"),
            ("max_distance", "number"),
            ("max_angle", "number"),
            ("actual_selection?", "id"),
            ("nominal_selection?", "id"),
        ],
    },
    Spec {
        id: "compare.surface_actual",
        title: "Compare two actual surfaces using reference normals",
        fields: &[
            ("actual", "id"),
            ("reference", "id"),
            ("alignment?", "alignment|none"),
            ("method", "normal|shortest"),
            ("max_distance", "number"),
            ("max_angle?", "number"),
            ("actual_selection?", "id"),
            ("min_valid_normal_fraction?", "number"),
        ],
    },
    Spec {
        id: "compare.surface_bin",
        title: "Assign CPU tolerance bins with area fractions",
        fields: &[("field", "id"), ("bands", "numbers"), ("selection?", "id"), ("summary_only?", "boolean")],
    },
];
fn invalid() -> Error {
    Error::new("scan.cmp.invalid_parameter")
}
fn selection_digest(s: Option<&[bool]>) -> Option<Digest> {
    s.map(|v| Digest::from_bytes(digest_bytes(&v.iter().copied().map(u8::from).collect::<Vec<_>>()).0))
}
/// A deviation or thickness field as plain columns, one row per point of `source`.
#[derive(Clone, Copy)]
pub struct Scalar<'a> {
    /// The cloud or mesh whose points or vertices the rows are.
    pub source: Uuid,
    pub digest: Digest,
    pub values: &'a [f64],
    pub status: &'a [fid_scan_cmp::DevStatus],
    /// Points kept out of the bands, for a field that can have them.
    pub marked: Option<&'a [bool]>,
}
pub const SURFACE_BIN: &str = "compare.surface_bin@1";
impl Project {
    pub fn scalar(&self, id: Uuid) -> Option<Scalar<'_>> {
        match self.elements.get(&id)? {
            Element::Field { actual, field } => Some(Scalar {
                source: *actual,
                digest: field.digest(),
                values: field.values(),
                status: field.statuses(),
                marked: None,
            }),
            Element::Thickness { source, field } => Some(Scalar {
                source: *source,
                digest: field.digest(),
                values: field.values(),
                status: field.statuses(),
                marked: (field.provenance().definition == fid_scan_thk::Definition::Sphere)
                    .then_some(field.edge_limited()),
            }),
            _ => None,
        }
    }
    /// Typed command entry point shared by the viewer scheduler and the
    /// serialized CLI/MCP handler. Resolve the field and mesh weights here,
    /// so display jobs cannot substitute arbitrary scalar data.
    pub fn compare_surface_bin(
        &self,
        id: Uuid,
        expected: Digest,
        bands: &band::BandSet,
        selected: Option<&[bool]>,
        cancel: &dyn Fn() -> bool,
    ) -> std::result::Result<band::Binned, band::Error> {
        if cancel() {
            return Err(band::Error::Cancelled);
        }
        let Some(scalar) = self.scalar(id) else {
            return Err(band::Error::InvalidField);
        };
        if scalar.digest != expected {
            return Err(band::Error::Stale);
        }
        let weights =
            self.mesh(scalar.source).ok().map(|m| band::vertex_weights_cancellable(m.mesh(), cancel)).transpose()?;
        let marked = scalar.marked;
        let scalar = band::ScalarField {
            digest: expected,
            values: scalar.values,
            status: scalar.status,
            weights: weights.as_deref(),
        };
        band::surface_bin_marked(scalar, marked, bands, selected, cancel)
    }

    pub fn invoke_surface_bin(&self, raw: &[u8], cancel: &dyn Fn() -> bool) -> Result<CValue> {
        let spec = specs().find(|s| s.id == "compare.surface_bin").ok_or_else(invalid)?;
        let params = fid_canon::parse_with_limits(raw, 65536, 6).map_err(|_| invalid())?;
        Ok(bin(self, &Args::new(spec, &params)?, cancel)?.report)
    }
}

/// The most points whose bands are listed one by one: a result on the bus holds about a million values.
const MAX_LISTED: usize = 1_000_000;
/// The bands of a field. The band of every single point comes only with `summary_only` false, because
/// there are millions of them on a real scan.
fn bin(p: &Project, a: &Args, cancel: &dyn Fn() -> bool) -> Result<Pending> {
    let id = a.id("field")?;
    let scalar = p.scalar(id).ok_or_else(|| Error::new("scan.cmp.field_not_found"))?;
    let bands = band::BandSet::new(a.numbers("bands").map_err(|_| Error::new("scan.cmp.bad_band_set"))?, None, None)
        .map_err(|e| Error::new(e.code()))?;
    let selected = p.selection(a, "selection", scalar.source, "geo.selection.stale", Rows::Points)?;
    let each = a.has("summary_only") && !a.flag("summary_only");
    if each && scalar.values.len() > MAX_LISTED {
        let why = format!(
            "the field has {} points; their bands are listed one by one only up to {MAX_LISTED}. Leave out \
             --summary-only false",
            scalar.values.len()
        );
        return Err(Error::with("scan.cmp.too_many_points", why));
    }
    let mut binned =
        p.compare_surface_bin(id, scalar.digest, &bands, selected, cancel).map_err(|e| Error::new(e.code()))?;
    if !each {
        binned.bins.clear();
    }
    let bytes = binned.canonical_json().map_err(|e| Error::new(e.code()))?;
    let mut report = fid_canon::parse_with_limits(&bytes, bytes.len(), 8).map_err(|_| invalid())?;
    if let (false, CValue::Obj(members)) = (each, &mut report) {
        members.remove("bins");
    }
    Ok(Pending { inputs: vec![], outputs: vec![], report, effect: None })
}
/// The faces of a body that `mask` selects, or all of them, as a target for closest points.
pub(super) fn face_set<'a>(
    body: &'a fid_geo_cad::Body,
    frame: FrameRef,
    mask: Option<&[bool]>,
) -> Result<FaceSetTarget<'a>> {
    if mask.is_some_and(|m| m.len() != body.faces().len()) {
        return Err(invalid());
    }
    let mut faces = Vec::new();
    for (i, face) in body.faces().iter().enumerate() {
        if mask.is_some_and(|m| !m[i]) {
            continue;
        }
        let Some(EntityIx::Face(ix)) = body.lookup(face.id()) else { return Err(invalid()) };
        faces.push(ix);
    }
    FaceSetTarget::new(body, frame, &faces).map_err(|_| invalid())
}
/// The least share of a cloud that must have a normal, unless a command says otherwise.
pub(super) const MIN_NORMALS: f64 = 0.95;
impl Project {
    /// How many triangles of a mesh are left out when it is read, because they are joined wrongly.
    pub fn badly_joined(&self, id: Uuid) -> u64 {
        self.mesh(id).map_or(0, |m| badly_joined(m.mesh()).len() as u64)
    }

    /// Which way is out of the material at some points of `field`: the outward normal of what they were compared with.
    /// `points` has the place of each in the field and its position in the coordinates of the reference. `None` where
    /// the reference has no single normal or gives another deviation than the field has, as it does where only a part
    /// of it was compared and another part is nearer. Empty if the reference is not in the project any more.
    pub fn outward(&self, field: &DeviationField, points: &[(usize, [f64; 3])]) -> Vec<Option<[f64; 3]>> {
        /// Only for rounding, in metres.
        const SAME: f64 = 1e-9;
        let nominal = field.provenance().nominal_digest;
        let Some((id, element)) = self.elements.iter().find(|(_, e)| e.digest() == nominal) else { return vec![] };
        let params = DevParams::of(field.provenance());
        let scanned = !matches!(element, Element::Cad { .. });
        let normals = run_target(self, *id, None, scanned, 0., |reference| {
            let normal = |&(i, at): &(usize, [f64; 3])| {
                let Ok((DevResult::Valid(v), normal)) = deviation_and_normal(at, reference, &params) else {
                    return None;
                };
                normal.filter(|_| field.values().get(i).is_some_and(|value| (value - v).abs() <= SAME))
            };
            Ok(points.iter().map(normal).collect())
        });
        normals.unwrap_or_default()
    }
}

/// The triangles on an edge that more than two triangles share or along which two run the same way, so that
/// one of them faces inwards. Ascending; empty for a sound mesh.
pub(super) fn badly_joined(mesh: &Mesh) -> Vec<u64> {
    if mesh.facts().oriented {
        return Vec::new();
    }
    let mut edges = Vec::new();
    for (i, [a, b, c]) in (0u64..).zip(mesh.triangles()) {
        edges.extend([[a, b], [b, c], [c, a]].map(|[a, b]| if a < b { (a, b, true, i) } else { (b, a, false, i) }));
    }
    edges.sort_unstable();
    let mut out: Vec<u64> = edges
        .chunk_by(|x, y| (x.0, x.1) == (y.0, y.1))
        .filter(|e| e.len() > 2 || matches!(e, [x, y] if x.2 == y.2))
        .flatten()
        .map(|e| e.3)
        .collect();
    out.sort_unstable();
    out.dedup();
    out
}

pub(super) fn run_target<T>(
    p: &Project,
    id: Uuid,
    mask: Option<&[bool]>,
    actual: bool,
    minimum: f64,
    run: impl FnOnce(NominalRef<'_, '_>) -> Result<T>,
) -> Result<T> {
    let element = p.elements.get(&id).ok_or_else(invalid)?;
    match element {
        Element::Cad { body, frame } if !actual => {
            let target = face_set(body, *frame, mask)?;
            run(NominalRef::Cad(&target))
        }
        Element::Cloud(c) if actual => {
            let dense;
            let valid;
            let (cloud, bits) = if let Some(n) = &c.sparse {
                let mut attrs = c.data.attributes().clone();
                attrs.normal =
                    Some(std::array::from_fn(|k| n.vectors.iter().map(|v| v.unwrap_or([0., 0., 1.])[k]).collect()));
                dense = PointCloud::new(c.data.frame(), c.data.buffer().clone(), attrs).map_err(|_| invalid())?;
                valid = n.vectors.iter().map(Option::is_some).collect::<Vec<_>>();
                (&dense, Some(valid.as_slice()))
            } else {
                (c.data.as_ref(), None)
            };
            let whole = bits.is_none() && !cloud.is_empty() && cloud.attributes().normal.is_some();
            let reference = if whole && (0.0..=1.).contains(&minimum) {
                OrientedCloud::with_index(cloud, p.index(id)?)
            } else {
                OrientedCloud::new(cloud, bits, minimum)
            };
            let reference = reference.map_err(|e| Error::new(e.code()))?;
            run(NominalRef::OrientedCloud(&reference))
        }
        _ => {
            let view = p.mesh(id)?;
            let m = view.mesh();
            let restricted;
            // One bad edge would otherwise leave the whole surface it is on without a side.
            let bad = if actual { badly_joined(m) } else { Vec::new() };
            let mut sound = Vec::new();
            if !bad.is_empty() {
                sound = mask.map_or_else(|| vec![true; m.triangle_count() as usize], <[bool]>::to_vec);
                for t in bad {
                    if let Some(s) = sound.get_mut(t as usize) {
                        *s = false;
                    }
                }
            }
            let mesh = if let Some(s) = if sound.is_empty() { mask } else { Some(sound.as_slice()) } {
                if s.len() as u64 != m.triangle_count() {
                    return Err(invalid());
                }
                let ts = m.triangles().zip(s).filter_map(|(t, &b)| b.then_some(t)).collect();
                restricted =
                    Mesh::new(m.frame(), m.vertices().clone(), m.vertex_attrs().clone(), ts).map_err(|_| invalid())?;
                &restricted
            } else {
                m
            };
            let ids = (0..mesh.triangle_count()).collect::<Vec<_>>();
            let bvh = PrimitiveBvh::build(mesh, &ids, 1).map_err(|_| invalid())?;
            let target = SignTarget::new(MeshTarget::new(mesh, &bvh).map_err(|_| invalid())?).map_err(|_| invalid())?;
            run(if actual { NominalRef::ActualMesh(&target) } else { NominalRef::Mesh(&target) })
        }
    }
}

pub(super) fn run(p: &Project, id: &str, a: &Args, stream: Option<&mut dyn PointSource>) -> Result<Pending> {
    if id == "compare.surface_bin" {
        return bin(p, a, &|| false);
    }
    surface_field(p, id, a, stream, false)
}

/// `opposite` compares with the far side of a wall: the measured normals are turned round before the
/// angle to the nominal normal is tested.
pub(super) fn surface_field(
    p: &Project,
    id: &str,
    a: &Args,
    stream: Option<&mut dyn PointSource>,
    opposite: bool,
) -> Result<Pending> {
    let actual = a.id("actual")?;
    let is_actual = id == "compare.surface_actual";
    let role = if is_actual { "reference" } else { "nominal" };
    let nominal = a.id(role)?;
    let refused = |why: String| Error::with("scan.cmp.invalid_parameter", why);
    let mut inputs = a.inputs(actual)?;
    inputs.push(nominal);
    let missing = |flag: &str, id: Uuid| refused(format!("--{flag}: the project has no scan or part {id}"));
    let element = p.elements.get(&actual).ok_or_else(|| missing("actual", actual))?;
    if !p.elements.contains_key(&nominal) {
        return Err(missing(role, nominal));
    }
    let stale = "scan.cmp.stale_selection";
    let selected = p.selection(a, "actual_selection", actual, stale, Rows::Points)?;
    let target_sel = p.selection(a, "nominal_selection", nominal, stale, Rows::Faces)?;
    let block = NonZeroUsize::new(16384).ok_or_else(invalid)?;
    let points;
    let positions: &PointBuffer;
    let mut memory;
    let mut measured = None;
    let (attrs, sparse) = if let Element::Cloud(c) = element {
        memory = c.data.source(block);
        positions = c.data.buffer();
        (c.data.attributes(), c.sparse.as_deref())
    } else {
        let view = p.mesh(actual)?;
        let m = view.mesh();
        if view.has_attribute() {
            let mut flags = vec![false; m.vertex_count() as usize];
            for (i, t) in m.triangles().enumerate() {
                if view.synthesized(i as u64) == Some(false) {
                    for j in t {
                        flags[j as usize] = true;
                    }
                }
            }
            measured = Some(flags);
        }
        points = m.vertices_to_point_set();
        positions = m.vertices();
        memory = points.source(block);
        (m.vertex_attrs(), None)
    };
    let source: &mut dyn PointSource = match stream {
        Some(s) => s,
        None => &mut memory,
    };
    if selected.is_some_and(|s| s.len() as u64 != source.len()) {
        return Err(Error::new(stale));
    }
    let normal =
        |i: u64| if let Some(n) = sparse { n.vectors.get(i as usize).copied().flatten() } else { attrs.normal_at(i) };
    let normal = |i: u64| normal(i).map(|n| if opposite { n.map(|v| 0. - v) } else { n });
    // Asked for every point, so it is a good place to look whether to stop.
    let stop = AtomicBool::new(false);
    let included = |i: u64| {
        if i.is_multiple_of(1024) && p.cancel.is_cancelled() {
            stop.store(true, std::sync::atomic::Ordering::Relaxed);
        }
        selected.is_none_or(|s| s.get(i as usize) == Some(&true))
            && measured.as_ref().is_none_or(|s| s.get(i as usize) == Some(&true))
    };
    let (alignment, alignment_id, alignment_digest) = if a.has("alignment") && a.string("alignment")? != "none" {
        let key = a.id("alignment")?;
        inputs.push(key);
        let el = p.elements.get(&key).ok_or_else(invalid)?;
        let Element::Alignment { from, to, pose } = el else { return Err(invalid()) };
        (Alignment { from: *from, to: *to, transform: Transform::Rigid(*pose) }, key.to_string(), el.digest())
    } else {
        let frame = source.frame();
        (
            Alignment { from: frame, to: frame, transform: Transform::Rigid(Rigid::IDENTITY) },
            "identity".into(),
            alignment_digest(frame, frame, Rigid::IDENTITY),
        )
    };
    let method = if a.string("method")? == "normal" { Method::Normal } else { Method::Shortest };
    let (field, (far, farthest)) = run_target(
        p,
        nominal,
        target_sel,
        is_actual,
        a.num("min_valid_normal_fraction").unwrap_or(MIN_NORMALS),
        |target| {
            if actual == nominal {
                return Err(refused(format!("--actual and --{role} are the same element")));
            }
            let provenance = FieldProvenance {
                method,
                max_distance_m: a.num("max_distance")?,
                max_angle_rad: a.num("max_angle").unwrap_or(std::f64::consts::PI),
                alignment_id,
                alignment_digest,
                actual_digest: element.digest(),
                nominal_digest: p.elements.get(&nominal).ok_or_else(invalid)?.digest(),
                nominal_kind: target.kind(),
                actual_selection: selection_digest(selected),
                nominal_selection: selection_digest(target_sel),
                algorithm_id: fid_kci::AlgorithmId::parse(method.algorithm()).map_err(|_| invalid())?,
                kernel_version: env!("CARGO_PKG_VERSION").into(),
            };
            let place = alignment.transform;
            let field = surface(
                Actual { source, normal: &normal, included: &included, alignment },
                target,
                provenance,
                &BatchConfig::default(),
                &stop,
            )
            .map_err(|e| Error::with(e.code(), e.to_string()))?;
            let far = beyond(p, &field, positions, &place, target, a.num("max_distance")?)?;
            Ok((field, far))
        },
    )?;
    let stats = field.stats().map_err(|e| Error::new(e.code()))?;
    let report = obj([
        ("valid", CValue::Num(stats.valid as f64)),
        ("min", sect::optional(stats.min)),
        ("max", sect::optional(stats.max)),
        ("mean", sect::optional(stats.mean)),
        ("excluded", CValue::Num(stats.excluded as f64)),
        ("no_match", CValue::Num(stats.no_match as f64)),
        ("not_judged", not_judged(far, farthest)),
    ]);
    Ok(Pending { inputs, outputs: vec![Element::Field { actual, field: Box::new(field) }], report, effect: None })
}
/// Of the points without a match those that are further from the nominal than `limit`, and the largest
/// distance. Only these are looked at again.
fn beyond(
    p: &Project,
    field: &fid_scan_cmp::DeviationField,
    points: &PointBuffer,
    place: &Transform,
    nominal: NominalRef<'_, '_>,
    limit: f64,
) -> Result<(u64, f64)> {
    let (mut count, mut most) = (0, 0.);
    for (i, _) in (0u64..).zip(field.statuses()).filter(|(_, s)| **s == DevStatus::NoMatch) {
        if i.is_multiple_of(1024) && p.cancel.is_cancelled() {
            return Err(Error::new("scan.cmp.cancelled"));
        }
        let q = place.apply_point(&points.point(i).ok_or_else(invalid)?).map_err(|_| invalid())?;
        if let Some(d) = further_than(limit, q, nominal)? {
            count += 1;
            most = if d > most { d } else { most };
        }
    }
    Ok((count, most))
}

/// The largest distance from the nominal that is looked for, in metres.
const FAR: f64 = 1e3;

/// The distance of `q` from the nominal when it is more than `limit`. Where the nominal has no side at the
/// closest point only `limit` is known of it.
pub(super) fn further_than(limit: f64, q: [f64; 3], nominal: NominalRef<'_, '_>) -> Result<Option<f64>> {
    let within = |max_distance| {
        let params = DevParams { method: Method::Shortest, max_distance, max_angle: std::f64::consts::PI };
        deviation(q, None, nominal, &params).map_err(|e| Error::with(e.code(), e.to_string()))
    };
    if within(limit)? != DevResult::NoMatch(NoMatchReason::BeyondDistance) {
        return Ok(None);
    }
    Ok(Some(if let DevResult::Valid(d) = within(FAR)? { d.abs() } else { limit }))
}

/// Says how many measured points are too far from the nominal to be judged; null when there is none.
pub fn not_judged(count: u64, farthest: f64) -> CValue {
    if count == 0 {
        return CValue::Null;
    }
    let note = "these measured points are further from the nominal than the search radius and were not judged: \
                use a larger search radius, or they belong to the table or a fixture";
    obj([("count", CValue::Num(count as f64)), ("largest_distance", CValue::Num(farthest)), ("note", text(note))])
}
/// Says how many measured points lie behind the opposite face of the nominal; null when there is none.
pub fn behind(count: u64, farthest: f64) -> CValue {
    if count == 0 {
        return CValue::Null;
    }
    let note = "these measured points lie behind the opposite face of the part, as those of a table do, and were not \
                judged";
    obj([("count", CValue::Num(count as f64)), ("largest_distance", CValue::Num(farthest)), ("note", text(note))])
}
pub(super) fn alignment_digest(from: FrameRef, to: FrameRef, pose: Rigid) -> Digest {
    let mut bytes = b"fid.scan.rigid@1".to_vec();
    bytes.extend(from.to_bytes());
    bytes.extend(to.to_bytes());
    for x in pose.r().into_iter().flatten().chain(pose.t()) {
        bytes.extend(x.to_le_bytes());
    }
    Digest::from_bytes(digest_bytes(&bytes).0)
}
