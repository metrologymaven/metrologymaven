//! Noise-level and outlier stress families (spec node `UNC.RDL.GEN.STRESS`).
//!
//! Six families reuse the `UNC.RDL.GEN.LSNULL` null-space construction ([`crate::ls`]) with
//! large residuals, so every reference stays the constructed solution before rounding
//! (REQ-001): every residual vector written lies in the orthogonal complement of the
//! Jacobian's column space at the chosen solution.
//!
//! | family | base | grid (fixed design values) |
//! |---|---|---|
//! | `ls.circle.noise`, `ls.sphere.noise`, `ls.cylinder.noise` | `ls.circle`, `ls.sphere`, `ls.cylinder` | `rel_rms` 1e-7, 1e-6, 1e-5, 1e-4, 1e-3, 1e-2 |
//! | `ls.circle.outlier`, `ls.sphere.outlier`, `ls.cylinder.outlier` | as above | 1, 2, 3, 4, 5 outliers at `rel_rms` 1e-5 |
//!
//! Construction of one case (LSNULL's draws and sampling are kept; only the residual vector
//! changes):
//! - the feature size is the drawn radius `r`; the projected random vector is scaled to the
//!   pre-projection RMS `rel_rms * r` over the points (as LSNULL scales it to the caller's RMS);
//!   for noise families this is the realised RMS;
//! - outlier families then draw the outlier points after the residual draws, from the
//!   low-leverage pool (the points whose leverage, the projector's diagonal summed over the
//!   point's components, is at most 17/16 of the mean; every point if the pool is smaller than
//!   the outlier count): a partial Fisher-Yates shuffle with `Cursor::below`, the first `k`
//!   entries, sorted;
//! - each iteration sets the target to `1000/9` times the current realised inlier RMS, scales
//!   each outlier point's residual (its one or two components along the displacement
//!   directions) to the target (a zero residual becomes `(target, 0)`) and projects the whole
//!   vector onto the complement again; it stops when, after a projection, every outlier keeps
//!   at least 90 % of the target and is at least 100 times the new realised inlier RMS (see
//!   [`outlier_ok`]), after at most [`MAX_PROJECTION_ITERATIONS`] iterations, else
//!   `outlier_projection_failed` names the outlier with the smallest distance (ties: the lowest
//!   point index), what it kept and its ratio. The vector written is the last projection, so it
//!   is in the complement whatever the outlier magnitudes are.
//!
//! The Scope's "100 times the RMS" is read as at least 100 times the realised inlier RMS of the
//! written vector (a provisional interpretation, `[unverified]`; see the leaf's Open questions).
//!
//! Sizing (`[unverified]` estimate, not a proof): a projection moves about `h T^2` of an
//! outlier of leverage `h` and target `T` into the inliers, so with `k` outliers of leverage
//! about `p / n` (`p` parameters) the inlier RMS grows by a factor near
//! `sqrt(1 + (1000/9)^2 k p / (n (n - k)))` per iteration, and the factor rule is reached while
//! that quantity stays near or below about 1.1. For the circle (`p = 6`) with 5 outliers
//! `(1000/9)^2 k p / (n (n - k))` is 0.58 at `n = 800`, so the outlier families need at least
//! [`OUTLIER_MIN_POINTS`] points. A case where the rule is not reached fails with
//! `outlier_projection_failed`.
//!
//! These cases test the conditioning and convergence of fits, not outlier rejection.
//!
//! Every record carries its metadata (REQ-002) in the record ID's case segment
//! (`rdl:G/fit.circle3.ls/seed3-rel1em7/0001`, `seed3-out3`) and at the end of the provenance
//! method: `pre_projection_rms_m=<rel_rms * r>` in place of LSNULL's `rms_m`, then
//! ` rel_rms=<grid value>`, ` inlier_rel_rms=<realised inlier RMS / r>` and, for outlier
//! families, ` constructed_outliers=<index>:<residual>,...` with each outlier's residual
//! components (two for the circle: radial and axial, separated by `/`), all to
//! [`METADATA_DIGITS`] significant digits; the exact values are on [`StressConstruction`].
//! `rdl-dataset/v1` has no other metadata field.
//!
//! RNG: seed as given, stream `96 + 8 * family ordinal + grid index` (96..=143; LSNULL uses
//! 0..=5 and GEOM 16..=95), case `k` of a grid point starts at index `k << 32`.

use std::fmt;

use fid_num::rng::Cursor;

use crate::hp::{Hp, HpError};
use crate::ls::qr::Qr;
use crate::ls::{build_case, check_batch, Built, Family, FamilyParams, GeneratedCase, LsError};
use crate::ls::{Residuals, Sampling, Variant, MAX_CASES, MAX_TOTAL_POINTS};

/// First RNG stream of the STRESS families (LSNULL uses 0 to 5, GEOM 16 to 95).
pub const STREAM_BASE: u64 = 96;
/// Streams per family: grid index `g < STREAMS_PER_FAMILY` takes stream `STREAM_BASE + 8 ordinal + g`.
pub const STREAMS_PER_FAMILY: u64 = 8;
/// Every outlier ends at least this many times the realised inlier RMS (Scope: "100 times the RMS").
pub const OUTLIER_FACTOR: u64 = 100;
/// An outlier must keep at least this percentage of its target magnitude after a projection
/// (Design). Each target is `OUTLIER_FACTOR * 100 / KEEP_PERCENT` (1000/9) times the inlier RMS
/// it starts from, so keeping 90 % of it is 100 times that RMS.
pub const KEEP_PERCENT: u64 = 90;
/// Largest number of scale-and-project iterations (`outlier_projection_failed` beyond it).
pub const MAX_PROJECTION_ITERATIONS: u32 = 20;
/// Base relative RMS of the outlier families (a fixed design value).
pub const OUTLIER_REL_RMS: &str = "1e-5";
/// Smallest (and default) `n_points` of the outlier families (`[unverified]` sizing estimate, see
/// the module documentation).
pub const OUTLIER_MIN_POINTS: u32 = 800;
/// Low-leverage pool: points whose leverage is at most `POOL_NUM / POOL_DEN` of the mean.
pub const POOL_NUM: u64 = 17;
pub const POOL_DEN: u64 = 16;
/// Significant digits of the RMS values and outlier residuals written into the provenance method.
pub const METADATA_DIGITS: usize = 7;
/// Provenance source of every STRESS record.
pub const SOURCE: &str = "Metrology Maven fid-rdl-gen synthetic null-space generator (UNC.RDL.GEN.STRESS)";

