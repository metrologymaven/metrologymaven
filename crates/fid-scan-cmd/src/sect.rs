//! Section commands (spec nodes `SCAN.SECT.CUT`, `SCAN.SECT.WHISK`, `SCAN.SECT.SLICE`).
//!
//! # The definition text
//!
//! `<kind>:<key>=<value>,...`. A vector is `x/y/z`, a length takes a unit (`10mm`) or is in
//! metres, an angle takes a unit (`5deg`) or is in radians. Directions are brought to unit length.
//!
//! | kind | keys |
//! |---|---|
//! | `single` | `point`, `normal`; or one of `x`, `y`, `z` for a plane across that axis |
//! | `parallel` | the same, with `x0`, `y0`, `z0` for the first plane; `step`; `count` or `extent` |
//! | `radial` | `point`, `axis`, `ref`, `step`; `count` or `sweep` |
//! | `face` | `element` (a CAD body of the project), `id` (its planar face) |
//!
//! Every kind takes `frame`, the frame of the definition. Without it the definition is in the frame
//! of the nominal, or of the actual when there is no nominal.
use super::*;
use fid_fit_cmd::{fit_points, PointsError, FITS};
use fid_geo_cmd::AuthoredLength;
use fid_geo_frame::{AngleUnit, AuthoredQuantity, Transform, Unit};
use fid_geo_types::{FrameRef, PointSource};
use fid_scan_sect::{
    cad::cut_cad,
    cut::{Actual, Curve, CutError, Cutter, Nominal, PlaneSection, Role, SectionElement, Source},
    def,
    slice::{base_point, slabs, Frame2d, SliceElement},
    whisk::{self, SectionStats, WhiskError, WhiskParams},
    ElementRef, FrameId, FromElement, ModelResolver, Parallel, ParallelSpan, Plane, Radial, RadialSpan, SectError,
    SectionDef, SectionKind,
};
use std::num::NonZeroUsize;

pub const SPECS: &[Spec] = &[
    Spec {
        id: "compare.section_create",
        title: "Cut an actual and a nominal with section planes",
        fields: &[
            ("definition", "string"),
            ("actual?", "id"),
            ("nominal?", "id"),
            ("alignment?", "alignment|active"),
            ("chordal_tolerance?", "number"),
            ("slab_thickness?", "number"),
            ("reference_direction?", "string"),
        ],
    },
    Spec {
        id: "compare.section_compare",
        title: "Compare the actual with the nominal section by whiskers",
        fields: &[("section", "id"), ("spacing", "number"), ("max_distance", "number"), ("max_angle?", "number")],
    },
    Spec {
        id: "compare.section_slice_cloud",
        title: "Slice a cloud into slabs around section planes",
        fields: &[
            ("cloud", "id"),
            ("definition", "string"),
            ("thickness", "number"),
            ("reference_direction?", "string"),
        ],
    },
    Spec {
        id: "compare.section_fit_slice",
        title: "Fit a line or a circle to a cloud slice",
        fields: &[("slice", "id"), ("fit", "fit.ls_circle2|fit.ls_line2|circle2d-ls|line2d-ls")],
    },
];

/// Default chordal tolerance of nominal curves in metres (REQ-SCAN.SECT.CUT-004).
const CHORDAL_TOLERANCE: f64 = 1e-6;
/// The algorithm of a section curve through a mesh nominal.
const MESH_ALGORITHM: &str = "scan.sect_cut.mesh@1.0.0";

/// A section with the frame of its coordinates.
#[derive(Debug, Clone, PartialEq)]
pub struct Section {
    pub frame: FrameRef,
    pub element: SectionElement,
}
impl Section {
    pub fn digest(&self) -> Digest {
        let mut bytes = b"fid.scan.section@1".to_vec();
        bytes.extend(self.frame.to_bytes());
        bytes.extend(self.element.digest().to_bytes());
        Digest::from_bytes(digest_bytes(&bytes).0)
    }
}

impl From<SectError> for Error {
    fn from(e: SectError) -> Self {
        Error::with(SectError::CODE, e.to_string())
    }
}
impl From<CutError> for Error {
    fn from(e: CutError) -> Self {
        Error::with(e.code(), e.to_string())
    }
}
impl From<WhiskError> for Error {
    fn from(e: WhiskError) -> Self {
        Error::with(e.code(), e.to_string())
    }
}

fn definition_error(detail: impl Into<String>) -> Error {
    Error::with(SectError::CODE, detail.into())
}
fn mismatch() -> Error {
    Error::new("geo.frame.mismatch")
}

