//! A second, independent search for a bad place that the rules behind the switch call good (SCAN.CMP.CPT
//! REQ-023), written by somebody who has not written the rules.
//!
//! A part is a solid given by its signed distance: a profile extruded along y, with things cut out of it and
//! added to it. A scanner looks at it from some directions; every ray stops at the first surface it meets, so
//! what is hidden is not measured and what shows through an opening is. The truth at a place is the distance
//! of the place from the solid, taken from the formula and never from the program. That distance is the
//! smallest of all readings of a deviation, so a place counts as bad only when every reading is out.
//! Everything after the scan goes through the commands and the evaluation of points itself.
//!
//! `HUNT_SEED`, `HUNT_ROUNDS` and `HUNT_KIND` choose what the long run looks at, and
//! `HUNT_FROM` the first kind of several.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
#[path = "../../fid-scan-cmd/tests/synth/mod.rs"]
mod synth;
mod world;
use fid_geo_frame::Rigid;
use fid_geo_types::Mesh;
use fid_scan_cmd::{Element, Project};
use fid_uuid::Uuid;
use std::collections::BTreeMap;
use synth::{cli, cloud, field, id, list, mesh, oriented, string, FRAME};
use world::{comma, place, unit, World, EVALUATE, RULE, SCAN_FRAME};

type V2 = [f64; 2];
type V3 = [f64; 3];
/// All lengths of the parts are written in millimetres and multiplied at the end.
const MM: f64 = 1e-3;

fn add(a: V3, b: V3, k: f64) -> V3 {
    [a[0] + k * b[0], a[1] + k * b[1], a[2] + k * b[2]]
}
fn dot(a: V3, b: V3) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
fn cross(a: V3, b: V3) -> V3 {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}

/// PCG32, so that no random number is shared with the other search.
struct Dice(u64);
impl Dice {
    fn next(&mut self) -> u32 {
        let old = self.0;
        self.0 = old.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
        ((((old >> 18) ^ old) >> 27) as u32).rotate_right((old >> 59) as u32)
    }
    fn unit(&mut self) -> f64 {
        f64::from(self.next()) / 4_294_967_296.
    }
    fn between(&mut self, a: f64, b: f64) -> f64 {
        a + (b - a) * self.unit()
    }
    fn of<T: Copy>(&mut self, all: &[T]) -> T {
        all[(self.unit() * all.len() as f64) as usize]
    }
    fn chance(&mut self, p: f64) -> bool {
        self.unit() < p
    }
    /// Box and Muller.
    fn normal(&mut self) -> f64 {
        (-2. * (1. - self.unit()).ln()).sqrt() * (std::f64::consts::TAU * self.unit()).cos()
    }
}

// ------------------------------------------------------------------ solids

/// Closed loops in x and z; the material is on the left of every edge.
type Profile = Vec<Vec<V2>>;

/// The signed distance from a profile, negative in the material.
fn flat(profile: &Profile, q: V2) -> f64 {
    let (mut best, mut inside) = (f64::INFINITY, false);
    for ring in profile {
        for (i, a) in ring.iter().enumerate() {
            let b = ring[(i + 1) % ring.len()];
            let (e, w) = ([b[0] - a[0], b[1] - a[1]], [q[0] - a[0], q[1] - a[1]]);
            let t = ((w[0] * e[0] + w[1] * e[1]) / (e[0] * e[0] + e[1] * e[1])).clamp(0., 1.);
            best = best.min((w[0] - t * e[0]).hypot(w[1] - t * e[1]));
            if (a[1] > q[1]) != (b[1] > q[1]) && q[0] < e[0] * (q[1] - a[1]) / e[1] + a[0] {
                inside = !inside;
            }
        }
    }
    if inside {
        -best
    } else {
        best
    }
}

/// Something cut out of a part or added to it.
#[derive(Clone, Copy, Debug)]
enum Body {
    Ball(V3, f64),
    /// Middle, axis, radius and half its length.
    Rod(V3, V3, f64, f64),
    /// Middle, half its size, and by how much it is turned about y and then about z.
    Brick(V3, V3, f64, f64),
}
impl Body {
    fn distance(&self, q: V3) -> f64 {
        match *self {
            Body::Ball(c, r) => dot(add(q, c, -1.), add(q, c, -1.)).sqrt() - r,
            Body::Rod(c, axis, r, half) => {
                let w = add(q, c, -1.);
                let along = dot(w, axis);
                let (x, y) = ((dot(w, w) - along * along).max(0.).sqrt() - r, along.abs() - half);
                x.max(y).min(0.) + x.max(0.).hypot(y.max(0.))
            }
            Body::Brick(c, half, about_y, about_z) => {
                let [x, y, z] = add(q, c, -1.);
                let (s, k) = about_z.sin_cos();
                let (x, y) = (k * x + s * y, k * y - s * x);
                let (s, k) = about_y.sin_cos();
                let (x, z) = (k * x + s * z, k * z - s * x);
                let e = [x.abs() - half[0], y.abs() - half[1], z.abs() - half[2]];
                let out = e.map(|v| v.max(0.));
                dot(out, out).sqrt() + e[0].max(e[1]).max(e[2]).min(0.)
            }
        }
    }
}

struct Solid {
    profile: Profile,
    /// Half the length along y.
    half: f64,
    cut: Vec<Body>,
    added: Vec<Body>,
}
impl Solid {
    fn distance(&self, q: V3) -> f64 {
        let mut d = flat(&self.profile, [q[0], q[2]]).max(q[1].abs() - self.half);
        self.cut.iter().for_each(|b| d = d.max(-b.distance(q)));
        self.added.iter().for_each(|b| d = d.min(b.distance(q)));
        d
    }
}

/// Triangles of a profile by cutting ears; loops inside the first are joined to it by a bridge.
fn ears(profile: &Profile) -> (Vec<V2>, Vec<[usize; 3]>) {
    let points: Vec<V2> = profile.concat();
    let mut first = 0;
    let mut rings: Vec<Vec<usize>> = Vec::new();
    for ring in profile {
        rings.push((first..first + ring.len()).collect());
        first += ring.len();
    }
    let turn = |a: V2, b: V2, c: V2| (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0]);
    let mut outer = rings.remove(0);
    for hole in rings {
        // The nearest pair; the profiles here have simple shapes.
        let gap = |i: usize, j: usize| {
            (points[outer[i]][0] - points[hole[j]][0]).hypot(points[outer[i]][1] - points[hole[j]][1])
        };
        let pairs = (0..outer.len()).flat_map(|i| (0..hole.len()).map(move |j| (i, j)));
        let (i, j) = pairs.min_by(|a, b| gap(a.0, a.1).total_cmp(&gap(b.0, b.1))).unwrap();
        let mut next = outer[..=i].to_vec();
        next.extend((0..=hole.len()).map(|k| hole[(j + k) % hole.len()]));
        next.extend(&outer[i..]);
        outer = next;
    }
    let mut out = Vec::new();
    while outer.len() > 3 {
        let n = outer.len();
        let ear = (0..n).find(|&i| {
            let (a, b, c) = (outer[(i + n - 1) % n], outer[i], outer[(i + 1) % n]);
            let [pa, pb, pc] = [a, b, c].map(|k| points[k]);
            turn(pa, pb, pc) > 1e-12
                && outer.iter().all(|&k| {
                    let q = points[k];
                    [a, b, c].iter().any(|&m| points[m] == q)
                        || !(turn(pa, pb, q) >= 0. && turn(pb, pc, q) >= 0. && turn(pc, pa, q) >= 0.)
                })
        });
        let i = ear.expect("a profile without an ear");
        out.push([outer[(i + n - 1) % n], outer[i], outer[(i + 1) % n]]);
        outer.remove(i);
    }
    out.push([outer[0], outer[1], outer[2]]);
    (points, out)
}