/// One grid point: the relative RMS (to the drawn radius) and the number of outliers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StressSpec {
    /// Base RMS over the drawn radius, as an exact decimal.
    pub rel_rms: &'static str,
    /// Outlier points (0 for the noise families).
    pub outliers: u32,
}

impl StressSpec {
    /// Grid tag in the record ID: `rel1em7` for a noise point (`-` as `m`, `.` as `p`), `out3`
    /// for an outlier point.
    pub fn tag(&self) -> String {
        if self.outliers == 0 {
            format!("rel{}", self.rel_rms.replace('-', "m").replace('.', "p"))
        } else {
            format!("out{}", self.outliers)
        }
    }
}

const NOISE_GRID: [StressSpec; 6] = [
    StressSpec { rel_rms: "1e-7", outliers: 0 },
    StressSpec { rel_rms: "1e-6", outliers: 0 },
    StressSpec { rel_rms: "1e-5", outliers: 0 },
    StressSpec { rel_rms: "1e-4", outliers: 0 },
    StressSpec { rel_rms: "1e-3", outliers: 0 },
    StressSpec { rel_rms: "1e-2", outliers: 0 },
];

const OUTLIER_GRID: [StressSpec; 5] = [
    StressSpec { rel_rms: OUTLIER_REL_RMS, outliers: 1 },
    StressSpec { rel_rms: OUTLIER_REL_RMS, outliers: 2 },
    StressSpec { rel_rms: OUTLIER_REL_RMS, outliers: 3 },
    StressSpec { rel_rms: OUTLIER_REL_RMS, outliers: 4 },
    StressSpec { rel_rms: OUTLIER_REL_RMS, outliers: 5 },
];

/// One noise-level or outlier family.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum StressFamily {
    CircleNoise,
    SphereNoise,
    CylinderNoise,
    CircleOutlier,
    SphereOutlier,
    CylinderOutlier,
}

impl StressFamily {
    /// Every family, in ordinal order.
    pub const ALL: [StressFamily; 6] = [
        StressFamily::CircleNoise,
        StressFamily::SphereNoise,
        StressFamily::CylinderNoise,
        StressFamily::CircleOutlier,
        StressFamily::SphereOutlier,
        StressFamily::CylinderOutlier,
    ];

    /// Family name.
    pub fn name(self) -> &'static str {
        match self {
            StressFamily::CircleNoise => "ls.circle.noise",
            StressFamily::SphereNoise => "ls.sphere.noise",
            StressFamily::CylinderNoise => "ls.cylinder.noise",
            StressFamily::CircleOutlier => "ls.circle.outlier",
            StressFamily::SphereOutlier => "ls.sphere.outlier",
            StressFamily::CylinderOutlier => "ls.cylinder.outlier",
        }
    }

    /// Exact family name lookup.
    pub fn parse(s: &str) -> Option<StressFamily> {
        StressFamily::ALL.into_iter().find(|f| f.name() == s)
    }

    /// The LSNULL family whose construction (and record aim) this family uses.
    pub fn base(self) -> Family {
        match self {
            StressFamily::CircleNoise | StressFamily::CircleOutlier => Family::Circle,
            StressFamily::SphereNoise | StressFamily::SphereOutlier => Family::Sphere,
            StressFamily::CylinderNoise | StressFamily::CylinderOutlier => Family::Cylinder,
        }
    }

    /// Whether the family places outliers.
    pub fn is_outlier(self) -> bool {
        matches!(self, StressFamily::CircleOutlier | StressFamily::SphereOutlier | StressFamily::CylinderOutlier)
    }

    /// Ordinal (RNG stream block).
    pub fn ordinal(self) -> u64 {
        match self {
            StressFamily::CircleNoise => 0,
            StressFamily::SphereNoise => 1,
            StressFamily::CylinderNoise => 2,
            StressFamily::CircleOutlier => 3,
            StressFamily::SphereOutlier => 4,
            StressFamily::CylinderOutlier => 5,
        }
    }

    /// The declared grid (fixed design values; callers cannot override them).
    pub fn grid(self) -> &'static [StressSpec] {
        if self.is_outlier() {
            &OUTLIER_GRID
        } else {
            &NOISE_GRID
        }
    }

    /// Smallest accepted `n_points`: the base family's for noise families,
    /// [`OUTLIER_MIN_POINTS`] (800) for outlier families.
    pub fn min_points(self) -> u32 {
        if self.is_outlier() {
            OUTLIER_MIN_POINTS
        } else {
            self.base().min_points()
        }
    }

    /// Default parameters: extent 0.1 m and the base family's point count (16, 20 or 24) for
    /// noise families, 800 points for outlier families.
    pub fn default_params(self) -> StressParams {
        let base = self.base().default_params();
        let n_points = if self.is_outlier() { OUTLIER_MIN_POINTS } else { base.n_points };
        StressParams { n_points, extent: base.extent }
    }

    /// RNG stream of grid point `grid_index`.
    pub fn stream(self, grid_index: usize) -> u64 {
        STREAM_BASE + STREAMS_PER_FAMILY * self.ordinal() + grid_index as u64
    }
}

impl fmt::Display for StressFamily {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

/// Caller parameters of a STRESS family. The RMS is not one: it is the grid's `rel_rms` times
/// the drawn radius.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct StressParams {
    /// Points per case.
    pub n_points: u32,
    /// Size scale in metres, as LSNULL's `extent` (the radius is drawn in `[extent/2, extent)`).
    pub extent: f64,
}

