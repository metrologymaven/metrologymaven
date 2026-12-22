//! Random sample consensus. Spec node `KRN.OUT.RANSAC`.
//!
//! [`Ransac`] (`filter.outlier.ransac@1.0.0`) fits minimal samples of the points, counts for each how many
//! points lie within a distance of it, and keeps the largest such consensus: every other point is
//! excluded. It suits data of which a large part is something else, where the residuals from a fit to all
//! points say little. Neither the residuals nor the fitted feature are read.
//!
//! # Pinned rules
//!
//! 1. Exactly `iterations` rounds. Round `i` draws from the stream `i` of `fid_num::rng` under the seed, so
//!    a round does not depend on the others. The sample is the first 2 (line), 3 (plane, circle) or 4
//!    (sphere) places of a Fisher-Yates shuffle of the point indices.
//! 2. The sample is solved by its formula: the line or the plane through the points, the circle through
//!    three, the sphere through four (a 3 by 3 system). A sample whose points are (nearly) one place, on
//!    one line or in one plane, by [`FLAT`] of its size, has no consensus and is skipped.
//! 3. A point agrees when its distance from the solution is at most `threshold_m`: for a circle in space
//!    the distance from the curve, for a line and a circle in a plane that in the projection plane.
//! 4. The round with the most agreeing points wins; of equal ones that with the smaller
//!    `red::sum_sq` of their distances; of equal ones the first.
//! 5. No round with `min_inliers` agreeing points, or every sample skipped, is
//!    [`PolicyError::NoConsensus`].
//!
//! The answer depends on the seed, and with the same seed it is the same on every machine: no FMA, one
//! thread, `fid_num` roots and reductions.

use fid_fit::contract::{FitError, FitParams, FittedFeature, PointsView, Primitive, V3};
use fid_fit::ls_lin::projection_frame;
use fid_num::la::{lstsq, LaError, Mat};
use fid_num::rng::{Address, Cursor};
use fid_num::{f, red, NumError};

use crate::policy::{ExclusionMask, OutlierPolicy, PolicyError, PolicyMethod};

/// The semantic version of the method.
pub const VERSION: (u32, u32, u32) = (1, 0, 0);
/// Part of the size of a sample below which it is flat (rule 2) [unverified].
pub const FLAT: f64 = 1e-9;

/// Most distances of one run, rounds times points: about a minute. More is refused
/// (`iterations`, `too_much_work`).
pub const MAX_WORK: u64 = 10_000_000_000;

/// What [`Ransac`] can look for.
pub const TARGETS: [Primitive; 6] =
    [Primitive::Line2, Primitive::Line3, Primitive::Plane, Primitive::Circle2, Primitive::Circle3, Primitive::Sphere];

/// The consensus method for one primitive.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Ransac {
    threshold: f64,
    iterations: u32,
    min_inliers: u32,
    seed: u64,
    target: Primitive,
    frame: (V3, V3, V3),
}

/// A solved sample.
enum Model {
    Line { p: V3, d: V3 },
    Plane { p: V3, n: V3 },
    Circle { c: V3, n: V3, r: f64 },
    Sphere { c: V3, r: f64 },
}

fn sub(a: V3, b: V3) -> V3 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn cross(a: V3, b: V3) -> V3 {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}

fn dot(a: V3, b: V3) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

/// `a` over its length; `None` when that is at most `least`.
fn unit(a: V3, least: f64) -> Result<Option<V3>, NumError> {
    let n = red::norm2(&a)?;
    Ok((n > least).then(|| [a[0] / n, a[1] / n, a[2] / n]))
}

fn wrong(field: &'static str, reason: &'static str) -> PolicyError {
    PolicyError::InvalidParameter { field, reason }
}

