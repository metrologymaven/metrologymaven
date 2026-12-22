//! Faces: flatness, orientation to one plane, and the distance of two of them.
//!
//! A face is the plane of least squares through its points, and above that a surface of the second
//! degree: how it leans, bends and twists. That surface is followed to the edges of the stated size.
//! What the points are off it is added on top. The weights of the points at the edges say how much an
//! error of a point grows on the way.

use super::{
    across, between_points, cross, dot, inverse, mm, principal, root, sub, unit, Extent, Gap, Lin, Proof, MAX_EMPTY,
    MAX_GAIN, V3,
};
use crate::evidence::{enough, Spread};
use fid_num::f::{atan2, cos, sin};
use std::f64::consts::{PI, TAU};

/// The least points of a face.
const LEAST: usize = 9;
/// The part of the size that the points may leave out, and the length in metres that they may leave
/// out in any case, both edges together.
const LEFT_OUT: f64 = 0.1;
const MARGIN: f64 = 4e-3;
/// The least part of a rectangle that lies between its points when none of it is stated as empty.
const FILLED: f64 = 0.7;
/// Steps across a face.
const STEPS: usize = 8;

/// The points of a face and its size as somebody stated it.
#[derive(Debug, Clone, Copy)]
pub struct Face<'a> {
    /// What to call it: `the face`, `datum A`.
    pub name: &'a str,
    /// Its measured points in metres.
    pub points: &'a [V3],
    /// Its size.
    pub extent: Option<Extent>,
}

/// The surface through the points of a face.
struct Surface {
    /// The middle of the points, and the directions along, across and out of the face.
    o: V3,
    axes: [V3; 3],
    /// Half of what the points reach along and across.
    half: [f64; 2],
    /// Each point along, across and above the plane.
    local: Vec<V3>,
    model: Option<Model>,
    missing: Vec<Gap>,
    /// Nothing is missing, so the surface holds for the whole face.
    known: bool,
    judged_on: Option<String>,
    beyond: f64,
}

/// The second degree, and where it is looked at.
struct Model {
    coef: [f64; 6],
    /// Half the size, at least that of the points.
    size: [f64; 2],
    round: bool,
    /// A rectangle with all of its corners.
    whole: bool,
    /// The least and the greatest that a point is off the surface.
    off: (f64, f64),
    /// By what the error of a point grows at the worst edge.
    gain: f64,
}

fn phi(x: f64, y: f64) -> [f64; 6] {
    [1.0, x, y, x * x, x * y, y * y]
}

/// In which of eight directions from the middle a point is; the first is along the face.
fn eighth(p: &V3) -> usize {
    let a = atan2(p[1], p[0]).unwrap_or(0.0);
    (((a + TAU + PI / 8.0) / (PI / 4.0)).floor() as usize) % 8
}

fn six(a: [f64; 6], b: [f64; 6]) -> f64 {
    a.iter().zip(b).map(|(x, y)| x * y).sum()
}

fn range(values: impl IntoIterator<Item = f64>) -> (f64, f64) {
    values.into_iter().fold((f64::INFINITY, f64::NEG_INFINITY), |(l, h), x| (l.min(x), h.max(x)))
}

/// The corners of the smallest polygon around the points, against the clock.
fn hull(mut p: Vec<[f64; 2]>) -> Vec<[f64; 2]> {
    p.sort_by(|a, b| a[0].total_cmp(&b[0]).then(a[1].total_cmp(&b[1])));
    let turn = |a: [f64; 2], b: [f64; 2], c: [f64; 2]| (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0]);
    let mut out: Vec<[f64; 2]> = Vec::with_capacity(p.len() + 1);
    for back in [false, true] {
        let from = out.len();
        let order: Box<dyn Iterator<Item = &[f64; 2]>> =
            if back { Box::new(p.iter().rev()) } else { Box::new(p.iter()) };
        for q in order {
            while let [.., a, b] = out.get(from..).unwrap_or_default() {
                if turn(*a, *b, *q) > 0.0 {
                    break;
                }
                out.pop();
            }
            out.push(*q);
        }
        out.pop();
    }
    out
}

fn place(p: V3) -> String {
    format!("x {:.1}, y {:.1}, z {:.1}", p[0] * 1e3 + 0.0, p[1] * 1e3 + 0.0, p[2] * 1e3 + 0.0)
}

