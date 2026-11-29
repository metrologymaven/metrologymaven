//! Least-squares null-space generator families (spec node `UNC.RDL.GEN.LSNULL`).
//!
//! Families `ls.line`, `ls.plane`, `ls.circle`, `ls.sphere`, `ls.cylinder` and `ls.cone` build
//! tier-G `rdl-dataset/v1` records whose least-squares solution is known by construction:
//!
//! 1. choose the solution from the seeded stream (`seed`, stream = family ordinal, index =
//!    `case << 32`, so a case never depends on how many other cases are generated);
//! 2. place nominal points on the feature by deterministic sampling;
//! 3. evaluate the orthogonal-distance Jacobian at the solution in [`Hp`], draw a random vector
//!    over the points' normal directions and project it onto the orthogonal complement of the
//!    Jacobian's column space (Householder QR), scaled to the chosen RMS;
//! 4. displace the points along their normals by those residuals and check, at the displaced
//!    points, that the residuals are the constructed ones and that the relative gradient norm
//!    of the chosen solution is below `1e-50` (REQ-001);
//! 5. round every coordinate with [`round16`], recompute the reference with [`hp_refine`]
//!    from the chosen solution, then take at most [`MAX_POLISH_STEPS`] further Gauss-Newton
//!    steps (stopping once a step is below `2^-240` of its parameter's scale), re-check the
//!    gradient, and certify a strict minimum: the Hessian `J^T J + sum r_i Hess(r_i)` must pass
//!    a Cholesky check (REQ-002, see [`positive_definite_margin`]);
//! 6. write the record: aim `fit.<primitive>.ls` with the kernel primitive names (`line3`,
//!    `plane`, `circle3`, `sphere`, `cylinder`, `cone`), the generator record, references
//!    with [`REFERENCE_DIGITS`] significant digits, their shifts from the chosen solution, and
//!    test uncertainties (REQ-003).
//!
//! References follow the kernel's representation: lines, cylinder and cone axes are anchored
//! at the foot of the centroid of the rounded points (the cone's radius is the radius there),
//! the plane point is the foot of the centroid on the plane, and directions keep the sign of
//! the chosen solution's direction.
//!
//! The crate links no kernel fit or solver code (REQ-UNC.RDL.GEN.HPREC-004).

mod geom;
pub(crate) mod qr;
mod second;

pub use second::{positive_definite_margin, PdRefusal, PIVOT_FLOOR_EXP};

use std::collections::BTreeMap;
use std::fmt;

use fid_canon::{to_canonical_bytes, CValue};
use fid_num::rng::{Address, Cursor};
use fid_rdl::{HexF64, Kind, RdlDataset, RdlError};
use fid_types::Digest;

use crate::hp::refine::relative_grad_norm;
use crate::hp::{hp_refine, round16, tol_1e_50, GeneratorRecord, Hp, HpCert, HpError, PRECISION_BITS};
use crate::xcheck::GENERATOR_TOOL_ID;

use geom::{axpy, cross, dot, eval_all, feature_at, n_params, norm, perp_frame, scale, sub, sum_sq};
use geom::{unit, Solution, V3, ZERO3};
use qr::Qr;

/// Version of the family constructions; part of every record's generator version.
pub const FAMILY_VERSION: u32 = 1;
/// Largest accepted `n_points` per case.
pub const MAX_POINTS: u32 = 1000;
/// Largest number of cases per call, and the bound on a case index (IDs have 4 digits).
pub const MAX_CASES: u32 = 9999;
/// Significant digits of every reference value (`>= 50`).
pub const REFERENCE_DIGITS: usize = 55;
/// `reference.precision_digits` written into every record.
pub const PRECISION_DIGITS: u32 = 50;
/// Floor of every test uncertainty (in SI units of the output).
pub const TEST_UNCERTAINTY_FLOOR: &str = "1e-30";
/// Largest number of Gauss-Newton polish steps after `hp_refine`.
pub const MAX_POLISH_STEPS: u32 = 8;
/// Largest total number of points (`n_cases * n_points`) per [`generate`] call.
pub const MAX_TOTAL_POINTS: u64 = 1_000_000;
/// Smallest accepted `rms / extent` (as a decimal; below it the residuals are under the
/// rounding resolution of the coordinates).
pub const MIN_RMS_RATIO: &str = "1e-10";
/// Format tag of the points blob that each record's `inputs` digest names.
pub const POINTS_FORMAT: &str = "rdl-points/v1";
/// Licence of every generated record.
pub const LICENCE: &str = "CC-BY-4.0";
/// Smallest and largest accepted `extent` in metres.
pub const MIN_EXTENT_M: f64 = 1e-6;
pub const MAX_EXTENT_M: f64 = 1e6;
/// Generator method name written into the [`GeneratorRecord`].
pub const METHOD: &str = "null-space-hp-gn";

/// Polish steps stop once every step is at most `2^POLISH_FLOOR_EXP` of its parameter's scale.
const POLISH_FLOOR_EXP: i32 = -240;
/// The construction check allows `2^CONSTRUCTION_TOL_EXP * extent` between the residuals of
/// the displaced points and the constructed residuals.
const CONSTRUCTION_TOL_EXP: i32 = -220;
/// The projected random vector must keep more than `2^-400` of the squared norm it was drawn with.
const PROJECTION_FLOOR_EXP: i32 = -400;

/// One null-space family.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Family {
    Line,
    Plane,
    Circle,
    Sphere,
    Cylinder,
    Cone,
}

impl Family {
    /// Every family, in ordinal order.
    pub const ALL: [Family; 6] =
        [Family::Line, Family::Plane, Family::Circle, Family::Sphere, Family::Cylinder, Family::Cone];