impl Ransac {
    /// The method for the parameters of `policy` (which must be [`OutlierPolicy::Ransac`]) and a fit of
    /// `target` with `params`, whose projection plane it uses for a line and a circle in a plane.
    pub fn new(policy: OutlierPolicy, target: Primitive, params: &FitParams) -> Result<Ransac, PolicyError> {
        policy.validate_fields()?;
        let OutlierPolicy::Ransac { threshold_m, iterations, min_inliers, seed } = policy else {
            return Err(wrong("policy", "method_mismatch"));
        };
        if !TARGETS.contains(&target) {
            return Err(wrong("target", "unsupported"));
        }
        let frame = projection_frame(params).map_err(|e| match e {
            FitError::Num(e) => PolicyError::Num(e),
            _ => wrong("projection_plane", "invalid"),
        })?;
        Ok(Ransac { threshold: threshold_m, iterations, min_inliers, seed, target, frame })
    }

    fn sample_size(&self) -> usize {
        match self.target {
            Primitive::Line2 | Primitive::Line3 => 2,
            Primitive::Sphere => 4,
            _ => 3,
        }
    }

    /// Rule 1: distinct indices, by the places that the shuffle has exchanged.
    fn draw(&self, round: u32, n: usize) -> Result<Vec<usize>, NumError> {
        let mut cursor = Cursor::new(Address { seed: self.seed, stream: u64::from(round) }, 0);
        let mut moved: Vec<(usize, usize)> = Vec::new();
        let mut out = Vec::new();
        for k in 0..self.sample_size() {
            let j = k + cursor.below((n - k) as u64)? as usize;
            let at = |i: usize| moved.iter().rev().find(|(from, _)| *from == i).map_or(i, |(_, to)| *to);
            let (here, there) = (at(k), at(j));
            out.push(there);
            moved.push((j, here));
        }
        Ok(out)
    }

    /// Rule 2.
    fn solve(&self, s: &[V3]) -> Result<Option<Model>, NumError> {
        let mut size = 0.0;
        for x in s.iter().skip(1) {
            size = f::total_max(size, red::norm2(&sub(*x, s[0]))?)?;
        }
        if size <= 0.0 {
            return Ok(None);
        }
        match *s {
            [a, b] => Ok(unit(sub(b, a), 0.0)?.map(|d| Model::Line { p: a, d })),
            [a, b, c] => {
                let (u, v) = (sub(b, a), sub(c, a));
                let w = cross(u, v);
                let Some(n) = unit(w, FLAT * size * size)? else { return Ok(None) };
                if self.target == Primitive::Plane {
                    return Ok(Some(Model::Plane { p: a, n }));
                }
                // The centre from `a`: (|u|^2 v - |v|^2 u) x w / (2 |w|^2).
                let (uu, vv) = (dot(u, u), dot(v, v));
                let t = cross([uu * v[0] - vv * u[0], uu * v[1] - vv * u[1], uu * v[2] - vv * u[2]], w);
                let k = 2.0 * dot(w, w);
                let o = [t[0] / k, t[1] / k, t[2] / k];
                let c = [a[0] + o[0], a[1] + o[1], a[2] + o[2]];
                Ok(Some(Model::Circle { c, n, r: red::norm2(&o)? }))
            }
            [a, b, c, d] => {
                let rows = [sub(b, a), sub(c, a), sub(d, a)].map(|x| [x[0] / size, x[1] / size, x[2] / size]);
                let rhs = rows.map(|x| 0.5 * dot(x, x));
                let m = Mat::new(3, 3, rows.concat())?;
                let o = match lstsq(&m, &rhs, FLAT) {
                    Ok(r) if r.diag.rank == 3 => r.x,
                    Ok(_) => return Ok(None),
                    Err(e) if LaError::of(&e).is_some() => return Ok(None),
                    Err(e) => return Err(e),
                };
                let [x, y, z] = o[..] else { return Ok(None) };
                let o = [size * x, size * y, size * z];
                Ok(Some(Model::Sphere { c: [a[0] + o[0], a[1] + o[1], a[2] + o[2]], r: red::norm2(&o)? }))
            }
            _ => Ok(None),
        }
    }

    /// Rule 3.
    fn distance(m: &Model, x: V3) -> Result<f64, NumError> {
        let length = |v: V3| f::sqrt(dot(v, v));
        Ok(match m {
            Model::Line { p, d } => length(cross(sub(x, *p), *d))?,
            Model::Plane { p, n } => dot(sub(x, *p), *n).abs(),
            Model::Circle { c, n, r } => {
                let q = sub(x, *c);
                length([length(cross(q, *n))? - r, dot(q, *n), 0.0])?
            }
            Model::Sphere { c, r } => (length(sub(x, *c))? - r).abs(),
        })
    }