impl StressParams {
    /// The base family's `n_points` and `extent` checks (field names as LSNULL's), and at least
    /// [`StressFamily::min_points`] points.
    pub fn validate(&self, family: StressFamily) -> Result<(), LsError> {
        // rms = extent always passes LSNULL's rms checks, so only n_points and extent can fail.
        self.base_params().validate(family.base())?;
        if self.n_points < family.min_points() {
            return Err(LsError::DegenerateFamilyParams {
                case: None,
                field: "n_points",
                reason: format!("{family} needs at least {} points, got {}", family.min_points(), self.n_points),
            });
        }
        Ok(())
    }

    /// LSNULL parameters for the shared checks and the record's `n_points` and `extent_m`. Its
    /// `rms` is never used to scale a STRESS case.
    fn base_params(&self) -> FamilyParams {
        FamilyParams { n_points: self.n_points, rms: self.extent, extent: self.extent }
    }
}

// ------------------------------------------------------------------ construction

/// The residual design `build_case` receives for a STRESS case.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct StressDesign {
    pub(crate) rel_rms: Hp,
    pub(crate) outliers: u32,
}

/// One outlier point: its index, its leverage, its constructed residual components along the
/// displacement directions, its orthogonal distance at the chosen solution, the fraction of the
/// last target magnitude it kept and its distance over the realised inlier RMS.
#[derive(Debug, Clone, PartialEq)]
pub struct OutlierResidual {
    index: u32,
    leverage: Hp,
    components: Vec<Hp>,
    distance: Hp,
    kept: Hp,
    inlier_ratio: Hp,
}

impl OutlierResidual {
    /// Point index (0-based, as in the points blob).
    pub fn index(&self) -> u32 {
        self.index
    }

    /// Leverage of the point: the squared norm of its rows of the column-space projector.
    pub fn leverage(&self) -> Hp {
        self.leverage
    }

    /// Residual components: the signed distance for the sphere and cylinder, (radial, axial)
    /// for the circle.
    pub fn components(&self) -> &[Hp] {
        &self.components
    }

    /// Orthogonal distance of the displaced point from the chosen feature (norm of the components).
    pub fn distance(&self) -> Hp {
        self.distance
    }

    /// `distance / target` of the last iteration; at least 0.9.
    pub fn kept(&self) -> Hp {
        self.kept
    }

    /// `distance / inlier RMS`; at least [`OUTLIER_FACTOR`] (100).
    pub fn inlier_ratio(&self) -> Hp {
        self.inlier_ratio
    }
}

/// How a STRESS case's residuals were built.
#[derive(Debug, Clone, PartialEq)]
pub struct StressConstruction {
    rel_rms: Hp,
    pre_projection_rms: Hp,
    target: Option<Hp>,
    pool_size: u32,
    outliers: Vec<OutlierResidual>,
    projection_iterations: u32,
    rms: Hp,
    inlier_rms: Hp,
    inlier_rel_rms: Hp,
}

impl StressConstruction {
    /// The grid's relative RMS (of the residual vector before the outlier re-projection).
    pub fn rel_rms(&self) -> Hp {
        self.rel_rms
    }

    /// `rel_rms * r` (`r` the drawn radius): the RMS of the residual vector before the outlier
    /// re-projection (for noise families, which have none, the realised RMS).
    pub fn pre_projection_rms(&self) -> Hp {
        self.pre_projection_rms
    }

    /// Target magnitude of the last iteration (`1000/9` times the inlier RMS it started from);
    /// `None` for noise families.
    pub fn target(&self) -> Option<Hp> {
        self.target
    }

    /// Points the outliers were drawn from (the low-leverage pool, or every point when the pool
    /// is smaller than the outlier count); 0 for noise families.
    pub fn pool_size(&self) -> u32 {
        self.pool_size
    }

    /// Outlier points in index order (empty for noise families).
    pub fn outliers(&self) -> &[OutlierResidual] {
        &self.outliers
    }

    /// Scale-and-project iterations taken (0 for noise families).
    pub fn projection_iterations(&self) -> u32 {
        self.projection_iterations
    }

    /// RMS over all points of the constructed residuals (the record's chosen `rms`).
    pub fn rms(&self) -> Hp {
        self.rms
    }

    /// Realised RMS over the points that are not outliers.
    pub fn inlier_rms(&self) -> Hp {
        self.inlier_rms
    }

    /// Realised inlier RMS over the drawn radius.
    pub fn inlier_rel_rms(&self) -> Hp {
        self.inlier_rel_rms
    }

    /// The constructed part of the case metadata: ` inlier_rel_rms=<7 digits>` and, for outlier
    /// families, ` constructed_outliers=3:1.234567e-04,9:...`.
    pub fn metadata_suffix(&self) -> Result<String, HpError> {
        let mut out = format!(" inlier_rel_rms={}", self.inlier_rel_rms.to_decimal_sig(METADATA_DIGITS)?);
        if self.outliers.is_empty() {
            return Ok(out);
        }
        let mut parts = Vec::with_capacity(self.outliers.len());
        for o in &self.outliers {
            let mut comps = Vec::with_capacity(o.components.len());
            for c in &o.components {
                comps.push(c.to_decimal_sig(METADATA_DIGITS)?);
            }
            parts.push(format!("{}:{}", o.index, comps.join("/")));
        }
        out.push_str(&format!(" constructed_outliers={}", parts.join(",")));
        Ok(out)
    }
}

/// The residuals of one STRESS case, per point, and how they were built.
pub(crate) struct Constructed {
    pub(crate) residuals: Vec<Vec<Hp>>,
    pub(crate) construction: StressConstruction,
}

/// Why a STRESS construction failed.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum StressFail {
    Hp(HpError),
    Projection { iterations: u32, point: u32, kept: Hp, ratio: Option<Hp> },
}

impl From<HpError> for StressFail {
    fn from(e: HpError) -> Self {
        StressFail::Hp(e)
    }
}

