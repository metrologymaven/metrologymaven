//! Resolve immutable targets and provenance, then invoke the CPU primitives.
use super::*;
use fid_geo_cad::EntityIx;
use fid_geo_dist::{
    places::{places, Place},
    BatchConfig, FaceSetTarget, MeshTarget, SignTarget, Unanswered,
};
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
    /// Points where the comparison had no answer, and why.
    pub not_judged: &'a [(u64, Unanswered)],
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
                not_judged: field.not_judged(),
            }),
            Element::Thickness { source, field } => Some(Scalar {
                source: *source,
                digest: field.digest(),
                values: field.values(),
                status: field.statuses(),
                marked: (field.provenance().definition == fid_scan_thk::Definition::Sphere)
                    .then_some(field.edge_limited()),
                not_judged: &[],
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
    let chosen = |i: u64| selected.is_none_or(|s| s.get(i as usize) == Some(&true));
    let lost = scalar.not_judged.iter().filter(|x| chosen(x.0)).count() as u64;
    if let (CValue::Obj(entries), true) = (&mut report, lost > 0) {
        let sentence = format!(
            "{lost} of the points without data were not judged: the search for the nearest point of the nominal \
             had no answer there. They are in no bin, within no limits, and not part of the fractions."
        );
        entries.insert("attention".into(), CValue::Arr(vec![text(&sentence)]));
        entries.insert("not_judged".into(), num(lost));
    }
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
    // The surface, also where the file splits it. An edge where parts only touch is no fault of its triangles.
    let joined = fid_geo_dist::surface::joined(mesh).filter(|j| j.in_pieces());
    if joined.is_none() && mesh.facts().oriented {
        return Vec::new();
    }
    let one = |v: u64| {
        let same = joined.as_ref().and_then(|j| j.same.get(usize::try_from(v).ok()?));
        same.map_or(v, |s| u64::from(*s))
    };
    let touch = |a: u64, b: u64| {
        let key = |d: &(u32, u32)| (u64::from(d.0), u64::from(d.1));
        joined.as_ref().is_some_and(|j| j.doubtful.binary_search_by_key(&(a, b), key).is_ok())
    };
    let mut edges = Vec::new();
    for (i, t) in (0u64..).zip(mesh.triangles()) {
        let [a, b, c] = t.map(one);
        if joined.is_some() && (a == b || b == c || c == a) {
            continue;
        }
        edges.extend([[a, b], [b, c], [c, a]].map(|[a, b]| if a < b { (a, b, true, i) } else { (b, a, false, i) }));
    }
    edges.sort_unstable();
    let mut out: Vec<u64> = edges
        .chunk_by(|x, y| (x.0, x.1) == (y.0, y.1))
        .filter(|e| e.len() > 2 || matches!(e, [x, y] if x.2 == y.2))
        .filter(|e| e.first().is_some_and(|e| !touch(e.0, e.1)))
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
            let target =
                SignTarget::of_surface(MeshTarget::new(mesh, &bvh).map_err(|_| invalid())?).map_err(|_| invalid())?;
            run(if actual { NominalRef::ActualMesh(&target) } else { NominalRef::Mesh(&target) })
        }
    }
}

/// An object of any number of entries.
fn object(entries: Vec<(&str, CValue)>) -> CValue {
    CValue::Obj(entries.into_iter().map(|(k, v)| (k.into(), v)).collect())
}

/// How many points or places of one kind the report lists.
const LISTED: usize = 20;

/// Points without a judgement nearer than this part of the diagonal of the box of all of them, or than a millimetre,
/// are told as one place.
const PLACE_REL: f64 = 0.01;

fn num(x: u64) -> CValue {
    CValue::Num(x as f64)
}

fn vector(p: [f64; 3]) -> CValue {
    CValue::Arr(p.map(CValue::Num).to_vec())
}

/// Why a point has no answer.
pub(super) fn in_words(why: Unanswered) -> &'static str {
    match why {
        Unanswered::Search => "the search for the nearest point of a face did not come to an end",
        Unanswered::Narrow => "a face is too narrow there",
        Unanswered::EdgeOffFace => "an edge of the nominal lies too far off its faces",
    }
}