    /// Family name (`ls.line` ...).
    pub fn name(self) -> &'static str {
        match self {
            Family::Line => "ls.line",
            Family::Plane => "ls.plane",
            Family::Circle => "ls.circle",
            Family::Sphere => "ls.sphere",
            Family::Cylinder => "ls.cylinder",
            Family::Cone => "ls.cone",
        }
    }

    /// Record aim: the kernel algorithm ID without version.
    pub fn aim(self) -> &'static str {
        match self {
            Family::Line => "fit.line3.ls",
            Family::Plane => "fit.plane.ls",
            Family::Circle => "fit.circle3.ls",
            Family::Sphere => "fit.sphere.ls",
            Family::Cylinder => "fit.cylinder.ls",
            Family::Cone => "fit.cone.ls",
        }
    }

    /// Exact family name lookup.
    pub fn parse(s: &str) -> Option<Family> {
        Family::ALL.into_iter().find(|f| f.name() == s)
    }

    /// RNG stream number of the family.
    pub fn ordinal(self) -> u64 {
        match self {
            Family::Line => 0,
            Family::Plane => 1,
            Family::Circle => 2,
            Family::Sphere => 3,
            Family::Cylinder => 4,
            Family::Cone => 5,
        }
    }

    /// Smallest accepted `n_points` (more residuals than parameters).
    pub fn min_points(self) -> u32 {
        match self {
            Family::Line => 3,
            Family::Plane => 4,
            Family::Circle => 4,
            Family::Sphere => 5,
            Family::Cylinder => 6,
            Family::Cone => 7,
        }
    }

    /// Default parameters: RMS 1 um, extent 0.1 m, and 10, 16, 16, 20, 24 or 30 points.
    pub fn default_params(self) -> FamilyParams {
        let n_points = match self {
            Family::Line => 10,
            Family::Plane => 16,
            Family::Circle => 16,
            Family::Sphere => 20,
            Family::Cylinder => 24,
            Family::Cone => 30,
        };
        FamilyParams { n_points, rms: 1e-6, extent: 0.1 }
    }
}

impl fmt::Display for Family {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

/// Per-family construction parameters.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FamilyParams {
    /// Points per case.
    pub n_points: u32,
    /// RMS of the orthogonal distances at the chosen solution, in metres (`0 < rms <= extent`).
    pub rms: f64,
    /// Size scale of the feature in metres: position box half-width, line half-length, plane
    /// patch radius, and the scale of radii and lengths drawn from the stream.
    pub extent: f64,
}

impl FamilyParams {
    /// Refuses parameters that cannot produce a well-posed case (`degenerate_family_params`).
    pub fn validate(&self, family: Family) -> Result<(), LsError> {
        let bad = |field: &'static str, reason: String| LsError::DegenerateFamilyParams { case: None, field, reason };
        if !(family.min_points()..=MAX_POINTS).contains(&self.n_points) {
            return Err(bad(
                "n_points",
                format!("{} needs {} to {MAX_POINTS} points, got {}", family, family.min_points(), self.n_points),
            ));
        }
        if !self.extent.is_finite() || !(MIN_EXTENT_M..=MAX_EXTENT_M).contains(&self.extent) {
            return Err(bad("extent", format!("extent must be finite and in [{MIN_EXTENT_M}, {MAX_EXTENT_M}] m")));
        }
        if !self.rms.is_finite() || self.rms <= 0.0 || self.rms > self.extent {
            return Err(bad("rms", "rms must be finite, positive and at most extent".to_string()));
        }
        // Exact comparison rms < 1e-10 * extent in Hp (no binary rounding of the threshold).
        let below = match (Hp::from_f64(self.rms), Hp::parse_decimal(MIN_RMS_RATIO), Hp::from_f64(self.extent)) {
            (Ok(r), Ok(t), Ok(e)) => r < t * e,
            _ => return Err(bad("rms", "rms or extent is not representable".to_string())),
        };
        if below {
            return Err(bad("rms", format!("rms must be at least {MIN_RMS_RATIO} times extent")));
        }
        Ok(())
    }
}

/// Every way a generation is refused. Each variant names the case (when one was being built)
/// and the reason.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LsError {
    /// Parameters, case count or index out of range, or a case whose construction is not
    /// well-posed (rank-deficient Jacobian, vanished projection, residual beyond the reach).
    DegenerateFamilyParams { case: Option<u32>, field: &'static str, reason: String },
    /// The reference recomputation did not reach a relative gradient norm below `1e-50`.
    NotConverged { case: u32, iterations: u32, grad_norm: Hp },
    /// The displaced points do not certify the chosen solution (REQ-001 check failed).
    ConstructionNotOptimal { case: u32, reason: String },
    /// The Hessian at the reference failed the Cholesky check: not a strict local minimum.
    HessianNotPositiveDefinite { case: u32, refusal: PdRefusal },
    /// High-precision arithmetic refused an operation.
    Hp { case: u32, error: HpError },
    /// The record failed `rdl-dataset/v1` validation or encoding.
    Record { case: u32, error: RdlError },
    /// `UNC.RDL.GEN.STRESS`: after `iterations` re-projections an outlier point (`point`) still
    /// kept only `kept` of its target magnitude or was only `ratio` times the realised inlier
    /// RMS (`None` when the inlier residuals vanished).
    OutlierProjectionFailed { case: u32, iterations: u32, point: u32, kept: Hp, ratio: Option<Hp> },
}

impl LsError {
    /// Stable machine-readable code.
    pub fn code(&self) -> &'static str {
        match self {
            LsError::DegenerateFamilyParams { .. } => "degenerate_family_params",
            LsError::NotConverged { .. } => "hp_not_converged",
            LsError::ConstructionNotOptimal { .. } => "construction_not_optimal",
            LsError::HessianNotPositiveDefinite { .. } => "hessian_not_positive_definite",
            LsError::Hp { error, .. } => error.code(),
            LsError::Record { .. } => "record_invalid",
            LsError::OutlierProjectionFailed { .. } => "outlier_projection_failed",
        }
    }
}

impl fmt::Display for LsError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            LsError::DegenerateFamilyParams { case: Some(c), field, reason } => {
                write!(f, "degenerate_family_params: case {c}, {field}: {reason}")
            }
            LsError::DegenerateFamilyParams { case: None, field, reason } => {
                write!(f, "degenerate_family_params: {field}: {reason}")
            }
            LsError::NotConverged { case, iterations, .. } => {
                write!(f, "hp_not_converged: case {case} after {iterations} iterations")
            }
            LsError::ConstructionNotOptimal { case, reason } => {
                write!(f, "construction_not_optimal: case {case}: {reason}")
            }
            LsError::HessianNotPositiveDefinite { case, refusal } => match refusal {
                PdRefusal::NotSquare => write!(f, "hessian_not_positive_definite: case {case}: Hessian is not square"),
                PdRefusal::NonFinite => {
                    write!(f, "hessian_not_positive_definite: case {case}: Hessian has a non-finite entry")
                }
                PdRefusal::Pivot { index, ratio } => write!(
                    f,
                    "hessian_not_positive_definite: case {case}: Cholesky pivot {index} is {} of the largest diagonal entry",
                    ratio.to_decimal_sig(3).unwrap_or_else(|_| "not finite".to_string())
                ),
            },
            LsError::Hp { case, error } => write!(f, "case {case}: {error}"),
            LsError::Record { case, error } => {
                write!(f, "record_invalid: case {case}: {} ({})", error.code(), error.field())
            }
            LsError::OutlierProjectionFailed { case, iterations, point, kept, ratio } => {
                let sig = |x: &Hp| x.to_decimal_sig(3).unwrap_or_else(|_| "not finite".to_string());
                let ratio = match ratio {
                    Some(r) => format!("is {} times the inlier RMS", sig(r)),
                    None => "the inlier residuals vanished".to_string(),
                };
                write!(
                    f,
                    "outlier_projection_failed: case {case}: outlier point {point} keeps {} of its target magnitude \
                     and {ratio} after {iterations} re-projections",
                    sig(kept)
                )
            }
        }
    }
}