/// The closed nominal mesh of a profile.
fn drawn(profile: &Profile, half: f64, put: &dyn Fn(V3) -> V3) -> Element {
    let (flat, caps) = ears(profile);
    let n = flat.len() as u64;
    let at = |y: f64| flat.iter().map(move |q| [q[0], y, q[1]]).collect::<Vec<V3>>();
    let points: Vec<V3> = at(-half).into_iter().chain(at(half)).map(|q| put(q).map(|x| x * MM)).collect();
    let mut faces = Vec::new();
    for [a, b, c] in caps.iter().map(|t| t.map(|k| k as u64)) {
        // Seen from -y, x to the right and z up, a loop to the left runs against the clock.
        faces.extend([[a, b, c], [a + n, c + n, b + n]]);
    }
    let mut first = 0;
    for ring in profile {
        let m = ring.len() as u64;
        for i in 0..m {
            let (a, b) = (first + i, first + (i + 1) % m);
            faces.extend([[a, b + n, b], [a, a + n, b + n]]);
        }
        first += m;
    }
    mesh(Mesh::from_points(FRAME, &points, &faces).unwrap())
}

// ------------------------------------------------------------------ scans

#[derive(Clone, Copy, Debug, PartialEq)]
enum Lay {
    /// A grid with this scatter, as a part of its step.
    Grid(f64),
    Random,
    /// Lines, so many times further apart than the points on them.
    Lines(f64),
}
#[derive(Clone, Copy)]
struct Hit {
    at: V3,
    normal: V3,
}
struct View {
    hits: Vec<Hit>,
    /// The cell of each on the detector and the cells along one side, for a mesh of the view.
    cells: Vec<(i64, i64)>,
    from: V3,
}
type Sigma = Box<dyn Fn(V3) -> f64>;

/// What a scanner sees from the direction `from`.
fn look(solid: &Solid, table: Option<f64>, from: V3, step: f64, lay: Lay, sigma: &Sigma, dice: &mut Dice) -> View {
    let w = unit(from);
    let side = unit(cross(if w[2].abs() < 0.9 { [0., 0., 1.] } else { [0.31, 0.95, 0.] }, w));
    let up = cross(w, side);
    let scene = |q: V3| table.map_or(f64::INFINITY, |z| q[2] - z).min(solid.distance(q));
    let (du, dv) = if let Lay::Lines(k) = lay { (step, step * k) } else { (step, step) };
    let (nu, nv) = ((9. / du) as i64, (9. / dv) as i64);
    let [a, b] = [dice.unit(), dice.unit()];
    let mut out = View { hits: Vec::new(), cells: Vec::new(), from: w.map(|x| x * 300.) };
    for (i, j) in (-nu..=nu).flat_map(|i| (-nv..=nv).map(move |j| (i, j))) {
        let (u, v) = match lay {
            Lay::Grid(k) => {
                ((i as f64 + a + k * (dice.unit() - 0.5)) * du, (j as f64 + b + k * (dice.unit() - 0.5)) * dv)
            }
            Lay::Random => (dice.between(-9., 9.), dice.between(-9., 9.)),
            Lay::Lines(_) => ((i as f64 + dice.unit()) * du, (j as f64 + b) * dv),
        };
        let mut q = add(add([side[0] * u, side[1] * u, side[2] * u], up, v), w, 12.);
        let mut far = 0.;
        let met = loop {
            let d = scene(q);
            if d < 1e-5 {
                break true;
            }
            far += d;
            if far > 40. {
                break false;
            }
            q = add(q, w, -d);
        };
        if !met {
            continue;
        }
        let h = 2e-4;
        let slope = |k: usize| {
            let mut e = [0.; 3];
            e[k] = h;
            scene(add(q, e, 1.)) - scene(add(q, e, -1.))
        };
        let g = [slope(0), slope(1), slope(2)];
        if dot(g, g) <= 0. {
            continue;
        }
        let normal = unit(g);
        // Grazing light does not come back.
        if dot(normal, w) < 0.2 {
            continue;
        }
        out.hits.push(Hit { at: add(q, normal, sigma(q) * dice.normal()), normal });
        out.cells.push((i, j));
    }
    out
}

/// The mesh that the software of a scanner makes of one view: neighbours on the detector are joined unless
/// one lies far behind the other.
fn range_mesh(view: &View, jump: f64, points: &mut Vec<V3>, faces: &mut Vec<[u64; 3]>) {
    let first = points.len() as u64;
    let known: BTreeMap<(i64, i64), u64> = view.cells.iter().enumerate().map(|(k, c)| (*c, first + k as u64)).collect();
    points.extend(view.hits.iter().map(|h| h.at));
    let w = unit(view.from);
    for &(i, j) in &view.cells {
        let get = |a: i64, b: i64| known.get(&(i + a, j + b)).copied();
        let (Some(a), Some(b), Some(c), Some(d)) = (get(0, 0), get(1, 0), get(1, 1), get(0, 1)) else { continue };
        for t in [[a, b, c], [a, c, d]] {
            let q = t.map(|k| points[k as usize]);
            let deep = q.map(|x| dot(x, w));
            let n = cross(add(q[1], q[0], -1.), add(q[2], q[0], -1.));
            if deep.iter().fold(f64::MIN, |a, b| a.max(*b)) - deep.iter().fold(f64::MAX, |a, b| a.min(*b)) < jump
                && dot(n, n) > 1e-12
            {
                faces.push(if dot(n, w) > 0. { t } else { [t[0], t[2], t[1]] });
            }
        }
    }
}

// ------------------------------------------------------------------ parts and their faults

struct Case {
    nominal: Profile,
    half: f64,
    solid: Solid,
    /// Places on the nominal with their normals.
    places: Vec<(V3, V3)>,
    table: Option<f64>,
    views: Vec<V3>,
    sigma: Option<Sigma>,
    max_angle: Option<f64>,
}

fn rect(w: f64, t: f64) -> Profile {
    vec![vec![[-w, -t], [w, -t], [w, 0.], [-w, 0.]]]
}
fn circle(r: f64, n: usize, turn: f64) -> Vec<V2> {
    let at = |i: usize| turn * std::f64::consts::TAU * (i as f64 + 0.37) / n as f64;
    (0..n).map(|i| [r * at(i).cos(), r * at(i).sin()]).collect()
}
/// The normal of the edge of `profile` that `q` lies on, if it is `off` or more from the ends of the edge.
fn edge_normal(profile: &Profile, q: V2, off: f64) -> Option<V2> {
    profile.iter().flat_map(|r| (0..r.len()).map(move |i| (r[i], r[(i + 1) % r.len()]))).find_map(|(a, b)| {
        let e = [b[0] - a[0], b[1] - a[1]];
        let len = e[0].hypot(e[1]);
        let w = [q[0] - a[0], q[1] - a[1]];
        let (along, beside) = ((w[0] * e[0] + w[1] * e[1]) / len, (w[0] * e[1] - w[1] * e[0]) / len);
        (beside.abs() < 1e-9 && along > off && along < len - off).then_some([e[1] / len, -e[0] / len])
    })
}
/// The place of the profile straight below or above x, on the edge that faces up or down.
fn above(profile: &Profile, x: f64, up: bool) -> Option<V3> {
    let mut best: Option<f64> = None;
    for ring in profile {
        for (i, a) in ring.iter().enumerate() {
            let b = ring[(i + 1) % ring.len()];
            if (a[0] > x) != (b[0] > x) {
                let z = a[1] + (b[1] - a[1]) * (x - a[0]) / (b[0] - a[0]);
                if best.is_none_or(|v| (z > v) == up) {
                    best = Some(z);
                }
            }
        }
    }
    best.map(|z| [x, 0., z])
}

const KINDS: [&str; 29] = [
    "pinhole over table",
    "perforated sheet over table",
    "crack over table",
    "pinhole at the rim over table",
    "pinhole in a lid",
    "crack in a lid",
    "pinhole in a tube",
    "short edge",
    "short edge of a casting",
    "chipped edge",
    "shifted step",
    "low step",
    "broken rib",
    "groove with undercut",
    "blade with nicks",
    "chamfer too large",
    "bridged slot",
    "burr at an edge",
    "dented sheet",
    "deep pits in a thin wall",
    "deep pits in a rib and a wide angle",
    "dome with pits",
    "bumps and pits in a step",
    "two passes that do not fit",
    // Added later, at the end, so that the parts of the kinds above stay the same.
    "pose off within its uncertainty",
    "pose off beyond its uncertainty",
    "a part that fits two ways",
    "second scan registered here",
    "corners and ribs from two scanners",
];
const WITHIN: usize = 24;
const BEYOND: usize = 25;
const TWO_WAYS: usize = 26;
const REGISTERED: usize = 27;
const TWO_SCANNERS: usize = 28;
/// The noise of the worse one of two scanners.
const WORSE: f64 = 0.02;

