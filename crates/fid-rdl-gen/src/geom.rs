//! Partial-coverage and extreme-aspect-ratio families (spec node `UNC.RDL.GEN.GEOM`).
//!
//! Five families reuse the `UNC.RDL.GEN.LSNULL` null-space construction ([`crate::ls`]) with
//! restricted sampling domains, so every reference stays exact by construction:
//!
//! | family | base | grid parameter | grid |
//! |---|---|---|---|
//! | `ls.circle.partial` | `ls.circle` | `coverage_deg` (arc) | 5, 10, 30, 90, 180 |
//! | `ls.sphere.cap` | `ls.sphere` | `coverage_deg` (cap apex angle) | 5, 10, 30, 90, 180 |
//! | `ls.cylinder.partial` | `ls.cylinder` | `coverage_deg` (arc about the axis) | 5, 10, 30, 90, 180 |
//! | `ls.cylinder.aspect` | `ls.cylinder` | `aspect_ld` (length / diameter) | 0.05, 0.2, 1, 5, 50 |
//! | `ls.cone.angle` | `ls.cone` | `half_angle_deg` | 1, 5, 20, 45, 80 |
//!
//! Sampling (the LSNULL draws are kept; only the point placement or one drawn value changes):
//! - arc of coverage `theta`: point `j` of `n` at angle `(theta / 2) (2j / (n - 1) - 1)` from `e1`
//!   (endpoints included, so the points span exactly `theta`); the partial cylinder's axial
//!   position is LSNULL's centred position of index `(j p) mod n`, with `p` the smallest integer
//!   `>= max(1, floor(0.382 n))` coprime to `n`, so the points cover the whole patch;
//! - cap of apex angle `theta`: a cap axis is drawn after the LSNULL draws; point `j` lies at
//!   height `1 - (1 - cos(theta / 2)) (2j + 1) / (2n)` on that axis (equal-area rings) with
//!   LSNULL's golden-angle azimuth;
//! - aspect `L / D`: of the drawn radius `s` and the drawn half-length, the half-length becomes
//!   `s` and the radius `s / (L/D)` when `L/D >= 1`, otherwise the radius stays `s` and the
//!   half-length becomes `s (L/D)`; points as LSNULL's cylinder;
//! - cone half-angle: the grid value replaces the drawn half-angle; points as LSNULL's cone.
//!
//! Every record names its grid value twice (REQ-001): the record ID's case segment
//! (`rdl:G/fit.circle3.ls/seed2-cov5/0001`, `ld0p05` for an aspect of 0.05, `ha80` for 80
//! degrees) and the provenance method (`... coverage_deg=5`). `rdl-dataset/v1` has no other
//! metadata field.
//!
//! RNG: seed as given, stream `16 + 16 * family ordinal + grid index` (16..=95; LSNULL uses
//! 0..=5), case `k` of a grid point starts at index `k << 32`, so a case depends neither on how
//! many cases nor on which other grid points are generated.
//!
//! Ill-posed grid points (REQ-002): before `hp_refine` the condition of the refinement is
//! measured as the Frobenius condition number `kappa_F = |J S|_F |(J S)^+|_F` of the Jacobian
//! `J` of the rounded points at the chosen solution, column-scaled by the parameter scales `S`
//! (metres for positions and radii, 1 for tilts and angles). With `k <= 6` parameters,
//! `kappa_2 <= kappa_F <= k kappa_2` (`kappa_F^2` is the sum of `sigma_i^2` times the sum of
//! `sigma_i^-2`), so the rule over-skips: a point whose 2-norm condition is as low as `1e40 / k`
//! (`1.7e39` for `k = 6`) can be skipped. A grid point is skipped and listed as
//! `skipped_ill_posed` when, for any of its cases, the computed `kappa_F^2` exceeds
//! `1e80 (1 - 2^-64)` (see [`exceeds_condition_limit`]), when a Jacobian is rank deficient at
//! the QR floor at the construction or at the rounded points (`ls` QR: diagonal ratio at most
//! `2^-200`, so `kappa_2 > 1e60`), or when a QR inside `hp_refine` (floor `1e-65`) or a polish
//! step refuses rank. Every other refusal fails the whole generation, exactly as in LSNULL.

