//! Roundness, or circularity (spec node `GDT.FORM.ROUND`): the form core with element `Circle2d`
//! on each cross-section, and the largest section value as the value of the characteristic.
//!
//! **Given sections.** Each is a point set with `x`, `y` in the section plane and one common `z`,
//! which is the section's position. [`level_section`] makes one of a section measured askew.
//!
//! **Sections cut from a 3D set.** The chain's extraction step names the cut, with every value it
//! needs ([`SectionSpec`]). The reference axis is the least-squares cylinder's. A section is the
//! plane perpendicular to that axis through the point where the axis has the section's position
//! as its coordinate `along`; its points are those within the band half-width of the plane, in
//! point order, projected onto it. So a position means the same whichever way the fitted axis
//! points and wherever on it the fit puts its reference point. Bands may overlap.
//!
//! A cone is not offered as reference: its radius changes across the band, which would be reported
//! as roundness.

use super::steps::{check_fit, check_steps, Step};
use super::{evaluate_form, flatten_3d, FitProvider, FormAssociation, FormElement, FormError, FormFlag, FormPayload};
use crate::dmt::{Operator, OperatorChain, OperatorKind, Param};
use fid_canon::CValue;
use fid_fit::contract::{Constraint, FitError, FitParams, FittedFeature, Method, PointsView};
use fid_fit::ls_cyl;
use fid_num::f::sqrt;
use std::borrow::Cow;
use std::collections::BTreeMap;
use std::fmt;

/// Most sections of one evaluation.
pub const MAX_SECTIONS: usize = 256;

/// The extraction step that cuts sections from a 3D set. Its parameters are those of
/// [`SectionSpec`], all required, and optionally `min_points` (per section).
pub const CUT_SECTIONS: &str = "syn.extract.sections@0.1.0";

/// The only value of the cut's parameter `axis_fit`: the least-squares cylinder.
pub const AXIS_FIT: &str = "fit.cylinder.ls";
/// The version of that fit which this version of [`CUT_SECTIONS`] stands for.
const AXIS_FIT_ID: &str = "fit.cylinder.ls@1.0.0";

/// Least cosine between the fitted axis and the coordinate axis positions are measured along.
const MIN_ALONG: f64 = core::f64::consts::FRAC_1_SQRT_2;

/// The steps on one section; the extraction step differs between the two kinds of input.
const fn steps(extraction: &'static str) -> [Step<'static>; 7] {
    [
        (OperatorKind::Partition, "syn.partition.whole_feature@0.1.0", None),
        (OperatorKind::Extraction, extraction, None),
        (OperatorKind::Association, "fit.circle2d.mz_vor@1.0.0", Some(FormAssociation::MinimumZone)),
        (OperatorKind::Association, "syn.assoc.min_zone@0.1.0", Some(FormAssociation::MinimumZone)),
        (OperatorKind::Association, "fit.circle2.ls@1.0.0", Some(FormAssociation::LeastSquares)),
        (OperatorKind::Association, "syn.assoc.least_squares@0.1.0", Some(FormAssociation::LeastSquares)),
        (OperatorKind::Evaluation, "syn.eval.peak_to_valley@0.1.0", None),
    ]
}

const GIVEN_STEPS: [Step<'static>; 7] = steps("syn.extract.all_points@0.1.0");
const CUT_STEPS: [Step<'static>; 7] = steps(CUT_SECTIONS);

/// Errors of a roundness evaluation. [`RoundError::code`] is stable.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RoundError {
    /// The chain, the axis fit, or a fault that belongs to no section.
    Form(FormError),
    /// A fault in one section (zero-based).
    Section { section: usize, source: FormError },
    /// The points of a given section do not share one finite `z`.
    SectionNotPlanar { section: usize },
    /// No section, or more than [`MAX_SECTIONS`].
    SectionCount { given: usize },
    /// The input is a 3D set and the chain does not say how to cut it, or leaves out `param`.
    SectionSpecMissing { param: &'static str },
    /// A parameter of the cut has an impossible value.
    SectionSpecInvalid { param: &'static str },
    /// The fitted axis is no use for cutting sections.
    AxisRefused { reason: &'static str },
}

impl RoundError {
    pub const fn code(&self) -> &'static str {
        match self {
            RoundError::Form(e) | RoundError::Section { source: e, .. } => e.code(),
            RoundError::SectionNotPlanar { .. } => "section_not_planar",
            RoundError::SectionCount { .. } => "section_count",
            RoundError::SectionSpecMissing { .. } => "section_spec_missing",
            RoundError::SectionSpecInvalid { .. } => "section_spec_invalid",
            RoundError::AxisRefused { .. } => "axis_refused",
        }
    }
}

impl fmt::Display for RoundError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            RoundError::Form(e) => e.fmt(f),
            RoundError::Section { section, source } => write!(f, "section {section}: {source}"),
            RoundError::SectionNotPlanar { section } => write!(f, "section_not_planar{{{section}}}"),
            RoundError::SectionCount { given } => write!(f, "section_count{{given={given}, max={MAX_SECTIONS}}}"),
            RoundError::SectionSpecMissing { param } => write!(f, "section_spec_missing{{{param}}}"),
            RoundError::SectionSpecInvalid { param } => write!(f, "section_spec_invalid{{{param}}}"),
            RoundError::AxisRefused { reason } => write!(f, "axis_refused{{{reason}}}"),
        }
    }
}

