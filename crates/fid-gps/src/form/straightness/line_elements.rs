//! Line-element straightness (spec node `GDT.FORM.STRAIGHT.LINEEL`): the form core with element
//! `Line2d` on each line element of a surface, and the largest element value as the value of the
//! characteristic.
//!
//! The chain's extraction step says where the elements are, with every value it needs
//! ([`LineElementSpec`]); nothing is assumed. Element `k` lies in the plane with normal
//! `plane_normal` at the signed distance `k * spacing` from `origin`. Its points are those whose
//! distance to that plane is at most the band half-width, in point order, projected onto it. Bands
//! may overlap. Where the surface is not perpendicular to the cutting planes, its slope across the
//! band shows as form, so the band should be narrow.
//!
//! `line_direction` only sets the first coordinate axis in the plane. The zone is free to turn, so
//! the values do not depend on it.

use crate::dmt::{Operator, OperatorChain, OperatorKind, Param};
use crate::form::round::{cross, dot, hex, object};
use crate::form::steps::{check_fit, check_steps, Step};
use crate::form::{evaluate_form, FitProvider, FormAssociation, FormElement, FormError, FormFlag, FormPayload};
use fid_canon::CValue;
use fid_num::f::sqrt;
use std::fmt;

/// Most line elements of one evaluation.
pub const MAX_LINE_ELEMENTS: i64 = 256;
/// Largest index of an element, either way.
const MAX_INDEX: i64 = 1_000_000;
/// Largest difference from 1 of the length of a direction in the chain.
const UNIT_TOL: f64 = 1e-9;
/// Least sine of the angle between `line_direction` and `plane_normal`.
const MIN_SINE: f64 = 1e-3;

/// The extraction step that cuts line elements. Its parameters are those of [`LineElementSpec`], and
/// optionally `min_points` (per element).
pub const CUT_LINE_ELEMENTS: &str = "syn.extract.line_elements@0.1.0";

const STEPS: [Step<'static>; 7] = [
    (OperatorKind::Partition, "syn.partition.whole_feature@0.1.0", None),
    (OperatorKind::Extraction, CUT_LINE_ELEMENTS, None),
    (OperatorKind::Association, "fit.line2.mz@1.0.0", Some(FormAssociation::MinimumZone)),
    (OperatorKind::Association, "syn.assoc.min_zone@0.1.0", Some(FormAssociation::MinimumZone)),
    (OperatorKind::Association, "fit.line2.ls@1.0.0", Some(FormAssociation::LeastSquares)),
    (OperatorKind::Association, "syn.assoc.least_squares@0.1.0", Some(FormAssociation::LeastSquares)),
    (OperatorKind::Evaluation, "syn.eval.peak_to_valley@0.1.0", None),
];

/// Errors of a line-element evaluation. [`LineElementError::code`] is stable.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LineElementError {
    /// The chain, or a fault that belongs to no element.
    Form(FormError),
    /// A fault in one element, other than too few points.
    Element { element: i64, source: FormError },
    /// The chain does not say how to cut the elements, or leaves out `param`.
    ParamsMissing { param: &'static str },
    /// A parameter of the cut has an impossible value.
    ParamInvalid { param: &'static str },
    /// A direction in the chain is not a unit vector.
    NonUnitDirection { param: &'static str },
    /// No element has enough points.
    NoLineElements,
}

impl LineElementError {
    pub const fn code(&self) -> &'static str {
        match self {
            LineElementError::Form(e) | LineElementError::Element { source: e, .. } => e.code(),
            LineElementError::ParamsMissing { .. } => "extraction_params_missing",
            LineElementError::ParamInvalid { .. } => "extraction_param_invalid",
            LineElementError::NonUnitDirection { .. } => "non_unit_direction",
            LineElementError::NoLineElements => "no_line_elements",
        }
    }
}

impl fmt::Display for LineElementError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            LineElementError::Form(e) => e.fmt(f),
            LineElementError::Element { element, source } => write!(f, "line element {element}: {source}"),
            LineElementError::ParamsMissing { param } => write!(f, "extraction_params_missing{{param: {param}}}"),
            LineElementError::ParamInvalid { param } => write!(f, "extraction_param_invalid{{param: {param}}}"),
            LineElementError::NonUnitDirection { param } => write!(f, "non_unit_direction{{param: {param}}}"),
            LineElementError::NoLineElements => f.write_str("no_line_elements"),
        }
    }
}

impl std::error::Error for LineElementError {}

impl From<FormError> for LineElementError {
    fn from(e: FormError) -> Self {
        LineElementError::Form(e)
    }
}

