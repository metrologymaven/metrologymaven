//! What every orientation and location result carries (spec node `GDT.LOC.LRES`), pure.
//!
//! [`DrfView`] is a datum reference frame as the evaluators need it: origin, orthonormal axes and
//! the free degrees of freedom. [`drf_deviation`] and [`direction_deviation`] are the two helpers
//! of the leaf, and [`LocPayload`] the one shape of the result.
//!
//! All arithmetic is in the written order (`(x + y) + z` for a dot product), with no fused
//! multiply-add, and every transcendental is `fid_num::f`, so the results are D0. NaN and
//! infinite inputs are errors, and nothing panics.

use crate::drf::build::{DofSet, Drf};
use fid_canon::CValue;
use fid_num::f as numf;
use std::fmt;

/// A point or vector.
pub type V3 = [f64; 3];

/// Largest accepted departure of an axis from unit length, and of two axes from a right angle.
pub const BASIS_TOL: f64 = 1e-12;

/// Errors of the helpers here.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LocError {
    /// `bad_drf_basis`: the axes are not orthonormal within [`BASIS_TOL`].
    BadDrfBasis,
    /// `nan_input`: an input is NaN or infinite, or a result would be.
    NanInput,
}

impl LocError {
    /// The stable code.
    pub const fn code(self) -> &'static str {
        match self {
            LocError::BadDrfBasis => "bad_drf_basis",
            LocError::NanInput => "nan_input",
        }
    }
}

impl fmt::Display for LocError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.code())
    }
}

impl std::error::Error for LocError {}

pub(crate) fn dot(a: V3, b: V3) -> f64 {
    (a[0] * b[0] + a[1] * b[1]) + a[2] * b[2]
}

pub(crate) fn sub(a: V3, b: V3) -> V3 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

pub(crate) fn cross(a: V3, b: V3) -> V3 {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}

pub(crate) fn finite(v: V3) -> bool {
    v.iter().all(|x| x.is_finite())
}

pub(crate) fn norm(a: V3) -> Result<f64, LocError> {
    numf::sqrt(dot(a, a)).ok().filter(|n| n.is_finite()).ok_or(LocError::NanInput)
}

/// A datum reference frame: where it is, how it is turned and what no datum constrains.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DrfView {
    origin: V3,
    axes: [V3; 3],
    free: DofSet,
}

impl DrfView {
    /// The frame with these axes `[x, y, z]`, which have to be orthonormal.
    pub fn new(origin: V3, axes: [V3; 3], free: DofSet) -> Result<DrfView, LocError> {
        if !finite(origin) || !axes.iter().all(|a| finite(*a)) {
            return Err(LocError::NanInput);
        }
        let [x, y, z] = axes;
        for a in axes {
            if (norm(a)? - 1.0).abs() > BASIS_TOL {
                return Err(LocError::BadDrfBasis);
            }
        }
        let right_handed = dot(cross(x, y), z) > 0.0;
        if !right_handed || [dot(x, y), dot(y, z), dot(z, x)].iter().any(|d| d.abs() > BASIS_TOL) {
            return Err(LocError::BadDrfBasis);
        }
        Ok(DrfView { origin, axes, free })
    }

    /// The frame that [`crate::drf::build::build_drf`] made.
    pub fn of(drf: &Drf) -> Result<DrfView, LocError> {
        DrfView::new(drf.origin(), drf.axes(), drf.free())
    }

    /// The origin, in the part frame.
    pub fn origin(&self) -> V3 {
        self.origin
    }

    /// The axes `[x, y, z]`, in the part frame.
    pub fn axes(&self) -> [V3; 3] {
        self.axes
    }

    /// A direction given along the axes, in the part frame.
    pub fn direction_out(&self, v: V3) -> V3 {
        let [x, y, z] = self.axes;
        [0, 1, 2].map(|k| (v[0] * x[k] + v[1] * y[k]) + v[2] * z[k])
    }

    /// The degrees of freedom that no datum constrains.
    pub fn free(&self) -> DofSet {
        self.free
    }

    /// The components of a direction along the axes.
    pub fn direction(&self, v: V3) -> V3 {
        self.axes.map(|a| dot(a, v))
    }

    /// The coordinates of a point in this frame.
    pub fn point(&self, p: V3) -> V3 {
        self.direction(sub(p, self.origin))
    }
}

/// `actual - nominal` along the axes of the frame, for two points of the part frame.
pub fn drf_deviation(actual: V3, nominal: V3, drf: &DrfView) -> Result<V3, LocError> {
    if !finite(actual) || !finite(nominal) {
        return Err(LocError::NanInput);
    }
    let d = drf.direction(sub(actual, nominal));
    if finite(d) {
        Ok(d)
    } else {
        Err(LocError::NanInput)
    }
}

/// The angle between two unit directions, `atan2(|a x b|, a . b)`, in radians.
pub fn direction_deviation(a: V3, b: V3) -> Result<f64, LocError> {
    if !finite(a) || !finite(b) {
        return Err(LocError::NanInput);
    }
    numf::atan2(norm(cross(a, b))?, dot(a, b)).map_err(|_| LocError::NanInput)
}

