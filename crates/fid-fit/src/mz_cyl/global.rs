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
//! `Rc = Q (2 + kappa / h)` makes both corrections shrink in proportion to `h`: they are about
//! `kappa Q h / 2` and `Q h / (2 kappa)`. Any `kappa > 0` is valid, and the one that makes the two
//! bounds about equal is taken. The bound is the smaller of the two, less [`SLACK`] for rounding.
//!
//! # Slabs
//!
//! Any points give a valid bound. Seen across a part of length `L` and diameter `D`, all points
//! have a zone of about `D`, and the bound loses about `L h`, so it takes about `(L / D)^2` caps to
//! prove anything there. The points of a short slab across the part have a zone of the same order
//! and lose only about `D h`. So a cap is first tried on a few slabs ([`slabs`]) and then on `S`.
//!
//! # Search
//!
//! The caps start as the faces of an icosahedron, one of each opposite pair, and are taken
//! smallest bound first. Where `w_S(C)` is below the target (the width to prove less the
//! tolerance), the zone that gives it is measured over all points: if that is below the target too,
//! there is a better cylinder and the search stops, to go on with a lower target once the fit has
//! started again from there; otherwise the points furthest outside join `S`.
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
/// Most caps tested in one fit.
pub const MAX_CAPS: u32 = 1 << 17;
/// Caps after which a bound that is good, and one that is good enough, ends the search. Where points
/// are symmetric, the last fraction up to the target takes many times as long as the rest.
const ENOUGH_CAPS: [u32; 2] = [1 << 12, 1 << 14];
/// Most passes over all points.
pub const MAX_PASSES: u32 = 1 << 11;
/// Most times `S` grows at one cap.
const MAX_ROUNDS: u32 = 16;
/// Rounding allowance of every bound, for each unit of the largest coordinate (at least one unit).
pub const SLACK: f64 = 1e-13;
/// Most work in one fit: for each zone the square of its points, for each pass over all points
/// [`PASS_WORK`] times their number. Some ten seconds.
pub const MAX_WORK: u64 = 1 << 29;
const PASS_WORK: u64 = 2;
/// What the zone of a circle too far away for `vor` can be narrower than the strip, as a fraction of
/// the size. `vor` reaches to about 1e16 sizes, where that is far below the rounding; the allowance
/// is for what rounding could hide there.
const VOR_STRIP: f64 = 1e-9;
/// The chord of 30 degrees.
const NEAR_CHORD: f64 = 0.517_638_090_205_041_5;
/// A cap with its centre outside those 30 degrees is done, once its chord radius is below this (about one degree) and a
/// narrower zone was found at its centre: the proof is about the axes within 29 degrees at least.
const RIM: f64 = 0.02;
/// Furthest axis that counts as one, in sizes of the part.
const MAX_OFFSET: f64 = 8192.0;

const OP: &str = "fit.mz_cyl.global";

/// When a search gives up.
#[derive(Debug, Clone, Copy)]
struct Limits {
    depth: u32,
    caps: u32,
    passes: u32,
    work: u64,
    /// Caps after which each of the bounds that will do ends the search.
    enough_caps: [u32; 2],
}

const LIMITS: Limits =
    Limits { depth: MAX_DEPTH, caps: MAX_CAPS, passes: MAX_PASSES, work: MAX_WORK, enough_caps: ENOUGH_CAPS };

/// What the search found.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Search {
    /// An axis, as a point and a unit direction, with a zone of every point below the target.
    pub better: Option<(V3, V3)>,
    /// No cylinder has a zone narrower than this: the target when the search was finished.
    pub lower: f64,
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

