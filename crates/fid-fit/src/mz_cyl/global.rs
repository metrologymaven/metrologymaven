//! The global check of a minimum-zone cylinder: a branch and bound over every axis direction
//! (module documentation of [`super`], step 4).
//!
//! All quantities are in the centred, scaled units of `contract::Centred`. For a unit direction
//! `D` and a set `S` of points, `w_S(D)` is the narrowest zone of `S` between two coaxial cylinders
//! of direction `D`, or between two parallel planes that contain `D` (cylinders of infinite
//! radius). It is the smaller of the minimum-zone circle (`vor`) and the minimum-width strip
//! (`mz_flat::caliper`) of the points projected along `D`. No cylinder of direction `D` has a zone
//! of all points narrower than `w_S(D)`.
//!
//! # Lower bound over a cap
//!
//! A cap is a spherical triangle of directions with centre `C` and chord radius `h`: the angle
//! `theta` between `C` and any `D` in it has `sin theta <= h` and `1 - cos theta <= h^2 / 2`. Let
//! `T` be half the range of `q . C` over `S`, and `Q` the largest `|q|` in `S`. Take a zone of `S`
//! about an axis of direction `D`, of width `W` and outer radius `R`.
//!
//! 1. **`R <= Rc`.** Turn the axis to `C` about its point `P` for which `(q - P) . C` runs from
//!    `-T` to `T`. With `t` that product, `s` the part of `q - P` across `C` in the plane of the
//!    turn and `v` the part across that plane, the distance from the axis is `|(v, s)|` for `C` and
//!    `|(v, s cos theta - t sin theta)|` for `D`. The second is at most `T h` above the first and at
//!    most `T h + (h^2 / 2) rho` below it, with `rho <= (Rc + T h) / cos theta` the first.
//!    So `W >= w_S(C) - 2 T h - (h^2 / 2) (Rc + T h) / cos theta`.
//! 2. **`R > Rc`.** The axis is further than `Rc - Q` from the origin, so every point is further
//!    than `m = Rc - 2 Q` from the axis, and the points lie in a strip of width `W + g` with
//!    `g = Q^2 / (m + sqrt(m^2 - Q^2))`, the sagitta of a chord of half length `Q`. A strip turned
//!    from `D` to `C` widens to at most `(W + g + 2 T h) / cos theta`.
//!    So `W >= strip_S(C) cos theta - 2 T h - g`.
//!
//! `Rc = Q (2 + kappa / h)` makes both corrections shrink in proportion to `h`; any `kappa > 0` is
//! valid. The bound is the smaller of the two, less [`SLACK`] for rounding.
//!
//! # Search
//!
//! The caps start as the faces of an icosahedron, one of each opposite pair, and are taken
//! smallest bound first. Where `w_S(C)` is below the target (the width to prove less the
//! tolerance), the zone that gives it is measured over all points: if that is below the target too,
//! there is a better cylinder and the search stops; otherwise the points furthest outside join `S`.
//! A cap whose bound is not below the target is done, any other is split into four. When none is
//! left, no cylinder has a zone narrower than the target. When a limit stops the search earlier,
//! none has a zone narrower than the smallest bound of the caps left.

use core::cmp::Ordering;
use std::collections::BinaryHeap;

use fid_num::f::{self, total_max, total_min};
use fid_num::NumError;

use crate::contract::{FitError, V2, V3};
use crate::init;
use crate::mcc_cyl::global::{faces, mid, unit3};
use crate::mz_flat::caliper;
use crate::vor;

/// Deepest split (a face has chord radius about 0.65; level 44 about 4e-14).
pub const MAX_DEPTH: u32 = 44;
/// Most caps tested.
pub const MAX_CAPS: u32 = 1 << 16;
/// Most passes over all points.
pub const MAX_PASSES: u32 = 1 << 11;
/// Most times `S` grows at one cap.
const MAX_ROUNDS: u32 = 16;
/// Rounding allowance of every bound.
pub const SLACK: f64 = 1e-13;
/// `vor` compares zones with an allowance of 1e-8 of the size, which a difference of two distances
/// can use up for a centre further than about 1e7 sizes away. A zone about such a centre is
/// narrower than the strip by less than this fraction of the size.
const VOR_STRIP: f64 = 1e-7;
/// Furthest axis that counts as one, in sizes of the part.
const MAX_OFFSET: f64 = 8192.0;