// ------------------------------------------------------------------ definition

fn length(s: &str) -> Result<f64> {
    let bad = || definition_error(format!("length {s:?}"));
    match s.parse::<f64>() {
        Ok(v) => Ok(v),
        Err(_) => Ok(AuthoredLength::parse_str(s).map_err(|_| bad())?.metres),
    }
}
fn angle(s: &str) -> Result<f64> {
    let bad = || definition_error(format!("angle {s:?}"));
    if let Ok(v) = s.parse::<f64>() {
        return Ok(v);
    }
    for unit in AngleUnit::ALL {
        if let Some(n) = s.strip_suffix(unit.symbol()) {
            return Ok(AuthoredQuantity::parse(n.trim(), Unit::Angle(unit)).map_err(|_| bad())?.si());
        }
    }
    Err(bad())
}
fn vector(s: &str, item: impl Fn(&str) -> Result<f64>) -> Result<[f64; 3]> {
    let v = s.split('/').map(item).collect::<Result<Vec<_>>>()?;
    v.try_into().map_err(|_| definition_error(format!("{s:?} is not x/y/z")))
}
/// A direction brought to unit length, so that `1/1/0` can be written.
pub(crate) fn direction(s: &str) -> Result<[f64; 3]> {
    let v = vector(s, |x| x.parse::<f64>().map_err(|_| definition_error(format!("direction {s:?}"))))?;
    let len = fid_num::red::norm2(&v).map_err(|_| definition_error(format!("direction {s:?}")))?;
    if len > 0. {
        Ok(v.map(|x| x / len))
    } else {
        Err(definition_error(format!("direction {s:?} has no length")))
    }
}

struct Keys<'a>(BTreeMap<&'a str, &'a str>);
impl<'a> Keys<'a> {
    fn take(&mut self, key: &str) -> Option<&'a str> {
        self.0.remove(key)
    }
    fn need(&mut self, key: &str) -> Result<&'a str> {
        self.take(key).ok_or_else(|| definition_error(format!("missing {key}")))
    }
    fn count(&mut self) -> Result<Option<u32>> {
        self.take("count").map(|s| s.parse::<u32>().map_err(|_| definition_error(format!("count {s:?}")))).transpose()
    }
    /// `point` and `normal`, or an offset along one coordinate axis.
    fn plane(&mut self, axes: [&str; 3]) -> Result<Plane> {
        for (k, name) in axes.into_iter().enumerate() {
            if let Some(s) = self.take(name) {
                let (mut point, mut normal) = ([0.; 3], [0.; 3]);
                point[k] = length(s)?;
                normal[k] = 1.;
                return Ok(Plane::new(point, normal)?);
            }
        }
        Ok(Plane::new(vector(self.need("point")?, length)?, direction(self.need("normal")?)?)?)
    }
}

/// Reads a definition; `default` is its frame when the text names none.
fn parse_definition(p: &Project, text: &str, default: FrameRef) -> Result<SectionDef> {
    let (kind, rest) = text.split_once(':').ok_or_else(|| definition_error("expected <kind>:<key>=<value>,..."))?;
    let mut keys = Keys(BTreeMap::new());
    for item in rest.split(',') {
        let (k, v) = item.split_once('=').ok_or_else(|| definition_error(format!("{item:?} is not key=value")))?;
        if keys.0.insert(k.trim(), v.trim()).is_some() {
            return Err(definition_error(format!("{k} given twice")));
        }
    }
    let explicit = keys
        .take("frame")
        .map(|s| Uuid::parse(s).map(|u| *u.as_bytes()).map_err(|_| definition_error("frame is not a UUID")))
        .transpose()?;
    let frame = FrameId::from_bytes(explicit.unwrap_or(default.to_bytes()));
    let kind = match kind.trim() {
        "single" => SectionKind::Single(keys.plane(["x", "y", "z"])?),
        "parallel" => {
            let base = keys.plane(["x0", "y0", "z0"])?;
            let step = length(keys.need("step")?)?;
            let span = match keys.count()? {
                Some(k) => ParallelSpan::Count(k),
                None => ParallelSpan::Extent(length(keys.need("extent")?)?),
            };
            SectionKind::Parallel(Parallel::new(base, step, span)?)
        }
        "radial" => {
            let point = vector(keys.need("point")?, length)?;
            let (axis, reference) = (direction(keys.need("axis")?)?, direction(keys.need("ref")?)?);
            let step = angle(keys.need("step")?)?;
            let span = match keys.count()? {
                Some(k) => RadialSpan::Count(k),
                None => RadialSpan::Sweep(angle(keys.need("sweep")?)?),
            };
            SectionKind::Radial(Radial::new(point, axis, reference, step, span)?)
        }
        "face" => {
            let id = Uuid::parse(keys.need("element")?).map_err(|_| definition_error("element is not a UUID"))?;
            let Some(Element::Cad { body, frame }) = p.elements.get(&id) else {
                return Err(definition_error("element is not a CAD body"));
            };
            let name = keys.need("id")?;
            let face = body
                .faces()
                .iter()
                .map(|f| f.id())
                .find(|t| t.to_string() == name)
                .ok_or_else(|| definition_error(format!("no face {name:?}")))?;
            let mut resolver = ModelResolver::new();
            let own = FrameId::from_bytes(frame.to_bytes());
            resolver.add_body(body, own).map_err(|e| definition_error(e.code()))?;
            let element = ElementRef::CadFace { body: *body.id(), face: face.clone() };
            SectionKind::FromElement(FromElement::record(element, &resolver)?)
        }
        other => return Err(definition_error(format!("unknown kind {other:?}"))),
    };
    if let Some(k) = keys.0.keys().next() {
        return Err(definition_error(format!("unknown or surplus key {k:?}")));
    }
    Ok(SectionDef::new(frame, kind)?)
}

