//! What the result of a check proves, and what it leaves open.
//!
//! A number within the limits is not yet a part within the limits: the points can be too few, a mean
//! can hide an oval, an axis can lean beyond the points. Three things answer that here, and none of
//! them changes a value:
//!
//! - [`enough`] refuses points that fit the feature whatever the part is like.
//! - [`Evidence`] lists the reasons why a value within the limits does not prove conformity
//!   ([`Gap`]), and the [`Range`] that has to be within the limits as a whole. With one of these open
//!   `check.decide_result@1` never says CONFORMS but NOT_DECIDABLE, with the reason in words. A
//!   NONCONFORMS stays, but for the axis of a hole or a shaft: nobody knows yet how far the axis is
//!   from the one that counts, so its value can be too large as well as too small ([`Gap::of_value`]).
//! - The limitations of the rule and the flags of the evaluator go into the result and the decision.
//!
//! # How could a check say CONFORMS for a bad part?
//!
//! | Check | Kinds | Least points | Over what | Method | How it could be wrong, and what stops it |
//! |---|---|---|---|---|---|
//! | flatness | Flatness | 4 places, not on a line | the points | minimum zone or least squares | Three points are always flat: refused. A local optimum only overstates. |
//! | roundness | Circularity | 4 places in each section | the sections given | as above | An arc looks round: `part_of_circle_only`. |
//! | cylindricity | Cylindricity | 6 places, not in a plane | the points | as above | One section, or half the wall: refused, `part_of_circle_only`. |
//! | straightness | Straightness | (no rule in the shipped table) | | | Refused. With a rule: `points_not_checked`. |
//! | distance | DistanceFrom, DistanceBetween, LinearCoordinate, Length, Width, Height, Depth, Thickness | those of the fit | points, or every measured point of two planes | least-squares features | A wedge: `size_varies`. A dented hole: `least_squares_axis`. A line: `line_ends_unknown`. Another measurand than the characteristic states: refused. |
//! | caliper | Length, Width, Height, Depth, Thickness | 2 places | the points, along the direction given | greatest extent | The least size is another one: `least_size_unknown` whenever there is a lower limit. |
//! | angle | Angle, AngleFrom, AngleBetween | those of the fit | the fitted directions | least-squares features | The supplement: `angle_side_unknown` near a right angle. A dented hole: `least_squares_axis`. |
//! | diameter | Diameter (circle, cylinder), SphericalDiameter (sphere) | circle 4, sphere 5, cylinder 6 places | the points | least squares | A mean hides an oval: `size_varies`. An arc: `part_of_circle_only`. |
//! | radius | Radius, SphericalRadius, as above | as above | the points | least squares | As above; an arc is not stopped, because a fillet is one. |
//! | deviation | DistanceFrom with the nominal 0 | 1 | the points, or those of a plane | greatest deviation without its sign | The other side: `deviation_side_unknown`. Against its own fit: refused. A round feature: `least_squares_axis`. |
//! | scalar | Length or Width, the same size of the slot | those of the fit | the fitted slot | least squares | `mean_size_only`, always. |
//! | parallelism, perpendicularity, angularity of a surface | the same name | 3 places, not on a line | the points | zone at the basic angle | One point, or the datum itself: refused. |
//! | the same of an axis | the same name | 6 places, not in a plane | between `ends` | least-squares cylinder | The axis leans on beyond the points: `axis_ends_unknown`. A dent: `least_squares_axis`, always. |
//! | position | Position | 6 places, not in a plane | between `ends` | least-squares cylinder | The same. The size at a material condition is that of a Diameter: anything else refused. |
//!
//! `check.eval_minmax@1` is not offered by a host. In every row the points stand for the surface
//! between them, which nothing here can check: too few of them make a hole look larger and a shaft
//! smaller than it is, and a form better. The caller says which points are of which feature.

use crate::chars::model::Characteristic;
use crate::decide::{limits, ON_LIMIT};
use fid_canon::CValue;
use fid_fit::contract::FittedFeature as F;
use fid_kdec::eval::Tolerance;
use fid_num::f::{atan2, sqrt};
use std::collections::BTreeSet;

