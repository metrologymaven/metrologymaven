//! A random search for a bad part that gets CONFORMS, and for a good one that gets NONCONFORMS.
//!
//! Every part has a shape in closed form, and the check sees only a few points of it with their errors.
//! What is true of a part comes from that shape and not from the code under test:
//!
//! - its extremes from [`top`]: a grid, and from its best places ever smaller steps, so that a peak
//!   between two steps of the grid is not lost;
//! - its narrowest zone from [`zone`], which gives a value that some axis has and one that no axis can
//!   go below.
//!
//! Each part is asked three questions. With a limit just below what is true, does it conform? With a
//! limit just above, does it not? These two find an error of a fraction of a percent in any part. The
//! third has a limit somewhere near, as in a workshop, and says how often there is an answer.
//!
//! The first search keeps to what the proof assumes: surfaces of the second degree, sections of no
//! more than five waves that change along the axis by the second degree, the right size, and errors of
//! a point up to what is stated. The second leaves all of that, and its false passes are printed,
//! because they cannot be 0: nobody sees what is between the points.
//!
//! Heights and radii are in micrometres and places in millimetres.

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
    fn one<T: Copy>(&mut self, of: &[T]) -> T {
        of[self.whole(0, of.len() - 1)]
    }
}

const UM: f64 = 1e-6;
/// What the truth below can be wrong by, in um.
const TINY: f64 = 2e-3;

// ------------------------------------------------------------------ what is true

/// The greatest value of `f` over a box, and where. The second coordinate can be an angle, which goes
/// on beyond its ends.
fn top(f: &dyn Fn(f64, f64) -> f64, bounds: [[f64; 2]; 2], n: [usize; 2], angle: bool, more: &[V2]) -> (V2, f64) {
    let step = [0, 1].map(|k| if n[k] < 2 { 0.0 } else { (bounds[k][1] - bounds[k][0]) / (n[k] - 1) as f64 });
    // The best places that are more than a step apart, so that no other peak is overlooked.
    let mut best: Vec<(V2, f64)> = Vec::with_capacity(9);
    let mut take = |p: V2| {
        let v = f(p[0], p[1]);
        if best.len() == 8 && v <= best[7].1 {
            return;
        }
        let near = |q: &V2| (0..2).all(|k| (p[k] - q[k]).abs() <= 1.5 * step[k]);
        if best.iter().any(|(q, w)| near(q) && *w >= v) {
            return;
        }
        best.retain(|(q, _)| !near(q));
        best.push((p, v));
        best.sort_by(|a, b| b.1.total_cmp(&a.1));
        best.truncate(8);
    };
    for i in 0..n[0] {
        for j in 0..n[1] {
            take([bounds[0][0] + i as f64 * step[0], bounds[1][0] + j as f64 * step[1]]);
        }
    }
    more.iter().for_each(|p| take(*p));
    let within = |k: usize, x: f64| if k == 1 && angle { x } else { x.clamp(bounds[k][0], bounds[k][1]) };
    let range = best[0].1.abs().max(best[best.len() - 1].1.abs());
    // At each step nine places, the top of the surface of the second degree through them, and that of
    // the two lines through the best of them.
    let closer = |(mut p, mut v): (V2, f64), s: V2| {
        let from = p;
        let at = |x: f64, y: f64| [within(0, from[0] + x * s[0]), within(1, from[1] + y * s[1])];
        let mut g = [[0.0; 3]; 3];
        for (i, row) in g.iter_mut().enumerate() {
            for (j, cell) in row.iter_mut().enumerate() {
                let q = at(i as f64 - 1.0, j as f64 - 1.0);
                *cell = f(q[0], q[1]);
                if *cell > v {
                    (p, v) = (q, *cell);
                }
            }
        }
        let vertex = |l: f64, m: f64, h: f64| if l + h < 2.0 * m { (l - h) / (2.0 * (l + h - 2.0 * m)) } else { 0.0 };
        let (gx, gy) = ((g[2][1] - g[0][1]) / 2.0, (g[1][2] - g[1][0]) / 2.0);
        let (xx, yy) = (g[2][1] + g[0][1] - 2.0 * g[1][1], g[1][2] + g[1][0] - 2.0 * g[1][1]);
        let xy = (g[2][2] + g[0][0] - g[2][0] - g[0][2]) / 4.0;
        let det = xx * yy - xy * xy;
        let mut more = Vec::with_capacity(7);
        if det > 0.0 {
            more.push([(xy * gy - yy * gx) / det, (xy * gx - xx * gy) / det]);
        }
        for k in 0..3 {
            let to = k as f64 - 1.0;
            more.push([to, vertex(g[k][0], g[k][1], g[k][2])]);
            more.push([vertex(g[0][k], g[1][k], g[2][k]), to]);
        }
        for [x, y] in more {
            let q = at(x.clamp(-1.0, 1.0), y.clamp(-1.0, 1.0));
            let w = f(q[0], q[1]);
            if w > v {
                (p, v) = (q, w);
            }
        }
        (p, v)
    };
    let s = step.map(|s| s / 2.0);
    best = best.into_iter().map(|b| closer(closer(b, s), s)).collect();
    best.sort_by(|a, b| b.1.total_cmp(&a.1));
    let least = best[0].1 - 0.1 * range;
    best.retain(|b| b.1 >= least);
    let polished = best.into_iter().map(|mut b| {
        let mut s = s;
        while s[0].max(s[1]) > 1e-5 * step[0].max(step[1]) {
            s = s.map(|s| s / 5.0);
            b = closer(b, s);
        }
        b
    });
    polished.fold(([0.0; 2], f64::NEG_INFINITY), |a, b| if b.1 > a.1 { b } else { a })
}

type V2 = [f64; 2];
/// `f` and what it changes by for each number that can be chosen.
type Row = (f64, Vec<f64>);

/// The narrowest zone: no choice has a smaller one than `low`, and that at `at` is `high` wide.
struct Zone {
    low: f64,
    high: f64,
    at: Vec<f64>,
}

impl Zone {
    /// Whether it is the narrowest for sure.
    fn sure(&self) -> bool {
        self.high - self.low < TINY / 4.0
    }
}

/// Solves `m x = b`.
fn solve(mut m: Vec<Vec<f64>>, mut b: Vec<f64>) -> Option<Vec<f64>> {
    let n = b.len();
    for c in 0..n {
        let p = (c..n).max_by(|i, j| m[*i][c].abs().total_cmp(&m[*j][c].abs()))?;
        if m[p][c].abs() < 1e-12 {
            return None;
        }
        m.swap(c, p);
        b.swap(c, p);
        for r in 0..n {
            let f = if r == c { 0.0 } else { m[r][c] / m[c][c] };
            for k in c..n {
                m[r][k] -= f * m[c][k];
            }
            b[r] -= f * b[c];
        }
    }
    Some((0..n).map(|i| b[i] / m[i][i]).collect())
}

/// The narrowest zone by the simplex method, one row at a time. `ends` gives the row that is the
/// highest with a choice, and the lowest one.
///
/// It goes over sets of two rows more than there are choices, each held to one side of the zone, with
/// weights of 0 or more that add up to 1 and in which the choice and the middle cancel. Whatever the
/// choice is, the weighted sum of what these rows are off to their sides stays the same, so one of
/// them is off by that much. That is half of `low`, and each step makes it greater.
fn zone(rows: Vec<Row>, ends: &dyn Fn(&[f64]) -> [Row; 2]) -> Zone {
    let choices = rows[0].1.len();
    let n = choices + 2;
    let column =
        |(side, r): &(f64, Row)| -> Vec<f64> { [1.0, *side].into_iter().chain(r.1.iter().map(|g| side * g)).collect() };
    let mut out = Zone { low: 0.0, high: f64::INFINITY, at: vec![0.0; choices] };
    // The weights that cancel, whatever their signs; the signs are the sides.
    let full = |r: &Row| -> Vec<f64> { std::iter::once(1.0).chain(r.1.iter().copied()).collect() };
    let weights = (0..n).find_map(|free| {
        let others: Vec<usize> = (0..n).filter(|i| *i != free).collect();
        let m = (0..n - 1).map(|k| others.iter().map(|i| full(&rows[*i])[k]).collect()).collect();
        let w = solve(m, full(&rows[free]).iter().map(|x| -x).collect())?;
        let mut all = vec![1.0; n];
        others.iter().zip(w).for_each(|(i, w)| all[*i] = w);
        Some(all)
    });
    let sides = weights.unwrap_or_else(|| panic!("rows in one place: {rows:?}")).into_iter().map(|w| {
        if w < 0.0 {
            -1.0
        } else {
            1.0
        }
    });
    let mut held: Vec<(f64, Row)> = sides.zip(rows).collect();
    for _ in 0..300 {
        let columns: Vec<Vec<f64>> = held.iter().map(&column).collect();
        let across = |k: usize| columns.iter().map(|c| c[k]).collect::<Vec<f64>>();
        let system = || (0..n).map(across).collect::<Vec<_>>();
        let first = (0..n).map(|k| if k == 0 { 1.0 } else { 0.0 }).collect();
        let (Some(weights), Some(x)) =
            (solve(system(), first), solve(columns.clone(), held.iter().map(|(s, r)| s * r.0).collect()))
        else {
            break;
        };
        out.low = out.low.max(2.0 * x[0]);
        let at = x[2..].to_vec();
        let two = ends(&at);
        let off = |r: &Row| r.0 - r.1.iter().zip(&at).map(|(a, b)| a * b).sum::<f64>();
        let wide = off(&two[0]) - off(&two[1]);
        if wide < out.high {
            (out.high, out.at) = (wide, at.clone());
        }
        if out.high - out.low < TINY / 20.0 {
            break;
        }
        // The row that is the furthest beyond its side comes in, and the first to lose its weight goes.
        let [up, down] = two;
        let beyond = [off(&up) - x[1], x[1] - off(&down)];
        let new = if beyond[0] >= beyond[1] { (1.0, up) } else { (-1.0, down) };
        let Some(change) = solve(system(), column(&new)) else { break };
        let gone = (0..n)
            .filter(|i| change[*i] > 1e-10)
            .min_by(|i, j| (weights[*i].max(0.0) / change[*i]).total_cmp(&(weights[*j].max(0.0) / change[*j])));
        let Some(gone) = gone else { break };
        held[gone] = new;
    }
    out
}