use std::fmt;

use crate::hp::{Hp, HpError};
use crate::ls::qr::Qr;
use crate::ls::{build_case, check_batch, scatter_step, Built, Family, FamilyParams, GeneratedCase, LsError};
use crate::ls::{Residuals, Sampling, Variant, MAX_CASES, MAX_TOTAL_POINTS};

/// Condition limit of REQ-002 (decimal; compared as `kappa_F^2 > CONDITION_LIMIT^2 (1 - 2^CONDITION_MARGIN_EXP)`).
pub const CONDITION_LIMIT: &str = "1e40";
/// The skip rule decides `kappa_F^2 > 1e80 (1 - 2^CONDITION_MARGIN_EXP)`. The margin is meant to
/// exceed the rounding error of the computed `kappa_F^2` near the limit, for which a first-order
/// estimate is about `k^3 kappa 2^-255 < 1e-33` relative for `kappa` near `1e40` and `k <= 6`
/// parameters (`[unverified]`: not proven here). Inside the margin a grid point is skipped
/// although its condition may be just below `1e40` (fail closed).
pub const CONDITION_MARGIN_EXP: i32 = -64;
/// First RNG stream of the GEOM families (LSNULL uses streams 0 to 5).
pub const STREAM_BASE: u64 = 16;
/// Streams per family: grid index `g < STREAMS_PER_FAMILY` takes stream `STREAM_BASE + 16 ordinal + g`.
pub const STREAMS_PER_FAMILY: u64 = 16;
/// Provenance source of every GEOM record.
pub const SOURCE: &str = "Metrology Maven fid-rdl-gen synthetic null-space generator (UNC.RDL.GEN.GEOM)";

/// One partial-coverage or extreme-aspect family.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum GeomFamily {
    CirclePartial,
    SphereCap,
    CylinderPartial,
    CylinderAspect,
    ConeAngle,
}

/// The declared parameter grid of a family (fixed design values; callers cannot override them).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GridSpec {
    /// Metadata key written into the provenance method (`coverage_deg`, `aspect_ld`, `half_angle_deg`).
    pub parameter: &'static str,
    /// Prefix of the grid tag in the record ID's case segment (`cov`, `ld`, `ha`).
    pub tag_prefix: &'static str,
    /// Grid values as exact decimals, in generation order.
    pub values: &'static [&'static str],
}

const COVERAGE_GRID: &[&str] = &["5", "10", "30", "90", "180"];
const ASPECT_GRID: &[&str] = &["0.05", "0.2", "1", "5", "50"];
const HALF_ANGLE_GRID: &[&str] = &["1", "5", "20", "45", "80"];

impl GeomFamily {
    /// Every family, in ordinal order.
    pub const ALL: [GeomFamily; 5] = [
        GeomFamily::CirclePartial,
        GeomFamily::SphereCap,
        GeomFamily::CylinderPartial,
        GeomFamily::CylinderAspect,
        GeomFamily::ConeAngle,
    ];