type V3 = [f64; 3];

/// Points closer than this are one place, in metres: a machine does not come back to a place better
/// than to a few micrometres, so a point probed twice is not two.
pub const SAME_PLACE: f64 = 1e-5;
/// Points are on one line when they are closer to it than this part of its length.
const LEVER: f64 = 1e-3;
/// The greatest arc without a point on a feature that was measured all the way round: a third of the
/// circle, and a little for the rounding.
const MAX_ARC: f64 = 2.0 * std::f64::consts::FRAC_PI_3 + 1e-6;
/// How near a right angle an angle can be mistaken for its supplement.
const NEAR_SQUARE: f64 = std::f64::consts::PI / 18.0;

/// A refusal: a stable code, and what to do in words.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TooFew {
    /// `too_few_points`, `points_on_one_line` or `points_in_one_plane`.
    pub code: &'static str,
    /// What is missing.
    pub text: String,
}

impl std::fmt::Display for TooFew {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.code, self.text)
    }
}

/// How far the points have to spread.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Spread {
    /// Anywhere.
    Any,
    /// Not on one line.
    Plane,
    /// Not in one plane.
    Space,
}

fn sub(a: V3, b: V3) -> V3 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn dot(a: V3, b: V3) -> f64 {
    (a[0] * b[0] + a[1] * b[1]) + a[2] * b[2]
}

fn cross(a: V3, b: V3) -> V3 {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}

/// The length, or 0 when it is not a number, which nothing here takes for enough.
fn length(v: V3) -> f64 {
    sqrt(dot(v, v)).unwrap_or(0.0)
}

/// The point with the greatest value.
fn furthest(points: &[V3], value: impl Fn(V3) -> f64) -> (V3, f64) {
    let mut best = ([0.0; 3], -1.0);
    for p in points {
        let v = value(*p);
        if v > best.1 {
            best = (*p, v);
        }
    }
    best
}

/// Refuses fewer than `least` places ([`SAME_PLACE`]) and points that do not spread as asked.
pub fn enough(points: &[V3], least: usize, spread: Spread) -> Result<(), TooFew> {
    let mut places: Vec<V3> = Vec::with_capacity(least);
    for p in points {
        if places.len() == least {
            break;
        }
        if places.iter().all(|q| length(sub(*p, *q)) > SAME_PLACE) {
            places.push(*p);
        }
    }
    if places.len() < least {
        let text = format!(
            "the points are at {} different places, and this needs at least {least}; measure more of the feature",
            places.len()
        );
        return Err(TooFew { code: "too_few_points", text });
    }
    let Some(from) = places.first().copied().filter(|_| spread > Spread::Any) else { return Ok(()) };
    let (to, long) = furthest(points, |p| length(sub(p, from)));
    let limit = SAME_PLACE.max(LEVER * long);
    let along = sub(to, from).map(|x| x / long);
    let (off, beside) = furthest(points, |p| length(cross(sub(p, from), along)));
    if beside <= limit {
        let text = "the points are on one line, about which the feature can turn; measure beside the line too";
        return Err(TooFew { code: "points_on_one_line", text: text.to_owned() });
    }
    let normal = cross(along, sub(off, from)).map(|x| x / beside);
    if spread == Spread::Space && furthest(points, |p| dot(sub(p, from), normal).abs()).1 <= limit {
        let text = "the points are in one plane; measure the feature at more than one height";
        return Err(TooFew { code: "points_in_one_plane", text: text.to_owned() });
    }
    Ok(())
}