const OP: &str = "fit.mz_cyl.global";

/// What the search found.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Search {
    /// An axis, as a point and a unit direction, with a zone of every point below the target.
    pub better: Option<(V3, V3)>,
    /// No cylinder has a zone narrower than this: the target when the search was finished.
    pub lower: f64,
    pub caps: u32,
    pub passes: u32,
    pub depth: u32,
}

fn dom(detail: &'static str) -> FitError {
    FitError::Num(NumError::Domain { op: OP, detail })
}

fn sqrt(x: f64) -> Result<f64, FitError> {
    Ok(f::sqrt(x)?)
}

fn dot(a: V3, b: V3) -> f64 {
    (a[0] * b[0] + a[1] * b[1]) + a[2] * b[2]
}

/// A cap waiting for its test, taken smallest bound of its parent first, then in the order made.
#[derive(Debug, Clone, Copy)]
struct Cap {
    key: f64,
    seq: u64,
    tri: [V3; 3],
    depth: u32,
}

impl PartialEq for Cap {
    fn eq(&self, o: &Self) -> bool {
        self.cmp(o) == Ordering::Equal
    }
}

impl Eq for Cap {}

impl PartialOrd for Cap {
    fn partial_cmp(&self, o: &Self) -> Option<Ordering> {
        Some(self.cmp(o))
    }
}

impl Ord for Cap {
    /// Reversed: `BinaryHeap` pops the largest.
    fn cmp(&self, o: &Self) -> Ordering {
        o.key.total_cmp(&self.key).then(o.seq.cmp(&self.seq))
    }
}

/// The distance of `p` from the centre `c`, less the distance `far` of the origin from it. Unlike a
/// difference of two distances it keeps its digits where the centre is far away.
fn past_origin(p: V2, c: V2, far: f64) -> Result<f64, FitError> {
    let (x, y) = (p[0] - c[0], p[1] - c[1]);
    let sum = sqrt(x * x + y * y)? + far;
    let square = (p[0] * p[0] + p[1] * p[1]) - 2.0 * (p[0] * c[0] + p[1] * c[1]);
    Ok(if sum > 0.0 { square / sum } else { 0.0 })
}

/// The narrowest zone of some points in a plane.
#[derive(Debug, Clone, Copy)]
struct Zone {
    width: f64,
    strip: f64,
    kind: Kind,
}

#[derive(Debug, Clone, Copy)]
enum Kind {
    /// Between two circles with this centre.
    Circle(V2),
    /// Between two lines with this unit normal.
    Strip(V2),
    /// Fewer than four distinct points, or all on a line: width 0.
    Any,
}

fn zone(p: &[V2]) -> Result<Zone, FitError> {
    let Some(s) = caliper::min_width(p)? else {
        return Ok(Zone { width: 0.0, strip: 0.0, kind: Kind::Any });
    };
    let c = match vor::mz_circle2d_xy(p) {
        Ok(c) => c.center,
        // Too few distinct points for a circle: 0 is a valid lower bound.
        Err(FitError::TooFewPoints { .. } | FitError::Collinear { .. }) => {
            return Ok(Zone { width: 0.0, strip: s.width, kind: Kind::Any })
        }
        Err(e) => return Err(e),
    };
    // Not the width `vor` gives: that is a difference of two radii.
    let far = sqrt(c[0] * c[0] + c[1] * c[1])?;
    let (mut lo, mut hi) = (f64::INFINITY, f64::NEG_INFINITY);
    for &x in p {
        let d = past_origin(x, c, far)?;
        lo = total_min(lo, d)?;
        hi = total_max(hi, d)?;
    }
    if hi - lo < s.width {
        Ok(Zone { width: hi - lo, strip: s.width, kind: Kind::Circle(c) })
    } else {
        Ok(Zone { width: s.width, strip: s.width, kind: Kind::Strip([-s.dir[1], s.dir[0]]) })
    }
}