/// The two bounds over a cap of chord radius `h` (module documentation), for axes nearer than `Rc`
/// and further, with `half_length` `T` and `reach` `Q`.
fn bounds(z: &Zone, half_length: f64, reach: f64, h: f64, kappa: f64) -> Result<(f64, f64), FitError> {
    let cos = 1.0 - 0.5 * h * h;
    let shift = half_length * h;
    let cap_radius = reach * (2.0 + kappa / h);
    let near = (z.width - 2.0 * shift) - 0.5 * h * h * ((cap_radius + shift) / cos);
    let m = reach * (kappa / h);
    let far = if m > reach {
        let sagitta = reach * reach / (m + sqrt(m * m - reach * reach)?);
        (z.strip * cos - 2.0 * shift) - sagitta
    } else {
        f64::NEG_INFINITY
    };
    Ok((near, far))
}

/// The lower bound over a cap: the smaller of the two [`bounds`].
fn lower_bound(z: &Zone, half_length: f64, reach: f64, h: f64) -> Result<f64, FitError> {
    if reach.is_nan() || reach <= 0.0 || h * h >= 1.0 {
        return Ok(f64::NEG_INFINITY);
    }
    let z = Zone { width: total_min(z.width, z.strip - VOR_STRIP * reach)?, ..*z };
    // The positive root of `width - kappa a = strip - a / kappa`, with half the distance from the width
    // to the strip: a short `m` has a larger sagitta than `a / kappa`, and has to exceed `reach`.
    let (a, apart) = (0.5 * reach * h, 0.5 * (z.strip - z.width));
    let kappa = total_max(2.0 * h, 2.0 * a / (apart + sqrt(apart * apart + 4.0 * a * a)?))?;
    let (near, far) = bounds(&z, half_length, reach, h, kappa)?;
    Ok(total_min(near, far)? - SLACK * total_max(1.0, reach)?)
}

/// The centre of a cap, and its chord radius.
fn centre_and_chord(t: &[V3; 3]) -> Result<(V3, f64), FitError> {
    let c = unit3([0, 1, 2].map(|j| (t[0][j] + t[1][j]) + t[2][j]))?;
    Ok((c, chord(t, c)?))
}

/// The chord radius of the cap `t` about its centre `c`, with room for the rounding of both.
fn chord(t: &[V3; 3], c: V3) -> Result<f64, FitError> {
    let mut h2 = 0.0_f64;
    for v in t {
        let d = [v[0] - c[0], v[1] - c[1], v[2] - c[2]];
        h2 = total_max(h2, dot(d, d))?;
    }
    Ok(sqrt(h2)? * (1.0 + 1e-12) + 1e-15)
}

/// The points `set` in the plane `(e1, e2)`, half their range along `c` and their largest distance
/// from the origin.
fn project(set: &[V3], c: V3, e1: V3, e2: V3) -> Result<(Vec<V2>, f64, f64), FitError> {
    let mut out = Vec::new();
    out.try_reserve_exact(set.len()).map_err(|_| dom("allocation_failed"))?;
    let (mut lo, mut hi, mut far) = (f64::INFINITY, f64::NEG_INFINITY, 0.0);
    for &q in set {
        out.push([dot(q, e1), dot(q, e2)]);
        lo = total_min(lo, dot(q, c))?;
        hi = total_max(hi, dot(q, c))?;
        far = total_max(far, dot(q, q))?;
    }
    Ok((out, 0.5 * (hi - lo), sqrt(far)?))
}

/// All points, in scaled units.
struct Points<'a> {
    q: &'a [f64],
}

impl Points<'_> {
    fn pick(&self, set: &[u32]) -> Result<Vec<V3>, FitError> {
        let mut out = Vec::new();
        out.try_reserve_exact(set.len()).map_err(|_| dom("allocation_failed"))?;
        for &i in set {
            let i = 3 * i as usize;
            let s = self.q.get(i..i + 3).ok_or(dom("point"))?;
            out.push([s[0], s[1], s[2]]);
        }
        Ok(out)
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
}

/// Adds `more` to the ascending list `set`; whether anything was new.
fn add(set: &mut Vec<u32>, more: &[u32]) -> Result<bool, FitError> {
    let before = set.len();
    set.try_reserve(more.len()).map_err(|_| dom("allocation_failed"))?;
    set.extend_from_slice(more);
    set.sort_unstable();
    set.dedup();
    Ok(set.len() > before)
}