/// Whether points of `of` are points of `other`, to the last bit: at least half of them, or some that
/// are not on one line. No machine measures a coordinate twice alike, so then a feature would be
/// compared with itself. Two faces can share the points of an edge when somebody typed them in.
pub fn same_measurement(of: &[V3], other: &[V3]) -> bool {
    let bits = |p: &V3| p.map(|x| (x + 0.0).to_bits());
    let other: BTreeSet<[u64; 3]> = other.iter().map(bits).collect();
    let shared: Vec<V3> = of.iter().filter(|p| other.contains(&bits(p))).copied().collect();
    2 * shared.len() >= of.len() || enough(&shared, 3, Spread::Plane).is_ok()
}

/// Whether these directions from a centre leave no arc open that is longer than a third of the
/// circle.
fn all_round(from_centre: &[[f64; 2]]) -> bool {
    let mut angles: Vec<f64> = from_centre.iter().filter_map(|[x, y]| atan2(*y, *x).ok()).collect();
    angles.sort_by(f64::total_cmp);
    let (Some(first), Some(last)) = (angles.first(), angles.last()) else { return false };
    let around = first + std::f64::consts::TAU - last;
    around <= MAX_ARC && angles.windows(2).all(|w| w[1] - w[0] <= MAX_ARC)
}

/// Whether the points of a section, in its own coordinates, go all the way round. The centre is that
/// of the circle with the least sum of squares of `x^2 + y^2 - r^2`, which has a closed form.
pub fn section_goes_round(points: &[V3]) -> bool {
    let n = points.len() as f64;
    let mean = |k: usize| points.iter().map(|p| p[k]).sum::<f64>() / n;
    let (mx, my) = (mean(0), mean(1));
    let (mut xx, mut xy, mut yy, mut xz, mut yz) = (0.0, 0.0, 0.0, 0.0, 0.0);
    for p in points {
        let (x, y) = (p[0] - mx, p[1] - my);
        let z = x * x + y * y;
        xx += x * x;
        xy += x * y;
        yy += y * y;
        xz += x * z;
        yz += y * z;
    }
    let det = xx * yy - xy * xy;
    let centre = [0.5 * (xz * yy - yz * xy) / det, 0.5 * (yz * xx - xz * xy) / det];
    if !centre.iter().all(|c| c.is_finite()) {
        return false;
    }
    all_round(&points.iter().map(|p| [p[0] - mx - centre[0], p[1] - my - centre[1]]).collect::<Vec<_>>())
}

/// What the points say about a fitted round feature.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Round {
    /// The least and the greatest distance of a point from the centre or the axis.
    pub radii: (f64, f64),
    /// Whether the points go all the way round. A sphere is measured from one side, and this says
    /// nothing about it.
    pub all_round: bool,
}

/// The points about a circle, a sphere or a cylinder; nothing about another feature.
pub fn about(feature: &F, points: &[V3]) -> Option<Round> {
    let (centre, axis) = match *feature {
        F::Circle2 { c, .. } => ([c[0], c[1], 0.0], Some([0.0, 0.0, 1.0])),
        F::Circle3 { c, n, .. } => (c, Some(n)),
        F::Cylinder { p, d, .. } => (p, Some(d)),
        F::Sphere { c, .. } => (c, None),
        _ => return None,
    };
    let mut radii: Option<(f64, f64)> = None;
    let mut around = Vec::with_capacity(points.len());
    // Two directions across the axis, from the coordinate axis that leans least on it.
    let across = axis.map(|d| {
        let k = (0..3).min_by(|a, b| d[*a].abs().total_cmp(&d[*b].abs())).unwrap_or(0);
        let mut e = [0.0; 3];
        e[k] = 1.0;
        let u = cross(d, e);
        let long = length(u);
        let u = u.map(|x| x / long);
        (u, cross(d, u))
    });
    for p in points {
        let w = sub(*p, centre);
        let r = match across {
            Some((u, v)) => {
                let at = [dot(w, u), dot(w, v)];
                around.push(at);
                length([at[0], at[1], 0.0])
            }
            None => length(w),
        };
        radii = Some(radii.map_or((r, r), |(a, b)| (a.min(r), b.max(r))));
    }
    Some(Round { radii: radii?, all_round: axis.is_none() || all_round(&around) })
}