/// The narrowest zone of some rows.
fn zone_of(rows: &[Row]) -> Zone {
    let choices = rows[0].1.len();
    let ends = |x: &[f64]| {
        let off = |r: &Row| r.0 - r.1.iter().zip(x).map(|(a, b)| a * b).sum::<f64>();
        let high = rows.iter().max_by(|a, b| off(a).total_cmp(&off(b))).unwrap();
        let low = rows.iter().min_by(|a, b| off(a).total_cmp(&off(b))).unwrap();
        [high.clone(), low.clone()]
    };
    // Rows that are as far from the ones before as can be, and one more.
    let mut left: Vec<Vec<f64>> = rows.iter().map(|r| [1.0].into_iter().chain(r.1.iter().copied()).collect()).collect();
    let square = |v: &Vec<f64>| v.iter().map(|x| x * x).sum::<f64>();
    let mut start = Vec::with_capacity(choices + 2);
    for _ in 0..=choices {
        let k = (0..rows.len()).max_by(|a, b| square(&left[*a]).total_cmp(&square(&left[*b]))).unwrap();
        let (by, long) = (left[k].clone(), square(&left[k]));
        for v in &mut left {
            let part = v.iter().zip(&by).map(|(a, b)| a * b).sum::<f64>() / long;
            v.iter_mut().zip(&by).for_each(|(a, b)| *a -= part * b);
        }
        start.push(k);
    }
    start.extend((0..rows.len()).find(|k| !start.contains(k)));
    let start = start.into_iter().map(|k| rows[k].clone()).collect();
    zone(start, &ends)
}

/// The least of `f`, which is convex, near `at`: steps in every direction, halved when none helps.
fn least(mut at: V2, mut step: f64, f: impl Fn(V2) -> f64) -> V2 {
    let mut best = f(at);
    while step > 1e-4 {
        let around = (0..9).map(|i| [at[0] + ((i % 3) as f64 - 1.0) * step, at[1] + ((i / 3) as f64 - 1.0) * step]);
        let next = around.map(|p| (p, f(p))).fold((at, best), |a, b| if b.1 < a.1 { b } else { a });
        if next.1 < best {
            (at, best) = next;
        } else {
            step /= 2.0;
        }
    }
    at
}

// ------------------------------------------------------------------ faces

/// A face of `size` mm; heights in um over places from -1 to 1. A round one has its radius as both
/// halves of its size.
#[derive(Debug, Clone)]
struct Plate {
    size: V2,
    round: bool,
    degree2: [f64; 6],
    cubic: V2,
    /// Waves over the length: how many, and how high.
    wave: (f64, f64),
    /// A dent: where, how wide, how deep.
    dent: [f64; 4],
}

impl Plate {
    fn some(d: &mut Dice, size: V2, wild: bool) -> Plate {
        let amount = [0.5, 2.0, 8.0, 40.0][d.whole(0, 3)];
        let mut c = || if d.chance(0.5) { 0.0 } else { d.of(-amount, amount) };
        let degree2 = [0.0, c(), c(), c(), c(), c()];
        let round = d.chance(0.25);
        let size = if round { [size[0]; 2] } else { size };
        let mut plate = Plate { size, round, degree2, cubic: [0.0; 2], wave: (0.0, 0.0), dent: [0.0; 4] };
        if wild {
            let a = d.of(0.0, 15.0);
            match d.whole(0, 3) {
                0 => plate.cubic = [d.of(-a, a), d.of(-a, a)],
                1 => plate.wave = (d.of(1.0, 6.0), a),
                2 => plate.dent = [d.of(-0.7, 0.7), d.of(-0.7, 0.7), d.of(0.05, 0.5), a],
                _ => {}
            }
        }
        plate
    }

    fn fault(&self) -> &'static str {
        match (self.dent[3] != 0.0, self.wave.1 != 0.0, self.cubic != [0.0; 2]) {
            (true, ..) => FAULTS[0],
            (_, true, _) => FAULTS[1],
            (.., true) => FAULTS[2],
            _ => FAULTS[4],
        }
    }

    /// How far the points of a measurement are from the best face of the second degree.
    fn rest(&self, points: &[V3]) -> f64 {
        let row = |p: &V3| {
            let (x, y) = (2.0 * p[0] / self.size[0], 2.0 * p[1] / self.size[1]);
            (p[2], vec![1.0, x, y, x * x, x * y, y * y])
        };
        rest(&points.iter().map(row).collect::<Vec<_>>())
    }

    fn at(&self, x: f64, y: f64) -> f64 {
        let c = self.degree2;
        let mut h = c[1] * x + c[2] * y + c[3] * x * x + c[4] * x * y + c[5] * y * y;
        h += self.cubic[0] * x * x * x + self.cubic[1] * y * y * y;
        if self.wave.1 != 0.0 {
            h += self.wave.1 * (TAU * self.wave.0 * x / 2.0).sin();
        }
        let [a, b, w, deep] = self.dent;
        if deep > 0.0 {
            h -= deep * (-((x - a).powi(2) + (y - b).powi(2)) / (w * w)).exp();
        }
        h
    }

    /// The same with so much less lean, in um over a mm.
    fn less(&self, lean: V2) -> Plate {
        let mut out = self.clone();
        (0..2).for_each(|k| out.degree2[k + 1] -= lean[k] * self.size[k] / 2.0);
        out
    }

    /// The place in mm of a place in the box that [`top`] goes over.
    fn xy(&self, p: V2) -> V2 {
        let p = if self.round { [p[0] * p[1].cos(), p[0] * p[1].sin()] } else { p };
        [p[0] * self.size[0] / 2.0, p[1] * self.size[1] / 2.0]
    }

    /// The highest place and its height, seen in a direction in which the height counts `k[0]` times and
    /// a mm along or across `k[1]` or `k[2]` um.
    fn high(&self, k: V3) -> (V2, f64) {
        let half = self.size.map(|s| s / 2.0);
        let [a, b, ..] = self.dent;
        if self.round {
            let f = |r: f64, t: f64| {
                let (x, y) = (r * t.cos(), r * t.sin());
                k[0] * self.at(x, y) + k[1] * x * half[0] + k[2] * y * half[1]
            };
            let (p, v) = top(&f, [[0.0, 1.0], [0.0, TAU]], [7, 25], true, &[[a.hypot(b), b.atan2(a)]]);
            (self.xy(p), v)
        } else {
            let f = |x: f64, y: f64| k[0] * self.at(x, y) + k[1] * x * half[0] + k[2] * y * half[1];
            let (p, v) = top(&f, [[-1.0, 1.0]; 2], [13, 9], false, &[[a, b]]);
            (self.xy(p), v)
        }
    }

    /// How much of that direction the whole face needs.
    fn width(&self, k: V3) -> f64 {
        self.high(k).1 + self.high(k.map(|x| -x)).1
    }

    /// The two ends as rows for [`zone`]; `row` makes one from a place and its height.
    fn ends(&self, k: V3, row: &dyn Fn(V2, f64) -> Row) -> [Row; 2] {
        [k, k.map(|x| -x)].map(|k| {
            let p = self.high(k).0;
            row(p, self.at(2.0 * p[0] / self.size[0], 2.0 * p[1] / self.size[1]))
        })
    }

    /// The narrowest zone between two planes; its choice is the lean in um over a mm.
    fn flatness(&self) -> Zone {
        let row = |p: V2, h: f64| (h, vec![p[0], p[1]]);
        let start = [[0.7, 0.7], [-0.7, 0.7], [-0.6, -0.7], [0.7, -0.6]]
            .map(|[x, y]| row([x * self.size[0] / 2.0, y * self.size[1] / 2.0], self.at(x, y)));
        zone(start.to_vec(), &|a| self.ends([1.0, -a[0], -a[1]], &row))
    }

    /// The lean of the least-squares plane in um over a mm, from places that are even over the face.
    fn lean(&self) -> V2 {
        lean(&self.even())
    }

    fn even(&self) -> Vec<V3> {
        let at = |i: i32| f64::from(i) / 10.0;
        let all: Vec<V2> = (-10..=10).flat_map(|i| (-10..=10).map(move |j| [at(i), at(j)])).collect();
        let on = all.into_iter().filter(|p| !self.round || p[0].hypot(p[1]) <= 1.0);
        on.map(|[x, y]| [x * self.size[0] / 2.0, y * self.size[1] / 2.0, self.at(x, y)]).collect()
    }

    /// The lean of a flat table on which the face lies with its upper side: a plane above all of it that
    /// is as low as can be at the middle.
    fn table(&self) -> V2 {
        least(self.lean(), 0.2, |a| self.high([1.0, -a[0], -a[1]]).1)
    }

    /// The points of a measurement: places in mm and heights in um.
    fn probed(&self, d: &mut Dice, how: &Probing) -> Vec<V3> {
        let mut out = Vec::new();
        let tilt = [d.of(-1.0, 1.0), d.of(-1.0, 1.0)];
        let slip = [0, 1].map(|k| d.of(-1.0, 1.0) * (1.0 - how.reach[k]).max(0.0));
        let mut add = |d: &mut Dice, at: V2| {
            let error = if how.correlated {
                how.error * (tilt[0] * at[0] + tilt[1] * at[1]) / 2.0
            } else {
                d.of(-how.error, how.error)
            };
            out.push([at[0] * self.size[0] / 2.0, at[1] * self.size[1] / 2.0, self.at(at[0], at[1]) + error]);
        };
        if self.round {
            let around = 8 * how.count[0].div_ceil(4);
            let from = d.of(0.0, TAU);
            add(d, [0.0; 2]);
            for r in [how.reach[0], how.reach[0] * 0.55].iter().take(how.count[1].div_ceil(3)) {
                for i in 0..around {
                    let t = from + TAU * i as f64 / around as f64;
                    add(d, [r * t.cos(), r * t.sin()]);
                }
            }
            return out;
        }
        for i in 0..how.count[0] {
            for j in 0..how.count[1] {
                let to = |i: usize, k: usize| 2.0 * i as f64 / (how.count[k] - 1) as f64 - 1.0;
                let at = [slip[0] + how.reach[0] * to(i, 0), slip[1] + how.reach[1] * to(j, 1)];
                let at = at.map(|x| (x + d.of(-how.jitter, how.jitter)).clamp(-1.0, 1.0));
                // A point near a corner goes in from there on the straight line to the middle.
                let far = at[0].abs() + at[1].abs();
                add(d, at.map(|x| if far > how.cut { x * how.cut / far } else { x }));
            }
        }
        out
    }

    fn stated(&self, factor: f64) -> Option<Extent> {
        let [l, w] = self.size.map(|s| s * factor);
        if self.round {
            Some(Extent::Disc { diameter: l * MM, empty: 0 })
        } else {
            rect(l, w)
        }
    }
}

