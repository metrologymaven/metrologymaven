//! Pose hypotheses of the automatic prealignment (spec node `ALN.PRE.GLOBAL.HYPO`).
//!
//! [`generate`] proposes measured-to-reference poses from two down-sampled sides ([`SampledCloud`],
//! `ALN.PRE.GLOBAL.SAMPLE`) without a start pose. Two methods:
//!
//! - **consensus** ([`CONSENSUS_ID`]): samples whose descriptors are each other's nearest are paired. Each of
//!   a fixed number of iterations draws three pairs, checks that the two triangles have about the same
//!   sides and solves the pose of the three pairs ([`point_pairs_rigid`]);
//! - **principal axes** ([`PRINCIPAL_AXES_ID`]): the 24 proper rotations that map the principal frame of the
//!   measured samples onto that of the reference, up to the order and the signs of the axes, each with
//!   the translation that brings the centroids together.
//!
//! # Rules
//!
//! 1. At most [`HypoParams::max_samples`] samples of a side take part: those at the indices
//!    `floor(k n / m)`. The samples come in voxel order, so this thins them evenly.
//! 2. The distance of two descriptors is the sum of the squared differences of the bins, left to
//!    right. Samples without a descriptor are not paired. Among equally near ones the lowest index
//!    wins. Fewer than three mutual pairs give no consensus and the warning [`NO_MATCHES`].
//! 3. Iteration `i` draws the pairs `u(3 i), u(3 i + 1), u(3 i + 2)` of stream [`HYPO_STREAM`] under the
//!    seed (`floor(u n)`, `u` in `[0, 1)`). A repeated pair, two sides that differ by more than
//!    `side_tolerance` of the longer one, and a triangle the solver refuses give no pose.
//! 4. The inliers of a pose are the measured samples within `inlier_factor` voxels of a reference
//!    sample. The [`HypoParams::keep_m`] poses with the most inliers stay, equal counts in ascending
//!    order of the canonical bytes of the pose (12 little-endian binary64, rotation row by row, then
//!    the translation). The same pose from two iterations counts once.
//! 5. The list holds the consensus poses in that order, then the 24 poses of the principal axes in the
//!    order of the axis permutations and signs.
//!
//! The iterations run in blocks of [`BLOCK`] on `threads` workers. What stays is the set of the best poses
//! in one total order, so it depends neither on the blocks nor on the workers. Class D2: the seed is the
//! only randomness. KNP-1 otherwise: no FMA, no hash containers.
//!
//! The side tolerance, the inlier factor, the number of iterations and the thinning are starting values
//! to be tuned on `ALN.PRE.CORPUS` (interpretation: provisional `[unverified]`).

use core::cmp::Ordering;
use core::fmt;
use core::sync::atomic::{AtomicUsize, Ordering as Sync};
use std::sync::Mutex;

use fid_geo_frame::{Matrix3, Rigid};
use fid_num::la::{sym_eig, Mat};
use fid_num::red;
use fid_num::rng::{Address, Cursor};

use crate::pairs::point_pairs_rigid;
use crate::pre_sample::{SampledCloud, DESCRIPTOR_LEN};

type V3 = [f64; 3];

/// Algorithm ID of the consensus method.
pub const CONSENSUS_ID: &str = "align.prealign.consensus@1.0.0";
/// Algorithm ID of the principal-axes method.
pub const PRINCIPAL_AXES_ID: &str = "align.prealign.principal_axes@1.0.0";
/// The warning when the descriptors give fewer than three mutual pairs.
pub const NO_MATCHES: &str = "no_descriptor_matches";
/// The random stream of the triple draws, `b"ALN.HYPO"` as a big-endian integer.
pub const HYPO_STREAM: u64 = 0x414c_4e2e_4859_504f;
/// Iterations in one block of work.
pub const BLOCK: u64 = 256;
/// Most samples of a side.
pub const MAX_SAMPLES: usize = 20_000;
/// Most iterations of one call.
pub const MAX_CONSENSUS_ITERATIONS: u64 = 10_000_000;
const MAX_THREADS: usize = 256;

/// What [`generate`] runs with. The defaults are the values of the spec node.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct HypoParams {
    pub iterations: u64,
    pub keep_m: usize,
    /// An inlier is within this many voxels of a reference sample.
    pub inlier_factor: f64,
    /// Largest relative difference of two triangle sides.
    pub side_tolerance: f64,
    pub consensus: bool,
    pub principal_axes: bool,
    /// Most samples of a side that take part.
    pub max_samples: usize,
    /// Worker threads; does not change the result.
    pub threads: usize,
}

