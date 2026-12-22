//! A random search for a bad part that gets CONFORMS, and for a good one that gets NONCONFORMS.
//!
//! Every part has a shape in closed form. Its true value comes from a dense grid of that shape, with a
//! search for the best plane or centre where the definition has one, and the check sees only a few
//! points of it with their errors. All lengths are in micrometres but for those of the part, which are
//! in millimetres.
//!
//! The first search keeps to what the proof assumes: surfaces of the second degree, no more than five
//! waves in a turn, the right size, errors of a point up to half of U. The second leaves all of that,
//! and its false passes are printed, because they cannot be 0: nobody sees what is between the points.

use super::*;

/// SplitMix64, so that every run has the same parts.
pub struct Dice(u64);

impl Dice {
    fn next(&mut self) -> f64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        ((z ^ (z >> 31)) >> 11) as f64 / (1u64 << 53) as f64
    }
    fn of(&mut self, low: f64, high: f64) -> f64 {
        low + (high - low) * self.next()
    }
    fn chance(&mut self, p: f64) -> bool {
        self.next() < p
    }
    fn whole(&mut self, low: usize, high: usize) -> usize {
        low + (self.next() * (high - low + 1) as f64) as usize
    }
}

const UM: f64 = 1e-6;

/// A face of `size` mm; heights in um over places from -1 to 1.
#[derive(Debug, Clone)]
struct Plate {
    size: [f64; 2],
    degree2: [f64; 6],
    cubic: [f64; 2],
    /// Waves over the length: how many, and how high.
    wave: (f64, f64),
    /// A dent: where, how wide, how deep.
    dent: [f64; 4],
}

impl Plate {
    fn some(d: &mut Dice, size: [f64; 2], wild: bool) -> Plate {
        let amount = [0.5, 2.0, 8.0, 30.0][d.whole(0, 3)];
        let mut c = || if d.chance(0.5) { 0.0 } else { d.of(-amount, amount) };
        let degree2 = [0.0, c(), c(), c(), c(), c()];
        let mut plate = Plate { size, degree2, cubic: [0.0; 2], wave: (0.0, 0.0), dent: [0.0; 4] };
        if wild {
            let a = d.of(0.0, 15.0);
            match d.whole(0, 3) {
                0 => plate.cubic = [d.of(-a, a), d.of(-a, a)],
                1 => plate.wave = (d.of(1.0, 6.0), a),
                2 => plate.dent = [d.of(-1.0, 1.0), d.of(-1.0, 1.0), d.of(0.05, 0.5), a],
                _ => {}
            }
        }
        plate
    }

    fn at(&self, x: f64, y: f64) -> f64 {
        let c = self.degree2;
        let mut h = c[1] * x + c[2] * y + c[3] * x * x + c[4] * x * y + c[5] * y * y;
        h += self.cubic[0] * x * x * x + self.cubic[1] * y * y * y;
        h += self.wave.1 * (TAU * self.wave.0 * x / 2.0).sin();
        let [a, b, w, deep] = self.dent;
        if deep > 0.0 {
            h -= deep * (-((x - a).powi(2) + (y - b).powi(2)) / (w * w)).exp();
        }
        h
    }

    /// `[x, y, h]` with x and y in mm, on a dense grid.
    fn dense(&self) -> Vec<V3> {
        self.dense_and(&[])
    }

    /// The same and the middle of each dent, which can be narrower than a step of the grid.
    fn dense_and(&self, dents: &[[f64; 4]]) -> Vec<V3> {
        let at = |i: i32| f64::from(i) / 10.0;
        let all = (-10..=10).flat_map(|i| (-10..=10).map(move |j| (at(i), at(j))));
        let all = all.chain(dents.iter().map(|d| (d[0], d[1])));
        all.map(|(x, y)| [x * self.size[0] / 2.0, y * self.size[1] / 2.0, self.at(x, y)]).collect()
    }