    /// Family name.
    pub fn name(self) -> &'static str {
        match self {
            GeomFamily::CirclePartial => "ls.circle.partial",
            GeomFamily::SphereCap => "ls.sphere.cap",
            GeomFamily::CylinderPartial => "ls.cylinder.partial",
            GeomFamily::CylinderAspect => "ls.cylinder.aspect",
            GeomFamily::ConeAngle => "ls.cone.angle",
        }
    }

    /// Exact family name lookup.
    pub fn parse(s: &str) -> Option<GeomFamily> {
        GeomFamily::ALL.into_iter().find(|f| f.name() == s)
    }

    /// The LSNULL family whose construction (and record aim) this family uses.
    pub fn base(self) -> Family {
        match self {
            GeomFamily::CirclePartial => Family::Circle,
            GeomFamily::SphereCap => Family::Sphere,
            GeomFamily::CylinderPartial | GeomFamily::CylinderAspect => Family::Cylinder,
            GeomFamily::ConeAngle => Family::Cone,
        }
    }

    /// Ordinal (RNG stream block).
    pub fn ordinal(self) -> u64 {
        match self {
            GeomFamily::CirclePartial => 0,
            GeomFamily::SphereCap => 1,
            GeomFamily::CylinderPartial => 2,
            GeomFamily::CylinderAspect => 3,
            GeomFamily::ConeAngle => 4,
        }
    }

    /// The declared grid.
    pub fn grid(self) -> GridSpec {
        match self {
            GeomFamily::CirclePartial | GeomFamily::SphereCap | GeomFamily::CylinderPartial => {
                GridSpec { parameter: "coverage_deg", tag_prefix: "cov", values: COVERAGE_GRID }
            }
            GeomFamily::CylinderAspect => GridSpec { parameter: "aspect_ld", tag_prefix: "ld", values: ASPECT_GRID },
            GeomFamily::ConeAngle => {
                GridSpec { parameter: "half_angle_deg", tag_prefix: "ha", values: HALF_ANGLE_GRID }
            }
        }
    }

    /// Default parameters: the base family's (RMS 1 um, extent 0.1 m; 16, 20, 24, 24 or 30 points).
    pub fn default_params(self) -> FamilyParams {
        self.base().default_params()
    }

    /// RNG stream of grid point `grid_index`.
    pub fn stream(self, grid_index: usize) -> u64 {
        STREAM_BASE + STREAMS_PER_FAMILY * self.ordinal() + grid_index as u64
    }

    /// Sampling of grid value `value`.
    fn sampling(self, value: &str) -> Result<Sampling, HpError> {
        let v = Hp::parse_decimal(value)?;
        let radians = || Hp::pi() * v / Hp::from_u64(180);
        Ok(match self {
            GeomFamily::CirclePartial | GeomFamily::CylinderPartial => Sampling::Arc { coverage: radians()? },
            GeomFamily::SphereCap => Sampling::Cap { coverage: radians()? },
            GeomFamily::CylinderAspect => Sampling::Aspect { ld: v },
            GeomFamily::ConeAngle => Sampling::HalfAngle { alpha: radians()? },
        })
    }
}

impl fmt::Display for GeomFamily {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

/// Grid tag of a value in the record ID (`cov5`, `ld0p05`): the prefix and the decimal with `.` as `p`.
pub fn grid_tag(family: GeomFamily, value: &str) -> String {
    format!("{}{}", family.grid().tag_prefix, value.replace('.', "p"))
}

/// Why a grid point is ill-posed (REQ-002).
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum IllPosedReason {
    /// The computed Frobenius condition number of the scaled refinement Jacobian (its square
    /// exceeded `1e80 (1 - 2^-64)`).
    Condition { condition: Hp },
    /// The Jacobian at the construction is rank deficient at the QR floor.
    ConstructionRankDeficient,
    /// The scaled refinement Jacobian is rank deficient at the QR floor, or a QR inside the
    /// refinement or a polish step refused rank.
    RefinementRankDeficient,
}

impl fmt::Display for IllPosedReason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            IllPosedReason::Condition { condition } => write!(
                f,
                "refinement condition {} exceeds {CONDITION_LIMIT}",
                condition.to_decimal_sig(3).unwrap_or_else(|_| "not finite".to_string())
            ),
            IllPosedReason::ConstructionRankDeficient => {
                f.write_str("the Jacobian at the chosen solution is rank deficient")
            }
            IllPosedReason::RefinementRankDeficient => f.write_str("the refinement Jacobian is rank deficient"),
        }
    }
}