/// Where the line elements are (lengths in metres). In the chain a vector has the parameters
/// `<name>_x`, `<name>_y` and `<name>_z`, and the elements are either `count` (from 0) or
/// `range_start` and `range_end` (both included).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LineElementSpec {
    /// Unit normal of the cutting planes.
    pub plane_normal: [f64; 3],
    /// A point on the plane of element 0, and the origin of the coordinates in every plane.
    pub origin: [f64; 3],
    pub spacing: f64,
    /// First and last element.
    pub range: (i64, i64),
    pub band_half_width: f64,
    /// Unit vector; its part in the plane is the first coordinate axis.
    pub line_direction: [f64; 3],
}

const NORMAL: [&str; 3] = ["plane_normal_x", "plane_normal_y", "plane_normal_z"];
const ORIGIN: [&str; 3] = ["origin_x", "origin_y", "origin_z"];
const DIRECTION: [&str; 3] = ["line_direction_x", "line_direction_y", "line_direction_z"];
const SCALARS: [&str; 5] = ["band_half_width", "count", "range_end", "range_start", "spacing"];

fn unit(v: [f64; 3], param: &'static str) -> Result<[f64; 3], LineElementError> {
    match sqrt(dot(v, v)) {
        Ok(n) if (n - 1.0).abs() <= UNIT_TOL => Ok(v.map(|x| x / n)),
        _ => Err(LineElementError::NonUnitDirection { param }),
    }
}

impl LineElementSpec {
    /// Reads the cut from the chain's extraction step (`REQ-GDT.FORM.STRAIGHT.LINEEL-004`).
    pub fn from_chain(chain: &OperatorChain) -> Result<LineElementSpec, LineElementError> {
        let cut = |s: &&Operator| s.kind() == OperatorKind::Extraction && s.alg().as_str() == CUT_LINE_ELEMENTS;
        let missing = |param| LineElementError::ParamsMissing { param };
        let invalid = |param| LineElementError::ParamInvalid { param };
        let step = chain.steps().iter().find(cut).ok_or(missing("extraction step"))?;
        let length = |param: &'static str| {
            let value = step.params().get(param).ok_or(missing(param))?;
            value.as_f64().filter(|v| v.is_finite()).ok_or(invalid(param))
        };
        let positive = |param| length(param).and_then(|v| if v > 0.0 { Ok(v) } else { Err(invalid(param)) });
        let vector = |[x, y, z]: [&'static str; 3]| Ok::<_, LineElementError>([length(x)?, length(y)?, length(z)?]);
        let index = |param: &'static str| match step.params().get(param) {
            None => Ok(None),
            Some(Param::Int(n)) if (-MAX_INDEX..=MAX_INDEX).contains(n) => Ok(Some(*n)),
            Some(_) => Err(invalid(param)),
        };
        let plane_normal = unit(vector(NORMAL)?, "plane_normal")?;
        let origin = vector(ORIGIN)?;
        let spacing = positive("spacing")?;
        let range = match (index("count")?, index("range_start")?, index("range_end")?) {
            (Some(count), None, None) => (0, count - 1),
            (None, Some(first), Some(last)) => (first, last),
            (None, None, None) => return Err(missing("count_or_range")),
            (None, None, Some(_)) => return Err(missing("range_start")),
            (None, Some(_), None) => return Err(missing("range_end")),
            _ => return Err(invalid("count_or_range")),
        };
        if !(0..MAX_LINE_ELEMENTS).contains(&(range.1 - range.0)) {
            return Err(invalid("count_or_range"));
        }
        let band_half_width = positive("band_half_width")?;
        let line_direction = unit(vector(DIRECTION)?, "line_direction")?;
        let spec = LineElementSpec { plane_normal, origin, spacing, range, band_half_width, line_direction };
        if !spec.offset(range.0).is_finite() || !spec.offset(range.1).is_finite() {
            return Err(invalid("spacing"));
        }
        spec.axes()?;
        Ok(spec)
    }

    /// Signed distance of the plane of `element` from `origin`.
    fn offset(&self, element: i64) -> f64 {
        element as f64 * self.spacing
    }

    /// The coordinate axes in the planes: `line_direction` made perpendicular to the normal, then
    /// the normal times that.
    pub fn axes(&self) -> Result<([f64; 3], [f64; 3]), LineElementError> {
        let (n, d) = (self.plane_normal, self.line_direction);
        let part = dot(n, d);
        let across = [d[0] - part * n[0], d[1] - part * n[1], d[2] - part * n[2]];
        match sqrt(dot(across, across)) {
            Ok(length) if length >= MIN_SINE => {
                let u = across.map(|x| x / length);
                Ok((u, cross(n, u)))
            }
            _ => Err(LineElementError::ParamInvalid { param: "line_direction" }),
        }
    }
}