    /// The points of a measurement, in the same form.
    fn probed(&self, d: &mut Dice, how: &Probing) -> Vec<V3> {
        let mut out = Vec::new();
        let tilt = [d.of(-1.0, 1.0), d.of(-1.0, 1.0)];
        let slip = [0, 1].map(|k| d.of(-1.0, 1.0) * (1.0 - how.reach[k]).max(0.0));
        for i in 0..how.count[0] {
            for j in 0..how.count[1] {
                let to = |i: usize, k: usize| 2.0 * i as f64 / (how.count[k] - 1) as f64 - 1.0;
                let mut at = [slip[0] + how.reach[0] * to(i, 0), slip[1] + how.reach[1] * to(j, 1)];
                for x in &mut at {
                    *x = (*x + d.of(-how.jitter, how.jitter)).clamp(-1.0, 1.0);
                }
                let error = if how.correlated {
                    how.error * (tilt[0] * at[0] + tilt[1] * at[1])
                } else {
                    d.of(-how.error, how.error)
                };
                out.push([at[0] * self.size[0] / 2.0, at[1] * self.size[1] / 2.0, self.at(at[0], at[1]) + error]);
            }
        }
        out
    }

    fn stated(&self, factor: f64) -> Option<Extent> {
        rect(self.size[0] * factor, self.size[1] * factor)
    }
}

struct Probing {
    count: [usize; 2],
    reach: [f64; 2],
    jitter: f64,
    /// Up to so many um.
    error: f64,
    correlated: bool,
}

impl Probing {
    fn some(d: &mut Dice, u: f64, wild: bool) -> Probing {
        let full = d.chance(0.6);
        let mut reach = || if full { d.of(0.88, 1.0) } else { d.of(0.02, 1.0) };
        let reach = [reach(), reach()];
        let jitter = if d.chance(0.5) { 0.0 } else { d.of(0.0, 0.15) };
        let count = [d.whole(2, 6), d.whole(2, 5)];
        Probing { count, reach, jitter, error: d.of(0.0, u / 2.0), correlated: wild && d.chance(0.3) }
    }
}

/// The least of `f` near the start, which is a convex function: steps along each direction, halved
/// when none helps.
fn least<const N: usize>(mut step: [f64; N], f: impl Fn([f64; N]) -> f64) -> f64 {
    let mut at = [0.0; N];
    let mut best = f(at);
    while step.iter().any(|s| *s > 2e-4) {
        let mut moved = false;
        // Every direction with entries of -1, 0 and 1, because the function has edges.
        for i in 0..3_usize.pow(N as u32) {
            let mut next = at;
            for (k, x) in next.iter_mut().enumerate() {
                *x += ((i / 3_usize.pow(k as u32)) % 3) as f64 * step[k] - step[k];
            }
            let v = f(next);
            if v < best - 1e-9 {
                (at, best, moved) = (next, v, true);
            }
        }
        if !moved {
            step = step.map(|s| s / 2.0);
        }
    }
    best
}

/// The axis of least squares through the sections: aside at the middle, and by how much more at the
/// end, in um.
fn axis_of(rings: &[Vec<V3>]) -> [f64; 4] {
    let mut m = [[0.0; 6]; 5];
    for [a, z, r] in rings.iter().flatten() {
        let row = [a.cos(), a.sin(), z * a.cos(), z * a.sin(), 1.0, *r];
        for i in 0..5 {
            for j in 0..6 {
                m[i][j] += row[i] * row[j];
            }
        }
    }
    for c in 0..5 {
        let p = (c..5).max_by(|i, j| m[*i][c].abs().total_cmp(&m[*j][c].abs())).unwrap();
        m.swap(c, p);
        let own = m[c];
        for (r, row) in m.iter_mut().enumerate().filter(|(r, _)| *r != c) {
            let f = row[c] / own[c];
            assert!(f.is_finite(), "row {r}");
            for j in 0..6 {
                row[j] -= f * own[j];
            }
        }
    }
    [0, 1, 2, 3].map(|i| m[i][5] / m[i][i])
}

fn spread(values: impl Iterator<Item = f64>) -> f64 {
    let (l, h) = values.fold((f64::INFINITY, f64::NEG_INFINITY), |(l, h), v| (l.min(v), h.max(v)));
    h - l
}

/// The width of the narrowest zone between two planes; the plane has its lean in um over 100 mm.
fn flat_zone(points: &[V3]) -> f64 {
    least([8.0; 2], |[a, b]| spread(points.iter().map(|p| p[2] - (a * p[0] + b * p[1]) / 100.0)))
}

