//! Covariance and weight export for networks and transforms. Spec node `UNC.INST.WEIGHT`,
//! algorithm [`ALGORITHM_ID`] = `unc.inst.weights@1.0.0`.
//!
//! [`weights`] turns one observation covariance `S` (an `n x n` matrix in m², `n` = 1, 2 or
//! 3) into the forms adjustment and alignment solvers consume: the weight matrix
//! `W = S^-1` and the whitening factor `L^-1`, where `S = L L^T` is the Cholesky factor
//! (`L^-1 x` has identity covariance), together with the numerical rank and a condition
//! estimate (REQ-UNC.INST.WEIGHT-001). A rank-deficient or ill-conditioned `S` is refused
//! under [`WeightPolicy::Strict`] and gets the eigen pseudo-inverse under
//! [`WeightPolicy::Pseudo`] (REQ-UNC.INST.WEIGHT-003). [`weights_batch`] serves arrays of
//! observations (REQ-UNC.INST.WEIGHT-004).
//!
//! # Rules (pinned; first failure wins)
//!
//! 1. **Shape:** `n == 0` is `dimension_mismatch`, `n > 3` is `dimension_unsupported` (the
//!    exact evaluation of rules 5 and 7 is written for `n <= 3`: the point, plane and line
//!    observations of networks and transforms), then `data.len() != n * n` is
//!    `dimension_mismatch`.
//! 2. **Policy:** `Pseudo { rank_tol }` needs a finite `rank_tol` with
//!    [`RANK_TOL_MIN`] `<= rank_tol < 1`; otherwise `invalid_policy` with the reason. An
//!    eigenvalue below `1e-12` times the largest makes the covariance ill-conditioned by
//!    REQ-003's own limit, so a smaller `rank_tol` would keep exactly the components that
//!    rule refuses.
//! 3. **Entries** (`data` row-major): the first NaN or infinity (row-major index) is
//!    `invalid_covariance{not_finite}`; then the first pair `i < j` (row-major) with
//!    `S[i][j] != S[j][i]` is `invalid_covariance{not_symmetric}` (REQ-002: exact symmetry;
//!    `-0.0` equals `+0.0`). Then, with `mx` the total-order maximum of `|S[i][j]|`,
//!    `0 < mx < 2^-1022` is `unsupported_scale` (the eigendecomposition refuses a
//!    subnormal-scale matrix).
//! 4. **Eigenvalues:** `fid_num::la::sym_eig` (cyclic Jacobi, `rel_tol = 0`) gives the
//!    ascending eigenvalues `lam` and the eigenvectors `V` (columns). A `fid-num` error (for
//!    example no convergence within the sweep limit) is `numeric`; a non-converged result is
//!    never used. With `lam_min = lam[0]`, `lam_max = lam[n-1]`:
//!    `norm = total_max(|lam_min|, |lam_max|)` (the 2-norm estimate) and the tie-break margin
//!    `margin = ((16 * n) * u) * norm` (`u = 2^-53`, three roundings). The margin covers the
//!    eigenvalue error `10 n u ||S||_2` of `KRN.NUM.LA.EIG` REQ-006 (measured on that leaf's
//!    fixtures and by random search in this leaf's oracle, `[unverified]` as a proof) plus
//!    the roundings of the threshold products below.
//! 5. **Exact definiteness:** the leading principal minors `D1 = S00`,
//!    `D2 = S00 S11 - S01²` and `D3 = det S` are evaluated exactly (see "Exact arithmetic");
//!    `positive_definite` is `D1 > 0 && .. && Dn > 0` (Sylvester's criterion, no rounding).
//!    If not positive definite: `limit = 1e-12 * norm` (one rounding); `lam_min < -limit`
//!    is `invalid_covariance{negative_eigenvalue}` carrying `lam_min`, `limit` and
//!    `near_limit = |lam_min + limit| <= margin` (REQ-002). A positive-definite covariance is
//!    never refused here.
//! 6. **Conditioning:** `thr = 1e-12 * lam_max` (one rounding);
//!    `ill = !(lam_min > 0 && lam_min >= thr)` (the product form of `cond > 1e12`), and
//!    `near_limit = norm > 0 && |lam_min - thr| <= margin`. The condition estimate is
//!    `cond = lam_max / lam_min` (one division) when `lam_min > 0` and the quotient is
//!    finite, else `+inf`.
//! 7. **Full rank** (`positive_definite && !ill`, under either policy): `W[i][j] = C[i][j] /
//!    Dn` with `C` the cofactors of `S` (the adjugate of a symmetric matrix is symmetric),
//!    and the row `k` of `L^-1` is `adj(S_k)[k][0..=k] / sqrt(D_k D_(k-1))` with `S_k` the
//!    leading `k x k` block and `D_0 = 1`: row 0 is `[1] / sqrt(D1)`, row 1
//!    `[-S01, S00] / sqrt(D2 D1)`, row 2 `[C02, C12, D2] / sqrt(D3 D2)`; above the diagonal
//!    is `+0.0`. Every cofactor and minor is exact; each is rounded once to 53 bits (nearest,
//!    ties to even) with an unbounded exponent, and then `W = C / Dn` is one division, and
//!    `L^-1` uses `sqrt` of each rounded minor (one rounding each), one product
//!    `sqrt(D_k) * sqrt(D_(k-1))` (none for `k = 1`) and one division. The mantissa and the
//!    binary exponent are carried separately, so no intermediate overflows or underflows;
//!    only the final conversion to binary64 can: an exponent above 1023 is `numeric`
//!    (`Infinite` with the output index: `W` entries `0 .. n²` row-major, then the whitening
//!    entries `n² ..` row-major), and a result below `2^-1022` is rounded once more into the
//!    subnormal range (or to zero) and sets the flag `output_underflow`. An exactly zero
//!    cofactor gives `+0.0`.
//! 8. **Otherwise** (`!positive_definite` or `ill`): `Strict` is `ill_conditioned`, carrying
//!    the exact `positive_definite` and sign of `Dn`, `cond` and `near_limit`
//!    (REQ-003). `Pseudo { rank_tol }` keeps the eigenpairs `i` (ascending) with
//!    `lam[i] > rank_tol * lam_max` (one rounding; none when `lam_max <= 0`), so `rank` is
//!    their count, and returns `W[r][c] = sum_i (V[r][i] * V[c][i]) / lam[i]` (each term two
//!    roundings, summed left to right from `+0.0` over the kept `i`, `r <= c` mirrored) and
//!    the whitening rows `V[.][i] / sqrt(lam[i])` (one `rank x n` row per kept `i`), with the
//!    flags `pseudo_inverse` and, when `rank < n`, `rank_deficient`. A non-finite entry is
//!    `numeric`; a non-zero entry below `2^-1022` sets `output_underflow`.
//! 9. Every output entry plus `0.0`, so `-0.0` is written as `+0.0`.
//!
//! # Exact arithmetic
//!
//! Every minor and cofactor of an `n <= 3` matrix is a signed sum of products of at most
//! three entries. Each entry is split into its integer significand and binary exponent
//! (`x = ±m 2^e`, `e >= -1074`), each product is formed exactly as an integer of at most 159
//! bits, and the terms are added at their exponents into a two's-complement integer
//! accumulator (at most [`EXACT_ACC_BITS`] bits; its bit 0 weighs the smallest term
//! exponent). No floating-point operation is involved, so subnormal entries and products that
//! would underflow are exact too. The sum is then rounded once to 53 bits (nearest, ties to
//! even), keeping its exponent as an integer.
//!
//! # Accuracy (REQ-UNC.INST.WEIGHT-001)
//!
//! Counting each rounding as at most `u = 2^-53` relative: on the full-rank path every entry
//! of `W` satisfies `|W_ij - (S^-1)_ij| <= W_REL_ERR |(S^-1)_ij|`, with
//! [`W_REL_ERR`] `>= (1+u)²/(1-u) - 1` (three roundings: cofactor, determinant, division),
//! and every entry of `L^-1` satisfies the same with [`WHITEN_REL_ERR`]
//! `>= (1+u)²/(1-u)^4 - 1` (cofactor, two minors, two square roots, product, division; a
//! rounded minor counts half inside its square root). Both hold whenever `output_underflow`
//! is not set; the oracle checks them against exact rational references by random search.
//! It follows that the exact `||W S - I||_max <= n W_REL_ERR cond(S)`, far inside REQ-001's
//! `1e-12 cond(S)`, and, as the condition number is at most about `1e12` on this path
//! (the estimate's own error is below `0.4 %` there), the rounded `W` is positive definite.
//! `cond` is an estimate from the computed eigenvalues (rule 6), not a bound.
//!
//! The pseudo-inverse of rule 8 states no bound: its accuracy is limited by the eigenvector
//! accuracy, and its rounded form may be slightly indefinite, so it always carries
//! `pseudo_inverse`, which makes [`WeightFlags::is_validated`] false. So does a conditioning
//! decision within the margin of rule 6 (`cond_near_limit`) and `output_underflow`.
//!
//! The covariance is the caller's (for example derived from a declared instrument model,
//! D-045); the weights are derived from it and are never a measured quantity.
//!
//! Determinism: D0. KNP-1: no FMA, no `f64::min`/`max`, square roots only through
//! `fid_num::f`, a NaN is always an error, no hash containers, no panics.