impl Default for HypoParams {
    fn default() -> HypoParams {
        HypoParams {
            iterations: 20_000,
            keep_m: 64,
            inlier_factor: 2.0,
            side_tolerance: 0.1,
            consensus: true,
            principal_axes: true,
            max_samples: 5_000,
            threads: 1,
        }
    }
}

/// A proposed measured-to-reference pose.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Hypothesis {
    pub pose: Rigid,
    /// Measured samples near a reference sample, of those that took part.
    pub inliers: u32,
    /// The algorithm ID of the method.
    pub method: &'static str,
}

/// What [`generate`] gives.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Hypotheses {
    pub list: Vec<Hypothesis>,
    /// Mutually nearest descriptors.
    pub matches: usize,
    pub warnings: Vec<&'static str>,
}

/// Every refusal of [`generate`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HypoError {
    /// A side without samples.
    EmptyInput,
    /// A sample or a parameter is not finite, or a sum overflows.
    NanInput,
    /// A parameter outside its range.
    InvalidParams(&'static str),
}

impl HypoError {
    pub const fn code(&self) -> &'static str {
        match self {
            HypoError::EmptyInput => "empty_input",
            HypoError::NanInput => "nan_input",
            HypoError::InvalidParams(_) => "invalid_params",
        }
    }
}
impl fmt::Display for HypoError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            HypoError::InvalidParams(what) => write!(f, "invalid_params: {what}"),
            other => f.write_str(other.code()),
        }
    }
}
impl std::error::Error for HypoError {}

fn nan<E>(_: E) -> HypoError {
    HypoError::NanInput
}

/// The bytes that order poses with the same score.
pub(crate) fn pose_bytes(p: &Rigid) -> [u8; 96] {
    let mut out = [0; 96];
    for (slot, x) in out.chunks_exact_mut(8).zip(p.r().iter().flatten().chain(&p.t())) {
        slot.copy_from_slice(&(if *x == 0.0 { 0.0 } else { *x }).to_le_bytes());
    }
    out
}

/// Indices of the samples that take part (rule 1).
pub(crate) fn thinned(n: usize, m: usize) -> Vec<usize> {
    if n <= m {
        return (0..n).collect();
    }
    (0..m).map(|k| ((k as u128 * n as u128) / m as u128) as usize).collect()
}

/// Runs `work` for `0..n` on `threads` workers and gives the results in order.
pub(crate) fn in_order<T: Send>(n: usize, threads: usize, work: impl Fn(usize) -> T + std::marker::Sync) -> Vec<T> {
    let threads = threads.clamp(1, MAX_THREADS).min(n.max(1));
    if threads == 1 {
        return (0..n).map(work).collect();
    }
    let (next, done) = (AtomicUsize::new(0), Mutex::new(Vec::with_capacity(n)));
    std::thread::scope(|scope| {
        for _ in 0..threads {
            scope.spawn(|| loop {
                let i = next.fetch_add(1, Sync::Relaxed);
                if i >= n {
                    break;
                }
                let out = work(i);
                done.lock().unwrap_or_else(std::sync::PoisonError::into_inner).push((i, out));
            });
        }
    });
    let mut done = done.into_inner().unwrap_or_else(std::sync::PoisonError::into_inner);
    done.sort_by_key(|(i, _)| *i);
    done.into_iter().map(|(_, t)| t).collect()
}

/// The reference samples in cubic cells no smaller than the search radius, so that a query looks at 27.
struct Near {
    origin: V3,
    cell: f64,
    dims: [usize; 3],
    /// Start of each cell in `points`, one more than there are cells.
    starts: Vec<u32>,
    points: Vec<V3>,
    radius_sq: f64,
}

/// Most cells along an axis.
const CELLS: f64 = 96.0;