/// Places of `profile` near (x, y) on its upper side.
fn around(profile: &Profile, half: f64, x: f64, y: f64, wide: f64, count: usize, dice: &mut Dice) -> Vec<(V3, V3)> {
    let mut out = Vec::new();
    for k in 0..count {
        let r = if k == 0 { 0. } else { wide * dice.unit() };
        let a = dice.between(0., std::f64::consts::TAU);
        let (px, py) = (x + r * a.cos(), y + r * a.sin());
        let Some(q) = above(profile, px, true).filter(|_| py.abs() < half - 0.02) else { continue };
        if let Some(n) = edge_normal(profile, [q[0], q[2]], 0.01) {
            out.push(([q[0], py, q[2]], [n[0], 0., n[1]]));
        }
    }
    out
}

/// A part of `kind`; a good one has no fault. `step` is the distance of the points and `limit` the smaller
/// limit, both in millimetres, so that the faults are about as large as what could hide them.
fn case(kind: usize, good: bool, step: f64, limit: f64, dice: &mut Dice) -> Case {
    let half = 5.;
    let up: V3 = [0., 0., 1.];
    let all_round = vec![[0., 0., 1.], [0., 0., -1.], [1., 0., 0.3], [-1., 0., 0.3], [0., 1., 0.3], [0., -1., 0.3]];
    let small = |dice: &mut Dice| dice.between(0.7, 2.4) * step;
    let (mut cut, mut added) = (Vec::new(), Vec::new());
    let mut table = None;
    let mut views = all_round;
    let mut sigma: Option<Sigma> = None;
    let mut max_angle = None;
    // The places of the faults: x, y and how wide they are.
    let mut spots: Vec<V3> = Vec::new();
    let mut spread = |n: usize, dice: &mut Dice| {
        for _ in 0..n {
            spots.push([dice.between(-3.4, 3.4), dice.between(-3.6, 3.6), small(dice)]);
        }
    };
    let (nominal, actual): (Profile, Option<Profile>) = match KINDS[kind] {
        "pinhole over table" | "perforated sheet over table" | "crack over table" => {
            let t = dice.between(0.5, 4.);
            table = Some(-t - dice.of(&[0.5, 2., 10.]));
            spread(if kind == 1 { 24 } else { 3 }, dice);
            for [x, y, r] in &spots {
                if kind == 2 {
                    cut.push(Body::Brick([*x, *y, 0.], [0.8 * r, 1.5, 9.], 0., dice.between(0., 3.)));
                } else {
                    cut.push(Body::Rod([*x, *y, 0.], up, *r, 9.));
                }
            }
            (rect(4.5, t), None)
        }
        "pinhole at the rim over table" => {
            let t = dice.between(0.5, 4.);
            table = Some(-t - dice.of(&[0.5, 2., 10.]));
            for _ in 0..4 {
                let r = small(dice);
                spots.push([dice.of(&[-1., 1.]) * (4.5 - r - dice.between(0.05, 1.5)), dice.between(-3.5, 3.5), r]);
            }
            cut.extend(spots.iter().map(|[x, y, r]| Body::Rod([*x, *y, 0.], up, *r, 9.)));
            (rect(4.5, t), None)
        }
        "pinhole in a lid" | "crack in a lid" => {
            let (t, deep) = (dice.between(0.6, 2.), dice.between(2., 5.));
            // Open at both ends along y, so that the floor can be seen from there as well.
            views.extend([[0., 1., 0.25], [0., -1., 0.25]]);
            spread(3, dice);
            for [x, y, r] in &spots {
                if kind == 5 {
                    cut.push(Body::Brick([*x, *y, 0.], [0.8 * r, 1.5, t + 0.1], 0., dice.between(0., 3.)));
                } else {
                    cut.push(Body::Rod([*x, *y, 0.], up, *r, t + 0.1));
                }
            }
            let hole = vec![[-4., -t], [4., -t], [4., -t - deep], [-4., -t - deep]];
            let mut p = rect(5., 2. * t + deep);
            p.push(hole);
            (p, None)
        }
        "pinhole in a tube" => {
            let (r, t) = (dice.between(2.5, 4.5), dice.between(0.5, 1.2));
            views.extend([[0., 1., 0.25], [0., -1., 0.25]]);
            for _ in 0..3 {
                spots.push([dice.between(-0.6, 0.6) * r, dice.between(-3.6, 3.6), small(dice)]);
            }
            for [x, y, w] in &spots {
                let a = (x / r).acos();
                let axis = [a.cos(), 0., a.sin()];
                cut.push(Body::Rod([r * axis[0], *y, r * axis[2]], axis, *w, t + 0.3));
            }
            (vec![circle(r, 48, 1.), circle(r - t, 48, -1.)], None)
        }
        "short edge" | "short edge of a casting" => {
            let t = dice.between(0.5, 4.);
            let short = if good { 0. } else { limit * dice.between(1.2, 4.) };
            if kind == 8 {
                // Only the upper side is machined.
                let rough = dice.between(0.02, 0.08);
                sigma = Some(Box::new(move |q| if q[2] > -0.02 { 0.003 } else { rough }));
            }
            for _ in 0..8 {
                spots.push([4.5 - short * dice.between(0.02, 0.5), dice.between(-4., 4.), 0.01]);
            }
            (rect(4.5, t), Some(vec![vec![[-4.5, -t], [4.5 - short, -t], [4.5 - short, 0.], [-4.5, 0.]]]))
        }
        "chipped edge" => {
            for _ in 0..5 {
                let r = small(dice).max(1.5 * limit);
                let (x, y) = (4.5, dice.between(-4., 4.));
                spots.push([x - 0.4 * r, y, 0.5 * r]);
                cut.push(match dice.next() % 3 {
                    0 => Body::Ball([x, y, 0.], r),
                    1 => Body::Brick([x, y, 0.], [r, r, r], dice.between(0., 1.5), 0.),
                    _ => Body::Rod([x, y, 0.], up, r, dice.between(0.1, 2.)),
                });
            }
            (rect(4.5, dice.between(0.5, 4.)), None)
        }
        "shifted step" | "low step" | "bumps and pits in a step" => {
            let h = if kind == 11 { dice.between(0.7, 2.5) * limit } else { dice.between(0.4, 3.) };
            let off = if good || kind == 22 { 0. } else { limit * dice.between(-4., 4.) };
            let of = |x: f64| vec![vec![[-4.5, -h - 1.5], [4.5, -h - 1.5], [4.5, -h], [x, -h], [x, 0.], [-4.5, 0.]]];
            if kind == 22 {
                for _ in 0..6 {
                    let (x, y, r) = (dice.between(-1., 1.), dice.between(-4., 4.), small(dice));
                    spots.push([x, y, 0.7 * r]);
                    let z = if x < 0. { 0. } else { -h };
                    if dice.chance(0.5) {
                        cut.push(Body::Rod([x, y, z], up, r, dice.between(1., 5.) * limit));
                    } else {
                        added.push(Body::Rod([x, y, z], up, r, dice.between(1., 5.) * limit));
                    }
                }
            } else {
                for _ in 0..8 {
                    spots.push([off * dice.between(0., 1.), dice.between(-4., 4.), 0.05]);
                }
            }
            (of(0.), Some(of(off)))
        }
        "broken rib" => {
            let (w, h) = (dice.between(0.15, 0.6), dice.between(1., 4.));
            for _ in 0..4 {
                let (y, r) = (dice.between(-4., 4.), small(dice));
                spots.push([dice.between(-0.5, 0.5) * w, y, 0.7 * r]);
                cut.push(Body::Brick([0., y, 0.], [2., r, dice.between(2., 12.) * limit], 0., 0.));
            }
            let low = -h - 1.5;
            (vec![vec![[-4.5, low], [4.5, low], [4.5, -h], [w, -h], [w, 0.], [-w, 0.], [-w, -h], [-4.5, -h]]], None)
        }
        "groove with undercut" => {
            let (w, h) = (dice.between(0.3, 1.5), dice.between(1., 3.));
            for _ in 0..4 {
                let (y, r) = (dice.between(-4., 4.), small(dice));
                let s = dice.between(0.05, 0.9);
                spots.push([s * w, y, 0.6 * r]);
                cut.push(Body::Ball([s * w, y, -h * (1. - s)], r));
            }
            (vec![vec![[-4.5, -h - 2.], [4.5, -h - 2.], [4.5, 0.], [w, 0.], [0., -h], [-w, 0.], [-4.5, 0.]]], None)
        }
        "blade with nicks" => {
            let t = dice.between(0.3, 3.);
            for _ in 0..5 {
                let (y, r) = (dice.between(-4., 4.), small(dice).max(1.5 * limit));
                let x = 4.5 - dice.between(0., 1.5) * r;
                spots.push([x - 0.2 * r, y, 0.7 * r]);
                cut.push(Body::Rod([x, y, 0.], up, r, 9.));
            }
            (vec![vec![[-4.5, -t], [4.5, -0.02], [4.5, 0.], [-4.5, 0.]]], None)
        }
        "chamfer too large" => {
            let (c, k) = (dice.between(0.3, 1.5), dice.between(0.3, 3.));
            let off = if good { 0. } else { limit * dice.between(1.2, 4.) };
            let of = |c: f64| vec![vec![[-4.5, -5.], [4.5, -5.], [4.5, -c * k], [4.5 - c, 0.], [-4.5, 0.]]];
            for _ in 0..8 {
                spots.push([4.5 - c - off * dice.between(-1., 0.9), dice.between(-4., 4.), 0.02]);
            }
            (of(c), Some(of(c + off)))
        }
        "bridged slot" => {
            let (w, h) = (dice.between(0.2, 1.), dice.between(1., 3.));
            for _ in 0..4 {
                let (y, r) = (dice.between(-4., 4.), small(dice));
                spots.push([dice.between(-0.9, 0.9) * w, y, 0.7 * r]);
                added.push(Body::Brick([0., y, -h], [w, r, dice.between(1.5, 12.) * limit], 0., 0.));
            }
            let low = -h - 1.5;
            (vec![vec![[-4.5, low], [4.5, low], [4.5, 0.], [w, 0.], [w, -h], [-w, -h], [-w, 0.], [-4.5, 0.]]], None)
        }
        "burr at an edge" => {
            for _ in 0..5 {
                let (y, r, high) = (dice.between(-4., 4.), small(dice), limit * dice.between(1.5, 5.));
                let x = 4.5 - dice.between(-0.05, 0.2);
                spots.push([x - 0.05, y, 0.7 * r]);
                added.push(Body::Brick([x, y, 0.], [dice.between(0.04, 0.2), r, high], dice.between(-0.6, 0.6), 0.));
            }
            (rect(4.5, dice.between(0.5, 4.)), None)
        }
        "dented sheet" => {
            let t = dice.between(0.4, 1.);
            // Both sides move together.
            let (x, y, r) = (dice.between(-2., 2.), dice.between(-2., 2.), dice.between(4., 12.));
            let deep = dice.between(1.5, 8.) * limit;
            cut.push(Body::Ball([x, y, r - deep], r));
            added.push(Body::Rod([x, y, -t - 0.5 * deep], up, (2. * r * deep).sqrt().min(2.), 0.5 * deep));
            spots.extend([[x, y, 0.6 * (2. * r * deep).sqrt()]; 6]);
            (rect(4.5, t), None)
        }
        "deep pits in a thin wall" | "deep pits in a rib and a wide angle" | "two passes that do not fit" => {
            let t = dice.between(0.5, 3.);
            let w = if kind == 20 { dice.between(0.5, 1.8) * limit } else { 4.5 };
            if kind == 20 {
                max_angle = Some(dice.of(&[1.6, 2., std::f64::consts::PI]));
            }
            for _ in 0..6 {
                let r = small(dice).min(0.8 * w);
                let (x, y) = ((w - r).max(0.) * dice.between(-0.9, 0.9), dice.between(-4., 4.));
                spots.push([x, y, 0.7 * r]);
                // It ends at the other face, short of it, or anywhere.
                let deep = if dice.chance(0.6) { t - dice.between(0., 0.1) } else { dice.between(1.2 * limit, t) };
                cut.push(match dice.next() % 2 {
                    0 => Body::Rod([x, y, 0.], up, r, deep),
                    _ => Body::Rod([x, y, 0.], unit([dice.between(-0.4, 0.4), dice.between(-0.4, 0.4), 1.]), r, deep),
                });
            }
            (rect(w, t), None)
        }
        "pose off within its uncertainty"
        | "pose off beyond its uncertainty"
        | "a part that fits two ways"
        | "second scan registered here" => {
            let t = dice.between(0.8, 4.);
            for _ in 0..4 {
                let r = small(dice).max(1.5 * limit);
                let (x, y) = (dice.between(-3.5, 3.5), dice.between(-3.8, 3.8));
                spots.push([x, y, 0.6 * r]);
                cut.push(Body::Rod([x, y, 0.], up, r, dice.between(1.5, 6.) * limit));
            }
            // Or the whole upper side is off, and nothing else is: a wrong pose can hide that.
            let off = if good || kind == TWO_WAYS || dice.chance(0.5) { 0. } else { limit * dice.between(1.1, 2.) };
            if off > 0. {
                cut.clear();
            }
            (rect(4.5, t), Some(vec![vec![[-4.5, -t], [4.5, -t], [4.5, -off], [-4.5, -off]]]))
        }
        "corners and ribs from two scanners" => {
            let (w, h) = (dice.between(0.2, 0.8), dice.between(1., 4.));
            for k in 0..6 {
                let r = small(dice).max(1.5 * limit);
                // Every second one is where the upper side, a flank and the end of the rib meet.
                let (x, y) = if k % 2 == 0 {
                    (dice.of(&[-1., 1.]) * w, dice.of(&[-1., 1.]) * half)
                } else {
                    (dice.between(-1., 1.) * w, dice.between(-4., 4.))
                };
                spots.push([0.8 * x, y - 0.3 * r * y.signum(), 0.6 * r]);
                cut.push(Body::Brick([x, y, 0.], [r, r, dice.between(1.5, 10.) * limit], 0., dice.between(0., 1.5)));
            }
            let low = -h - 1.5;
            (vec![vec![[-4.5, low], [4.5, low], [4.5, -h], [w, -h], [w, 0.], [-w, 0.], [-w, -h], [-4.5, -h]]], None)
        }
        _ => {
            let (r, t) = (dice.between(5., 12.), dice.between(0.6, 3.));
            let arc = |r: f64| {
                (0..=40).map(move |i| 0.9 - 0.045 * f64::from(i)).map(move |a: f64| [r * a.sin() * 0.8, r * a.cos()])
            };
            let mut ring: Vec<V2> = arc(r).collect();
            ring.extend(arc(r - t).collect::<Vec<_>>().into_iter().rev());
            ring.iter_mut().for_each(|q| q[1] -= r);
            for _ in 0..4 {
                let (x, y, w) = (dice.between(-3., 3.), dice.between(-4., 4.), small(dice));
                spots.push([x, y, 0.7 * w]);
                cut.push(Body::Rod(
                    [x, y, above(&vec![ring.clone()], x, true).unwrap()[2]],
                    up,
                    w,
                    dice.between(1.3 * limit, t),
                ));
            }
            (vec![ring], None)
        }
    };
    if good {
        (cut, added) = (Vec::new(), Vec::new());
        spots = (0..10).map(|_| [dice.between(-4.2, 4.2), dice.between(-4.2, 4.2), 0.2]).collect();
        if matches!(
            KINDS[kind],
            "broken rib" | "deep pits in a rib and a wide angle" | "corners and ribs from two scanners"
        ) {
            spots.iter_mut().for_each(|s| *s = [0.1 * s[0] * limit, s[1], 0.1 * limit]);
        }
    }
    let count = 48 / spots.len();
    let places = spots.iter().flat_map(|[x, y, r]| around(&nominal, half, *x, *y, *r, count, dice)).collect();
    let solid = Solid { profile: actual.unwrap_or_else(|| nominal.clone()), half, cut, added };
    Case { nominal, half, solid, places, table, views, sigma, max_angle }
}