impl Surface {
    /// `None` when the points do not even make a plane.
    fn of(face: &Face<'_>) -> Option<Surface> {
        enough(face.points, 3, Spread::Plane).ok()?;
        let (o, [_, _, n]) = principal(face.points)?;
        let (u, v) = across(n)?;
        let flat: Vec<[f64; 2]> = face.points.iter().map(|p| sub(*p, o)).map(|q| [dot(q, u), dot(q, v)]).collect();
        // The smallest rectangle around the points has a side along a side of the polygon.
        let corners = hull(flat);
        // Its area, the direction of that side, the middle and the halves of the sides.
        let mut best: Option<(f64, V3, [f64; 2], [f64; 2])> = None;
        let mut area = 0.0;
        for (i, a) in corners.iter().enumerate() {
            let b = corners.get((i + 1) % corners.len())?;
            area += (a[0] * b[1] - a[1] * b[0]) / 2.0;
            let Some(d) = unit([b[0] - a[0], b[1] - a[1], 0.0]) else { continue };
            let (x0, x1) = range(corners.iter().map(|c| c[0] * d[0] + c[1] * d[1]));
            let (y0, y1) = range(corners.iter().map(|c| c[1] * d[0] - c[0] * d[1]));
            let (along, square) = ((x1 - x0) / 2.0, (y1 - y0) / 2.0);
            if best.as_ref().is_none_or(|b| along * square < b.0) {
                best = Some((along * square, d, [(x0 + x1) / 2.0, (y0 + y1) / 2.0], [along, square]));
            }
        }
        let (_, d, mid, mut half) = best?;
        let mut e = [0, 1, 2].map(|k| d[0] * u[k] + d[1] * v[k]);
        let mut f = [0, 1, 2].map(|k| d[0] * v[k] - d[1] * u[k]);
        let o = [0, 1, 2].map(|k| o[k] + mid[0] * e[k] + mid[1] * f[k]);
        if half[0] < half[1] {
            (e, f) = (f, e.map(|x| -x));
            half = [half[1], half[0]];
        }
        let local = face.points.iter().map(|p| sub(*p, o)).map(|q| [dot(q, e), dot(q, f), dot(q, n)]).collect();
        let mut s = Surface {
            o,
            axes: [e, f, n],
            half,
            local,
            model: None,
            missing: Vec::new(),
            known: false,
            judged_on: None,
            beyond: 0.0,
        };
        s.extend(face, area);
        s.known = s.missing.is_empty() && s.model.is_some();
        Some(s)
    }

    /// The point of the part at these coordinates of the face.
    fn at(&self, x: f64, y: f64) -> V3 {
        [0, 1, 2].map(|k| self.o[k] + x * self.axes[0][k] + y * self.axes[1][k])
    }