impl std::error::Error for LsError {}

/// One generated case: the validated record, the points blob its input digest names, and the
/// construction and refinement certificates. Fields are private: the record and blob are only
/// ever built together by [`generate_case`].
#[derive(Debug, Clone)]
pub struct GeneratedCase {
    family: Family,
    index: u32,
    record: RdlDataset,
    points: Vec<[String; 3]>,
    points_blob: Vec<u8>,
    generator: GeneratorRecord,
    construction_grad_norm: Hp,
    refine: HpCert,
    polish_steps: u32,
    final_grad_norm: Hp,
    hessian_margin: Hp,
    /// The stress construction (`UNC.RDL.GEN.STRESS`); `None` for every other variant.
    stress: Option<crate::stress::StressConstruction>,
}

impl GeneratedCase {
    /// The stress construction of a `UNC.RDL.GEN.STRESS` case.
    pub(crate) fn stress(&self) -> Option<&crate::stress::StressConstruction> {
        self.stress.as_ref()
    }

    pub fn family(&self) -> Family {
        self.family
    }

    /// Case index (the record number is `index + 1`).
    pub fn index(&self) -> u32 {
        self.index
    }

    /// The validated `rdl-dataset/v1` record (cross-check list empty: pending).
    pub fn record(&self) -> &RdlDataset {
        &self.record
    }

    /// Rounded coordinates `[x, y, z]` in metres as 16-significant-digit decimals.
    pub fn points(&self) -> &[[String; 3]] {
        &self.points
    }

    /// Canonical `rdl-points/v1` JSON bytes; their SHA-256 is the record's input digest.
    pub fn points_blob(&self) -> &[u8] {
        &self.points_blob
    }

    /// The generator record (family, method, tool version, seed, precision, digits).
    pub fn generator(&self) -> &GeneratorRecord {
        &self.generator
    }

    /// Relative gradient norm of the chosen solution at the unrounded displaced points.
    pub fn construction_grad_norm(&self) -> Hp {
        self.construction_grad_norm
    }

    /// Certificate returned by `hp_refine` for the rounded points.
    pub fn refine_cert(&self) -> HpCert {
        self.refine
    }

    /// Gauss-Newton polish steps taken after `hp_refine`.
    pub fn polish_steps(&self) -> u32 {
        self.polish_steps
    }

    /// Relative gradient norm at the written reference (after polishing; `< 1e-50`).
    pub fn final_grad_norm(&self) -> Hp {
        self.final_grad_norm
    }

    /// Second-order certificate: the smallest Cholesky pivot of the scaled Hessian at the
    /// reference over its largest diagonal entry (passed: above `2^PIVOT_FLOOR_EXP`).
    pub fn hessian_margin(&self) -> Hp {
        self.hessian_margin
    }
}

/// Generates cases `0..n_cases` of `family` for `seed` (`1 <= n_cases <= MAX_CASES`). Fails
/// closed on the first case that cannot be built; no partial list is returned.
pub fn generate(family: Family, params: &FamilyParams, seed: u64, n_cases: u32) -> Result<Vec<GeneratedCase>, LsError> {
    check_batch(family, params, n_cases)?;
    let mut out = Vec::new();
    for index in 0..n_cases {
        out.push(generate_case(family, params, seed, index)?);
    }
    Ok(out)
}

/// The checks [`generate`] makes before building anything: valid parameters,
/// `1 <= n_cases <= MAX_CASES`, and at most [`MAX_TOTAL_POINTS`] points in total.
pub fn check_batch(family: Family, params: &FamilyParams, n_cases: u32) -> Result<(), LsError> {
    params.validate(family)?;
    let bad = |reason: String| LsError::DegenerateFamilyParams { case: None, field: "n_cases", reason };
    if n_cases == 0 || n_cases > MAX_CASES {
        return Err(bad(format!("n_cases must be in 1..={MAX_CASES}, got {n_cases}")));
    }
    let total = u64::from(n_cases) * u64::from(params.n_points);
    if total > MAX_TOTAL_POINTS {
        return Err(bad(format!("n_cases * n_points must be at most {MAX_TOTAL_POINTS}, got {total}")));
    }
    Ok(())
}

/// Generates case `index` (`< MAX_CASES`) of `family` for `seed`.
pub fn generate_case(family: Family, params: &FamilyParams, seed: u64, index: u32) -> Result<GeneratedCase, LsError> {
    params.validate(family)?;
    if index >= MAX_CASES {
        return Err(LsError::DegenerateFamilyParams {
            case: Some(index),
            field: "index",
            reason: format!("case index must be below {MAX_CASES}"),
        });
    }
    match build_case(family, params, seed, index, &Variant::lsnull(family, seed))? {
        Built::Case(case, _) => Ok(*case),
        // Not reachable: the LSNULL variant never runs the ill-posedness check.
        Built::IllPosed(_) => Err(LsError::DegenerateFamilyParams {
            case: Some(index),
            field: "n_points",
            reason: "the case is ill-posed".to_string(),
        }),
    }
}

// ------------------------------------------------------------------ variants (UNC.RDL.GEN.GEOM)

/// Sampling domain of the nominal points. `Full` is LSNULL's; the others restrict it for the
/// partial-coverage and extreme-aspect families of `UNC.RDL.GEN.GEOM` (module [`crate::geom`]).
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum Sampling {
    /// LSNULL's sampling.
    Full,
    /// Circle or cylinder: angles evenly spaced over an arc of `coverage` radians centred on
    /// `e1`, endpoints included (the cylinder's axial positions are scattered by a coprime step).
    Arc { coverage: Hp },
    /// Sphere: equal-area rings over a cap of apex angle `coverage` radians about a drawn axis.
    Cap { coverage: Hp },
    /// Cylinder: length over diameter `ld`; the larger of half-length and radius is the drawn radius.
    Aspect { ld: Hp },
    /// Cone: this half-angle in radians replaces the drawn one.
    HalfAngle { alpha: Hp },
}