fn planes(p: &Project, d: &SectionDef, a: &Args) -> Result<Vec<(Plane, Frame2d)>> {
    let mut resolver = ModelResolver::new();
    if let SectionKind::FromElement(from) = d.kind() {
        for el in p.elements.values() {
            if let (Element::Cad { body, frame }, ElementRef::CadFace { body: want, .. }) = (el, from.element()) {
                if body.id() == want {
                    let own = FrameId::from_bytes(frame.to_bytes());
                    resolver.add_body(body, own).map_err(|e| definition_error(e.code()))?;
                    break;
                }
            }
        }
    }
    let reference =
        if a.has("reference_direction") { Some(direction(a.string("reference_direction")?)?) } else { None };
    def::expand(d, &resolver)?
        .into_iter()
        .map(|plane| Ok((plane, Frame2d::new(&plane, base_point(d, &plane), reference)?)))
        .collect()
}

// ------------------------------------------------------------------ commands

pub(super) fn run(p: &Project, id: &str, a: &Args, stream: Option<&mut dyn PointSource>) -> Result<Pending> {
    match id {
        "compare.section_create" => create(p, a, stream),
        "compare.section_compare" => compare(p, a),
        "compare.section_slice_cloud" => slice(p, a, stream),
        "compare.section_fit_slice" => fit(p, a),
        _ => Err(bad()),
    }
}

fn frame_of(p: &Project, id: Uuid) -> Result<FrameRef> {
    match p.elements.get(&id) {
        Some(Element::Cloud(c)) => Ok(c.data.frame()),
        Some(Element::Cad { frame, .. }) => Ok(*frame),
        Some(Element::Mesh(_) | Element::DerivedMesh(_)) => Ok(p.mesh(id)?.mesh().frame()),
        _ => Err(Error::new("scan.sect.bad_source")),
    }
}
fn check(p: &Project) -> Result<()> {
    if p.cancel.is_cancelled() {
        Err(CutError::Cancelled.into())
    } else {
        Ok(())
    }
}
fn digest_of(p: &Project, id: Uuid) -> Result<Digest> {
    Ok(p.elements.get(&id).ok_or_else(|| Error::new("scan.sect.bad_source"))?.digest())
}
fn positive(a: &Args, key: &str, default: f64) -> Result<f64> {
    let v = if a.has(key) { a.num(key)? } else { default };
    if v > 0. {
        Ok(v)
    } else {
        Err(Error::with("scan.sect.bad_definition", format!("{key} must be positive")))
    }
}
fn with_points<T>(
    p: &Project,
    id: Uuid,
    stream: Option<&mut dyn PointSource>,
    run: impl FnOnce(&mut dyn PointSource) -> Result<T>,
) -> Result<T> {
    match stream {
        Some(s) => run(s),
        None => run(&mut p.cloud(id)?.data.source(NonZeroUsize::new(16384).ok_or_else(bad)?)),
    }
}
fn source_error(e: Error) -> Error {
    if e.code == "scan.cloud.not_found" {
        Error::new("scan.sect.bad_source")
    } else {
        e
    }
}