impl StressFail {
    pub(crate) fn into_ls_error(self, case: u32) -> LsError {
        match self {
            StressFail::Hp(error) => LsError::Hp { case, error },
            StressFail::Projection { iterations, point, kept, ratio } => {
                LsError::OutlierProjectionFailed { case, iterations, point, kept, ratio }
            }
        }
    }
}

/// Offsets and lengths of each point's components in the flat residual vector.
fn spans(lens: &[usize]) -> Vec<(usize, usize)> {
    let mut out = Vec::with_capacity(lens.len());
    let mut at = 0usize;
    for &l in lens {
        out.push((at, l));
        at += l;
    }
    out
}

fn point<'a>(v: &'a [Hp], spans: &[(usize, usize)], j: u32) -> Result<&'a [Hp], HpError> {
    let (at, len) = spans.get(j as usize).copied().ok_or(HpError::Domain("outlier index out of range"))?;
    v.get(at..at + len).ok_or(HpError::Domain("residual vector shorter than its points"))
}

fn point_mut<'a>(v: &'a mut [Hp], spans: &[(usize, usize)], j: u32) -> Result<&'a mut [Hp], HpError> {
    let (at, len) = spans.get(j as usize).copied().ok_or(HpError::Domain("outlier index out of range"))?;
    v.get_mut(at..at + len).ok_or(HpError::Domain("residual vector shorter than its points"))
}

fn sq_norm(w: &[Hp]) -> Hp {
    let mut s = Hp::ZERO;
    for x in w {
        s = s + *x * *x;
    }
    s
}

/// Sum of squared residuals over the points that are not in the sorted list `outliers`.
fn inlier_sq(v: &[Hp], spans: &[(usize, usize)], outliers: &[u32]) -> Result<Hp, HpError> {
    let mut s = Hp::ZERO;
    for j in 0..spans.len() as u32 {
        if outliers.binary_search(&j).is_err() {
            s = s + sq_norm(point(v, spans, j)?);
        }
    }
    Ok(s)
}

/// The acceptance rule of one outlier after a projection, on squared magnitudes, decided in
/// [`Hp`] (each side rounded once, relative `2^-256`): it keeps at least 90 % of the target,
/// `100^2 d^2 >= 90^2 target^2`, and it is at least 100 times the realised inlier RMS,
/// `n_in d^2 >= 100^2 sum_inliers |w|^2`.
pub(crate) fn outlier_ok(d_sq: Hp, target_sq: Hp, inlier_sq: Hp, n_in: Hp) -> bool {
    let keep = Hp::from_u64(KEEP_PERCENT);
    let factor = Hp::from_u64(OUTLIER_FACTOR);
    Hp::from_u64(100 * 100) * d_sq >= keep * keep * target_sq && n_in * d_sq >= factor * factor * inlier_sq
}

/// Leverage of each point: the sum of the column-space projector's diagonal over its components.
pub(crate) fn point_leverages(qr: &Qr, spans: &[(usize, usize)]) -> Result<Vec<Hp>, HpError> {
    let h = qr.leverages();
    let mut out = Vec::with_capacity(spans.len());
    for j in 0..spans.len() as u32 {
        out.push(plain_sum(point(&h, spans, j)?));
    }
    Ok(out)
}

fn plain_sum(w: &[Hp]) -> Hp {
    let mut s = Hp::ZERO;
    for x in w {
        s = s + *x;
    }
    s
}

/// The low-leverage pool: the points whose leverage is at most 17/16 of the mean point leverage
/// (`16 n h_j <= 17 sum h`, in [`Hp`]), in index order.
pub(crate) fn low_leverage_pool(leverages: &[Hp]) -> Vec<u32> {
    let total = plain_sum(leverages);
    let lhs = Hp::from_u64(POOL_DEN * leverages.len() as u64);
    let rhs = Hp::from_u64(POOL_NUM) * total;
    let mut out = Vec::new();
    for (j, h) in leverages.iter().enumerate() {
        if lhs * *h <= rhs {
            out.push(j as u32);
        }
    }
    out
}

/// `k` distinct entries of `pool` from `cur`: a partial Fisher-Yates shuffle with
/// `Cursor::below`, the first `k` entries, sorted.
pub(crate) fn draw_outliers(cur: &mut Cursor, pool: &[u32], k: u32) -> Result<Vec<u32>, HpError> {
    let n = pool.len() as u64;
    if u64::from(k) > n {
        return Err(HpError::Domain("more outliers than points"));
    }
    let mut idx = pool.to_vec();
    for i in 0..u64::from(k) {
        let off = cur.below(n - i).map_err(|_| HpError::Domain("rng.below refused its range"))?;
        let (iu, ju) = (i as usize, (i + off) as usize);
        if iu < idx.len() && ju < idx.len() {
            idx.swap(iu, ju);
        }
    }
    let mut out: Vec<u32> = idx.into_iter().take(k as usize).collect();
    out.sort_unstable();
    Ok(out)
}