/// One line element cut from a surface.
#[derive(Debug, Clone, PartialEq)]
pub struct LineElement {
    pub index: i64,
    /// The points in the plane's coordinates, with `z = 0`.
    pub points: Vec<[f64; 3]>,
    /// Index of each point in the set it was cut from, ascending.
    pub point_indices: Vec<usize>,
}

/// Cuts line elements from one point set, one at a time, so that the points of one only are held:
/// 256 bands may each hold every point.
#[derive(Debug, Clone)]
pub struct LineElements<'a> {
    points: &'a [[f64; 3]],
    spec: LineElementSpec,
    axes: ([f64; 3], [f64; 3]),
    /// Signed distance of each point from the plane of element 0.
    distances: Vec<f64>,
}

impl<'a> LineElements<'a> {
    pub fn new(points: &'a [[f64; 3]], spec: LineElementSpec) -> Result<LineElements<'a>, LineElementError> {
        let axes = spec.axes()?;
        let from_origin = |q: &[f64; 3]| [q[0] - spec.origin[0], q[1] - spec.origin[1], q[2] - spec.origin[2]];
        let distances: Vec<f64> = points.iter().map(|q| dot(from_origin(q), spec.plane_normal)).collect();
        // A coordinate that is not finite never gives a finite distance, not even times 0.
        if distances.iter().any(|d| !d.is_finite()) {
            return Err(FormError::NanInput.into());
        }
        Ok(LineElements { points, spec, axes, distances })
    }

    /// The elements' indices, ascending.
    pub fn indices(&self) -> std::ops::RangeInclusive<i64> {
        self.spec.range.0..=self.spec.range.1
    }

    /// Indices of the points within the band of `element`, ascending.
    fn band(&self, element: i64) -> impl Iterator<Item = usize> + '_ {
        let offset = self.spec.offset(element);
        let inside = move |distance: &f64| (distance - offset).abs() <= self.spec.band_half_width;
        self.distances.iter().enumerate().filter(move |(_, d)| inside(d)).map(|(i, _)| i)
    }

    /// Cuts one element (`REQ-GDT.FORM.STRAIGHT.LINEEL-001`).
    pub fn cut(&self, element: i64) -> LineElement {
        let o = self.spec.origin;
        let point_indices: Vec<usize> = self.band(element).collect();
        let in_plane = |&i: &usize| {
            let q = self.points.get(i)?;
            let w = [q[0] - o[0], q[1] - o[1], q[2] - o[2]];
            Some([dot(w, self.axes.0), dot(w, self.axes.1), 0.0])
        };
        LineElement { index: element, points: point_indices.iter().filter_map(in_plane).collect(), point_indices }
    }
}

/// One evaluated line element.
#[derive(Debug, Clone, PartialEq)]
pub struct EvaluatedElement {
    pub index: i64,
    pub points: usize,
    /// Straightness of the element. Its reference line is in the plane's coordinates; its peak and
    /// valley are indices into the point set the element was cut from.
    pub form: FormPayload,
}

/// An element with too few points.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SkippedElement {
    pub index: i64,
    pub required: usize,
    pub given: usize,
}

/// Result of a line-element evaluation.
#[derive(Debug, Clone, PartialEq)]
pub struct LineElementPayload {
    /// The largest element value (metres).
    pub value_si: f64,
    /// Index of the first element with that value.
    pub attaining_element: i64,
    pub elements: Vec<EvaluatedElement>,
    /// Elements that were not evaluated. The value says nothing about them.
    pub skipped_elements: Vec<SkippedElement>,
    pub spec: LineElementSpec,
}

impl LineElementPayload {
    /// The form of the element with the largest value.
    pub fn worst(&self) -> Option<&EvaluatedElement> {
        self.elements.iter().find(|e| e.index == self.attaining_element)
    }