impl std::error::Error for RoundError {}

impl From<FormError> for RoundError {
    fn from(e: FormError) -> Self {
        RoundError::Form(e)
    }
}

/// A coordinate axis of the point set's frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Along {
    X,
    Y,
    Z,
}

impl Along {
    pub const fn as_str(self) -> &'static str {
        match self {
            Along::X => "x",
            Along::Y => "y",
            Along::Z => "z",
        }
    }

    const fn index(self) -> usize {
        match self {
            Along::X => 0,
            Along::Y => 1,
            Along::Z => 2,
        }
    }
}

/// How to cut sections from a 3D set: `count` planes, at `first`, `first + spacing` and so on
/// (metres) along one coordinate axis, each taking the points within `band_half_width`. The
/// parameter `axis_fit` must be [`AXIS_FIT`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SectionSpec {
    pub along: Along,
    pub first: f64,
    pub spacing: f64,
    pub count: usize,
    pub band_half_width: f64,
}

const CUT_PARAMS: [&str; 6] = ["along", "axis_fit", "band_half_width", "count", "first", "spacing"];

impl SectionSpec {
    /// Reads the cut from the chain's extraction step.
    pub fn from_chain(chain: &OperatorChain) -> Result<SectionSpec, RoundError> {
        let cut = |s: &&Operator| s.kind() == OperatorKind::Extraction && s.alg().as_str() == CUT_SECTIONS;
        let step = chain.steps().iter().find(cut).ok_or(RoundError::SectionSpecMissing { param: "extraction step" })?;
        let get = |param| step.params().get(param).ok_or(RoundError::SectionSpecMissing { param });
        let invalid = |param| RoundError::SectionSpecInvalid { param };
        let length = |param| get(param)?.as_f64().filter(|v| v.is_finite()).ok_or(invalid(param));
        let positive = |param| length(param).and_then(|v| if v > 0.0 { Ok(v) } else { Err(invalid(param)) });
        match get("axis_fit")? {
            Param::Token(t) if t == AXIS_FIT => {}
            _ => return Err(invalid("axis_fit")),
        }
        let along = match get("along")? {
            Param::Token(t) if t == "x" => Along::X,
            Param::Token(t) if t == "y" => Along::Y,
            Param::Token(t) if t == "z" => Along::Z,
            _ => return Err(invalid("along")),
        };
        let count = match get("count")? {
            Param::Int(n) => usize::try_from(*n).ok().filter(|n| (1..=MAX_SECTIONS).contains(n)),
            _ => None,
        };
        let spec = SectionSpec {
            along,
            first: length("first")?,
            spacing: positive("spacing")?,
            count: count.ok_or(invalid("count"))?,
            band_half_width: positive("band_half_width")?,
        };
        // The last two positions must differ: a tiny spacing would cut one section many times.
        let last = spec.position(spec.count - 1);
        if !last.is_finite() || (spec.count > 1 && last <= spec.position(spec.count - 2)) {
            return Err(invalid("spacing"));
        }
        Ok(spec)
    }

    fn position(&self, section: usize) -> f64 {
        self.first + section as f64 * self.spacing
    }
}

/// Largest distance of a point of a section from the section's plane, as a part of the extent of
/// the section.
pub const MAX_OFF_PLANE: f64 = 0.05;