/// The lower bound over a cap of chord radius `h` (module documentation), with `half_length` `T`
/// and `reach` `Q`.
fn lower_bound(z: &Zone, half_length: f64, reach: f64, h: f64) -> Result<f64, FitError> {
    let cos = 1.0 - 0.5 * h * h;
    if reach.is_nan() || reach <= 0.0 || cos <= 0.0 {
        return Ok(f64::NEG_INFINITY);
    }
    let kappa = total_min(1.0, total_max(1.0 / 64.0, half_length / (2.0 * reach))?)?;
    let shift = half_length * h;
    let cap_radius = reach * (2.0 + kappa / h);
    // `vor` can leave out a circle so large that its zone is a strip but for `VOR_STRIP`.
    let width = total_min(z.width, z.strip - VOR_STRIP * reach)?;
    let near = (width - 2.0 * shift) - 0.5 * h * h * ((cap_radius + shift) / cos);
    let m = reach * (kappa / h);
    let far = if m > reach {
        let sagitta = reach * reach / (m + sqrt(m * m - reach * reach)?);
        (z.strip * cos - 2.0 * shift) - sagitta
    } else {
        f64::NEG_INFINITY
    };
    Ok(total_min(near, far)? - SLACK)
}

/// All points, and the set `S` of those that give the bounds.
struct Points<'a> {
    q: &'a [f64],
    /// Ascending.
    set: Vec<u32>,
}

impl Points<'_> {
    fn at(&self, i: u32) -> Result<V3, FitError> {
        let i = i as usize;
        let s = self.q.get(3 * i..3 * i + 3).ok_or(dom("point"))?;
        Ok([s[0], s[1], s[2]])
    }

    /// `S` in the plane `(e1, e2)`, half its range along `c` and its largest distance from the
    /// origin.
    fn project(&self, c: V3, e1: V3, e2: V3) -> Result<(Vec<V2>, f64, f64), FitError> {
        let mut out = Vec::new();
        out.try_reserve_exact(self.set.len()).map_err(|_| dom("allocation_failed"))?;
        let (mut lo, mut hi, mut far) = (f64::INFINITY, f64::NEG_INFINITY, 0.0);
        for &i in &self.set {
            let q = self.at(i)?;
            out.push([dot(q, e1), dot(q, e2)]);
            lo = total_min(lo, dot(q, c))?;
            hi = total_max(hi, dot(q, c))?;
            far = total_max(far, dot(q, q))?;
        }
        Ok((out, 0.5 * (hi - lo), sqrt(far)?))
    }

    /// The width over every point of the zone `kind` in the plane `(e1, e2)`, and the lowest and
    /// the highest point of each of eight sectors.
    fn measure(&self, kind: Kind, e1: V3, e2: V3) -> Result<(f64, Vec<u32>), FitError> {
        let far = match kind {
            Kind::Circle(c) => sqrt(c[0] * c[0] + c[1] * c[1])?,
            _ => 0.0,
        };
        let mut low = [(f64::INFINITY, 0_u32); 8];
        let mut high = [(f64::NEG_INFINITY, 0_u32); 8];
        for (i, x) in self.q.chunks_exact(3).enumerate() {
            let i = u32::try_from(i).map_err(|_| dom("index"))?;
            let q = [x[0], x[1], x[2]];
            let p = [dot(q, e1), dot(q, e2)];
            let (value, x, y) = match kind {
                Kind::Circle(c) => (past_origin(p, c, far)?, p[0] - c[0], p[1] - c[1]),
                Kind::Strip(n) => (p[0] * n[0] + p[1] * n[1], p[0], p[1]),
                Kind::Any => return Err(dom("zone")),
            };
            let sector = usize::from(x < 0.0) + 2 * usize::from(y < 0.0) + 4 * usize::from(x.abs() < y.abs());
            let (Some(l), Some(h)) = (low.get_mut(sector), high.get_mut(sector)) else {
                return Err(dom("sector"));
            };
            if value < l.0 {
                *l = (value, i);
            }
            if value > h.0 {
                *h = (value, i);
            }
        }
        let (mut lo, mut hi) = (f64::INFINITY, f64::NEG_INFINITY);
        let mut ends = Vec::with_capacity(16);
        for (l, h) in low.iter().zip(&high).filter(|(l, _)| l.0.is_finite()) {
            lo = total_min(lo, l.0)?;
            hi = total_max(hi, h.0)?;
            ends.extend([l.1, h.1]);
        }
        Ok((hi - lo, ends))
    }

    fn add(&mut self, more: &[u32]) -> Result<bool, FitError> {
        let before = self.set.len();
        self.set.try_reserve(more.len()).map_err(|_| dom("allocation_failed"))?;
        self.set.extend_from_slice(more);
        self.set.sort_unstable();
        self.set.dedup();
        Ok(self.set.len() > before)
    }
}