/// The lean of the least-squares plane in um per mm.
fn lean(points: &[V3]) -> [f64; 2] {
    let n = points.len() as f64;
    let m = [0, 1, 2].map(|k| points.iter().map(|p| p[k]).sum::<f64>() / n);
    let s = |i: usize, j: usize| points.iter().map(|p| (p[i] - m[i]) * (p[j] - m[j])).sum::<f64>();
    let det = s(0, 0) * s(1, 1) - s(0, 1) * s(0, 1);
    [(s(0, 2) * s(1, 1) - s(1, 2) * s(0, 1)) / det, (s(1, 2) * s(0, 0) - s(0, 2) * s(0, 1)) / det]
}

/// Any place and direction in space.
fn posed(d: &mut Dice) -> impl Fn(V3) -> V3 {
    let (a, b, c) = (d.of(0.0, TAU), d.of(0.0, TAU), d.of(0.0, TAU));
    let shift = [d.of(-0.2, 0.2), d.of(-0.2, 0.2), d.of(-0.2, 0.2)];
    move |p: V3| {
        let (x, y) = (p[0] * a.cos() - p[1] * a.sin(), p[0] * a.sin() + p[1] * a.cos());
        let (y, z) = (y * b.cos() - p[2] * b.sin(), y * b.sin() + p[2] * b.cos());
        let (x, z) = (x * c.cos() - z * c.sin(), x * c.sin() + z * c.cos());
        [x + shift[0], y + shift[1], z + shift[2]]
    }
}

/// Points in mm, mm and um above `height` mm, in metres.
fn metres(points: &[V3], height: f64) -> Vec<V3> {
    points.iter().map(|p| [p[0] * MM, p[1] * MM, height * MM + p[2] * UM]).collect()
}

/// A cylinder of the radius 10 mm and the length 30 mm; deviations of the radius in um over the angle
/// and the height from -1 to 1.
#[derive(Debug, Clone)]
struct Bore {
    taper: f64,
    barrel: f64,
    bend: [f64; 2],
    /// For one to five waves a turn: how high at the middle, how much more at the end, and where.
    waves: Vec<(f64, f64, f64, f64)>,
    dent: [f64; 4],
}

const RADIUS: f64 = 10.0;
const LENGTH: f64 = 30.0;

impl Bore {
    fn some(d: &mut Dice, wild: bool) -> Bore {
        let amount = [0.5, 2.0, 8.0, 30.0][d.whole(0, 3)];
        let mut c = || if d.chance(0.5) { 0.0 } else { d.of(-amount, amount) };
        let (taper, barrel, bend) = (c(), c(), [c(), c()]);
        let mut waves = Vec::new();
        for n in 2..=5 {
            waves.push((f64::from(n), c() / 2.0, c() / 4.0, 0.0));
        }
        for w in &mut waves {
            w.3 = d.of(0.0, TAU);
        }
        let mut dent = [0.0; 4];
        if wild {
            match d.whole(0, 2) {
                0 => waves.push((d.whole(6, 24) as f64, d.of(0.0, 10.0), 0.0, d.of(0.0, TAU))),
                1 => dent = [d.of(0.0, TAU), d.of(-1.0, 1.0), d.of(0.05, 0.5), d.of(-15.0, 15.0)],
                _ => {}
            }
        }
        Bore { taper, barrel, bend, waves, dent }
    }

    fn at(&self, a: f64, z: f64) -> f64 {
        let mut r = self.taper * z + self.barrel * z * z;
        r += z * z * (self.bend[0] * a.cos() + self.bend[1] * a.sin());
        r += self.waves.iter().map(|(n, b, c, p)| (b + c * z) * (n * a + p).cos()).sum::<f64>();
        let [at, high, w, deep] = self.dent;
        let around = (a - at).sin().powi(2) + if (a - at).cos() < 0.0 { 9.0 } else { 0.0 };
        r + deep * (-(around + (z - high).powi(2)) / (w * w)).exp()
    }

    /// `[cos a, sin a, r]` around at one height, at an even number of places, one of them in the dent.
    fn ring(&self, z: f64) -> Vec<V3> {
        (0..120).map(|i| self.dent[0] + f64::from(i) * TAU / 120.0).map(|a| [a.cos(), a.sin(), self.at(a, z)]).collect()
    }