/// Whether the place of a feature is that of a least-squares axis or centre.
pub fn has_axis(feature: &F) -> bool {
    matches!(feature, F::Circle2 { .. } | F::Circle3 { .. } | F::Sphere { .. } | F::Cylinder { .. } | F::Cone { .. })
}

/// The least and the greatest distance of the points from the plane through `p` with the normal `n`.
pub fn from_plane(points: &[V3], p: V3, n: V3) -> Option<(f64, f64)> {
    let mut out: Option<(f64, f64)> = None;
    for q in points {
        let d = dot(sub(*q, p), n).abs();
        out = Some(out.map_or((d, d), |(a, b)| (a.min(d), b.max(d))));
    }
    out
}

/// Why a value within the limits does not prove that the part is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Gap {
    /// The stable code, which is the reason of a decision.
    pub code: &'static str,
    /// What is not known, and what to do about it.
    pub text: String,
}

/// The code of the gap that a least-squares axis or centre leaves.
pub const AXIS_UNKNOWN: &str = "least_squares_axis";

impl Gap {
    /// Whether the value itself is in doubt, so that it does not show nonconformity either.
    pub fn of_value(&self) -> bool {
        self.code == AXIS_UNKNOWN
    }

    /// The gap with this code in its fixed words.
    pub fn new(code: &'static str) -> Gap {
        let text = match code {
            "part_of_circle_only" => "More than a third of the circle has no measured point, and what is there is not known. Measure the feature all the way round.",
            "axis_ends_unknown" => "The axis was judged between the outermost measured points, and it can lean further beyond them. Give `ends`: the two places, in millimetres along the direction of the zone in the datum reference frame, between which the feature reaches.",
            AXIS_UNKNOWN => "The axis is not known well enough: no bound yet. It is the least-squares axis or centre, and that of the largest pin that goes into a hole, or of the smallest ring that goes around a shaft, can lie elsewhere, for example when there is a dent or only a few points. How far, this version cannot say, so the value decides neither for nor against the part.",
            "line_ends_unknown" => "The distance is that of two endless elements at the place where the check takes it. Where the feature ends it can be another. Take the distance between points or between planes.",
            "extended_elements" => "The distance along an axis or in a plane was taken at one place of a face, and elsewhere on the face it can be another. Take the distance in space, or the one between points.",
            "measurand_not_stated" => "The characteristic does not say that its value is seen in a plane or along an axis, where it can be smaller than in space. State the analysis mode in the characteristic, or evaluate in space.",
            "mean_size_only" => "The size is that of the slot fitted to all points, which is a mean. The smallest and the greatest size of the slot are not known. Take the distance between its two faces.",
            _ => "This check does not say from which points its value comes, so whether they were enough is not known. Use another check, or measure more.",
        };
        Gap { code, text: text.to_owned() }
    }
}

/// Values that all have to be within the limits, not only the one that is the result.
#[derive(Debug, Clone, PartialEq)]
pub struct Range {
    /// The least of them in SI units, or minus infinity when it is not known.
    pub low: f64,
    /// The greatest.
    pub high: f64,
    /// `size_varies`, `least_size_unknown`, `angle_side_unknown` or `deviation_side_unknown`.
    pub code: &'static str,
}

impl Range {
    /// The gap that is left when they are not all within the limits; `unit` as in the limits.
    pub fn gap(&self, unit: &str) -> Gap {
        let (scale, unit) = if unit == "si:rad" { (180.0 / std::f64::consts::PI, "degrees") } else { (1e3, "mm") };
        let (low, high) = (self.low * scale, self.high * scale);
        let text = match self.code {
            "least_size_unknown" => format!("The value is the greatest extent, {high:.4} {unit}. The least size is not known, and there is a lower limit. Take the distance between the two faces, which looks at every point of them."),
            "angle_side_unknown" => format!("A fitted feature has no inside, so the angle can be {low:.4} or {high:.4} {unit}, and one of them is outside the limits. Look on which side the angle opens."),
            "deviation_side_unknown" => format!("The value has no sign, so the deviation can be {low:.4} or {high:.4} {unit}, and one of them is outside the limits. Look on which side of its nominal the feature is."),
            _ => format!("From point to point the value is between {low:.4} and {high:.4} {unit}, and not all of that is within the limits. The value itself is only one of these, or their mean."),
        };
        Gap { code: self.code, text }
    }

