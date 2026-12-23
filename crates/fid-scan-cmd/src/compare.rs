//! Resolve immutable targets and provenance, then invoke the CPU primitives.
use super::*;
use fid_geo_cad::EntityIx;
use fid_geo_dist::{
    places::{places, Place},
    BatchConfig, FaceSetTarget, MeshTarget, SignTarget,
};
use fid_geo_frame::{Rigid, Transform};
use fid_geo_index::PrimitiveBvh;
use fid_geo_types::{FrameRef, Mesh, PointSource};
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
            ("alignment", "id"),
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
            ("alignment?", "id"),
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
        fields: &[("field", "id"), ("bands", "numbers"), ("selection?", "id")],
    },
];
fn invalid() -> Error {
    Error::new("scan.cmp.invalid_parameter")
}
fn selection_digest(s: Option<&[bool]>) -> Option<Digest> {
    s.map(|v| Digest::from_bytes(digest_bytes(&v.iter().copied().map(u8::from).collect::<Vec<_>>()).0))
}
pub const SURFACE_BIN: &str = "compare.surface_bin@1";
impl Project {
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
        let Some(Element::Field { actual, field }) = self.elements.get(&id) else {
            return Err(band::Error::InvalidField);
        };
        if field.digest() != expected {
            return Err(band::Error::Stale);
        }
        let weights =
            self.mesh(*actual).ok().map(|m| band::vertex_weights_cancellable(m.mesh(), cancel)).transpose()?;
        let scalar = band::ScalarField {
            digest: expected,
            values: field.values(),
            status: field.statuses(),
            weights: weights.as_deref(),
        };
        band::surface_bin_cancellable(scalar, bands, selected, cancel)
    }

    pub fn invoke_surface_bin(&self, raw: &[u8], cancel: &dyn Fn() -> bool) -> Result<CValue> {
        let spec = specs().find(|s| s.id == "compare.surface_bin").ok_or_else(invalid)?;
        let params = fid_canon::parse_with_limits(raw, 65536, 6).map_err(|_| invalid())?;
        Ok(bin(self, &Args::new(spec, &params)?, cancel)?.report)
    }
}