    /// Steps from end to end, and the height of the dent, which can be narrower than a step.
    fn heights(&self) -> impl Iterator<Item = f64> {
        (-6..=6).map(|i| f64::from(i) / 6.0).chain([self.dent[1]])
    }

    /// The least and the greatest distance of two opposite points, less the nominal diameter.
    fn sizes(&self) -> (f64, f64) {
        let mut out = (f64::INFINITY, f64::NEG_INFINITY);
        for r in self.heights().map(|z| self.ring(z)) {
            for (p, q) in r.iter().zip(&r[60..]) {
                out = (out.0.min(p[2] + q[2]), out.1.max(p[2] + q[2]));
            }
        }
        out
    }

    /// The zone about the axis of the shape, of the worst section or of the whole.
    fn about(&self, whole: bool) -> f64 {
        if whole {
            spread(self.heights().flat_map(|z| self.ring(z)).map(|p| p[2]))
        } else {
            let bend = |z: f64, p: &V3| z * z * (self.bend[0] * p[0] + self.bend[1] * p[1]);
            let one = |z: f64| spread(self.ring(z).iter().map(|p| p[2] - bend(z, p)));
            self.heights().map(one).fold(0.0, f64::max)
        }
    }

    fn roundness(&self) -> f64 {
        let one = |r: Vec<V3>| least([4.0; 2], |[x, y]| spread(r.iter().map(|p| p[2] - x * p[0] - y * p[1])));
        self.heights().map(|z| one(self.ring(z))).fold(0.0, f64::max)
    }

    fn cylindricity(&self) -> f64 {
        let all: Vec<(f64, V3)> = self.heights().flat_map(|z| self.ring(z).into_iter().map(move |p| (z, p))).collect();
        let off =
            |[x, y, u, v]: [f64; 4]| spread(all.iter().map(|(z, p)| p[2] - (x + u * z) * p[0] - (y + v * z) * p[1]));
        least([4.0; 4], off)
    }

    /// Sections of points `[a, z, r]`.
    fn probed(&self, d: &mut Dice, u: f64, wild: bool) -> Vec<Vec<V3>> {
        let n = [8, 12, 16, 16, 24, 24, 32][d.whole(0, 6)];
        let count = d.whole(2, 5);
        let reach = if d.chance(0.8) { d.of(0.8, 1.0) } else { d.of(0.1, 1.0) };
        let slip = d.of(-1.0, 1.0) * (1.0 - reach);
        let around = if d.chance(0.85) { TAU } else { d.of(1.0, TAU) };
        let error = d.of(0.0, u / 2.0);
        let jitter = if d.chance(0.5) { 0.0 } else { d.of(0.0, 0.3) };
        let mut out = Vec::new();
        // Sections that are not square to the axis, by up to so many mm at the wall.
        let tilt = if wild && d.chance(0.3) { d.of(0.0, 0.5) } else { 0.0 };
        for i in 0..count {
            let to = d.of(0.0, TAU);
            let z = slip + reach * (2.0 * i as f64 / (count - 1) as f64 - 1.0);
            let from = d.of(0.0, TAU);
            let mut ring = Vec::new();
            for k in 0..n {
                let a = from + (k as f64 + d.of(-jitter, jitter)) * around / n as f64;
                let z = z + tilt / (LENGTH / 2.0) * (a - to).cos();
                ring.push([a, z, self.at(a, z) + d.of(-error, error)]);
            }
            out.push(ring);
        }
        out
    }
}

/// The points `[a, z, r]` in metres.
fn wall(ring: &[V3]) -> Vec<V3> {
    let one = |[a, z, r]: V3| {
        let r = RADIUS * MM + r * UM;
        [r * a.cos(), r * a.sin(), z * LENGTH / 2.0 * MM]
    };
    ring.iter().map(|p| one(*p)).collect()
}

/// What came out for one characteristic.
#[derive(Debug, Default, Clone, Copy)]
struct Tally {
    parts: usize,
    good: usize,
    good_passed: usize,
    /// Good, with half of the tolerance to spare, and measured all over.
    clear: usize,
    clear_passed: usize,
    bad: usize,
    bad_found: usize,
    /// Outside by no more than U, and passed.
    near: usize,
    false_pass: usize,
    false_fail: usize,
}