use core::cmp::Ordering;
use core::fmt;

use fid_num::la::{sym_eig_with_sweep_limit, Mat, EIG_MAX_SWEEPS};
use fid_num::{f, NumError};

use super::Cov3;

/// Algorithm ID of [`weights`].
pub const ALGORITHM_ID: &str = "unc.inst.weights@1.0.0";

/// Largest supported dimension (rule 1).
pub const MAX_N: usize = 3;

/// REQ-002 and REQ-003 factor: `1e-12` (the double nearest), used as `1e-12 * norm`
/// (negative-eigenvalue limit) and `1e-12 * lam_max` (the `cond > 1e12` threshold).
pub const TOL_1E12: f64 = 1e-12;

/// Smallest accepted `rank_tol` of [`WeightPolicy::Pseudo`] (rule 2).
pub const RANK_TOL_MIN: f64 = 1e-12;

/// Relative error bound of every full-rank `W` entry: at least `(1+u)²/(1-u) - 1`
/// (module section on accuracy).
pub const W_REL_ERR: f64 = 3.3307e-16;

/// Relative error bound of every full-rank whitening entry: at least
/// `(1+u)²/(1-u)^4 - 1` (module section on accuracy).
pub const WHITEN_REL_ERR: f64 = 6.6614e-16;

/// Tie-break margin factor of rule 4: `margin = ((16 * n) * u) * norm`.
pub const MARGIN_FACTOR: f64 = 16.0;

/// Width in bits of the exact accumulator (module section on exact arithmetic): 100 limbs
/// of 64 bits. The term exponents of one sum span at most 6135 bits (products of three
/// doubles lie in `[-3222, 2913]`), and the accumulator reserves 196 bits above the largest
/// (192-bit magnitudes, up to eight terms, the sign), so at most 99 limbs are used.
pub const EXACT_ACC_BITS: usize = LIMBS * 64;

const LIMBS: usize = 100;

const OP: &str = "unc.inst.weights";

/// Unit roundoff `2^-53`.
const U: f64 = 1.0 / 9_007_199_254_740_992.0;

/// How a rank-deficient or ill-conditioned covariance is handled (REQ-003).
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum WeightPolicy {
    /// Refuse it with `ill_conditioned`.
    Strict,
    /// Return the eigen pseudo-inverse over the eigenvalues above `rank_tol * lam_max`.
    Pseudo {
        /// Relative eigenvalue threshold, `RANK_TOL_MIN <= rank_tol < 1`.
        rank_tol: f64,
    },
}

/// A small row-major matrix (at most 3 x 3) of a [`Weight`]. Entries are finite and
/// `-0.0` is written as `+0.0`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SmallMat {
    rows: usize,
    cols: usize,
    data: [f64; 9],
}

impl SmallMat {
    /// Number of rows (0 for the whitening factor of a rank-0 pseudo-inverse).
    pub fn rows(&self) -> usize {
        self.rows
    }

    /// Number of columns.
    pub fn cols(&self) -> usize {
        self.cols
    }

    /// Entry `(i, j)`, or `None` outside the matrix.
    pub fn get(&self, i: usize, j: usize) -> Option<f64> {
        if i < self.rows && j < self.cols {
            self.data.get(i * self.cols + j).copied()
        } else {
            None
        }
    }

    /// The `rows * cols` entries' IEEE-754 bit patterns, row-major.
    pub fn to_bits(&self) -> Vec<u64> {
        self.data.iter().take(self.rows * self.cols).map(|x| x.to_bits()).collect()
    }
}