struct Probing {
    count: [usize; 2],
    reach: V2,
    jitter: f64,
    /// No points near the corners, from this part of the way on.
    cut: f64,
    /// Up to so many um.
    error: f64,
    correlated: bool,
}

impl Probing {
    fn some(d: &mut Dice, error: f64, wild: bool) -> Probing {
        let full = d.chance(0.7);
        let mut reach = || if full { d.of(0.9, 1.0) } else { d.of(0.02, 1.0) };
        let reach = [reach(), reach()];
        let jitter = if d.chance(0.5) { 0.0 } else { d.of(0.0, 0.15) };
        let count = if d.chance(0.05) { [12, 9] } else { [d.whole(2, 6), d.whole(2, 5)] };
        // Not where all of the points are in one corner, which would lay them on one line.
        let wide = count[0].min(count[1]) >= 3 && reach[0].min(reach[1]) > 0.5;
        let cut = if !wide || d.chance(0.8) { 2.1 } else { d.of(1.2, 1.9) };
        Probing { count, reach, jitter, cut, error, correlated: wild && d.chance(0.3) }
    }

    fn well(&self) -> bool {
        self.count[0].min(self.count[1]) >= 3
            && self.reach[0].min(self.reach[1]) > 0.9
            && self.jitter < 0.05
            && self.cut > 2.0
    }
}

/// The lean of the least-squares plane in um over a mm.
fn lean(points: &[V3]) -> V2 {
    let n = points.len() as f64;
    let m = [0, 1, 2].map(|k| points.iter().map(|p| p[k]).sum::<f64>() / n);
    let s = |i: usize, j: usize| points.iter().map(|p| (p[i] - m[i]) * (p[j] - m[j])).sum::<f64>();
    let det = s(0, 0) * s(1, 1) - s(0, 1) * s(0, 1);
    [(s(0, 2) * s(1, 1) - s(1, 2) * s(0, 1)) / det, (s(1, 2) * s(0, 0) - s(0, 2) * s(0, 1)) / det]
}

fn spread(values: impl Iterator<Item = f64>) -> f64 {
    let (l, h) = values.fold((f64::INFINITY, f64::NEG_INFINITY), |(l, h), v| (l.min(v), h.max(v)));
    h - l
}

fn dot(a: V3, b: V3) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn cross(a: V3, b: V3) -> V3 {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}