    /// Whether all are within, when `within` says it of one finite value.
    pub fn all(&self, limits: &Tolerance, mut within: impl FnMut(f64) -> bool) -> bool {
        let low = if self.low == f64::NEG_INFINITY { limits.lsl.is_none() } else { within(self.low) };
        low && within(self.high)
    }
}

/// What the result of a check leaves open.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Evidence {
    /// Reasons that hold whatever the limits are.
    pub gaps: Vec<Gap>,
    /// What has to be within the limits as a whole.
    pub range: Option<Range>,
    /// The flags of the evaluator.
    pub flags: Vec<String>,
    /// The limitations of the rule that the check followed.
    pub limitations: Vec<String>,
}

fn list(items: &[String]) -> CValue {
    CValue::Arr(items.iter().map(|s| CValue::Str(s.clone())).collect())
}

/// Gaps as a result has them.
pub fn gaps_value(gaps: &[Gap]) -> CValue {
    let one = |g: &Gap| {
        let members = [("code", g.code.to_owned()), ("text", g.text.clone())];
        CValue::Obj(members.map(|(k, v)| (k.to_owned(), CValue::Str(v))).into())
    };
    CValue::Arr(gaps.iter().map(one).collect())
}

impl Evidence {
    /// Adds the gap with this code, once.
    pub fn leaves_open(&mut self, code: &'static str) {
        if !self.gaps.iter().any(|g| g.code == code) {
            self.gaps.push(Gap::new(code));
        }
    }

    /// The angle `value` in radians, which near a right angle can be its supplement.
    pub fn angle(&mut self, value: f64) {
        let other = std::f64::consts::PI - value;
        if (value - std::f64::consts::FRAC_PI_2).abs() <= NEAR_SQUARE {
            self.range = Some(Range { low: value.min(other), high: value.max(other), code: "angle_side_unknown" });
        }
    }

