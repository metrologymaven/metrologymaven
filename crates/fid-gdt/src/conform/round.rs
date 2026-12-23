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
//! Along the axis everything changes by the second degree: the radius, where the middle of a section
//! is, and each wave. So at every angle the radius is such a curve, and at the height t it is the sum
//! of what it is in the sections, each with its weight `w_k(t)` ([`parabolas`]). In the section k it is
//! no further from the middle value `m_k` than `F_k h_k`, half of what is between its nearest and its
//! furthest point times the factor above. A weight can be less than 0, and then what is furthest in
//! in that section is furthest out here. Whichever way each of them goes,
//!
//! `r(t) <= sum w_k(t) m_k + sum |w_k(t)| F_k h_k`,
//!
//! and the other way round for the least. Between two places where a weight is 0 the right side is of
//! the second degree, so its greatest value is at one of these, at an end or at a vertex, and is found
//! there without steps ([`Carried::most`]).
//!
//! Four things are added to that ([`Carried::beside`]). M is half of what is between the least and the
//! greatest radius over the length L, all of the additions included, R the radius, N the waves:
//!
//! - Points of a section that are up to d from its height: a curve of the second degree that stays
//!   within M over L rises by no more than `8 M / L` (Markov's inequality `[unverified]`), which makes
//!   `8 M d / L` for each point, and that grows like the error of a point.
//! - A section whose middle is c off the axis is a circle about that middle and not quite a sum of waves
//!   about the axis: it is off by `c^2 / 2R`, and as its shape turns with it by `N M c / R`. One wave of
//!   a sum that stays within M is no higher than `4 M / pi`, so c is no more than that.
//! - What the sections are off the curves, when there are more than three.
//!
//! For the refutation it is the other way round: points at different heights look out of round in a
//! section that is a circle, by no more than that `8 M / L` for each length that they are off
//! ([`steep`]).
//!
//! With U to 0 and sections at one height only the second is left, about a thousandth of M.

use super::face::{empty, lean};
use super::{
    across, dot, inverse, least_error, mm, parabolas, principal, root, sub, unit, Gap, Lin, Proof, Rough, Shape,
    MAX_WAVES, MIN_WAVES, V3,
};
use crate::evidence::{enough, Spread, SAME_PLACE};
use fid_num::f::{atan2, cos, sin};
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
/// Points are at one height, however steep the cylinder is, when they are no further from it than this.
const LEVEL: f64 = 1e-7;
/// By how much what is added beside the bounds can make them wider.
const MAX_BESIDE: f64 = 2.0;

/// A cylinder as the caller states it.
#[derive(Debug, Clone, Copy)]
pub struct Tube {
    /// Its length in metres.
    pub length: Option<f64>,
    /// The most waves in a turn.
    pub waves: usize,
}

impl Tube {
    /// An oval is always possible.
    fn waves(&self) -> usize {
        self.waves.clamp(MIN_WAVES, MAX_WAVES)
    }
}

/// The points of a section: how far from the axis they are, and how they stand around it.
#[derive(Clone)]
struct Section {
    /// How many there are.
    count: usize,
    z: f64,
    /// How far a point is from that height.
    level: f64,
    /// The middle between the nearest and the furthest point, and half of what is between them.
    mid: f64,
    half: f64,
    /// The widest gap in radians.
    gap: f64,
    /// What `mid` and `half` are seen from, and what they are seen from the axis.
    centre: [f64; 2],
    axis: (f64, f64),
}

impl Section {
    fn factor(&self, waves: usize) -> Option<f64> {
        let a = waves as f64 * self.gap / 2.0;
        if a >= PI / 2.0 {
            return None;
        }
        cos(a).ok().map(|c| 1.0 / c).filter(|f| *f <= MAX_FACTOR)
    }

