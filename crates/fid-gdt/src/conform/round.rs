//! Cylinders: diameter, roundness and cylindricity.
//!
//! # Between the points of a section
//!
//! Seen along the axis, the distance of the wall from it over a turn is a sum of waves. When it has
//! no more than N waves in a turn and the widest gap between two points is g, with `N g` less than
//! half a turn, then nowhere is it further from any fixed value than the points are, times
//! `1 / cos(N g / 2)`: where such a sum T with greatest |T| = 1 has that greatest value, it falls no
//! faster to either side than `cos(N x)` (a lemma of M. Riesz `[unverified]`), and the nearest point
//! is no more than g/2 away. For evenly spaced points this is a known theorem (Ehlich and Zeller,
//! Math. Z. 86, 1964 `[unverified]`). The fixed value here is the middle between the nearest and the
//! furthest point, and the error of a point is added before the factor.
//!
//! An eccentric or crooked hole gives one wave, an oval two, a part from a centreless grinder often
//! three or five.
//!
//! # Between the sections
//!
//! From section to section, and out to the ends, both bounds follow a curve of the second degree: a
//! taper or a barrel.

use super::face::{empty, lean};
use super::{across, dot, mm, parabola, principal, root, sub, Gap, Lin, Proof, MAX_WAVES, V3};
use crate::evidence::{enough, Spread};
use fid_num::f::{atan2, cos};
use std::f64::consts::{PI, TAU};

/// The least sections.
const LEAST: usize = 3;
/// The part of the length that may lie beyond the outer sections, both ends together.
const LEFT_OUT: f64 = 0.2;
/// As the length in metres that may lie there in any case.
const MARGIN: f64 = 4e-3;
/// Points nearer than this part of the length along the axis are of one section.
const NEAR: f64 = 0.05;
/// The greatest factor between the points of a section.
const MAX_FACTOR: f64 = 4.0;
/// The greatest sum of the weights of the sections at the ends.
const MAX_REACH: f64 = 5.0;
/// Heights that are looked at.
const STEPS: usize = 16;

/// A cylinder as the caller states it.
#[derive(Debug, Clone, Copy)]
pub struct Tube {
    /// Its length in metres.
    pub length: Option<f64>,
    /// The most waves in a turn.
    pub waves: usize,
}

/// The points of a section: how far from the axis they are, and how they stand around it.
struct Section {
    z: f64,
    /// The middle between the nearest and the furthest point, and half of what is between them.
    mid: f64,
    half: f64,
    /// The widest gap in radians.
    gap: f64,
}

impl Section {
    fn factor(&self, waves: usize) -> Option<f64> {
        let a = waves as f64 * self.gap / 2.0;
        if a >= PI / 2.0 {
            return None;
        }
        cos(a).ok().map(|c| 1.0 / c).filter(|f| *f <= MAX_FACTOR)
    }

    /// From points `[x, y]` about the centre.
    fn about(z: f64, points: &[[f64; 2]]) -> Option<Section> {
        let mut angles = Vec::with_capacity(points.len());
        let mut r = (f64::INFINITY, f64::NEG_INFINITY);
        for [x, y] in points {
            angles.push(atan2(*y, *x).ok()?);
            let d = root(x * x + y * y);
            r = (r.0.min(d), r.1.max(d));
        }
        angles.sort_by(f64::total_cmp);
        let around = angles.first()? + TAU - angles.last()?;
        let gap = angles.windows(2).map(|w| w[1] - w[0]).fold(around, f64::max);
        Some(Section { z, mid: (r.0 + r.1) / 2.0, half: (r.1 - r.0) / 2.0, gap })
    }
}

/// The centre of the circle with the least sum of squares of `x^2 + y^2 - r^2`.
fn centre(points: &[[f64; 2]]) -> Option<[f64; 2]> {
    let n = points.len() as f64;
    let mean = [0, 1].map(|k| points.iter().map(|p| p[k]).sum::<f64>() / n);
    let (mut xx, mut xy, mut yy, mut xz, mut yz) = (0.0, 0.0, 0.0, 0.0, 0.0);
    for p in points {
        let (x, y) = (p[0] - mean[0], p[1] - mean[1]);
        let z = x * x + y * y;
        xx += x * x;
        xy += x * y;
        yy += y * y;
        xz += x * z;
        yz += y * z;
    }
    let det = xx * yy - xy * xy;
    let c = [mean[0] + 0.5 * (xz * yy - yz * xy) / det, mean[1] + 0.5 * (yz * xx - xz * xy) / det];
    c.iter().all(|x| x.is_finite()).then_some(c)
}