/// Why a comparison with too many points without an answer is refused, and what to do. `at` is the place of the
/// first of them on the nominal.
fn too_many(count: u64, compared: u64, (first, why): (u64, Unanswered), at: Option<[f64; 3]>) -> String {
    let place = at.map_or(String::new(), |p| {
        let [x, y, z] = p.map(|c| c * 1e3);
        format!(" at ({x:.3}, {y:.3}, {z:.3}) mm in the coordinates of the nominal")
    });
    format!(
        "no deviation is known for at least {count} of {compared} points, too many for a comparison. The first is point \
         {first}{place}: {}. Look at the nominal there, or compare without that part of the scan or with other faces \
         (--actual-selection, --nominal-selection)",
        in_words(why)
    )
}

/// The sentence and the numbers for the points where the search for the nearest point had no answer.
fn no_answer(field: &DeviationField, compared: u64, place: impl Fn(u64) -> Option<[f64; 3]>) -> (String, CValue) {
    let lost = field.not_judged();
    let limit = field.not_judged_limit();
    let share = lost.len() as f64 / compared.max(1) as f64;
    let mut why: Vec<(Unanswered, u64)> = Vec::new();
    for &(_, w) in lost {
        match why.iter_mut().find(|x| x.0 == w) {
            Some(x) => x.1 += 1,
            None => why.push((w, 1)),
        }
    }
    let at: Vec<(u64, [f64; 3])> = lost.iter().filter_map(|&(i, _)| Some((i, place(i)?))).collect();
    let whole = places(at.iter().copied(), f64::MAX).first().map_or(0.0, Place::size);
    let reach = if whole * PLACE_REL > 1e-3 { whole * PLACE_REL } else { 1e-3 };
    let found = places(at.iter().copied(), reach);
    let mut sentence = format!(
        "{} of {compared} points ({:.2} %) were not judged: {}. No deviation is known there and they are within no \
         limits. More than {limit} would have ended the comparison.",
        lost.len(),
        share * 100.0,
        why.iter().map(|(w, n)| format!("{} ({n})", in_words(*w))).collect::<Vec<_>>().join(", ")
    );
    if let Some(most) = found.first() {
        let [x, y, z] = most.centre().map(|c| c * 1e3);
        sentence.push_str(&format!(
            " Places: {}; the one with the most points has {}, is {:.3} mm wide, and lies at \
             ({x:.3}, {y:.3}, {z:.3}) mm in the coordinates of the nominal.",
            found.len(),
            most.count,
            most.size() * 1e3
        ));
    }
    let points = lost.iter().take(LISTED).map(|&(i, why)| {
        let mut row = vec![("index", num(i)), ("reason", text(why.code()))];
        row.extend(place(i).map(|p| ("point", vector(p))));
        object(row)
    });
    let list = found.iter().take(LISTED).map(|p| {
        obj([
            ("centre", vector(p.centre())),
            ("count", num(p.count)),
            ("first", num(p.first)),
            ("size", CValue::Num(p.size())),
        ])
    });
    let told = obj([
        ("count", num(lost.len() as u64)),
        ("limit", num(limit)),
        ("places", CValue::Arr(list.collect())),
        ("points", CValue::Arr(points.collect())),
        ("reasons", object(why.iter().map(|&(w, n)| (w.code(), num(n))).collect())),
        ("share", CValue::Num(share)),
    ]);
    (sentence, told)
}

/// Why points beside what a scan is compared with have no deviation, as a sentence; `None` where there are none. A
/// cloud has no edge that could be looked at: there it is told from the points around, and uneven ones look the same.
pub fn beyond_edge(field: &DeviationField) -> Option<&'static str> {
    if field.beyond_edge() == 0 {
        return None;
    }
    Some(if field.provenance().nominal_kind == fid_geo_types::ElementKind::PointCloud {
        "they lie beyond the edge of the reference, over a hole in it, or where its points are too uneven to judge, as \
         in a line scan or in several scans put into one. A mesh as the reference avoids the last."
    } else {
        "they lie beyond the edge of what the scan is compared with, or over a hole in it, where there is nothing to \
         compare with."
    })
}