/// Sectors a slab is divided into, over the angle the points cover.
pub(crate) const SLAB_SECTORS: usize = 12;
/// Each slab is this many times as long as the one before.
const SLAB_STEP: f64 = 3.0;
/// A slab needs points in this many sectors, to have a zone from most directions.
const SLAB_LEAST: usize = 4;

/// The points of a slab, measured from a point in their own middle: the reach of a set counts in its
/// bound.
pub(crate) type Slab = Vec<V3>;

fn centred(mut set: Vec<V3>) -> Result<Slab, FitError> {
    for j in 0..3 {
        let (mut lo, mut hi) = (f64::INFINITY, f64::NEG_INFINITY);
        for p in &set {
            lo = total_min(lo, p[j])?;
            hi = total_max(hi, p[j])?;
        }
        for p in &mut set {
            p[j] -= 0.5 * (lo + hi);
        }
    }
    Ok(set)
}

/// Subsets that give a bound across a long part: for each of a few lengths, the points of the slab
/// across the axis with the most sectors of the surface in it, two of each sector (the ends). Every
/// point has its sector (below [`SLAB_SECTORS`]) and its place along the axis; `shortest` is the
/// first length. The choice of the points decides only how good the bounds are.
pub(crate) fn slabs(q: &[f64], sector: &[usize], along: &[f64], shortest: f64) -> Result<Vec<Slab>, FitError> {
    let mut order: Vec<usize> = Vec::new();
    order.try_reserve_exact(along.len()).map_err(|_| dom("allocation_failed"))?;
    order.extend(0..along.len().min(sector.len()));
    order.sort_unstable_by(|&i, &j| along[i].total_cmp(&along[j]).then(i.cmp(&j)));
    let whole = match (order.first(), order.last()) {
        (Some(&i), Some(&j)) => along[j] - along[i],
        _ => 0.0,
    };
    let mut out = Vec::new();
    let mut last = Vec::new();
    let mut length = shortest;
    while length > 0.0 && 2.0 * length <= whole {
        // A window over the points in order, and how many points of it are in each sector.
        let mut count = [0_u32; SLAB_SECTORS];
        let (mut end, mut held, mut best) = (0, 0, (0, 0, 0));
        for (start, &first) in order.iter().enumerate() {
            while let Some(&next) = order.get(end).filter(|&&j| along[j] - along[first] <= length) {
                count[sector[next]] += 1;
                held += usize::from(count[sector[next]] == 1);
                end += 1;
            }
            if held > best.0 {
                best = (held, start, end);
            }
            count[sector[first]] -= 1;
            held -= usize::from(count[sector[first]] == 0);
        }
        if best.0 >= SLAB_LEAST {
            let mut ends = [None::<(usize, usize)>; SLAB_SECTORS];
            for &i in order.get(best.1..best.2).unwrap_or_default() {
                let e = &mut ends[sector[i]];
                *e = Some((e.map_or(i, |e| e.0), i));
            }
            let mut set = Vec::with_capacity(2 * SLAB_SECTORS);
            for (i, j) in ends.into_iter().flatten() {
                for i in [i, j] {
                    set.push(u32::try_from(i).map_err(|_| dom("index"))?);
                }
            }
            add(&mut set, &[])?;
            if set != last {
                out.push(centred(Points { q }.pick(&set)?)?);
                last = set;
            }
        }
        length *= SLAB_STEP;
    }
    Ok(out)
}

/// A search, which keeps what it has proven: it can go on with a lower target after it has found a
/// better cylinder.
#[derive(Debug)]
pub(crate) struct Check {
    limits: Limits,
    /// Only axes within 30 degrees of this unit direction are looked at.
    near: Option<V3>,
    heap: BinaryHeap<Cap>,
    seq: u64,
    /// The lowest target so far: the caps that are done have at least this bound.
    target: f64,
    /// The least bound of the caps given up at the deepest level.
    left: f64,
    work: u64,
    pub caps: u32,
    pub passes: u32,
    pub depth: u32,
}