/// A measured section as [`evaluate_roundness`] takes it. A section whose points have one common
/// `z` is taken as it is. Any other lies askew in the coordinates of the machine, or scatters a
/// little around its plane as every measured section does: its points are projected onto their
/// least-squares plane, `z` becomes 0 and `x` and `y` are coordinates in the plane from the centre
/// of the points. A set that is not nearly plane is `section_not_planar`.
pub fn level_section(points: &[[f64; 3]], section: usize, krn: &dyn FitProvider) -> Result<Vec<[f64; 3]>, RoundError> {
    let first = points.first().map_or(0.0, |p| p[2]);
    if points.iter().all(|p| p[2] == first) {
        return Ok(points.to_vec());
    }
    let fit = |source| RoundError::Section { section, source };
    let plane = krn.fit_least_squares(FormElement::Plane, points).map_err(fit)?;
    let FittedFeature::Plane { p: c, n } = plane.reference else {
        return Err(fit(FormError::FitRefused { code: "not_a_plane" }));
    };
    // An axis of the plane, from the coordinate axis that leans least on the normal.
    let mut k = 0;
    for i in 1..3 {
        if n[i].abs() < n[k].abs() {
            k = i;
        }
    }
    let mut u = n.map(|x| -n[k] * x);
    u[k] += 1.0;
    let norm = sqrt(dot(u, u)).map_err(|_| fit(FormError::NanInput))?;
    let u = u.map(|x| x / norm);
    let v = [n[1] * u[2] - n[2] * u[1], n[2] * u[0] - n[0] * u[2], n[0] * u[1] - n[1] * u[0]];
    let (mut off, mut reach) = (0.0_f64, 0.0_f64);
    let mut out = Vec::with_capacity(points.len());
    for p in points {
        let w = [p[0] - c[0], p[1] - c[1], p[2] - c[2]];
        let q = [dot(u, w), dot(v, w), dot(n, w).abs()];
        let r = sqrt(q[0] * q[0] + q[1] * q[1]).map_err(|_| fit(FormError::NanInput))?;
        if q[2] > off {
            off = q[2];
        }
        if r > reach {
            reach = r;
        }
        out.push([q[0], q[1], 0.0]);
    }
    if off > MAX_OFF_PLANE * reach {
        return Err(RoundError::SectionNotPlanar { section });
    }
    Ok(out)
}

/// The reference axis sections were cut across.
#[derive(Debug, Clone, PartialEq)]
pub struct SectionAxis {
    pub spec: SectionSpec,
    /// Unit direction of the axis, towards growing positions.
    pub direction: [f64; 3],
    /// The section plane's first coordinate axis (unit); the second is `direction` x `u`.
    pub u: [f64; 3],
    pub algorithm_id: String,
    pub local_optimum_only: bool,
}

/// One evaluated section.
#[derive(Debug, Clone, PartialEq)]
pub struct Section {
    /// Position along the axis (metres): the common `z` of a given section.
    pub position: f64,
    /// Origin of the section plane's coordinates; `[0, 0, position]` for a given section.
    pub origin: [f64; 3],
    pub points: usize,
    /// Roundness of the section. Its reference circle is in the section plane; its peak and valley
    /// are indices into the point set the section came from.
    pub form: FormPayload,
}

/// Result of a roundness evaluation.
#[derive(Debug, Clone, PartialEq)]
pub struct RoundPayload {
    /// The largest section value (metres).
    pub value_si: f64,
    /// The first section with that value.
    pub worst_section: usize,
    pub sections: Vec<Section>,
    /// Present when the sections were cut from a 3D set.
    pub axis: Option<SectionAxis>,
}

pub(super) fn hex(v: f64) -> CValue {
    CValue::Str(format!("0x{:016x}", v.to_bits()))
}

pub(super) fn object<const N: usize>(fields: [(&str, CValue); N]) -> CValue {
    CValue::Obj(fields.into_iter().map(|(k, v)| (k.to_owned(), v)).collect::<BTreeMap<_, _>>())
}

impl RoundPayload {
    /// The form of the worst section.
    pub fn worst(&self) -> Option<&Section> {
        self.sections.get(self.worst_section)
    }