    /// Carries the surface to the stated size, or says why not.
    fn extend(&mut self, face: &Face<'_>, area: f64) {
        let name = face.name;
        let (size, round, empty) = match face.extent {
            Some(Extent::Rect { length, width, empty }) => {
                ([length.max(width) / 2.0, length.min(width) / 2.0], false, empty)
            }
            Some(Extent::Disc { diameter, empty }) => ([diameter / 2.0; 2], true, empty),
            _ => {
                let text = format!("It is not known how large {name} is, so nobody knows how much of it was measured.");
                let next = format!("State the size of {name} with surfaces: its length and width, or its diameter.");
                self.missing.push(Gap::of("extent_unknown", text, next));
                return;
            }
        };
        if !size.iter().all(|s| s.is_finite() && *s > 0.0) || empty > MAX_EMPTY {
            self.missing.push(Gap::of(
                "extent_unknown",
                format!("The size of {name} makes no sense."),
                "State the size as it is.",
            ));
            return;
        }
        if round {
            // How far out the points are in each of eight directions, and the least of that.
            let mut out = [0.0_f64; 8];
            for p in &self.local {
                if let Some(o) = out.get_mut(eighth(p)) {
                    *o = o.max(root(p[0] * p[0] + p[1] * p[1]));
                }
            }
            let (least, most) = range(out.into_iter().filter(|r| *r > 0.0));
            self.half = [least; 2];
            self.beyond = 2.0 * (most - size[0]).max(0.0);
        } else {
            self.beyond = (0..2).map(|k| 2.0 * (self.half[k] - size[k])).fold(0.0, f64::max);
        }
        let shape = if round {
            format!("a round face of {} mm", mm(2.0 * size[0]))
        } else {
            format!("a face of {} x {} mm", mm(2.0 * size[0]), mm(2.0 * size[1]))
        };
        let holes = if empty > 0 { format!(", {empty} of its nine fields stated as empty") } else { String::new() };
        self.judged_on = Some(format!(
            "{name} was judged as {shape}{holes}, from {} points. Lean, bow and twist only: a wave between the points is not seen.",
            self.local.len()
        ));
        if self.local.len() < LEAST {
            let text = format!("{name} has {} points, and that is too few to say how it bends.", self.local.len());
            let next = format!("Measure {name} at {LEAST} places or more, in three rows of three up to its edges.");
            self.missing.push(Gap::of("too_few_places", text, next));
            return;
        }
        let short = (0..2).find(|k| 2.0 * (size[*k] - self.half[*k]) > (LEFT_OUT * 2.0 * size[*k]).max(MARGIN));
        if let Some(k) = short {
            let side = if round { "" } else { ["along its length ", "across its width "][k] };
            let text = format!(
                "The points of {name} reach over {} of {} mm {side}only.",
                mm(2.0 * self.half[k]),
                mm(2.0 * size[k])
            );
            let e = [[self.half[0], 0.0], [0.0, self.half[1]]][k];
            let next = format!(
                "Add points nearer to the edges, beyond {} and beyond {} mm.",
                place(self.at(e[0], e[1])),
                place(self.at(-e[0], -e[1]))
            );
            self.missing.push(Gap::of("surface_not_covered", text, next));
        }
        let size = [0, 1].map(|k| size[k].max(self.half[k]));
        // The middle of each field without a point.
        let mut fields: Vec<Option<[f64; 2]>> = if round {
            let ring = (0..8).map(|i| f64::from(i) * PI / 4.0);
            let ring = ring.map(|a| [cos(a).unwrap_or(0.0), sin(a).unwrap_or(0.0)].map(|x| x * size[0] * 0.8));
            std::iter::once([0.0; 2]).chain(ring).map(Some).collect()
        } else {
            let third = |i: usize, k: usize| (i as f64 - 1.0) * self.half[k] * 2.0 / 3.0;
            (0..9).map(|i| Some([third(i % 3, 0), third(i / 3, 1)])).collect()
        };
        for p in &self.local {
            let field = if round {
                if root(p[0] * p[0] + p[1] * p[1]) < size[0] / 3.0 {
                    0
                } else {
                    1 + eighth(p)
                }
            } else {
                let third = |k: usize| (((p[k] / self.half[k] + 1.0) * 1.5).floor().max(0.0) as usize).min(2);
                third(0) + 3 * third(1)
            };
            if let Some(f) = fields.get_mut(field) {
                *f = None;
            }
        }
        let bare: Vec<String> = fields.iter().flatten().map(|f| place(self.at(f[0], f[1]))).collect();
        if bare.len() > empty {
            let text = format!("{} of the nine fields of {name} have no point.", bare.len());
            let next = format!(
                "Add points near {} mm. If there is a hole or no surface there, state the number of empty fields.",
                bare.join("; near ")
            );
            self.missing.push(Gap::of("surface_not_covered", text, next));
        }
        if !round && empty == 0 && area < FILLED * 4.0 * size[0] * size[1] {
            let text = format!("The points of {name} leave its corners out.");
            self.missing.push(Gap::of(
                "surface_not_covered",
                text,
                "Add points near the corners, or state the diameter if the face is round.",
            ));
        }
        let mut m = [[0.0; 6]; 6];
        let mut b = [0.0; 6];
        for p in &self.local {
            let f = phi(p[0] / size[0], p[1] / size[1]);
            for i in 0..6 {
                b[i] += f[i] * p[2];
                for j in 0..6 {
                    m[i][j] += f[i] * f[j];
                }
            }
        }
        let too_near = |gain: String| {
            Gap::of(
                "points_too_near",
                format!(
                    "From where the points of {name} are, an error of a point grows {gain} on the way to the edge."
                ),
                "Add points nearer to the edges and corners.",
            )
        };
        let Some(inv) = inverse(m) else {
            self.missing.push(too_near("without a bound".to_owned()));
            return;
        };
        let coef = inv.map(|row| six(row, b));
        let off = range(self.local.iter().map(|p| p[2] - six(coef, phi(p[0] / size[0], p[1] / size[1]))));
        // The worst edge that the face can have when its middle is not that of the points.
        let far = [0, 1].map(|k| (2.0 * size[k] - self.half[k]) / size[k]);
        let gain = (0..16)
            .map(|i| f64::from(i) * PI / 8.0)
            .map(|a| [cos(a).unwrap_or(1.0), sin(a).unwrap_or(0.0)])
            .map(|c| {
                // Around the circle, or around the rectangle through its corners.
                let s = if round { 1.0 } else { 1.0 / c[0].abs().max(c[1].abs()) };
                let edge = phi(c[0] * s * far[0], c[1] * s * far[1]);
                let w = inv.map(|row| six(row, edge));
                self.local.iter().map(|p| six(w, phi(p[0] / size[0], p[1] / size[1])).abs()).sum::<f64>()
            })
            .fold(1.0, f64::max);
        if gain.is_nan() || gain > MAX_GAIN {
            self.missing.push(too_near(format!("{gain:.0} times")));
        }
        self.model = Some(Model { coef, size, round, whole: !round && empty == 0, off, gain });
    }