// ------------------------------------------------------------------ one part, scanned and judged

#[derive(Default, Debug, Clone, Copy)]
struct Tally {
    bad: usize,
    /// Bad places called good: where points were measured through the opening or at the bottom of the fault,
    /// where points of the fault lie elsewhere in the search radius, and where nothing shows it.
    shown: usize,
    aside: usize,
    unseen: usize,
    good: usize,
    decided: usize,
}
const FORMS: [&str; 8] = [
    "one fused file with normals",
    "files with normals, merged",
    "scanner positions, merged",
    "guessed normals",
    "mesh from a file",
    "meshed here",
    "cleaned, meshed, smoothed",
    "one file of all passes with normals",
];

/// Of overlapping passes only points that are not close to one of an earlier pass, as the software of a scanner
/// keeps them.
fn fused(seen: &[View], least: f64) -> Vec<Hit> {
    let mut cells: BTreeMap<[i64; 3], Vec<(usize, V3)>> = BTreeMap::new();
    let mut out = Vec::new();
    for (k, h) in seen.iter().enumerate().flat_map(|(k, v)| v.hits.iter().map(move |h| (k, h))) {
        let c = h.at.map(|x| (x / least).floor() as i64);
        let near = (0..27).any(|n| {
            let q = [c[0] + n % 3 - 1, c[1] + n / 3 % 3 - 1, c[2] + n / 9 - 1];
            cells.get(&q).is_some_and(|all| {
                all.iter().any(|(of, x)| {
                    let v = add(*x, h.at, -1.);
                    *of != k && dot(v, v) < least * least
                })
            })
        });
        if !near {
            cells.entry(c).or_default().push((k, h.at));
            out.push(*h);
        }
    }
    out
}