impl Check {
    pub(crate) fn new() -> Result<Check, FitError> {
        Check::with(LIMITS)
    }

    /// A search among the axes within 30 degrees of a unit direction. Its proof is about those only.
    pub(crate) fn within(near: Option<V3>) -> Result<Check, FitError> {
        Ok(Check { near, ..Check::new()? })
    }

    /// How far the direction `c` is from the ones that are looked at, as a chord; 0 for one of them.
    fn outside(&self, c: V3) -> Result<f64, FitError> {
        let Some(n) = self.near else { return Ok(0.0) };
        let chord = |s: f64| [0, 1, 2].map(|k| c[k] - s * n[k]);
        let (a, b) = (chord(1.0), chord(-1.0));
        total_max(0.0, total_min(sqrt(dot(a, a))?, sqrt(dot(b, b))?)? - NEAR_CHORD).map_err(FitError::from)
    }

    fn with(limits: Limits) -> Result<Check, FitError> {
        let mut check = Check {
            limits,
            near: None,
            heap: BinaryHeap::new(),
            seq: 0,
            target: f64::INFINITY,
            left: f64::INFINITY,
            work: 0,
            caps: 0,
            passes: 0,
            depth: 0,
        };
        for tri in faces()? {
            check.push(f64::NEG_INFINITY, tri, 0);
        }
        Ok(check)
    }

    fn push(&mut self, key: f64, tri: [V3; 3], depth: u32) {
        self.heap.push(Cap { key, seq: self.seq, tri, depth });
        self.seq += 1;
    }

    fn add_work(&mut self, points: usize) {
        self.work = self.work.saturating_add((points as u64).saturating_mul(points as u64));
    }