fn centred(points: &[[f64; 2]]) -> Option<Vec<[f64; 2]>> {
    let c = centre(points)?;
    Some(points.iter().map(|p| [p[0] - c[0], p[1] - c[1]]).collect())
}

/// Points along an axis in groups of the same height.
fn grouped(mut points: Vec<V3>, length: f64) -> Vec<Vec<V3>> {
    points.sort_by(|a, b| a[2].total_cmp(&b[2]));
    let mut out: Vec<Vec<V3>> = Vec::new();
    for p in points {
        match out.last_mut() {
            Some(s) if s.last().is_some_and(|q| p[2] - q[2] <= NEAR * length) => s.push(p),
            _ => out.push(vec![p]),
        }
    }
    out
}

fn mean_z(points: &[V3]) -> f64 {
    points.iter().map(|p| p[2]).sum::<f64>() / points.len() as f64
}

/// The bounds of the sections carried over the whole length.
struct Carried {
    /// For each height the weights of the sections.
    weights: Vec<Vec<f64>>,
    factors: Vec<f64>,
}

impl Carried {
    /// The greatest of `values` over the whole length, with what they are off the curve.
    fn most(&self, z: &[f64], values: &[f64]) -> Option<f64> {
        let sum = |w: &Vec<f64>| w.iter().zip(values).map(|(a, b)| a * b).sum::<f64>();
        let own = parabola(z, z)?;
        let off = own.iter().zip(values).map(|(w, v)| (v - sum(w)).abs()).fold(0.0, f64::max);
        Some(self.weights.iter().map(sum).fold(f64::NEG_INFINITY, f64::max) + off)
    }

    /// By what the error of a point grows.
    fn gain(&self) -> f64 {
        let one = |w: &Vec<f64>| w.iter().zip(&self.factors).map(|(a, f)| a.abs() * f).sum::<f64>();
        self.weights.iter().map(one).fold(1.0, f64::max)
    }
}

/// Checks the rows of a cylinder, and carries its sections to its ends.
fn carry(proof: &mut Proof, sections: &[Section], tube: Tube) -> Option<Carried> {
    let waves = tube.waves.clamp(1, MAX_WAVES);
    let Some(length) = tube.length.filter(|l| l.is_finite() && *l > 0.0) else {
        proof.missing.push(Gap::of(
            "extent_unknown",
            "It is not known how long the cylinder is, so nobody knows how much of it was measured.",
            "State its length with surfaces.",
        ));
        return None;
    };
    proof.judged_on.push(format!(
        "The cylinder was judged over a length of {} mm in {} sections. Taper and barrel only; it covers waves up to {waves} per turn.",
        mm(length),
        sections.len()
    ));
    if sections.len() < LEAST {
        let text = format!("The points are in {} sections, so taper and barrel cannot both be seen.", sections.len());
        let next = format!("Measure {LEAST} sections or more: near both ends and in the middle, each at one height.");
        proof.missing.push(Gap::of("too_few_sections", text, next));
        return None;
    }
    let first = sections.first()?.z;
    let last = sections.last()?.z;
    let span = last - first;
    proof.beyond = proof.beyond.max(span - length);
    if length - span > (LEFT_OUT * length).max(MARGIN) {
        let text = format!("The outer sections are {} mm apart, and the cylinder is {} mm long.", mm(span), mm(length));
        proof.missing.push(Gap::of("ends_not_measured", text, "Measure a section nearer to each end."));
        return None;
    }
    let factors: Option<Vec<f64>> = sections.iter().map(|s| s.factor(waves)).collect();
    let Some(factors) = factors else {
        let worst = sections.iter().fold(0.0_f64, |m, s| m.max(s.gap));
        let at = sections.iter().find(|s| s.gap == worst).map_or(first, |s| s.z);
        let text = format!(
            "In the section at {} mm from the first one, {:.0} degrees have no point, and what is there is not known when the part can have {waves} waves in a turn.",
            mm(at - first),
            worst.to_degrees()
        );
        let next = format!("Measure {} points evenly around in each section.", (3.2 * waves as f64).ceil());
        proof.missing.push(Gap::of("part_of_circle_only", text, next));
        return None;
    };
    let past = (length - span).max(0.0);
    let heights: Vec<f64> = (0..=STEPS).map(|i| first - past + (span + 2.0 * past) * i as f64 / STEPS as f64).collect();
    let z: Vec<f64> = sections.iter().map(|s| s.z).collect();
    let weights = parabola(&z, &heights)?;
    let reach = weights.iter().map(|w| w.iter().map(|x| x.abs()).sum::<f64>()).fold(0.0, f64::max);
    if reach.is_nan() || reach > MAX_REACH {
        let text = "The sections stand so that the ends do not follow from them.";
        proof.missing.push(Gap::of(
            "ends_not_measured",
            text,
            "Measure sections near both ends and one in the middle.",
        ));
        return None;
    }
    Some(Carried { weights, factors })
}