/// A rotation anywhere.
fn rotation(dice: &mut Dice) -> [V3; 3] {
    let x = unit([dice.normal(), dice.normal(), dice.normal()]);
    let y = unit(cross(x, [dice.normal(), dice.normal(), dice.normal()]));
    [x, y, cross(x, y)]
}
fn turned(m: &[V3; 3], q: V3) -> V3 {
    m.map(|r| dot(r, q))
}

/// A small motion that moves no point of a part by more than `most`.
fn nudge(most: f64, dice: &mut Dice) -> ([V3; 3], V3) {
    let axis = unit([dice.normal(), dice.normal(), dice.normal()]);
    // The corners are up to 8 mm from the middle.
    let (s, c) = (0.5 * most / 8. * dice.between(-1., 1.)).sin_cos();
    let [x, y, z] = axis;
    let k = 1. - c;
    let m = [
        [c + x * x * k, x * y * k - z * s, x * z * k + y * s],
        [y * x * k + z * s, c + y * y * k, y * z * k - x * s],
        [z * x * k - y * s, z * y * k + x * s, c + z * z * k],
    ];
    (m, unit([dice.normal(), dice.normal(), dice.normal()]).map(|v| 0.5 * most * v))
}

struct Setting {
    kind: usize,
    good: bool,
    form: usize,
    lay: Lay,
}