    /// Whether any section, or the axis, is flagged as possibly not the global optimum.
    pub fn flags(&self) -> Vec<&'static str> {
        let any = |flag| self.sections.iter().any(|s| s.form.flags.contains(&flag));
        let mut flags: Vec<&'static str> = [FormFlag::ConservativeUpperBound, FormFlag::LocalOptimumOnly]
            .into_iter()
            .filter(|&f| any(f))
            .map(FormFlag::as_str)
            .collect();
        if self.axis.as_ref().is_some_and(|a| a.local_optimum_only) {
            flags.push("axis_local_optimum_only");
        }
        flags
    }

    /// The axis, or null for given sections.
    fn axis_value(&self) -> CValue {
        let v3 = |v: [f64; 3]| CValue::Arr(v.into_iter().map(hex).collect());
        self.axis.as_ref().map_or(CValue::Null, |a| {
            object([
                ("algorithm_id", CValue::Str(a.algorithm_id.clone())),
                ("along", CValue::Str(a.spec.along.as_str().to_owned())),
                ("band_half_width", hex(a.spec.band_half_width)),
                ("direction", v3(a.direction)),
                ("local_optimum_only", CValue::Bool(a.local_optimum_only)),
                ("u", v3(a.u)),
            ])
        })
    }

    /// Everything, in canonical form: lengths as IEEE-754 bits, counts and indices as decimals.
    pub fn to_cvalue(&self) -> Result<CValue, FormError> {
        let mut sections = Vec::with_capacity(self.sections.len());
        for s in &self.sections {
            sections.push(object([
                ("form", s.form.to_cvalue()?),
                ("origin", CValue::Arr(s.origin.into_iter().map(hex).collect())),
                ("points", CValue::Str(s.points.to_string())),
                ("position", hex(s.position)),
            ]));
        }
        Ok(object([
            ("axis", self.axis_value()),
            ("sections", CValue::Arr(sections)),
            ("worst_section", CValue::Str(self.worst_section.to_string())),
        ]))
    }

    /// The axis, the fit used, and each section's position and value, for the journal event.
    pub fn summary(&self) -> CValue {
        let text = |s: &str| CValue::Str(s.to_owned());
        let of_worst = |f: fn(&FormPayload) -> &str| self.worst().map_or(CValue::Null, |s| text(f(&s.form)));
        let sections = self.sections.iter().map(|s| CValue::Arr(vec![hex(s.position), hex(s.form.value_si)])).collect();
        object([
            ("algorithm_id", of_worst(|f| &f.algorithm_id)),
            ("association", of_worst(|f| f.association.as_str())),
            ("axis", self.axis_value()),
            ("flags", CValue::Arr(self.flags().into_iter().map(text).collect())),
            ("sections", CValue::Arr(sections)),
            ("worst_section", CValue::Str(self.worst_section.to_string())),
        ])
    }
}

/// Where a section is: its position and the origin of its plane's coordinates.
struct Plane {
    position: f64,
    origin: [f64; 3],
}

/// Points of one section, in its plane, and where each came from.
struct Cut<'a> {
    points: Cow<'a, [[f64; 3]]>,
    /// Index of each point in the set it came from; empty when that is its own index.
    indices: Vec<usize>,
}

/// Evaluates the roundness of given sections (`REQ-GDT.FORM.ROUND-001`, `-002`).
pub fn evaluate_roundness(
    sections: &[&[[f64; 3]]],
    chain: &OperatorChain,
    krn: &dyn FitProvider,
) -> Result<RoundPayload, RoundError> {
    let required = check_steps(chain, &GIVEN_STEPS, FormElement::Circle2d.geometric_min_points(), |_, _, _| false)?;
    if sections.is_empty() || sections.len() > MAX_SECTIONS {
        return Err(RoundError::SectionCount { given: sections.len() });
    }
    let mut planes = Vec::with_capacity(sections.len());
    for (section, points) in sections.iter().enumerate() {
        let position = points.first().map_or(0.0, |p| p[2]);
        if !position.is_finite() || points.iter().any(|p| p[2] != position) {
            return Err(RoundError::SectionNotPlanar { section });
        }
        planes.push((Plane { position, origin: [0.0, 0.0, position] }, points.len()));
    }
    let cut = |section: usize, _: &Plane| {
        let points = sections.get(section).copied().unwrap_or_default();
        Cut { points: points.into(), indices: Vec::new() }
    };
    evaluate(planes, cut, None, required, chain, krn)
}