    /// The least and the greatest place along `m` over the whole face, for each place that the face
    /// can have about its points.
    fn along(&self, m: V3) -> Option<[(f64, f64); 4]> {
        let q = self.model.as_ref()?;
        let [x, y, z] = self.axes.map(|a| dot(a, m));
        let base = dot(self.o, m);
        let step = |i: usize| 2.0 * i as f64 / STEPS as f64 - 1.0;
        let mut out = [(0.0, 0.0); 4];
        for (i, (sx, sy)) in [(1.0, 1.0), (1.0, -1.0), (-1.0, 1.0), (-1.0, -1.0)].into_iter().enumerate() {
            let mid = [sx * (q.size[0] - self.half[0]), sy * (q.size[1] - self.half[1])];
            let mut r = (f64::INFINITY, f64::NEG_INFINITY);
            for (i, j) in (0..=STEPS).flat_map(|i| (0..=STEPS).map(move |j| (i, j))) {
                let (mut a, mut b) = (step(i), step(j));
                if q.round {
                    // The square becomes the circle: each ring of the one a ring of the other.
                    let (ring, long) = (a.abs().max(b.abs()), root(a * a + b * b));
                    if long > 0.0 {
                        (a, b) = (a * ring / long, b * ring / long);
                    }
                }
                let (a, b) = (mid[0] + a * q.size[0], mid[1] + b * q.size[1]);
                let h = six(q.coef, phi(a / q.size[0], b / q.size[1]));
                let p = base + a * x + b * y + h * z;
                let (l, h) = if z >= 0.0 { q.off } else { (q.off.1, q.off.0) };
                r = (r.0.min(p + l * z), r.1.max(p + h * z));
            }
            out[i] = r;
        }
        Some(out)
    }

    /// The most that one face needs along `m`.
    fn spread(&self, m: V3) -> Option<f64> {
        self.along(m).map(|r| r.iter().map(|(l, h)| h - l).fold(0.0, f64::max))
    }

    fn gain(&self) -> f64 {
        self.model.as_ref().map_or(1.0, |m| m.gain)
    }

    fn heights(&self) -> (f64, f64) {
        range(self.local.iter().map(|p| p[2]))
    }
}

/// What nobody can see from the points of two faces: that one of them was moved.
fn as_given(proof: &mut Proof) {
    proof.judged_on.push(
        "The coordinates of both faces are taken as given, in one coordinate system. If either was fitted or moved by itself before, this result means nothing."
            .to_owned(),
    );
}

/// A proof without anything.
pub(super) fn empty(zone: bool, value: f64, points: usize) -> Proof {
    Proof {
        zone,
        whole: None,
        places: (None, None),
        missing: Vec::new(),
        beyond: 0.0,
        off_datum: None,
        judged_on: vec![between_points(points)],
        points: Vec::new(),
        value,
    }
}

pub(super) fn no_plane(proof: &mut Proof, name: &str) {
    let text = format!("The points of {name} do not make a plane.");
    proof.missing.push(Gap::of(
        "surface_not_covered",
        text,
        format!("Measure {name} at nine places or more, up to its edges."),
    ));
}

/// Takes the surface of `face` and what it lacks into the proof.
fn take(proof: &mut Proof, face: &Face<'_>) -> Option<Surface> {
    let Some(mut s) = Surface::of(face) else {
        no_plane(proof, face.name);
        return None;
    };
    proof.missing.append(&mut s.missing);
    proof.judged_on.extend(s.judged_on.take());
    proof.beyond = proof.beyond.max(s.beyond);
    Some(s)
}