fn unit(a: V3) -> V3 {
    a.map(|x| x / dot(a, a).sqrt())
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

/// How a face stands: where its length, its width and what is out of it point to.
#[derive(Debug, Clone, Copy)]
struct Stand {
    along: V3,
    across: V3,
    out: V3,
    /// The angle to the datum, and the direction in the datum that the face goes down along.
    angle: f64,
    aside: V3,
}

impl Stand {
    fn at(turn: f64, angle: f64) -> Stand {
        let (aside, along) = ([turn.cos(), turn.sin(), 0.0], [-turn.sin(), turn.cos(), 0.0]);
        let (s, c) = angle.sin_cos();
        let across = [aside[0] * c, aside[1] * c, -s];
        Stand { along, across, out: [aside[0] * s, aside[1] * s, c], angle, aside }
    }

    /// Points in metres.
    fn points(&self, points: &[V3]) -> Vec<V3> {
        let one = |p: &V3| {
            [0, 1, 2].map(|k| {
                let up = if k == 2 { 60.0 * MM } else { 0.0 };
                up + p[0] * MM * self.along[k] + p[1] * MM * self.across[k] + p[2] * UM * self.out[k]
            })
        };
        points.iter().map(one).collect()
    }

    /// The direction of the zone when the datum leans like this, turned about it by so many tenths of a
    /// milliradian.
    fn zone(&self, datum: V2, turned: f64) -> V3 {
        let n = unit([-datum[0] * 1e-3, -datum[1] * 1e-3, 1.0]);
        let k = unit(cross(n, self.aside));
        let h = cross(k, n);
        let (s, c) = (turned * 1e-4).sin_cos();
        [0, 1, 2].map(|i| self.angle.cos() * n[i] + self.angle.sin() * (c * h[i] + s * k[i]))
    }

    /// What a height, a mm along and a mm across count for in that direction, in um.
    fn counts(&self, z: V3) -> V3 {
        [dot(self.out, z), 1e3 * dot(self.along, z), 1e3 * dot(self.across, z)]
    }

    /// How narrow the zone of the whole face can be with such a datum: no turn has a smaller one than
    /// the first, and one has the second.
    fn truth(&self, face: &Plate, datum: V2) -> (f64, f64) {
        if self.angle == 0.0 {
            let w = face.width(self.counts(self.zone(datum, 0.0)));
            return (w, w);
        }
        // Near one turn the direction changes by the same amount for each step, so that turn is looked for
        // again from the one that was found.
        let (mut turn, mut z) = (0.0, self.near(face, datum, 0.0));
        for _ in 0..20 {
            let more = z.at[0];
            turn += more;
            z = self.near(face, datum, turn);
            if more.abs() < 1e-3 {
                break;
            }
        }
        (z.low, z.high)
    }

    /// The narrowest zone with a direction that changes from that turn on by the same amount for each step.
    fn near(&self, face: &Plate, datum: V2, turn: f64) -> Zone {
        let from = self.counts(self.zone(datum, turn));
        let step = self.counts([0, 1, 2].map(|i| self.zone(datum, turn + 0.5)[i] - self.zone(datum, turn - 0.5)[i]));
        let row = |p: V2, h: f64| {
            let of = |k: V3| k[0] * h + k[1] * p[0] + k[2] * p[1];
            (of(from), vec![-of(step)])
        };
        let start = [[0.7, 0.6], [-0.8, 0.1], [0.3, -0.7]]
            .map(|[x, y]| row([x * face.size[0] / 2.0, y * face.size[1] / 2.0], face.at(x, y)));
        let k = |a: f64| [0, 1, 2].map(|i| from[i] + a * step[i]);
        zone(start.to_vec(), &|a| face.ends(k(a[0]), &row))
    }

    /// The same of the points alone, with the lean of the datum that they show.
    fn seen(&self, points: &[V3], datum: V2) -> f64 {
        let along = |z: V3| {
            let k = self.counts(z);
            spread(points.iter().map(|p| k[0] * p[2] + k[1] * p[0] + k[2] * p[1]))
        };
        if self.angle == 0.0 {
            return along(self.zone(datum, 0.0));
        }
        let best = least([0.0; 2], 8.0, |a| along(self.zone(datum, a[0])) + 1e-3 * a[1].abs());
        along(self.zone(datum, best[0]))
    }
}

// ------------------------------------------------------------------ cylinders

/// A cylinder; everything that changes along it does so by the second degree over -1 to 1.
#[derive(Debug, Clone)]
struct Bore {
    radius: f64,
    length: f64,
    /// Taper and barrel, in um of the radius.
    mean: [f64; 3],
    /// Where the middle of a section is, in um.
    middle: [[f64; 3]; 2],
    /// Waves about that middle: how many in a turn, and what goes with the cosine and the sine.
    waves: Vec<(f64, [f64; 3], [f64; 3])>,
    dent: [f64; 4],
}

fn curve(c: [f64; 3], z: f64) -> f64 {
    c[0] + z * (c[1] + z * c[2])
}

impl Bore {
    fn some(d: &mut Dice, wild: bool) -> Bore {
        let amount = [0.5, 2.0, 8.0, 30.0][d.whole(0, 3)];
        let mut c = |by: f64| if d.chance(0.6) { 0.0 } else { d.of(-amount, amount) * by };
        let mean = [0.0, c(1.0), c(1.0)];
        let middle = [[c(1.0), c(1.0), c(1.0)], [0.0, c(1.0), c(1.0)]];
        let mut waves = Vec::new();
        for n in 2..=5 {
            waves.push((f64::from(n), [c(0.5), c(0.5), c(0.5)], [c(0.5), c(0.5), c(0.5)]));
        }
        waves.retain(|w| w.1 != [0.0; 3] || w.2 != [0.0; 3]);
        // Round everywhere and steep: only the heights of the points make it look out of round.
        let mean = if d.chance(0.15) {
            waves.clear();
            [0.0, d.of(-30.0, 30.0), d.of(-10.0, 10.0)]
        } else {
            mean
        };
        let mut dent = [0.0; 4];
        if wild {
            match d.whole(0, 2) {
                0 => waves.push((d.whole(6, 24) as f64, [d.of(0.0, 10.0), 0.0, 0.0], [0.0; 3])),
                1 => dent = [d.of(0.0, TAU), d.of(-1.0, 1.0), d.of(0.05, 0.5), d.of(-15.0, 15.0)],
                _ => {}
            }
        }
        let (radius, length) = (d.one(&[1.0, 4.0, 10.0, 60.0]), d.of(5.0, 150.0));
        Bore { radius, length, mean, middle, waves, dent }
    }

    /// The radius about the middle of the section, less the nominal one.
    fn at(&self, a: f64, z: f64) -> f64 {
        let mut r = curve(self.mean, z);
        r +=
            self.waves.iter().map(|(n, c, s)| curve(*c, z) * (n * a).cos() + curve(*s, z) * (n * a).sin()).sum::<f64>();
        let [at, high, w, deep] = self.dent;
        if deep == 0.0 {
            return r;
        }
        let around = (a - at).sin().powi(2) + if (a - at).cos() < 0.0 { 9.0 } else { 0.0 };
        r + deep * (-(around + (z - high).powi(2)) / (w * w)).exp()
    }

    fn fault(&self) -> &'static str {
        match (self.dent[3] != 0.0, self.waves.iter().any(|w| w.0 > 5.0)) {
            (true, _) => FAULTS[0],
            (_, true) => FAULTS[1],
            _ => FAULTS[4],
        }
    }

    /// How far the points of a measurement are from the best cylinder with waves up to five, each with
    /// taper and barrel.
    fn rest(&self, points: &[V3]) -> f64 {
        let row = |p: &V3| {
            let (a, z) = (p[1].atan2(p[0]), 2.0 * p[2] / self.length);
            let around = (0..=5).flat_map(|n| {
                let turn = f64::from(n) * a;
                if n == 0 {
                    vec![1.0]
                } else {
                    vec![turn.cos(), turn.sin()]
                }
            });
            ((p[0].hypot(p[1]) - self.radius) * 1e3, around.flat_map(|c| [c, c * z, c * z * z]).collect())
        };
        rest(&points.iter().map(row).collect::<Vec<_>>())
    }

    /// Everything over an angle and a height.
    fn top(&self, f: &dyn Fn(f64, f64) -> f64) -> (V2, f64) {
        // Six places for each wave, and the best of them is looked at closely.
        let most = self.waves.iter().map(|w| w.0).fold(2.0, f64::max) as usize;
        let more = [[self.dent[1], self.dent[0]]];
        top(f, [[-1.0, 1.0], [0.0, TAU]], [9, 6 * most.max(5) + 1], true, &more)
    }

    /// A point `[x, y, z]` in mm.
    fn point(&self, a: f64, z: f64, error: f64) -> V3 {
        let r = self.radius + (self.at(a, z) + error) * 1e-3;
        let m = self.middle.map(|c| curve(c, z) * 1e-3);
        [m[0] + r * a.cos(), m[1] + r * a.sin(), z * self.length / 2.0]
    }

    /// The distance from an axis less the nominal radius, in um. The axis is where it is at the middle
    /// and by how much more at the end, in um.
    fn from(&self, axis: &[f64], p: V3) -> f64 {
        let o = [axis[0] * 1e-3, axis[1] * 1e-3, 0.0];
        let e = unit([axis[2] * 1e-3, axis[3] * 1e-3, self.length / 2.0]);
        let c = cross([p[0] - o[0], p[1] - o[1], p[2]], e);
        (dot(c, c).sqrt() - self.radius) * 1e3
    }

    /// The least and the greatest of that over the whole.
    fn about(&self, axis: &[f64]) -> (f64, f64) {
        let of = |sign: f64| self.top(&|z, a| sign * self.from(axis, self.point(a, z, 0.0))).1;
        (-of(-1.0), of(1.0))
    }

    /// The least and the greatest distance of two opposite points, less the nominal diameter.
    fn sizes(&self) -> (f64, f64) {
        let of = |sign: f64| self.top(&|z, a| sign * (self.at(a, z) + self.at(a + PI, z))).1;
        (-of(-1.0), of(1.0))
    }

    /// The narrowest zone between two cylinders with one axis.
    fn cylindricity(&self) -> Zone {
        let mut axis = vec![0.0; 4];
        let mut out = None;
        // The distance from an axis is not quite linear in where it is.
        for _ in 0..3 {
            let row = |a: f64, z: f64| self.row(&axis, self.point(a, z, 0.0));
            let start = [(0.0, -1.0), (2.2, -1.0), (4.1, -0.9), (1.0, 1.0), (3.2, 1.0), (5.3, 0.9)];
            let found = zone(start.map(|(a, z)| row(a, z)).to_vec(), &|x| {
                let of = |sign: f64| {
                    self.top(&|z, a| {
                        let (f, g) = row(a, z);
                        sign * (f - g.iter().zip(x).map(|(g, x)| g * x).sum::<f64>())
                    })
                    .0
                };
                [1.0, -1.0].map(of).map(|p| row(p[1], p[0]))
            });
            axis.iter_mut().zip(&found.at).for_each(|(a, b)| *a += b);
            out = Some(found);
        }
        Zone { at: axis, ..out.unwrap() }
    }

    /// The roundness at one height: the narrowest zone between two circles.
    fn round_at(&self, z: f64) -> Zone {
        let row = |a: f64| (self.at(a, z), vec![a.cos(), a.sin()]);
        let most = self.waves.iter().map(|w| w.0).fold(2.0, f64::max) as usize;
        let n = [1, 6 * most.max(4) + 1];
        zone([0.1, 1.7, 3.0, 4.5].map(row).to_vec(), &|x| {
            let of = |sign: f64| {
                let f = |_: f64, a: f64| sign * (self.at(a, z) - x[0] * a.cos() - x[1] * a.sin());
                top(&f, [[z, z], [0.0, TAU]], n, true, &[[z, self.dent[0]]]).0[1]
            };
            [1.0, -1.0].map(|s| row(of(s)))
        })
    }

    /// Where the sections are the most out of round, near enough: about their middles.
    fn worst_height(&self) -> f64 {
        let steps = 48;
        let wide = |z: f64| spread((0..steps).map(|i| TAU * f64::from(i) / f64::from(steps)).map(|a| self.at(a, z)));
        let all = (-6..=6).map(|i| f64::from(i) / 6.0).chain([self.dent[1]]);
        all.max_by(|a, b| wide(*a).total_cmp(&wide(*b))).unwrap()
    }

    /// Sections of places `[a, z]` with their points in mm.
    fn probed(&self, d: &mut Dice, error: f64, wild: bool) -> (Vec<Vec<V3>>, bool) {
        let n = if d.chance(0.06) { 360 } else { d.one(&[8, 12, 16, 24, 36, 72]) };
        let count = if d.chance(0.6) { 3 } else { d.whole(2, 7) };
        let reach = if d.chance(0.85) { d.of(0.8, 1.0) } else { d.of(0.1, 1.0) };
        let slip = d.of(-1.0, 1.0) * (1.0 - reach);
        let around = if d.chance(0.9) { TAU } else { d.of(1.0, TAU) };
        let jitter = if d.chance(0.6) { 0.0 } else { d.of(0.0, 0.3) };
        // Points of one section that are not at one height, over this part of the length.
        let rough = if d.chance(0.8) { 0.0 } else { d.of(0.0, 0.05) };
        // Sections that are not square to the axis, by up to so many mm at the wall.
        let tilt = if wild && d.chance(0.3) { d.of(0.0, 0.05 * self.length) } else { 0.0 };
        let mut out = Vec::new();
        for i in 0..count {
            let to = d.of(0.0, TAU);
            let even = 2.0 * i as f64 / (count - 1) as f64 - 1.0;
            let inner = i > 0 && i + 1 < count;
            let z = slip + reach * (even + if inner && d.chance(0.3) { d.of(-0.2, 0.2) } else { 0.0 });
            let from = d.of(0.0, TAU);
            let mut ring = Vec::new();
            for k in 0..n {
                let a = from + (k as f64 + d.of(-jitter, jitter)) * around / n as f64;
                let z = z + tilt / (self.length / 2.0) * (a - to).cos() + d.of(-rough, rough);
                ring.push(self.point(a, z.clamp(-1.0, 1.0), d.of(-error, error)));
            }
            out.push(ring);
        }
        (out, count >= 3 && n >= 16 && rough == 0.0)
    }

    /// The axis from the points: by least squares, or the one with the narrowest zone. With the least and
    /// the greatest distance of a point, and whether no other axis has a narrower zone.
    /// The same, and what it falls by for each number of the axis. With the slope at the axis of the
    /// part in its place, a flat ring gets a zone that is some um wider than the narrowest.
    fn row(&self, axis: &[f64], p: V3) -> Row {
        let o = [axis[0] * 1e-3, axis[1] * 1e-3, 0.0];
        let w = [axis[2] * 1e-3, axis[3] * 1e-3, self.length / 2.0];
        let (e, q) = (unit(w), [p[0] - o[0], p[1] - o[1], p[2]]);
        let t = dot(q, e);
        let n = unit([q[0] - t * e[0], q[1] - t * e[1], q[2] - t * e[2]]);
        let high = t / dot(w, w).sqrt();
        (self.from(axis, p), vec![n[0], n[1], high * n[0], high * n[1]])
    }

    fn axis(&self, points: &[V3], narrowest: bool) -> (Vec<f64>, (f64, f64), bool) {
        let mut axis = vec![0.0; 4];
        let mut sure = false;
        for _ in 0..4 {
            let rows: Vec<Row> = points.iter().map(|p| self.row(&axis, *p)).collect();
            let step = if narrowest {
                let z = zone_of(&rows);
                sure = z.sure();
                z.at
            } else {
                let full = |r: &Row| -> Vec<f64> { r.1.iter().copied().chain([1.0]).collect() };
                let of = |i: usize, j: usize| rows.iter().map(|r| full(r)[i] * full(r)[j]).sum::<f64>();
                let m = (0..5).map(|i| (0..5).map(|j| of(i, j)).collect()).collect();
                let b = (0..5).map(|i| rows.iter().map(|r| full(r)[i] * r.0).sum()).collect();
                solve(m, b).unwrap_or(vec![0.0; 5])
            };
            axis.iter_mut().zip(&step).for_each(|(a, b)| *a += b);
        }
        let off: Vec<f64> = points.iter().map(|p| self.from(&axis, *p)).collect();
        let ends = off.iter().fold((f64::INFINITY, f64::NEG_INFINITY), |(l, h), v| (l.min(*v), h.max(*v)));
        (axis, ends, sure)
    }
}