/// `kappa_F^2 = |J S|_F^2 |(J S)^+|_F^2` of the Jacobian rows `jac` column-scaled by `scales`,
/// or `None` when the Householder QR of `J S` refuses its rank (diagonal ratio at most
/// `2^-200`). Fails on a shape mismatch or a non-finite entry.
pub fn frobenius_condition_sq(jac: &[Vec<Hp>], scales: &[Hp]) -> Result<Option<Hp>, HpError> {
    let mut scaled = Vec::with_capacity(jac.len());
    let mut norm_sq = Hp::ZERO;
    for row in jac {
        if row.len() != scales.len() {
            return Err(HpError::Domain("Jacobian row and scales differ in length"));
        }
        let srow: Vec<Hp> = row.iter().zip(scales.iter()).map(|(a, s)| *a * *s).collect();
        for v in &srow {
            norm_sq = (norm_sq + *v * *v).checked_finite()?;
        }
        scaled.push(srow);
    }
    let qr = match Qr::factor(&scaled) {
        Ok(f) => f,
        Err(HpError::Singular) => return Ok(None),
        Err(other) => return Err(other),
    };
    Ok(Some((norm_sq * qr.inverse_frobenius_sq()?).checked_finite()?))
}

/// The REQ-002 skip rule on a computed `kappa_F^2`: `kappa_F^2 > 1e80 (1 - 2^-64)`, decided in [`Hp`].
pub fn exceeds_condition_limit(condition_sq: Hp) -> Result<bool, HpError> {
    let limit = Hp::parse_decimal(CONDITION_LIMIT)?;
    let threshold = limit * limit * (Hp::ONE - Hp::ONE.scale_pow2(CONDITION_MARGIN_EXP));
    Ok(condition_sq > threshold)
}

/// The condition check `build_case` runs before refining: `Ok(Ok(kappa_F))` for a well-posed
/// refinement, `Ok(Err(reason))` for an ill-posed one.
pub(crate) fn refinement_condition(jac: &[Vec<Hp>], scales: &[Hp]) -> Result<Result<Hp, IllPosedReason>, HpError> {
    match frobenius_condition_sq(jac, scales)? {
        None => Ok(Err(IllPosedReason::RefinementRankDeficient)),
        Some(c2) if exceeds_condition_limit(c2)? => Ok(Err(IllPosedReason::Condition { condition: c2.sqrt()? })),
        Some(c2) => Ok(Ok(c2.sqrt()?)),
    }
}

/// One generated GEOM case: the LSNULL-built case with its grid value and refinement condition.
#[derive(Debug, Clone)]
pub struct GeomCase {
    family: GeomFamily,
    grid_index: usize,
    grid_value: &'static str,
    case: GeneratedCase,
    condition: Hp,
}

impl GeomCase {
    pub fn family(&self) -> GeomFamily {
        self.family
    }

    /// Index of the grid point in [`GridSpec::values`].
    pub fn grid_index(&self) -> usize {
        self.grid_index
    }

    /// The grid value (coverage in degrees, aspect `L/D` or half-angle in degrees) as a decimal.
    pub fn grid_value(&self) -> &'static str {
        self.grid_value
    }

    /// The case: record, points, points blob and certificates.
    pub fn case(&self) -> &GeneratedCase {
        &self.case
    }

    /// Frobenius condition number of the scaled refinement Jacobian: between its 2-norm
    /// condition number and `k` times it (`k <= 6` parameters); below `1e40`.
    pub fn condition(&self) -> Hp {
        self.condition
    }
}

/// A skipped grid point: the case whose refinement was found ill-posed and why.
#[derive(Debug, Clone, PartialEq)]
pub struct SkippedIllPosed {
    family: GeomFamily,
    grid_index: usize,
    grid_value: &'static str,
    case_index: u32,
    reason: IllPosedReason,
}

impl SkippedIllPosed {
    /// Machine-readable code of every entry.
    pub const CODE: &'static str = "skipped_ill_posed";

    pub fn family(&self) -> GeomFamily {
        self.family
    }

    pub fn grid_index(&self) -> usize {
        self.grid_index
    }

    pub fn grid_value(&self) -> &'static str {
        self.grid_value
    }

    /// The first case of the grid point found ill-posed.
    pub fn case_index(&self) -> u32 {
        self.case_index
    }

    pub fn reason(&self) -> IllPosedReason {
        self.reason
    }
}