/// One part: the proof about it, what is true of it, the limits and U; everything in um.
struct Case<'a> {
    proof: Proof,
    /// The true sizes; for a zone 0 and its width about the plane or axis of the shape.
    truth: (f64, f64),
    /// The width of the narrowest zone, which takes long to find and only decides close calls.
    narrowest: Option<Box<dyn Fn() -> f64 + 'a>>,
    limits: (Option<f64>, Option<f64>),
    u: f64,
    zone: bool,
    /// Whether it was measured all over with a small error.
    well: bool,
    name: String,
}

impl Tally {
    fn take(&mut self, c: &Case<'_>) {
        let (l, h) = c.limits;
        let mm = |x: Option<f64>| x.map(|x| x * 1e-3);
        let (v, _) = verdict(&c.proof, (mm(l), mm(h)), c.u * 1e-3, true);
        // By how much the worst place is outside.
        let mut out =
            l.map_or(f64::NEG_INFINITY, |l| l - c.truth.0).max(h.map_or(f64::NEG_INFINITY, |h| c.truth.1 - h));
        if let (true, Some(f)) = (out > 0.0 && v != Verdict::Open, &c.narrowest) {
            out = f() - h.unwrap_or(0.0);
        }
        let width = l.zip(h).map_or(h.unwrap_or(0.0), |(l, h)| h - l);
        // What the grid and the search for the best plane can be wrong by.
        let tiny = 5e-3;
        self.parts += 1;
        if out <= 0.0 {
            self.good += 1;
            self.good_passed += usize::from(v == Verdict::Conforms);
            let clear = c.well && out < -0.25 * width && c.u < 0.1 * width;
            self.clear += usize::from(clear);
            self.clear_passed += usize::from(clear && v == Verdict::Conforms);
            if v == Verdict::Nonconforms && out < -tiny {
                self.false_fail += 1;
                println!("FALSE NONCONFORMS by {:.3} um: {}", -out, c.name);
            }
        } else {
            self.bad += 1;
            self.bad_found += usize::from(v == Verdict::Nonconforms);
            if v == Verdict::Conforms {
                // Whoever reads the result reads what it rests on.
                let on = c.proof.judged_on().concat();
                assert!(
                    on.contains("between the") && (on.contains("twist only") || on.contains("barrel only")),
                    "{on}"
                );
                // A tolerance zone is kept with U to spare, so there it is not allowed at all.
                if out > if c.zone { tiny } else { c.u + tiny } {
                    self.false_pass += 1;
                    if self.false_pass <= 3 {
                        println!("FALSE CONFORMS by {out:.3} um: {}", c.name);
                    }
                } else {
                    self.near += 1;
                }
            }
        }
    }

    fn line(&self, name: &str) -> String {
        let share = |a: usize, b: usize| if b == 0 { 0.0 } else { 100.0 * a as f64 / b as f64 };
        format!(
            "{name:16} {:6} parts | good {:6}, passed {:4.1} % | good by far and well measured {:5}, passed {:4.1} % | bad {:6}, found {:4.1} % | bad by less than U and passed {:4} | false CONFORMS {:4} | false NONCONFORMS {}",
            self.parts, self.good, share(self.good_passed, self.good), self.clear, share(self.clear_passed, self.clear),
            self.bad, share(self.bad_found, self.bad), self.near, self.false_pass, self.false_fail
        )
    }
}

const NAMES: [&str; 8] =
    ["flatness", "parallelism", "thickness", "diameter", "roundness", "cylindricity", "perpendicularity", "angularity"];

/// The width in um of the narrowest zone at `angle` to the plane with this normal, for points in mm.
/// The zone can turn about the normal, and `aside` is square to that and near the way it stands.
fn at_angle(points: &[V3], normal: V3, angle: f64, aside: V3) -> f64 {
    let cross = |a: V3, b: V3| [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]];
    let dot = |a: V3, b: V3| a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
    let unit = |a: V3| a.map(|x| x / dot(a, a).sqrt());
    let n = unit(normal);
    let k = unit(cross(n, aside));
    let h = cross(k, n);
    // One step is a tenth of a millirad.
    least([8.0], |[turn]| {
        let (s, c) = (turn * 1e-4).sin_cos();
        let zone = [0, 1, 2].map(|i| angle.cos() * n[i] + angle.sin() * (c * h[i] + s * k[i]));
        spread(points.iter().map(|p| 1e3 * dot(*p, zone)))
    })
}