fn create(p: &Project, a: &Args, stream: Option<&mut dyn PointSource>) -> Result<Pending> {
    let optional = |key: &str| if a.has(key) { a.id(key).map(Some) } else { Ok(None) };
    let (actual, nominal, alignment) = (optional("actual")?, optional("nominal")?, a.alignment()?);
    if actual.is_none() && nominal.is_none() {
        return Err(Error::new("scan.sect.no_source"));
    }
    let chordal_tolerance = positive(a, "chordal_tolerance", CHORDAL_TOLERANCE)?;
    let mut inputs = Vec::new();
    let mut sources = Vec::new();
    let mut add = |role: Role, id: Uuid| -> Result<()> {
        // One element may be both sides, but it is one input.
        if !inputs.contains(&id) {
            inputs.push(id);
        }
        sources.push(Source { role, element: *id.as_bytes(), digest: digest_of(p, id)? });
        Ok(())
    };
    let mut pose = None;
    let mut actual_frame = None;
    if let Some(id) = actual {
        add(Role::Actual, id)?;
        actual_frame = Some(frame_of(p, id)?);
    }
    if let Some(id) = nominal {
        add(Role::Nominal, id)?;
    }
    if let Some(id) = alignment {
        add(Role::Alignment, id)?;
        let Some(Element::Alignment { from, to, pose: rigid }) = p.elements.get(&id) else {
            return Err(Error::new("scan.sect.bad_source"));
        };
        if actual_frame != Some(*from) {
            return Err(mismatch());
        }
        actual_frame = Some(*to);
        pose = Some(Transform::Rigid(*rigid));
    }
    let nominal_frame = nominal.map(|id| frame_of(p, id)).transpose()?;
    let frame = nominal_frame.or(actual_frame).ok_or_else(|| Error::new("scan.sect.no_source"))?;
    let definition = parse_definition(p, a.string("definition")?, frame)?;
    let own = definition.frame().to_bytes();
    if [nominal_frame, actual_frame].into_iter().flatten().any(|f| f.to_bytes() != own) {
        return Err(mismatch());
    }
    let planes = planes(p, &definition, a)?;
    let mut sections: Vec<PlaneSection> = planes
        .iter()
        .map(|(plane, frame)| PlaneSection { plane: *plane, frame: *frame, actual: None, nominal: None })
        .collect();
    let place = |q: &[f64; 3]| match &pose {
        Some(t) => t.apply_point(q).ok(),
        None => Some(*q),
    };
    let mut slab_thickness = None;
    let mut skipped = 0;
    if let Some(id) = actual {
        if matches!(p.elements.get(&id), Some(Element::Cloud(_))) {
            let thickness = a.num("slab_thickness").map_err(|_| CutError::BadThickness)?;
            slab_thickness = Some(thickness);
            let cancel = || p.cancel.is_cancelled();
            let found = with_points(p, id, stream, |s| Ok(slabs(s, &planes, thickness, &place, &cancel)?))?;
            let cloud = p.cloud(id)?;
            let known = cloud.sparse.is_some() || cloud.data.attributes().normal.is_some();
            let normal = |i: u64| {
                let n = match &cloud.sparse {
                    Some(n) => n.vectors.get(i as usize).copied().flatten(),
                    None => cloud.data.attributes().normal_at(i),
                }?;
                pose.as_ref().map_or(Some(n), |t| t.apply_dir(&n).ok())
            };
            for (section, mut slab) in sections.iter_mut().zip(found) {
                if known {
                    slab.set_normals(&section.plane, &normal);
                }
                section.actual = Some(Actual::Points(slab));
            }
        } else {
            // A filled hole is not measured data (REQ-SCAN.MESHOP.PROV): it leaves a gap.
            let view = p.mesh(id).map_err(|_| Error::new("scan.sect.bad_source"))?;
            let cutter = Cutter::new(view.mesh(), &place, &|t| view.synthesized(t) == Some(true))?;
            skipped = cutter.skipped();
            for section in &mut sections {
                check(p)?;
                section.actual = Some(Actual::Curves(cutter.cut(&section.plane)?));
            }
        }
    }
    if let Some(id) = nominal {
        if let Some(Element::Cad { body, .. }) = p.elements.get(&id) {
            for section in &mut sections {
                check(p)?;
                section.nominal = Some(cut_cad(body, &section.plane, chordal_tolerance)?);
            }
        }
        let cutter = match p.elements.get(&id) {
            Some(Element::Cad { .. }) => None,
            Some(Element::Mesh(_) | Element::DerivedMesh(_)) => {
                Some(Cutter::new(p.mesh(id)?.mesh(), &|q| Some(*q), &|_| false)?)
            }
            _ => return Err(Error::new("scan.sect.bad_source")),
        };
        for (section, cutter) in sections.iter_mut().zip(std::iter::repeat(&cutter)) {
            let Some(cutter) = cutter else { break };
            check(p)?;
            section.nominal = Some(Nominal {
                curves: cutter.cut(&section.plane)?,
                construction: "mesh_nominal".into(),
                algorithm: MESH_ALGORITHM.into(),
            });
        }
    }
    let element = SectionElement {
        def_digest: def::digest(&definition),
        definition: def::canonical_json(&definition),
        sources,
        chordal_tolerance,
        slab_thickness,
        planes: sections,
    };
    let rows = element.planes.iter().map(plane_report).collect::<Result<Vec<_>>>()?;
    let report = obj([
        ("definition_digest", text(element.def_digest.as_str())),
        ("planes", CValue::Arr(rows)),
        ("skipped_triangles", CValue::Num(skipped as f64)),
    ]);
    Ok(Pending { inputs, outputs: vec![Element::Section(Box::new(Section { frame, element }))], report, effect: None })
}