impl fmt::Display for SkippedIllPosed {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{}: {} {}={} case {}: {}",
            SkippedIllPosed::CODE,
            self.family,
            self.family.grid().parameter,
            self.grid_value,
            self.case_index,
            self.reason
        )
    }
}

/// Outcome of one grid point's case.
#[derive(Debug, Clone)]
pub enum PointOutcome {
    Case(Box<GeomCase>),
    Skipped(SkippedIllPosed),
}

/// The generation report of one family: generated cases in grid order, skipped grid points,
/// and how many grid points were checked.
#[derive(Debug, Clone)]
pub struct GeomReport {
    family: GeomFamily,
    seed: u64,
    cases_per_point: u32,
    cases: Vec<GeomCase>,
    skipped_ill_posed: Vec<SkippedIllPosed>,
    grid_points_checked: usize,
}

impl GeomReport {
    pub fn family(&self) -> GeomFamily {
        self.family
    }

    pub fn seed(&self) -> u64 {
        self.seed
    }

    pub fn cases_per_point(&self) -> u32 {
        self.cases_per_point
    }

    /// Generated cases, grid point by grid point (every case of a kept grid point).
    pub fn cases(&self) -> &[GeomCase] {
        &self.cases
    }

    /// Grid points skipped as ill-posed (`skipped_ill_posed`), in grid order.
    pub fn skipped_ill_posed(&self) -> &[SkippedIllPosed] {
        &self.skipped_ill_posed
    }

    /// Grid points checked: kept plus skipped, always the full grid.
    pub fn grid_points_checked(&self) -> usize {
        self.grid_points_checked
    }
}

/// The checks [`generate`] makes before building anything: the base family's parameter checks,
/// `1 <= cases_per_point <= MAX_CASES`, and at most `MAX_TOTAL_POINTS` points over the grid.
pub fn check_family(family: GeomFamily, params: &FamilyParams, cases_per_point: u32) -> Result<(), LsError> {
    let base = family.base();
    check_batch(base, params, cases_per_point)?;
    let total = family.grid().values.len() as u64 * u64::from(cases_per_point) * u64::from(params.n_points);
    if total > MAX_TOTAL_POINTS {
        return Err(LsError::DegenerateFamilyParams {
            case: None,
            field: "n_cases",
            reason: format!("grid points * cases_per_point * n_points must be at most {MAX_TOTAL_POINTS}, got {total}"),
        });
    }
    Ok(())
}

/// Generates `cases_per_point` cases at every grid point of `family` for `seed`. A grid point
/// with an ill-posed case is skipped as a whole (none of its cases is returned) and listed in
/// the report; every other refusal fails the whole call with no partial report.
pub fn generate(
    family: GeomFamily,
    params: &FamilyParams,
    seed: u64,
    cases_per_point: u32,
) -> Result<GeomReport, LsError> {
    check_family(family, params, cases_per_point)?;
    collect(family, seed, cases_per_point, |grid_index, case_index| {
        generate_point(family, params, seed, grid_index, case_index)
    })
}

/// The grid loop of [`generate`]: `point(grid_index, case_index)` builds one case; the first
/// skipped case of a grid point drops that whole grid point and lists it.
fn collect<F>(family: GeomFamily, seed: u64, cases_per_point: u32, mut point: F) -> Result<GeomReport, LsError>
where
    F: FnMut(usize, u32) -> Result<PointOutcome, LsError>,
{
    let n_grid = family.grid().values.len();
    let mut cases = Vec::new();
    let mut skipped = Vec::new();
    for grid_index in 0..n_grid {
        let mut point_cases = Vec::new();
        let mut skip = None;
        for case_index in 0..cases_per_point {
            match point(grid_index, case_index)? {
                PointOutcome::Case(c) => point_cases.push(*c),
                PointOutcome::Skipped(s) => {
                    skip = Some(s);
                    break;
                }
            }
        }
        match skip {
            Some(s) => skipped.push(s),
            None => cases.extend(point_cases),
        }
    }
    Ok(GeomReport { family, seed, cases_per_point, cases, skipped_ill_posed: skipped, grid_points_checked: n_grid })
}