/// Scales each outlier's residual to the target `1000/9` times the current realised inlier RMS
/// and projects the whole vector onto the complement, until after a projection every outlier
/// passes [`outlier_ok`] against the new inlier RMS. Returns the iterations taken and the last
/// target; `v` is left as the last projection. `outliers` must be sorted.
pub(crate) fn reproject_outliers(
    qr: &Qr,
    v: &mut [Hp],
    spans: &[(usize, usize)],
    outliers: &[u32],
) -> Result<(u32, Hp), StressFail> {
    let n_in = spans.len().checked_sub(outliers.len()).filter(|c| *c > 0).ok_or(HpError::Domain("no inlier points"))?;
    let n_in = Hp::from_u64(n_in as u64);
    let mut worst = None;
    for iteration in 1..=MAX_PROJECTION_ITERATIONS {
        let s_sq = (inlier_sq(v, spans, outliers)? / n_in)?;
        if s_sq.is_zero() {
            return Err(StressFail::Hp(HpError::Domain("the inlier residuals vanished")));
        }
        let target = ((s_sq.sqrt()? * Hp::from_u64(OUTLIER_FACTOR * 100)) / Hp::from_u64(KEEP_PERCENT))?;
        for &j in outliers {
            let w = point_mut(v, spans, j)?;
            let w_sq = sq_norm(w);
            if w_sq.is_zero() {
                for (i, x) in w.iter_mut().enumerate() {
                    *x = if i == 0 { target } else { Hp::ZERO };
                }
            } else {
                let f = (target / w_sq.sqrt()?)?;
                for x in w.iter_mut() {
                    *x = (*x * f).checked_finite()?;
                }
            }
        }
        let projected = qr.project_out(v);
        for (dst, src) in v.iter_mut().zip(projected) {
            *dst = src;
        }
        let in_sq = inlier_sq(v, spans, outliers)?;
        let target_sq = target * target;
        // The failing outlier with the smallest distance (it fails both rules most; ties: the
        // lowest index, the first in order).
        let mut failing: Option<(u32, Hp)> = None;
        for &j in outliers {
            let d_sq = sq_norm(point(v, spans, j)?);
            if !outlier_ok(d_sq, target_sq, in_sq, n_in) && failing.map_or(true, |(_, least)| d_sq < least) {
                failing = Some((j, d_sq));
            }
        }
        match failing {
            None => return Ok((iteration, target)),
            Some((j, d_sq)) => worst = Some((j, d_sq, target, in_sq)),
        }
    }
    let Some((worst_point, d_sq, target, in_sq)) = worst else {
        return Err(StressFail::Hp(HpError::Domain("no projection was run")));
    };
    let d = d_sq.sqrt()?;
    let kept = (d / target)?;
    let ratio = if in_sq.is_zero() { None } else { Some((d / (in_sq / n_in)?.sqrt()?)?) };
    Err(StressFail::Projection { iterations: MAX_PROJECTION_ITERATIONS, point: worst_point, kept, ratio })
}

/// Builds the residuals of a STRESS case from LSNULL's projected random vector `zp` (one entry
/// per displacement direction; `lens` gives each point's count), the drawn radius and the
/// design, drawing the outlier points from `cur` after the residual draws.
pub(crate) fn construct(
    qr: &Qr,
    zp: &[Hp],
    lens: &[usize],
    radius: Hp,
    design: StressDesign,
    cur: &mut Cursor,
) -> Result<Constructed, StressFail> {
    let n = lens.len();
    let nh = Hp::from_u64(n as u64);
    let pre_projection_rms = (design.rel_rms * radius).checked_finite()?;
    let ss = sq_norm(zp);
    let factor = (pre_projection_rms * (nh / ss)?.sqrt()?).checked_finite()?;
    let mut v: Vec<Hp> = zp.iter().map(|x| *x * factor).collect();
    let sp = spans(lens);
    let mut target = None;
    let mut iterations = 0;
    let mut pool_size = 0;
    let mut outlier_idx = Vec::new();
    let mut leverages = Vec::new();
    if design.outliers > 0 {
        leverages = point_leverages(qr, &sp)?;
        let low = low_leverage_pool(&leverages);
        let pool: Vec<u32> = if low.len() >= design.outliers as usize { low } else { (0..n as u32).collect() };
        pool_size = pool.len() as u32;
        outlier_idx = draw_outliers(cur, &pool, design.outliers)?;
        let (it, t) = reproject_outliers(qr, &mut v, &sp, &outlier_idx)?;
        iterations = it;
        target = Some(t);
    }
    let mut residuals = Vec::with_capacity(n);
    let mut total = Hp::ZERO;
    let mut found = Vec::with_capacity(outlier_idx.len());
    for j in 0..n as u32 {
        let w = point(&v, &sp, j)?;
        total = total + sq_norm(w);
        if outlier_idx.binary_search(&j).is_ok() {
            found.push((j, w.to_vec()));
        }
        residuals.push(w.to_vec());
    }
    let inlier = inlier_sq(&v, &sp, &outlier_idx)?;
    let rms = (total / nh)?.sqrt()?;
    let n_in = Hp::from_u64((n - outlier_idx.len()) as u64);
    let inlier_rms = (inlier / n_in)?.sqrt()?;
    let mut outliers = Vec::with_capacity(found.len());
    for (index, components) in found {
        let distance = sq_norm(&components).sqrt()?;
        let t = target.ok_or(HpError::Domain("outliers without a target"))?;
        let leverage = leverages.get(index as usize).copied().ok_or(HpError::Domain("outlier index out of range"))?;
        outliers.push(OutlierResidual {
            index,
            leverage,
            components,
            distance,
            kept: (distance / t)?,
            inlier_ratio: (distance / inlier_rms)?,
        });
    }
    let construction = StressConstruction {
        rel_rms: design.rel_rms,
        pre_projection_rms,
        target,
        pool_size,
        outliers,
        projection_iterations: iterations,
        rms,
        inlier_rms,
        inlier_rel_rms: (inlier_rms / radius)?,
    };
    Ok(Constructed { residuals, construction })
}

// ------------------------------------------------------------------ families

/// One generated STRESS case: the LSNULL-built case with its grid point and construction.
#[derive(Debug, Clone)]
pub struct StressCase {
    family: StressFamily,
    grid_index: usize,
    spec: StressSpec,
    case: GeneratedCase,
    construction: StressConstruction,
}

impl StressCase {
    pub fn family(&self) -> StressFamily {
        self.family
    }

    /// Index of the grid point in [`StressFamily::grid`].
    pub fn grid_index(&self) -> usize {
        self.grid_index
    }

    /// The grid point.
    pub fn spec(&self) -> StressSpec {
        self.spec
    }

    /// The case: record, points, points blob and certificates (LSNULL's optimality checks).
    pub fn case(&self) -> &GeneratedCase {
        &self.case
    }

    /// How the residuals were built: base RMS, outliers and their residuals.
    pub fn construction(&self) -> &StressConstruction {
        &self.construction
    }
}