/// The points in coordinates across and along an axis, by section.
fn seen(points: &[V3], p: V3, d: V3, length: Option<f64>) -> Option<Vec<Vec<V3>>> {
    let (u, v) = across(d)?;
    let local: Vec<V3> = points.iter().map(|q| sub(*q, p)).map(|w| [dot(w, u), dot(w, v), dot(w, d)]).collect();
    let length = length.unwrap_or_else(|| {
        let (l, h) = local.iter().fold((f64::INFINITY, f64::NEG_INFINITY), |(l, h), q| (l.min(q[2]), h.max(q[2])));
        h - l
    });
    Some(grouped(local, length))
}

fn flat(points: &[V3]) -> Vec<[f64; 2]> {
    points.iter().map(|p| [p[0], p[1]]).collect()
}

/// The diameter of a whole cylinder about the axis through `p` along the unit vector `d`.
pub fn diameter(points: &[V3], (p, d): (V3, V3), tube: Tube, value: f64) -> Proof {
    let mut proof = empty(false, value, points.len());
    let Some(groups) = seen(points, p, d, tube.length) else { return proof };
    let sections: Option<Vec<Section>> = groups.iter().map(|g| Section::about(mean_z(g), &flat(g))).collect();
    let Some(sections) = sections else { return proof };
    proof.points = groups.iter().flatten().map(|q| 2.0 * root(q[0] * q[0] + q[1] * q[1])).collect();
    if let Some(c) = carry(&mut proof, &sections, tube) {
        let z: Vec<f64> = sections.iter().map(|s| s.z).collect();
        let side = |sign: f64| {
            let of = |(s, f): (&Section, &f64)| 2.0 * (sign * s.mid + f * s.half);
            c.most(&z, &sections.iter().zip(&c.factors).map(of).collect::<Vec<_>>())
        };
        if let (Some(high), Some(low)) = (side(1.0), side(-1.0)) {
            // An error of a point moves a diameter twice, and U is that of the diameter.
            let per_u = c.gain() - 1.0;
            proof.whole = Some((Lin { at: value.min(-low), per_u: -per_u }, Lin { at: value.max(high), per_u }));
        }
    }
    // The mean diameter of a section is that of some direction or less, and that of another or more.
    for g in &groups {
        let own = centred(&flat(g)).and_then(|p| Section::about(0.0, &p));
        let Some((s, f)) = own.and_then(|s| s.factor(tube.waves.clamp(1, MAX_WAVES)).map(|f| (s, f))) else { continue };
        let (l, h) = (2.0 * (s.mid - f * s.half), 2.0 * (s.mid + f * s.half));
        proof.places.0 = Some(proof.places.0.map_or(h, |x| x.at.min(h))).map(|at| Lin { at, per_u: 1.0 });
        proof.places.1 = Some(proof.places.1.map_or(l, |x| x.at.max(l))).map(|at| Lin { at, per_u: -1.0 });
    }
    proof
}

/// Which value the points alone need at least.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reference {
    /// The value of the check is the proven smallest zone.
    Least,
    /// The axis is that of least squares.
    LeastSquares,
    /// Neither.
    Unknown,
}