    /// Looks for a cylinder of all points `q` (`[x, y, z, ..]`, the same in every call) with a zone
    /// narrower than `target`, or than the lowest target of the calls before, with the points `first`
    /// to start from and the subsets of [`slabs`]. A lower bound of `enough`, the second one later,
    /// will do where more takes long. Every cap not ruled out stays for the next call.
    pub(crate) fn run(
        &mut self,
        q: &[f64],
        first: &[u32],
        slabs: &[Slab],
        target: f64,
        enough: [f64; 2],
    ) -> Result<Search, FitError> {
        self.target = total_min(self.target, target)?;
        let target = self.target;
        let pts = Points { q };
        let mut set = Vec::new();
        add(&mut set, first)?;
        let mut out = Search { better: None, lower: target };
        while let Some(Cap { key, tri: t, depth, .. }) = self.heap.pop() {
            // Every other cap left has a bound of at least `key`.
            out.lower = total_min(target, total_min(self.left, key)?)?;
            self.caps = self.caps.saturating_add(1);
            self.depth = self.depth.max(depth);
            let will_do =
                self.limits.enough_caps.iter().zip(enough).any(|(caps, e)| self.caps > *caps && out.lower >= e);
            if will_do || self.caps > self.limits.caps || self.work > self.limits.work {
                self.push(key, t, depth);
                return Ok(out);
            }
            let (c, h) = centre_and_chord(&t)?;
            let outside = self.outside(c)?;
            if outside > h + 1e-12 {
                continue;
            }
            let (e1, e2) = init::basis(c)?;
            // A part cannot have a lower minimum than the whole.
            let mut bound = key;
            for slab in slabs {
                let (flat, half_length, reach) = project(slab, c, e1, e2)?;
                self.add_work(slab.len());
                bound = total_max(bound, lower_bound(&zone(&flat)?, half_length, reach, h)?)?;
                if bound >= target {
                    break;
                }
            }
            if bound >= target {
                continue;
            }
            for _ in 0..MAX_ROUNDS {
                let (flat, half_length, reach) = project(&pts.pick(&set)?, c, e1, e2)?;
                self.add_work(set.len());
                let z = zone(&flat)?;
                bound = total_max(bound, lower_bound(&z, half_length, reach, h)?)?;
                if bound >= target || z.width >= target || matches!(z.kind, Kind::Any) {
                    break;
                }
                self.passes += 1;
                self.work = self.work.saturating_add(PASS_WORK * (q.len() as u64 / 3));
                if self.passes > self.limits.passes {
                    self.push(bound, t, depth);
                    return Ok(out);
                }
                let (width, ends) = pts.measure(z.kind, e1, e2)?;
                if width < target && outside > 0.0 {
                    // One that is not looked for. A part of the cap can still hold others, unless the cap is on the
                    // rim: it would be split again and again there.
                    if h < RIM {
                        bound = target;
                    }
                    break;
                }
                if width < target {
                    // The rest of this cap is still to be searched.
                    self.push(bound, t, depth);
                    // Two planes, or cylinders that are as good as planes, fix no axis.
                    if let Kind::Circle(p) = z.kind {
                        if p[0] * p[0] + p[1] * p[1] <= MAX_OFFSET * MAX_OFFSET {
                            out.better = Some(([0, 1, 2].map(|j| p[0] * e1[j] + p[1] * e2[j]), c));
                        }
                    }
                    return Ok(out);
                }
                if !add(&mut set, &ends)? {
                    break;
                }
            }
            if bound >= target {
                continue;
            }
            if depth >= self.limits.depth {
                // Keep looking for a better one among the other caps.
                self.left = total_min(self.left, bound)?;
                continue;
            }
            let (ab, bc, ca) = (mid(t[0], t[1])?, mid(t[1], t[2])?, mid(t[2], t[0])?);
            self.heap.try_reserve(4).map_err(|_| dom("allocation_failed"))?;
            for tri in [[t[0], ab, ca], [ab, t[1], bc], [ca, bc, t[2]], [ab, bc, ca]] {
                self.push(bound, tri, depth + 1);
            }
        }
        out.lower = total_min(target, self.left)?;
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

    use super::*;

    /// No bound below the target will do.
    const NEVER: [f64; 2] = [f64::INFINITY; 2];

    fn search(q: &[f64], first: &[u32], target: f64, limits: Limits) -> (Check, Search) {
        let mut check = Check::with(limits).unwrap();
        let found = check.run(q, first, &[], target, NEVER).unwrap();
        (check, found)
    }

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
        let set: Vec<V3> = q.chunks_exact(3).map(|x| [x[0], x[1], x[2]]).collect();
        let (e1, e2) = init::basis(d).unwrap();
        let (p, half_length, reach) = project(&set, d, e1, e2).unwrap();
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

    /// The terms of the bound, written again from the module documentation. Random points hardly ever
    /// need a term at its full size, so [`the_bound_holds_in_the_whole_cap`] alone would not notice a
    /// smaller one.
    #[test]
    fn the_bound_has_every_term() {
        let mut g = Rng(21);
        for _ in 0..2000 {
            let [w, more, t, q, h, k] = [0; 6].map(|_| g.next().abs());
            let (strip, q, h) = (w + more, 0.1 + q, 1e-6_f64.powf(h) * 0.6);
            let kappa = h * (1.5 + 1e3 * k);
            let z = Zone { width: w, strip, kind: Kind::Any };
            let (near, far) = bounds(&z, t, q, h, kappa).unwrap();
            let rc = 2.0 * q + kappa * q / h;
            let cos = 1.0 - h.powi(2) / 2.0;
            let expected = w - 2.0 * t * h - h.powi(2) / 2.0 * (rc + t * h) / cos;
            assert!((near - expected).abs() <= 1e-12 * (1.0 + expected.abs()), "{near} {expected}");
            // The sagitta of a chord of half length `q` in a circle of radius `rc - 2 q`.
            let m = rc - 2.0 * q;
            let expected = strip * cos - 2.0 * t * h - q.powi(2) / (m + (m.powi(2) - q.powi(2)).sqrt());
            assert!((far - expected).abs() <= 1e-9, "{far} {expected}");
            assert!(lower_bound(&z, t, q, h).unwrap() < w, "nothing is taken off");
        }
        // The rounding allowance grows with the coordinates. Nothing else is left at this `h`.
        for reach in [0.1, 1.0, 1e3] {
            let z = Zone { width: 0.5, strip: 1e6, kind: Kind::Any };
            let off = 0.5 - lower_bound(&z, 1.0, reach, 1e-20).unwrap();
            assert!((off / (SLACK * f64::max(1.0, reach)) - 1.0).abs() < 0.01, "{reach}: {off:e}");
        }
        let z = Zone { width: 0.5, strip: 1.0, kind: Kind::Any };
        assert_eq!(bounds(&z, 0.0, 1.0, 0.1, 0.1).unwrap().1, f64::NEG_INFINITY);
        assert_eq!(lower_bound(&z, 0.0, 1.0, 1.0).unwrap(), f64::NEG_INFINITY);
    }

    /// What the bound is given: the half range along the direction and the largest distance.
    #[test]
    fn project_measures_range_and_reach() {
        let set = [[3.0, 0.0, 1.0], [0.0, 4.0, -2.0], [1.0, 1.0, 0.5]];
        let (p, half_length, reach) = project(&set, [0.0, 0.0, 1.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]).unwrap();
        assert_eq!((p, half_length), (vec![[3.0, 0.0], [0.0, 4.0], [1.0, 1.0]], 1.5));
        assert!((reach - 20.0_f64.sqrt()).abs() <= 1e-15);
        assert_eq!(centred(set.to_vec()).unwrap(), [[1.5, -2.0, 1.5], [-1.5, 2.0, -1.5], [-0.5, -1.0, 1.0]]);
    }

    /// Every direction or its opposite is in a cap of the start, and every direction of a cap is within
    /// its chord radius.
    #[test]
    fn the_caps_hold_every_direction() {
        let mut g = Rng(5);
        let caps = faces().unwrap();
        let cross = |a: V3, b: V3| [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]];
        let mut furthest = 0.0_f64;
        for _ in 0..4000 {
            let d = g.direction();
            let holds = |t: &[V3; 3], d: V3| {
                let sides = [0, 1, 2].map(|i| dot(cross(t[i], t[(i + 1) % 3]), d));
                let c = dot(cross(t[0], t[1]), t[2]);
                sides.iter().all(|s| s * c >= -1e-15)
            };
            let Some((t, d)) = caps.iter().find_map(|t| {
                let back = d.map(|x| -x);
                if holds(t, d) {
                    Some((t, d))
                } else {
                    holds(t, back).then_some((t, back))
                }
            }) else {
                panic!("{d:?} is in no cap")
            };
            let (c, h) = centre_and_chord(t).unwrap();
            let off = (0..3).map(|j| (d[j] - c[j]).powi(2)).sum::<f64>().sqrt();
            assert!(off <= h, "{off} {h}");
            furthest = furthest.max(off / h);
        }
        assert!(furthest > 0.97, "{furthest}");
    }