/// The generation report of one family: every case, grid point by grid point, and how many
/// grid points were checked (always the whole grid: a STRESS family skips nothing, every
/// refusal fails the call).
#[derive(Debug, Clone)]
pub struct StressReport {
    family: StressFamily,
    seed: u64,
    cases_per_point: u32,
    cases: Vec<StressCase>,
    grid_points_checked: usize,
}

impl StressReport {
    pub fn family(&self) -> StressFamily {
        self.family
    }

    pub fn seed(&self) -> u64 {
        self.seed
    }

    pub fn cases_per_point(&self) -> u32 {
        self.cases_per_point
    }

    /// Generated cases in grid order.
    pub fn cases(&self) -> &[StressCase] {
        &self.cases
    }

    /// Grid points checked (and generated).
    pub fn grid_points_checked(&self) -> usize {
        self.grid_points_checked
    }
}

/// The checks [`generate`] makes before building anything: the parameter checks,
/// `1 <= cases_per_point <= MAX_CASES`, and at most `MAX_TOTAL_POINTS` points over the grid.
pub fn check_family(family: StressFamily, params: &StressParams, cases_per_point: u32) -> Result<(), LsError> {
    params.validate(family)?;
    check_batch(family.base(), &params.base_params(), cases_per_point)?;
    let total = family.grid().len() as u64 * u64::from(cases_per_point) * u64::from(params.n_points);
    if total > MAX_TOTAL_POINTS {
        return Err(LsError::DegenerateFamilyParams {
            case: None,
            field: "n_cases",
            reason: format!("grid points * cases_per_point * n_points must be at most {MAX_TOTAL_POINTS}, got {total}"),
        });
    }
    Ok(())
}

/// Generates `cases_per_point` cases at every grid point of `family` for `seed`. Fails closed on
/// the first case that cannot be built; no partial report is returned.
pub fn generate(
    family: StressFamily,
    params: &StressParams,
    seed: u64,
    cases_per_point: u32,
) -> Result<StressReport, LsError> {
    check_family(family, params, cases_per_point)?;
    let n_grid = family.grid().len();
    let mut cases = Vec::new();
    for grid_index in 0..n_grid {
        for case_index in 0..cases_per_point {
            cases.push(generate_point(family, params, seed, grid_index, case_index)?);
        }
    }
    Ok(StressReport { family, seed, cases_per_point, cases, grid_points_checked: n_grid })
}