fn bin(p: &Project, a: &Args, cancel: &dyn Fn() -> bool) -> Result<Pending> {
    let id = a.id("field")?;
    let Some(Element::Field { actual, field }) = p.elements.get(&id) else {
        return Err(Error::new("scan.cmp.field_not_found"));
    };
    let bands = band::BandSet::new(a.numbers("bands").map_err(|_| Error::new("scan.cmp.bad_band_set"))?, None, None)
        .map_err(|e| Error::new(e.code()))?;
    let selected = p.selection(a, "selection", *actual, "geo.selection.stale")?;
    let binned =
        p.compare_surface_bin(id, field.digest(), &bands, selected, cancel).map_err(|e| Error::new(e.code()))?;
    let bytes = binned.canonical_json().map_err(|e| Error::new(e.code()))?;
    let mut report = fid_canon::parse_with_limits(&bytes, bytes.len(), 8).map_err(|_| invalid())?;
    let chosen = |i: u64| selected.is_none_or(|s| s.get(i as usize) == Some(&true));
    let lost = field.not_judged().iter().filter(|x| chosen(x.0)).count() as u64;
    if let (CValue::Obj(entries), true) = (&mut report, lost > 0) {
        let sentence = format!(
            "{lost} of the points without data were not judged: they are in no bin, within no limits, and not \
             part of the fractions."
        );
        entries.insert("attention".into(), CValue::Arr(vec![text(&sentence)]));
        entries.insert("not_judged".into(), num(lost));
    }
    Ok(Pending { inputs: vec![], outputs: vec![], report })
}
fn run_target<T>(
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
            let target = FaceSetTarget::new(body, *frame, &faces).map_err(|_| invalid())?;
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
            let reference = OrientedCloud::new(cloud, bits, minimum).map_err(|e| Error::new(e.code()))?;
            run(NominalRef::OrientedCloud(&reference))
        }
        _ => {
            let view = p.mesh(id)?;
            let m = view.mesh();
            let restricted;
            let mesh = if let Some(s) = mask {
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

/// The sentence and the numbers for the points that were not judged.
fn not_judged(field: &DeviationField, compared: u64, place: impl Fn(u64) -> Option<[f64; 3]>) -> (String, CValue) {
    let lost = field.not_judged();
    let limit = field.not_judged_limit();
    let at: Vec<(u64, [f64; 3])> = lost.iter().filter_map(|&(i, _)| Some((i, place(i)?))).collect();
    let whole = places(at.iter().copied(), f64::MAX).first().map_or(0.0, Place::size);
    let reach = if whole * PLACE_REL > 1e-3 { whole * PLACE_REL } else { 1e-3 };
    let found = places(at.iter().copied(), reach);
    let mut sentence = format!(
        "{} of {compared} points were not judged: no deviation is known there and they are within no limits. \
         More than {limit} would have ended the comparison.",
        lost.len()
    );
    if let Some(most) = found.first() {
        let [x, y, z] = most.centre().map(|c| c * 1e3);
        sentence.push_str(&format!(
            " Places: {}; the one with the most points has {}, is {:.3} mm wide, and lies at ({x:.3}, {y:.3}, {z:.3}) mm.",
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
    ]);
    (sentence, told)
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
    let actual = a.id("actual")?;
    let is_actual = id == "compare.surface_actual";
    let nominal = a.id(if is_actual { "reference" } else { "nominal" })?;
    let mut inputs = a.inputs(actual)?;
    inputs.push(nominal);
    let element = p.elements.get(&actual).ok_or_else(invalid)?;
    let stale = "scan.cmp.stale_selection";
    let selected = p.selection(a, "actual_selection", actual, stale)?;
    let target_sel = p.selection(a, "nominal_selection", nominal, stale)?;
    let block = NonZeroUsize::new(16384).ok_or_else(invalid)?;
    let points;
    let mut memory;
    let mut measured = None;
    let (attrs, sparse) = if let Element::Cloud(c) = element {
        memory = c.data.source(block);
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
    let included = |i: u64| {
        selected.is_none_or(|s| s.get(i as usize) == Some(&true))
            && measured.as_ref().is_none_or(|s| s.get(i as usize) == Some(&true))
    };
    let (alignment, alignment_id, alignment_digest) = if a.has("alignment") {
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
    let (field, edges_off) =
        run_target(p, nominal, target_sel, is_actual, a.num("min_valid_normal_fraction").unwrap_or(0.95), |target| {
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
            let edges = match target {
                NominalRef::Cad(c) => Some(c.incidence()),
                _ => None,
            };
            let field = surface(
                Actual { source, normal: &normal, included: &included, alignment },
                target,
                provenance,
                &BatchConfig::default(),
                &AtomicBool::new(false),
            )
            .map_err(|e| Error::with(e.code(), e.to_string()))?;
            let told = !field.at_loose_edges().is_empty();
            let off = edges.filter(|_| told).and_then(|c| c.largest_gap()).map(|g| g.0);
            Ok((field, off))
        })?;
    let stats = field.stats().map_err(|e| Error::new(e.code()))?;
    let mut entries = vec![
        ("valid", CValue::Num(stats.valid as f64)),
        ("excluded", CValue::Num(stats.excluded as f64)),
        ("no_match", CValue::Num(stats.no_match as f64)),
    ];
    let place = |i: u64| match element {
        Element::Cloud(c) => c.data.point(i),
        _ => p.mesh(actual).ok().and_then(|m| m.mesh().vertex(i)),
    };
    let mut attention = Vec::new();
    // What was always sound gets the report it always had, so a journal of before can be replayed.
    if !field.not_judged().is_empty() {
        let (text, told) = not_judged(&field, stats.valid + stats.no_match, place);
        attention.push(text);
        entries.push(("not_judged", told));
    }
    if let Some((text, told)) = loose_edges(&field, edges_off) {
        attention.push(text);
        entries.push(("loose_edges", told));
    }
    if !attention.is_empty() {
        entries.push(("attention", CValue::Arr(attention.iter().map(|t| text(t)).collect())));
    }
    let report = object(entries);
    Ok(Pending { inputs, outputs: vec![Element::Field { actual, field: Box::new(field) }], report })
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