/// How a case is named, seeded and sampled. LSNULL's is [`Variant::lsnull`].
#[derive(Debug, Clone)]
pub(crate) struct Variant {
    /// Family name written into the generator record and version (`ls.circle.partial`).
    pub(crate) name: &'static str,
    /// RNG stream of the case.
    pub(crate) stream: u64,
    /// Case segment of the record ID (`seed1`, `seed2-cov5`).
    pub(crate) case_tag: String,
    pub(crate) sampling: Sampling,
    /// Appended to the provenance method (case metadata; empty for LSNULL).
    pub(crate) meta: String,
    /// Provenance source text.
    pub(crate) source: &'static str,
    /// Run the refinement-condition check and return [`Built::IllPosed`] instead of a case
    /// whose refinement is ill-conditioned (REQ-UNC.RDL.GEN.GEOM-002).
    pub(crate) skip_ill_posed: bool,
    /// How the projected residual vector is scaled (added for `UNC.RDL.GEN.STRESS`).
    pub(crate) residuals: Residuals,
}

/// Residual design of a case: LSNULL's (scaled to the caller's RMS) or a stress design
/// (`UNC.RDL.GEN.STRESS`, module [`crate::stress`]: RMS relative to the drawn radius, plus
/// outlier points re-projected into the complement).
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum Residuals {
    Fixed,
    Stress(crate::stress::StressDesign),
}

impl Variant {
    pub(crate) fn lsnull(family: Family, seed: u64) -> Variant {
        Variant {
            name: family.name(),
            stream: family.ordinal(),
            case_tag: format!("seed{seed}"),
            sampling: Sampling::Full,
            meta: String::new(),
            source: "Metrology Maven fid-rdl-gen synthetic null-space generator (UNC.RDL.GEN.LSNULL)",
            skip_ill_posed: false,
            residuals: Residuals::Fixed,
        }
    }
}

/// The provenance method text of a record: family and construction summary, then the
/// parameters (`rms_text` is `rms_m=<rms>` for LSNULL and GEOM) and the case metadata `meta`.
pub(crate) fn method_text(name: &str, n_points: u32, rms_text: &str, extent: f64, index: u32, meta: &str) -> String {
    format!(
        "{name} v{FAMILY_VERSION}: synthetic case; residuals orthogonal to the Jacobian column space at the chosen \
         solution, coordinates rounded with round16, reference recomputed with hp_refine at {PRECISION_BITS} bits; \
         n_points={n_points} {rms_text} extent_m={extent} case={index}{meta}",
    )
}

/// A built case with the Frobenius condition number of its scaled refinement Jacobian (only
/// computed when the variant skips ill-posed cases), or the reason it is ill-posed.
#[derive(Debug, Clone)]
pub(crate) enum Built {
    Case(Box<GeneratedCase>, Option<Hp>),
    IllPosed(crate::geom::IllPosedReason),
}

/// The smallest `p >= max(1, floor(0.382 n))` coprime to `n` (`n >= 2`): the axial scatter step
/// of the partial cylinder. Terminates by `p = n - 1` at the latest.
pub(crate) fn scatter_step(n: u64) -> u64 {
    fn gcd(mut a: u64, mut b: u64) -> u64 {
        while b != 0 {
            (a, b) = (b, a % b);
        }
        a
    }
    let mut p = (n * 382 / 1000).max(1);
    while p < n && gcd(p, n) != 1 {
        p += 1;
    }
    p
}

// ------------------------------------------------------------------ construction

/// Nominal points, their displacement directions (one or two unit normals each) and the
/// largest residual each point's first normal accepts (`None`: unbounded).
struct Nominal {
    sol: Solution,
    points: Vec<V3>,
    basis: Vec<Vec<V3>>,
    reach: Vec<Option<Hp>>,
}

fn hp_err(case: u32) -> impl Fn(HpError) -> LsError {
    move |error| LsError::Hp { case, error }
}

fn draw_sym(cur: &mut Cursor) -> Hp {
    crate::hp::hp_uniform(cur).scale_pow2(1) - Hp::ONE
}

/// `1/2 + u/2`, in `[1/2, 1)`.
fn draw_half_to_one(cur: &mut Cursor) -> Hp {
    (Hp::ONE + crate::hp::hp_uniform(cur)).scale_pow2(-1)
}

fn draw_unit(cur: &mut Cursor) -> Result<V3, HpError> {
    let z = draw_sym(cur);
    let phi = Hp::pi().scale_pow2(1) * crate::hp::hp_uniform(cur);
    let s = (Hp::ONE - z * z).sqrt()?;
    let (sn, cs) = phi.try_sin_cos()?;
    unit([s * cs, s * sn, z])
}

/// `cos t e1 + sin t e2`.
fn ring(e1: V3, e2: V3, t: Hp) -> Result<V3, HpError> {
    let (sn, cs) = t.try_sin_cos()?;
    Ok(axpy(scale(e1, cs), sn, e2))
}

/// `(2j + 1) / n - 1`, the centred sample position in `(-1, 1)`.
fn centred(j: u64, n: u64) -> Result<Hp, HpError> {
    Ok((Hp::from_u64(2 * j + 1) / Hp::from_u64(n))? - Hp::ONE)
}

