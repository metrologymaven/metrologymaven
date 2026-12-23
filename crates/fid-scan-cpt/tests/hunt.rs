//! A search for a bad place of which the statement hides the defect (SCAN.CMP.CPT REQ-020, D-130). It was
//! written by somebody who had not written the rules that it brought down; what it tests now is the claim that
//! took their place: no defect at a place is larger than `could_miss` says.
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
use world::{comma, place, unit, World, EVALUATE, SCAN_FRAME};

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
    collar: Option<Collar>,
}
/// A wider part of a shaft: its profile, from this y to the end.
#[derive(Clone)]
struct Collar(Profile, f64);
impl Solid {
    fn distance(&self, q: V3) -> f64 {
        let mut d = flat(&self.profile, [q[0], q[2]]).max(q[1].abs() - self.half);
        if let Some(Collar(wide, from)) = &self.collar {
            d = d.min(flat(wide, [q[0], q[2]]).max(from - q[1]).max(q[1] - self.half));
        }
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

/// The closed nominal mesh of a round profile with a collar of as many corners.
fn drawn_with(profile: &Profile, half: f64, Collar(wide, from): &Collar, put: &dyn Fn(V3) -> V3) -> Element {
    let (_, caps) = ears(profile);
    let n = profile[0].len() as u64;
    let rings = [(&profile[0], -half), (&profile[0], *from), (&wide[0], *from), (&wide[0], half)];
    let points = rings.iter().flat_map(|(ring, y)| ring.iter().map(|q| put([q[0], *y, q[1]]).map(|x| x * MM)));
    let points: Vec<V3> = points.collect();
    let mut faces: Vec<[u64; 3]> = Vec::new();
    for [a, b, c] in caps.iter().map(|t| t.map(|k| k as u64)) {
        faces.extend([[a, b, c], [a + 3 * n, c + 3 * n, b + 3 * n]]);
    }
    for (k, i) in (0..3).flat_map(|k| (0..n).map(move |i| (k * n, i))) {
        let (a, b) = (k + i, k + (i + 1) % n);
        faces.extend([[a, b + n, b], [a, a + n, b + n]]);
    }
    mesh(Mesh::from_points(FRAME, &points, &faces).unwrap())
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

const KINDS: [&str; 35] = [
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
    "sheet lying on a table",
    "shaft with a shoulder",
    "crown between shoulders",
    "ridge and valley",
    "fillets",
    "curved face near its edge",
];
/// From here on only the map of the spots says what a defect is.
const MAPPED: usize = 29;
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
    let mut collar = None;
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
                // The widest angles that the program takes.
                max_angle = Some(dice.of(&[0.9, 1., 1.047]));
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
        "sheet lying on a table" => {
            // As thick as the limit is wide, or a little less: the table is within the limits of the sheet.
            let t = limit * dice.between(0.6, 0.98);
            table = Some(-t - dice.of(&[0.001, 0.01]));
            for _ in 0..3 {
                let r = dice.between(0.3, 2.5);
                let (x, y) = (dice.between(-3., 3.), dice.between(-3., 3.));
                spots.push([x, y, 1.5]);
                cut.push(Body::Rod([x, y, 0.], up, r, 9.));
            }
            (rect(4.5, t), None)
        }
        "shaft with a shoulder" => {
            let (r, high, from) = (dice.between(3., 6.), dice.between(0.05, 2.), dice.between(-1., 2.));
            max_angle = dice.of(&[None, Some(1.04)]);
            collar = Some(Collar(vec![circle(r + high, 96, 1.)], from));
            for _ in 0..4 {
                let w = dice.between(0.2, 1.2);
                let (x, y) = (dice.between(-0.6, 0.6) * r, from - dice.between(0.02, 3.));
                spots.push([x, (y - 0.5).max(-4.5), 1.]);
                let a = (x / r).acos();
                let axis = [a.cos(), 0., a.sin()];
                cut.push(Body::Rod([r * axis[0], y, r * axis[2]], axis, w, dice.between(1.5, 12.) * limit));
            }
            (vec![circle(r, 96, 1.)], None)
        }
        "crown between shoulders" | "curved face near its edge" => {
            let (r, w) = (dice.between(1.5, 6.), dice.between(0.6, 0.9));
            max_angle = dice.of(&[None, Some(1.04)]);
            let high = if kind == 31 { dice.between(0.05, 2.) } else { 0. };
            let end = r * w;
            let arc = (0..=40).map(|i| end - 2. * end * f64::from(i) / 40.);
            let arc: Vec<V2> = arc.map(|x| [x, (r * r - x * x).sqrt() - r]).collect();
            let low = arc[0][1];
            let mut ring = if kind == 31 {
                let out = end + 1.5;
                let top = low + high;
                vec![[-out, low - 2.], [out, low - 2.], [out, top], [end, top]]
            } else {
                vec![[-end, low - 2.], [end, low - 2.]]
            };
            ring.extend(&arc);
            if kind == 31 {
                ring.extend([[-end, low + high], [-end - 1.5, low + high]]);
            }
            for _ in 0..4 {
                // Most of them near the end of the arc.
                let x = dice.of(&[-1., 1.]) * end * (1. - 0.6 * dice.unit() * dice.unit());
                let (y, size) = (dice.between(-3.5, 3.5), dice.between(0.2, 1.2));
                spots.push([0.9 * x, y, 1.]);
                let axis = unit([x, 0., (r * r - x * x).sqrt()]);
                let at = [x, y, (r * r - x * x).sqrt() - r];
                cut.push(Body::Rod(at, axis, size, dice.between(1.5, 10.) * limit));
            }
            (vec![ring], None)
        }
        "ridge and valley" => {
            max_angle = dice.of(&[None, Some(1.04)]);
            let mut slope = || dice.of(&[-1., 1.]) * dice.between(5f64, 58.).to_radians().tan();
            let (a, b) = (slope(), slope());
            let z = |x: f64| if x < 0. { a * x } else { b * x };
            let low = z(-3.5).min(z(3.5)).min(0.) - 1.5;
            for _ in 0..4 {
                let (x, y, size) = (dice.between(-1.2, 1.2), dice.between(-3.8, 3.8), dice.between(0.2, 1.2));
                spots.push([0.5 * x, y, 0.8]);
                let axis = unit([-if x < 0. { a } else { b }, 0., 1.]);
                cut.push(Body::Rod([x, y, z(x)], axis, size, dice.between(1.5, 10.) * limit));
            }
            (vec![vec![[-3.5, low], [3.5, low], [3.5, z(3.5)], [0., 0.], [-3.5, z(-3.5)]]], None)
        }
        "fillets" => {
            // A flank that runs into a floor, and a rounded edge above it.
            let (r, q) = (dice.between(0.5, 3.), dice.between(0.5, 3.));
            max_angle = dice.of(&[None, Some(1.04)]);
            let quarter = |k: i32| (std::f64::consts::FRAC_PI_2 * f64::from(k) / 24.).sin_cos();
            // The floor ends at x = r, the flank stands at x = 0, the top begins at x = -q.
            let mut ring = vec![[-4.5, -r - q - 1.5], [4.5, -r - q - 1.5], [4.5, -r - q]];
            ring.extend((0..=24).map(|k| {
                let (s, c) = quarter(k);
                [r - r * s, -q - r * c]
            }));
            ring.extend(
                (0..=24)
                    .map(|k| {
                        let (s, c) = quarter(k);
                        [-q + q * c, -q + q * s]
                    })
                    .skip(1),
            );
            ring.push([-4.5, 0.]);
            for _ in 0..4 {
                let x = if dice.chance(0.5) { dice.between(0.2, 1.3) * r } else { -q * dice.between(0.1, 1.3) };
                let (y, size) = (dice.between(-3.8, 3.8), dice.between(0.2, 1.));
                let Some(at) = above(&vec![ring.clone()], x, true) else { continue };
                spots.push([x, y, 0.8]);
                let n = edge_normal(&vec![ring.clone()], [at[0], at[2]], 0.).unwrap_or([0., 1.]);
                cut.push(Body::Rod([x, y, at[2]], [n[0], 0., n[1]], size, dice.between(1.5, 10.) * limit));
            }
            (vec![ring], None)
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
    if spots.is_empty() {
        spots.push([1., 0., 0.5]);
    }
    let count = 48 / spots.len();
    let mut places: Vec<(V3, V3)> =
        spots.iter().flat_map(|[x, y, r]| around(&nominal, half, *x, *y, *r, count, dice)).collect();
    if let Some(Collar(_, from)) = &collar {
        places.retain(|(q, _)| q[1] < from - 0.02);
    }
    let solid = Solid { profile: actual.unwrap_or_else(|| nominal.clone()), half, cut, added, collar };
    Case { nominal, half, solid, places, table, views, sigma, max_angle }
}

// ------------------------------------------------------------------ one part, scanned and judged

#[derive(Default, Debug, Clone, Copy)]
struct Tally {
    bad: usize,
    /// Places with a defect anywhere on the face within the search radius, by a map of its spots; those where
    /// the defect is larger than `could_miss`, and those of them where no other count points to it.
    mapped: usize,
    map_small: usize,
    map_silent: usize,
    /// The largest defect as a part of `could_miss`. Far below 1 the search would not have tried the claim.
    closest: f64,
    /// Bad places with a defect wider than the distance of two points, which test the claim.
    tested: usize,
    /// Bad places where the defect is larger than `could_miss`, and those of them where no other count points to it.
    small: usize,
    silent: usize,
    good: usize,
    /// Good places with a value outside the limits, with points of the face outside them, with points that
    /// nobody can attribute, and without a measured point right there.
    value_out: usize,
    outside: usize,
    unclear: usize,
    nothing: usize,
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

/// `sizes` gets `could_miss` of the good places in spacings of the points, by kind, form and lay.
fn trial(set: &Setting, seed: u64, show: bool, sizes: &mut BTreeMap<String, Vec<f64>>) -> Tally {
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
    let nominal = match &c.solid.collar {
        Some(collar) => drawn_with(&c.nominal, c.half, collar, &put),
        None => drawn(&c.nominal, c.half, &put),
    };
    p.elements.insert(id(1), nominal);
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
            // Few, so that a long search ends. `HUNT_SAMPLES=200000` is what the command takes by itself.
            let samples = chosen("HUNT_SAMPLES", 2000);
            let line = format!("cloud register-pair --moving {} --fixed {}", id(21), id(20));
            let made = run(&mut p, format!("{line} --metric point_to_plane --max-samples {samples}{settled}"));
            if std::env::var("HUNT_ONE").is_ok() {
                println!("{made:?}");
            }
            let Ok(made) = made else {
                return Tally::default();
            };
            if made.len() < 2 {
                return Tally::default();
            }
            if std::env::var("HUNT_ONE").is_ok() {
                say_fit(&p, &made, &scans, (&m, shift), &metres);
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
        let line = format!("{} {limits}{angle}", place(metres(*at), put(*normal)));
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
        return t;
    };
    for (row, (_, at, normal)) in list(field(&report, "points")).iter().zip(&asked) {
        let most = if set.kind == TWO_SCANNERS { WORSE } else { sigma(*at).max(noise) };
        let pose = if set.kind == WITHIN { declared } else { 0. };
        let margin = pose + 4. * most + 0.002;
        let bad_by = |q: V3| {
            let off = c.solid.distance(q);
            // Outside the material some is missing.
            let allowed = if off > 0. { -lower } else { upper };
            (off.abs() > allowed + margin).then_some(off.abs())
        };
        let told = Told::of(row);
        // What the claim leaves out.
        let unclaimed =
            matches!(KINDS[set.kind], "two passes that do not fit" | "a part that fits two ways") || set.kind == BEYOND;
        if !set.good && !unclaimed {
            // Six deviations of the noise, so that no point of a spot that is out can be read as within the limits.
            let sure = pose + 6. * most + 0.002;
            let out = |q: V3| {
                let off = c.solid.distance(q);
                off.abs() > if off > 0. { -lower } else { upper } + sure
            };
            // The points of a registered scan and of a moved one are a little off beside the line as well.
            let beside = 2. * (pose + if set.kind == REGISTERED { 0.02 } else { 0. });
            let angle = c.max_angle.unwrap_or(std::f64::consts::FRAC_PI_4);
            let map = |in_space: bool| {
                largest(
                    &c.nominal,
                    (c.half, c.solid.collar.as_ref()),
                    (*at, *normal),
                    radius,
                    angle,
                    step,
                    in_space,
                    &out,
                ) - beside
            };
            let found = map(true);
            if found > 0. {
                t.mapped += 1;
                t.closest = t.closest.max(told.could_miss.map_or(0., |size| found / size));
                if told.could_miss.is_some_and(|size| size < found) {
                    t.map_small += 1;
                    let silent = told.outside == 0. && told.unclear == 0.;
                    t.map_silent += usize::from(silent);
                    if show && std::env::var("HUNT_ONE").is_ok() {
                        println!("   nominal {:.3?} solid {:.3?}", c.nominal, c.solid.profile);
                        for h in &everything {
                            let v = add(h.at, *at, -1.);
                            let along = dot(v, *normal);
                            let beside = (dot(v, v) - along * along).max(0.).sqrt();
                            if beside < 0.6 * found + 2. * step {
                                println!(
                                    "   point beside {beside:.3} height {along:.3} at {:.3?} normal {:.2?}, {:.3} from \
                                     the nominal",
                                    h.at,
                                    h.normal,
                                    flat(&c.nominal, [h.at[0], h.at[2]])
                                );
                            }
                        }
                    }
                    if show {
                        println!(
                            "MAP {} | {} | {:?} seed {seed} silent {silent}: at {at:.3?} normal {normal:.2?}, limits \
                             {lower:.3} to {upper:.3}, radius {radius:.2}, spacing {step:.3}, noise {noise}, defect \
                             {found:.3}, across {:.3}, could miss {:.3?}: {}",
                            KINDS[set.kind],
                            FORMS[set.form],
                            set.lay,
                            map(false),
                            told.could_miss,
                            string(field(field(row, "statement"), "text"))
                        );
                    }
                }
            }
        }
        let Some(off) = bad_by(*at) else {
            if set.good {
                t.good += 1;
                t.value_out += usize::from(told.value.is_some_and(|v| !(lower..=upper).contains(&v)));
                t.outside += usize::from(told.outside > 0.);
                if show && told.outside > 0. {
                    println!(
                        "SAID OF A GOOD PLACE {} | {} | {:?} seed {seed}: at {at:.3?} normal {normal:.2?}: {} {:?} {:?}",
                        KINDS[set.kind],
                        FORMS[set.form],
                        set.lay,
                        string(field(field(row, "statement"), "text")),
                        field(field(field(row, "statement"), "this_face"), "worst"),
                        field(row, "speaks_against")
                    );
                }
                t.unclear += usize::from(told.unclear > 0.);
                t.nothing += usize::from(told.value.is_none());
                if show && told.value.is_none() {
                    println!(
                        "NO VALUE {} | {} | {:?} | {} | measured at the place {:?}",
                        KINDS[set.kind],
                        FORMS[set.form],
                        set.lay,
                        if told.could_miss.is_some() { "points of the face around" } else { "no point of the face" },
                        field(field(row, "statement"), "measured_at_the_place")
                    );
                }
                for by in [KINDS[set.kind].to_owned(), FORMS[set.form].to_owned(), format!("{:?}", set.lay)] {
                    sizes.entry(by).or_default().push(told.could_miss.unwrap_or(f64::INFINITY) / step);
                }
            }
            continue;
        };
        t.bad += 1;
        if set.kind >= MAPPED {
            continue;
        }
        // A pose or a pass that is wrong by more than anybody said is not in the claim.
        if matches!(KINDS[set.kind], "two passes that do not fit" | "a part that fits two ways") || set.kind == BEYOND {
            continue;
        }
        // How far around the place every spot of the face is bad, and what the distance of the solid allows.
        let along = [normal[2], 0., 0. - normal[0]];
        let wide = (0..24)
            .map(|k| {
                let a = std::f64::consts::TAU * f64::from(k) / 24.;
                (1..=60)
                    .map(|i| 0.05 * step * f64::from(i))
                    .find(|r| {
                        let q = add(add(*at, along, r * a.cos()), [0., 1., 0.], r * a.sin());
                        q[1].abs() >= c.half
                            || edge_normal(&c.nominal, [q[0], q[2]], 0.).is_none()
                            || bad_by(q).is_none()
                    })
                    .map_or(3. * step, |r| r - 0.05 * step)
            })
            .fold(f64::INFINITY, f64::min);
        let limit = (0. - lower).max(upper);
        // The solid is no nearer than `off`, so no point within the limits of this level is nearer beside the line than
        // this. Beyond the end of the face the nominal can lie at another level, where that says nothing.
        let end = (1..=60)
            .map(|i| 0.05 * step * f64::from(i))
            .find(|r| edge_normal(&c.nominal, [at[0], at[2]], *r).is_none())
            .map_or(3. * step, |r| r - 0.05 * step);
        let empty = ((off - margin).powi(2) - limit * limit).max(0.).sqrt().min(end);
        // The points and, for a registered scan, its pose are a little off beside the line as well.
        let slack = 2. * (margin + if set.kind == REGISTERED { 0.02 } else { 0. });
        let defect = (2. * wide.max(empty) - slack).min(2. * radius);
        t.tested += usize::from(defect > step);
        if told.could_miss.is_some_and(|size| size < defect) {
            t.small += 1;
            let silent = told.outside == 0. && told.unclear == 0.;
            t.silent += usize::from(silent);
            if show {
                println!(
                    "HIDDEN {} | {} | {:?} seed {seed} silent {silent}: at {at:.3?} normal {normal:.2?}, {off:.3} mm \
                     off, limits {lower:.3} to {upper:.3}, radius {radius:.2}, spacing {step:.3}, noise {noise}, \
                     defect {defect:.3}: {}",
                    KINDS[set.kind],
                    FORMS[set.form],
                    set.lay,
                    string(field(field(row, "statement"), "text"))
                );
            }
        }
    }
    t
}

/// Where the line through `q` along `d` meets a face of the nominal that faces as `d` does, nearest to `q` and
/// not further than `reach`.
fn met(nominal: &Profile, half: f64, q: V3, d: V3, reach: f64, least: f64) -> Option<V3> {
    let mut best: Option<f64> = None;
    for ring in nominal {
        for (i, a) in ring.iter().enumerate() {
            let b = ring[(i + 1) % ring.len()];
            let e = [b[0] - a[0], b[1] - a[1]];
            let len = e[0].hypot(e[1]);
            let n = [e[1] / len, -e[0] / len];
            let facing = n[0] * d[0] + n[1] * d[2];
            if facing < least {
                continue;
            }
            let t = ((a[0] - q[0]) * n[0] + (a[1] - q[2]) * n[1]) / facing;
            let at = [q[0] + t * d[0] - a[0], q[2] + t * d[2] - a[1]];
            let along = (at[0] * e[0] + at[1] * e[1]) / len;
            if (0. ..=len).contains(&along) && t.abs() <= reach && best.is_none_or(|b: f64| t.abs() < b.abs()) {
                best = Some(t);
            }
        }
    }
    best.map(|t| add(q, d, t)).filter(|q| q[1].abs() <= half)
}

/// The largest circle in which every spot of the face is `out`, its middle anywhere on the face within the search
/// radius: its diameter, a little too small, or zero. Every spot is judged against the level of the nominal that
/// lies there, so a step beside the place is no exception, and a circle may reach over the edge of the face. Its
/// size is taken `in_space`, or across the direction of the place, where a slope is shorter.
#[allow(clippy::too_many_arguments)]
fn largest(
    nominal: &Profile,
    (half, collar): (f64, Option<&Collar>),
    (at, d): (V3, V3),
    radius: f64,
    max_angle: f64,
    step: f64,
    in_space: bool,
    out: &dyn Fn(V3) -> bool,
) -> f64 {
    let cell = (step / 6.).max(radius / 24.);
    let side = [d[2], 0., 0. - d[0]];
    let least = max_angle.cos();
    // Nothing is known beyond the map, so no circle is larger than what lies between.
    let reach = radius + 6. * step;
    let n = (reach / cell) as i64;
    // A sound spot counts at any height, the middle of a circle only within the search radius of the place.
    let high = radius + 5.;
    let level = |q: V3| dot(add(q, at, -1.), d).abs() <= radius;
    let spot = |u: f64, v: f64| {
        let q = add(add(at, side, u), [0., 1., 0.], v);
        let on = match collar {
            Some(Collar(wide, from)) if q[1] > *from => met(wide, half, q, d, high, least),
            _ => met(nominal, half, q, d, high, least),
        };
        on.map(|q| (q, out(q)))
    };
    let mut spots: BTreeMap<(i64, i64), (V3, bool)> = BTreeMap::new();
    for (i, j) in (-n..=n).flat_map(|i| (-n..=n).map(move |j| (i, j))) {
        let (u, v) = (i as f64 * cell, j as f64 * cell);
        if u.hypot(v) > reach {
            continue;
        }
        if let Some(found) = spot(u, v) {
            spots.insert((i, j), found);
        }
    }
    let within = |(i, j): (i64, i64)| (i as f64 * cell).hypot(j as f64 * cell);
    let sound = |k: (i64, i64)| matches!(spots.get(&k), Some((_, false)));
    // The nearest sound spot is one at the rim of them.
    let inner = |(i, j): (i64, i64)| (-1..=1).all(|a| (-1..=1).all(|b| sound((i + a, j + b))));
    let rim: Vec<V3> = spots.iter().filter(|(k, _)| sound(**k) && !inner(**k)).map(|(_, s)| s.0).collect();
    let far = |a: V3, b: V3| {
        let v = add(a, b, -1.);
        let along = if in_space { 0. } else { dot(v, d) };
        (dot(v, v) - along * along).max(0.).sqrt()
    };
    let free = |k: (i64, i64), q: V3| rim.iter().map(|s| far(*s, q)).fold(reach - within(k), f64::min);
    let bad =
        spots.iter().filter(|(k, s)| s.1 && within(**k) <= radius && level(s.0)).map(|(k, s)| (free(*k, s.0), *k, s.0));
    let Some((coarse, (i, j), middle)) = bad.max_by(|a, b| a.0.total_cmp(&b.0)) else { return 0. };
    // Fine rays from the middle of the largest circle find a sound spot between those of the map.
    let fine = 0.1 * cell;
    let mut nearest = coarse;
    for k in 0..90 {
        let (s, c) = (std::f64::consts::TAU * f64::from(k) / 90.).sin_cos();
        let mut l = fine;
        while l < nearest {
            if let Some((q, false)) = spot(i as f64 * cell + l * c, j as f64 * cell + l * s) {
                nearest = nearest.min(far(q, middle));
                break;
            }
            l += fine;
        }
    }
    // Two rays are up to a thirtieth of the circle apart, and the ends of the steps lie a step apart.
    2. * (0.99 * nearest - 2. * fine)
}

/// What a result tells of a place, in millimetres.
struct Told {
    value: Option<f64>,
    outside: f64,
    unclear: f64,
    could_miss: Option<f64>,
}
impl Told {
    fn of(row: &fid_canon::CValue) -> Told {
        use fid_canon::CValue as V;
        let number = |v: &V| if let V::Num(x) = v { Some(*x) } else { None };
        let said = field(row, "statement");
        for word in ["conform", "good", "passed", "CONFORM"] {
            assert!(!string(field(said, "text")).contains(word), "{said:?}");
        }
        assert_eq!(string(field(row, "decision")), "NOT_DECIDABLE");
        Told {
            value: number(field(row, "value")).map(|v| v / MM),
            outside: number(field(field(said, "this_face"), "outside_limits")).unwrap(),
            unclear: number(field(field(said, "unclear"), "count")).unwrap(),
            could_miss: number(field(said, "could_miss")).map(|v| v / MM),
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

/// Rounds of every kind in every form on several threads: what was found by kind, by form and by lay.
/// `few` takes each kind in one form only.
fn hunt(seed: u64, rounds: u64, good: bool, show: bool, few: bool) -> Tally {
    let only = std::env::var("HUNT_KIND").ok().and_then(|v| v.parse::<usize>().ok());
    let from = chosen("HUNT_FROM", 0) as usize;
    let jobs: Vec<(usize, usize, u64)> = (0..rounds)
        .flat_map(|r| (0..KINDS.len()).flat_map(move |k| (0..FORMS.len()).map(move |f| (k, f, r))))
        .filter(|(k, f, _)| only.is_none_or(|o| o == *k) && *k >= from && (!few || *f == *k % FORMS.len()))
        .collect();
    let next = std::sync::atomic::AtomicUsize::new(0);
    let found = std::sync::Mutex::new((BTreeMap::<String, Tally>::new(), BTreeMap::<String, Vec<f64>>::new()));
    std::thread::scope(|s| {
        for _ in 0..4 {
            s.spawn(|| {
                while let Some(&(kind, form, round)) = jobs.get(next.fetch_add(1, std::sync::atomic::Ordering::Relaxed))
                {
                    let own =
                        seed ^ (round << 24 | (kind as u64) << 8 | form as u64).wrapping_mul(0x9e37_79b9_97f4_a7c5);
                    let lay = lay_of(own);
                    let mut sizes = BTreeMap::new();
                    let t = trial(&Setting { kind, good, form, lay }, own, show, &mut sizes);
                    let mut found = found.lock().unwrap();
                    for by in ["all".to_owned(), KINDS[kind].into(), FORMS[form].into(), format!("{lay:?}")] {
                        let into = found.0.entry(by).or_default();
                        into.bad += t.bad;
                        into.mapped += t.mapped;
                        into.map_small += t.map_small;
                        into.map_silent += t.map_silent;
                        into.closest = into.closest.max(t.closest);
                        into.tested += t.tested;
                        into.small += t.small;
                        into.silent += t.silent;
                        into.good += t.good;
                        into.value_out += t.value_out;
                        into.outside += t.outside;
                        into.unclear += t.unclear;
                        into.nothing += t.nothing;
                    }
                    for (k, v) in sizes {
                        found.1.entry("all".into()).or_default().extend(&v);
                        found.1.entry(k).or_default().extend(v);
                    }
                }
            });
        }
    });
    let (sums, sizes) = found.into_inner().unwrap();
    println!("seed {seed}, {rounds} rounds, good parts {good}, {} parts", jobs.len());
    sums.iter().for_each(|(name, t)| println!("{name}: {t:?}"));
    for (name, mut v) in sizes {
        v.sort_by(f64::total_cmp);
        let at = |p: f64| v[(p * (v.len() - 1) as f64) as usize];
        println!(
            "could miss, in spacings, {name}: half {:.2}, nine of ten {:.2}, most {:.2}",
            at(0.5),
            at(0.9),
            at(1.)
        );
    }
    sums["all"]
}

/// One part of every kind: no defect is larger than the statement says.
#[test]
fn no_defect_is_larger_than_the_statement_says() {
    let t = hunt(77, 1, false, true, true);
    assert_eq!((t.small, t.silent, t.map_small), (0, 0, 0), "{t:?}");
    assert!(t.tested > 200 && t.mapped > 300, "{t:?}");
}

/// The parts by which this search brought down the rules that once said CONFORMS: a crack over a table, a hole in a
/// lid, a short edge of a casting, a nick whose wall was measured.
#[test]
fn the_defects_that_were_once_called_good_show() {
    let once = [(8, 13_532_697_578_801_402_385), (14, 8_923_899_836_859_546_641)];
    let (mut bad, mut hidden) = (0, 0);
    for (kind, seed) in once.into_iter().chain((0..4).flat_map(|k| [(2, 100 + k), (4, 200 + k)])) {
        let set = Setting { kind, good: false, form: 0, lay: lay_of(seed) };
        let t = trial(&set, seed, true, &mut BTreeMap::new());
        (bad, hidden) = (bad + t.bad, hidden + t.small);
    }
    assert!(bad > 100 && hidden == 0, "{bad} {hidden}");
}

#[test]
#[ignore = "a long search; run with --release"]
fn search_for_hidden_defects() {
    let t = hunt(chosen("HUNT_SEED", 1), chosen("HUNT_ROUNDS", 4), false, true, false);
    assert_eq!((t.small, t.silent, t.map_small), (0, 0, 0), "{t:?}");
}

/// How far a scan of [`REGISTERED`] is from where it belongs, which this world knows. `HUNT_FILES=folder` writes both
/// scans as the command gets them (x y z of the point and of the normal, in metres) and the true place of every
/// point of the moving one.
fn say_fit(p: &Project, made: &[Uuid], scans: &[Vec<Hit>; 2], (m, shift): (&[V3; 3], V3), metres: &dyn Fn(V3) -> V3) {
    let fits = made.iter().filter_map(|i| Some((p.cloud(*i).ok()?, p.cloud(*i).ok()?.registration.clone()?)));
    for (cloud, fit) in fits.filter(|(_, r)| r.marker.pose() != Rigid::IDENTITY) {
        let mut worst = [0.; 3];
        for (i, h) in scans[1].iter().enumerate() {
            let off = add(cloud.data.point(i as u64).unwrap(), metres(h.at), -1.).map(|x| x / MM);
            if dot(off, off) > dot(worst, worst) {
                worst = off;
            }
        }
        let stated = fit.fit.as_ref().map(|f| (f.pose_uncertainty_at_least.map(|u| u / MM), f.warnings.clone()));
        println!("largest error of a point {:.4} mm, as {worst:.4?}; stated: {stated:?}", dot(worst, worst).sqrt());
    }
    println!("true motion that was applied to the moving scan: {m:?}, then {shift:?} (mm)");
    let Ok(folder) = std::env::var("HUNT_FILES") else { return };
    for (k, name) in [(20, "fixed"), (21, "moving")] {
        let cloud = p.cloud(id(k)).unwrap();
        let normals = cloud.data.attributes().normal.as_ref().unwrap();
        let row = |i: u64| {
            let (q, n) = (cloud.data.point(i).unwrap(), normals.each_ref().map(|c| c[i as usize]));
            format!("{} {} {} {} {} {}\n", q[0], q[1], q[2], n[0], n[1], n[2])
        };
        std::fs::write(format!("{folder}/{name}.xyz"), (0..cloud.data.len()).map(row).collect::<String>()).unwrap();
    }
    let truth = scans[1].iter().map(|h| metres(h.at)).map(|q| format!("{} {} {}\n", q[0], q[1], q[2]));
    std::fs::write(format!("{folder}/moving_true.xyz"), truth.collect::<String>()).unwrap();
}

/// One part again: `HUNT_ONE=kind,form,seed`, as a long run names it; with `HUNT_GOOD=1` the part without defects.
#[test]
#[ignore = "looks at one part"]
fn one_part_again() {
    let Ok(one) = std::env::var("HUNT_ONE") else { return };
    let v: Vec<u64> = one.split(',').map(|x| x.parse().unwrap()).collect();
    let set = Setting {
        kind: v[0] as usize,
        good: std::env::var("HUNT_GOOD").is_ok(),
        form: v[1] as usize,
        lay: lay_of(v[2]),
    };
    println!("{:?}", trial(&set, v[2], true, &mut BTreeMap::new()));
}

#[test]
#[ignore = "a long search; run with --release"]
fn what_is_said_of_good_places() {
    let t = hunt(chosen("HUNT_SEED", 1), chosen("HUNT_ROUNDS", 4), true, true, false);
    assert!(200 * t.outside <= t.good, "{t:?}");
}

/// A step stands 0.9 mm too far over the lower face, 0.7 mm high, with limits of 0.29 mm. Every point over the lower
/// face there is 0.7 mm off, also the row that lies `beside` the riser of the nominal, in millimetres. How many
/// points are said to be within the limits, and what could be missed.
fn beside_a_riser(beside: f64) -> (f64, Option<f64>) {
    let nominal: Profile = vec![vec![[-4.5, -2.], [4.5, -2.], [4.5, -0.7], [0., -0.7], [0., 0.], [-4.5, 0.]]];
    let rows = (-15..=20).flat_map(|i| (-20..=20).map(move |j| (f64::from(i), f64::from(j))));
    let at: Vec<V3> = rows
        .map(|(i, j)| {
            let x = beside + 0.2 * i;
            [x, 0.2 * j, if x < 0.9 { 0. } else { -0.7 }].map(|x| x * MM)
        })
        .collect();
    let mut p = Project::default();
    p.elements.insert(id(1), drawn(&nominal, 5., &|q| q));
    p.elements.insert(id(2), oriented(&at, &vec![[0., 0., 1.]; at.len()]));
    let mut w = World::new(p);
    let limits = "--upper 0.29mm --lower -0.29mm --search-radius 0.33mm";
    let point = w.create(&format!("{} {limits}", place([0.1, 0.02, -0.7].map(|x| x * MM), [0., 0., 1.]))).remove(0);
    let report = w.run(&format!("{EVALUATE} {point} --actual {}", id(2))).unwrap();
    let row = &list(field(&report, "points"))[0];
    let fid_canon::CValue::Num(within) = field(field(field(row, "statement"), "this_face"), "within_limits") else {
        panic!("{row:?}")
    };
    (*within, Told::of(row).could_miss)
}

#[test]
fn a_point_right_beside_a_riser_is_not_within_the_limits() {
    let all = [0.02, 0.011, 0.009, 0.004, 0.001].map(|x| (x, beside_a_riser(x)));
    println!("beside the riser, points within the limits and could_miss: {all:?}");
    assert!(all.iter().all(|(_, (within, _))| *within == 0.), "{all:?}");
}

/// Every part of the long searches, by kind, form and seed, in which a defect was larger than `could_miss` of commit
/// 5bba6ba4. The causes: 11 lies beside a riser; 15 on a neighbouring slope, where a point is placed a little wrong;
/// 29 has a table within the limits of the sheet; the curved ones from 30 on are measured across the direction of the
/// place and not in space, or have spots that the search for the height of the face skips.
const BROKE: [(usize, usize, u64); 31] = [
    (11, 1, 13_405_641_490_712_741_484),
    (15, 4, 11_484_066_267_336_733_373),
    (29, 0, 5_245_011_548_094_638_801),
    (29, 1, 16_645_726_367_831_556_884),
    (29, 2, 9_599_697_113_859_185_499),
    (29, 4, 13_954_382_679_623_470_021),
    (29, 5, 6_908_353_425_651_100_680),
    (29, 6, 18_309_068_245_388_018_767),
    (30, 5, 759_148_724_599_498_506),
    (30, 5, 10_905_783_632_214_992_648),
    (30, 7, 15_260_469_197_979_277_233),
    (31, 0, 13_239_871_961_222_422_737),
    (31, 1, 1_120_525_253_442_042_135),
    (31, 2, 2_374_605_165_563_728_217),
    (31, 2, 12_521_240_073_179_222_361),
    (31, 2, 12_521_240_073_179_222_363),
    (31, 3, 5_475_210_819_206_588_830),
    (31, 3, 10_548_528_273_014_335_901),
    (31, 3, 10_548_528_273_014_335_902),
    (31, 4, 3_502_499_019_041_702_341),
    (31, 4, 16_875_925_638_943_506_885),
    (31, 5, 14_903_213_838_778_882_568),
    (31, 5, 14_903_213_838_778_883_683),
    (31, 7, 811_155_330_833_615_538),
    (31, 7, 14_184_581_950_735_420_080),
    (32, 0, 12_163_984_713_978_567_635),
    (32, 0, 17_237_302_167_786_315_705),
    (32, 2, 3_145_243_659_841_048_627),
    (33, 2, 2_069_356_412_597_194_587),
    (33, 3, 96_644_612_432_570_269),
    (33, 7, 8_806_015_743_961_400_537),
];

/// The quick look at a new version: under a minute, where the long searches take many.
#[test]
#[ignore = "31 parts, half a minute; run with --release"]
fn the_parts_that_broke_the_claim_hold() {
    let next = std::sync::atomic::AtomicUsize::new(0);
    let still = std::sync::Mutex::new(Vec::new());
    std::thread::scope(|s| {
        for _ in 0..4 {
            s.spawn(|| {
                while let Some(&(kind, form, seed)) = BROKE.get(next.fetch_add(1, std::sync::atomic::Ordering::Relaxed))
                {
                    let set = Setting { kind, good: false, form, lay: lay_of(seed) };
                    let t = trial(&set, seed, false, &mut BTreeMap::new());
                    assert!(t.mapped > 0, "{kind} {form} {seed}: no defect to find");
                    println!(
                        "{} | {} | {seed}: {} of {} places too small, {} silent, the worst defect {:.2} of could_miss",
                        KINDS[kind], FORMS[form], t.map_small, t.mapped, t.map_silent, t.closest
                    );
                    if t.map_small > 0 {
                        still.lock().unwrap().push((kind, form, seed));
                    }
                }
            });
        }
    });
    let still = still.into_inner().unwrap();
    assert!(still.is_empty(), "{} of {} parts still break the claim: {still:?}", still.len(), BROKE.len());
}