/// The form of a [`Weight`]'s whitening factor.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WhiteningForm {
    /// `n x n` lower-triangular `L^-1` with `S = L L^T` (full rank).
    LowerTriangular,
    /// `rank x n` rows `V[.][i] / sqrt(lam[i])` over the kept eigenpairs (pseudo-inverse).
    Eigenbasis,
}

/// Flags on a [`Weight`] (module section on accuracy).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WeightFlags {
    cond_near_limit: bool,
    pseudo_inverse: bool,
    rank_deficient: bool,
    output_underflow: bool,
}

impl WeightFlags {
    /// `true` when no flag is set: `W` and `L^-1` are the full-rank inverse and factor and
    /// meet [`W_REL_ERR`] and [`WHITEN_REL_ERR`], and the conditioning decision was not a
    /// tie-break.
    pub fn is_validated(&self) -> bool {
        !(self.cond_near_limit || self.pseudo_inverse || self.rank_deficient || self.output_underflow)
    }

    /// The conditioning decision of rule 6 lies within the margin of rule 4: with exact
    /// eigenvalues it might have gone the other way.
    pub fn cond_near_limit(&self) -> bool {
        self.cond_near_limit
    }

    /// `W` is the eigen pseudo-inverse of rule 8 (no accuracy bound is stated).
    pub fn pseudo_inverse(&self) -> bool {
        self.pseudo_inverse
    }

    /// The pseudo-inverse kept fewer than `n` eigenpairs (REQ-003).
    pub fn rank_deficient(&self) -> bool {
        self.rank_deficient
    }

    /// An output entry was rounded into the subnormal range or to zero (rules 7 and 8).
    pub fn output_underflow(&self) -> bool {
        self.output_underflow
    }

    /// The codes of the flags that apply, in the order `cond_near_limit`, `pseudo_inverse`,
    /// `rank_deficient`, `output_underflow`.
    pub fn codes(&self) -> Vec<&'static str> {
        [
            (self.cond_near_limit, "cond_near_limit"),
            (self.pseudo_inverse, "pseudo_inverse"),
            (self.rank_deficient, "rank_deficient"),
            (self.output_underflow, "output_underflow"),
        ]
        .into_iter()
        .filter_map(|(on, code)| on.then_some(code))
        .collect()
    }
}

/// Result of [`weights`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Weight {
    w: SmallMat,
    whitening: SmallMat,
    form: WhiteningForm,
    rank: usize,
    cond: f64,
    positive_definite: bool,
    flags: WeightFlags,
}

impl Weight {
    /// The weight matrix `W` (`n x n`, exactly symmetric), in m^-2.
    pub fn w(&self) -> &SmallMat {
        &self.w
    }

    /// The whitening factor, in m^-1 ([`Weight::whitening_form`] says which).
    pub fn whitening(&self) -> &SmallMat {
        &self.whitening
    }

    /// The form of the whitening factor.
    pub fn whitening_form(&self) -> WhiteningForm {
        self.form
    }

    /// The numerical rank: `n` on the full-rank path, the kept eigenpair count otherwise.
    pub fn rank(&self) -> usize {
        self.rank
    }

    /// The condition estimate `lam_max / lam_min` of rule 6 (`+inf` when not positive).
    pub fn cond(&self) -> f64 {
        self.cond
    }

    /// The exact Sylvester test of rule 5.
    pub fn positive_definite(&self) -> bool {
        self.positive_definite
    }

    /// The flags.
    pub fn flags(&self) -> &WeightFlags {
        &self.flags
    }
}

/// Details of `invalid_covariance{negative_eigenvalue}` (rule 5). Two values are equal
/// when every field is bit-identical.
#[derive(Debug, Clone, Copy)]
pub struct NegativeEigenvalue {
    lambda_min: f64,
    limit: f64,
    near_limit: bool,
}

impl NegativeEigenvalue {
    /// The smallest computed eigenvalue (m²).
    pub fn lambda_min(&self) -> f64 {
        self.lambda_min
    }

    /// `1e-12 * norm` (m²): eigenvalues below `-limit` are refused.
    pub fn limit(&self) -> f64 {
        self.limit
    }

    /// `|lambda_min + limit| <= margin`: the refusal is a tie-break.
    pub fn near_limit(&self) -> bool {
        self.near_limit
    }
}

impl PartialEq for NegativeEigenvalue {
    fn eq(&self, other: &Self) -> bool {
        self.lambda_min.to_bits() == other.lambda_min.to_bits()
            && self.limit.to_bits() == other.limit.to_bits()
            && self.near_limit == other.near_limit
    }
}

impl Eq for NegativeEigenvalue {}

/// Why a covariance is `invalid_covariance` (REQ-002).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CovarianceReason {
    /// `not_finite`: the first NaN or infinity, by row-major index.
    NotFinite {
        /// Row-major index.
        index: usize,
    },
    /// `not_symmetric`: the first pair `i < j` (row-major) with `S[i][j] != S[j][i]`.
    NotSymmetric {
        /// Row.
        i: usize,
        /// Column.
        j: usize,
    },
    /// `negative_eigenvalue`: an eigenvalue below `-1e-12 ||S||`.
    NegativeEigenvalue(NegativeEigenvalue),
}

impl CovarianceReason {
    /// Stable code.
    pub const fn code(&self) -> &'static str {
        match self {
            CovarianceReason::NotFinite { .. } => "not_finite",
            CovarianceReason::NotSymmetric { .. } => "not_symmetric",
            CovarianceReason::NegativeEigenvalue(_) => "negative_eigenvalue",
        }
    }
}

/// Details of `ill_conditioned` (rule 8). Two values are equal when every field is
/// bit-identical.
#[derive(Debug, Clone, Copy)]
pub struct IllConditioned {
    positive_definite: bool,
    det_sign: Ordering,
    cond: f64,
    near_limit: bool,
}

impl IllConditioned {
    /// The exact Sylvester test of rule 5.
    pub fn positive_definite(&self) -> bool {
        self.positive_definite
    }

    /// The exact sign of `det S` (`Equal`: exactly singular).
    pub fn det_sign(&self) -> Ordering {
        self.det_sign
    }

    /// The condition estimate of rule 6 (`+inf` when the smallest eigenvalue is not
    /// positive).
    pub fn cond(&self) -> f64 {
        self.cond
    }

    /// The conditioning decision lies within the margin of rule 4.
    pub fn near_limit(&self) -> bool {
        self.near_limit
    }
}

impl PartialEq for IllConditioned {
    fn eq(&self, other: &Self) -> bool {
        self.positive_definite == other.positive_definite
            && self.det_sign == other.det_sign
            && self.cond.to_bits() == other.cond.to_bits()
            && self.near_limit == other.near_limit
    }
}