fn nominal(family: Family, params: &FamilyParams, cur: &mut Cursor, sampling: Sampling) -> Result<Nominal, HpError> {
    let ext = Hp::from_f64(params.extent)?;
    let n = u64::from(params.n_points);
    let two_pi = Hp::pi().scale_pow2(1);
    let golden = (Hp::from_u64(3) - Hp::from_u64(5).sqrt()?).scale_pow2(-1);
    let c = [ext * draw_sym(cur), ext * draw_sym(cur), ext * draw_sym(cur)];
    let mut sol =
        Solution { family, c, d: [Hp::ZERO, Hp::ZERO, Hp::ONE], e1: ZERO3, e2: ZERO3, r: Hp::ZERO, alpha: Hp::ZERO };
    if family != Family::Sphere {
        sol.d = draw_unit(cur)?;
    }
    let (e1, e2) = perp_frame(sol.d)?;
    sol.e1 = e1;
    sol.e2 = e2;
    if matches!(family, Family::Circle | Family::Sphere | Family::Cylinder | Family::Cone) {
        sol.r = ext * draw_half_to_one(cur);
    }
    let mut half_len = Hp::ZERO;
    let mut tan_a = Hp::ZERO;
    let (mut sin_a, mut cos_a) = (Hp::ZERO, Hp::ONE);
    if family == Family::Cylinder {
        half_len = ext * draw_half_to_one(cur);
        if let Sampling::Aspect { ld } = sampling {
            // L / D = half_len / r; the larger of the two is the drawn radius.
            let s = sol.r;
            if ld >= Hp::ONE {
                half_len = s;
                sol.r = (s / ld)?;
            } else {
                half_len = s * ld;
            }
        }
    }
    if family == Family::Cone {
        let deg = Hp::from_u64(5) + Hp::from_u64(40) * crate::hp::hp_uniform(cur);
        sol.alpha = match sampling {
            Sampling::HalfAngle { alpha } => alpha,
            _ => (Hp::pi() * deg / Hp::from_u64(180))?,
        };
        (sin_a, cos_a) = sol.alpha.try_sin_cos()?;
        tan_a = (sin_a / cos_a)?;
        half_len = (Hp::from_u64(7) * sol.r / (Hp::from_u64(16) * tan_a))?;
    }
    // Sphere cap: axis drawn after the LSNULL draws, frame, and 1 - cos(coverage / 2).
    let cap = match sampling {
        Sampling::Cap { coverage } => {
            let axis = draw_unit(cur)?;
            let (f1, f2) = perp_frame(axis)?;
            let (_, cos_half) = coverage.scale_pow2(-1).try_sin_cos()?;
            Some((axis, f1, f2, Hp::ONE - cos_half))
        }
        _ => None,
    };
    // Arc: half the coverage; the angle of point j is half_arc (2j / (n - 1) - 1).
    let half_arc = match sampling {
        Sampling::Arc { coverage } => Some(coverage.scale_pow2(-1)),
        _ => None,
    };
    let arc_angle =
        |j: u64, h: Hp| -> Result<Hp, HpError> { Ok(h * ((Hp::from_u64(2 * j) / Hp::from_u64(n - 1))? - Hp::ONE)) };
    let step = scatter_step(n);
    let quarter_r = sol.r.scale_pow2(-2);
    let mut points = Vec::new();
    let mut basis = Vec::new();
    let mut reach = Vec::new();
    for j in 0..n {
        let jh = Hp::from_u64(j);
        let spiral = two_pi * golden * jh;
        match family {
            Family::Line => {
                let t = ext * ((Hp::from_u64(2 * j) / Hp::from_u64(n - 1))? - Hp::ONE);
                points.push(axpy(sol.c, t, sol.d));
                basis.push(vec![sol.e1, sol.e2]);
                reach.push(None);
            }
            Family::Plane => {
                let rho = ext * (Hp::from_u64(2 * j + 1) / Hp::from_u64(2 * n))?.sqrt()?;
                points.push(axpy(sol.c, rho, ring(sol.e1, sol.e2, spiral)?));
                basis.push(vec![sol.d]);
                reach.push(None);
            }
            Family::Circle => {
                let angle = match half_arc {
                    Some(h) => arc_angle(j, h)?,
                    None => (two_pi * jh / Hp::from_u64(n))?,
                };
                let rhat = ring(sol.e1, sol.e2, angle)?;
                points.push(axpy(sol.c, sol.r, rhat));
                basis.push(vec![rhat, sol.d]);
                reach.push(Some(quarter_r));
            }
            Family::Sphere => {
                let (sn, cs) = spiral.try_sin_cos()?;
                let nhat = match cap {
                    Some((axis, f1, f2, w)) => {
                        let zz = Hp::ONE - (w * Hp::from_u64(2 * j + 1) / Hp::from_u64(2 * n))?;
                        let s = (Hp::ONE - zz * zz).sqrt()?;
                        axpy(axpy(scale(f1, s * cs), s * sn, f2), zz, axis)
                    }
                    None => {
                        let zz = -centred(j, n)?;
                        let s = (Hp::ONE - zz * zz).sqrt()?;
                        [s * cs, s * sn, zz]
                    }
                };
                points.push(axpy(sol.c, sol.r, nhat));
                basis.push(vec![nhat]);
                reach.push(Some(quarter_r));
            }
            Family::Cylinder => {
                let (t, rhat) = match half_arc {
                    Some(h) => (half_len * centred((j * step) % n, n)?, ring(sol.e1, sol.e2, arc_angle(j, h)?)?),
                    None => (half_len * centred(j, n)?, ring(sol.e1, sol.e2, spiral)?),
                };
                points.push(axpy(axpy(sol.c, t, sol.d), sol.r, rhat));
                basis.push(vec![rhat]);
                reach.push(Some(quarter_r));
            }
            Family::Cone => {
                let t = half_len * centred(j, n)?;
                let rho = sol.r + t * tan_a;
                let rhat = ring(sol.e1, sol.e2, spiral)?;
                let nhat = sub(scale(rhat, cos_a), scale(sol.d, sin_a));
                points.push(axpy(axpy(sol.c, t, sol.d), rho, rhat));
                basis.push(vec![nhat]);
                reach.push(Some(rho.scale_pow2(-2)));
            }
        }
    }
    Ok(Nominal { sol, points, basis, reach })
}

/// Jacobian rows in the coordinates of the displacement directions: for the line, whose
/// residual components are global, row `(j, c)` is `basis[j][c] . J[3j..3j+3]`; for every
/// other family the components already are the displacement coordinates.
fn reduced_jacobian(family: Family, jac: Vec<Vec<Hp>>, basis: &[Vec<V3>]) -> Vec<Vec<Hp>> {
    if family != Family::Line {
        return jac;
    }
    let k = n_params(family);
    let mut out = Vec::with_capacity(basis.len() * 2);
    for (rows, dirs) in jac.chunks(3).zip(basis.iter()) {
        for dir in dirs {
            let mut row = vec![Hp::ZERO; k];
            for (comp, jrow) in dir.iter().zip(rows.iter()) {
                for (o, v) in row.iter_mut().zip(jrow.iter()) {
                    *o = *o + *comp * *v;
                }
            }
            out.push(row);
        }
    }
    out
}

/// The residual components each displaced point must show at the chosen solution.
fn expected_components(family: Family, r: &[Vec<Hp>], basis: &[Vec<V3>]) -> Vec<Hp> {
    let mut out = Vec::new();
    for (rj, dirs) in r.iter().zip(basis.iter()) {
        if family == Family::Line {
            let mut w = ZERO3;
            for (c, dir) in rj.iter().zip(dirs.iter()) {
                w = axpy(w, *c, *dir);
            }
            out.extend(w);
        } else {
            out.extend(rj.iter().copied());
        }
    }
    out
}

/// Parameter scales for the polish stop rule: metres for positions and radii, 1 for tilts and
/// the cone angle.
fn param_scales(family: Family, ext: Hp) -> Vec<Hp> {
    let tilt_at = match family {
        Family::Line | Family::Cylinder | Family::Cone => Some(2),
        Family::Plane => Some(1),
        Family::Circle => Some(3),
        Family::Sphere => None,
    };
    (0..n_params(family))
        .map(|i| {
            let dimensionless = tilt_at.is_some_and(|t| i == t || i == t + 1) || (family == Family::Cone && i == 5);
            if dimensionless {
                Hp::ONE
            } else {
                ext
            }
        })
        .collect()
}