    /// The flags of any element, and `elements_skipped` when one has too few points.
    pub fn flags(&self) -> Vec<&'static str> {
        let any = |flag| self.elements.iter().any(|e| e.form.flags.contains(&flag));
        let mut flags: Vec<&'static str> = [FormFlag::ConservativeUpperBound, FormFlag::LocalOptimumOnly]
            .into_iter()
            .filter(|&f| any(f))
            .map(FormFlag::as_str)
            .collect();
        if !self.skipped_elements.is_empty() {
            flags.push("elements_skipped");
        }
        flags
    }

    fn spec_value(&self) -> CValue {
        let v3 = |v: [f64; 3]| CValue::Arr(v.into_iter().map(hex).collect());
        object([
            ("band_half_width", hex(self.spec.band_half_width)),
            ("line_direction", v3(self.spec.line_direction)),
            ("origin", v3(self.spec.origin)),
            ("plane_normal", v3(self.spec.plane_normal)),
            ("range_end", CValue::Str(self.spec.range.1.to_string())),
            ("range_start", CValue::Str(self.spec.range.0.to_string())),
            ("spacing", hex(self.spec.spacing)),
        ])
    }

    fn skipped_value(&self) -> CValue {
        let skipped = self.skipped_elements.iter().map(|s| {
            object([
                ("given", CValue::Str(s.given.to_string())),
                ("index", CValue::Str(s.index.to_string())),
                ("reason", CValue::Str("too_few_points".to_owned())),
                ("required", CValue::Str(s.required.to_string())),
            ])
        });
        CValue::Arr(skipped.collect())
    }

    /// Everything, in canonical form: lengths as IEEE-754 bits, counts and indices as decimals.
    pub fn to_cvalue(&self) -> Result<CValue, FormError> {
        let mut elements = Vec::with_capacity(self.elements.len());
        for e in &self.elements {
            elements.push(object([
                ("form", e.form.to_cvalue()?),
                ("index", CValue::Str(e.index.to_string())),
                ("points", CValue::Str(e.points.to_string())),
            ]));
        }
        Ok(object([
            ("attaining_element", CValue::Str(self.attaining_element.to_string())),
            ("elements", CValue::Arr(elements)),
            ("skipped_elements", self.skipped_value()),
            ("spec", self.spec_value()),
        ]))
    }

    /// The cut, the fit used, and each element's value, for the journal event.
    pub fn summary(&self) -> CValue {
        let text = |s: &str| CValue::Str(s.to_owned());
        let of_worst = |f: fn(&FormPayload) -> &str| self.worst().map_or(CValue::Null, |e| text(f(&e.form)));
        let value = |e: &EvaluatedElement| CValue::Arr(vec![CValue::Str(e.index.to_string()), hex(e.form.value_si)]);
        object([
            ("algorithm_id", of_worst(|f| &f.algorithm_id)),
            ("association", of_worst(|f| f.association.as_str())),
            ("attaining_element", CValue::Str(self.attaining_element.to_string())),
            ("elements", CValue::Arr(self.elements.iter().map(value).collect())),
            ("flags", CValue::Arr(self.flags().into_iter().map(text).collect())),
            ("skipped_elements", self.skipped_value()),
            ("spec", self.spec_value()),
        ])
    }
}

/// Cuts line elements from `points` (metres) as `chain` says and evaluates their straightness
/// (`REQ-GDT.FORM.STRAIGHT.LINEEL-001` to `-004`).
pub fn evaluate_line_elements(
    points: &[[f64; 3]],
    chain: &OperatorChain,
    krn: &dyn FitProvider,
) -> Result<LineElementPayload, LineElementError> {
    let spec = LineElementSpec::from_chain(chain)?;
    let names = || NORMAL.iter().chain(&ORIGIN).chain(&DIRECTION).chain(&SCALARS);
    let own =
        |s: &Operator, name: &str, _: &Param| s.alg().as_str() == CUT_LINE_ELEMENTS && names().any(|n| *n == name);
    let required = check_steps(chain, &STEPS, FormElement::Line2d.geometric_min_points(), own)?;
    let cut = LineElements::new(points, spec)?;
    let mut worst: Option<(f64, i64)> = None;
    let mut elements = Vec::new();
    let mut skipped_elements = Vec::new();
    for index in cut.indices() {
        let element = cut.cut(index);
        let given = element.points.len();
        if given < required {
            skipped_elements.push(SkippedElement { index, required, given });
            continue;
        }
        let mut form = evaluate_form(FormElement::Line2d, &element.points, chain, krn)
            .map_err(|source| LineElementError::Element { element: index, source })?;
        check_fit(chain, &form)?;
        for at in [&mut form.peak_index, &mut form.valley_index] {
            if let Some(&i) = element.point_indices.get(*at) {
                *at = i;
            }
        }
        if worst.is_none_or(|(value, _)| form.value_si > value) {
            worst = Some((form.value_si, index));
        }
        elements.push(EvaluatedElement { index, points: given, form });
    }
    let (value_si, attaining_element) = worst.ok_or(LineElementError::NoLineElements)?;
    Ok(LineElementPayload { value_si, attaining_element, elements, skipped_elements, spec })
}