/// Cuts sections from a 3D set as the chain says and evaluates their roundness
/// (`REQ-GDT.FORM.ROUND-001` to `-003`).
pub fn evaluate_roundness_3d(
    points: &[[f64; 3]],
    chain: &OperatorChain,
    krn: &dyn FitProvider,
) -> Result<RoundPayload, RoundError> {
    let spec = SectionSpec::from_chain(chain)?;
    let own = |s: &Operator, name: &str, _: &Param| s.alg().as_str() == CUT_SECTIONS && CUT_PARAMS.contains(&name);
    let required = check_steps(chain, &CUT_STEPS, FormElement::Circle2d.geometric_min_points(), own)?;
    if points.iter().flatten().any(|v| !v.is_finite()) {
        return Err(FormError::NanInput.into());
    }
    let (axis, p) = reference_axis(points, spec)?;
    let (d, u, along) = (axis.direction, axis.u, spec.along.index());
    let v = cross(d, u);
    let offset = |q: &[f64; 3], origin: &[f64; 3]| [q[0] - origin[0], q[1] - origin[1], q[2] - origin[2]];
    let in_band = |w: &[f64; 3]| dot(*w, d).abs() <= spec.band_half_width;
    let mut planes = Vec::with_capacity(spec.count);
    for section in 0..spec.count {
        let position = spec.position(section);
        let t = (position - p[along]) / d[along];
        let mut origin = [p[0] + t * d[0], p[1] + t * d[1], p[2] + t * d[2]];
        origin[along] = position;
        let held = points.iter().filter(|q| in_band(&offset(q, &origin))).count();
        planes.push((Plane { position, origin }, held));
    }
    let cut = |_: usize, plane: &Plane| {
        let mut found = Vec::new();
        let mut indices = Vec::new();
        for (i, q) in points.iter().enumerate() {
            let w = offset(q, &plane.origin);
            if in_band(&w) {
                found.push([dot(w, u), dot(w, v), 0.0]);
                indices.push(i);
            }
        }
        Cut { points: found.into(), indices }
    };
    evaluate(planes, cut, Some(axis), required, chain, krn)
}

/// Evaluates the sections one after the other, so that the points of one only are held: 256 bands
/// may each hold every point. `planes` has each section's plane and its number of points.
fn evaluate<'a>(
    planes: Vec<(Plane, usize)>,
    cut: impl Fn(usize, &Plane) -> Cut<'a>,
    axis: Option<SectionAxis>,
    required: usize,
    chain: &OperatorChain,
    krn: &dyn FitProvider,
) -> Result<RoundPayload, RoundError> {
    // Every section is counted before the first fit, which can be slow.
    for (section, &(_, given)) in planes.iter().enumerate() {
        if given < required {
            let source = FormError::TooFewPoints { required, given };
            return Err(RoundError::Section { section, source });
        }
    }
    let mut out = RoundPayload { value_si: 0.0, worst_section: 0, sections: Vec::with_capacity(planes.len()), axis };
    for (section, (plane, _)) in planes.into_iter().enumerate() {
        let cut = cut(section, &plane);
        let in_section = |source| RoundError::Section { section, source };
        let mut form = evaluate_form(FormElement::Circle2d, &cut.points, chain, krn).map_err(in_section)?;
        check_fit(chain, &form)?;
        for index in [&mut form.peak_index, &mut form.valley_index] {
            if let Some(&i) = cut.indices.get(*index) {
                *index = i;
            }
        }
        if form.value_si > out.value_si {
            (out.value_si, out.worst_section) = (form.value_si, section);
        }
        out.sections.push(Section { position: plane.position, origin: plane.origin, points: cut.points.len(), form });
    }
    Ok(out)
}