    /// No direction of a cap has a zone narrower than the bound of the cap.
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
        let (_, found) = search(&q, &all, 0.01, LIMITS);
        assert!(found.better.is_some());
        q.extend([0.0, 0.0, 0.5, 0.0, 0.5, 0.0, 0.5, 0.0, 0.0]);
        let (_, found) = search(&q, &all, 0.1, LIMITS);
        assert!(found.better.is_none(), "{found:?}");
        assert_eq!(found.lower, 0.1, "{found:?}");
    }

    /// Directions that are not looked at further count with their bound.
    #[test]
    fn caps_given_up_lower_the_bound() {
        let mut g = Rng(3);
        let q = points(&mut g, 3);
        let all: Vec<u32> = (0..q.len() as u32 / 3).collect();
        let (_, deep) = search(&q, &all, 1e-3, LIMITS);
        assert!(deep.better.is_none());
        assert_eq!(deep.lower, 1e-3);
        let (check, shallow) = search(&q, &all, 1e-3, Limits { depth: 2, ..LIMITS });
        assert!(shallow.better.is_none() && check.depth == 2);
        assert!(shallow.lower < 1e-3, "{:e}", shallow.lower);
        // Without a split, the ten faces of the start.
        let (faces_only, _) = search(&q, &all, 1e-3, Limits { depth: 0, ..LIMITS });
        assert_eq!(faces_only.caps, 10);
        // Stopped before its last cap, it has to count the ones given up before.
        let (again, stopped) = search(&q, &all, 1e-3, Limits { depth: 2, caps: check.caps - 1, ..LIMITS });
        assert!(again.caps == check.caps && stopped.lower <= shallow.lower, "{stopped:?} {shallow:?}");
    }

    /// Whatever stops the search, the bound is not the target.
    #[test]
    fn a_search_that_stops_has_not_proven_its_target() {
        // Two plates: the zone is the strip between them, which has no axis.
        let mut g = Rng(9);
        let mut q = Vec::new();
        for i in 0..40 {
            q.extend([g.next(), g.next(), 0.05 * f64::from(i % 2)]);
        }
        let all: Vec<u32> = (0..40).collect();
        let (_, found) = search(&q, &all, 0.06, LIMITS);
        assert!(found.better.is_none() && found.lower <= 0.05, "{found:?}");
        // A tube with a zone of about 0.04, started with six of its points, and a limit of each kind.
        let mut q = Vec::new();
        for _ in 0..200 {
            let (t, r) = (3.2 * g.next(), 0.5 + 0.02 * g.next());
            q.extend([r * t.cos(), r * t.sin(), g.next()]);
        }
        let first = [0, 1, 2, 3, 4, 5];
        for limits in [Limits { passes: 0, ..LIMITS }, Limits { caps: 5, ..LIMITS }, Limits { work: 500, ..LIMITS }] {
            let (_, found) = search(&q, &first, 0.035, limits);
            assert!(found.better.is_none() && found.lower < 0.035, "{limits:?} {found:?}");
        }
        // A bound that will do ends it early, and is the one given.
        let mut check = Check::with(Limits { enough_caps: [20, u32::MAX], ..LIMITS }).unwrap();
        let found = check.run(&q, &first, &[], 0.035, [0.01, 0.0]).unwrap();
        assert!(check.caps > 20 && (0.01..0.0349).contains(&found.lower), "{found:?}");
        // After more caps a lower one will do.
        let mut later = Check::with(Limits { enough_caps: [20, 30], ..LIMITS }).unwrap();
        let found = later.run(&q, &first, &[], 0.035, [0.034, 1e-3]).unwrap();
        assert!(later.caps > 30 && (1e-3..0.034).contains(&found.lower), "{found:?}");
        let (full, found) = search(&q, &first, 0.035, LIMITS);
        assert!(found.lower == 0.035 && full.caps > check.caps, "{found:?}");
    }

    /// What a limit leaves untested is not forgotten by the next call.
    #[test]
    fn a_stopped_search_proves_no_more_when_called_again() {
        let q = points(&mut Rng(32), 3);
        let all: Vec<u32> = (0..q.len() as u32 / 3).collect();
        let (_, found) = search(&q, &all, 0.9, LIMITS);
        let (p, d) = found.better.unwrap();
        let (e1, e2) = init::basis(d).unwrap();
        let (width, _) = Points { q: &q }.measure(Kind::Circle([dot(p, e1), dot(p, e2)]), e1, e2).unwrap();
        // There is a cylinder narrower than the target, which a search of all caps finds.
        for limits in [Limits { caps: 3, ..LIMITS }, Limits { passes: 0, ..LIMITS }, Limits { work: 0, ..LIMITS }] {
            let mut check = Check::with(limits).unwrap();
            for _ in 0..100 {
                let found = check.run(&q, &all, &[], 0.9, NEVER).unwrap();
                assert!(found.better.is_some() || found.lower <= width, "{width:e} {found:?}");
            }
        }
    }

    /// Nor are the directions that an earlier call gave up at the deepest level.
    #[test]
    fn caps_given_up_count_in_the_next_call() {
        let q = points(&mut Rng(3), 3);
        let all: Vec<u32> = (0..q.len() as u32 / 3).collect();
        let mut check = Check::with(Limits { depth: 2, ..LIMITS }).unwrap();
        let found = check.run(&q, &all, &[], 1e-3, NEVER).unwrap();
        assert!(found.better.is_none() && found.lower < 1e-3 && check.heap.is_empty(), "{found:?}");
        // No cap is left to search, and the next call has still proven no more.
        assert_eq!(check.run(&q, &all, &[], 1e-3, NEVER).unwrap().lower, found.lower);
    }

    /// The zone of two rings far apart grows by the whole of the bound's allowance where the direction
    /// turns from their axis to the middle of a cap, and here the axis is a corner of every cap near it.
    #[test]
    fn an_axis_on_the_corner_of_the_caps_is_found() {
        let d = faces().unwrap()[0][0];
        let (e1, e2) = init::basis(d).unwrap();
        let mut q = Vec::new();
        for i in 0..48 {
            let (t, z) = (f64::from(i % 24) * core::f64::consts::TAU / 24.0, if i < 24 { -1.0 } else { 1.0 });
            q.extend([0, 1, 2].map(|j| 0.05 * (t.cos() * e1[j] + t.sin() * e2[j]) + z * d[j]));
        }
        let all: Vec<u32> = (0..48).collect();
        let (_, found) = search(&q, &all, 1e-3, LIMITS);
        let better = found.better.unwrap().1;
        assert!(dot(better, d).abs() > 1.0 - 1e-6, "{better:?} {d:?}");
    }

    /// A search goes on where it has found a better cylinder, with what it has proven, and proves what
    /// one from the start does.
    #[test]
    fn a_search_goes_on_after_a_better_one() {
        let mut g = Rng(31);
        let (mut resumed, mut alone, mut found_some) = (0, 0, 0);
        for _ in 0..4 {
            let q = points(&mut g, 3);
            let all: Vec<u32> = (0..q.len() as u32 / 3).collect();
            let mut check = Check::with(LIMITS).unwrap();
            let mut target = 0.5;
            let lower = loop {
                let found = check.run(&q, &all, &[], target, NEVER).unwrap();
                let Some((p, d)) = found.better else { break found.lower };
                found_some += 1;
                let (e1, e2) = init::basis(d).unwrap();
                let c = [dot(p, e1), dot(p, e2)];
                let (width, _) = Points { q: &q }.measure(Kind::Circle(c), e1, e2).unwrap();
                assert!(width < target && found.lower <= width, "{width:e} {found:?}");
                target = 0.95 * width;
            };
            assert_eq!(lower, target);
            // A higher target proves no more than the lowest before.
            assert_eq!(check.run(&q, &all, &[], 2.0 * target, NEVER).unwrap().lower, target);
            let (once, found) = search(&q, &all, target, LIMITS);
            assert!(found.better.is_none() && found.lower == target, "{found:?}");
            resumed += check.caps;
            alone += once.caps;
        }
        assert!(found_some >= 4 && resumed < 2 * alone, "{found_some} {resumed} {alone}");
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
            let (_, found) = search(&q, &all, 0.1 / radius, LIMITS);
            assert_eq!(found.better.is_some(), near, "{found:?}");
            assert!(found.lower < 0.1 / radius, "{found:?}");
        }
    }
}
