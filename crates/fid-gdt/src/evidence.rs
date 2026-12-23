//! What the result of a check says beside its value: what it rests on, what it leaves open and what to
//! do about that.
//!
//! [`enough`] refuses points that fit the feature whatever the part is like. Everything else is in
//! [`Evidence`]: the [`Proof`] of the check, if it can give one, which alone can lead to a decision
//! (see [`crate::conform`]), the reasons that the check itself knows, the flags of the evaluator and
//! the limitations of the rule.

use crate::chars::model::Characteristic;
use crate::conform::{Proof, Who};
use crate::decide::limits;
use fid_canon::CValue;
use fid_fit::contract::FittedFeature as F;
use fid_num::f::sqrt;
use std::collections::BTreeSet;

pub use crate::conform::Gap;

type V3 = [f64; 3];

/// Points closer than this are one place, in metres: a machine does not come back to a place better
/// than to a few micrometres, so a point probed twice is not two.
pub const SAME_PLACE: f64 = 1e-5;
/// Points are on one line when they are closer to it than this part of its length.
const LEVER: f64 = 1e-3;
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

/// Whether the place of a feature is that of a least-squares axis or centre.
pub fn has_axis(feature: &F) -> bool {
    matches!(feature, F::Circle2 { .. } | F::Circle3 { .. } | F::Sphere { .. } | F::Cylinder { .. } | F::Cone { .. })
}

/// The gap with this code, which holds whatever the limits are.
pub fn gap(code: &'static str) -> Gap {
    let (text, next) = match code {
        "axis_ends_unknown" => (
            "The axis was judged between the outermost measured points, and it can lean further beyond them.",
            "Give `ends`: the two places, in millimetres along the direction of the zone in the datum reference frame, between which the feature reaches.",
        ),
        "least_squares_axis" => (
            "The axis is not known well enough: no bound yet. It is the least-squares axis or centre, and that of the largest pin that goes into a hole, or of the smallest ring that goes around a shaft, can lie elsewhere, for example when there is a dent or only a few points. How far, this version cannot say.",
            "Check it another way: with a functional gauge, or put the largest pin that goes into the hole, or the smallest ring that goes around the shaft, on the gauge or the machine and measure that.",
        ),
        "line_ends_unknown" => (
            "The distance is that of two endless elements at the place where the check takes it. Where the feature ends it can be another.",
            "Take the distance between two planes.",
        ),
        "extended_elements" => (
            "The distance along an axis or in a plane was taken at one place of a face, and elsewhere on the face it can be another.",
            "Take the distance in space.",
        ),
        "measurand_not_stated" => (
            "The characteristic does not say that its value is seen in a plane or along an axis, where it can be smaller than in space.",
            "State the analysis mode in the characteristic, or evaluate in space.",
        ),
        "mean_size_only" => (
            "The size is that of the slot fitted to all points, which is a mean. The smallest and the greatest size of the slot are not known.",
            "Take the distance between its two faces.",
        ),
        "greatest_extent_only" => (
            "The value is the greatest extent of the points along one direction. The least size is not known, and neither is whether the direction is square to the faces.",
            "Fit a plane to each of the two faces and take the distance between them.",
        ),
        "points_are_no_faces" => (
            "The distance has a point at one end, or at both. That is the distance of that place, and nothing is known about the rest of the feature.",
            "Fit a plane to each of the two faces and take the distance between them.",
        ),
        "alignment_unknown" => (
            "A deviation from a nominal place depends on how the part was laid into the frame. The points were taken as the machine gave them, and an alignment that is active in the project was not applied. After a best fit to the same points it is smaller than it is, and this version does not see how that was done.",
            "Check it another way: set the part up on its datums, on a surface plate or in a fixture, and measure the place from there with an indicator or a height gauge.",
        ),
        "several_datums" => (
            "More than one datum holds the zone, and how far their errors turn it this version cannot say.",
            "Check it another way: with a functional gauge that holds the part on all of its datums, or set up on them in a fixture and with an indicator.",
        ),
        "angle_not_in_characteristic" => (
            "The basic angle of the call is not that of the characteristic, or the characteristic has none.",
            "Give the angle of the drawing as the nominal of the characteristic (gdt.edit_characteristic with the path nominal/target and a value such as {\"angle\": {\"text\": \"30\", \"unit\": \"deg\"}}), and the same one in the call; then check again.",
        ),
        "section_only" => (
            "The size is that of a circle in one plane. An oval that is cut at an angle can look round, and other heights can have another size.",
            "Measure the cylinder in three sections or more, fit a cylinder and take its diameter.",
        ),
        _ => (
            "This version cannot prove for such a characteristic that the whole part is within its limits.",
            "Check it another way: with a gauge made for this characteristic, or on a surface plate with an indicator.",
        ),
    };
    Gap::of(code, text, next)
}

/// What the result of a check rests on.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Evidence {
    /// What the points prove about the whole feature. Without it there is no decision.
    pub proof: Option<Proof>,
    /// Reasons that hold whatever the limits are.
    pub gaps: Vec<Gap>,
    /// The flags of the evaluator.
    pub flags: Vec<String>,
    /// The limitations of the rule that the check followed.
    pub limitations: Vec<String>,
    /// Who stated that all of the points are from one setup.
    one_setup: Option<Who>,
}

fn list(items: &[String]) -> CValue {
    CValue::Arr(items.iter().map(|s| CValue::Str(s.clone())).collect())
}