// ------------------------------------------------------------------ the search

/// What came out for one characteristic.
#[derive(Debug, Clone, Copy)]
struct Tally {
    parts: usize,
    good: usize,
    good_passed: usize,
    /// Good, with a quarter of the tolerance to spare, a small U, and measured all over.
    clear: usize,
    clear_passed: usize,
    bad: usize,
    bad_found: usize,
    /// Outside by no more than U, and passed.
    near: usize,
    false_pass: usize,
    false_fail: usize,
    /// Parts that passed with a limit just below what is true, or failed with one just above.
    sharp_pass: usize,
    sharp_fail: usize,
    /// For each fault the bad parts, those that passed, and those of them of which the points show by
    /// more than the error of a point that the part does not keep to the assumptions.
    faults: [[usize; 3]; 5],
    /// All parts that passed, and those of them of which the points show the same.
    passed: [usize; 2],
    /// Bad and good parts that are open only because the points show such a thing by themselves.
    heard: [usize; 2],
    /// The least that the bound was, as a part of what is true, and how far below at the most.
    ratio: f64,
    short: f64,
}

const NONE: Tally = Tally {
    parts: 0,
    good: 0,
    good_passed: 0,
    clear: 0,
    clear_passed: 0,
    bad: 0,
    bad_found: 0,
    near: 0,
    false_pass: 0,
    false_fail: 0,
    sharp_pass: 0,
    sharp_fail: 0,
    faults: [[0; 3]; 5],
    passed: [0; 2],
    heard: [0; 2],
    ratio: f64::INFINITY,
    short: 0.0,
};

/// One part: the proof about it, what is true of it, the limits and U; everything in um.
struct Case {
    proof: Proof,
    /// Surely the part has a size as small as the first and one as great as the second. For a zone 0 and
    /// what it needs whatever the choice of its axis is.
    truth: V2,
    /// And none smaller or greater than these.
    within: V2,
    /// What the range of the proof speaks about, if that is more: the whole about the axis of the check.
    range: V2,
    limits: Limits,
    u: f64,
    /// The error of a point that is stated.
    point: Option<f64>,
    zone: bool,
    /// Whether it was measured all over with a small error.
    well: bool,
    name: String,
    /// What is wrong with the part that the assumptions leave out, and how far its points are from the
    /// best surface that keeps to them.
    fault: &'static str,
    rest: f64,
}

/// The kinds of [`Case::fault`]. What stands first counts where a part has several.
const FAULTS: [&str; 5] = ["dent", "wave", "cubic", "stated too small", "tilted cuts or leaning errors"];