/// Builds case `case_index` (`< MAX_CASES`) of grid point `grid_index` of `family` for `seed`.
pub fn generate_point(
    family: GeomFamily,
    params: &FamilyParams,
    seed: u64,
    grid_index: usize,
    case_index: u32,
) -> Result<PointOutcome, LsError> {
    let base = family.base();
    params.validate(base)?;
    let grid = family.grid();
    let Some(&value) = grid.values.get(grid_index) else {
        return Err(LsError::DegenerateFamilyParams {
            case: None,
            field: "grid_index",
            reason: format!("{family} has {} grid points, got index {grid_index}", grid.values.len()),
        });
    };
    if case_index >= MAX_CASES {
        return Err(LsError::DegenerateFamilyParams {
            case: Some(case_index),
            field: "index",
            reason: format!("case index must be below {MAX_CASES}"),
        });
    }
    let sampling = family.sampling(value).map_err(|error| LsError::Hp { case: case_index, error })?;
    point_with_sampling(family, params, seed, grid_index, value, sampling, case_index)
}

/// Builds one case of `family` at grid point `grid_index` (value `value`) with `sampling`, the
/// grid value's sampling for [`generate_point`]. Kept separate so the unit tests can drive the
/// REQ-002 skip end to end with a sampling outside the declared grid.
fn point_with_sampling(
    family: GeomFamily,
    params: &FamilyParams,
    seed: u64,
    grid_index: usize,
    value: &'static str,
    sampling: Sampling,
    case_index: u32,
) -> Result<PointOutcome, LsError> {
    let base = family.base();
    let grid = family.grid();
    let variant = Variant {
        name: family.name(),
        stream: family.stream(grid_index),
        case_tag: format!("seed{seed}-{}", grid_tag(family, value)),
        sampling,
        meta: format!(" {}={value}", grid.parameter),
        source: SOURCE,
        skip_ill_posed: true,
        residuals: Residuals::Fixed,
    };
    match build_case(base, params, seed, case_index, &variant)? {
        Built::Case(case, Some(condition)) => {
            Ok(PointOutcome::Case(Box::new(GeomCase { family, grid_index, grid_value: value, case: *case, condition })))
        }
        // Not reachable: a skipping variant always measures the condition.
        Built::Case(_, None) => Err(LsError::ConstructionNotOptimal {
            case: case_index,
            reason: "the refinement condition was not measured".to_string(),
        }),
        Built::IllPosed(reason) => {
            Ok(PointOutcome::Skipped(SkippedIllPosed { family, grid_index, grid_value: value, case_index, reason }))
        }
    }
}