fn case(d: &mut Dice, kind: usize, wild: bool) -> Case<'static> {
    let u = [0.5, 1.0, 2.0, 4.0][d.whole(0, 3)];
    let wrong = if wild && d.chance(0.2) { d.of(0.5, 1.0) } else { 1.0 };
    let pose = posed(d);
    // Limits near what is true, so that every part is near the edge.
    let near = [d.of(0.3, 1.2), d.of(1.0, 4.0), d.of(2.0, 20.0)][d.whole(0, 2)];
    let size = [d.of(20.0, 100.0), d.of(10.0, 60.0)];
    let plate = |d: &mut Dice, size: [f64; 2]| {
        let (part, how) = (Plate::some(d, size, wild), Probing::some(d, u, wild));
        let p = part.probed(d, &how);
        let well = how.count[0].min(how.count[1]) >= 3 && how.reach[0].min(how.reach[1]) > 0.9 && how.jitter < 0.05;
        (part, p, well)
    };
    let place = |p: Vec<V3>| -> Vec<V3> { p.into_iter().map(&pose).collect() };
    match kind {
        0 => {
            let (part, p, well) = plate(d, size);
            let [a, b] = lean(&part.dense());
            let dense = part.dense_and(&[part.dent]);
            let truth = spread(dense.iter().map(|p| p[2] - a * p[0] - b * p[1]));
            let value = flat_zone(&p) * UM;
            let q = place(metres(&p, 0.0));
            let proof = conform::flatness(&face("the face", &q, part.stated(wrong)), value, d.chance(0.5));
            let name = format!("{part:?} {p:?}");
            let narrowest: Option<Box<dyn Fn() -> f64>> = Some(Box::new(move || flat_zone(&dense)));
            let limits = (None, Some((near * truth).max(0.1)));
            Case { proof, truth: (0.0, truth), narrowest, limits, u, zone: true, well, name }
        }
        1 => {
            let (part, p, a) = plate(d, size);
            let other = [d.of(20.0, 100.0), d.of(10.0, 60.0)];
            let (datum, q, b) = plate(d, other);
            let true_lean = lean(&datum.dense());
            let seen_lean = lean(&q);
            let along = |p: &[V3], [a, b]: [f64; 2]| spread(p.iter().map(|p| p[2] - a * p[0] - b * p[1]));
            let truth = along(&part.dense_and(&[part.dent]), true_lean);
            let value = along(&p, seen_lean) * UM;
            let (x, y) = (place(metres(&p, 25.0)), place(metres(&q, 0.0)));
            let to = Orientation { angle: 0.0, separate: false };
            let proof = conform::orientation(
                &face("the face", &x, part.stated(wrong)),
                &face("datum A", &y, datum.stated(1.0)),
                to,
                value,
            );
            let name = format!("{part:?} on {datum:?} {p:?} {q:?}");
            let limits = (None, Some((near * truth).max(0.1)));
            Case { proof, truth: (0.0, truth), narrowest: None, limits, u, zone: true, well: a && b, name }
        }
        6 | 7 => {
            let angle = if kind == 6 { FRAC_PI_2 } else { d.of(0.05, 1.5) };
            let (part, p, a) = plate(d, size);
            let other = [d.of(20.0, 100.0), d.of(10.0, 60.0)];
            let (datum, q, b) = plate(d, other);
            // The face goes down along `aside`, by the angle; its lines across that are level.
            let turn = d.of(0.0, TAU);
            let (aside, across) = ([turn.cos(), turn.sin(), 0.0], [-turn.sin(), turn.cos(), 0.0]);
            let (sin, cos) = angle.sin_cos();
            let stand = |p: &[V3]| -> Vec<V3> {
                let one = |[x, y, h]: V3| {
                    let along = [0, 1, 2].map(|k| x * across[k] + y * cos * aside[k] + h * 1e-3 * sin * aside[k]);
                    [along[0], along[1], 60.0 - y * sin + h * 1e-3 * cos]
                };
                p.iter().map(|p| one(*p)).collect()
            };
            let of = |face: &[V3], datum: &[V3]| {
                let [a, b] = lean(datum);
                at_angle(&stand(face), [-a * 1e-3, -b * 1e-3, 1.0], angle, aside)
            };
            let truth = of(&part.dense_and(&[part.dent]), &datum.dense());
            let value = of(&p, &q) * UM;
            let x = place(stand(&p).iter().map(|p| p.map(|x| x * MM)).collect());
            let y = place(metres(&q, 0.0));
            let to = Orientation { angle, separate: false };
            let proof = conform::orientation(
                &face("the face", &x, part.stated(wrong)),
                &face("datum A", &y, datum.stated(1.0)),
                to,
                value,
            );
            let name = format!("{angle} {turn} {part:?} on {datum:?} {p:?} {q:?}");
            let limits = (None, Some((near * truth).max(0.1)));
            Case { proof, truth: (0.0, truth), narrowest: None, limits, u, zone: true, well: a && b, name }
        }
        2 => {
            let ((low, p, a), (high, q, b)) = (plate(d, size), plate(d, size));
            let dents = [low.dent, high.dent];
            let (l, h) = (low.dense_and(&dents), high.dense_and(&dents));
            let gaps: Vec<f64> = l.iter().zip(&h).map(|(l, h)| h[2] - l[2]).collect();
            let truth = gaps.iter().fold((f64::INFINITY, f64::NEG_INFINITY), |(l, h), g| (l.min(*g), h.max(*g)));
            let mean = |p: &[V3]| p.iter().map(|p| p[2]).sum::<f64>() / p.len() as f64;
            let value = 20.0 * MM + (mean(&q) - mean(&p)) * UM;
            let (x, y) = (place(metres(&p, 0.0)), place(metres(&q, 20.0)));
            let proof = conform::between(
                &face("face a", &x, low.stated(wrong)),
                &face("face b", &y, high.stated(wrong)),
                true,
                value,
            );
            let name = format!("{low:?} {high:?} {p:?} {q:?}");
            let (limits, truth) = about(d, truth, near, 20_000.0);
            Case { proof, truth, narrowest: None, limits, u, zone: false, well: a && b, name }
        }
        _ => {
            let part = Bore::some(d, wild);
            let rings = part.probed(d, u, wild);
            let walls: Vec<Vec<V3>> = rings.iter().map(|r| place(wall(r))).collect();
            let axis = {
                let o = pose([0.0; 3]);
                let e = pose([0.0, 0.0, 1.0]);
                (o, [e[0] - o[0], e[1] - o[1], e[2] - o[2]])
            };
            let all = walls.concat();
            let tube = Tube { length: Some(LENGTH * wrong * MM), waves: conform::WAVES };
            let radii = || rings.iter().flatten().map(|p| p[2]);
            let well = rings.len() >= 3 && rings[0].len() >= 16;
            let name = format!("{part:?} {rings:?}");
            match kind {
                3 => {
                    let mean = radii().sum::<f64>() / all.len() as f64;
                    let proof = conform::diameter(&all, axis, tube, 2.0 * (RADIUS * MM + mean * UM));
                    let (limits, truth) = about(d, part.sizes(), near, 2.0 * RADIUS * 1e3);
                    Case { proof, truth, narrowest: None, limits, u, zone: false, well, name }
                }
                4 => {
                    // The value of the worst section, from the best centre.
                    let of = |r: &Vec<V3>| {
                        // In the plane of the section itself, where a tilted circle is an oval.
                        let z = r.iter().map(|p| p[1]).sum::<f64>() / r.len() as f64;
                        let long = |p: &V3| p[2] + ((p[1] - z) * LENGTH / 2.0).powi(2) / (2.0 * RADIUS) * 1e3;
                        least([4.0; 2], |[x, y]| spread(r.iter().map(|p| long(p) - x * p[0].cos() - y * p[0].sin())))
                    };
                    let value = rings.iter().map(of).fold(0.0, f64::max);
                    let proof = conform::roundness(&walls, tube, value * UM, true);
                    let truth = part.about(false);
                    let limits = (None, Some((near * truth).max(0.1)));
                    let narrowest: Option<Box<dyn Fn() -> f64>> = Some(Box::new(move || part.roundness()));
                    Case { proof, truth: (0.0, truth), narrowest, limits, u, zone: true, well, name }
                }
                _ => {
                    let truth = part.about(true);
                    // The axis of least squares, which is what a check without the least zone has.
                    let [x, y, a, b] = axis_of(&rings);
                    let (o, e) =
                        (pose([x, y, 0.0].map(|v| v * UM)), pose([x + a, y + b, LENGTH / 2.0 * 1e3].map(|v| v * UM)));
                    let v = [0, 1, 2].map(|k| e[k] - o[k]);
                    let long = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
                    let value = spread(
                        rings
                            .iter()
                            .flatten()
                            .map(|p| p[2] - (x + a * p[1]) * p[0].cos() - (y + b * p[1]) * p[0].sin()),
                    );
                    let axis = (o, v.map(|c| c / long));
                    let proof = conform::cylindricity(&all, axis, tube, value * UM, Reference::LeastSquares);
                    let limits = (None, Some((near * truth).max(0.1)));
                    let narrowest: Option<Box<dyn Fn() -> f64>> = Some(Box::new(move || part.cylindricity()));
                    Case { proof, truth: (0.0, truth), narrowest, limits, u, zone: true, well, name }
                }
            }
        }
    }
}