pub(crate) fn numbers(v: &[f64]) -> CValue {
    CValue::Arr(v.iter().map(|x| CValue::Num(x + 0.)).collect())
}
fn curve_rows(curves: &[Curve]) -> Result<CValue> {
    let rows = curves
        .iter()
        .map(|c| {
            let mut lengths = Vec::with_capacity(c.normals.len());
            for (a, b) in (0..c.normals.len()).filter_map(|i| c.segment(i)) {
                let d = [b[0] - a[0], b[1] - a[1], b[2] - a[2]];
                lengths.push(fid_num::red::norm2(&d).map_err(|_| CutError::NonFinite)?);
            }
            Ok(obj([
                ("closed", CValue::Bool(c.closed)),
                ("vertices", CValue::Num(c.points.len() as f64)),
                ("length_m", CValue::Num(fid_num::red::sum(&lengths).map_err(|_| CutError::NonFinite)?)),
            ]))
        })
        .collect::<Result<Vec<_>>>()?;
    Ok(CValue::Arr(rows))
}
fn plane_report(p: &PlaneSection) -> Result<CValue> {
    let mut row = BTreeMap::from([
        ("point".to_string(), numbers(&p.plane.point())),
        ("normal".to_string(), numbers(&p.plane.normal())),
    ]);
    match &p.actual {
        Some(Actual::Curves(c)) => {
            row.insert("actual_curves".into(), curve_rows(c)?);
        }
        Some(Actual::Points(s)) => {
            row.insert("actual_points".into(), CValue::Num(s.len() as f64));
        }
        None => {}
    }
    if let Some(n) = &p.nominal {
        row.insert("nominal_curves".into(), curve_rows(&n.curves)?);
        row.insert("nominal_construction".into(), text(&n.construction));
        row.insert("nominal_algorithm".into(), text(&n.algorithm));
    }
    Ok(CValue::Obj(row))
}

pub(crate) fn optional(v: Option<f64>) -> CValue {
    v.map_or(CValue::Null, |x| CValue::Num(x + 0.))
}
/// With two decimals, never more than it is.
pub(crate) fn rounded_down(x: f64) -> String {
    let cut = format!("{x:.6}");
    cut.get(..cut.len().saturating_sub(4)).unwrap_or(&cut).to_owned()
}
/// Adds to a report how many places its smallest, largest and mean value stand for, where some have none. The element
/// itself has the numbers and stays as it was.
pub(crate) fn told_of(report: CValue, valid: u64, without: u64) -> CValue {
    let CValue::Obj(mut all) = report else { return report };
    if without > 0 {
        let of = valid + without;
        let said = if valid == 0 {
            format!("none of the {of} has a value")
        } else {
            format!(
                "the smallest, largest and mean value are of {valid} of {of}; {without} have none, and a smaller or \
                 larger one can be among them"
            )
        };
        all.insert("statistics_of".into(), text(&said));
    }
    CValue::Obj(all)
}
fn stats_row(s: &SectionStats) -> CValue {
    let row = obj([
        ("min", optional(s.min)),
        ("max", optional(s.max)),
        ("mean", optional(s.mean)),
        ("rms", optional(s.rms)),
        ("valid", CValue::Num(s.valid as f64)),
        ("no_match", CValue::Num(s.no_match as f64)),
    ]);
    told_of(row, s.valid, s.no_match)
}