/// Builds case `case_index` (`< MAX_CASES`) of grid point `grid_index` of `family` for `seed`.
pub fn generate_point(
    family: StressFamily,
    params: &StressParams,
    seed: u64,
    grid_index: usize,
    case_index: u32,
) -> Result<StressCase, LsError> {
    params.validate(family)?;
    let grid = family.grid();
    let Some(&spec) = grid.get(grid_index) else {
        return Err(LsError::DegenerateFamilyParams {
            case: None,
            field: "grid_index",
            reason: format!("{family} has {} grid points, got index {grid_index}", grid.len()),
        });
    };
    if case_index >= MAX_CASES {
        return Err(LsError::DegenerateFamilyParams {
            case: Some(case_index),
            field: "index",
            reason: format!("case index must be below {MAX_CASES}"),
        });
    }
    let rel_rms = Hp::parse_decimal(spec.rel_rms).map_err(|error| LsError::Hp { case: case_index, error })?;
    let variant = Variant {
        name: family.name(),
        stream: family.stream(grid_index),
        case_tag: format!("seed{seed}-{}", spec.tag()),
        sampling: Sampling::Full,
        meta: format!(" rel_rms={}", spec.rel_rms),
        source: SOURCE,
        skip_ill_posed: false,
        residuals: Residuals::Stress(StressDesign { rel_rms, outliers: spec.outliers }),
    };
    let not_built = |reason: &str| LsError::ConstructionNotOptimal { case: case_index, reason: reason.to_string() };
    match build_case(family.base(), &params.base_params(), seed, case_index, &variant)? {
        Built::Case(case, _) => {
            let construction = case.stress().cloned().ok_or_else(|| not_built("the stress construction is missing"))?;
            Ok(StressCase { family, grid_index, spec, case: *case, construction })
        }
        // Not reachable: a STRESS variant never runs the ill-posedness check.
        Built::IllPosed(_) => Err(not_built("the case is ill-posed")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hp(s: &str) -> Hp {
        Hp::parse_decimal(s).unwrap_or(Hp::OVERFLOW)
    }

    fn rows_of(rows: &[&[&str]]) -> Result<Qr, HpError> {
        let rows: Vec<Vec<Hp>> = rows.iter().map(|r| r.iter().map(|c| hp(c)).collect()).collect();
        Qr::factor(&rows)
    }

    fn close(a: Hp, b: Hp) -> bool {
        (a - b).abs() <= b.abs().scale_pow2(-230) + Hp::ONE.scale_pow2(-230)
    }

    /// `1000/9` times `s`.
    fn target_of(s_sq: Hp) -> Hp {
        ((s_sq.sqrt().unwrap_or(Hp::OVERFLOW) * Hp::from_u64(1000)) / Hp::from_u64(9)).unwrap_or(Hp::OVERFLOW)
    }

    /// The column space misses the outlier: one iteration sets it to 1000/9 times the inlier RMS
    /// (sqrt(4/5) from 0, the zero branch), the projection leaves it, and it is 111.1 > 100 times
    /// the realised inlier RMS.
    #[test]
    fn reprojection_meets_the_factor_when_the_column_space_misses_the_outlier() -> Result<(), StressFail> {
        let qr = rows_of(&[&["0"], &["0"], &["0"], &["0"], &["0"], &["1"]])?;
        let sp = spans(&[1, 1, 1, 1, 1, 1]);
        let mut v = [Hp::ZERO, hp("1"), hp("-1"), hp("1"), hp("-1"), Hp::ZERO];
        let (it, target) = reproject_outliers(&qr, &mut v, &sp, &[0])?;
        assert_eq!(it, 1);
        assert!(close(target, target_of(hp("0.8"))), "{}", target.to_decimal_sig(10)?);
        assert!(close(v[0], target) && close(v[1], Hp::ONE) && close(v[5], Hp::ZERO));
        Ok(())
    }

    /// Two components per point (the circle): the point's norm is scaled to the target, its
    /// direction kept; the inlier RMS is sqrt(5/2).
    #[test]
    fn reprojection_scales_the_point_norm() -> Result<(), StressFail> {
        let qr = rows_of(&[&["0"], &["0"], &["0"], &["0"], &["0"], &["1"]])?;
        let sp = spans(&[2, 2, 2]);
        let mut v = [hp("3"), hp("-4"), hp("1"), hp("2"), Hp::ZERO, Hp::ZERO];
        let (it, target) = reproject_outliers(&qr, &mut v, &sp, &[0])?;
        assert_eq!(it, 1);
        assert!(close(target, target_of(hp("2.5"))));
        assert!(close(v[0] * Hp::from_u64(4) + v[1] * Hp::from_u64(3), Hp::ZERO), "direction kept");
        assert!(close((v[0] * v[0] + v[1] * v[1]).sqrt()?, target));
        Ok(())
    }

    /// An outlier on a coordinate the column space contains is projected to zero every time:
    /// after the 20-iteration cap it kept 0 of its target and is 0 times the inlier RMS.
    #[test]
    fn reprojection_of_a_coordinate_in_the_column_space_fails() -> Result<(), StressFail> {
        let qr = rows_of(&[&["1"], &["0"], &["0"]])?;
        let sp = spans(&[1, 1, 1]);
        let mut v = [Hp::ZERO, hp("1"), hp("-1")];
        let err = reproject_outliers(&qr, &mut v, &sp, &[0]);
        let Err(StressFail::Projection { iterations, point, kept, ratio: Some(ratio) }) = err else {
            return Err(StressFail::Hp(HpError::Domain("expected a projection failure")));
        };
        assert_eq!((iterations, point), (MAX_PROJECTION_ITERATIONS, 0));
        assert!(kept.is_zero() && ratio.is_zero());
        let e = StressFail::Projection { iterations, point, kept, ratio: Some(ratio) }.into_ls_error(7);
        assert_eq!(e.code(), "outlier_projection_failed");
        assert_eq!(
            e.to_string(),
            "outlier_projection_failed: case 7: outlier point 0 keeps 0.00e+00 of its target magnitude and is \
             0.00e+00 times the inlier RMS after 20 re-projections"
        );
        Ok(())
    }

    /// Leverage 9/10 with one inlier: every projection hands most of the outlier to the inlier,
    /// which then sets a larger target; the outlier stays near a third of the inlier, and the
    /// failure names the outlier with what it kept and its ratio. With two failing outliers the
    /// one with the smaller distance is named (here the one the column space contains).
    #[test]
    fn reprojection_fails_when_the_inliers_absorb_the_outlier() -> Result<(), StressFail> {
        let qr = rows_of(&[&["3"], &["1"]])?;
        let sp = spans(&[1, 1]);
        let mut v = [hp("1"), hp("-3")];
        let err = reproject_outliers(&qr, &mut v, &sp, &[0]);
        let Err(StressFail::Projection { iterations, point, kept, ratio: Some(ratio) }) = err else {
            return Err(StressFail::Hp(HpError::Domain("expected a projection failure")));
        };
        assert_eq!((iterations, point), (MAX_PROJECTION_ITERATIONS, 0));
        assert!(kept < hp("0.9") && ratio < Hp::ONE, "{} {}", kept.to_decimal_sig(4)?, ratio.to_decimal_sig(4)?);
        // Columns (3, 0, 1, 0, 0) and e_1: point 1 is projected to 0, point 0 keeps some.
        let qr = rows_of(&[&["3", "0"], &["0", "1"], &["1", "0"], &["0", "0"], &["0", "0"]])?;
        let sp = spans(&[1, 1, 1, 1, 1]);
        let mut v = [Hp::ZERO, Hp::ZERO, Hp::ZERO, hp("1"), hp("-1")];
        let err = reproject_outliers(&qr, &mut v, &sp, &[0, 1]);
        assert!(matches!(err, Err(StressFail::Projection { point: 1, kept, .. }) if kept.is_zero()), "{err:?}");
        // No inlier at all is refused before any projection.
        let mut v = [hp("1"), hp("-3")];
        let err = reproject_outliers(&qr, &mut v, &spans(&[1, 1]), &[0, 1]);
        assert_eq!(err, Err(StressFail::Hp(HpError::Domain("no inlier points"))));
        // Vanished inlier residuals are refused (no target can be set from them).
        let qr = rows_of(&[&["0"], &["1"]])?;
        let mut v = [hp("1"), Hp::ZERO];
        let err = reproject_outliers(&qr, &mut v, &spans(&[1, 1]), &[0]);
        assert_eq!(err, Err(StressFail::Hp(HpError::Domain("the inlier residuals vanished"))));
        Ok(())
    }

    /// The acceptance rule at both exact boundaries: 100^2 d^2 >= 90^2 t^2 and
    /// n_in d^2 >= 100^2 sum_inliers.
    #[test]
    fn outlier_rule_boundaries() {
        let tiny = Hp::ONE.scale_pow2(-200);
        let one = Hp::ONE;
        // Keep rule (no inlier energy).
        assert!(outlier_ok(Hp::from_u64(81), Hp::from_u64(100), Hp::ZERO, one));
        assert!(!outlier_ok(Hp::from_u64(81) - tiny, Hp::from_u64(100), Hp::ZERO, one));
        // Factor rule (no target).
        assert!(outlier_ok(Hp::from_u64(10_000), Hp::ZERO, one, one));
        assert!(!outlier_ok(Hp::from_u64(10_000) - tiny, Hp::ZERO, one, one));
        assert!(outlier_ok(Hp::from_u64(10_000), Hp::ZERO, Hp::from_u64(4), Hp::from_u64(4)));
        assert!(!outlier_ok(Hp::from_u64(10_000), Hp::ZERO, Hp::from_u64(5), Hp::from_u64(4)));
        // Both must hold.
        assert!(!outlier_ok(Hp::from_u64(10_000), Hp::from_u64(1_000_000), one, one));
    }

    /// Leverages are the projector's diagonal (summing to the rank), per point over its components.
    #[test]
    fn leverages_and_the_low_leverage_pool() -> Result<(), HpError> {
        let h = rows_of(&[&["1"], &["1"]])?.leverages();
        assert!(close(h[0], hp("0.5")) && close(h[1], hp("0.5")));
        let h = rows_of(&[&["3"], &["1"]])?.leverages();
        assert!(close(h[0], hp("0.9")) && close(h[1], hp("0.1")));
        let h = rows_of(&[&["1", "0"], &["0", "0"], &["0", "1"], &["0", "0"]])?.leverages();
        assert!(close(h[0], Hp::ONE) && close(h[1], Hp::ZERO) && close(h[2], Hp::ONE) && close(h[3], Hp::ZERO));
        let qr = rows_of(&[&["1"], &["1"], &["0"], &["0"]])?;
        let p = point_leverages(&qr, &spans(&[2, 2]))?;
        assert!(close(p[0], Hp::ONE) && close(p[1], Hp::ZERO));
        // Pool: at most 17/16 of the mean, inclusive.
        let lev = |v: &[u64]| v.iter().map(|x| Hp::from_u64(*x)).collect::<Vec<Hp>>();
        assert_eq!(low_leverage_pool(&lev(&[1, 1, 1, 1])), [0, 1, 2, 3]);
        assert_eq!(low_leverage_pool(&lev(&[17, 15, 16, 16])), [0, 1, 2, 3]);
        assert_eq!(low_leverage_pool(&lev(&[18, 14, 16, 16])), [1, 2, 3]);
        assert_eq!(low_leverage_pool(&lev(&[10, 20, 50, 20])), [0, 1, 3]);
        Ok(())
    }

    /// Outlier draws: k distinct sorted pool entries, reproducible, and refused for k > pool.
    #[test]
    fn outlier_draws_are_distinct_sorted_and_bounded() -> Result<(), HpError> {
        use fid_num::rng::Address;
        let pool: Vec<u32> = (0..16).map(|i| 3 * i + 1).collect();
        let mut cur = Cursor::new(Address { seed: 3, stream: 99 }, 7);
        let a = draw_outliers(&mut cur, &pool, 5)?;
        let mut again = Cursor::new(Address { seed: 3, stream: 99 }, 7);
        assert_eq!(draw_outliers(&mut again, &pool, 5)?, a);
        assert_eq!(a.len(), 5);
        assert!(a.windows(2).all(|w| w[0] < w[1]) && a.iter().all(|i| pool.contains(i)), "{a:?}");
        assert_eq!(draw_outliers(&mut cur, &[9, 2, 5], 3)?, [2, 5, 9]);
        assert!(draw_outliers(&mut cur, &pool, 0)?.is_empty());
        assert_eq!(draw_outliers(&mut cur, &[1, 2], 3), Err(HpError::Domain("more outliers than points")));
        Ok(())
    }

    /// Index helpers refuse out-of-range points instead of panicking.
    #[test]
    fn point_helpers_refuse_out_of_range() {
        let sp = spans(&[1, 2]);
        assert_eq!(sp, [(0, 1), (1, 2)]);
        let v = [Hp::ONE, Hp::ONE];
        assert_eq!(point(&v, &sp, 2), Err(HpError::Domain("outlier index out of range")));
        assert_eq!(point(&v, &sp, 1), Err(HpError::Domain("residual vector shorter than its points")));
        let mut w = v;
        assert!(point_mut(&mut w, &sp, 5).is_err());
        assert!(inlier_sq(&v, &sp, &[0]).is_err());
    }

    /// The longest provenance method a valid call can produce with values in `[1e-99, 1e99]` fits
    /// `rdl-dataset/v1`'s 512 bytes (510): the longest family name, 1000 points, an extent with a
    /// long decimal expansion, case 9998 and five two-component outliers at three-digit indices
    /// with negative components. A value outside that range would print a longer exponent; such
    /// a record is refused with `record_invalid`, never truncated.
    #[test]
    fn longest_method_fits_the_record_text_limit() -> Result<(), HpError> {
        let comp = hp("-1.234567e-99");
        let o = |i| OutlierResidual {
            index: i,
            leverage: Hp::ONE,
            components: vec![comp, comp],
            distance: Hp::ONE,
            kept: Hp::ONE,
            inlier_ratio: Hp::ONE,
        };
        let c = StressConstruction {
            rel_rms: hp(OUTLIER_REL_RMS),
            pre_projection_rms: comp.abs(),
            target: Some(Hp::ONE),
            pool_size: 1000,
            outliers: (995..1000).map(o).collect(),
            projection_iterations: 1,
            rms: Hp::ONE,
            inlier_rms: Hp::ONE,
            inlier_rel_rms: comp.abs(),
        };
        let meta = format!(" rel_rms={OUTLIER_REL_RMS}{}", c.metadata_suffix()?);
        let rms_text = format!("pre_projection_rms_m={}", c.pre_projection_rms().to_decimal_sig(METADATA_DIGITS)?);
        // Displays with 24 characters (`0.0000033333333333333335`), about the longest an extent
        // in [1e-6, 1e6] m can take.
        let extent = 1e-5 / 3.0;
        let m = crate::ls::method_text("ls.cylinder.outlier", 1000, &rms_text, extent, MAX_CASES - 1, &meta);
        assert!(m.len() <= fid_rdl::record::MAX_TEXT, "{} bytes: {m}", m.len());
        assert!(m.contains(" inlier_rel_rms=1.234567e-99 constructed_outliers=995:"), "{m}");
        assert!(m.ends_with(",999:-1.234567e-99/-1.234567e-99"), "{m}");
        assert_eq!(m.len(), 510);
        Ok(())
    }
}