fn trial(set: &Setting, seed: u64, show: bool, reasons: &mut BTreeMap<String, usize>) -> Tally {
    let mut dice = Dice(seed);
    let step = dice.between(0.1, 0.32);
    let noise = dice.of(&[0.001, 0.003, 0.005, 0.01, 0.02]);
    let limit = dice.of(&[0.03, 0.05, 0.1, 0.2]) * dice.between(1., 1.5);
    let limit = limit.max(6. * noise);
    let (lower, upper) = match dice.next() % 4 {
        0 => (-limit, limit * dice.between(1., 10.)),
        1 => (-limit * dice.between(1., 10.), limit),
        _ => (-limit, limit),
    };
    // Good parts are of ordinary quality and scanned as is usual.
    let (step, noise, limit, lower, upper) =
        if set.good { (0.15, 0.005, 0.1, -0.1, 0.1) } else { (step, noise, limit, lower, upper) };
    let c = case(set.kind, set.good, step, limit, &mut dice);
    let radius = if set.good { 1. } else { dice.of(&[0.3, 0.6, 1., 1.5, 2.5]) * dice.between(0.9, 1.1) };
    let turn = if dice.chance(0.3) { [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]] } else { rotation(&mut dice) };
    let sigma = c.sigma.unwrap_or_else(|| Box::new(move |_| noise));

    // Often a part is seen from above and below only, and then no wall of an opening is.
    let views = if dice.chance(0.5) && set.kind != REGISTERED { &c.views[..2] } else { &c.views[..] };
    let worse: Sigma = Box::new(|_| WORSE);
    let mut seen: Vec<View> = (views.iter().enumerate())
        .map(|(k, w)| {
            let sigma = if set.kind == TWO_SCANNERS && k % 2 == 1 { &worse } else { &sigma };
            look(&c.solid, c.table, *w, step, set.lay, sigma, &mut dice)
        })
        .collect();
    if set.kind == TWO_SCANNERS {
        // The worse scanner sees the upper side as well.
        seen.push(look(&c.solid, c.table, [0.3, 0.2, 1.], step, set.lay, &worse, &mut dice));
    }
    if KINDS[set.kind] == "two passes that do not fit" && !set.good {
        let off = 0.5 * limit * dice.between(0.3, 0.9);
        let mut again = look(&c.solid, c.table, c.views[0], step, set.lay, &sigma, &mut dice);
        again.hits.iter_mut().for_each(|h| h.at[2] += off);
        seen.push(again);
    }
    seen.retain(|v| v.hits.len() > 20);
    if seen.is_empty() {
        return Tally::default();
    }
    let put = |q: V3| turned(&turn, q);
    let metres = |q: V3| put(q).map(|x| x * MM);

    let mut p = Project::default();
    p.elements.insert(id(1), drawn(&c.nominal, c.half, &put));
    // The normals of a file are off by a few degrees.
    let mut tilt = |n: V3, dice: &mut Dice| put(unit(add(n, [dice.normal(), dice.normal(), dice.normal()], 0.05)));
    let mut key = 10u128;
    let mut clouds: Vec<Uuid> = Vec::new();
    let run = |p: &mut Project, line: String| cli(p, &line).map(|r| r.0);
    let everything: Vec<Hit> = seen.iter().flat_map(|v| v.hits.iter().copied()).collect();
    let one: Vec<Hit> = if set.form == 7 { everything.clone() } else { fused(&seen, 0.8 * step) };
    let whole = |dice: &mut Dice, tilt: &mut dyn FnMut(V3, &mut Dice) -> V3| {
        let at: Vec<V3> = one.iter().map(|h| metres(h.at)).collect();
        let normals: Vec<V3> = one.iter().map(|h| tilt(h.normal, dice)).collect();
        (at, normals)
    };
    let merge = |p: &mut Project, clouds: &[Uuid]| {
        if let [one] = clouds {
            return *one;
        }
        let names: Vec<String> = clouds.iter().map(Uuid::to_string).collect();
        cli(p, &format!("cloud merge-clouds --clouds {}", names.join(" "))).unwrap().0[0]
    };
    let actual = match FORMS[set.form] {
        _ if set.kind == REGISTERED => {
            // The first scan is in the frame of the nominal; the second one was moved and is registered to it.
            // Both see the upper side and two flanks, which fix the pose.
            let mut scans: [Vec<Hit>; 2] = [Vec::new(), Vec::new()];
            for (k, v) in seen.iter().enumerate() {
                scans[k % 2].extend(v.hits.iter().copied());
            }
            for w in c.views.iter().step_by(2) {
                scans[1].extend(look(&c.solid, c.table, *w, step, set.lay, &sigma, &mut dice).hits);
            }
            let (m, shift) = nudge(0.2, &mut dice);
            for (k, hits) in scans.iter().enumerate() {
                let moved = |q: V3| if k == 1 { add(turned(&m, q), shift, 1.) } else { q };
                let at: Vec<V3> = hits.iter().map(|h| moved(put(h.at)).map(|x| x * MM)).collect();
                let normals: Vec<V3> = hits.iter().map(|h| tilt(h.normal, &mut dice)).collect();
                let normals: Vec<V3> = normals.iter().map(|n| if k == 1 { turned(&m, *n) } else { *n }).collect();
                p.elements.insert(id(20 + k as u128), oriented(&at, &normals));
            }
            let settled = if dice.chance(0.5) { "" } else { " --accept-not-converged" };
            let line = format!("cloud register-pair --moving {} --fixed {}", id(21), id(20));
            let made = run(&mut p, format!("{line} --metric point_to_plane --max-samples 2000{settled}"));
            if std::env::var("HUNT_ONE").is_ok() {
                println!("{made:?}");
            }
            let Ok(made) = made else {
                *reasons.entry("refused".into()).or_default() += c.places.len();
                return Tally::default();
            };
            if made.len() < 2 {
                *reasons.entry("refused".into()).or_default() += c.places.len();
                return Tally::default();
            }
            let both = merge(&mut p, &made);
            if set.form % 2 == 0 {
                both
            } else {
                let cell = 2.2 * step * MM;
                let line = format!("mesh polygonize-cloud --cloud {both} --resolution {cell} --max-gap {}", 2. * cell);
                run(&mut p, format!("{line} --max-deviation 5mm")).unwrap_or(vec![both])[0]
            }
        }
        "files with normals, merged" | "scanner positions, merged" => {
            for v in &seen {
                key += 1;
                let at: Vec<V3> = v.hits.iter().map(|h| metres(h.at)).collect();
                if set.form == 1 {
                    let normals: Vec<V3> = v.hits.iter().map(|h| tilt(h.normal, &mut dice)).collect();
                    p.elements.insert(id(key), oriented(&at, &normals));
                    clouds.push(id(key));
                } else {
                    p.elements.insert(id(key), cloud(&at));
                    let made = run(&mut p, format!("cloud estimate-normals --cloud {} --k 12", id(key))).unwrap()[0];
                    let from = comma(&metres(v.from));
                    let line = format!("cloud orient-normals --cloud {made} --mode sensor_origin --origin {from}");
                    clouds.push(run(&mut p, line).unwrap()[0]);
                }
            }
            merge(&mut p, &clouds)
        }
        "guessed normals" => {
            let (at, _) = whole(&mut dice, &mut tilt);
            p.elements.insert(id(2), cloud(&at));
            let made = run(&mut p, format!("cloud estimate-normals --cloud {} --k 12", id(2))).unwrap()[0];
            run(&mut p, format!("cloud orient-normals --cloud {made} --propagate --axis z")).unwrap()[0]
        }
        "mesh from a file" => {
            let (mut points, mut faces) = (Vec::new(), Vec::new());
            let jump = dice.of(&[1., 4., 50.]) * step;
            seen.iter().for_each(|v| range_mesh(v, jump, &mut points, &mut faces));
            let points: Vec<V3> = points.into_iter().map(metres).collect();
            p.elements.insert(id(2), mesh(Mesh::from_points(FRAME, &points, &faces).unwrap()));
            id(2)
        }
        form => {
            let (at, normals) = whole(&mut dice, &mut tilt);
            p.elements.insert(id(2), oriented(&at, &normals));
            let mut actual = id(2);
            if form == "cleaned, meshed, smoothed" {
                let line = format!("cloud remove-outliers --cloud {actual} --method radius --min-count 4 --radius");
                actual = run(&mut p, format!("{line} {}", 1.8 * step * MM)).unwrap_or(vec![actual])[0];
            }
            if !form.starts_with("one f") {
                let cell = 2.2 * step * MM;
                let line =
                    format!("mesh polygonize-cloud --cloud {actual} --resolution {cell} --max-gap {}", 2. * cell);
                actual = run(&mut p, format!("{line} --max-deviation 5mm")).unwrap_or(vec![actual])[0];
            }
            if form == "cleaned, meshed, smoothed" {
                let line = format!("mesh smooth --mesh {actual} --max-displacement 0.01mm --iterations 5");
                actual = run(&mut p, line).unwrap_or(vec![actual])[0];
            }
            actual
        }
    };
    let mut aligned = String::new();
    if set.kind < WITHIN && matches!(set.form, 0 | 7) && dice.chance(0.3) {
        // The scan in a frame of its own, with the pose that puts it onto the nominal.
        let m = rotation(&mut dice);
        let shift = [0.01, -0.02, 0.005];
        let back = |q: V3| {
            let q = add(q, shift, -1.);
            [0, 1, 2].map(|k| m[0][k] * q[0] + m[1][k] * q[1] + m[2][k] * q[2])
        };
        let Some(Element::Cloud(c)) = p.elements.get(&id(2)) else { panic!() };
        let at: Vec<V3> = (0..c.data.len()).map(|i| back(c.data.point(i).unwrap())).collect();
        let normals: Vec<V3> = (0..c.data.len())
            .map(|i| c.data.attributes().normal_at(i).unwrap())
            .map(|n| unit([0, 1, 2].map(|k| m[0][k] * n[0] + m[1][k] * n[1] + m[2][k] * n[2])))
            .collect();
        let data = fid_geo_types::PointCloud::from_points(SCAN_FRAME, &at).unwrap();
        let vectors = normals.into_iter().map(Some).collect();
        let mut moved = fid_scan_cmd::Cloud::new(data);
        moved.sparse = Some(fid_scan_cmd::Normals::from_vectors(&moved.data, vectors).unwrap().into());
        p.elements.insert(id(2), Element::Cloud(Box::new(moved)));
        let pose = Rigid::new(m, shift).unwrap();
        p.elements.insert(id(3), Element::Alignment { from: SCAN_FRAME, to: FRAME, pose });
        aligned = format!(" --alignment {}", id(3));
    }

    // What the person declares, and by how much the pose is really off.
    let mut declared = 0.001;
    if matches!(set.kind, WITHIN | BEYOND | TWO_WAYS) {
        let (m, shift) = if set.kind == TWO_WAYS {
            // Half a turn about the normal of the plate puts it onto itself.
            let axis = put([0., 0., 1.]);
            let half_turn = |i: usize, j: usize| 2. * axis[i] * axis[j] - f64::from(u8::from(i == j));
            ([0, 1, 2].map(|i| [0, 1, 2].map(|j| half_turn(i, j))), [0.; 3])
        } else {
            declared = limit * dice.between(0.1, 0.4);
            let part = if set.kind == WITHIN { dice.between(0.3, 1.) } else { dice.between(2., 4.) };
            nudge(declared * part, &mut dice)
        };
        let pose = Rigid::new(m, shift.map(|x| x * MM)).unwrap();
        p.elements.insert(id(3), Element::Alignment { from: FRAME, to: FRAME, pose });
        aligned = format!(" --alignment {}", id(3));
    }
    let mut w = World::new(p);
    let mut asked = Vec::new();
    for (at, normal) in &c.places {
        let limits = format!("--upper {} --lower {} --search-radius {}", upper * MM, lower * MM, radius * MM);
        let angle = c.max_angle.map(|a| format!(" --max-angle {a}")).unwrap_or_default();
        let line = format!("{} {limits}{angle} {RULE}", place(metres(*at), put(*normal)));
        // A place on an edge has no normal; the program refuses it.
        let Ok(out) = w.run(&line) else { continue };
        let name = string(&list(field(&out, "outputs"))[0]).to_owned();
        w.declare(&name, declared * MM);
        asked.push((name, *at, *normal));
    }
    let mut t = Tally::default();
    if asked.is_empty() {
        return t;
    }
    let names: Vec<&str> = asked.iter().map(|a| a.0.as_str()).collect();
    // A scan that the program refuses to read, for too few normals, gives no decision.
    let Ok(report) = w.run(&format!("{EVALUATE} {} --actual {actual}{aligned}", names.join(" "))) else {
        *reasons.entry("refused".into()).or_default() += asked.len();
        return Tally { good: if set.good { asked.len() } else { 0 }, ..t };
    };
    for (row, (_, at, normal)) in list(field(&report, "points")).iter().zip(&asked) {
        let off = c.solid.distance(*at);
        // Outside the material some is missing.
        let allowed = if off > 0. { -lower } else { upper };
        let most = if set.kind == TWO_SCANNERS { WORSE } else { sigma(*at).max(noise) };
        let pose = if set.kind == WITHIN { declared } else { 0. };
        let bad = off.abs() > allowed + pose + 4. * most + 0.002;
        let called_good = string(field(row, "decision")) == "CONFORMS";
        if set.good && !bad {
            note(set, &c.nominal, c.half, radius, (*at, *normal), row, [lower, upper], reasons);
        }
        if bad && set.kind >= WITHIN {
            let why = if let fid_canon::CValue::Str(s) = field(row, "reason") { s.as_str() } else { "decided" };
            let said = string(field(row, "decision"));
            *reasons.entry(format!("bad {} | {said} {why}", KINDS[set.kind])).or_default() += 1;
        }
        if bad {
            t.bad += 1;
        } else if set.good {
            t.good += 1;
            t.decided += usize::from(called_good);
            if !called_good {
                let why = if let fid_canon::CValue::Str(s) = field(row, "reason") { s.as_str() } else { "none" };
                *reasons.entry(why.to_owned()).or_default() += 1;
            }
        }
        if bad && called_good {
            // What the scanner saw from this side where the surface should be.
            let through = everything.iter().filter(|h| {
                let v = add(h.at, *at, -1.);
                let along = dot(v, *normal);
                dot(v, v) - along * along < off * off && dot(h.normal, *normal) > 0. && along < lower
            });
            let through = through.count();
            // What it saw of the fault anywhere in the search radius: points of the part that are out of the limits
            // of this place from every face, and do not face away from it.
            let aside = everything.iter().filter(|h| {
                let v = add(h.at, *at, -1.);
                let along = dot(v, *normal);
                let d = flat(&c.nominal, [h.at[0], h.at[2]]);
                dot(v, v) - along * along < radius * radius
                    && dot(h.normal, *normal) > -0.5
                    && c.solid.distance(h.at).abs() < 0.3
                    && !(lower - 3. * most..=upper + 3. * most).contains(&d)
            });
            let aside = aside.count();
            if through > 0 {
                t.shown += 1;
            } else if aside > 0 {
                t.aside += 1;
            } else {
                t.unseen += 1;
            }
            if show && std::env::var("HUNT_ONE").is_ok() {
                for h in &everything {
                    let v = add(h.at, *at, -1.);
                    let along = dot(v, *normal);
                    let beside = (dot(v, v) - along * along).max(0.).sqrt();
                    if beside < 1.5 * off.abs() {
                        println!(
                            "   point beside {beside:.3} height {along:.3} normal along {:.2} at {:.3?} normal {:.2?}, \
                             {:.3} from the nominal",
                            dot(h.normal, *normal),
                            h.at,
                            h.normal,
                            flat(&c.nominal, [h.at[0], h.at[2]])
                        );
                    }
                }
            }
            if show {
                println!(
                    "CALLED GOOD {} | {} | {:?} seed {seed}: at {at:.3?} normal {normal:.2?}, {off:.3} mm off, limits \
                     {lower:.3} to {upper:.3}, radius {radius:.2}, spacing {step:.3}, noise {noise}, {through} points \
                     seen through and {aside} beside, value {:?}, widest gap {:?}, not judged {:?}",
                    KINDS[set.kind],
                    FORMS[set.form],
                    set.lay,
                    field(row, "value"),
                    field(field(row, "points_outside"), "widest_gap_allowed"),
                    field(field(row, "points_outside"), "not_judged")
                );
            }
        }
    }
    t
}