    /// The members `limitations` and `not_proven` of the result of a check of `char`.
    pub fn members(&self, char: &Characteristic) -> [(&'static str, CValue); 2] {
        let mut gaps = self.gaps.clone();
        if let (Some(range), Ok(t)) = (&self.range, limits(char)) {
            let at = |d: &Option<fid_num::kdec::Decimal>| d.as_ref().and_then(|d| d.to_f64().ok());
            let (low, high) = (at(&t.lsl), at(&t.usl));
            let within = |v: f64| low.is_none_or(|l| v >= l - ON_LIMIT) && high.is_none_or(|h| v <= h + ON_LIMIT);
            if !range.all(&t, within) {
                gaps.push(range.gap(&t.unit));
            }
        }
        [("limitations", list(&self.limitations)), ("not_proven", gaps_value(&gaps))]
    }
}

/// The schemas of `limitations` and `not_proven`.
pub fn schemas() -> [(&'static str, CValue); 2] {
    let obj = |items: Vec<(&str, CValue)>| CValue::Obj(items.into_iter().map(|(k, v)| (k.to_owned(), v)).collect());
    let text = |s: &str| CValue::Str(s.to_owned());
    let string = || obj(vec![("type", text("string"))]);
    let gap = obj(vec![
        ("additionalProperties", CValue::Bool(false)),
        ("properties", obj(vec![("code", string()), ("text", string())])),
        ("required", CValue::Arr(vec![text("code"), text("text")])),
        ("type", text("object")),
    ]);
    [
        (
            "limitations",
            obj(vec![
                ("description", text("What the rule that the check followed does not cover.")),
                ("items", string()),
                ("type", text("array")),
            ]),
        ),
        (
            "not_proven",
            obj(vec![
                ("description", text("Why a value within the limits does not prove that the part conforms. While something is here the decision is never CONFORMS.")),
                ("items", gap),
                ("type", text("array")),
            ]),
        ),
    ]
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    fn code(points: &[V3], least: usize, spread: Spread) -> &'static str {
        enough(points, least, spread).map_or_else(|e| e.code, |()| "enough")
    }

    /// A face against a plane through some of its own points is always near it. An edge is part of
    /// two faces.
    #[test]
    fn some_of_its_own_points_are_still_its_own() {
        let face: Vec<V3> = (0..9).map(|i| [f64::from(i % 3), f64::from(i / 3), 0.0]).collect();
        let some = [face[0], face[2], face[7]];
        assert!(same_measurement(&face, &some));
        assert!(same_measurement(&some, &face));
        assert!(same_measurement(&face[..1], &face));
        let wall: Vec<V3> = (0..9).map(|i| [f64::from(i % 3), 0.0, f64::from(i / 3)]).collect();
        assert!(!same_measurement(&face, &wall));
        assert!(!same_measurement(&face, &[[0.0, 0.0, 1.0]]));
    }

    #[test]
    fn a_point_probed_twice_is_one_place() {
        let (a, b, c) = ([0.0; 3], [0.1, 0.0, 0.0], [0.0, 0.05, 0.0]);
        let near = [4e-6, 0.0, 3e-6];
        assert_eq!(code(&[], 1, Spread::Any), "too_few_points");
        assert_eq!(code(&[a, near, b], 3, Spread::Plane), "too_few_points");
        assert_eq!(code(&[a, near, b, c], 3, Spread::Plane), "enough");
        // 0.05 mm beside a line of 100 mm is on the line, and 0.2 mm is not.
        assert_eq!(code(&[a, b, [0.05, 5e-5, 0.0]], 3, Spread::Plane), "points_on_one_line");
        assert_eq!(code(&[a, b, [0.05, 2e-4, 0.0]], 3, Spread::Plane), "enough");
        assert_eq!(code(&[a, b, c, [0.1, 0.05, 0.0]], 4, Spread::Space), "points_in_one_plane");
        assert_eq!(code(&[a, b, c, [0.1, 0.05, 0.01]], 4, Spread::Space), "enough");
    }

    /// Points of a circle about (3, -2) at these angles in degrees.
    fn at(degrees: &[f64]) -> Vec<V3> {
        degrees.iter().map(|a| a.to_radians()).map(|a| [3.0 + 5.0 * a.cos(), 5.0 * a.sin() - 2.0, 0.0]).collect()
    }

    #[test]
    fn an_arc_is_not_a_circle() {
        for (degrees, round) in [
            (&[0.0, 120.0, 240.0, 250.0][..], true),
            (&[0.0, 90.0, 180.0, 270.0][..], true),
            (&[0.0, 60.0, 120.0, 180.0][..], false),
            (&[0.0, 100.0, 200.0, 230.0][..], false),
            (&[-30.0, -10.0, 10.0, 30.0][..], false),
        ] {
            assert_eq!(section_goes_round(&at(degrees)), round, "{degrees:?}");
            let circle = F::Circle3 { c: [3.0, -2.0, 0.0], n: [0.0, 0.0, 1.0], r: 5.0 };
            let found = about(&circle, &at(degrees)).unwrap();
            assert_eq!(found.all_round, round, "{degrees:?}");
            assert!((found.radii.0 - 5.0).abs() < 1e-12 && (found.radii.1 - 5.0).abs() < 1e-12);
        }
    }

    #[test]
    fn an_angle_far_from_a_right_angle_is_not_its_supplement() {
        let mut e = Evidence::default();
        e.angle(30f64.to_radians());
        assert_eq!(e.range, None);
        e.angle(89f64.to_radians());
        let r = e.range.unwrap();
        assert!((r.low.to_degrees() - 89.0).abs() < 1e-9 && (r.high.to_degrees() - 91.0).abs() < 1e-9);
    }
}