impl Eq for IllConditioned {}

/// Why a [`WeightPolicy::Pseudo`] tolerance is refused (rule 2).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PolicyReason {
    /// `not_finite`: NaN or an infinity.
    NotFinite,
    /// `below_minimum`: below [`RANK_TOL_MIN`] (negative values included).
    BelowMinimum,
    /// `not_below_one`: at least 1, which would keep no eigenpair of any matrix.
    NotBelowOne,
}

impl PolicyReason {
    /// Stable code.
    pub const fn code(self) -> &'static str {
        match self {
            PolicyReason::NotFinite => "not_finite",
            PolicyReason::BelowMinimum => "below_minimum",
            PolicyReason::NotBelowOne => "not_below_one",
        }
    }
}

/// Errors of [`weights`] and [`weights_batch`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WeightError {
    /// `dimension_mismatch`: `n == 0`, or a data length that is not `n * n` (a batch: not a
    /// multiple of `n * n`).
    DimensionMismatch {
        /// The dimension passed.
        n: usize,
        /// The data length passed.
        len: usize,
    },
    /// `dimension_unsupported`: `n` above [`MAX_N`].
    DimensionUnsupported {
        /// The dimension passed.
        n: usize,
    },
    /// `invalid_policy`: a `rank_tol` refused for `reason`.
    InvalidPolicy(PolicyReason),
    /// `invalid_covariance` (REQ-002).
    InvalidCovariance(CovarianceReason),
    /// `unsupported_scale`: the largest entry magnitude is non-zero and below `2^-1022`.
    UnsupportedScale,
    /// `ill_conditioned` under [`WeightPolicy::Strict`] (REQ-003).
    IllConditioned(IllConditioned),
    /// `empty_batch`: a batch with no observation.
    EmptyBatch,
    /// `allocation_failed`: the batch result could not be reserved.
    AllocationFailed,
    /// `numeric`: a `fid-num` error (no eigen convergence, an overflow to infinity).
    Numeric(NumError),
}

impl WeightError {
    /// Stable error code.
    pub const fn code(&self) -> &'static str {
        match self {
            WeightError::DimensionMismatch { .. } => "dimension_mismatch",
            WeightError::DimensionUnsupported { .. } => "dimension_unsupported",
            WeightError::InvalidPolicy(_) => "invalid_policy",
            WeightError::InvalidCovariance(_) => "invalid_covariance",
            WeightError::UnsupportedScale => "unsupported_scale",
            WeightError::IllConditioned(_) => "ill_conditioned",
            WeightError::EmptyBatch => "empty_batch",
            WeightError::AllocationFailed => "allocation_failed",
            WeightError::Numeric(_) => "numeric",
        }
    }
}

impl From<NumError> for WeightError {
    fn from(e: NumError) -> Self {
        WeightError::Numeric(e)
    }
}

impl fmt::Display for WeightError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            WeightError::DimensionMismatch { n, len } => write!(f, "dimension_mismatch{{n {n}, len {len}}}"),
            WeightError::DimensionUnsupported { n } => write!(f, "dimension_unsupported{{n {n}}}"),
            WeightError::InvalidPolicy(r) => write!(f, "invalid_policy{{rank_tol: {}}}", r.code()),
            WeightError::InvalidCovariance(r) => {
                write!(f, "invalid_covariance{{{}", r.code())?;
                match r {
                    CovarianceReason::NotFinite { index } => write!(f, " at {index}")?,
                    CovarianceReason::NotSymmetric { i, j } => write!(f, " at ({i}, {j})")?,
                    CovarianceReason::NegativeEigenvalue(d) => {
                        write!(f, " {} below -{}", d.lambda_min, d.limit)?;
                        if d.near_limit {
                            write!(f, ", near_limit")?;
                        }
                    }
                }
                write!(f, "}}")
            }
            WeightError::UnsupportedScale => write!(f, "unsupported_scale"),
            WeightError::IllConditioned(d) => {
                write!(f, "ill_conditioned{{cond {}", d.cond)?;
                if !d.positive_definite {
                    write!(f, ", not positive definite")?;
                }
                if d.det_sign == Ordering::Equal {
                    write!(f, ", singular")?;
                }
                if d.near_limit {
                    write!(f, ", near_limit")?;
                }
                write!(f, "}}")
            }
            WeightError::EmptyBatch => write!(f, "empty_batch"),
            WeightError::AllocationFailed => write!(f, "allocation_failed"),
            WeightError::Numeric(e) => write!(f, "numeric{{{e:?}}}"),
        }
    }
}

impl std::error::Error for WeightError {}

// ---------------------------------------------------------------- exact arithmetic

/// `±mag 2^exp` with `mag` a little-endian integer of at most 192 bits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Term {
    neg: bool,
    mag: [u64; 3],
    exp: i32,
}

/// `x = (-1)^neg * m * 2^e` exactly, for a finite double (`e >= -1074`).
fn split(x: f64) -> (bool, u64, i32) {
    let bits = x.to_bits();
    let neg = bits >> 63 == 1;
    let field = (bits >> 52) & 0x7ff;
    let frac = bits & ((1_u64 << 52) - 1);
    // `field` is at most 0x7ff, so the cast is exact.
    let biased = field as i32;
    if field == 0 {
        (neg, frac, -1074)
    } else {
        (neg, frac | (1_u64 << 52), biased - 1075)
    }
}

/// The exact product `a * b * c` of three integers below `2^53` as three limbs.
fn mul3(a: u64, b: u64, c: u64) -> [u64; 3] {
    let ab = u128::from(a) * u128::from(b);
    let ab_lo = u128::from(ab as u64);
    let ab_hi = ab >> 64;
    let c = u128::from(c);
    // `ab_hi < 2^42` and `c < 2^53`, so neither product overflows.
    let lo = ab_lo * c;
    let hi = ab_hi * c;
    let mid = (lo >> 64) + u128::from(hi as u64);
    [lo as u64, mid as u64, ((hi >> 64) + (mid >> 64)) as u64]
}

/// The exact signed product of up to three finite doubles (`neg` flips the sign).
fn term(neg: bool, factors: &[f64]) -> Term {
    let mut m = [1_u64; 3];
    let mut sign = neg;
    let mut exp = 0_i32;
    for (slot, &x) in m.iter_mut().zip(factors) {
        let (s, mx, e) = split(x);
        *slot = mx;
        sign ^= s;
        exp += e;
    }
    let [a, b, c] = m;
    Term { neg: sign, mag: mul3(a, b, c), exp }
}