/// Searches for a cylinder whose zone of the points `q` is narrower than `target`, with the points
/// `set` to start from.
pub(crate) fn search(q: &[f64], set: &[u32], target: f64) -> Result<Search, FitError> {
    search_to(q, set, target, MAX_DEPTH)
}

fn search_to(q: &[f64], set: &[u32], target: f64, max_depth: u32) -> Result<Search, FitError> {
    let mut pts = Points { q, set: Vec::new() };
    pts.add(set)?;
    let mut out = Search { better: None, lower: target, caps: 0, passes: 0, depth: 0 };
    let mut heap = BinaryHeap::new();
    let mut seq = 0_u64;
    for tri in faces()? {
        heap.push(Cap { key: f64::NEG_INFINITY, seq, tri, depth: 0 });
        seq += 1;
    }
    // The least bound of the caps given up at the deepest level.
    let mut left = f64::INFINITY;
    while let Some(Cap { key, tri: t, depth, .. }) = heap.pop() {
        // Every other cap left has a bound of at least `key`.
        out.lower = total_min(target, total_min(left, key)?)?;
        out.caps += 1;
        out.depth = out.depth.max(depth);
        if out.caps > MAX_CAPS {
            return Ok(out);
        }
        let c = unit3([0, 1, 2].map(|j| (t[0][j] + t[1][j]) + t[2][j]))?;
        let mut h2 = 0.0_f64;
        for v in &t {
            let d = [v[0] - c[0], v[1] - c[1], v[2] - c[2]];
            h2 = total_max(h2, dot(d, d))?;
        }
        // Rounding of the corners and of the centre.
        let h = sqrt(h2)? * (1.0 + 1e-12) + 1e-15;
        let (e1, e2) = init::basis(c)?;
        let mut bound = f64::NEG_INFINITY;
        for _ in 0..MAX_ROUNDS {
            let (flat, half_length, reach) = pts.project(c, e1, e2)?;
            let z = zone(&flat)?;
            bound = lower_bound(&z, half_length, reach, h)?;
            if z.width >= target || matches!(z.kind, Kind::Any) {
                break;
            }
            out.passes += 1;
            if out.passes > MAX_PASSES {
                return Ok(out);
            }
            let (width, ends) = pts.measure(z.kind, e1, e2)?;
            if width < target {
                // Two planes, or cylinders that are as good as planes, fix no axis.
                if let Kind::Circle(p) = z.kind {
                    if p[0] * p[0] + p[1] * p[1] <= MAX_OFFSET * MAX_OFFSET {
                        out.better = Some(([0, 1, 2].map(|j| p[0] * e1[j] + p[1] * e2[j]), c));
                    }
                }
                return Ok(out);
            }
            if !pts.add(&ends)? {
                break;
            }
        }
        // A part cannot have a lower minimum than the whole.
        let bound = total_max(bound, key)?;
        if bound >= target {
            continue;
        }
        if depth >= max_depth {
            // Keep looking for a better one among the other caps.
            left = total_min(left, bound)?;
            continue;
        }
        let (ab, bc, ca) = (mid(t[0], t[1])?, mid(t[1], t[2])?, mid(t[2], t[0])?);
        heap.try_reserve(4).map_err(|_| dom("allocation_failed"))?;
        for tri in [[t[0], ab, ca], [ab, t[1], bc], [ca, bc, t[2]], [ab, bc, ca]] {
            heap.push(Cap { key: bound, seq, tri, depth: depth + 1 });
            seq += 1;
        }
    }
    out.lower = total_min(target, left)?;
    Ok(out)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

    use super::*;

    /// splitmix64, from -1 to 1.
    struct Rng(u64);

    impl Rng {
        fn next(&mut self) -> f64 {
            self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
            let x = (self.0 ^ (self.0 >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
            let x = (x ^ (x >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
            (x ^ (x >> 31)) as f64 / u64::MAX as f64 * 2.0 - 1.0
        }
        fn direction(&mut self) -> V3 {
            loop {
                let v = [self.next(), self.next(), self.next()];
                if (0.01..=1.0).contains(&dot(v, v)) {
                    return unit3(v).unwrap();
                }
            }
        }
    }

    fn zone_along(q: &[f64], d: V3) -> (Zone, f64, f64) {
        let set = (0..q.len() as u32 / 3).collect();
        let (e1, e2) = init::basis(d).unwrap();
        let (p, half_length, reach) = Points { q, set }.project(d, e1, e2).unwrap();
        (zone(&p).unwrap(), half_length, reach)
    }

    /// Points of a few kinds: anywhere, on a rod, on a disc, and on a tube with a form deviation.
    fn points(g: &mut Rng, kind: u32) -> Vec<f64> {
        let n = 6 + (g.next().abs() * 10.0) as usize;
        let (e1, e2, a) = {
            let a = g.direction();
            let (e1, e2) = init::basis(a).unwrap();
            (e1, e2, a)
        };
        let mut q = Vec::new();
        for _ in 0..n {
            let (x, y, z) = match kind {
                0 => (g.next(), g.next(), g.next()),
                1 => (0.02 * g.next(), 0.02 * g.next(), g.next()),
                2 => (g.next(), g.next(), 0.02 * g.next()),
                _ => {
                    let (t, r) = (3.2 * g.next(), 0.5 + 0.02 * g.next());
                    (r * t.cos(), r * t.sin(), g.next())
                }
            };
            q.extend([0, 1, 2].map(|j| x * e1[j] + y * e2[j] + z * a[j]));
        }
        q
    }

    /// No direction of a cap has a zone narrower than the bound of the cap. The tightest case comes
    /// within a tenth of what the bound takes off, so a term that is much too small would show.
    #[test]
    fn the_bound_holds_in_the_whole_cap() {
        let mut g = Rng(7);
        let mut tight = 0.0_f64;
        for round in 0..6000_u32 {
            let q = points(&mut g, round % 4);
            let c = g.direction();
            let h = 0.6 * 0.5_f64.powi((round / 4 % 12) as i32);
            let (z, half_length, reach) = zone_along(&q, c);
            let bound = lower_bound(&z, half_length, reach, h).unwrap();
            let off = z.width - bound;
            for _ in 0..4 {
                // A direction at the chord `h` from `c`.
                let u = g.direction();
                let across = unit3([0, 1, 2].map(|j| u[j] - dot(u, c) * c[j])).unwrap();
                let (cos, sin) = (1.0 - 0.5 * h * h, h * (1.0 - 0.25 * h * h).sqrt());
                let d = [0, 1, 2].map(|j| cos * c[j] + sin * across[j]);
                let w = zone_along(&q, d).0.width;
                assert!(w >= bound, "round {round} h {h:e}: {w:e} below {bound:e}");
                tight = tight.max((z.width - w) / off);
            }
        }
        assert!(tight > 0.5, "{tight}");
    }

    /// A circle about a centre 1e15 away, where a difference of two radii has no digit left.
    #[test]
    fn far_centres_keep_their_digits() {
        let c: V2 = [3e14, -9.5e14];
        let far = (c[0] * c[0] + c[1] * c[1]).sqrt();
        let n = [-c[0] / far, -c[1] / far];
        for p in [[0.3, 0.4], [-0.7, 0.1], [1e-9, 2e-9]] {
            let d = past_origin(p, c, far).unwrap();
            assert!((d - (p[0] * n[0] + p[1] * n[1])).abs() <= 4e-16, "{p:?} {d:e}");
        }
        assert!((past_origin([3.0, 4.0], [0.0, 0.0], 0.0).unwrap() - 5.0).abs() <= 1e-15);
    }

    /// The eight corners of a cube lie on a cylinder, which the search has to find. With the middles of
    /// three faces as well no cylinder comes within a tenth.
    #[test]
    fn search_finds_and_proves() {
        let mut q = Vec::new();
        for i in 0..8_u32 {
            q.extend([i & 1, i >> 1 & 1, i >> 2].map(|b| f64::from(b) - 0.5));
        }
        let all: Vec<u32> = (0..8).collect();
        let found = search(&q, &all, 0.01).unwrap();
        assert!(found.better.is_some());
        q.extend([0.0, 0.0, 0.5, 0.0, 0.5, 0.0, 0.5, 0.0, 0.0]);
        let found = search(&q, &all, 0.1).unwrap();
        assert!(found.better.is_none(), "{found:?}");
        assert_eq!(found.lower, 0.1, "{found:?}");
    }

    /// Directions that are not looked at further count with their bound.
    #[test]
    fn caps_given_up_lower_the_bound() {
        let mut g = Rng(3);
        let q = points(&mut g, 3);
        let all: Vec<u32> = (0..q.len() as u32 / 3).collect();
        let deep = search(&q, &all, 1e-3).unwrap();
        assert!(deep.better.is_none());
        assert_eq!(deep.lower, 1e-3);
        let shallow = search_to(&q, &all, 1e-3, 2).unwrap();
        assert!(shallow.better.is_none() && shallow.depth == 2);
        assert!(shallow.lower < 1e-3, "{:e}", shallow.lower);
    }

    /// A circle that is as good as a strip can be missing from what `vor` returns.
    #[test]
    fn a_strip_leaves_room_for_a_large_circle() {
        let z = Zone { width: 0.5, strip: 0.5, kind: Kind::Strip([1.0, 0.0]) };
        assert!(lower_bound(&z, 0.0, 1.0, 1e-12).unwrap() <= 0.5 - VOR_STRIP);
        let z = Zone { width: 0.4, strip: 0.5, kind: Kind::Circle([0.0, 0.0]) };
        assert!(lower_bound(&z, 0.0, 1.0, 1e-12).unwrap() > 0.4 - VOR_STRIP);
    }

    /// A narrow strip of sheet bent to a radius of 5,000 or 500,000 lies on a cylinder; the second
    /// one is too far away to be the axis of a part.
    #[test]
    fn a_far_axis_is_not_a_better_one() {
        for (radius, near) in [(5e3, true), (5e5, false)] {
            let mut q = Vec::new();
            for i in 0..10_u32 {
                let x = f64::from(i / 2) * 0.5 - 1.0;
                q.extend([x, f64::from(i % 2) * 0.02 - 0.01, x * x / (2.0 * radius)]);
            }
            let all: Vec<u32> = (0..10).collect();
            let found = search(&q, &all, 0.1 / radius).unwrap();
            assert_eq!(found.better.is_some(), near, "{found:?}");
            assert!(found.lower < 0.1 / radius, "{found:?}");
        }
    }
}