/// What the tolerance is on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LocElement {
    /// Points of a surface.
    Surface,
    /// The axis of a cylinder or a cone.
    Axis,
    /// The middle plane of a width.
    MedianPlane,
    /// Middle points.
    MedianPoints,
    /// A line element.
    Line,
    /// The centre point of a sphere or a circle.
    CentrePoint,
}

impl LocElement {
    /// The wire name.
    pub const fn as_str(self) -> &'static str {
        match self {
            LocElement::Surface => "surface",
            LocElement::Axis => "axis",
            LocElement::MedianPlane => "median_plane",
            LocElement::MedianPoints => "median_points",
            LocElement::Line => "line",
            LocElement::CentrePoint => "centre_point",
        }
    }
}

/// One orientation or location result. A member that does not apply is `None` and is left out of
/// the JSON; it is never 0 in its place.
#[derive(Debug, Clone, PartialEq)]
pub struct LocPayload {
    /// The value of the characteristic, in metres.
    pub value_si: f64,
    /// What was evaluated.
    pub element: LocElement,
    /// `[dx, dy, dz]` of the actual from the true location along the axes of the frame, in metres.
    pub dev_drf: Option<V3>,
    /// The angle between the actual and the true direction.
    pub dir_dev_rad: Option<f64>,
    /// The actual size of the feature, in metres.
    pub actual_size: Option<f64>,
    /// The size of the virtual condition, in metres.
    pub virtual_condition: Option<f64>,
    /// The tolerance on the drawing, in metres.
    pub stated: f64,
    /// What the material condition adds to it, in metres.
    pub bonus: Option<f64>,
}

fn hex(x: f64) -> CValue {
    // -0 and 0 are one value.
    CValue::Str(format!("0x{:016x}", (x + 0.0).to_bits()))
}

impl LocPayload {
    /// Whether every number is finite.
    pub fn check(&self) -> Result<(), LocError> {
        let one = [Some(self.value_si), Some(self.stated), self.dir_dev_rad, self.actual_size];
        let two = [self.virtual_condition, self.bonus];
        let all = one.iter().chain(&two).flatten().all(|x| x.is_finite());
        if all && self.dev_drf.is_none_or(finite) {
            Ok(())
        } else {
            Err(LocError::NanInput)
        }
    }

    /// The canonical JSON: numbers as the 16 hex digits of their bits.
    pub fn to_cvalue(&self) -> Result<CValue, LocError> {
        self.check()?;
        let mut o = std::collections::BTreeMap::new();
        o.insert("value_si".to_owned(), hex(self.value_si));
        o.insert("element".to_owned(), CValue::Str(self.element.as_str().to_owned()));
        o.insert("stated_m".to_owned(), hex(self.stated));
        if let Some(d) = self.dev_drf {
            o.insert("dev_drf".to_owned(), CValue::Arr(d.map(hex).to_vec()));
        }
        for (k, v) in [
            ("dir_dev_rad", self.dir_dev_rad),
            ("actual_size_m", self.actual_size),
            ("virtual_condition_m", self.virtual_condition),
            ("bonus_m", self.bonus),
        ] {
            if let Some(v) = v {
                o.insert(k.to_owned(), hex(v));
            }
        }
        Ok(CValue::Obj(o))
    }

    /// The JSON Schema (2020-12) of [`LocPayload::to_cvalue`].
    pub fn schema() -> CValue {
        let text = |s: &str| CValue::Str(s.to_owned());
        let obj = |items: Vec<(&str, CValue)>| CValue::Obj(items.into_iter().map(|(k, v)| (k.to_owned(), v)).collect());
        let bits = || obj(vec![("type", text("string")), ("pattern", text("^0x[0-9a-f]{16}$"))]);
        let three = obj(vec![
            ("type", text("array")),
            ("items", bits()),
            ("minItems", CValue::Num(3.0)),
            ("maxItems", CValue::Num(3.0)),
        ]);
        let elements = [
            LocElement::Axis,
            LocElement::CentrePoint,
            LocElement::Line,
            LocElement::MedianPlane,
            LocElement::MedianPoints,
            LocElement::Surface,
        ];
        let element = obj(vec![
            ("type", text("string")),
            ("enum", CValue::Arr(elements.iter().map(|e| text(e.as_str())).collect())),
        ]);
        obj(vec![
            ("type", text("object")),
            ("additionalProperties", CValue::Bool(false)),
            ("required", CValue::Arr(["element", "stated_m", "value_si"].iter().map(|s| text(s)).collect())),
            (
                "properties",
                obj(vec![
                    ("actual_size_m", bits()),
                    ("bonus_m", bits()),
                    ("dev_drf", three),
                    ("dir_dev_rad", bits()),
                    ("element", element),
                    ("stated_m", bits()),
                    ("value_si", bits()),
                    ("virtual_condition_m", bits()),
                ]),
            ),
        ])
    }
}