/// The constant `1`.
const ONE: Term = Term { neg: false, mag: [1, 0, 0], exp: 0 };

/// An exact sum rounded once to 53 bits: `±mant 2^exp` (`0 < mant < 2^53`), or zero.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Exact {
    Zero,
    NonZero { neg: bool, mant: u64, exp: i32 },
}

impl Exact {
    fn sign(self) -> Ordering {
        match self {
            Exact::Zero => Ordering::Equal,
            Exact::NonZero { neg: true, .. } => Ordering::Less,
            Exact::NonZero { neg: false, .. } => Ordering::Greater,
        }
    }
}

const ACC_RANGE: NumError = NumError::Domain { op: OP, detail: "term outside the exact accumulator" };

/// Bits `lo .. lo + 53` of the little-endian `acc` (bits past the end read as zero).
fn bits53(acc: &[u64], lo: usize) -> u64 {
    let (word, bit) = (lo / 64, lo % 64);
    let w0 = acc.get(word).copied().unwrap_or(0);
    let w1 = acc.get(word + 1).copied().unwrap_or(0);
    let v = if bit == 0 { w0 } else { (w0 >> bit) | (w1 << (64 - bit)) };
    v & ((1_u64 << 53) - 1)
}

/// Whether any bit below `pos` of `acc` is set.
fn any_below(acc: &[u64], pos: usize) -> bool {
    let (word, bit) = (pos / 64, pos % 64);
    let whole = acc.iter().take(word).any(|&w| w != 0);
    let part = bit > 0 && acc.get(word).is_some_and(|&w| w & ((1_u64 << bit) - 1) != 0);
    whole || part
}

/// The exact sum of `terms`, rounded once to 53 bits (nearest, ties to even). A term the
/// accumulator cannot hold is an error, never dropped (it cannot happen for the products of
/// at most three finite doubles that this module forms, at most eight per sum).
fn exact_sum(terms: &[Term]) -> Result<Exact, NumError> {
    let nonzero = || terms.iter().filter(|t| t.mag != [0, 0, 0]);
    let Some(base) = nonzero().map(|t| t.exp).min() else {
        return Ok(Exact::Zero);
    };
    let mut max_off = 0_usize;
    for t in nonzero() {
        let off = usize::try_from(i64::from(t.exp) - i64::from(base)).map_err(|_| ACC_RANGE)?;
        if off > max_off {
            max_off = off;
        }
    }
    if terms.len() > 8 {
        return Err(ACC_RANGE);
    }
    // Each magnitude is below 2^192 (2^159 for real products), eight of them below 2^195,
    // plus the sign bit.
    let len = (max_off + 196).div_ceil(64);
    if len > LIMBS {
        return Err(ACC_RANGE);
    }
    let mut acc = [0_u64; LIMBS];
    let acc = acc.get_mut(..len).ok_or(ACC_RANGE)?;
    for t in nonzero() {
        let off = usize::try_from(i64::from(t.exp) - i64::from(base)).map_err(|_| ACC_RANGE)?;
        let (word, bit) = (off / 64, off % 64);
        let [m0, m1, m2] = t.mag;
        let words = if bit == 0 {
            [m0, m1, m2, 0]
        } else {
            let back = 64 - bit;
            [m0 << bit, (m1 << bit) | (m0 >> back), (m2 << bit) | (m1 >> back), m2 >> back]
        };
        // Two's complement modulo 2^(64 len): the exact sum fits, so carries and borrows out
        // of the top limb cancel.
        let mut carry = false;
        for (k, slot) in acc.iter_mut().enumerate().skip(word) {
            if k >= word + words.len() && !carry {
                break;
            }
            let add = words.get(k - word).copied().unwrap_or(0);
            if t.neg {
                let (s1, b1) = slot.overflowing_sub(add);
                let (s2, b2) = s1.overflowing_sub(u64::from(carry));
                *slot = s2;
                carry = b1 || b2;
            } else {
                let (s1, c1) = slot.overflowing_add(add);
                let (s2, c2) = s1.overflowing_add(u64::from(carry));
                *slot = s2;
                carry = c1 || c2;
            }
        }
    }
    let neg = acc.last().is_some_and(|&w| w >> 63 == 1);
    if neg {
        let mut carry = true;
        for slot in acc.iter_mut() {
            let (s, c) = (!*slot).overflowing_add(u64::from(carry));
            *slot = s;
            carry = c;
        }
    }
    let Some(top) = acc.iter().rposition(|&w| w != 0) else {
        return Ok(Exact::Zero);
    };
    let top_word = acc.get(top).copied().unwrap_or(0);
    // `top_word != 0`, so `leading_zeros() <= 63`.
    let p = top * 64 + 63 - top_word.leading_zeros() as usize;
    let (mut mant, mut shift) = if p <= 52 {
        (acc.first().copied().unwrap_or(0), 0_usize)
    } else {
        let lo = p - 52;
        let mut mant = bits53(acc, lo);
        let half = bits53(acc, lo - 1) & 1 == 1;
        if half && (any_below(acc, lo - 1) || mant & 1 == 1) {
            mant += 1;
        }
        (mant, lo)
    };
    if mant == 1_u64 << 53 {
        mant = 1_u64 << 52;
        shift += 1;
    }
    let shift = i32::try_from(shift).map_err(|_| ACC_RANGE)?;
    Ok(Exact::NonZero { neg, mant, exp: base + shift })
}

/// `±m 2^e` with `1 <= m < 2` and an unbounded exponent.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Scaled {
    neg: bool,
    m: f64,
    e: i32,
}

/// `2^k` for `-1022 <= k <= 1023`.
fn pow2(k: i32) -> f64 {
    // The callers keep `k + 1023` in `1 ..= 2046`, so the cast is exact.
    f64::from_bits(((k + 1023) as u64) << 52)
}

/// `±mant 2^exp` (`0 < mant < 2^53`) as a [`Scaled`]: the conversion is exact.
fn scaled_nz(neg: bool, mant: u64, exp: i32) -> Scaled {
    // `0 < mant < 2^53`, so `1 <= bl <= 53` and `mant as f64` is exact.
    let bl = 64 - mant.leading_zeros() as i32;
    Scaled { neg, m: (mant as f64) * pow2(1 - bl), e: exp + bl - 1 }
}