fn compare(p: &Project, a: &Args) -> Result<Pending> {
    let id = a.id("section")?;
    let Some(Element::Section(section)) = p.elements.get(&id) else {
        return Err(Error::new("scan.sect.section_not_found"));
    };
    let params = WhiskParams {
        spacing: a.num("spacing")?,
        max_distance: a.num("max_distance")?,
        max_angle: if a.has("max_angle") { a.num("max_angle")? } else { WhiskParams::DEFAULT_MAX_ANGLE },
    };
    let result = whisk::compare(&section.element, section.frame, &params, &|| p.cancel.is_cancelled())?;
    let rows = result.planes.iter().map(|p| stats_row(&p.stats)).collect();
    let report = obj([("algorithm", text(whisk::ALGORITHM)), ("planes", CValue::Arr(rows))]);
    let outputs = vec![Element::SectionComparison { section: id, comparison: Box::new(result) }];
    Ok(Pending { inputs: vec![id], outputs, report, effect: None })
}

fn slice(p: &Project, a: &Args, stream: Option<&mut dyn PointSource>) -> Result<Pending> {
    let id = a.id("cloud")?;
    let cloud = p.cloud(id).map_err(source_error)?;
    let definition = parse_definition(p, a.string("definition")?, cloud.data.frame())?;
    if definition.frame().to_bytes() != cloud.data.frame().to_bytes() {
        return Err(mismatch());
    }
    let planes = planes(p, &definition, a)?;
    let thickness = a.num("thickness")?;
    let found =
        with_points(p, id, stream, |s| Ok(slabs(s, &planes, thickness, &|q| Some(*q), &|| p.cancel.is_cancelled())?))?;
    let (cloud_digest, def_digest) = (cloud.digest(), def::digest(&definition));
    let mut rows = Vec::new();
    let mut outputs = Vec::new();
    for ((plane, frame), slab) in planes.into_iter().zip(found) {
        rows.push(obj([
            ("point", numbers(&plane.point())),
            ("normal", numbers(&plane.normal())),
            ("points", CValue::Num(slab.len() as f64)),
        ]));
        let slice = SliceElement { plane, frame, thickness, slab, cloud_digest, def_digest };
        outputs.push(Element::Slice(Box::new(slice)));
    }
    let report = obj([("definition_digest", text(def_digest.as_str())), ("slices", CValue::Arr(rows))]);
    Ok(Pending { inputs: vec![id], outputs, report, effect: None })
}

/// Runs the KRN fit command's own computation on the slice points (REQ-SCAN.SECT.SLICE-004). A bus
/// handler cannot submit a second command, so the fit is part of this command's journal entry, which
/// records the fit command ID and, in the value, the algorithm ID.
fn fit(p: &Project, a: &Args) -> Result<Pending> {
    let id = a.id("slice")?;
    let Some(Element::Slice(slice)) = p.elements.get(&id) else {
        return Err(Error::new("scan.sect.slice_not_found"));
    };
    let primitive = match a.string("fit")? {
        "fit.ls_circle2" | "circle2d-ls" => "circle2",
        _ => "line2",
    };
    let command = FITS.iter().find(|c| c.primitive.slug() == primitive).ok_or_else(bad)?;
    let call = obj([("plane_point", numbers(&slice.frame.origin)), ("plane_normal", numbers(&slice.plane.normal()))]);
    let value = fit_points(command, &slice.points_3d(), &call, &id, &slice.digest()).map_err(|e| match e {
        PointsError::Fit(e) => Error::with(e.code(), e.to_string()),
        PointsError::Call(e) => Error::with("scan.sect.bad_fit", format!("{e:?}")),
    })?;
    let CValue::Obj(fields) = &value else { return Err(bad()) };
    let get = |k: &str| fields.get(k).cloned().unwrap_or(CValue::Null);
    let command = format!("fit.ls_{primitive}@1");
    let report = obj([
        ("algorithm", get("algorithm")),
        ("feature", get("feature")),
        ("fit", text(&command)),
        ("frame", get("frame")),
        ("slice", text(&id.to_string())),
        ("stats", get("stats")),
    ]);
    let value = obj([("fit", text(&command)), ("result", value)]);
    let outputs = vec![Record::element("slice_fit", id, value)?];
    Ok(Pending { inputs: vec![id], outputs, report, effect: None })
}