    /// The points as the target sees them: in the projection plane for a fit in a plane.
    fn seen(&self, pts: &PointsView<'_>) -> Result<Vec<V3>, PolicyError> {
        let mut out = Vec::new();
        out.try_reserve_exact(pts.len()).map_err(|_| PolicyError::Alloc { op: "ransac.points" })?;
        let (p0, e1, e2) = self.frame;
        for x in pts.xyz().chunks_exact(3) {
            let x = [x[0], x[1], x[2]];
            out.push(match self.target {
                Primitive::Line2 | Primitive::Circle2 => {
                    let q = sub(x, p0);
                    [red::dot(&q, &e1)?, red::dot(&q, &e2)?, 0.0]
                }
                _ => x,
            });
        }
        Ok(out)
    }

    /// The agreeing points of the winning round, by rules 1 to 5.
    pub fn consensus(&self, pts: &PointsView<'_>) -> Result<Vec<u32>, PolicyError> {
        self.consensus_until(pts, &|| false)?.ok_or(PolicyError::NoConsensus)
    }

    /// [`Ransac::consensus`], or `None` as soon as `cancelled` says so; it is asked before every round.
    pub(crate) fn consensus_until(
        &self,
        pts: &PointsView<'_>,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<Option<Vec<u32>>, PolicyError> {
        if u64::from(self.iterations) * pts.len() as u64 > MAX_WORK {
            return Err(wrong("iterations", "too_much_work"));
        }
        let all = self.seen(pts)?;
        if all.len() < self.sample_size() {
            return Err(PolicyError::NoConsensus);
        }
        let mut best: Vec<(u32, f64)> = Vec::new();
        for round in 0..self.iterations {
            if cancelled() {
                return Ok(None);
            }
            let sample: Vec<V3> = self.draw(round, all.len())?.into_iter().map(|i| all[i]).collect();
            let Some(model) = self.solve(&sample)? else { continue };
            let mut agree = Vec::new();
            for (i, x) in (0u32..).zip(&all) {
                let d = Ransac::distance(&model, *x)?;
                if d <= self.threshold {
                    agree.push((i, d));
                }
            }
            let squares = |v: &[(u32, f64)]| red::sum_sq(&v.iter().map(|(_, d)| *d).collect::<Vec<_>>());
            if agree.len() > best.len() || (agree.len() == best.len() && squares(&agree)? < squares(&best)?) {
                best = agree;
            }
        }
        if best.len() < self.min_inliers as usize {
            return Err(PolicyError::NoConsensus);
        }
        Ok(Some(best.into_iter().map(|(i, _)| i).collect()))
    }

    /// Every point but the agreeing ones.
    pub(crate) fn others(&self, pts: &PointsView<'_>, kept: Vec<u32>) -> Result<ExclusionMask, PolicyError> {
        let mut kept = kept.into_iter().peekable();
        let mut out = Vec::new();
        for i in 0..pts.len() as u32 {
            if kept.next_if_eq(&i).is_none() {
                out.push(i);
            }
        }
        ExclusionMask::new(pts.len(), out)
    }
}

impl PolicyMethod for Ransac {
    fn policy(&self) -> OutlierPolicy {
        OutlierPolicy::Ransac {
            threshold_m: self.threshold,
            iterations: self.iterations,
            min_inliers: self.min_inliers,
            seed: self.seed,
        }
    }

    fn version(&self) -> (u32, u32, u32) {
        VERSION
    }

    fn exclude(
        &self,
        pts: &PointsView<'_>,
        _fit: &FittedFeature,
        _residuals: &[f64],
        nominal_dist: Option<&[f64]>,
    ) -> Result<ExclusionMask, PolicyError> {
        if nominal_dist.is_some() {
            return Err(PolicyError::NominalDistances { required: false });
        }
        self.others(pts, self.consensus(pts)?)
    }
}