fn scaled(x: Exact) -> Option<Scaled> {
    match x {
        Exact::Zero => None,
        Exact::NonZero { neg, mant, exp } => Some(scaled_nz(neg, mant, exp)),
    }
}

fn s_mul(a: Scaled, b: Scaled) -> Scaled {
    let (mut m, mut e) = (a.m * b.m, a.e + b.e);
    if m >= 2.0 {
        m *= 0.5;
        e += 1;
    }
    Scaled { neg: a.neg ^ b.neg, m, e }
}

fn s_div(a: Scaled, b: Scaled) -> Scaled {
    let (mut m, mut e) = (a.m / b.m, a.e - b.e);
    if m < 1.0 {
        m *= 2.0;
        e -= 1;
    }
    Scaled { neg: a.neg ^ b.neg, m, e }
}

/// The square root of a positive value: an odd exponent moves one factor 2 into the
/// mantissa (exact), then one rounded `sqrt` of a value in `[1, 4)`.
fn s_sqrt(a: Scaled) -> Result<Scaled, NumError> {
    let (mm, ee) = if a.e & 1 != 0 { (a.m * 2.0, a.e - 1) } else { (a.m, a.e) };
    let (mut m, mut e) = (f::sqrt(mm)?, ee / 2);
    if m >= 2.0 {
        m *= 0.5;
        e += 1;
    }
    Ok(Scaled { neg: false, m, e })
}

/// Converts to binary64 (rule 7): `(value, underflowed)`, or the overflow error with the
/// output index.
fn to_f64(s: Option<Scaled>, index: usize) -> Result<(f64, bool), NumError> {
    let Some(s) = s else {
        return Ok((0.0, false));
    };
    if s.e > 1023 {
        return Err(NumError::Infinite { op: OP, index: Some(index) });
    }
    let (v, under) = if s.e >= -1022 {
        (s.m * pow2(s.e), false)
    } else if s.e >= -2044 {
        // `s.m * 2^(e + 1022)` is normal and exact; the second product rounds once.
        ((s.m * pow2(s.e + 1022)) * pow2(-1022), true)
    } else {
        (0.0, true)
    };
    Ok((if s.neg { -v } else { v } + 0.0, under))
}

/// Leading minors (exact) and cofactor rows of an `n x n` symmetric matrix, `n <= 3`.
struct Minors {
    /// `D1 .. Dn`.
    lead: [Exact; 3],
    /// Upper-triangle cofactors `C[i][j]`, `i <= j`, row-major in a 3 x 3 array.
    cof: [[Exact; 3]; 3],
    /// The whitening numerators: row `k` holds `adj(S_(k+1))[k][0..=k]`.
    white: [[Exact; 3]; 3],
}

fn minors(n: usize, s: &[[f64; 3]; 3]) -> Result<Minors, NumError> {
    let [[a00, a01, a02], [_, a11, a12], [_, _, a22]] = *s;
    let z = Exact::Zero;
    let one = exact_sum(&[ONE])?;
    let d1 = exact_sum(&[term(false, &[a00])])?;
    let mut m = Minors { lead: [d1, z, z], cof: [[z; 3]; 3], white: [[one, z, z], [z; 3], [z; 3]] };
    if n == 1 {
        m.cof = [[one, z, z], [z; 3], [z; 3]];
        return Ok(m);
    }
    let d2 = exact_sum(&[term(false, &[a00, a11]), term(true, &[a01, a01])])?;
    let neg_a01 = exact_sum(&[term(true, &[a01])])?;
    let a00x = exact_sum(&[term(false, &[a00])])?;
    m.lead[1] = d2;
    m.white[1] = [neg_a01, a00x, z];
    if n == 2 {
        let a11x = exact_sum(&[term(false, &[a11])])?;
        m.cof = [[a11x, neg_a01, z], [z, a00x, z], [z; 3]];
        return Ok(m);
    }
    let c00 = exact_sum(&[term(false, &[a11, a22]), term(true, &[a12, a12])])?;
    let c01 = exact_sum(&[term(false, &[a02, a12]), term(true, &[a01, a22])])?;
    let c02 = exact_sum(&[term(false, &[a01, a12]), term(true, &[a11, a02])])?;
    let c11 = exact_sum(&[term(false, &[a00, a22]), term(true, &[a02, a02])])?;
    let c12 = exact_sum(&[term(false, &[a01, a02]), term(true, &[a00, a12])])?;
    let d3 = exact_sum(&[
        term(false, &[a00, a11, a22]),
        term(false, &[a01, a12, a02]),
        term(false, &[a02, a01, a12]),
        term(true, &[a00, a12, a12]),
        term(true, &[a11, a02, a02]),
        term(true, &[a22, a01, a01]),
    ])?;
    m.lead[2] = d3;
    m.cof = [[c00, c01, c02], [z, c11, c12], [z, z, d2]];
    m.white[2] = [c02, c12, d2];
    Ok(m)
}

// ---------------------------------------------------------------- the algorithm

fn check_policy(policy: WeightPolicy) -> Result<(), WeightError> {
    if let WeightPolicy::Pseudo { rank_tol } = policy {
        if !rank_tol.is_finite() {
            return Err(WeightError::InvalidPolicy(PolicyReason::NotFinite));
        }
        if rank_tol < RANK_TOL_MIN {
            return Err(WeightError::InvalidPolicy(PolicyReason::BelowMinimum));
        }
        if rank_tol >= 1.0 {
            return Err(WeightError::InvalidPolicy(PolicyReason::NotBelowOne));
        }
    }
    Ok(())
}

fn check_shape(n: usize, len: usize) -> Result<(), WeightError> {
    if n == 0 {
        return Err(WeightError::DimensionMismatch { n, len });
    }
    if n > MAX_N {
        return Err(WeightError::DimensionUnsupported { n });
    }
    if len != n * n {
        return Err(WeightError::DimensionMismatch { n, len });
    }
    Ok(())
}

/// The covariance `S` in m² (`n` = 1, 2 or 3, `data` row-major, `n * n` entries) turned into
/// weights, algorithm `unc.inst.weights@1.0.0` (module rules 1 to 9).
pub fn weights(n: usize, data: &[f64], policy: WeightPolicy) -> Result<Weight, WeightError> {
    weights_with_sweep_limit(n, data, policy, EIG_MAX_SWEEPS)
}

/// [`weights`] of a kernel [`Cov3`].
pub fn weights_cov3(cov: &Cov3, policy: WeightPolicy) -> Result<Weight, WeightError> {
    let [r0, r1, r2] = cov.rows();
    let [a, b, c] = r0;
    let [d, e, g] = r1;
    let [h, i, j] = r2;
    weights(3, &[a, b, c, d, e, g, h, i, j], policy)
}