/// The axial scatter step of the partial cylinder for `n` points (documented sampling rule).
pub fn axial_scatter_step(n_points: u32) -> u64 {
    scatter_step(u64::from(n_points))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn diag2(a: &str, b: &str) -> Result<Vec<Vec<Hp>>, HpError> {
        let (a, b) = (Hp::parse_decimal(a)?, Hp::parse_decimal(b)?);
        Ok(vec![vec![a, Hp::ZERO], vec![Hp::ZERO, b], vec![Hp::ZERO, Hp::ZERO]])
    }

    /// The ill-posedness verdicts of the condition check, with their reasons and messages.
    #[test]
    fn refinement_condition_verdicts_and_messages() -> Result<(), HpError> {
        let ones = [Hp::ONE, Hp::ONE];
        let well = refinement_condition(&diag2("1", "1e-39")?, &ones)?;
        let Ok(c) = well else {
            return Err(HpError::Domain("expected a well-posed verdict"));
        };
        assert!(c > Hp::parse_decimal("0.99e39")?);
        assert!(c < Hp::parse_decimal("1.01e39")?);
        let ill = refinement_condition(&diag2("1", "1e-41")?, &ones)?;
        assert!(
            matches!(ill, Err(IllPosedReason::Condition { condition }) if condition > Hp::parse_decimal("0.99e41")?)
        );
        if let Err(reason) = ill {
            assert_eq!(reason.to_string(), "refinement condition 1.00e+41 exceeds 1e40");
        }
        let rank = refinement_condition(&[vec![Hp::ONE, Hp::ONE], vec![Hp::ONE, Hp::ONE]], &ones)?;
        assert_eq!(rank, Err(IllPosedReason::RefinementRankDeficient));
        assert_eq!(IllPosedReason::RefinementRankDeficient.to_string(), "the refinement Jacobian is rank deficient");
        assert_eq!(
            IllPosedReason::ConstructionRankDeficient.to_string(),
            "the Jacobian at the chosen solution is rank deficient"
        );
        Ok(())
    }

    /// A skipped case drops its whole grid point (also the cases already built there), lists
    /// it once, and leaves every other grid point whole; an error fails the call.
    #[test]
    fn a_skipped_case_drops_its_whole_grid_point() -> Result<(), LsError> {
        let fam = GeomFamily::CirclePartial;
        let params = fam.default_params();
        let PointOutcome::Case(real) = generate_point(fam, &params, 9, 0, 0)? else {
            return Err(LsError::ConstructionNotOptimal { case: 0, reason: "expected a case".to_string() });
        };
        let mut calls = Vec::new();
        let report = collect(fam, 9, 3, |g, k| {
            calls.push((g, k));
            if g == 2 && k == 1 {
                return Ok(PointOutcome::Skipped(SkippedIllPosed {
                    family: fam,
                    grid_index: g,
                    grid_value: COVERAGE_GRID[2],
                    case_index: k,
                    reason: IllPosedReason::RefinementRankDeficient,
                }));
            }
            Ok(PointOutcome::Case(Box::new(GeomCase { grid_index: g, ..(*real).clone() })))
        })?;
        // Grid point 2 stops at its skipped case 1; every other point builds all 3 cases.
        assert_eq!(calls.len(), 4 * 3 + 2);
        assert_eq!(report.grid_points_checked(), 5);
        assert_eq!(report.cases().len(), 4 * 3);
        assert!(report.cases().iter().all(|c| c.grid_index() != 2));
        assert_eq!(report.skipped_ill_posed().len(), 1);
        let s = &report.skipped_ill_posed()[0];
        assert_eq!((s.family(), s.grid_index(), s.grid_value(), s.case_index()), (fam, 2, "30", 1));
        assert_eq!(s.reason(), IllPosedReason::RefinementRankDeficient);
        assert_eq!(
            s.to_string(),
            "skipped_ill_posed: ls.circle.partial coverage_deg=30 case 1: the refinement Jacobian is rank deficient"
        );
        let failed = collect(fam, 9, 2, |g, k| {
            if g == 1 {
                return Err(LsError::ConstructionNotOptimal { case: k, reason: "injected".to_string() });
            }
            Ok(PointOutcome::Case(real.clone()))
        });
        assert!(matches!(failed, Err(LsError::ConstructionNotOptimal { case: 0, .. })));
        Ok(())
    }
    fn variant(family: GeomFamily, sampling: Sampling, skip: bool) -> Variant {
        Variant {
            name: family.name(),
            stream: family.stream(0),
            case_tag: "seed2-test".to_string(),
            sampling,
            meta: String::new(),
            source: SOURCE,
            skip_ill_posed: skip,
            residuals: Residuals::Fixed,
        }
    }

    /// REQ-002 end to end, condition branch: a cone at half-angle pi/2 - 1e-45 (outside the
    /// declared grid) has a radius column of size cos(alpha) = 1e-45, so the measured
    /// refinement condition is about 7.33e45 > 1e40; `build_case` returns `IllPosed(Condition)`,
    /// the point becomes `Skipped`, and the report lists it and drops its grid point.
    #[test]
    fn skip_path_end_to_end_condition() -> Result<(), LsError> {
        let fam = GeomFamily::ConeAngle;
        let params = fam.default_params();
        let he = |error| LsError::Hp { case: 0, error };
        let alpha = Hp::pi().scale_pow2(-1) - Hp::parse_decimal("1e-45").map_err(he)?;
        let sampling = Sampling::HalfAngle { alpha };
        let built = build_case(fam.base(), &params, 2, 0, &variant(fam, sampling, true))?;
        let Built::IllPosed(IllPosedReason::Condition { condition }) = built else {
            return Err(LsError::ConstructionNotOptimal { case: 0, reason: "expected a condition skip".to_string() });
        };
        assert!(condition > Hp::parse_decimal("7e45").map_err(he)?);
        assert!(condition < Hp::parse_decimal("8e45").map_err(he)?);
        let outcome = point_with_sampling(fam, &params, 2, 1, HALF_ANGLE_GRID[1], sampling, 0)?;
        let PointOutcome::Skipped(skipped) = outcome else {
            return Err(LsError::ConstructionNotOptimal { case: 0, reason: "expected a skipped point".to_string() });
        };
        assert_eq!((skipped.grid_index(), skipped.grid_value(), skipped.case_index()), (1, "5", 0));
        // Grid point 1 draws from its own stream, so its condition differs a little from case 0's.
        let IllPosedReason::Condition { condition: c1 } = skipped.reason() else {
            return Err(LsError::ConstructionNotOptimal { case: 0, reason: "expected a condition skip".to_string() });
        };
        assert!(c1 > Hp::parse_decimal("1e45").map_err(he)?);
        assert!(c1 < Hp::parse_decimal("1e47").map_err(he)?);
        assert!(skipped
            .to_string()
            .starts_with("skipped_ill_posed: ls.cone.angle half_angle_deg=5 case 0: refinement condition "));
        // Through the grid loop: grid point 1 is driven with the ill-posed sampling.
        let report = collect(fam, 2, 2, |g, k| {
            if g == 1 {
                return point_with_sampling(fam, &params, 2, g, HALF_ANGLE_GRID[g], sampling, k);
            }
            generate_point(fam, &params, 2, g, k)
        })?;
        assert_eq!(report.grid_points_checked(), 5);
        assert_eq!(report.skipped_ill_posed(), [skipped]);
        assert_eq!(report.cases().len(), 8);
        assert!(report.cases().iter().all(|c| c.grid_index() != 1));
        Ok(())
    }

    /// REQ-002 end to end, rank branches: a zero-coverage arc (all nominal points equal) is
    /// rank deficient at the construction; a 1e-15 rad arc measures a refinement condition of
    /// about 7e31 (rounding to 16 digits and the 1 um residuals cap it below 1e40), after which
    /// the refinement's QR refuses rank. Both are skipped; without the skip (LSNULL) both fail.
    #[test]
    fn skip_path_end_to_end_rank_deficient() -> Result<(), LsError> {
        let fam = GeomFamily::CirclePartial;
        let params = fam.default_params();
        let he = |error| LsError::Hp { case: 0, error };
        let zero = Sampling::Arc { coverage: Hp::ZERO };
        let tiny = Sampling::Arc { coverage: Hp::parse_decimal("1e-15").map_err(he)? };
        let built = build_case(fam.base(), &params, 2, 0, &variant(fam, zero, true))?;
        assert!(matches!(built, Built::IllPosed(IllPosedReason::ConstructionRankDeficient)));
        let built = build_case(fam.base(), &params, 2, 0, &variant(fam, tiny, true))?;
        assert!(matches!(built, Built::IllPosed(IllPosedReason::RefinementRankDeficient)));
        let outcome = point_with_sampling(fam, &params, 2, 0, COVERAGE_GRID[0], tiny, 0)?;
        assert!(
            matches!(outcome, PointOutcome::Skipped(ref s) if s.reason() == IllPosedReason::RefinementRankDeficient)
        );
        let lsnull = build_case(fam.base(), &params, 2, 0, &variant(fam, zero, false));
        assert!(matches!(lsnull, Err(LsError::DegenerateFamilyParams { case: Some(0), field: "n_points", .. })));
        let lsnull = build_case(fam.base(), &params, 2, 0, &variant(fam, tiny, false));
        assert!(matches!(lsnull, Err(LsError::Hp { case: 0, error: HpError::Singular })));
        Ok(())
    }
}