/// The same for deviations measured to edges that lie off their faces; `most` is the largest distance of any
/// edge of the nominal.
fn loose_edges(field: &DeviationField, most: Option<f64>) -> Option<(String, CValue)> {
    let loose = field.at_loose_edges();
    let largest = loose.iter().map(|x| x.1).max_by(f64::total_cmp)?;
    let most = most.filter(|m| *m > largest).unwrap_or(largest);
    let sentence = format!(
        "{} deviations were measured to edges that lie off their faces in the nominal, by {:.4} mm at most: they \
         are uncertain by that much. The largest such distance found in the nominal is {:.4} mm.",
        loose.len(),
        largest * 1e3,
        most * 1e3
    );
    // The most uncertain first.
    let mut worst = loose.to_vec();
    worst.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));
    let points = worst.iter().take(LISTED).map(|&(i, off)| obj([("index", num(i)), ("off", CValue::Num(off))]));
    let told = obj([
        ("count", num(loose.len() as u64)),
        ("largest", CValue::Num(largest)),
        ("nominal", CValue::Num(most)),
        ("points", CValue::Arr(points.collect())),
    ]);
    Some((sentence, told))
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
    let aligned = alignment.transform;
    let (field, far, edges_off, (no_side, triangles)) = run_target(
        p,
        nominal,
        target_sel,
        is_actual,
        a.num_or_default("compare.surface_actual", "min_valid_normal_fraction")?,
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
                kernel_version: crate::FIELD_VERSION.into(),
            };
            let edges = match target {
                NominalRef::Cad(c) => Some(c.incidence()),
                _ => None,
            };
            let field = surface(
                Actual { source, normal: &normal, included: &included, alignment },
                target,
                provenance,
                &BatchConfig::default(),
                &stop,
            )
            .map_err(|e| match e {
                fid_scan_cmp::DevError::Field(fid_scan_cmp::FieldError::NotJudged { count, compared, first, why }) => {
                    let at = positions.point(first).and_then(|q| aligned.apply_point(&q).ok());
                    Error::with(e.code(), too_many(count, compared, (first, why), at))
                }
                e => Error::with(e.code(), e.to_string()),
            })?;
            let far = beyond(p, &field, positions, &aligned, target, a.num("max_distance")?)?;
            let told = !field.at_loose_edges().is_empty();
            let off = edges.filter(|_| told).and_then(|c| c.largest_gap()).map(|g| g.0);
            let of_mesh = match target {
                NominalRef::Mesh(m) | NominalRef::ActualMesh(m) => {
                    (m.without_side(), m.target().mesh().triangle_count())
                }
                _ => (0, 0),
            };
            Ok((field, far, off, of_mesh))
        },
    )?;
    let stats = field.stats().map_err(|e| Error::new(e.code()))?;
    let mut entries = vec![
        ("valid", CValue::Num(stats.valid as f64)),
        ("min", sect::optional(stats.min)),
        ("max", sect::optional(stats.max)),
        ("mean", sect::optional(stats.mean)),
        ("excluded", CValue::Num(stats.excluded as f64)),
        ("no_match", CValue::Num(stats.no_match as f64)),
    ];
    // Where the point lies on the nominal, not where the scanner had it.
    let place = |i: u64| {
        let point = match element {
            Element::Cloud(c) => c.data.point(i),
            _ => p.mesh(actual).ok().and_then(|m| m.mesh().vertex(i)),
        };
        aligned.apply_point(&point?).ok()
    };
    let mut attention = Vec::new();
    // What was always sound gets the report it always had, so a journal of before can be replayed.
    let mut told = not_judged(&far);
    if !field.not_judged().is_empty() {
        let compared = stats.valid + stats.no_match;
        let (sentence, lost) = no_answer(&field, compared, place);
        attention.push(sentence);
        let count = field.not_judged().len() as u64;
        let mut all = vec![
            ("count", num(count + far.count)),
            ("no_answer", lost),
            (
                "note",
                text(if far.count > 0 {
                    "no_answer says where and why no deviation is known; the others are too far away"
                } else {
                    "no_answer says where and why no deviation is known"
                }),
            ),
        ];
        if far.count > 0 {
            all.extend(far.largest());
        }
        told = object(all);
    }
    entries.push(("not_judged", told));
    if let Some(sentence) = far.unknown_told() {
        attention.push(sentence);
    }
    if let Some((text, told)) = loose_edges(&field, edges_off) {
        attention.push(text);
        entries.push(("loose_edges", told));
    }
    if no_side > 0 {
        attention.push(format!(
            "{no_side} of the {triangles} triangles of the nominal have no outer side, because some of them are the \
             wrong way round or more than two meet at an edge. Points over them have no value. Repair the mesh, or \
             import a sound one; `mesh check-defects` names the places"
        ));
    }
    if let Some(where_) = beyond_edge(&field) {
        let points = if field.beyond_edge() == 1 { "1 measured point has" } else { "measured points have" };
        let many = if field.beyond_edge() == 1 { String::new() } else { format!("{} ", field.beyond_edge()) };
        let note = format!("{many}{points} no deviation and count under no_match: {where_}");
        attention.push(note.clone());
        entries.push(("beyond_edge", obj([("count", num(field.beyond_edge())), ("note", text(&note))])));
    }
    if !attention.is_empty() {
        entries.push(("attention", CValue::Arr(attention.iter().map(|t| text(t)).collect())));
    }
    let report = sect::told_of(object(entries), stats.valid, stats.no_match);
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
) -> Result<Beyond> {
    let mut far = Beyond { least: limit, ..Beyond::default() };
    for (i, _) in (0u64..).zip(field.statuses()).filter(|(_, s)| **s == DevStatus::NoMatch) {
        if i.is_multiple_of(1024) && p.cancel.is_cancelled() {
            return Err(Error::new("scan.cmp.cancelled"));
        }
        let q = place.apply_point(&points.point(i).ok_or_else(invalid)?).map_err(|_| invalid())?;
        if let Some(d) = further_than(limit, q, nominal)? {
            far.count += 1;
            match d {
                Some(d) => far.most = if d > far.most { d } else { far.most },
                None => far.unknown += 1,
            }
        }
    }
    Ok(far)
}