/// Flatness. `value` is that of the check, and `least` whether it is the proven smallest zone of the
/// points.
pub fn flatness(face: &Face<'_>, value: f64, least: bool) -> Proof {
    let mut proof = empty(true, value, face.points.len());
    let Some(s) = take(&mut proof, face) else { return proof };
    if let Some(whole) = s.spread(s.axes[2]) {
        let low = Lin { at: 0.0, per_u: 0.0 };
        proof.whole = Some((low, Lin { at: whole.max(value), per_u: s.gain() - 1.0 }));
    }
    let (l, h) = s.heights();
    proof.points = s.local.iter().map(|p| p[2] - (l + h) / 2.0).collect();
    // In a zone of width w no point is more than w/2 from its middle, and no plane has a smaller sum
    // of squares than this one: w is at least twice the root of the mean square.
    let square = s.local.iter().map(|p| p[2] * p[2]).sum::<f64>() / s.local.len() as f64;
    let at = if least { value.max(2.0 * root(square)) } else { 2.0 * root(square) };
    proof.places.1 = Some(Lin { at, per_u: -1.0 });
    proof
}

/// The orientation of a face to one plane.
#[derive(Debug, Clone, Copy)]
pub struct Orientation {
    /// The angle between the two faces in radians.
    pub angle: f64,
    /// Whether somebody declared that the feature and the datum are two faces.
    pub separate: bool,
}

/// Parallelism, perpendicularity or angularity of `face` to `datum`, with the value of the check.
pub fn orientation(face: &Face<'_>, datum: &Face<'_>, to: Orientation, value: f64) -> Proof {
    let mut proof = empty(true, value, face.points.len());
    as_given(&mut proof);
    let Some(s) = take(&mut proof, face) else { return proof };
    let Some(d) = take(&mut proof, datum) else { return proof };
    // The normal of the datum is that of the whole of it, so what lacks there counts for a bad part
    // as well: seen on one end of a bent datum, a good face leans.
    let normal = d.axes[2];
    // The normal of the zone: at the angle to that of the datum, turned about it to the face.
    let (Ok(c), Ok(sine)) = (cos(to.angle), sin(to.angle)) else { return proof };
    let n = s.axes[2].map(|x| if dot(s.axes[2], normal) * c < 0.0 { -x } else { x });
    let k = dot(n, normal);
    let aside = unit([0, 1, 2].map(|i| n[i] - k * normal[i])).filter(|_| sine.abs() > 1e-9);
    let zone = match aside {
        Some(e) => [0, 1, 2].map(|i| c * normal[i] + sine * e[i]),
        None => normal,
    };
    if dot(zone, n) < 0.9 {
        proof.missing.push(Gap::of(
            "another_angle",
            "The face is far from the angle that is asked for.",
            "Check that these are the right face and the right datum.",
        ));
        return proof;
    }
    if to.angle.abs() < 0.17 && !to.separate {
        proof.off_datum = Some(face.points.iter().map(|p| dot(sub(*p, d.o), normal).abs()).fold(0.0, f64::max));
    }
    // Two planes that both lie on the datum within its form differ by no more than twice the form over
    // the whole of it: `|a| L + |b| W <= 2 form` for a rectangle with the leans a and b. So over the
    // face, which reaches R and S the same ways, they differ by `|a| R + |b| S`, which is no more than
    // twice the form times the greater one of R/L and S/W. Where corners are missing it is the sum.
    let reach = |k: usize, half: [f64; 2]| {
        2.0 * (half[0] * dot(d.axes[k], s.axes[0]).abs() + half[1] * dot(d.axes[k], s.axes[1]).abs())
    };
    // Where the face stands up from the datum, its height counts for either way.
    let up = |half: [f64; 2]| 2.0 * (half[0] * dot(normal, s.axes[0]).abs() + half[1] * dot(normal, s.axes[1]).abs());
    let lever = |half: [f64; 2], g: &Model| {
        let [a, b] = [0, 1].map(|k| (reach(k, half) + up(half)) / g.size[k]);
        if g.whole {
            a.max(b)
        } else {
            a + b
        }
    };
    if let (true, Some(form), Some(g)) = (d.known, d.spread(normal), &d.model) {
        let far = lever(s.half, g);
        let per_u = -(far / 4.0).max(1.0) - far * (g.gain - 1.0);
        proof.places.1 = Some(Lin { at: value - far * form, per_u });
    }
    if let (Some(whole), Some(form), Some(f), Some(g)) = (s.spread(zone), d.spread(normal), &s.model, &d.model) {
        let far = lever(f.size, g);
        let per_u = (f.gain - 1.0) + far * (g.gain - 1.0);
        let high = Lin { at: whole.max(value) + far * form, per_u };
        proof.whole = Some((Lin { at: 0.0, per_u: 0.0 }, high));
    }
    let along: Vec<f64> = face.points.iter().map(|p| dot(*p, zone)).collect();
    let (l, h) = range(along.iter().copied());
    proof.points = along.iter().map(|x| x - (l + h) / 2.0).collect();
    proof
}