/// Gaps as a result has them.
pub fn gaps_value(gaps: &[Gap]) -> CValue {
    let one = |g: &Gap| {
        let members = [("code", g.code.to_owned()), ("next", g.next.clone()), ("text", g.text.clone())];
        CValue::Obj(members.map(|(k, v)| (k.to_owned(), CValue::Str(v))).into())
    };
    CValue::Arr(gaps.iter().map(one).collect())
}

impl Evidence {
    /// Adds the gap with this code, once.
    pub fn leaves_open(&mut self, code: &'static str) {
        if !self.gaps.iter().any(|g| g.code == code) {
            self.gaps.push(gap(code));
        }
    }

    /// Everything that is open whatever the uncertainty is.
    pub fn open(&self) -> Vec<Gap> {
        let mut gaps = self.gaps.clone();
        match &self.proof {
            Some(p) => gaps.extend(p.missing().iter().cloned().chain(p.setup())),
            None if gaps.is_empty() => gaps.push(gap("no_proof_yet")),
            None => {}
        }
        gaps
    }

    /// `who` stated that all of the points are from one setup ([`Proof::from_one_setup`]).
    pub fn from_one_setup(&mut self, who: Who) {
        self.one_setup = Some(who);
        if let Some(proof) = &mut self.proof {
            proof.from_one_setup(who);
        }
    }

    /// What a result and a decision show whatever they say, and what is stored with the result.
    pub fn facts(&self, limits: Option<(Option<f64>, Option<f64>)>) -> [(&'static str, CValue); 3] {
        let judged_on = match &self.proof {
            Some(p) => p.judged_on().to_vec(),
            None => std::iter::once("Nothing is known about the surface between the measured points.".to_owned())
                .chain(self.one_setup.map(Who::sentence))
                .collect(),
        };
        let by = self.one_setup.map_or(CValue::Null, |w| CValue::Str(w.code().to_owned()));
        let points = self.proof.as_ref().zip(limits).map_or(CValue::Null, |(p, l)| p.points_value(l));
        [(JUDGED_ON, list(&judged_on)), (STATED_BY, by), ("points_in_limits", points)]
    }

    /// The members of the result of a check of `char` that say what it rests on.
    pub fn members(&self, char: &Characteristic) -> Vec<(&'static str, CValue)> {
        let at = |d: &Option<fid_num::kdec::Decimal>| d.as_ref().and_then(|d| d.to_f64().ok());
        let limits = limits(char).ok().map(|t| (at(&t.lsl), at(&t.usl)));
        let mut out = vec![("limitations", list(&self.limitations)), ("not_proven", gaps_value(&self.open()))];
        out.extend(self.facts(limits));
        out
    }
}

/// What has to be true for a CONFORMS or a NONCONFORMS, in words that go on after "if"; whoever shows such an
/// outcome shows it beside it.
pub const HOLDS_IF: &str = "holds_if";
/// The outcome and what it holds under in one sentence, for whoever shows one text only.
pub const VERDICT: &str = "verdict";
/// What [`VERDICT`] is, for the schemas.
pub const VERDICT_SAYS: &str = "The outcome with what has to be true for it in one line, such as: CONFORMS, if the surface between the points only leans, bows and twists. Show this and not the bare outcome.";

/// `CONFORMS, if ...`: an outcome never stands without what it holds under.
pub fn verdict(outcome: &str, holds_if: Option<&str>) -> String {
    holds_if.map_or_else(|| outcome.to_owned(), |what| format!("{outcome}, if {what}"))
}

/// What a result rests on, in words.
pub const JUDGED_ON: &str = "judged_on";
/// Who stated that all points are from one setup, as a code.
pub const STATED_BY: &str = "one_setup_stated_by";

/// The schemas of what [`Evidence::members`] gives.
pub fn schemas() -> [(&'static str, CValue); 5] {
    let obj = |items: Vec<(&str, CValue)>| CValue::Obj(items.into_iter().map(|(k, v)| (k.to_owned(), v)).collect());
    let text = |s: &str| CValue::Str(s.to_owned());
    let string = || obj(vec![("type", text("string"))]);
    let gap = obj(vec![
        ("additionalProperties", CValue::Bool(false)),
        ("properties", obj(vec![("code", string()), ("next", string()), ("text", string())])),
        ("required", CValue::Arr(vec![text("code"), text("next"), text("text")])),
        ("type", text("object")),
    ]);
    let count = |d: &str| {
        obj(vec![
            ("description", text(d)),
            ("type", text("integer")),
            ("x-quantity", text("dimensionless")),
            ("x-unit", text("1")),
        ])
    };
    let points = obj(vec![
        ("additionalProperties", CValue::Bool(false)),
        ("description", text("How many of the measured points are within the limits. This is a fact about the points and no decision about the part.")),
        (
            "properties",
            obj(vec![
                ("measured", count("How many points were measured.")),
                ("outside", count("How many of them are outside the limits.")),
                ("text", string()),
            ]),
        ),
        ("required", CValue::Arr(vec![text("measured"), text("outside"), text("text")])),
        ("type", CValue::Arr(vec![text("object"), text("null")])),
    ]);
    [
        (
            STATED_BY,
            obj(vec![
                ("description", text("Who stated that all points are from one setup and were not moved: person, script or agent. Null when nobody did, and then there is no decision.")),
                ("type", CValue::Arr(vec![text("string"), text("null")])),
            ]),
        ),
        (
            JUDGED_ON,
            obj(vec![
                ("description", text("What the result rests on: the stated sizes and who stated them, and what is not seen.")),
                ("items", string()),
                ("type", text("array")),
            ]),
        ),
        ("points_in_limits", points),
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
                ("description", text("What is missing for a decision, and what to do next. While something is here the decision is never CONFORMS.")),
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
}
