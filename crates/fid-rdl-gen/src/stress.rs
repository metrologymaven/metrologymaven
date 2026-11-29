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
//! - the feature size is the drawn radius `r`; the base RMS is `rms_base = rel_rms * r`, and
//!   the projected random vector is scaled to that RMS over the points (as LSNULL scales it to
//!   the caller's RMS);
//! - outlier families then draw the outlier points after the residual draws: a partial
//!   Fisher-Yates shuffle of `0..n` with `Cursor::below`, the first `k` entries, sorted;
//! - each outlier point's residual (its one or two components along the displacement
//!   directions) is scaled to the target magnitude `100 rms_base` (a zero residual becomes
//!   `(target, 0)`), and the whole vector is projected onto the complement again; this repeats
//!   until, after a projection, every outlier keeps at least 90 % of the target
//!   (`100 |w|^2 >= 81 target^2`, decided in [`Hp`]), at most [`MAX_PROJECTION_ITERATIONS`]
//!   times, else `outlier_projection_failed` names the outlier that kept least (ties: the
//!   lowest point index) and what it kept. The vector written is the last projection, so it is
//!   in the complement whatever the outlier magnitudes are.
//!
//! These cases test the conditioning and convergence of fits, not outlier rejection.
//!
//! Every record carries its metadata (REQ-002) in the record ID's case segment
//! (`rdl:G/fit.circle3.ls/seed3-rel1em7/0001`, `seed3-out3`) and at the end of the provenance
//! method: `rms_base_m=<rms_base>` in place of LSNULL's `rms_m`, then ` rel_rms=<grid value>`
//! and, for outlier families, ` outliers=<index>:<residual>,...` with each outlier's residual
//! components (two for the circle: radial and axial, separated by `/`) to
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
/// An outlier's target magnitude is this many times the base RMS.
pub const OUTLIER_FACTOR: u64 = 100;
/// An outlier must keep at least this percentage of its target magnitude after a projection.
pub const KEEP_PERCENT: u64 = 90;
/// Largest number of scale-and-project iterations (`outlier_projection_failed` beyond it).
pub const MAX_PROJECTION_ITERATIONS: u32 = 20;
/// Base relative RMS of the outlier families (a fixed design value).
pub const OUTLIER_REL_RMS: &str = "1e-5";
/// Outlier families need at least this many points per outlier of their largest grid value,
/// so outliers are at most half the points.
pub const POINTS_PER_OUTLIER: u32 = 2;
/// Significant digits of the base RMS and outlier residuals written into the provenance method.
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

    /// Smallest accepted `n_points`: the base family's, and for outlier families
    /// [`POINTS_PER_OUTLIER`] times the largest outlier count (10).
    pub fn min_points(self) -> u32 {
        let most = self.grid().iter().map(|s| s.outliers).max().unwrap_or(0);
        self.base().min_points().max(POINTS_PER_OUTLIER * most)
    }

    /// Default parameters: the base family's point count (16, 20 or 24) and extent 0.1 m.
    pub fn default_params(self) -> StressParams {
        let base = self.base().default_params();
        StressParams { n_points: base.n_points, extent: base.extent }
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

/// One outlier point: its index, its constructed residual components along the displacement
/// directions, its orthogonal distance at the chosen solution and the fraction of the target
/// magnitude it kept.
#[derive(Debug, Clone, PartialEq)]
pub struct OutlierResidual {
    index: u32,
    components: Vec<Hp>,
    distance: Hp,
    kept: Hp,
}

impl OutlierResidual {
    /// Point index (0-based, as in the points blob).
    pub fn index(&self) -> u32 {
        self.index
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

    /// `distance / target`; at least 0.9.
    pub fn kept(&self) -> Hp {
        self.kept
    }
}

/// How a STRESS case's residuals were built.
#[derive(Debug, Clone, PartialEq)]
pub struct StressConstruction {
    rel_rms: Hp,
    rms_base: Hp,
    target: Option<Hp>,
    outliers: Vec<OutlierResidual>,
    projection_iterations: u32,
    rms: Hp,
    inlier_rms: Hp,
}

impl StressConstruction {
    /// The grid's relative RMS.
    pub fn rel_rms(&self) -> Hp {
        self.rel_rms
    }

    /// `rel_rms * r`, `r` the drawn radius.
    pub fn rms_base(&self) -> Hp {
        self.rms_base
    }

    /// Target magnitude of every outlier (`100 rms_base`); `None` for noise families.
    pub fn target(&self) -> Option<Hp> {
        self.target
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

    /// RMS over the points that are not outliers.
    pub fn inlier_rms(&self) -> Hp {
        self.inlier_rms
    }

    /// The outlier part of the provenance method: ` outliers=3:1.234567e-04,9:...` (empty for
    /// noise families).
    pub fn metadata_suffix(&self) -> Result<String, HpError> {
        if self.outliers.is_empty() {
            return Ok(String::new());
        }
        let mut parts = Vec::with_capacity(self.outliers.len());
        for o in &self.outliers {
            let mut comps = Vec::with_capacity(o.components.len());
            for c in &o.components {
                comps.push(c.to_decimal_sig(METADATA_DIGITS)?);
            }
            parts.push(format!("{}:{}", o.index, comps.join("/")));
        }
        Ok(format!(" outliers={}", parts.join(",")))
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
    Projection { iterations: u32, point: u32, kept: Hp },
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
            StressFail::Projection { iterations, point, kept } => {
                LsError::OutlierProjectionFailed { case, iterations, point, kept }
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

/// The 90 % rule on squared magnitudes: `100 |w|^2 >= 81 target^2`, decided in [`Hp`] (each
/// side rounded once, relative `2^-256`).
pub(crate) fn keeps_target(w_sq: Hp, target_sq: Hp) -> bool {
    let keep = Hp::from_u64(KEEP_PERCENT);
    Hp::from_u64(100 * 100) * w_sq >= keep * keep * target_sq
}

/// `k` distinct point indices of `0..n` from `cur`: a partial Fisher-Yates shuffle with
/// `Cursor::below`, the first `k` entries, sorted.
pub(crate) fn draw_outliers(cur: &mut Cursor, n: u32, k: u32) -> Result<Vec<u32>, HpError> {
    if k > n {
        return Err(HpError::Domain("more outliers than points"));
    }
    let mut idx: Vec<u32> = (0..n).collect();
    for i in 0..k {
        let span = u64::from(n - i);
        let off = cur.below(span).map_err(|_| HpError::Domain("rng.below refused its range"))?;
        let j = u64::from(i) + off;
        let (iu, ju) = (i as usize, j as usize);
        if iu < idx.len() && ju < idx.len() {
            idx.swap(iu, ju);
        }
    }
    let mut out: Vec<u32> = idx.into_iter().take(k as usize).collect();
    out.sort_unstable();
    Ok(out)
}

/// Scales each outlier's residual to `target` and projects the whole vector onto the
/// complement, until every outlier keeps at least 90 % of `target` after a projection.
/// Returns the iterations taken; `v` is left as the last projection.
pub(crate) fn reproject_outliers(
    qr: &Qr,
    v: &mut [Hp],
    spans: &[(usize, usize)],
    outliers: &[u32],
    target: Hp,
) -> Result<u32, StressFail> {
    let target_sq = target * target;
    let mut worst = (0u32, Hp::ZERO);
    for iteration in 1..=MAX_PROJECTION_ITERATIONS {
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
        // The failing outlier that kept least (ties: the lowest index, the first in order).
        let mut failing: Option<(u32, Hp)> = None;
        for &j in outliers {
            let w_sq = sq_norm(point(v, spans, j)?);
            if !keeps_target(w_sq, target_sq) && failing.map_or(true, |(_, least)| w_sq < least) {
                failing = Some((j, w_sq));
            }
        }
        match failing {
            None => return Ok(iteration),
            Some(f) => worst = f,
        }
    }
    let kept = (worst.1.sqrt()? / target)?;
    Err(StressFail::Projection { iterations: MAX_PROJECTION_ITERATIONS, point: worst.0, kept })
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
    let rms_base = (design.rel_rms * radius).checked_finite()?;
    let ss = sq_norm(zp);
    let factor = (rms_base * (nh / ss)?.sqrt()?).checked_finite()?;
    let mut v: Vec<Hp> = zp.iter().map(|x| *x * factor).collect();
    let sp = spans(lens);
    let outlier_idx = draw_outliers(cur, n as u32, design.outliers)?;
    let mut target = None;
    let mut iterations = 0;
    if !outlier_idx.is_empty() {
        let t = (rms_base * Hp::from_u64(OUTLIER_FACTOR)).checked_finite()?;
        iterations = reproject_outliers(qr, &mut v, &sp, &outlier_idx, t)?;
        target = Some(t);
    }
    let mut residuals = Vec::with_capacity(n);
    let mut total = Hp::ZERO;
    let mut inlier = Hp::ZERO;
    let mut outliers = Vec::with_capacity(outlier_idx.len());
    for j in 0..n as u32 {
        let w = point(&v, &sp, j)?;
        let w_sq = sq_norm(w);
        total = total + w_sq;
        match (outlier_idx.binary_search(&j), target) {
            (Ok(_), Some(t)) => {
                let distance = w_sq.sqrt()?;
                outliers.push(OutlierResidual { index: j, components: w.to_vec(), distance, kept: (distance / t)? });
            }
            _ => inlier = inlier + w_sq,
        }
        residuals.push(w.to_vec());
    }
    let rms = (total / nh)?.sqrt()?;
    let n_in = Hp::from_u64((n - outliers.len()) as u64);
    let inlier_rms = (inlier / n_in)?.sqrt()?;
    let construction = StressConstruction {
        rel_rms: design.rel_rms,
        rms_base,
        target,
        outliers,
        projection_iterations: iterations,
        rms,
        inlier_rms,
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

    /// A single-column Jacobian `col` (one residual component per point).
    fn qr_of(col: &[&str]) -> Result<Qr, HpError> {
        let rows: Vec<Vec<Hp>> = col.iter().map(|c| vec![hp(c)]).collect();
        Qr::factor(&rows)
    }

    fn close(a: Hp, b: &str) -> bool {
        (a - hp(b)).abs() < hp("1e-70")
    }

    /// Column (1, 1): the projection subtracts the mean, so an outlier's gap to the target
    /// halves every iteration from (0, 0): it keeps 0.5, 0.75, 0.875, 0.9375 -> done after 4.
    /// The zero start takes the `(target, 0)` branch.
    #[test]
    fn reprojection_converges_at_leverage_one_half() -> Result<(), StressFail> {
        let qr = qr_of(&["1", "1"])?;
        let sp = spans(&[1, 1]);
        let mut v = [Hp::ZERO, Hp::ZERO];
        let it = reproject_outliers(&qr, &mut v, &sp, &[0], hp("10"))?;
        assert_eq!(it, 4);
        assert!(close(v[0], "9.375") && close(v[1], "-9.375"), "{v:?}");
        // A negative start keeps its sign: from (-8, 8) the gap 2 halves once to (-9, 9), which
        // keeps exactly 90 % (the boundary is accepted up to the rounding of the projection).
        let mut v = [hp("-8"), hp("8")];
        let it = reproject_outliers(&qr, &mut v, &sp, &[0], hp("10"))?;
        assert!(it <= 2, "{it}");
        assert!(v[0] < Hp::ZERO);
        Ok(())
    }

    /// Column (3, 1): leverage 9/10 on the outlier, so after `i` iterations it keeps
    /// `1 - 0.9^i`; 0.9^20 = 0.1216 > 0.1, so 20 iterations are not enough (22 would be) and the
    /// construction fails, naming the outlier and what it kept (0.8784).
    #[test]
    fn reprojection_fails_after_the_iteration_cap() -> Result<(), StressFail> {
        let qr = qr_of(&["3", "1"])?;
        let sp = spans(&[1, 1]);
        let mut v = [Hp::ZERO, Hp::ZERO];
        let err = reproject_outliers(&qr, &mut v, &sp, &[0], Hp::ONE);
        let Err(StressFail::Projection { iterations, point, kept }) = err else {
            return Err(StressFail::Hp(HpError::Domain("expected a projection failure")));
        };
        assert_eq!((iterations, point), (MAX_PROJECTION_ITERATIONS, 0));
        // 1 - 0.9^20 = 0.878423345...
        assert!((kept - hp("0.87842334540943071")).abs() < hp("1e-15"), "{}", kept.to_decimal_sig(20)?);
        let msg = err_msg(StressFail::Projection { iterations, point, kept }.into_ls_error(7));
        assert_eq!(
            msg,
            "outlier_projection_failed: case 7: outlier point 0 keeps 8.78e-01 of its target magnitude after 20 \
             re-projections"
        );
        Ok(())
    }

    fn err_msg(e: LsError) -> String {
        assert_eq!(e.code(), "outlier_projection_failed");
        e.to_string()
    }

    /// An outlier on a coordinate the column space contains is projected to zero every time:
    /// it keeps 0; with two such outliers the failure names the lowest index (tie).
    #[test]
    fn reprojection_of_a_coordinate_in_the_column_space_fails() -> Result<(), StressFail> {
        let rows =
            [vec![Hp::ONE, Hp::ZERO], vec![Hp::ZERO, Hp::ZERO], vec![Hp::ZERO, Hp::ONE], vec![Hp::ZERO, Hp::ZERO]];
        let qr = Qr::factor(&rows)?;
        let sp = spans(&[1, 1, 1, 1]);
        let mut v = [Hp::ZERO, hp("1"), Hp::ZERO, hp("-1")];
        let err = reproject_outliers(&qr, &mut v, &sp, &[0, 2], Hp::ONE);
        assert!(
            matches!(err, Err(StressFail::Projection { iterations: MAX_PROJECTION_ITERATIONS, point: 0, kept })
                if kept.is_zero()),
            "{err:?}"
        );
        // The least-kept failing outlier is named, not the first: with columns (3, 0, 1, 0) and
        // e_1, point 0 keeps 1 - 0.9^20 = 0.878 and point 1 nothing; both fail, point 1 is named.
        let rows =
            [vec![hp("3"), Hp::ZERO], vec![Hp::ZERO, Hp::ONE], vec![Hp::ONE, Hp::ZERO], vec![Hp::ZERO, Hp::ZERO]];
        let qr = Qr::factor(&rows)?;
        let mut v = [Hp::ZERO, Hp::ZERO, Hp::ZERO, Hp::ZERO];
        let err = reproject_outliers(&qr, &mut v, &sp, &[0, 1], Hp::ONE);
        assert!(matches!(err, Err(StressFail::Projection { point: 1, kept, .. }) if kept.is_zero()), "{err:?}");
        Ok(())
    }

    /// Two components per point (the circle): the point's norm is scaled, its direction kept.
    #[test]
    fn reprojection_scales_the_point_norm() -> Result<(), StressFail> {
        // Column space spanned by an inlier coordinate only: the outlier is untouched.
        let rows = [vec![Hp::ZERO], vec![Hp::ZERO], vec![Hp::ONE], vec![Hp::ZERO]];
        let qr = Qr::factor(&rows)?;
        let sp = spans(&[2, 2]);
        let mut v = [hp("3"), hp("-4"), hp("1"), hp("2")];
        let it = reproject_outliers(&qr, &mut v, &sp, &[0], hp("10"))?;
        assert_eq!(it, 1);
        assert!(close(v[0], "6") && close(v[1], "-8") && close(v[2], "0") && close(v[3], "2"), "{v:?}");
        Ok(())
    }

    /// The 90 % rule at its exact boundary: 100 |w|^2 >= 81 t^2.
    #[test]
    fn keep_rule_boundary() {
        let t2 = Hp::from_u64(100);
        assert!(keeps_target(Hp::from_u64(81), t2));
        assert!(!keeps_target(Hp::from_u64(81) - Hp::ONE.scale_pow2(-200), t2));
        assert!(keeps_target(Hp::from_u64(82), t2));
        assert!(!keeps_target(Hp::ZERO, t2));
        assert!(keeps_target(Hp::ZERO, Hp::ZERO));
    }

    /// Outlier draws: k distinct sorted indices below n, reproducible, and refused for k > n.
    #[test]
    fn outlier_draws_are_distinct_sorted_and_bounded() -> Result<(), HpError> {
        use fid_num::rng::Address;
        let mut cur = Cursor::new(Address { seed: 3, stream: 99 }, 7);
        let a = draw_outliers(&mut cur, 16, 5)?;
        let mut again = Cursor::new(Address { seed: 3, stream: 99 }, 7);
        assert_eq!(draw_outliers(&mut again, 16, 5)?, a);
        assert_eq!(a.len(), 5);
        assert!(a.windows(2).all(|w| w[0] < w[1]) && a.iter().all(|&i| i < 16), "{a:?}");
        assert_eq!(draw_outliers(&mut cur, 3, 3)?, [0, 1, 2]);
        assert!(draw_outliers(&mut cur, 4, 0)?.is_empty());
        assert_eq!(draw_outliers(&mut cur, 2, 3), Err(HpError::Domain("more outliers than points")));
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
    }

    /// The longest provenance method a valid call can produce fits `rdl-dataset/v1`'s 512 bytes:
    /// the longest family name, 1000 points, an extent with a long decimal expansion, case 9998
    /// and five two-component outliers at three-digit indices with negative components.
    #[test]
    fn longest_method_fits_the_record_text_limit() -> Result<(), HpError> {
        let comp = hp("-1.234567e-104");
        let c = StressConstruction {
            rel_rms: hp(OUTLIER_REL_RMS),
            rms_base: hp("1.234567e-104"),
            target: Some(Hp::ONE),
            outliers: (995..1000)
                .map(|i| OutlierResidual { index: i, components: vec![comp, comp], distance: Hp::ONE, kept: Hp::ONE })
                .collect(),
            projection_iterations: 1,
            rms: Hp::ONE,
            inlier_rms: Hp::ONE,
        };
        let meta = format!(" rel_rms={OUTLIER_REL_RMS}{}", c.metadata_suffix()?);
        let rms_text = format!("rms_base_m={}", c.rms_base().to_decimal_sig(METADATA_DIGITS)?);
        // Displays with 24 characters (`0.0000033333333333333335`), about the longest an extent
        // in [1e-6, 1e6] m can take.
        let extent = 1e-5 / 3.0;
        let m = crate::ls::method_text("ls.cylinder.outlier", 1000, &rms_text, extent, MAX_CASES - 1, &meta);
        assert!(m.len() <= fid_rdl::record::MAX_TEXT, "{} bytes: {m}", m.len());
        assert!(m.ends_with(",999:-1.234567e-104/-1.234567e-104"), "{m}");
        Ok(())
    }
}