/// The distance of two faces that look away from each other or at each other. `opposite` when they
/// have to stand over each other, as for a thickness.
pub fn between(a: &Face<'_>, b: &Face<'_>, opposite: bool, value: f64) -> Proof {
    let mut proof = empty(false, value, a.points.len() + b.points.len());
    as_given(&mut proof);
    let (Some(a), Some(b)) = (take(&mut proof, a), take(&mut proof, b)) else { return proof };
    let away = sub(b.o, a.o);
    let up = |n: V3| if dot(n, away) < 0.0 { n.map(|x| -x) } else { n };
    let (na, nb) = (up(a.axes[2]), up(b.axes[2]));
    if dot(na, nb) < 0.98 {
        proof.missing.push(Gap::of(
            "faces_not_parallel",
            "The two faces lean too far to each other to have one distance.",
            "Check that these are the right faces.",
        ));
        return proof;
    }
    // Whether they stand over each other: seen along `a`, the middles are nearer than half of what
    // the smaller one reaches.
    let over = (0..2).all(|k| {
        let e = a.axes[k];
        let reach = b.half[0] * dot(b.axes[0], e).abs() + b.half[1] * dot(b.axes[1], e).abs();
        dot(away, e).abs() <= 0.5 * a.half[k].min(reach) * 2.0
    });
    if opposite && !over {
        proof.missing.push(Gap::of(
            "faces_not_opposite",
            "The two faces do not stand over each other where they were measured, and a thickness is what is between them.",
            "Measure both faces over the same area.",
        ));
    }
    // The distance is taken along the one normal, the other, and the one between them.
    let mid = unit([0, 1, 2].map(|k| na[k] + nb[k])).unwrap_or(na);
    let mut whole: Option<(f64, f64)> = None;
    for n in [na, nb, mid] {
        let (Some(p), Some(q)) = (a.along(n), b.along(n)) else { continue };
        let (al, ah) = (range(p.iter().map(|r| r.0)).0, range(p.iter().map(|r| r.1)).1);
        let (bl, bh) = (range(q.iter().map(|r| r.0)).0, range(q.iter().map(|r| r.1)).1);
        let (l, h) = whole.unwrap_or((value, value));
        whole = Some((l.min(bl - ah), h.max(bh - al)));
    }
    if let Some((l, h)) = whole {
        let per_u = (a.gain() + b.gain()) / 2.0 - 1.0;
        proof.whole = Some((Lin { at: l, per_u: -per_u }, Lin { at: h, per_u }));
    }
    // Each point from the plane of the other face, where it stands over what was measured of that. The
    // other face is off its plane by no more than its form, which only the whole of it tells.
    let mut small: Option<f64> = None;
    let mut large: Option<f64> = None;
    for (of, to) in [(&a, &b), (&b, &a)] {
        let level = dot(to.o, to.axes[2]);
        let form = to.along(to.axes[2]).filter(|_| to.known).map(|r| {
            let (l, h) = (range(r.iter().map(|r| r.0)).0, range(r.iter().map(|r| r.1)).1);
            (h - level).max(level - l)
        });
        for p in &of.local {
            let w = sub([0, 1, 2].map(|k| of.o[k] + (0..3).map(|i| p[i] * of.axes[i][k]).sum::<f64>()), to.o);
            let d = dot(w, to.axes[2]).abs();
            proof.points.push(d);
            if let (Some(form), true) = (form, (0..2).all(|k| dot(w, to.axes[k]).abs() <= to.half[k])) {
                small = Some(small.map_or(d + form, |x: f64| x.min(d + form)));
                large = Some(large.map_or(d - form, |x: f64| x.max(d - form)));
            }
        }
    }
    let per_u = (a.gain() + b.gain()) / 2.0;
    proof.places = (small.map(|at| Lin { at, per_u }), large.map(|at| Lin { at, per_u: -per_u }));
    proof
}

/// The angle in radians between two directions, 0 to a right angle.
pub(super) fn lean(a: V3, b: V3) -> f64 {
    let c = cross(a, b);
    atan2(root(dot(c, c)), dot(a, b).abs()).unwrap_or(f64::NAN)
}