impl Near {
    fn new(points: &[V3], radius: f64) -> Near {
        let (mut low, mut high) = ([f64::INFINITY; 3], [f64::NEG_INFINITY; 3]);
        for p in points {
            for k in 0..3 {
                if p[k] < low[k] {
                    low[k] = p[k];
                }
                if p[k] > high[k] {
                    high[k] = p[k];
                }
            }
        }
        let mut cell = radius;
        for k in 0..3 {
            let side = (high[k] - low[k]) / CELLS;
            if side > cell {
                cell = side;
            }
        }
        let dims = core::array::from_fn(|k| ((high[k] - low[k]) / cell) as usize + 1);
        let mut near =
            Near { origin: low, cell, dims, starts: Vec::new(), points: Vec::new(), radius_sq: radius * radius };
        let cells = dims[0] * dims[1] * dims[2];
        let of = |p: &V3| near.at(near.cell_of(p));
        let mut keyed: Vec<(usize, usize)> = points.iter().enumerate().map(|(i, p)| (of(p), i)).collect();
        keyed.sort_unstable();
        let mut starts = vec![0u32; cells + 1];
        for (c, _) in &keyed {
            if let Some(s) = starts.get_mut(c + 1) {
                *s += 1;
            }
        }
        for i in 1..starts.len() {
            starts[i] += starts[i - 1];
        }
        near.points = keyed.iter().filter_map(|(_, i)| points.get(*i)).copied().collect();
        near.starts = starts;
        near
    }
    fn cell_of(&self, p: &V3) -> [i64; 3] {
        core::array::from_fn(|k| ((p[k] - self.origin[k]) / self.cell).floor() as i64)
    }
    fn at(&self, c: [i64; 3]) -> usize {
        let last = |k: usize| c[k].clamp(0, self.dims[k] as i64 - 1) as usize;
        (last(0) * self.dims[1] + last(1)) * self.dims[2] + last(2)
    }
    /// Whether a reference sample is within the radius.
    fn hit(&self, p: &V3) -> bool {
        let c = self.cell_of(p);
        if (0..3).any(|k| c[k] < -1 || c[k] > self.dims[k] as i64) {
            return false;
        }
        for x in (c[0] - 1).max(0)..=(c[0] + 1).min(self.dims[0] as i64 - 1) {
            for y in (c[1] - 1).max(0)..=(c[1] + 1).min(self.dims[1] as i64 - 1) {
                let (from, to) = ((c[2] - 1).max(0), (c[2] + 1).min(self.dims[2] as i64 - 1));
                if from > to {
                    continue;
                }
                // Cells along z follow each other.
                let (a, b) = (self.at([x, y, from]), self.at([x, y, to]) + 1);
                let (Some(a), Some(b)) = (self.starts.get(a), self.starts.get(b)) else { continue };
                let row = self.points.get(*a as usize..*b as usize).unwrap_or(&[]);
                if row.iter().any(|q| {
                    let d = [p[0] - q[0], p[1] - q[1], p[2] - q[2]];
                    (d[0] * d[0] + d[1] * d[1]) + d[2] * d[2] <= self.radius_sq
                }) {
                    return true;
                }
            }
        }
        false
    }
}

fn moved(pose: &Rigid, p: &V3) -> V3 {
    let (r, t) = (pose.r(), pose.t());
    core::array::from_fn(|i| ((r[i][0] * p[0] + r[i][1] * p[1]) + r[i][2] * p[2]) + t[i])
}

/// The inliers of `pose`, or `None` as soon as they cannot reach `floor`.
fn inliers(pose: &Rigid, measured: &[V3], near: &Near, floor: u32) -> Option<u32> {
    let mut count = 0u32;
    for (i, p) in measured.iter().enumerate() {
        count += u32::from(near.hit(&moved(pose, p)));
        if (count as usize) + (measured.len() - i - 1) < floor as usize {
            return None;
        }
    }
    Some(count)
}

/// Mutually nearest descriptors, `(measured, reference)` in ascending measured order.
fn mutual(
    a: &[Option<&[f64; DESCRIPTOR_LEN]>],
    b: &[Option<&[f64; DESCRIPTOR_LEN]>],
    threads: usize,
) -> Vec<(usize, usize)> {
    fn nearest(d: Option<&[f64; DESCRIPTOR_LEN]>, others: &[Option<&[f64; DESCRIPTOR_LEN]>]) -> Option<usize> {
        let d = d?;
        let mut best: Option<(f64, usize)> = None;
        for (j, o) in others.iter().enumerate() {
            let Some(o) = o else { continue };
            let mut sum = 0.0;
            for (x, y) in d.iter().zip(o.iter()) {
                let e = x - y;
                sum += e * e;
            }
            if best.is_none_or(|(s, _)| sum < s) {
                best = Some((sum, j));
            }
        }
        best.map(|(_, j)| j)
    }
    let there = in_order(a.len(), threads, |i| nearest(a[i], b));
    let mut wanted: Vec<usize> = there.iter().flatten().copied().collect();
    wanted.sort_unstable();
    wanted.dedup();
    let back = in_order(wanted.len(), threads, |k| nearest(b[wanted[k]], a));
    let found = |j: usize| wanted.binary_search(&j).ok().and_then(|k| back.get(k).copied().flatten());
    there.iter().enumerate().filter_map(|(i, j)| j.filter(|j| found(*j) == Some(i)).map(|j| (i, j))).collect()
}