/// The fault of a part from those of its surfaces, and from the part of its size that was stated.
fn fault(of: [&'static str; 2], wrong: f64) -> &'static str {
    let first = FAULTS.iter().find(|f| of.contains(f)).copied().unwrap_or(FAULTS[4]);
    if first == FAULTS[4] && wrong < 1.0 {
        FAULTS[3]
    } else {
        first
    }
}

/// How far `rows` are at the most from the best sum of their numbers by least squares.
fn rest(rows: &[Row]) -> f64 {
    let n = rows[0].1.len();
    let of = |i: usize, j: usize| rows.iter().map(|r| r.1[i] * r.1[j]).sum::<f64>();
    // With fewer rows than numbers some of these are free, and a little weight on each holds them.
    let most = (0..n).map(|i| of(i, i)).fold(0.0, f64::max);
    let m = (0..n).map(|i| (0..n).map(|j| of(i, j) + if i == j { 1e-10 * most } else { 0.0 }).collect()).collect();
    let b = (0..n).map(|i| rows.iter().map(|r| r.1[i] * r.0).sum()).collect();
    let Some(x) = solve(m, b) else { return 0.0 };
    let off = |r: &Row| (r.0 - r.1.iter().zip(&x).map(|(a, b)| a * b).sum::<f64>()).abs();
    rows.iter().map(off).fold(0.0, f64::max)
}

impl Case {
    fn verdict(&self, limits: Limits) -> Verdict {
        self.said(limits).0
    }

    /// The verdict, and why there is none.
    fn said(&self, limits: Limits) -> (Verdict, Vec<&'static str>) {
        let mm = |x: Option<f64>| x.map(|x| x * 1e-3);
        judged(
            &self.proof,
            (mm(limits.0), mm(limits.1)),
            self.u * 1e-3,
            true,
            Some(self.point.unwrap_or(self.u / 2.0) * 1e-3),
        )
    }

    /// What the bounds grow with.
    fn error(&self) -> f64 {
        self.point.map_or(self.u, |e| self.u.max(2.0 * e))
    }
}

impl Tally {
    fn take(&mut self, c: &Case, name: &str) {
        self.parts += 1;
        // Without the word of a person that no point was moved, nothing about any part is decided.
        for limits in [(None, Some(c.truth[1] * 2.0 + 1.0)), (None, Some(c.truth[0] / 2.0))] {
            assert_eq!(raw(&c.proof, limits, c.u * 1e-3, true, Some(0.0)).0, Verdict::Open, "{name}");
        }
        let say = |n: &mut usize, what: &str, by: f64| {
            *n += 1;
            if *n <= 2 {
                println!("{name}: {what} by {by:.4} um: {}", c.name.chars().take(700).collect::<String>());
            }
        };
        // A zone is kept with U to spare. A size can be outside by U.
        let spare = TINY + if c.zone { 0.0 } else { c.u };
        let below = c.truth[1] - spare;
        if below > 0.0 && c.verdict((None, Some(below))) == Verdict::Conforms {
            say(&mut self.sharp_pass, "FALSE CONFORMS below the greatest value", spare);
        }
        if !c.zone && c.verdict((Some(c.truth[0] + spare), None)) == Verdict::Conforms {
            say(&mut self.sharp_pass, "FALSE CONFORMS above the least value", spare);
        }
        if c.verdict((None, Some(c.within[1] + TINY))) == Verdict::Nonconforms {
            say(&mut self.sharp_fail, "FALSE NONCONFORMS above the greatest value", TINY);
        }
        if !c.zone && c.verdict((Some(c.within[0] - TINY), None)) == Verdict::Nonconforms {
            say(&mut self.sharp_fail, "FALSE NONCONFORMS below the least value", TINY);
        }
        // The bound with the errors of the points, which are up to U.
        if let (Some((l, h)), true) = (c.proof.range(c.error() * UM), c.proof.missing().is_empty()) {
            let (l, h) = (l / UM - c.error(), h / UM + c.error());
            let short = if c.zone { c.range[1] - h } else { (c.range[1] - h).max(l - c.range[0]) };
            if short > self.short.max(TINY) {
                println!(
                    "{name}: a bound {l:.4} to {h:.4} for {:?} with u {} and {:?}: {}",
                    c.range,
                    c.u,
                    c.point,
                    c.name.chars().take(700).collect::<String>()
                );
            }
            self.short = self.short.max(short);
            let middle = if c.zone { 0.0 } else { (c.range[0] + c.range[1]) / 2.0 };
            if c.range[1] - middle > 0.5 {
                self.ratio = self.ratio.min((h - middle) / (c.range[1] - middle));
            }
        }

        let (l, h) = c.limits;
        let (v, why) = c.said(c.limits);
        // Nothing but its points stands against this part.
        let heard = why == ["points_not_smooth"];
        // By how much the worst place is outside: surely, and at the most.
        let outside = |t: V2| l.map_or(f64::NEG_INFINITY, |l| l - t[0]).max(h.map_or(f64::NEG_INFINITY, |h| t[1] - h));
        let (surely, most) = (outside(c.truth), outside(c.within));
        // A best surface by least squares can be further from the points than the nearest one is, so this
        // is a count and no proof.
        let shown = c.rest > c.error() + TINY;
        if v == Verdict::Conforms {
            self.passed[0] += 1;
            self.passed[1] += usize::from(shown);
        }
        // Bad and good parts that would have passed if nobody had asked the points.
        self.heard[0] += usize::from(heard && surely > spare);
        self.heard[1] += usize::from(heard && most <= 0.0);
        if surely > spare {
            let k = FAULTS.iter().position(|f| *f == c.fault).unwrap();
            let one = [true, v == Verdict::Conforms, v == Verdict::Conforms && shown].map(usize::from);
            self.faults[k].iter_mut().zip(one).for_each(|(a, b)| *a += b);
        }
        let width = l.zip(h).map_or(h.unwrap_or(0.0), |(l, h)| h - l);
        if most <= 0.0 {
            self.good += 1;
            self.good_passed += usize::from(v == Verdict::Conforms);
            let clear = c.well && most < -0.25 * width && c.u < 0.1 * width;
            self.clear += usize::from(clear);
            self.clear_passed += usize::from(clear && v == Verdict::Conforms);
            if v == Verdict::Nonconforms && most < -TINY {
                say(&mut self.false_fail, "FALSE NONCONFORMS", -most);
            }
        } else if surely > 0.0 {
            self.bad += 1;
            self.bad_found += usize::from(v == Verdict::Nonconforms);
            if v == Verdict::Conforms {
                // Whoever reads the result reads what it rests on.
                let on = c.proof.judged_on().concat();
                assert!(
                    on.contains("between the") && (on.contains("twist only") || on.contains("barrel only")),
                    "{on}"
                );
                if surely > spare {
                    say(&mut self.false_pass, "FALSE CONFORMS", surely);
                } else {
                    self.near += 1;
                }
            }
        }
    }

    fn add(&mut self, b: &Tally) {
        self.parts += b.parts;
        self.good += b.good;
        self.good_passed += b.good_passed;
        self.clear += b.clear;
        self.clear_passed += b.clear_passed;
        self.bad += b.bad;
        self.bad_found += b.bad_found;
        self.near += b.near;
        self.false_pass += b.false_pass;
        self.false_fail += b.false_fail;
        self.sharp_pass += b.sharp_pass;
        self.sharp_fail += b.sharp_fail;
        let of = |t: &Tally| t.faults.concat().into_iter().chain(t.passed).chain(t.heard).collect::<Vec<_>>();
        let more = of(b);
        self.faults
            .iter_mut()
            .flatten()
            .chain(&mut self.passed)
            .chain(&mut self.heard)
            .zip(more)
            .for_each(|(a, b)| *a += b);
        self.ratio = self.ratio.min(b.ratio);
        self.short = self.short.max(b.short);
    }

    fn line(&self, name: &str) -> String {
        let share = |a: usize, b: usize| if b == 0 { 0.0 } else { 100.0 * a as f64 / b as f64 };
        format!(
            "{name:16} {:6} parts | bound/true at least {:.5}, short by at most {:.4} um | at the limit: false CONFORMS {:4}, false NONCONFORMS {:3} | near it: good {:6}, passed {:4.1} %; clear {:5}, passed {:4.1} %; bad {:6}, found {:4.1} %; by less than U passed {:3}; false CONFORMS {:3}, false NONCONFORMS {:3}",
            self.parts,
            self.ratio,
            self.short,
            self.sharp_pass,
            self.sharp_fail,
            self.good,
            share(self.good_passed, self.good),
            self.clear,
            share(self.clear_passed, self.clear),
            self.bad,
            share(self.bad_found, self.bad),
            self.near,
            self.false_pass,
            self.false_fail,
        )
    }
}

const NAMES: [&str; 8] =
    ["flatness", "parallelism", "thickness", "diameter", "roundness", "cylindricity", "perpendicularity", "angularity"];

fn case(d: &mut Dice, kind: usize, wild: bool) -> Case {
    // Often without errors and with next to no U, so that nothing hides what is wrong with the bound.
    let u = d.one(&[0.01, 0.01, 0.5, 1.0, 2.0, 4.0]);
    let error = if d.chance(0.3) { 0.0 } else { d.of(0.0, u / 2.0) };
    // The error of a point is stated where the value is a mean, and then it can be greater than U.
    let (error, point) = if kind == 2 || kind == 3 || d.chance(0.2) {
        let e = error * d.one(&[1.0, 1.0, 5.0]);
        (e, Some(e))
    } else {
        (error, None)
    };
    let wrong = if wild && d.chance(0.2) { d.of(0.5, 1.0) } else { 1.0 };
    let pose = posed(d);
    // Limits near what is true, so that every part is near the edge.
    let near = [d.of(0.3, 1.2), d.of(1.0, 4.0), d.of(2.0, 20.0)][d.whole(0, 2)];
    let size = |d: &mut Dice| [d.of(20.0, 100.0), d.of(10.0, 60.0)];
    let place = |p: Vec<V3>| -> Vec<V3> { p.into_iter().map(&pose).collect() };
    let zone_limit = |truth: f64| (None, Some((near * truth).max(0.1)));
    match kind {
        0 => {
            let size = size(d);
            let (part, how) = (Plate::some(d, size, wild), Probing::some(d, error, wild));
            let part = part.less(part.lean());
            let p = part.probed(d, &how);
            let rows: Vec<Row> = p.iter().map(|p| (p[2], vec![p[0], p[1]])).collect();
            let seen = zone_of(&rows);
            let (value, least) = (seen.high * UM, seen.sure() && d.chance(0.5));
            let q = place(metres(&p, 0.0));
            let proof = conform::flatness(&face("the face", &q, part.stated(wrong)), value, least);
            let truth = part.flatness();
            // The plane of the check is that of least squares through the points.
            let seen = lean(&p);
            // A width square to a plane that leans by so many um over a mm.
            let square = |a: V2| 1.0 / (1.0 + 1e-6 * (a[0] * a[0] + a[1] * a[1])).sqrt();
            let range = [0.0, part.width([1.0, -seen[0], -seen[1]]) * square(seen)];
            let by = square([truth.at[0], truth.at[1]]);
            let truth = Zone { low: truth.low * by, high: truth.high * by, ..truth };
            let name = format!("{part:?} {p:?}");
            let (fault, rest) = (fault([part.fault(); 2], wrong), part.rest(&p));
            let (truth, within) = ([0.0, truth.low], [0.0, truth.high]);
            Case {
                proof,
                truth,
                within,
                range,
                limits: zone_limit(truth[1]),
                u,
                point,
                zone: true,
                well: how.well(),
                name,
                fault,
                rest,
            }
        }
        1 | 6 | 7 => {
            let angle = [0.0, FRAC_PI_2, d.of(0.05, 1.5)][kind.saturating_sub(5)];
            let (a, b) = (size(d), size(d));
            let (part, how) = (Plate::some(d, a, wild), Probing::some(d, error, wild));
            let (datum, how_d) = (Plate::some(d, b, wild), Probing::some(d, error, wild));
            let (p, q) = (part.probed(d, &how), datum.probed(d, &how_d));
            let stand = Stand::at(d.of(0.0, TAU), angle);
            let (low, high) = stand.truth(&part, datum.lean());
            // The datum is the plane of least squares, or the table that the part lies on.
            let (mut truth, mut within) = (low, high);
            if d.chance(0.05) {
                let (l, h) = stand.truth(&part, datum.table());
                (truth, within) = (truth.max(l), within.min(h));
            }
            let value = stand.seen(&p, lean(&q)) * UM;
            let (x, y) = (place(stand.points(&p)), place(metres(&q, 0.0)));
            let (feature, base) = (face("the face", &x, part.stated(wrong)), face("datum A", &y, datum.stated(1.0)));
            let proof = conform::orientation(&feature, &base, Orientation { angle, separate: false }, value);
            let name = format!("{angle} {part:?} on {datum:?} {p:?} {q:?}");
            let range = [0.0, truth];
            let well = how.well() && how_d.well();
            let (truth, within) = ([0.0, truth], [0.0, within]);
            let (fault, rest) = (fault([part.fault(), datum.fault()], wrong), part.rest(&p).max(datum.rest(&q)));
            Case { proof, truth, within, range, limits: zone_limit(low), u, point, zone: true, well, name, fault, rest }
        }
        2 => {
            let size = size(d);
            let (low, how) = (Plate::some(d, size, wild), Probing::some(d, error, wild));
            let mut high = Plate { round: low.round, size: low.size, ..Plate::some(d, size, wild) };
            let how_h = Probing::some(d, error, wild);
            // Often the two faces go along with each other.
            if d.chance(0.3) {
                high.degree2 = low.degree2;
            }
            // The thickness is square to the faces, so they do not lean both the same way.
            let (a, b) = (low.lean(), high.lean());
            let both = [0, 1].map(|k| (a[k] + b[k]) / 2.0);
            let (low, high) = (low.less(both), high.less(both));
            let (p, q) = (low.probed(d, &how), high.probed(d, &how_h));
            let gap = |sign: f64| {
                let f = |x: f64, y: f64| sign * (high.at(x, y) - low.at(x, y));
                let more = [low.dent, high.dent].map(|e| [e[0], e[1]]);
                if low.round {
                    let polar = more.map(|[a, b]: V2| [a.hypot(b), b.atan2(a)]);
                    let g = |r: f64, t: f64| f(r * t.cos(), r * t.sin());
                    top(&g, [[0.0, 1.0], [0.0, TAU]], [7, 25], true, &polar).1
                } else {
                    top(&f, [[-1.0, 1.0]; 2], [13, 9], false, &more).1
                }
            };
            let truth = [-gap(-1.0), gap(1.0)];
            let mean = |p: &[V3]| p.iter().map(|p| p[2]).sum::<f64>() / p.len() as f64;
            let value = 20.0 * MM + (mean(&q) - mean(&p)) * UM;
            let (x, y) = (place(metres(&p, 0.0)), place(metres(&q, 20.0)));
            let (a, b) = (face("face a", &x, low.stated(wrong)), face("face b", &y, high.stated(wrong)));
            let proof = conform::between(&a, &b, true, value);
            let name = format!("{low:?} {high:?} {p:?} {q:?}");
            let limits = about(d, truth, near, 20_000.0);
            let truth = truth.map(|t| t + 20_000.0);
            let well = how.well() && how_h.well();
            let (fault, rest) = (fault([low.fault(), high.fault()], wrong), low.rest(&p).max(high.rest(&q)));
            Case { proof, truth, within: truth, range: truth, limits, u, point, zone: false, well, name, fault, rest }
        }
        _ => {
            let part = Bore::some(d, wild);
            let (rings, well) = part.probed(d, error, wild);
            let on = |p: V3| pose(p.map(|x| x * MM));
            let walls: Vec<Vec<V3>> = rings.iter().map(|r| r.iter().map(|p| on(*p)).collect()).collect();
            let all = walls.concat();
            let tube = Tube { length: Some(part.length * wrong * MM), waves: conform::WAVES };
            let heights: Vec<f64> =
                rings.iter().map(|r| r.iter().map(|p| p[2]).sum::<f64>() / r.len() as f64).collect();
            let name = format!("{part:?} {} points a section at {heights:?} mm", rings[0].len());
            let least = d.chance(0.5);
            let (fault, rest) = (fault([part.fault(); 2], wrong), part.rest(&rings.concat()));
            // The axis in space, from its place at the middle to that at the end.
            let laid = |a: &[f64]| {
                let half = part.length / 2.0;
                let (o, e) =
                    (on([a[0] * 1e-3, a[1] * 1e-3, 0.0]), on([(a[0] + a[2]) * 1e-3, (a[1] + a[3]) * 1e-3, half]));
                (o, unit([e[0] - o[0], e[1] - o[1], e[2] - o[2]]))
            };
            if kind == 4 {
                // The value of the worst section, from the best centre, in the plane of the section.
                let of = |r: &Vec<V3>| {
                    let [a, b] = lean(r);
                    let n = unit([-a, -b, 1.0]);
                    let u = unit(cross([0.0, 1.0, 0.0], n));
                    let v = cross(n, u);
                    let m = [0, 1, 2].map(|k| r.iter().map(|p| p[k]).sum::<f64>() / r.len() as f64);
                    let flat: Vec<V2> =
                        r.iter().map(|p| [0, 1, 2].map(|k| p[k] - m[k])).map(|p| [dot(p, u), dot(p, v)]).collect();
                    // From where the middle of the cylinder is, and then to the best centre.
                    let mut c = [-dot([m[0], m[1], 0.0], u), -dot([m[0], m[1], 0.0], v)];
                    let mut wide = (0.0, false);
                    for _ in 0..6 {
                        let row = |p: &V2| {
                            let (x, y) = (p[0] - c[0], p[1] - c[1]);
                            let l = x.hypot(y);
                            ((l - part.radius) * 1e3, vec![x / l, y / l])
                        };
                        let z = zone_of(&flat.iter().map(row).collect::<Vec<_>>());
                        c = [c[0] + z.at[0] * 1e-3, c[1] + z.at[1] * 1e-3];
                        wide = (spread(flat.iter().map(|p| (p[0] - c[0]).hypot(p[1] - c[1]) * 1e3)), z.sure());
                        // Over a short arc the narrowest ring can be a straight strip, with its centre
                        // nowhere. No fit is sure of such a value.
                        if c[0].hypot(c[1]) > 100.0 * part.radius {
                            wide.1 = false;
                            break;
                        }
                    }
                    wide
                };
                let all: Vec<(f64, bool)> = rings.iter().map(of).collect();
                let value = all.iter().map(|v| v.0).fold(0.0, f64::max);
                let sure = all.iter().all(|v| v.1);
                let proof = conform::roundness(&walls, tube, value * UM, sure);
                let zones: Vec<Zone> = heights
                    .iter()
                    .map(|z| 2.0 * z / part.length)
                    .chain([part.worst_height()])
                    .map(|z| part.round_at(z))
                    .collect();
                let of = |f: fn(&Zone) -> f64| [0.0, zones.iter().map(f).fold(0.0, f64::max)];
                let (truth, within) = (of(|z| z.low), of(|z| z.high));
                let limits = zone_limit(truth[1]);
                return Case {
                    proof,
                    truth,
                    within,
                    range: truth,
                    limits,
                    u,
                    point,
                    zone: true,
                    well,
                    name,
                    fault,
                    rest,
                };
            }
            let points = rings.concat();
            let (axis, seen, least) = part.axis(&points, least);
            let range = part.about(&axis);
            let nominal = 2.0 * part.radius * 1e3;
            if kind == 3 {
                let mean = points.iter().map(|p| part.from(&axis, *p)).sum::<f64>() / points.len() as f64;
                let proof = conform::diameter(&all, laid(&axis), tube, (nominal + 2.0 * mean) * UM);
                let (l, h) = part.sizes();
                let limits = about(d, [l, h], near, nominal);
                let range = [nominal + 2.0 * range.0, nominal + 2.0 * range.1];
                let truth = [nominal + l, nominal + h];
                Case { proof, truth, within: truth, range, limits, u, point, zone: false, well, name, fault, rest }
            } else {
                let by = if least { Reference::Least } else { Reference::LeastSquares };
                // The fit of a cylinder proves its zone to be the narrowest only so far.
                let more = if least { d.of(1.0, 1.0 / (1.0 - conform::CYLINDER_GAP)) } else { 1.0 };
                let proof = conform::cylindricity(&all, laid(&axis), tube, (seen.1 - seen.0) * more * UM, by);
                let best = part.cylindricity();
                let (truth, within) = ([0.0, best.low], [0.0, best.high]);
                let range = [0.0, range.1 - range.0];
                Case {
                    proof,
                    truth,
                    within,
                    range,
                    limits: zone_limit(best.low),
                    u,
                    point,
                    zone: true,
                    well,
                    name,
                    fault,
                    rest,
                }
            }
        }
    }
}

/// Two limits, or only one, some way about the true sizes, and both about the same zero.
fn about(d: &mut Dice, [l, h]: V2, near: f64, zero: f64) -> Limits {
    let middle = (l + h) / 2.0 + d.of(-1.0, 1.0) * (h - l) / 4.0;
    let half = (near * (h - l) / 2.0).max(0.1);
    let sides = d.whole(0, 5);
    let low = (sides != 0).then_some(zero + middle - half);
    let high = (sides != 1).then_some(zero + middle + half);
    (low, high)
}

fn search(parts: usize, wild: bool) -> [Tally; 8] {
    // Two sets of parts, each the same in every run. The second is one of a review. Others: FID_SEED=1.
    let mut sum = [NONE; 8];
    let more = std::env::var("FID_SEED").ok().and_then(|n| n.parse::<u64>().ok()).unwrap_or(0);
    for seed in [0x5eed_0000 + (more << 40), 0x1b2d_7700 + (more << 40)] {
        sum.iter_mut().zip(search_of(seed, parts / 2, wild)).for_each(|(a, b)| a.add(&b));
    }
    for (t, name) in sum.iter().zip(NAMES) {
        println!("{}", t.line(name));
    }
    sum
}

fn search_of(seed: u64, parts: usize, wild: bool) -> [Tally; 8] {
    let threads = 4;
    let one = |t: usize| {
        let mut tally = [NONE; 8];
        let mut d = Dice(seed + t as u64 + if wild { 1000 } else { 0 });
        for i in 0..parts / threads {
            let kind = i % 8;
            tally[kind].take(&case(&mut d, kind, wild), NAMES[kind]);
        }
        tally
    };
    let mut sum = [NONE; 8];
    std::thread::scope(|s| {
        let all: Vec<_> = (0..threads).map(|t| s.spawn(move || one(t))).collect();
        for t in all {
            sum.iter_mut().zip(t.join().unwrap()).for_each(|(a, b)| a.add(&b));
        }
    });
    sum
}

/// The truth is right where it is known.
#[test]
fn the_truth_of_shapes_that_are_known() {
    let plate = |degree2, round| Plate {
        size: [100.0, 50.0 + if round { 50.0 } else { 0.0 }],
        round,
        degree2,
        cubic: [0.0; 2],
        wave: (0.0, 0.0),
        dent: [0.0; 4],
    };
    // A bow of 8 um, a twist of 8 um and a lean, which is flat.
    for (degree2, round, flat) in [
        ([0.0, 3.0, 1.0, 8.0, 0.0, 0.0], false, 8.0),
        ([0.0, 0.0, 0.0, 0.0, 4.0, 0.0], false, 8.0),
        ([0.0, 0.0, 0.0, 0.0, 4.0, 0.0], true, 4.0),
        ([0.0, 9.0, -5.0, 0.0, 0.0, 0.0], false, 0.0),
    ] {
        let z = plate(degree2, round).flatness();
        assert!((z.low - flat).abs() < TINY && (z.high - flat).abs() < TINY, "{} {} {flat}", z.low, z.high);
    }
    // A peak between the steps of any grid: 40 um of bow with the top at 1/8.
    let bow = plate([0.0, 10.0, 0.0, -40.0, 0.0, 0.0], false);
    assert!((bow.width([1.0, 0.0, 0.0]) - (40.0 + 10.0 + 10.0 / 16.0)).abs() < 1e-6);
    let bore = |middle, waves| Bore { radius: 10.0, length: 100.0, mean: [0.0; 3], middle, waves, dent: [0.0; 4] };
    // A cylinder with everything at once: no place of a dense grid is outside of what was found.
    let much = Bore {
        radius: 4.0,
        mean: [0.0, 0.0, -2.6],
        ..bore(
            [[-7.3, -7.7, -7.7], [0.0, 1.5, 0.0]],
            vec![
                (2.0, [0.0, 1.1, 0.0], [1.0, 0.0, 0.0]),
                (3.0, [3.1, 0.0, 0.0], [0.0; 3]),
                (4.0, [0.0, 0.0, -2.7], [0.0, 2.1, 0.0]),
                (5.0, [0.0, 2.4, 3.0], [0.0, 0.0, -0.5]),
            ],
        )
    };
    let best = much.cylindricity();
    let (l, h) = much.about(&best.at);
    for (i, j) in (0..=200).flat_map(|i| (0..720).map(move |j| (i, j))) {
        let r = much.from(&best.at, much.point(TAU * f64::from(j) / 720.0, f64::from(i) / 100.0 - 1.0, 0.0));
        assert!(r > l - 1e-6 && r < h + 1e-6, "{r} {l} {h}");
    }
    assert!(best.sure(), "{} {}", best.low, best.high);
    // An oval of 6 um is 6 um out of round, and a bow of 9 um makes 9 um of cylindricity.
    let oval = bore([[0.0; 3]; 2], vec![(2.0, [3.0, 0.0, 0.0], [0.0; 3])]);
    let bent = bore([[0.0, 0.0, 9.0], [0.0; 3]], vec![]);
    for (z, want) in [(oval.round_at(0.3), 6.0), (oval.cylindricity(), 6.0), (bent.cylindricity(), 9.0)] {
        assert!((z.low - want).abs() < 0.01 && (z.high - want).abs() < 0.01, "{} {} {want}", z.low, z.high);
    }
    assert!((oval.sizes().1 - 6.0).abs() < 1e-6 && (bent.sizes().1).abs() < 1e-6);
}

#[test]
fn no_part_within_the_assumptions_gets_a_false_answer() {
    let all = search(parts(24_000), false);
    let count = |k: usize| all.iter().map(|t| t.passed[k]).sum::<usize>();
    println!("within the assumptions: {} parts passed, and the points of {} show a fault", count(0), count(1));
    for (t, name) in all.iter().zip(NAMES) {
        assert_eq!((t.sharp_pass, t.sharp_fail, t.false_pass, t.false_fail), (0, 0, 0, 0), "{name}");
        // The points of such a part never speak against it.
        assert_eq!(t.heard, [0, 0], "{name}");
        // Neither is any bound below what is true of the part.
        assert!(t.short < TINY, "{name}: {t:?}");
        // A proof that nothing ever passes would be worth nothing.
        assert!(5 * t.clear_passed > t.clear && t.bad_found > 0, "{name}: {t:?}");
    }
}

/// More parts, as after any change of the bounds: FID_CONFORM_PARTS=104000.
fn parts(all: usize) -> usize {
    std::env::var("FID_CONFORM_PARTS").ok().and_then(|n| n.parse().ok()).unwrap_or(all)
}

/// Dents, more waves, cubic surfaces, wrong sizes, errors that lean: these passes cannot all be
/// stopped, and here is how many there are. A bad place that was measured stays bad, but where the
/// other face or the datum is not what it looks like, a good face can look bad too.
#[test]
fn parts_beyond_the_assumptions_are_counted() {
    let all = search(parts(24_000) / 2, true);
    let (passed, bad) = all.iter().fold((0, 0), |(p, b), t| (p + t.false_pass, b + t.bad));
    println!("beyond the assumptions: {passed} false CONFORMS among {bad} bad parts");
    let mut sum = NONE;
    all.iter().for_each(|t| sum.add(t));
    for (name, [bad, passed, shown]) in FAULTS.iter().zip(sum.faults) {
        println!("  {name:30} {bad:6} bad parts, {passed:3} passed, {shown:3} of them with points that show it");
    }
    println!("  open only because of what the points show: {} bad and {} good parts", sum.heard[0], sum.heard[1]);
    println!("  of {} parts that passed the points of {} show a fault", sum.passed[0], sum.passed[1]);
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