/// What rules 4 to 6 found, for rules 7 and 8.
struct Decided<'a> {
    n: usize,
    lam: &'a [f64],
    vectors: &'a Mat,
    lam_max: f64,
    cond: f64,
    positive_definite: bool,
    cond_near_limit: bool,
}

/// Test hook, not part of the supported API: [`weights`] with an explicit eigendecomposition
/// sweep limit instead of `fid_num::la::EIG_MAX_SWEEPS`, so the integration tests can reach the
/// `numeric` no-convergence path (a limit of 0 always fails). With the default limit it is
/// identical to [`weights`]. Callers use [`weights`].
#[doc(hidden)]
pub fn weights_with_sweep_limit(
    n: usize,
    data: &[f64],
    policy: WeightPolicy,
    max_sweeps: u16,
) -> Result<Weight, WeightError> {
    check_shape(n, data.len())?;
    check_policy(policy)?;
    if let Some(index) = data.iter().position(|x| !x.is_finite()) {
        return Err(WeightError::InvalidCovariance(CovarianceReason::NotFinite { index }));
    }
    for i in 0..n {
        for j in i + 1..n {
            if data.get(i * n + j) != data.get(j * n + i) {
                return Err(WeightError::InvalidCovariance(CovarianceReason::NotSymmetric { i, j }));
            }
        }
    }
    let mut mx = 0.0_f64;
    for &x in data {
        mx = f::total_max(mx, x.abs())?;
    }
    if mx != 0.0 && mx < f64::MIN_POSITIVE {
        return Err(WeightError::UnsupportedScale);
    }
    let mut s = [[0.0_f64; 3]; 3];
    for (i, row) in s.iter_mut().enumerate().take(n) {
        for (j, slot) in row.iter_mut().enumerate().take(n) {
            *slot = data.get(i * n + j).copied().unwrap_or(0.0);
        }
    }

    // Rule 4.
    let mut buf = Vec::new();
    buf.try_reserve_exact(n * n).map_err(|_| WeightError::AllocationFailed)?;
    buf.extend_from_slice(data);
    let eig = sym_eig_with_sweep_limit(&Mat::new(n, n, buf)?, 0.0, max_sweeps)?;
    let lam = eig.values();
    let lam_min = lam.first().copied().unwrap_or(0.0);
    let lam_max = lam.last().copied().unwrap_or(0.0);
    let norm = f::total_max(lam_min.abs(), lam_max.abs())?;
    // `n <= 3`, so the cast is exact.
    let margin = ((MARGIN_FACTOR * n as f64) * U) * norm;

    // Rule 5: every leading minor exactly positive, kept as `Scaled` for rule 7.
    let m = minors(n, &s)?;
    let mut lead = [Scaled { neg: false, m: 1.0, e: 0 }; 3];
    let mut positive_definite = true;
    for (slot, d) in lead.iter_mut().zip(m.lead.iter()).take(n) {
        match *d {
            Exact::NonZero { neg: false, mant, exp } => *slot = scaled_nz(false, mant, exp),
            _ => positive_definite = false,
        }
    }
    let [d1, d2, d3] = m.lead;
    let det_sign = match n {
        1 => d1.sign(),
        2 => d2.sign(),
        _ => d3.sign(),
    };
    if !positive_definite {
        let limit = TOL_1E12 * norm;
        if lam_min < -limit {
            let near_limit = (lam_min + limit).abs() <= margin;
            return Err(WeightError::InvalidCovariance(CovarianceReason::NegativeEigenvalue(NegativeEigenvalue {
                lambda_min: lam_min + 0.0,
                limit: limit + 0.0,
                near_limit,
            })));
        }
    }

    // Rule 6.
    let thr = TOL_1E12 * lam_max;
    let well_conditioned = lam_min > 0.0 && lam_min >= thr;
    let cond_near_limit = norm > 0.0 && (lam_min - thr).abs() <= margin;
    let cond = if lam_min > 0.0 {
        let q = lam_max / lam_min;
        if q.is_finite() {
            q
        } else {
            f64::INFINITY
        }
    } else {
        f64::INFINITY
    };

    let found = Decided { n, lam, vectors: eig.vectors(), lam_max, cond, positive_definite, cond_near_limit };
    if positive_definite && well_conditioned {
        return full_rank(&found, &m, lead);
    }
    match policy {
        WeightPolicy::Strict => Err(WeightError::IllConditioned(IllConditioned {
            positive_definite,
            det_sign,
            cond,
            near_limit: cond_near_limit,
        })),
        WeightPolicy::Pseudo { rank_tol } => pseudo(&found, rank_tol),
    }
}

/// Rule 7, with `lead` the `n` exactly positive leading minors (entries past `n` are `1`).
fn full_rank(d: &Decided<'_>, m: &Minors, lead: [Scaled; 3]) -> Result<Weight, WeightError> {
    let n = d.n;
    let [l1, l2, l3] = lead;
    let det = match n {
        1 => l1,
        2 => l2,
        _ => l3,
    };
    let (r1, r2, r3) = (s_sqrt(l1)?, s_sqrt(l2)?, s_sqrt(l3)?);
    let dens = [r1, s_mul(r2, r1), s_mul(r3, r2)];
    let mut under = false;
    let mut w = [0.0_f64; 9];
    for i in 0..n {
        for j in i..n {
            let c = m.cof.get(i).and_then(|r| r.get(j)).copied().unwrap_or(Exact::Zero);
            let (v, u) = to_f64(scaled(c).map(|c| s_div(c, det)), i * n + j)?;
            under |= u;
            if let Some(slot) = w.get_mut(i * n + j) {
                *slot = v;
            }
            if let Some(slot) = w.get_mut(j * n + i) {
                *slot = v;
            }
        }
    }
    let mut white = [0.0_f64; 9];
    for (k, den) in dens.iter().enumerate().take(n) {
        for j in 0..=k {
            let c = m.white.get(k).and_then(|r| r.get(j)).copied().unwrap_or(Exact::Zero);
            let (v, u) = to_f64(scaled(c).map(|c| s_div(c, *den)), n * n + k * n + j)?;
            under |= u;
            if let Some(slot) = white.get_mut(k * n + j) {
                *slot = v;
            }
        }
    }
    Ok(Weight {
        w: SmallMat { rows: n, cols: n, data: w },
        whitening: SmallMat { rows: n, cols: n, data: white },
        form: WhiteningForm::LowerTriangular,
        rank: n,
        cond: d.cond,
        positive_definite: true,
        flags: WeightFlags {
            cond_near_limit: d.cond_near_limit,
            pseudo_inverse: false,
            rank_deficient: false,
            output_underflow: under,
        },
    })
}