type Ranked = (u32, [u8; 96], Rigid);

/// More inliers first, then the lower bytes.
fn order(a: &Ranked, b: &Ranked) -> Ordering {
    b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1))
}
fn keep(list: &mut Vec<Ranked>, m: usize) {
    list.sort_by(order);
    list.dedup_by(|a, b| a.1 == b.1);
    list.truncate(m);
}

fn side(a: &V3, b: &V3) -> Result<f64, HypoError> {
    red::norm2(&[a[0] - b[0], a[1] - b[1], a[2] - b[2]]).map_err(nan)
}

/// Rules 3 and 4 for one block of iterations.
fn consensus_block(
    block: u64,
    pairs: &[(V3, V3)],
    measured: &[V3],
    near: &Near,
    params: &HypoParams,
    seed: u64,
) -> Result<Vec<Ranked>, HypoError> {
    let mut out: Vec<Ranked> = Vec::new();
    let mut floor = 0;
    for i in block * BLOCK..((block + 1) * BLOCK).min(params.iterations) {
        let mut cursor = Cursor::new(Address { seed, stream: HYPO_STREAM }, i * 3);
        let mut draw = || ((cursor.uniform_f64() * pairs.len() as f64) as usize).min(pairs.len() - 1);
        let picks = [draw(), draw(), draw()];
        if picks[0] == picks[1] || picks[0] == picks[2] || picks[1] == picks[2] {
            continue;
        }
        let m = picks.map(|k| pairs[k].0);
        let r = picks.map(|k| pairs[k].1);
        let mut alike = true;
        for (a, b) in [(0, 1), (0, 2), (1, 2)] {
            let (x, y) = (side(&m[a], &m[b])?, side(&r[a], &r[b])?);
            let longer = if x > y { x } else { y };
            alike &= (x - y).abs() <= params.side_tolerance * longer;
        }
        if !alike {
            continue;
        }
        // Collinear or ambiguous triples give no pose.
        let Ok(solved) = point_pairs_rigid(&m, &r, None, None) else { continue };
        let pose = solved.transform;
        let Some(count) = inliers(&pose, measured, near, floor) else { continue };
        out.push((count, pose_bytes(&pose), pose));
        if out.len() >= 2 * params.keep_m {
            keep(&mut out, params.keep_m);
            floor = out.last().map_or(0, |r| if out.len() == params.keep_m { r.0 } else { 0 });
        }
    }
    keep(&mut out, params.keep_m);
    Ok(out)
}

/// Centroid and principal axes (columns, right-handed) of points.
fn principal_frame(points: &[V3]) -> Result<(V3, Matrix3), HypoError> {
    let mut c = [0.0; 3];
    let mut centred: [Vec<f64>; 3] = Default::default();
    for (k, column) in centred.iter_mut().enumerate() {
        column.extend(points.iter().map(|p| p[k]));
        c[k] = red::mean(column).map_err(nan)?;
        column.iter_mut().for_each(|x| *x -= c[k]);
    }
    let mut m = Vec::with_capacity(9);
    for a in &centred {
        for b in &centred {
            m.push(red::dot(a, b).map_err(nan)?);
        }
    }
    let (_, vectors) = sym_eig(&Mat::new(3, 3, m).map_err(nan)?, 0.0).map_err(nan)?.into_parts();
    let v = |i: usize, j: usize| vectors.data().get(3 * i + j).copied().unwrap_or(0.0);
    let (x, y) = ([v(0, 0), v(1, 0), v(2, 0)], [v(0, 1), v(1, 1), v(2, 1)]);
    let z = [x[1] * y[2] - x[2] * y[1], x[2] * y[0] - x[0] * y[2], x[0] * y[1] - x[1] * y[0]];
    Ok((c, core::array::from_fn(|i| [x[i], y[i], z[i]])))
}

/// The 24 rotations of a cube, as `(axis, sign)` for each row.
fn cube_rotations() -> Vec<[(usize, f64); 3]> {
    let mut out = Vec::with_capacity(24);
    for (order, even) in [
        ([0, 1, 2], true),
        ([1, 2, 0], true),
        ([2, 0, 1], true),
        ([0, 2, 1], false),
        ([1, 0, 2], false),
        ([2, 1, 0], false),
    ] {
        for a in [1.0, -1.0] {
            for b in [1.0, -1.0] {
                // The third sign makes the determinant +1.
                let c = if even { a * b } else { -(a * b) };
                out.push([(order[0], a), (order[1], b), (order[2], c)]);
            }
        }
    }
    out
}