/// The points that are further from the nominal than the search radius.
#[derive(Default)]
struct Beyond {
    count: u64,
    /// The largest distance that is known, in metres.
    most: f64,
    /// How many of them have no known distance, and what it is at least: the search radius.
    unknown: u64,
    least: f64,
}
impl Beyond {
    /// The largest distance, or what it is at least where some are not known.
    fn largest(&self) -> Vec<(&'static str, CValue)> {
        if self.unknown == 0 {
            return vec![("largest_distance", CValue::Num(self.most))];
        }
        let least = if self.most > self.least { self.most } else { self.least };
        vec![
            ("largest_distance", CValue::Null),
            ("largest_distance_at_least", CValue::Num(least)),
            ("distance_unknown", num(self.unknown)),
        ]
    }

    /// What to tell a person where the largest distance is not known.
    fn unknown_told(&self) -> Option<String> {
        let points = match self.unknown {
            0 => return None,
            1 => "1 measured point that is".to_owned(),
            n => format!("{n} measured points that are"),
        };
        Some(format!(
            "For {points} further from the nominal than the search radius the distance is not known. The largest \
             distance is therefore only given as at least that much."
        ))
    }
}

/// What every stored comparison has as its kernel version. It is part of the digest that a project compares when it
/// computes the comparison again, so it is frozen and does not follow the version of the program: otherwise each
/// release would make all comparisons of before unreadable. The version of the method says what decides the numbers.
const STORED_KERNEL_VERSION: &str = "0.0.1";

/// The largest distance from the nominal that is looked for, in metres.
const FAR: f64 = 1e3;

/// Whether `q` is further than `limit` from the nominal, and then how far; `Some(None)` where that is not known: the
/// nominal has no side at the closest point, or the search for that has no answer.
fn further_than(limit: f64, q: [f64; 3], nominal: NominalRef<'_, '_>) -> Result<Option<Option<f64>>> {
    let within = |max_distance| {
        let params = DevParams { method: Method::Shortest, max_distance, max_angle: std::f64::consts::PI };
        deviation(q, None, nominal, &params).map_err(|e| Error::with(e.code(), e.to_string()))
    };
    if within(limit)? != DevResult::NoMatch(NoMatchReason::BeyondDistance) {
        return Ok(None);
    }
    Ok(Some(if let DevResult::Valid(d) = within(FAR)? { Some(d.abs()) } else { None }))
}

/// Says how many measured points are too far from the nominal to be judged; null when there is none.
fn not_judged(far: &Beyond) -> CValue {
    if far.count == 0 {
        return CValue::Null;
    }
    let note = "these measured points are further from the nominal than the search radius and were not judged: \
                use a larger search radius, or they belong to the table or a fixture";
    let mut all = vec![("count", num(far.count)), ("note", text(note))];
    all.extend(far.largest());
    object(all)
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