pub(crate) fn build_case(
    family: Family,
    params: &FamilyParams,
    seed: u64,
    index: u32,
    variant: &Variant,
) -> Result<Built, LsError> {
    let he = hp_err(index);
    let degenerate =
        |field: &'static str, reason: String| LsError::DegenerateFamilyParams { case: Some(index), field, reason };
    let not_optimal = |reason: String| LsError::ConstructionNotOptimal { case: index, reason };
    let ext = Hp::from_f64(params.extent).map_err(&he)?;
    let rms = Hp::from_f64(params.rms).map_err(&he)?;
    let n = params.n_points as usize;
    let k = n_params(family);
    let zeros = vec![Hp::ZERO; k];

    let mut cur = Cursor::new(Address { seed, stream: variant.stream }, u64::from(index) << 32);
    let nom = nominal(family, params, &mut cur, variant.sampling).map_err(&he)?;
    let sol = nom.sol;

    // Jacobian at the chosen solution and its column space.
    let (_, jac0) = eval_all(&sol, &nom.points, &zeros).map_err(&he)?;
    let jred = reduced_jacobian(family, jac0, &nom.basis);
    let qr = match Qr::factor(&jred) {
        Ok(f) => f,
        Err(HpError::Singular) if variant.skip_ill_posed => {
            return Ok(Built::IllPosed(crate::geom::IllPosedReason::ConstructionRankDeficient))
        }
        Err(HpError::Singular) => {
            return Err(degenerate("n_points", "the Jacobian at the chosen solution is rank deficient".to_string()))
        }
        Err(other) => return Err(he(other)),
    };

    // Random residuals over the normal directions, projected onto the complement.
    let mut z = Vec::with_capacity(jred.len());
    for dirs in &nom.basis {
        for _ in dirs {
            z.push(draw_sym(&mut cur));
        }
    }
    let zp = qr.project_out(&z);
    let ss = sum_sq(&zp);
    if ss <= sum_sq(&z).scale_pow2(PROJECTION_FLOOR_EXP) {
        return Err(degenerate("n_points", "the projected residual vector vanished".to_string()));
    }
    // `rms_chosen` is the RMS of the constructed residuals (the requested one for LSNULL).
    let (r, rms_chosen, stress) = match variant.residuals {
        Residuals::Fixed => {
            let factor = (rms * (Hp::from_u64(n as u64) / ss).map_err(&he)?.sqrt().map_err(&he)?)
                .checked_finite()
                .map_err(&he)?;
            let mut r: Vec<Vec<Hp>> = Vec::with_capacity(n);
            let mut it = zp.iter();
            for dirs in &nom.basis {
                r.push(dirs.iter().map(|_| it.next().copied().unwrap_or(Hp::OVERFLOW) * factor).collect());
            }
            (r, rms, None)
        }
        Residuals::Stress(design) => {
            let lens: Vec<usize> = nom.basis.iter().map(Vec::len).collect();
            let built = crate::stress::construct(&qr, &zp, &lens, sol.r, design, &mut cur)
                .map_err(|fail| fail.into_ls_error(index))?;
            (built.residuals, built.construction.rms(), Some(built.construction))
        }
    };

    // Reach: every residual stays within a quarter of the local radius.
    for (j, (rj, lim)) in r.iter().zip(nom.reach.iter()).enumerate() {
        if let (Some(lim), Some(first)) = (lim, rj.first()) {
            if first.abs() > *lim {
                return Err(degenerate(
                    "rms",
                    format!("the residual at point {j} exceeds a quarter of the local radius"),
                ));
            }
        }
    }

    // Displace along the normals and certify the chosen solution there (REQ-001).
    let mut displaced = Vec::with_capacity(n);
    for ((x, rj), dirs) in nom.points.iter().zip(r.iter()).zip(nom.basis.iter()) {
        let mut p = *x;
        for (c, dir) in rj.iter().zip(dirs.iter()) {
            p = axpy(p, *c, *dir);
        }
        displaced.push(p);
    }
    let (res_d, jac_d) = eval_all(&sol, &displaced, &zeros).map_err(&he)?;
    let expected = expected_components(family, &r, &nom.basis);
    let tol = ext.try_scale_pow2(CONSTRUCTION_TOL_EXP).map_err(&he)?;
    if res_d.len() != expected.len() || res_d.iter().zip(expected.iter()).any(|(a, b)| (*a - *b).abs() > tol) {
        return Err(not_optimal("a displaced point's residual differs from its constructed residual".to_string()));
    }
    let tol50 = tol_1e_50().map_err(&he)?;
    let g0 = relative_grad_norm(&jac_d, &res_d).map_err(&he)?;
    if g0 >= tol50 {
        return Err(not_optimal("relative gradient norm at the chosen solution is not below 1e-50".to_string()));
    }

    // Round, recompute (REQ-002) and polish.
    let mut rounded = Vec::with_capacity(n);
    let mut decimals = Vec::with_capacity(n);
    for p in &displaced {
        let mut xr = ZERO3;
        let mut ds: [String; 3] = Default::default();
        for ((src, dst), dstr) in p.iter().zip(xr.iter_mut()).zip(ds.iter_mut()) {
            let d16 = round16(src).map_err(&he)?;
            *dst = Hp::parse_decimal(&d16.decimal).map_err(&he)?;
            *dstr = d16.decimal;
        }
        rounded.push(xr);
        decimals.push(ds);
    }
    let scales = param_scales(family, ext);
    // UNC.RDL.GEN.GEOM REQ-002: condition of the refinement, before refining.
    let mut condition = None;
    if variant.skip_ill_posed {
        let (_, jr) = eval_all(&sol, &rounded, &zeros).map_err(&he)?;
        match crate::geom::refinement_condition(&jr, &scales).map_err(&he)? {
            Ok(c) => condition = Some(c),
            Err(reason) => return Ok(Built::IllPosed(reason)),
        }
    }
    // A skipping variant also treats a rank refusal inside the refinement or a polish step as an
    // ill-conditioned refinement (REQ-UNC.RDL.GEN.GEOM-002); LSNULL keeps failing with it.
    let rank_skip = || Built::IllPosed(crate::geom::IllPosedReason::RefinementRankDeficient);
    let (q1, cert) = match hp_refine(|q: &[Hp]| eval_all(&sol, &rounded, q), &zeros) {
        Ok(v) => v,
        Err(HpError::Singular) if variant.skip_ill_posed => return Ok(rank_skip()),
        Err(HpError::NotConverged { iterations, grad_norm }) => {
            return Err(LsError::NotConverged { case: index, iterations, grad_norm })
        }
        Err(other) => return Err(he(other)),
    };
    let mut q = q1;
    let mut polish = 0u32;
    while polish < MAX_POLISH_STEPS {
        let (res, jac) = eval_all(&sol, &rounded, &q).map_err(&he)?;
        let neg: Vec<Hp> = res.iter().map(|v| -*v).collect();
        let dp = match Qr::factor(&jac).and_then(|f| f.solve(&neg)) {
            Ok(dp) => dp,
            Err(HpError::Singular) if variant.skip_ill_posed => return Ok(rank_skip()),
            Err(other) => return Err(he(other)),
        };
        polish += 1;
        let mut small = true;
        for ((qi, di), s) in q.iter_mut().zip(dp.iter()).zip(scales.iter()) {
            *qi = (*qi + *di).checked_finite().map_err(&he)?;
            if di.abs() > s.scale_pow2(POLISH_FLOOR_EXP) {
                small = false;
            }
        }
        if small {
            break;
        }
    }
    let (res, jac) = eval_all(&sol, &rounded, &q).map_err(&he)?;
    let g1 = relative_grad_norm(&jac, &res).map_err(&he)?;
    if g1 >= tol50 {
        return Err(LsError::NotConverged { case: index, iterations: cert.iterations + polish, grad_norm: g1 });
    }
    // Second-order certificate: a strict local minimum, not a saddle Gauss-Newton contracted onto.
    let hess = second::scaled_hessian(&sol, &rounded, &q, &scales).map_err(&he)?;
    let hessian_margin = positive_definite_margin(&hess)
        .map_err(|refusal| LsError::HessianNotPositiveDefinite { case: index, refusal })?;

    // Reference outputs.
    let f_ref = feature_at(&sol, &q).map_err(&he)?;
    let f_con = feature_at(&sol, &zeros).map_err(&he)?;
    let mut sum = ZERO3;
    for p in &rounded {
        sum = geom::add(sum, *p);
    }
    let nh = Hp::from_u64(n as u64);
    let centroid = [(sum[0] / nh).map_err(&he)?, (sum[1] / nh).map_err(&he)?, (sum[2] / nh).map_err(&he)?];
    let rms_ref = (sum_sq(&res) / nh).map_err(&he)?.sqrt().map_err(&he)?;
    let outs = outputs(family, &f_ref, &f_con, centroid, rms_ref, rms_chosen).map_err(&he)?;

    // Points blob and record.
    let points_value = CValue::Obj(BTreeMap::from([
        ("format".to_string(), CValue::Str(POINTS_FORMAT.to_string())),
        (
            "points".to_string(),
            CValue::Arr(
                decimals.iter().map(|p| CValue::Arr(p.iter().map(|s| CValue::Str(s.clone())).collect())).collect(),
            ),
        ),
        ("unit".to_string(), CValue::Str("m".to_string())),
    ]));
    let rec_err = |error: RdlError| LsError::Record { case: index, error };
    let points_blob = to_canonical_bytes(&points_value)
        .map_err(|_| rec_err(RdlError::Internal { reason: "canonical encoding of the points blob" }))?;
    let points_digest = Digest::from_bytes(fid_canon::digest_bytes(&points_blob).0);
    let generator = GeneratorRecord {
        family: variant.name.to_string(),
        method: METHOD.to_string(),
        tool_version: env!("CARGO_PKG_VERSION").to_string(),
        seed,
        precision_bits: PRECISION_BITS,
        digits: REFERENCE_DIGITS as u32,
    };
    generator.validate().map_err(&he)?;
    let method = match &stress {
        None => method_text(
            variant.name,
            params.n_points,
            &format!("rms_m={}", params.rms),
            params.extent,
            index,
            &variant.meta,
        ),
        Some(s) => {
            let meta = format!("{}{}", variant.meta, s.metadata_suffix().map_err(&he)?);
            let rms_text = format!(
                "pre_projection_rms_m={}",
                s.pre_projection_rms().to_decimal_sig(crate::stress::METADATA_DIGITS).map_err(&he)?
            );
            method_text(variant.name, params.n_points, &rms_text, params.extent, index, &meta)
        }
    };
    let value = record_value(family, &method, index, &generator, &points_digest, &outs, variant).map_err(&he)?;
    let record = RdlDataset::from_value(&value).map_err(rec_err)?;
    let case = GeneratedCase {
        family,
        index,
        record,
        points: decimals,
        points_blob,
        generator,
        construction_grad_norm: g0,
        refine: cert,
        polish_steps: polish,
        final_grad_norm: g1,
        hessian_margin,
        stress,
    };
    Ok(Built::Case(Box::new(case), condition))
}