fn axes_poses(measured: &[V3], reference: &[V3]) -> Result<Vec<Rigid>, HypoError> {
    let ((cm, m), (cr, r)) = (principal_frame(measured)?, principal_frame(reference)?);
    let mut out = Vec::with_capacity(24);
    for turn in cube_rotations() {
        // Q = R_ref S R_meas^T with the signed permutation S.
        let q: Matrix3 = core::array::from_fn(|i| {
            core::array::from_fn(|j| {
                let term = |k: usize| r[i][k] * (turn[k].1 * m[j][turn[k].0]);
                (term(0) + term(1)) + term(2)
            })
        });
        let there = moved(&Rigid::new(q, [0.0; 3]).map_err(nan)?, &cm);
        out.push(Rigid::new(q, core::array::from_fn(|k| cr[k] - there[k])).map_err(nan)?);
    }
    Ok(out)
}

fn check(params: &HypoParams) -> Result<(), HypoError> {
    let bad = |what| Err(HypoError::InvalidParams(what));
    if params.iterations > MAX_CONSENSUS_ITERATIONS {
        return bad("iterations");
    }
    if params.keep_m == 0 || params.keep_m > 4096 {
        return bad("keep_m");
    }
    if !(params.inlier_factor > 0.0 && params.inlier_factor <= 1e3) {
        return bad("inlier_factor");
    }
    if !(0.0..1.0).contains(&params.side_tolerance) {
        return bad("side_tolerance");
    }
    if params.max_samples < 3 || params.max_samples > MAX_SAMPLES {
        return bad("max_samples");
    }
    if params.threads == 0 || params.threads > MAX_THREADS {
        return bad("threads");
    }
    Ok(())
}

/// The hypotheses of `measured` against `reference` (module docs).
pub fn generate(
    measured: &SampledCloud,
    reference: &SampledCloud,
    params: &HypoParams,
    seed: u64,
) -> Result<Hypotheses, HypoError> {
    check(params)?;
    let (a, b) = (measured.samples(), reference.samples());
    if a.is_empty() || b.is_empty() {
        return Err(HypoError::EmptyInput);
    }
    let (ia, ib) = (thinned(a.len(), params.max_samples), thinned(b.len(), params.max_samples));
    let pa: Vec<V3> = ia.iter().map(|&i| a[i].position()).collect();
    let pb: Vec<V3> = ib.iter().map(|&i| b[i].position()).collect();
    if pa.iter().chain(&pb).flatten().any(|x| !x.is_finite()) {
        return Err(HypoError::NanInput);
    }
    // Thinning spreads the reference samples: every one of them counts for the distance.
    let all: Vec<V3> = b.iter().map(|s| s.position()).collect();
    let near = Near::new(&all, params.inlier_factor * reference.voxel_size());
    let mut out = Hypotheses::default();
    if params.consensus {
        let da: Vec<_> = ia.iter().map(|&i| a[i].descriptor()).collect();
        let db: Vec<_> = ib.iter().map(|&i| b[i].descriptor()).collect();
        let pairs: Vec<(V3, V3)> = mutual(&da, &db, params.threads).iter().map(|&(i, j)| (pa[i], pb[j])).collect();
        out.matches = pairs.len();
        if pairs.len() < 3 {
            out.warnings.push(NO_MATCHES);
        } else {
            let blocks = params.iterations.div_ceil(BLOCK) as usize;
            let found =
                in_order(blocks, params.threads, |k| consensus_block(k as u64, &pairs, &pa, &near, params, seed));
            let mut best: Vec<Ranked> = Vec::new();
            for block in found {
                best.extend(block?);
                keep(&mut best, params.keep_m);
            }
            out.list.extend(best.iter().map(|&(inliers, _, pose)| Hypothesis { pose, inliers, method: CONSENSUS_ID }));
        }
    }
    if params.principal_axes {
        let poses = axes_poses(&pa, &pb)?;
        let counts = in_order(poses.len(), params.threads, |k| inliers(&poses[k], &pa, &near, 0).unwrap_or(0));
        let list = poses.into_iter().zip(counts);
        out.list.extend(list.map(|(pose, inliers)| Hypothesis { pose, inliers, method: PRINCIPAL_AXES_ID }));
    }
    Ok(out)
}