/// Two limits, or only one, some way about the true sizes, and both about the same zero.
fn about(d: &mut Dice, (l, h): (f64, f64), near: f64, zero: f64) -> ((Option<f64>, Option<f64>), (f64, f64)) {
    let middle = (l + h) / 2.0 + d.of(-1.0, 1.0) * (h - l) / 4.0;
    let half = (near * (h - l) / 2.0).max(0.1);
    let sides = d.whole(0, 5);
    let low = (sides != 0).then_some(zero + middle - half);
    let high = (sides != 1).then_some(zero + middle + half);
    ((low, high), (zero + l, zero + h))
}

fn search(parts: usize, wild: bool) -> [Tally; 8] {
    let threads = 4;
    let one = |t: usize| {
        let mut tally = [Tally::default(); 8];
        let mut d = Dice(0x5eed_0000 + t as u64 + if wild { 1000 } else { 0 });
        for i in 0..parts / threads {
            let kind = i % 8;
            tally[kind].take(&case(&mut d, kind, wild));
        }
        tally
    };
    let mut sum = [Tally::default(); 8];
    std::thread::scope(|s| {
        let all: Vec<_> = (0..threads).map(|t| s.spawn(move || one(t))).collect();
        for t in all {
            for (a, b) in sum.iter_mut().zip(t.join().unwrap()) {
                a.parts += b.parts;
                a.good += b.good;
                a.good_passed += b.good_passed;
                a.clear += b.clear;
                a.clear_passed += b.clear_passed;
                a.bad += b.bad;
                a.bad_found += b.bad_found;
                a.near += b.near;
                a.false_pass += b.false_pass;
                a.false_fail += b.false_fail;
            }
        }
    });
    for (t, name) in sum.iter().zip(NAMES) {
        println!("{}", t.line(name));
    }
    sum
}