    /// From points across and along the axis, seen from the centre `c`.
    fn about(points: &[V3], c: [f64; 2]) -> Option<Section> {
        let mut angles = Vec::with_capacity(points.len());
        let mut r = (f64::INFINITY, f64::NEG_INFINITY);
        let z = points.iter().map(|p| p[2]).sum::<f64>() / points.len() as f64;
        let level = points.iter().map(|p| (p[2] - z).abs()).fold(0.0, f64::max);
        for [x, y] in points.iter().map(|p| [p[0] - c[0], p[1] - c[1]]) {
            angles.push(atan2(y, x).ok()?);
            let d = root(x * x + y * y);
            r = (r.0.min(d), r.1.max(d));
        }
        angles.sort_by(f64::total_cmp);
        let around = angles.first()? + TAU - angles.last()?;
        let gap = angles.windows(2).map(|w| w[1] - w[0]).fold(around, f64::max);
        let (mid, half) = ((r.0 + r.1) / 2.0, (r.1 - r.0) / 2.0);
        Some(Section { count: points.len(), z, level, mid, half, gap, centre: c, axis: (mid, half) })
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

/// The sections carried over the whole length.
struct Carried {
    /// For each section the curve of its weight, over places where the outer sections are at -1 and 1.
    weights: Vec<[f64; 3]>,
    places: Vec<f64>,
    /// The length goes from `-end` to `end`, wherever between them the cylinder is.
    end: f64,
    /// That length in metres.
    long: f64,
    factors: Vec<f64>,
    /// The furthest that a point is from the height of its section.
    level: f64,
    waves: usize,
}

fn at(c: &[f64; 3], t: f64) -> f64 {
    c[0] + t * (c[1] + t * c[2])
}

impl Carried {
    /// The sections over a cylinder of this length, or `None` when its ends do not follow from them.
    fn of(sections: &[Section], length: f64, waves: usize) -> Option<Carried> {
        let factors: Vec<f64> = sections.iter().map(|s| s.factor(waves)).collect::<Option<_>>()?;
        let first = sections.first()?.z;
        let span = sections.last()?.z - first;
        // The middle of the points need not be that of the cylinder.
        let past = (length - span).max(0.0);
        let half = span / 2.0;
        let places: Vec<f64> = sections.iter().map(|s| (s.z - first) / half - 1.0).collect();
        let level = sections.iter().map(|s| s.level).fold(0.0, f64::max);
        let weights = parabolas(&places)?;
        let c = Carried { weights, places, end: 1.0 + past / half, long: span + 2.0 * past, factors, level, waves };
        let n = sections.len();
        (c.most(&vec![0.0; n], &vec![1.0; n]) <= MAX_REACH).then_some(c)
    }

    /// The greatest value of `sum w_k(t) values_k + sum |w_k(t)| spans_k` over the whole length.
    fn most(&self, values: &[f64], spans: &[f64]) -> f64 {
        let sum = |t: f64| {
            let one = |((w, v), s): ((&[f64; 3], &f64), &f64)| at(w, t) * v + at(w, t).abs() * s;
            self.weights.iter().zip(values).zip(spans).map(one).sum::<f64>()
        };
        // Where a weight is 0.
        let mut cuts = vec![-self.end, self.end];
        for [a, b, c] in &self.weights {
            let square = b * b - 4.0 * a * c;
            if square >= 0.0 {
                let q = -0.5 * (b + if *b < 0.0 { -root(square) } else { root(square) });
                cuts.extend([q / c, a / q].into_iter().filter(|t| t.abs() < self.end));
            }
        }
        cuts.sort_by(f64::total_cmp);
        let mut best = cuts.iter().map(|t| sum(*t)).fold(f64::NEG_INFINITY, f64::max);
        for (l, h) in cuts.iter().zip(cuts.iter().skip(1)) {
            let half = (l + h) / 2.0;
            let mut whole = [0.0; 3];
            for ((w, v), s) in self.weights.iter().zip(values).zip(spans) {
                let by = v + if at(w, half) < 0.0 { -s } else { *s };
                whole.iter_mut().zip(w).for_each(|(x, w)| *x += by * w);
            }
            let vertex = -whole[1] / (2.0 * whole[2]);
            if vertex > *l && vertex < *h {
                best = best.max(sum(vertex));
            }
        }
        best
    }

    /// By what the error of a point grows.
    fn gain(&self) -> f64 {
        self.most(&vec![0.0; self.factors.len()], &self.factors).max(1.0)
    }

    /// The most that the sections allow anywhere for `values` that are up to `spans` more, with what the
    /// sections are off the curves. Where a section was measured it is not less than that says.
    fn over(&self, values: &[f64], spans: &[f64]) -> f64 {
        let (mut off, mut own) = (0.0_f64, 0.0_f64);
        for ((t, v), s) in self.places.iter().zip(values).zip(spans) {
            let sum = |of: &[f64]| self.weights.iter().zip(of).map(|(w, v)| at(w, *t) * v).sum::<f64>();
            let wide = self.weights.iter().zip(spans).map(|(w, s)| at(w, *t).abs() * s).sum::<f64>();
            off = off.max((v - sum(values)).abs());
            own = own.max(s - wide);
        }
        self.most(values, spans) + off + own
    }

    /// The least and the greatest that the sections allow, before anything is added.
    fn ends(&self, sections: &[Section]) -> (f64, f64) {
        let spans: Vec<f64> = sections.iter().zip(&self.factors).map(|(s, f)| f * s.axis.1).collect();
        let mids = |sign: f64| sections.iter().map(|s| sign * s.axis.0).collect::<Vec<f64>>();
        (-self.over(&mids(-1.0), &spans), self.over(&mids(1.0), &spans))
    }

    /// What has to be added on either side of these ends of the radius (see the module), or `None` when
    /// that is so much that the ends say nothing.
    fn beside(&self, (low, high): (f64, f64)) -> Option<f64> {
        let first = (high - low) / 2.0;
        let gain = self.gain();
        let most = MAX_BESIDE * first;
        let added = |m: f64| {
            let c = 4.0 / PI * m;
            let r = low - (m - first) - c;
            let bent = c * c / (2.0 * r) + self.waves as f64 * m * c / r;
            if r > 0.0 {
                gain * 8.0 * m * self.level / self.long + (1.0 + gain) * bent
            } else {
                f64::INFINITY
            }
        };
        // The additions depend on M, which has them in it.
        let mut m = first;
        for _ in 0..200 {
            let next = first + added(m);
            if next.is_nan() || next > most {
                return None;
            }
            if next <= m * (1.0 + 1e-9) {
                return Some(added(m * (1.0 + 1e-9)));
            }
            m = next;
        }
        None
    }

    /// The steepest that the line of the middles `c` leans to the axis, when each is known to `spans`.
    fn lean(&self, c: &[[f64; 2]], spans: &[f64]) -> f64 {
        let steepest = [-self.end, self.end].map(|t| {
            let rise = |w: &[f64; 3]| w[1] + 2.0 * w[2] * t;
            let of = |k: usize| self.weights.iter().zip(c).map(|(w, c)| rise(w) * c[k]).sum::<f64>();
            let loose = self.weights.iter().zip(spans).map(|(w, s)| rise(w).abs() * s).sum::<f64>();
            root(of(0) * of(0) + of(1) * of(1)) + loose
        });
        steepest[0].max(steepest[1]) * 2.0 * self.end / self.long
    }
}

/// Why there is no bound ([`Carried::beside`]).
fn no_bound(level: f64) -> Gap {
    if level > SAME_PLACE {
        return Gap::of(
            "sections_not_level",
            "The points of a section are at different heights, so they do not say how round one place is.",
            "Measure each section at one height, square to the axis.",
        );
    }
    Gap::of(
        "shape_too_large",
        "For its radius the cylinder is so far from round, or its sections are so far from one axis, that the points say little about what is between them.",
        "Measure more points in each section. If the shape is really like that, use a gauge.",
    )
}

/// Another way to measure the cylinder, for the advice in a refusal.
#[derive(Clone, Copy)]
enum Other {
    /// Twice as many points in each section.
    Points,
    /// Two sections more, evenly over the length between the outer ones.
    Sections,
    /// The outer sections at the very ends.
    Ends,
}

/// The sections as they would be when the cylinder were measured in another way and the new points
/// were in the range of those that there are, with that way in words.
fn other(way: Other, sections: &[Section], length: f64) -> Option<(String, Vec<Section>)> {
    let (first, last) = (sections.first()?.z, sections.last()?.z);
    let n = sections.len();
    let mut new = sections.to_vec();
    let action = match way {
        Other::Points => {
            new.iter_mut().for_each(|s| s.gap /= 2.0);
            let least = sections.iter().map(|s| s.count).min()?;
            format!("{} points evenly around in each section instead of {least}", 2 * least)
        }
        Other::Ends => {
            let wider = length / (last - first);
            if !(wider.is_finite() && wider > 1.0) {
                return None;
            }
            new.iter_mut().for_each(|s| s.z = (s.z - (first + last) / 2.0) * wider);
            "The outer sections right at the ends of the cylinder".to_owned()
        }
        Other::Sections => {
            new.clear();
            for i in 0..n + 2 {
                let z = first + (last - first) * i as f64 / (n + 1) as f64;
                // The one above and the one below, each with its share.
                let k = sections.iter().skip(1).position(|s| s.z >= z).unwrap_or(n - 2);
                let (a, b) = (sections.get(k)?, sections.get(k + 1)?);
                let t = ((z - a.z) / (b.z - a.z)).clamp(0.0, 1.0);
                let mix = |a: f64, b: f64| a + t * (b - a);
                new.push(Section {
                    count: a.count,
                    z,
                    level: a.level.max(b.level),
                    mid: mix(a.mid, b.mid),
                    half: mix(a.half, b.half),
                    gap: a.gap.max(b.gap),
                    centre: [mix(a.centre[0], b.centre[0]), mix(a.centre[1], b.centre[1])],
                    axis: (mix(a.axis.0, b.axis.0), mix(a.axis.1, b.axis.1)),
                });
            }
            format!("{} sections instead of {n}", n + 2)
        }
    };
    Some((action, new))
}

/// What each other way to measure would give; `bounds` works out the range from the sections.
fn others(
    proof: &mut Proof,
    sections: &[Section],
    tube: Tube,
    bounds: impl Fn(&Carried, &[Section]) -> Option<(Lin, Lin)>,
) {
    let Some(length) = tube.length else { return };
    for way in [Other::Points, Other::Sections, Other::Ends] {
        let Some((action, new)) = other(way, sections, length) else { continue };
        let range = Carried::of(&new, length, tube.waves()).and_then(|c| bounds(&c, &new));
        proof.others.extend(range.map(|r| (action, r)));
    }
}

/// Checks the rows of a cylinder, and carries its sections to its ends.
fn carry(proof: &mut Proof, sections: &[Section], tube: Tube) -> Option<Carried> {
    let waves = tube.waves();
    let Some(length) = tube.length.filter(|l| l.is_finite() && *l > 0.0) else {
        proof.missing.push(Gap::of(
            "extent_unknown",
            "It is not known how long the cylinder is, so nobody knows how much of it was measured.",
            "State its length with surfaces.",
        ));
        return None;
    };
    proof.judged_on.push(format!(
        "The cylinder was judged over a length of {} mm in {} sections. Between them it is taken to have taper and barrel only: an S-shaped bend, a step or a groove is not seen{}. A dent or a scratch between the points is not seen either. It covers waves up to {waves} per turn.",
        mm(length),
        sections.len(),
        if sections.len() == LEAST { ", and with three sections none of these shows at all" } else { " unless a section lies in it" }
    ));
    proof.shape = Some(Shape {
        words: format!(
            "the wall between the points has at most {waves} waves per turn and only taper and barrel along it"
        ),
        of_bad_too: true,
    });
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
    if sections.iter().any(|s| s.factor(waves).is_none()) {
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
    }
    let carried = Carried::of(sections, length, waves);
    if carried.is_none() {
        let text = "The sections stand so that the ends do not follow from them.";
        proof.missing.push(Gap::of(
            "ends_not_measured",
            text,
            "Measure sections near both ends and one in the middle.",
        ));
        return None;
    }
    carried
}

/// What points say against a wall whose radius has no more than
/// these waves around and is of the second degree along, each wave by itself.
///
/// The axis that comes in can be beside the wall or lean to it by far more than the wall is out of round, and
/// waves about such an axis are no waves of the wall. So the axis is brought to the middle of these points first.
fn rough(points: &[V3], (p, d): (V3, V3), waves: usize) -> Option<Rough> {
    let mut axis = (p, d);
    for _ in 0..3 {
        axis = centred(points, axis).unwrap_or(axis);
    }
    let local = &beside(points, axis.0, axis.1)?;
    let radii: Vec<f64> = local.iter().map(|p| root(p[0] * p[0] + p[1] * p[1])).collect();
    let angles: Option<Vec<f64>> = local.iter().map(|p| atan2(p[1], p[0]).ok()).collect();
    let angles = angles?;
    let of =
        |v: &mut dyn Iterator<Item = f64>| v.fold((f64::INFINITY, f64::NEG_INFINITY), |(l, h), x| (l.min(x), h.max(x)));
    let (low, high) = of(&mut radii.iter().copied());
    let (from, to) = of(&mut local.iter().map(|p| p[2]));
    if !(low > 0.0 && to > from) {
        return None;
    }
    let along: Vec<f64> = local.iter().map(|p| (2.0 * p[2] - from - to) / (to - from)).collect();
    let shapes: [fn(f64) -> f64; 3] = [|_| 1.0, |t| t, |t| t * t];
    let mut columns = Vec::with_capacity(3 * (2 * waves + 1));
    for n in 0..=waves {
        for f in [cos, sin].into_iter().take(if n == 0 { 1 } else { 2 }) {
            let around: Vec<f64> = angles.iter().map(|a| f(n as f64 * a).unwrap_or(0.0)).collect();
            for shape in shapes {
                columns.push(around.iter().zip(&along).map(|(a, t)| a * shape(*t)).collect());
            }
        }
    }
    // The axis is still not quite that of the wall. A section that is beside it is a wave but for its square, and its
    // angles turn by as much; where the axis leans, the heights around a section differ and with them its waves.
    let off = (high - low) * (high - low);
    let bent = (1.0 + 2.0 * waves as f64) * off / (2.0 * low) + 4.0 * off * low / ((to - from) * (to - from));
    let (error, i) = least_error(&radii, &columns)?;
    Some(Rough { error: error - bent, at: *points.get(i)?, shape: "wall with that many waves, taper and barrel" })
}

/// The axis after one step to the middle of the points: least squares of the radii with a radius, a shift and a
/// lean.
fn centred(points: &[V3], (p, d): (V3, V3)) -> Option<(V3, V3)> {
    let (u, v) = across(d)?;
    let local = beside(points, p, d)?;
    let (from, to) = local.iter().fold((f64::INFINITY, f64::NEG_INFINITY), |(l, h), q| (l.min(q[2]), h.max(q[2])));
    let (middle, half) = ((from + to) / 2.0, (to - from) / 2.0);
    let (mut m, mut b) = ([[0.0; 5]; 5], [0.0; 5]);
    for q in &local {
        let r = root(q[0] * q[0] + q[1] * q[1]);
        let (c, s, t) = (q[0] / r, q[1] / r, (q[2] - middle) / half);
        let row = [1.0, c, s, t * c, t * s];
        for i in 0..5 {
            b[i] += row[i] * r;
            (0..5).for_each(|k| m[i][k] += row[i] * row[k]);
        }
    }
    let x = inverse(m)?.map(|row| row.iter().zip(&b).map(|(a, b)| a * b).sum::<f64>());
    let (shift, lean) = ([x[1], x[2]], [x[3] / half, x[4] / half]);
    let to = |at: V3, [a, b]: [f64; 2], along: f64| [0, 1, 2].map(|i| at[i] + a * u[i] + b * v[i] + along * d[i]);
    let axis = (to(p, shift, middle), unit(to(d, lean, 0.0))?);
    axis.0.iter().chain(&axis.1).all(|x| x.is_finite()).then_some(axis)
}

/// The points in coordinates across and along an axis.
fn beside(points: &[V3], p: V3, d: V3) -> Option<Vec<V3>> {
    let (u, v) = across(d)?;
    Some(points.iter().map(|q| sub(*q, p)).map(|w| [dot(w, u), dot(w, v), dot(w, d)]).collect())
}

/// [`beside`], by section.
fn seen(points: &[V3], p: V3, d: V3, length: Option<f64>) -> Option<Vec<Vec<V3>>> {
    let local = beside(points, p, d)?;
    let length = length.unwrap_or_else(|| {
        let (l, h) = local.iter().fold((f64::INFINITY, f64::NEG_INFINITY), |(l, h), q| (l.min(q[2]), h.max(q[2])));
        h - l
    });
    Some(grouped(local, length))
}

fn own_centre(points: &[V3]) -> Option<[f64; 2]> {
    centre(&points.iter().map(|p| [p[0], p[1]]).collect::<Vec<_>>())
}

/// The least and the greatest radius over the whole length.
fn radii(c: &Carried, sections: &[Section]) -> Option<(f64, f64)> {
    let (low, high) = c.ends(sections);
    let more = c.beside((low, high))?;
    Some((low - more, high + more))
}

/// Takes the range over the whole cylinder into the proof, and what other ways to measure would give.
fn over_all(
    proof: &mut Proof,
    sections: &[Section],
    tube: Tube,
    bounds: impl Fn(&Carried, &[Section]) -> Option<(Lin, Lin)>,
) {
    let Some(c) = carry(proof, sections, tube) else { return };
    proof.whole = bounds(&c, sections);
    if proof.whole.is_none() {
        proof.missing.push(no_bound(c.level));
    } else {
        others(proof, sections, tube, bounds);
    }
}

/// The diameter of a whole cylinder about the axis through `p` along the unit vector `d`. Every radius
/// about this one axis counts, so a hole that is bent is not within the limits only because each of its
/// sections is.
pub fn diameter(points: &[V3], (p, d): (V3, V3), tube: Tube, value: f64) -> Proof {
    let mut proof = empty(false, value, points.len());
    let Some(groups) = seen(points, p, d, tube.length) else { return proof };
    let sections: Option<Vec<Section>> = groups.iter().map(|g| Section::about(g, [0.0; 2])).collect();
    let Some(sections) = sections else { return proof };
    proof.points = distances(points, p, d).map(|r| 2.0 * r).collect();
    proof.at = points.to_vec();
    over_all(&mut proof, &sections, tube, |c, sections| {
        let (low, high) = radii(c, sections)?;
        // An error of a point moves a diameter twice, and U is that of the diameter.
        let per_u = c.gain() - 1.0;
        let (low, high) = (value.min(2.0 * low), value.max(2.0 * high));
        Some((Lin { at: low, per_u: -per_u }, Lin { at: high, per_u }))
    });
    proof.hears(rough(points, (p, d), tube.waves()));
    // The mean diameter of a section is that of some direction or less, and that of another or more.
    // Points at different heights say it but for what the radius changes in between.
    let steep = steep(&sections, tube);
    for g in &groups {
        let own = own_centre(g).and_then(|c| Section::about(g, c));
        let Some((s, f)) = own.and_then(|s| s.factor(tube.waves()).map(|f| (s, f))) else { continue };
        let Some(off) = off_level(steep, s.level) else { continue };
        let half = f * (s.half + off.at);
        let (l, h) = (2.0 * (s.mid - half), 2.0 * (s.mid + half));
        let per_u = 1.0 + 2.0 * f * off.per_u;
        // With the greatest of what the errors do in any section.
        let grow = |x: Option<Lin>, at: f64| Some(Lin { at, per_u: x.map_or(per_u, |x| x.per_u.abs().max(per_u)) });
        proof.places.0 = grow(proof.places.0, proof.places.0.map_or(h, |x| x.at.min(h)));
        proof.places.1 =
            grow(proof.places.1, proof.places.1.map_or(l, |x| x.at.max(l))).map(|x| Lin { per_u: -x.per_u, ..x });
    }
    proof
}

/// How much the radius can change at most along the axis, for each length, with what the errors of the
/// points add to that; `None` when it is not known, because the sections do not say it.
fn steep(sections: &[Section], tube: Tube) -> Option<Lin> {
    let length = tube.length.filter(|l| l.is_finite() && *l > 0.0)?;
    let c = Carried::of(sections, length, tube.waves())?;
    let (low, high) = radii(&c, sections)?;
    // A point is off by half of what the proof counts as an error.
    Some(Lin { at: 4.0 * (high - low) / c.long, per_u: 4.0 * c.gain() / c.long })
}

/// How far a point of a section can be from where the surface is at the height of the section.
fn off_level(steep: Option<Lin>, level: f64) -> Option<Lin> {
    match steep {
        Some(s) => Some(Lin { at: s.at * level, per_u: s.per_u * level }),
        None => (level <= LEVEL).then_some(Lin { at: 0.0, per_u: 0.0 }),
    }
}

/// How far each point is from the axis.
fn distances(points: &[V3], p: V3, d: V3) -> impl Iterator<Item = f64> + '_ {
    points.iter().map(move |q| {
        let w = sub(*q, p);
        let along = dot(w, d);
        root(dot(w, w) - along * along)
    })
}

/// The fit of a cylinder calls its zone the narrowest when no other is narrower by more than this part of
/// it. (Those of a plane and of a circle prove it exactly.)
pub const CYLINDER_GAP: f64 = fid_fit::mz_cyl::MAX_GAP;

/// Which value the points alone need at least.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reference {
    /// The value of the check is the proven smallest zone, but for [`CYLINDER_GAP`].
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
    let sections: Option<Vec<Section>> = groups.iter().map(|g| Section::about(g, [0.0; 2])).collect();
    let Some(sections) = sections else { return proof };
    let off: Vec<f64> = distances(points, p, d).collect();
    let (l, h) = off.iter().fold((f64::INFINITY, f64::NEG_INFINITY), |(l, h), r| (l.min(*r), h.max(*r)));
    proof.points = off.iter().map(|r| r - (l + h) / 2.0).collect();
    proof.at = points.to_vec();
    over_all(&mut proof, &sections, tube, |c, sections| {
        let (low, high) = radii(c, sections)?;
        Some((Lin { at: 0.0, per_u: 0.0 }, Lin { at: value.max(high - low), per_u: c.gain() - 1.0 }))
    });
    proof.hears(rough(points, (p, d), tube.waves()));
    let mean = off.iter().sum::<f64>() / off.len() as f64;
    let at = match by {
        Reference::Least => Some(value * (1.0 - CYLINDER_GAP)),
        // As for a plane: no cylinder has a smaller sum of squares.
        Reference::LeastSquares => {
            Some(2.0 * root(off.iter().map(|r| (r - mean) * (r - mean)).sum::<f64>() / off.len() as f64))
        }
        Reference::Unknown => None,
    };
    if by == Reference::Least {
        proof.loose = CYLINDER_GAP;
    }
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
    // Each section about its own centre.
    let mut own: Vec<Section> = Vec::with_capacity(sections.len());
    // By how much a section can look out of round only because it was cut at an angle. The value was
    // taken in the plane of the points, where a point that is `h` out of this plane is moved by
    // `h tan` of that angle.
    let mut slant = 0.0_f64;
    for (s, (m, n)) in sections.iter().zip(&middles) {
        let local: Vec<V3> = s.iter().map(|q| sub(*q, p)).map(|w| [dot(w, u), dot(w, v), dot(w, d)]).collect();
        let c = own_centre(&local);
        let both = c.and_then(|c| Some((Section::about(&local, c)?, c, Section::about(&local, [0.0; 2])?)));
        let Some((mut one, c, about)) = both else { return proof };
        one.axis = about.axis;
        proof.points.extend(local.iter().map(|q| {
            let (x, y) = (q[0] - c[0], q[1] - c[1]);
            root(x * x + y * y) - one.mid
        }));
        proof.at.extend(s);
        let turn = lean(*n, d);
        let (cosine, sine) = (cos(turn).unwrap_or(0.0), sin(turn).unwrap_or(1.0));
        let out = s.iter().map(|q| dot(sub(*q, *m), *n).abs()).fold(0.0, f64::max);
        slant = slant.max(2.0 * (one.mid + one.half) * (1.0 / cosine - 1.0) + 2.0 * out * sine / cosine);
        own.push(one);
    }
    own.sort_by(|a, b| a.z.total_cmp(&b.z));
    over_all(&mut proof, &own, tube, |c, own| {
        let ends = c.ends(own);
        let more = c.beside(ends)?;
        let spans: Vec<f64> = own.iter().zip(&c.factors).map(|(s, f)| f * s.half).collect();
        let most = 2.0 * c.over(&vec![0.0; spans.len()], &spans);
        // Seen along the axis, a round section that is square to a line that leans is an oval.
        let loose: Vec<f64> = spans.iter().map(|s| 4.0 / PI * s).collect();
        let lean = c.lean(&own.iter().map(|s| s.centre).collect::<Vec<_>>(), &loose);
        let oval = ends.1 * lean * lean;
        Some((Lin { at: 0.0, per_u: 0.0 }, Lin { at: value.max(most + 2.0 * more + oval), per_u: c.gain() - 1.0 }))
    });
    proof.hears(rough(&proof.at, (p, d), tube.waves()));
    let level = own.iter().map(|s| s.level).fold(0.0, f64::max);
    if let Some(off) = off_level(steep(&own, tube), level).filter(|_| least && slant.is_finite()) {
        // Every point can be that far in or out, so a zone can be wider by twice as much.
        proof.places.1 = Some(Lin { at: value - slant - 2.0 * off.at, per_u: -1.0 - 2.0 * off.per_u });
    }
    proof
}