/// The least-squares cylinder's axis, pointing towards growing `along`, and a point on it.
fn reference_axis(points: &[[f64; 3]], spec: SectionSpec) -> Result<(SectionAxis, [f64; 3]), RoundError> {
    let refused = |code| RoundError::Form(FormError::FitRefused { code });
    let flat = flatten_3d(points);
    let view = PointsView::new(&flat, None).map_err(|e| refused(e.code()))?;
    let mut params = FitParams::new(Method::LeastSquares);
    let fit = match ls_cyl::fit_cylinder(&view, &params, Some(ls_cyl::DEFAULT_SEED)) {
        // The positions say which of the cylinders is meant.
        Err(FitError::AxisAmbiguous { .. }) => {
            let mut near = [0.0; 3];
            near[spec.along.index()] = 1.0;
            params.constraints.push(Constraint::NearAxisDirection(near));
            ls_cyl::fit_cylinder(&view, &params, Some(ls_cyl::DEFAULT_SEED))
        }
        fit => fit,
    }
    .map_err(|e| refused(e.code()))?;
    let FittedFeature::Cylinder { p, mut d, .. } = fit.result.feature else {
        return Err(refused("unexpected_feature"));
    };
    if fit.result.algorithm.to_string() != AXIS_FIT_ID {
        return Err(refused("axis_fit_version"));
    }
    if fit.suspect_axis {
        return Err(RoundError::AxisRefused { reason: "weakly_determined" });
    }
    let along = spec.along.index();
    if d[along] < 0.0 {
        d = d.map(|x| -x);
    }
    if d[along].partial_cmp(&MIN_ALONG) != Some(core::cmp::Ordering::Greater) {
        return Err(RoundError::AxisRefused { reason: "more than 45 degrees from the axis of the positions" });
    }
    // The next coordinate axis, made perpendicular to `d`: at least 45 degrees from `d`, since the
    // squares of the direction's components add up to 1.
    let next = (along + 1) % 3;
    let mut u = d.map(|x| -d[next] * x);
    u[next] += 1.0;
    let norm = sqrt(dot(u, u)).map_err(|_| RoundError::Form(FormError::NanInput))?;
    let axis = SectionAxis {
        spec,
        direction: d,
        u: u.map(|x| x / norm),
        algorithm_id: AXIS_FIT_ID.to_owned(),
        local_optimum_only: fit.local_optimum_only,
    };
    Ok((axis, p))
}

pub(super) fn dot(a: [f64; 3], b: [f64; 3]) -> f64 {
    (a[0] * b[0] + a[1] * b[1]) + a[2] * b[2]
}

pub(super) fn cross(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::panic)]
mod tests {
    use super::*;
    use crate::form::KrnFitProvider;

    /// A section turned out of the coordinate planes keeps the distances between its points, and
    /// scatter across the plane changes them by its square only.
    #[test]
    fn a_section_askew_is_laid_flat() {
        let flat: Vec<[f64; 2]> = (0..12)
            .map(|i| {
                let a = f64::from(i) * std::f64::consts::TAU / 12.0;
                let r = 5e-3 + 1e-5 * f64::from(i % 3);
                [r * a.cos(), r * a.sin()]
            })
            .collect();
        // u = (0.6, 0, 0.8), v = (0, 1, 0), n = (-0.8, 0, 0.6).
        let turned = |off: f64| -> Vec<[f64; 3]> {
            let sign = |i: usize| if i % 2 == 0 { off } else { -off };
            let at = |(i, p): (usize, &[f64; 2])| {
                [0.6 * p[0] - 0.8 * sign(i) + 0.1, p[1] + 0.2, 0.8 * p[0] + 0.6 * sign(i) + 0.3]
            };
            flat.iter().enumerate().map(at).collect()
        };
        for (off, tol) in [(0.0, 1e-15), (1e-6, 1e-9)] {
            let level = level_section(&turned(off), 0, &KrnFitProvider).unwrap();
            for i in 0..12 {
                for j in 0..i {
                    let d = |a: f64, b: f64| (a * a + b * b).sqrt();
                    let want = d(flat[i][0] - flat[j][0], flat[i][1] - flat[j][1]);
                    let got = d(level[i][0] - level[j][0], level[i][1] - level[j][1]);
                    assert!((got - want).abs() < tol, "{got} {want}");
                }
            }
        }
        let ball = [[1.0, 0.0, 0.0], [-1.0, 0.0, 0.1], [0.0, 1.0, 0.9], [0.0, -1.0, 0.0], [0.0, 0.0, 1.0]];
        assert_eq!(level_section(&ball, 2, &KrnFitProvider), Err(RoundError::SectionNotPlanar { section: 2 }));
        let same = [[1.0, 2.0, 3.0], [2.0, 2.0, 3.0]];
        assert_eq!(level_section(&same, 0, &KrnFitProvider).unwrap(), same);
    }
}