// ------------------------------------------------------------------ outputs and record

/// One reference output: name, kind, recomputed value and the chosen solution's value.
struct Out {
    name: &'static str,
    kind: Kind,
    reference: Hp,
    chosen: Hp,
}

/// `[x, y, z]` named outputs.
fn out3(names: [&'static str; 3], kind: Kind, reference: V3, chosen: V3) -> Vec<Out> {
    names
        .into_iter()
        .zip(reference.into_iter().zip(chosen))
        .map(|(name, (reference, chosen))| Out { name, kind, reference, chosen })
        .collect()
}

/// Foot of `g` on the axis `(c, d)` and its axial coordinate.
fn axis_foot(c: V3, d: V3, g: V3) -> (V3, Hp) {
    let t = dot(sub(g, c), d);
    (axpy(c, t, d), t)
}

/// Angle between unit vectors `a` and `b`, `atan2(|a x b|, a . b)`.
fn angle_between(a: V3, b: V3) -> Result<Hp, HpError> {
    Hp::atan2(norm(cross(a, b))?, dot(a, b))
}

/// Direction shift output: name, recomputed and chosen unit direction.
type ShiftAngle = Option<(&'static str, V3, V3)>;

fn outputs(
    family: Family,
    fr: &geom::Feature,
    fc: &geom::Feature,
    g: V3,
    rms_ref: Hp,
    rms_chosen: Hp,
) -> Result<(Vec<Out>, ShiftAngle), HpError> {
    const POINT: [&str; 3] = ["point_x", "point_y", "point_z"];
    const CENTRE: [&str; 3] = ["centre_x", "centre_y", "centre_z"];
    const DIR: [&str; 3] = ["dir_x", "dir_y", "dir_z"];
    const NORMAL: [&str; 3] = ["normal_x", "normal_y", "normal_z"];
    let mut v = Vec::new();
    match family {
        Family::Line | Family::Cylinder | Family::Cone => {
            let (pr, tr) = axis_foot(fr.c, fr.d, g);
            let (pc, tc) = axis_foot(fc.c, fc.d, g);
            v.extend(out3(POINT, Kind::Length, pr, pc));
            v.extend(out3(DIR, Kind::Dimensionless, fr.d, fc.d));
            if family == Family::Cylinder {
                v.push(Out { name: "radius", kind: Kind::Length, reference: fr.r, chosen: fc.r });
            }
            if family == Family::Cone {
                let (sr, cr) = fr.alpha.try_sin_cos()?;
                let (sc, cc) = fc.alpha.try_sin_cos()?;
                let rr = fr.r + (tr * sr / cr)?;
                let rc = fc.r + (tc * sc / cc)?;
                v.push(Out { name: "radius", kind: Kind::Length, reference: rr, chosen: rc });
                v.push(Out { name: "half_angle", kind: Kind::Angle, reference: fr.alpha, chosen: fc.alpha });
            }
        }
        Family::Plane => {
            let pr = sub(g, scale(fr.d, dot(sub(g, fr.c), fr.d)));
            let pc = sub(g, scale(fc.d, dot(sub(g, fc.c), fc.d)));
            v.extend(out3(POINT, Kind::Length, pr, pc));
            v.extend(out3(NORMAL, Kind::Dimensionless, fr.d, fc.d));
        }
        Family::Circle => {
            v.extend(out3(CENTRE, Kind::Length, fr.c, fc.c));
            v.extend(out3(NORMAL, Kind::Dimensionless, fr.d, fc.d));
            v.push(Out { name: "radius", kind: Kind::Length, reference: fr.r, chosen: fc.r });
        }
        Family::Sphere => {
            v.extend(out3(CENTRE, Kind::Length, fr.c, fc.c));
            v.push(Out { name: "radius", kind: Kind::Length, reference: fr.r, chosen: fc.r });
        }
    }
    v.push(Out { name: "rms", kind: Kind::Length, reference: rms_ref, chosen: rms_chosen });
    let angle = match family {
        Family::Line | Family::Cylinder | Family::Cone => Some(("dir_shift_angle", fr.d, fc.d)),
        Family::Plane | Family::Circle => Some(("normal_shift_angle", fr.d, fc.d)),
        Family::Sphere => None,
    };
    Ok((v, angle))
}

/// Smallest `f64` at or above the non-negative `x`.
fn f64_at_or_above(x: Hp) -> Result<f64, HpError> {
    let f = x.to_f64();
    if !f.is_finite() || f < 0.0 {
        return Err(HpError::Domain("test uncertainty is not a finite non-negative binary64"));
    }
    if Hp::from_f64(f)? >= x {
        Ok(f)
    } else {
        Ok(f64::from_bits(f.to_bits() + 1))
    }
}

fn hex_wire(f: f64) -> Result<String, HpError> {
    HexF64::from_f64(f).map(HexF64::to_wire).ok_or(HpError::Domain("value is not a finite binary64"))
}

fn output_value(name: &str, kind: Kind, value: Hp, tu: Hp) -> Result<CValue, HpError> {
    let s = |x: String| CValue::Str(x);
    Ok(CValue::Obj(BTreeMap::from([
        ("kind".to_string(), s(kind.as_str().to_string())),
        ("name".to_string(), s(name.to_string())),
        ("test_uncertainty_hex".to_string(), s(hex_wire(f64_at_or_above(tu)?)?)),
        ("value_dec".to_string(), s(value.to_decimal_sig(REFERENCE_DIGITS)?)),
        ("value_hex".to_string(), s(hex_wire(value.to_f64())?)),
    ])))
}

fn record_value(
    family: Family,
    method: &str,
    index: u32,
    generator: &GeneratorRecord,
    points_digest: &Digest,
    (outs, shift_angle): &(Vec<Out>, ShiftAngle),
    variant: &Variant,
) -> Result<CValue, HpError> {
    let s = |x: &str| CValue::Str(x.to_string());
    let seed = generator.seed;
    let floor = Hp::parse_decimal(TEST_UNCERTAINTY_FLOOR)?;
    let mut outputs = Vec::with_capacity(2 * outs.len() + 1);
    for o in outs {
        let shift = o.reference - o.chosen;
        let tu = if shift.abs() > floor { shift.abs() } else { floor };
        outputs.push(output_value(o.name, o.kind, o.reference, tu)?);
    }
    for o in outs {
        outputs.push(output_value(&format!("{}_shift", o.name), o.kind, o.reference - o.chosen, floor)?);
    }
    if let Some((name, reference, chosen)) = shift_angle {
        outputs.push(output_value(name, Kind::Angle, angle_between(*reference, *chosen)?, floor)?);
    }
    let mut rec = BTreeMap::new();
    rec.insert("aim".to_string(), s(family.aim()));
    rec.insert("cross_check".to_string(), CValue::Arr(Vec::new()));
    rec.insert(
        "generator".to_string(),
        CValue::Obj(BTreeMap::from([
            ("id".to_string(), s(GENERATOR_TOOL_ID)),
            ("seed".to_string(), s(&seed.to_string())),
            (
                "version".to_string(),
                s(&format!(
                    "{}+{}.v{FAMILY_VERSION}.p{}.d{}",
                    generator.tool_version, variant.name, generator.precision_bits, generator.digits
                )),
            ),
        ])),
    );
    rec.insert("id".to_string(), s(&format!("rdl:G/{}/{}/{:04}", family.aim(), variant.case_tag, index + 1)));
    rec.insert(
        "inputs".to_string(),
        CValue::Arr(vec![CValue::Obj(BTreeMap::from([
            ("digest".to_string(), s(points_digest.as_str())),
            ("role".to_string(), s("points")),
            ("unit".to_string(), s("m")),
        ]))]),
    );
    rec.insert("licence".to_string(), s(LICENCE));
    rec.insert(
        "provenance".to_string(),
        CValue::Obj(BTreeMap::from([("method".to_string(), s(method)), ("source".to_string(), s(variant.source))])),
    );
    rec.insert(
        "reference".to_string(),
        CValue::Obj(BTreeMap::from([
            ("outputs".to_string(), CValue::Arr(outputs)),
            ("precision_digits".to_string(), CValue::Num(f64::from(PRECISION_DIGITS))),
        ])),
    );
    rec.insert("schema".to_string(), s(fid_rdl::SCHEMA));
    rec.insert("tier".to_string(), s("G"));
    rec.insert("visibility".to_string(), s("public"));
    Ok(CValue::Obj(rec))
}