/// Rule 8 under `Pseudo`.
fn pseudo(d: &Decided<'_>, rank_tol: f64) -> Result<Weight, WeightError> {
    let n = d.n;
    let rt = rank_tol * d.lam_max;
    let mut kept = [(0_usize, 0.0_f64); 3];
    let mut rank = 0_usize;
    if d.lam_max > 0.0 {
        for (i, &l) in d.lam.iter().enumerate() {
            if l > rt {
                if let Some(slot) = kept.get_mut(rank) {
                    *slot = (i, l);
                    rank += 1;
                }
            }
        }
    }
    let kept = kept.get(..rank).unwrap_or(&[]);
    let mut under = false;
    let mut check = |x: f64, index: usize| -> Result<f64, WeightError> {
        if !x.is_finite() {
            return Err(WeightError::Numeric(NumError::Infinite { op: OP, index: Some(index) }));
        }
        if x != 0.0 && x.abs() < f64::MIN_POSITIVE {
            under = true;
        }
        Ok(x + 0.0)
    };
    let v = d.vectors;
    let mut w = [0.0_f64; 9];
    for r in 0..n {
        for c in r..n {
            let mut acc = 0.0_f64;
            for &(i, l) in kept {
                acc += (v.get(r, i)? * v.get(c, i)?) / l;
            }
            let x = check(acc, r * n + c)?;
            if let Some(slot) = w.get_mut(r * n + c) {
                *slot = x;
            }
            if let Some(slot) = w.get_mut(c * n + r) {
                *slot = x;
            }
        }
    }
    let mut white = [0.0_f64; 9];
    for (row, &(i, l)) in kept.iter().enumerate() {
        let s = f::sqrt(l)?;
        for k in 0..n {
            let x = check(v.get(k, i)? / s, n * n + row * n + k)?;
            if let Some(slot) = white.get_mut(row * n + k) {
                *slot = x;
            }
        }
    }
    Ok(Weight {
        w: SmallMat { rows: n, cols: n, data: w },
        whitening: SmallMat { rows: rank, cols: n, data: white },
        form: WhiteningForm::Eigenbasis,
        rank,
        cond: d.cond,
        positive_definite: d.positive_definite,
        flags: WeightFlags {
            cond_near_limit: d.cond_near_limit,
            pseudo_inverse: true,
            rank_deficient: rank < n,
            output_underflow: under,
        },
    })
}

/// [`weights`] over a batch: `data` holds `k >= 1` covariances of dimension `n` back to back
/// (`k * n * n` entries). The results are in input order and each is bit-identical to the
/// single call on its slice (REQ-004). Refused as a whole: `n == 0` or a length that is not
/// a whole number of `n x n` blocks (`dimension_mismatch`), `n > 3`
/// (`dimension_unsupported`), no observation (`empty_batch`), a refused policy, or a result
/// vector that cannot be reserved (`allocation_failed`).
pub fn weights_batch(
    n: usize,
    data: &[f64],
    policy: WeightPolicy,
) -> Result<Vec<Result<Weight, WeightError>>, WeightError> {
    if n == 0 {
        return Err(WeightError::DimensionMismatch { n, len: data.len() });
    }
    if n > MAX_N {
        return Err(WeightError::DimensionUnsupported { n });
    }
    if data.len() % (n * n) != 0 {
        return Err(WeightError::DimensionMismatch { n, len: data.len() });
    }
    if data.is_empty() {
        return Err(WeightError::EmptyBatch);
    }
    check_policy(policy)?;
    let mut out = Vec::new();
    out.try_reserve_exact(data.len() / (n * n)).map_err(|_| WeightError::AllocationFailed)?;
    for block in data.chunks_exact(n * n) {
        out.push(weights(n, block, policy));
    }
    Ok(out)
}

/// [`weights_batch`] over kernel [`Cov3`] values (`empty_batch` when `covs` is empty).
pub fn weights_batch_cov3(
    covs: &[Cov3],
    policy: WeightPolicy,
) -> Result<Vec<Result<Weight, WeightError>>, WeightError> {
    if covs.is_empty() {
        return Err(WeightError::EmptyBatch);
    }
    check_policy(policy)?;
    let mut out = Vec::new();
    out.try_reserve_exact(covs.len()).map_err(|_| WeightError::AllocationFailed)?;
    for c in covs {
        out.push(weights_cov3(c, policy));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exact_sum_refuses_what_it_cannot_hold() {
        let far = Term { neg: false, mag: [1, 0, 0], exp: 7000 };
        assert_eq!(exact_sum(&[ONE, far]), Err(ACC_RANGE));
        assert_eq!(exact_sum(&[ONE; 9]), Err(ACC_RANGE));
    }

    #[test]
    fn exact_sum_rounds_to_nearest_even() {
        // 2^53 + 1 is a tie between 2^53 and 2^53 + 2: even wins (2^53 = 2^52 * 2^1).
        let t = Term { neg: false, mag: [(1_u64 << 53) + 1, 0, 0], exp: 0 };
        assert_eq!(exact_sum(&[t]), Ok(Exact::NonZero { neg: false, mant: 1_u64 << 52, exp: 1 }));
        // 2^53 + 3 ties between 2^53 + 2 and 2^53 + 4: 2^53 + 4 has the even mantissa.
        let t = Term { neg: false, mag: [(1_u64 << 53) + 3, 0, 0], exp: 0 };
        assert_eq!(exact_sum(&[t]), Ok(Exact::NonZero { neg: false, mant: (1_u64 << 52) + 2, exp: 1 }));
        // A sticky bit below the half breaks the tie upwards.
        let t = Term { neg: false, mag: [(1_u64 << 54) + 3, 0, 0], exp: 0 };
        assert_eq!(exact_sum(&[t]), Ok(Exact::NonZero { neg: false, mant: (1_u64 << 52) + 1, exp: 2 }));
        // Cancellation to zero and a negative result.
        assert_eq!(exact_sum(&[ONE, Term { neg: true, ..ONE }]), Ok(Exact::Zero));
        assert_eq!(exact_sum(&[Term { neg: true, ..ONE }]), Ok(Exact::NonZero { neg: true, mant: 1, exp: 0 }));
    }
}