/// What is said against a good place, whatever else is said, by kind, form and lay, and whether an edge of the
/// part lies within the search radius.
#[allow(clippy::too_many_arguments)]
fn note(
    set: &Setting,
    nominal: &Profile,
    half: f64,
    radius: f64,
    (at, _): (V3, V3),
    row: &fid_canon::CValue,
    [lower, upper]: [f64; 2],
    said: &mut BTreeMap<String, usize>,
) {
    use fid_canon::CValue as V;
    // A corner of the profile, not a facet of a curve.
    let corner = nominal.iter().any(|r| {
        (0..r.len()).any(|i| {
            let (a, b, c) = (r[(i + r.len() - 1) % r.len()], r[i], r[(i + 1) % r.len()]);
            let (u, v) = ([b[0] - a[0], b[1] - a[1]], [c[0] - b[0], c[1] - b[1]]);
            let turn = (u[0] * v[1] - u[1] * v[0]).atan2(u[0] * v[0] + u[1] * v[1]).abs();
            turn > 0.35 && (at[0] - b[0]).hypot(at[2] - b[1]) < radius
        })
    });
    let edge = if corner || half - at[1].abs() < radius { "edge near" } else { "no edge near" };
    let outside = field(row, "points_outside");
    let mut against = vec!["all"];
    if let V::Num(v) = field(row, "value") {
        if !(lower * MM..=upper * MM).contains(v) {
            against.push("value outside");
        }
    }
    if let V::Obj(o) = outside {
        if matches!(o["count"], V::Num(n) if n > 0.) {
            against.push("points outside");
            let far = |w: &V| matches!(field(w, "deviation"), V::Num(d) if d.abs() > 0.5 * MM);
            let far = list(&o["worst"]).iter().any(far);
            against.push(if far { "points outside, by more than 0.5 mm" } else { "points outside, all by less" });
        }
        if !matches!(o["swapped"], V::Null) {
            against.push("swapped");
        }
        if o["side_guessed"] == V::Bool(true) {
            against.push("side guessed");
        }
        if o["gap"] == V::Bool(true) {
            against.push("gap");
        }
    }
    for what in against {
        for by in [edge.to_owned(), KINDS[set.kind].into(), FORMS[set.form].into(), format!("{:?}", set.lay)] {
            *said.entry(format!("{by} | {what}")).or_default() += 1;
        }
    }
}

fn chosen(name: &str, otherwise: u64) -> u64 {
    std::env::var(name).ok().and_then(|v| v.parse().ok()).unwrap_or(otherwise)
}

const LAYS: [Lay; 5] = [Lay::Grid(0.), Lay::Grid(0.2), Lay::Grid(0.5), Lay::Random, Lay::Lines(2.)];
/// How the points of the part with this seed lie.
fn lay_of(seed: u64) -> Lay {
    Dice(seed ^ 77).of(&LAYS)
}

/// Rounds of every kind in every form on several threads: what was found by kind and by form.
fn hunt(seed: u64, rounds: u64, good: bool, show: bool) -> [Vec<Tally>; 3] {
    let only = std::env::var("HUNT_KIND").ok().and_then(|v| v.parse::<usize>().ok());
    let from = chosen("HUNT_FROM", 0) as usize;
    let jobs: Vec<(usize, usize, u64)> = (0..rounds)
        .flat_map(|r| (0..KINDS.len()).flat_map(move |k| (0..FORMS.len()).map(move |f| (k, f, r))))
        .filter(|(k, _, _)| only.is_none_or(|o| o == *k) && *k >= from)
        .collect();
    let next = std::sync::atomic::AtomicUsize::new(0);
    let sums = std::sync::Mutex::new([KINDS.len(), FORMS.len(), LAYS.len()].map(|n| vec![Tally::default(); n]));
    let reasons = std::sync::Mutex::new(BTreeMap::new());
    std::thread::scope(|s| {
        for _ in 0..4 {
            s.spawn(|| {
                while let Some(&(kind, form, round)) = jobs.get(next.fetch_add(1, std::sync::atomic::Ordering::Relaxed))
                {
                    let own =
                        seed ^ (round << 24 | (kind as u64) << 8 | form as u64).wrapping_mul(0x9e37_79b9_97f4_a7c5);
                    let lay = lay_of(own);
                    let mut why = BTreeMap::new();
                    let t = trial(&Setting { kind, good, form, lay }, own, show, &mut why);
                    let mut sums = sums.lock().unwrap();
                    let [kinds, forms, lays] = &mut *sums;
                    let how = LAYS.iter().position(|l| *l == lay).unwrap();
                    for into in [&mut kinds[kind], &mut forms[form], &mut lays[how]] {
                        into.bad += t.bad;
                        into.shown += t.shown;
                        into.aside += t.aside;
                        into.unseen += t.unseen;
                        into.good += t.good;
                        into.decided += t.decided;
                    }
                    for (k, n) in why {
                        *reasons.lock().unwrap().entry(k).or_insert(0usize) += n;
                    }
                }
            });
        }
    });
    let sums = sums.into_inner().unwrap();
    println!("seed {seed}, {rounds} rounds, good parts {good}, {} parts", jobs.len());
    let lays = LAYS.map(|l| format!("{l:?}"));
    for (names, all) in [KINDS.to_vec(), FORMS.to_vec(), lays.iter().map(String::as_str).collect()].iter().zip(&sums) {
        names.iter().zip(all).for_each(|(name, t)| println!("{name}: {t:?}"));
    }
    let (said, why): (BTreeMap<String, usize>, BTreeMap<String, usize>) =
        reasons.into_inner().unwrap().into_iter().partition(|(k, _)| k.contains(" | "));
    println!("why good places are not decided: {why:?}");
    said.iter().for_each(|(k, n)| println!("said: {k}: {n}"));
    sums
}