/// The cylindricity about the axis through `p` along `d` that the check found.
pub fn cylindricity(points: &[V3], (p, d): (V3, V3), tube: Tube, value: f64, by: Reference) -> Proof {
    let mut proof = empty(true, value, points.len());
    let Some(groups) = seen(points, p, d, tube.length) else { return proof };
    let sections: Option<Vec<Section>> = groups.iter().map(|g| Section::about(mean_z(g), &flat(g))).collect();
    let Some(sections) = sections else { return proof };
    let radii: Vec<f64> = groups.iter().flatten().map(|q| root(q[0] * q[0] + q[1] * q[1])).collect();
    let (l, h) = radii.iter().fold((f64::INFINITY, f64::NEG_INFINITY), |(l, h), r| (l.min(*r), h.max(*r)));
    proof.points = radii.iter().map(|r| r - (l + h) / 2.0).collect();
    if let Some(c) = carry(&mut proof, &sections, tube) {
        let z: Vec<f64> = sections.iter().map(|s| s.z).collect();
        let side = |sign: f64| {
            let of = |(s, f): (&Section, &f64)| sign * s.mid + f * s.half;
            c.most(&z, &sections.iter().zip(&c.factors).map(of).collect::<Vec<_>>())
        };
        if let (Some(high), Some(low)) = (side(1.0), side(-1.0)) {
            let high = Lin { at: value.max(high + low), per_u: c.gain() - 1.0 };
            proof.whole = Some((Lin { at: 0.0, per_u: 0.0 }, high));
        }
    }
    let mean = radii.iter().sum::<f64>() / radii.len() as f64;
    let at = match by {
        Reference::Least => Some(value),
        // As for a plane: no cylinder has a smaller sum of squares.
        Reference::LeastSquares => {
            Some(2.0 * root(radii.iter().map(|r| (r - mean) * (r - mean)).sum::<f64>() / radii.len() as f64))
        }
        Reference::Unknown => None,
    };
    proof.places.1 = at.map(|at| Lin { at, per_u: -1.0 });
    proof
}

/// The roundness of every section of a cylinder, from the sections that were measured. `least` when
/// the value of the check is the proven smallest zone of its worst section.
///
/// The sections are looked at along the axis through their middles: an oval cut at an angle can look
/// round, and a round bore cut at an angle oval.
pub fn roundness(sections: &[Vec<V3>], tube: Tube, value: f64, least: bool) -> Proof {
    let count = sections.iter().map(Vec::len).sum();
    let mut proof = empty(true, value, count);
    // The middle of each section in its own plane.
    let mut middles: Vec<(V3, V3)> = Vec::with_capacity(sections.len());
    for s in sections {
        let of = || {
            enough(s, 4, Spread::Plane).ok()?;
            let (o, [u, v, n]) = principal(s)?;
            let c = centre(&s.iter().map(|p| sub(*p, o)).map(|w| [dot(w, u), dot(w, v)]).collect::<Vec<_>>())?;
            Some(([0, 1, 2].map(|k| o[k] + c[0] * u[k] + c[1] * v[k]), n))
        };
        middles.extend(of());
    }
    let places: Vec<V3> = middles.iter().map(|m| m.0).collect();
    let axis = if places.len() == sections.len() && places.len() >= LEAST { principal(&places) } else { None };
    let Some((p, [d, ..])) = axis else {
        let text = "Roundness is seen square to the axis, and with fewer than three sections the axis is not known. An oval that is cut at an angle can look round.";
        proof.missing.push(Gap::of(
            "too_few_sections",
            text,
            "Measure three sections or more: near both ends and in the middle.",
        ));
        return proof;
    };
    let Some((u, v)) = across(d) else { return proof };
    let mut seen: Vec<Section> = Vec::with_capacity(sections.len());
    // By how much a section can look out of round only because it was cut at an angle.
    let mut slant = 0.0_f64;
    for (s, (_, n)) in sections.iter().zip(&middles) {
        let local: Vec<V3> = s.iter().map(|q| sub(*q, p)).map(|w| [dot(w, u), dot(w, v), dot(w, d)]).collect();
        let Some(one) = centred(&flat(&local)).and_then(|c| {
            let one = Section::about(mean_z(&local), &c)?;
            proof.points.extend(c.iter().map(|[x, y]| root(x * x + y * y) - one.mid));
            Some(one)
        }) else {
            return proof;
        };
        let c = cos(lean(*n, d)).unwrap_or(0.0);
        slant = slant.max(2.0 * (one.mid + one.half) * (1.0 / c - 1.0));
        seen.push(one);
    }
    seen.sort_by(|a, b| a.z.total_cmp(&b.z));
    if let Some(c) = carry(&mut proof, &seen, tube) {
        let z: Vec<f64> = seen.iter().map(|s| s.z).collect();
        let values: Vec<f64> = seen.iter().zip(&c.factors).map(|(s, f)| 2.0 * f * s.half).collect();
        if let Some(most) = c.most(&z, &values) {
            let high = Lin { at: value.max(most), per_u: c.gain() - 1.0 };
            proof.whole = Some((Lin { at: 0.0, per_u: 0.0 }, high));
        }
    }
    if least && slant.is_finite() {
        proof.places.1 = Some(Lin { at: value - slant, per_u: -1.0 });
    }
    proof
}