#[test]
fn no_part_within_the_assumptions_gets_a_false_answer() {
    for (t, name) in search(120_000, false).iter().zip(NAMES) {
        assert_eq!((t.false_pass, t.false_fail), (0, 0), "{name}");
        // A proof that nothing ever passes would be worth nothing.
        assert!(4 * t.clear_passed > t.clear && t.bad_found > 0, "{name}: {t:?}");
    }
}

/// Dents, more waves, cubic surfaces, wrong sizes, errors that lean: these passes cannot all be
/// stopped, and here is how many there are. A bad place that was measured stays bad, but where the
/// other face or the datum is not what it looks like, a good face can look bad too.
#[test]
fn parts_beyond_the_assumptions_are_counted() {
    let all = search(60_000, true);
    let (passed, bad) = all.iter().fold((0, 0), |(p, b), t| (p + t.false_pass, b + t.bad));
    println!("beyond the assumptions: {passed} false CONFORMS among {bad} bad parts");
    for (t, name) in all.iter().zip(NAMES) {
        assert!(
            t.false_fail == 0
                || (["parallelism", "thickness", "perpendicularity", "angularity"].contains(&name)
                    && t.false_fail * 200 < t.good),
            "{name}: {t:?}"
        );
    }
    assert!(passed * 20 < bad, "{passed} of {bad}");
}