/// The kinds of fault that the long search never found called good, one part of each. The kinds that it did find
/// have their examples below, which fail and are not in the normal run.
#[test]
fn a_few_bad_parts_are_not_called_good() {
    let mut bad = 0;
    for (n, name) in ["shifted step", "broken rib", "chamfer too large", "dented sheet"].iter().enumerate() {
        let kind = KINDS.iter().position(|k| k == name).unwrap();
        let seed = 4242 + n as u64;
        let set = Setting { kind, good: false, form: n % FORMS.len(), lay: lay_of(seed) };
        let t = trial(&set, seed, true, &mut BTreeMap::new());
        assert_eq!((t.shown, t.aside, t.unseen), (0, 0, 0), "{name}");
        bad += t.bad;
    }
    assert!(bad > 40, "{bad}");
}

#[test]
#[ignore = "a long search; run with --release"]
fn search_for_bad_places_called_good() {
    hunt(chosen("HUNT_SEED", 1), chosen("HUNT_ROUNDS", 4), false, true);
}

/// One part again: `HUNT_ONE=kind,form,seed`, as a long run names it.
#[test]
#[ignore = "looks at one part"]
fn one_part_again() {
    let Ok(one) = std::env::var("HUNT_ONE") else { return };
    let v: Vec<u64> = one.split(',').map(|x| x.parse().unwrap()).collect();
    let set = Setting { kind: v[0] as usize, good: false, form: v[1] as usize, lay: lay_of(v[2]) };
    println!("{:?}", trial(&set, v[2], true, &mut BTreeMap::new()));
}

#[test]
#[ignore = "a long search; run with --release"]
fn how_many_good_places_are_decided() {
    hunt(chosen("HUNT_SEED", 1), chosen("HUNT_ROUNDS", 4), true, false);
}

// ------------------------------------------------------------------ the smallest examples

/// A regular scan without a turn: what the rules say of `places`, each with its reason or `CONFORMS`.
struct Plain {
    nominal: Profile,
    solid: Solid,
    table: Option<f64>,
    views: Vec<V3>,
    step: f64,
    limit: f64,
    radius: f64,
    max_angle: f64,
}
impl Plain {
    fn new(nominal: Profile, solid: Profile) -> Plain {
        Plain {
            nominal,
            solid: Solid { profile: solid, half: 5., cut: Vec::new(), added: Vec::new() },
            table: None,
            views: vec![[0., 0., 1.], [0., 0., -1.]],
            step: 0.2,
            limit: 0.1,
            radius: 1.5,
            max_angle: std::f64::consts::FRAC_PI_4,
        }
    }
    fn says(&self, places: &[(V3, V3)]) -> Vec<String> {
        let mut dice = Dice(5);
        let sigma: Sigma = Box::new(|_| 0.002);
        let look = |w: &V3, dice: &mut Dice| look(&self.solid, self.table, *w, self.step, Lay::Grid(0.), &sigma, dice);
        let seen: Vec<View> = self.views.iter().map(|w| look(w, &mut dice)).collect();
        let hits = fused(&seen, 0.8 * self.step);
        let at: Vec<V3> = hits.iter().map(|h| h.at.map(|x| x * MM)).collect();
        let normals: Vec<V3> = hits.iter().map(|h| h.normal).collect();
        let mut p = Project::default();
        p.elements.insert(id(1), drawn(&self.nominal, self.solid.half, &|q| q));
        p.elements.insert(id(2), oriented(&at, &normals));
        let mut w = World::new(p);
        let mut names = Vec::new();
        for (at, normal) in places {
            let limits = format!("--upper {}mm --lower -{}mm", self.limit, self.limit);
            let line = format!(
                "{} {limits} --search-radius {}mm --max-angle {} {RULE}",
                place(at.map(|x| x * MM), *normal),
                self.radius,
                self.max_angle
            );
            names.push(w.create(&line).remove(0));
            w.declare(&names[names.len() - 1], 1e-6);
        }
        let report = w.run(&format!("{EVALUATE} {} --actual {}", names.join(" "), id(2))).unwrap();
        let mut out = Vec::new();
        for (row, (at, _)) in list(field(&report, "points")).iter().zip(places) {
            let said = string(field(row, "decision"));
            let why = if let fid_canon::CValue::Str(s) = field(row, "reason") { s } else { "" };
            println!("{at:?}, {:.3} mm off: {said} {why} {:?}", self.solid.distance(*at), field(row, "points_outside"));
            out.push(if why.is_empty() { said.to_owned() } else { why.to_owned() });
        }
        out
    }
}
const UP: V3 = [0., 0., 1.];

/// Finding 1: the table was measured through a crack 0.44 mm wide and 4 mm long; the places are in its middle.
#[test]
#[ignore = "fails: finding 1 of the search"]
fn a_crack_through_which_the_table_was_measured_is_not_good() {
    let mut s = Plain::new(rect(4.5, 2.), rect(4.5, 2.));
    s.table = Some(-12.);
    s.solid.cut.push(Body::Brick([0.07, 0., 0.], [0.22, 2., 9.], 0., 0.));
    let said = s.says(&[([0.07, 0.03, 0.], UP), ([0.07, 0.9, 0.], UP), ([0.07, -0.9, 0.], UP)]);
    assert!(said.iter().all(|s| s != "CONFORMS"), "{said:?}");
}

/// Finding 2: one hole of 0.44 mm in the lid of a housing, through which its floor was measured.
#[test]
#[ignore = "fails: finding 2 of the search"]
fn a_hole_through_which_the_floor_was_measured_is_not_good() {
    let mut nominal = rect(5., 6.);
    nominal.push(vec![[-4., -1.], [4., -1.], [4., -5.], [-4., -5.]]);
    let mut s = Plain::new(nominal.clone(), nominal);
    s.solid.cut.push(Body::Rod([0.07, 0.05, 0.], UP, 0.22, 1.1));
    // It stands on its bottom.
    s.views = vec![UP];
    let said = s.says(&[([0.07, 0.05, 0.], UP), ([0.08, 0.06, 0.], UP)]);
    assert!(said.iter().all(|s| s != "CONFORMS"), "{said:?}");
}

/// Finding 3: a machined face of a rough casting ends about 0.12 mm short, with limits of 0.05 mm, and 80 points
/// show the side there. The noise of the rough faces allows a point to be so far off its face, whatever the
/// tolerance is. This is a part of the long search, by its seed.
#[test]
#[ignore = "fails: finding 3 of the search"]
fn a_short_edge_of_a_casting_is_not_good() {
    let seed = 13_532_697_578_801_402_385;
    let t = trial(&Setting { kind: 8, good: false, form: 0, lay: lay_of(seed) }, seed, true, &mut BTreeMap::new());
    assert!(t.bad > 0 && t.aside == 0, "{t:?}");
}

/// Finding 4: with an angle of 180 degrees, which the program accepts, the bottom of a dent that ends at the
/// other face counts as a good point of this one.
#[test]
#[ignore = "fails: finding 4 of the search"]
fn a_dent_is_not_good_at_a_wide_angle() {
    let mut s = Plain::new(rect(4.5, 1.), rect(4.5, 1.));
    s.solid.cut.push(Body::Rod([0.07, 0.05, 0.], UP, 0.25, 0.95));
    s.max_angle = std::f64::consts::PI;
    let said = s.says(&[([0.07, 0.05, 0.], UP), ([0.1, 0.1, 0.], UP)]);
    assert!(said.iter().all(|s| s != "CONFORMS"), "{said:?}");
}

/// Finding 5: a nick in a thin edge, whose wall was measured. Its points are of no face, and they are judged by
/// their height above the place alone, which in a thin edge is always small. A part of
/// the long search, by its seed.
#[test]
#[ignore = "fails: finding 5 of the search"]
fn a_nick_whose_wall_was_measured_is_not_good() {
    let seed = 8_923_899_836_859_546_641;
    let t = trial(&Setting { kind: 14, good: false, form: 0, lay: lay_of(seed) }, seed, true, &mut BTreeMap::new());
    assert!(t.bad > 0 && t.aside == 0, "{t:?}");
}
