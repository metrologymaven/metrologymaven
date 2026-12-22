//! Sensitivities through the model graph, the combined standard uncertainty and the coverage
//! factor. Spec node `UNC.PROP.LPU.COMB`, algorithm [`ALGORITHM_ID`] = `unc.prop.lpu@1.0.0`.
//!
//! [`combine`] is the first-order law of propagation of uncertainty (JCGM 100:2008, clause 5)
//! at a point where the model has been evaluated already. It gets the values, not the
//! operators, so it could not evaluate an operator a second time if it wanted to (this
//! directory is held to that by a lint, `tests/lpu_tan_lint.rs`).
//! `prop::propagate::propagate_lpu` evaluates the model once at the estimates and calls it.
//!
//! # Values and units
//!
//! The estimate of an input is the expectation of its distribution, unless `values` has another one for it
//! ([`crate::prop::estimates`]). The result then has all estimates. Everything is in the
//! coherent SI units of the model. *Value slots* are the inputs in ID order and then the
//! output ports of every operator, operators in ID order and ports in declared order.
//!
//! # Rules (pinned; the first failure wins)
//!
//! 1. **Profile** [`LpuProfile`]: a fixed `k` in `[1, 100]`, a coverage probability in
//!    `[0.5, 0.9999]`, a `kink_factor` in `[1, 1000]`, else `invalid_profile` naming the field.
//! 2. **Degrees of freedom** are declared per input: finite, at least 1, for an input of the
//!    model and once, else `invalid_dof` naming the input. An input with a scaled-t
//!    distribution has the `nu` of that; declaring another one is `invalid_dof{conflict}`. With
//!    [`KMode::WelchSatterthwaite`], an input whose source is a type-A dataset and that has
//!    none is `dof_missing` naming the input. Any other input without is taken as exactly
//!    known.
//! 3. **Standard uncertainty** `u_i` of an input: that of its distribution
//!    (`UNC.MODEL.DIST`). With Welch-Satterthwaite a scaled-t input counts with its scale `s`,
//!    which is the experimental standard deviation of the mean: the factor
//!    `sqrt(nu / (nu - 2))` in its standard deviation is the same allowance for few readings that
//!    `k` then makes, and would be made twice.
//! 4. **Correlations** are those of the model, which `UNC.MODEL.GRAPH.CHECK` has checked. Here
//!    they may join inputs of any distribution.
//! 5. **Sensitivities.** Operators in the order of `ValidModel::order` (Kahn's, ties by node
//!    ID). Row `r` of an operator's Jacobian `J` gives the sensitivity of that output to input
//!    `i` of the model as the sum over the columns `j`, in order, of
//!    `J[r][j] * S[source of j][i]`, for the columns whose source depends on `i`
//!    (`fid_num::red::sum`).
//! 6. **Variance** of a value with the sensitivities `c`: `v = c^T V c` with
//!    `V_ij = rho_ij u_i u_j`. With `w_i = c_i u_i` scaled by one power of two, so that the
//!    largest is in `[1, 2)` (a largest one below `2^-500` is `numeric`, because its last digits
//!    may be lost), `v` is one `red::sum` over: for every input in ID order the two
//!    parts of the exact product `w_i w_i`; then for every group, for every pair `i < j` row by
//!    row, the parts of `2 rho_ij w_i w_j`. The products are split exactly (Dekker), so that
//!    correlated parts that nearly cancel do so exactly and not in the last digits of rounded
//!    squares.
//! 7. `UNC.MODEL.DIST` accepts a correlation matrix whose smallest eigenvalue is not below
//!    `-n 1e-12`. If correlated inputs take part and `v` is not above `n 1e-12 sum w_i^2`, `n` the
//!    size of the largest group, then they cancel as far as the matrix can tell. What is left may
//!    be anything up to that limit, so `v` is the limit, and the result has the flag `cancelled`.
//! 8. **`u_c = sqrt(v)`**, **`U = k u_c`**.
//! 9. **Welch-Satterthwaite:** `nu_eff = 1 / sum_g (v_g / v)^2 / nu_g` over the independent
//!    parts of `v`: every input outside the groups, and every group as one part. A group has
//!    the smallest degrees of freedom `nu_g` of its members that contribute, and the share
//!    `v_g = sum_i |a_i|` with `a_i = w_i sum_j rho_ij w_j`, which is what `v` changes by with
//!    `u_i`. If no `a_i` is negative, that is the variance of the group, and the result is exact
//!    for readings that were taken together. The model does not say how the readings were taken.
//!    If they were not taken together, then errors of the `u_i` need not cancel where the `a_i`
//!    do, and the sum of the sizes is the worst case. The flag `group_dof` says that `nu_eff` is
//!    such a lower bound: an `a_i` is negative, or the degrees of freedom of the members differ.
//!    No part with finite degrees of freedom, or `v = 0`, gives `nu_eff = infinite`. With the
//!    flag `cancelled`, `nu_eff` is the smallest of all inputs that contribute. `k` is the
//!    quantile of Student's t for `nu_eff` and `p` (`UNC.MODEL.DIST`, `coverage_factor`).
//!    `nu_eff` is not rounded down to a whole number. Below 1 it counts as 1, with the flag
//!    `dof_floor`: `k` may then be too small.
//! 10. **Kinks.** A provider that has a kink `margin` away in one of its inputs says so. If the
//!     margin is below `kink_factor` times the standard uncertainty of that input, the straight
//!     line may be the wrong one, and the result has the flag `lpu_not_applicable` naming the
//!     operator node. Every output that depends on that operator has the flag `kink_in_reach`.
//!     The numbers are still there. Here a scaled-t input always counts with its standard
//!     deviation. A kink in a combination of several inputs of one operator, such as that of
//!     `max(a, b)`, has no place in this contract.
//! 11. **Size.** Sensitivities that are not zero are kept for every value. More than
//!     [`MAX_ENTRIES`] of them in all, or in one sum, are `too_large`.
//!
//! # Canonical encoding
//!
//! [`LpuResult::canonical_json`]: RFC 8785 bytes, every member required, every double as its 16
//! lowercase hex digits of IEEE-754 bits, zeros as `+0.0`, counts as decimal strings. The
//! covariance is not written out (it has the square of the number of inputs as its size).
//! `covariance_digest` is SHA-256 over
//! `{"groups":[{"inputs":[<id>...],"matrix":[[<f64>...]...]}...],"u":[{"input","u"}...]}`. With
//! Welch-Satterthwaite an input that has degrees of freedom also has them there, as `nu`.
//!
//! Determinism D0, KNP-1: no FMA, sums through `fid_num::red`, a NaN is always an error.

use std::collections::BTreeMap;
use std::fmt;

use fid_kci::kci::json::{to_canonical, Json};
use fid_kci::kci::sha256_digest;
use fid_num::{check_finite, f, red, NumError};
use fid_types::Digest;

use crate::dist::{coverage_factor, DistError, Params, UnitCode, CORR_TAU_FACTOR, P_MAX, P_MIN};
use crate::model::{CorrelationGroup, InputSourceKind, OperatorNode, UncertaintyModel, ValidModel, VALUE_PORT};

use self::exact::{parts, scale_for};
use crate::prop::lpu::tan::{input_sources, ScalarView, TanError, TangentTable};

/// Algorithm ID of this rule set (spec card `unc.prop.lpu@1.0.0.toml`).
pub const ALGORITHM_ID: &str = "unc.prop.lpu@1.0.0";
/// Version tag of the profile.
pub const PROFILE_VERSION: &str = "lpu-profile@1";
/// Most sensitivities that are kept or added up (rule 11).
pub const MAX_ENTRIES: usize = 1 << 24;
/// Largest fixed coverage factor. The smallest is 1: an expanded uncertainty is not below `u_c`.
pub const MAX_K: f64 = 100.0;
/// Largest `kink_factor`. The smallest is 1: a kink within `u` always counts.
pub const MAX_KINK_FACTOR: f64 = 1000.0;

/// How the coverage factor is chosen.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum KMode {
    /// `U = k u_c`. No coverage probability is claimed.
    Fixed { k: f64 },
    /// `k` for the coverage probability `p` from the effective degrees of freedom.
    WelchSatterthwaite { p: f64 },
}

/// The profile `lpu-profile@1`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LpuProfile {
    pub k_mode: KMode,
    /// Rule 10.
    pub kink_factor: f64,
}

impl LpuProfile {
    /// The default: `k = 2`, `kink_factor = 3`.
    pub const DEFAULT: LpuProfile = LpuProfile { k_mode: KMode::Fixed { k: 2.0 }, kink_factor: 3.0 };
    /// Welch-Satterthwaite for 95 %, `kink_factor = 3`.
    pub const WELCH_SATTERTHWAITE: LpuProfile =
        LpuProfile { k_mode: KMode::WelchSatterthwaite { p: 0.95 }, kink_factor: 3.0 };

    /// Rule 1.
    pub fn check(&self) -> Result<(), CombError> {
        let bad = |field: &'static str| Err(CombError::InvalidProfile { field });
        match self.k_mode {
            KMode::Fixed { k } if !(1.0..=MAX_K).contains(&k) => return bad("k"),
            KMode::WelchSatterthwaite { p } if !(P_MIN..=P_MAX).contains(&p) => return bad("p"),
            _ => {}
        }
        if !(1.0..=MAX_KINK_FACTOR).contains(&self.kink_factor) {
            return bad("kink_factor");
        }
        Ok(())
    }
}

/// Errors of [`combine`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CombError {
    /// `invalid_profile`: rule 1.
    InvalidProfile { field: &'static str },
    /// `invalid_dof`: declared degrees of freedom that are not a number of at least 1
    /// (`reason` is `range`), for no input of the model (`unknown_input`), twice
    /// (`duplicate`), or other than those of the input's scaled-t distribution (`conflict`).
    InvalidDof { input: String, reason: &'static str },
    /// `dof_missing`: a type-A input without degrees of freedom (REQ-003).
    DofMissing { input: String },
    /// `values`: not one finite value per value slot.
    Values,
    /// The code of `UNC.PROP.LPU.TAN`, `no_derivative` among them, at operator node `node`.
    Tangent { node: String, error: TanError },
    /// `distribution`: an input's distribution has no finite moments.
    Dist(DistError),
    /// `numeric`: an overflow, or an underflow that would hide an uncertainty.
    Num(NumError),
    /// `too_large`: rule 11.
    TooLarge,
    /// `allocation_failed`.
    Allocation,
    /// `internal`: an invariant of a validated model did not hold.
    Internal { detail: &'static str },
}

impl CombError {
    /// Stable code.
    pub fn code(&self) -> &'static str {
        match self {
            CombError::InvalidProfile { .. } => "invalid_profile",
            CombError::InvalidDof { .. } => "invalid_dof",
            CombError::DofMissing { .. } => "dof_missing",
            CombError::Values => "values",
            CombError::Tangent { error, .. } => error.code(),
            CombError::Dist(_) => "distribution",
            CombError::Num(_) => "numeric",
            CombError::TooLarge => "too_large",
            CombError::Allocation => "allocation_failed",
            CombError::Internal { .. } => "internal",
        }
    }
}

impl From<NumError> for CombError {
    fn from(e: NumError) -> CombError {
        CombError::Num(e)
    }
}

impl From<DistError> for CombError {
    fn from(e: DistError) -> CombError {
        CombError::Dist(e)
    }
}

impl fmt::Display for CombError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let code = self.code();
        match self {
            CombError::InvalidProfile { field } => write!(f, "{code}: {field}"),
            CombError::InvalidDof { input, reason } => write!(f, "{code}: {input}: {reason}"),
            CombError::DofMissing { input } => write!(f, "{code}: {input}"),
            CombError::Tangent { node, error } => write!(f, "{node}: {error}"),
            CombError::Dist(e) => write!(f, "{code}: {e}"),
            CombError::Num(e) => write!(f, "{code}: {e}"),
            CombError::Internal { detail } => write!(f, "{code}: {detail}"),
            CombError::Values | CombError::TooLarge | CombError::Allocation => write!(f, "{code}"),
        }
    }
}

impl std::error::Error for CombError {}

/// Degrees of freedom.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Dof {
    /// Exactly known: no part with finite degrees of freedom contributes.
    Infinite,
    Finite(f64),
}

/// One output of the model.
#[derive(Debug, Clone, PartialEq)]
pub struct LpuOutput {
    /// Node ID of the output.
    pub id: String,
    pub unit: UnitCode,
    /// The value at the estimates.
    pub y: f64,
    /// Combined standard uncertainty.
    pub u_c: f64,
    /// Effective degrees of freedom; `None` for a fixed `k`, which does not need them.
    pub nu_eff: Option<Dof>,
    /// Coverage factor.
    pub k: f64,
    /// Expanded uncertainty `k u_c`.
    pub u_expanded: f64,
    /// One per input of the model, in ID order.
    pub sensitivities: Vec<f64>,
    /// Rule 7: correlated parts cancel, and `u_c` is the most that can be left.
    pub cancelled: bool,
    /// Rule 9: `nu_eff` would be below 1 and counts as 1. `k` may be too small.
    pub dof_floor: bool,
    /// Rule 9: `nu_eff` is a lower bound, because of a group of correlated inputs.
    pub group_dof: bool,
    /// Rule 10: an operator on the way to this output has a kink in reach.
    pub kink_in_reach: bool,
}

/// A kink too close to the estimates (rule 10).
#[derive(Debug, Clone, PartialEq)]
pub struct KinkHit {
    /// Node ID of the operator.
    pub operator: String,
    /// Column of its Jacobian.
    pub component: usize,
    /// Distance to the kink, in the unit of that component.
    pub margin: f64,
    /// Standard uncertainty of that component.
    pub u: f64,
}

/// The result of linear propagation.
#[derive(Debug, Clone, PartialEq)]
pub struct LpuResult {
    pub model_digest: Digest,
    pub covariance_digest: Digest,
    /// The estimates of the inputs, in ID order, if an input is mapped or an estimate is not the
    /// expectation of its distribution.
    pub estimates: Option<Vec<f64>>,
    pub profile: LpuProfile,
    /// In ID order.
    pub outputs: Vec<LpuOutput>,
    /// Not empty: the flag `lpu_not_applicable`. Operators in evaluation order, then the
    /// provider's order.
    pub kinks: Vec<KinkHit>,
}

pub(crate) fn hex(x: f64) -> Json {
    Json::Str(format!("{:016x}", (x + 0.0).to_bits()))
}

pub(crate) fn text(s: &str) -> Json {
    Json::Str(s.to_owned())
}

pub(crate) fn object(members: Vec<(&str, Json)>) -> Json {
    Json::Obj(members.into_iter().map(|(k, v)| (k.to_owned(), v)).collect())
}

impl LpuResult {
    /// Whether no kink is within reach of the uncertainty of the inputs. `true` does not say
    /// that the straight line is good enough: `UNC.PROP.VALID` finds that out.
    pub fn no_kink_in_reach(&self) -> bool {
        self.kinks.is_empty()
    }

    /// RFC 8785 bytes (see the module documentation).
    pub fn canonical_json(&self) -> Result<Vec<u8>, CombError> {
        let mut flags = Vec::new();
        for k in &self.kinks {
            flags.push(object(vec![
                ("code", text("lpu_not_applicable")),
                ("component", text(&k.component.to_string())),
                ("margin", hex(k.margin)),
                ("operator", text(&k.operator)),
                ("u", hex(k.u)),
            ]));
        }
        let mut outputs = Vec::with_capacity(self.outputs.len());
        for o in &self.outputs {
            for (set, code) in [
                (o.cancelled, "cancelled"),
                (o.dof_floor, "dof_floor"),
                (o.group_dof, "group_dof"),
                (o.kink_in_reach, "kink_in_reach"),
            ] {
                if set {
                    flags.push(object(vec![("code", text(code)), ("output", text(&o.id))]));
                }
            }
            let nu_eff = match o.nu_eff {
                None => text("absent"),
                Some(Dof::Infinite) => text("infinite"),
                Some(Dof::Finite(nu)) => hex(nu),
            };
            outputs.push(object(vec![
                ("id", text(&o.id)),
                ("k", hex(o.k)),
                ("nu_eff", nu_eff),
                ("sensitivities", Json::Arr(o.sensitivities.iter().map(|&c| hex(c)).collect())),
                ("u_c", hex(o.u_c)),
                ("u_expanded", hex(o.u_expanded)),
                ("unit", text(o.unit.as_str())),
                ("y", hex(o.y)),
            ]));
        }
        let mut profile = vec![("kink_factor", hex(self.profile.kink_factor)), ("version", text(PROFILE_VERSION))];
        match self.profile.k_mode {
            KMode::Fixed { k } => profile.extend([("k", hex(k)), ("k_mode", text("fixed"))]),
            KMode::WelchSatterthwaite { p } => profile.extend([("k_mode", text("welch_satterthwaite")), ("p", hex(p))]),
        }
        let mut doc = vec![
            ("algorithm", text(ALGORITHM_ID)),
            ("covariance", text(self.covariance_digest.as_str())),
            ("flags", Json::Arr(flags)),
            ("model", text(self.model_digest.as_str())),
            ("outputs", Json::Arr(outputs)),
            ("profile", object(profile)),
        ];
        if let Some(x) = &self.estimates {
            doc.push(("estimates", Json::Arr(x.iter().map(|&x| hex(x)).collect())));
        }
        canonical(&object(doc))
    }
}

fn canonical(doc: &Json) -> Result<Vec<u8>, CombError> {
    to_canonical(doc).map_err(|_| CombError::Internal { detail: "encoding" })
}

// ------------------------------------------------------------------ exact products

mod exact {
    /// Dekker's product: `a b = p + e` exactly, for factors of at most 2 in size whose product
    /// is not tiny (then `e` is off by less than `2^-1074`).
    fn product(a: f64, b: f64) -> (f64, f64) {
        let split = |x: f64| {
            let t = 134_217_729.0 * x;
            let hi = t - (t - x);
            (hi, x - hi)
        };
        let p = a * b;
        let ((ah, al), (bh, bl)) = (split(a), split(b));
        (p, ((ah * bh - p) + ah * bl + al * bh) + al * bl)
    }

    /// Terms whose sum is `s a b` to the last digit but one of the second part.
    pub(crate) fn parts(s: f64, a: f64, b: f64) -> [f64; 3] {
        let (p, e) = product(a, b);
        let (q, r) = product(s, p);
        [q, r, s * e]
    }

    /// A power of two that brings `largest > 0` into `[1, 2)`, or near it for numbers at the
    /// ends of the range.
    pub(crate) fn scale_for(largest: f64) -> f64 {
        let exponent = ((largest.to_bits() >> 52) & 0x7ff).clamp(1, 2045);
        f64::from_bits((2046 - exponent) << 52)
    }
}

// ------------------------------------------------------------------ the inputs

/// Rules 2 to 4: what the propagation needs of the inputs, each in ID order.
struct Inputs<'m> {
    welch: bool,
    /// Standard deviations of the distributions, for the kinks.
    sd: Vec<f64>,
    /// Standard uncertainties after rule 3.
    u: Vec<f64>,
    dof: Vec<Option<f64>>,
    groups: Vec<Group<'m>>,
    grouped: Vec<bool>,
}

struct Group<'m> {
    /// Ordinals of the inputs.
    members: Vec<usize>,
    of: &'m CorrelationGroup,
}

fn ordinal(m: &UncertaintyModel, id: &str) -> Option<usize> {
    m.inputs().binary_search_by(|n| n.id.as_bytes().cmp(id.as_bytes())).ok()
}

fn read_inputs<'m>(m: &'m UncertaintyModel, declared: &[(String, f64)], mode: KMode) -> Result<Inputs<'m>, CombError> {
    let welch = matches!(mode, KMode::WelchSatterthwaite { .. });
    let mut dof: Vec<Option<f64>> = vec![None; m.inputs().len()];
    for (id, nu) in declared {
        let bad = |reason: &'static str| CombError::InvalidDof { input: id.clone(), reason };
        let i = ordinal(m, id).ok_or(bad("unknown_input"))?;
        if !(nu.is_finite() && *nu >= 1.0) {
            return Err(bad("range"));
        }
        if dof[i].is_some() {
            return Err(bad("duplicate"));
        }
        dof[i] = Some(*nu);
    }
    let mut sd = Vec::with_capacity(m.inputs().len());
    let mut u = Vec::with_capacity(m.inputs().len());
    for (x, dof) in m.inputs().iter().zip(&mut dof) {
        let mut ui = x.distribution.std_uncertainty()?;
        sd.push(ui);
        if let Params::ScaledT { s, nu, .. } = x.distribution.params() {
            if dof.is_some_and(|d| d != nu) {
                return Err(CombError::InvalidDof { input: x.id.clone(), reason: "conflict" });
            }
            *dof = Some(nu);
            if welch {
                ui = s;
            }
        }
        let type_a = x.source.as_ref().is_some_and(|s| s.kind == InputSourceKind::TypeADataset);
        if welch && type_a && dof.is_none() {
            return Err(CombError::DofMissing { input: x.id.clone() });
        }
        u.push(ui);
    }
    let mut grouped = vec![false; u.len()];
    let mut groups = Vec::with_capacity(m.correlations().len());
    for of in m.correlations() {
        let mut members = Vec::with_capacity(of.inputs.len());
        for id in &of.inputs {
            let i = ordinal(m, id).ok_or(CombError::Internal { detail: "correlation_member" })?;
            grouped[i] = true;
            members.push(i);
        }
        groups.push(Group { members, of });
    }
    Ok(Inputs { welch, sd, u, dof, groups, grouped })
}

impl Inputs<'_> {
    fn digest(&self, m: &UncertaintyModel) -> Result<Digest, CombError> {
        let mut groups = Vec::with_capacity(self.groups.len());
        for g in &self.groups {
            let rows = g.of.matrix.iter().map(|r| Json::Arr(r.iter().map(|&x| hex(x)).collect())).collect();
            let ids = g.of.inputs.iter().map(|s| text(s)).collect();
            groups.push(object(vec![("inputs", Json::Arr(ids)), ("matrix", Json::Arr(rows))]));
        }
        let mut u = Vec::with_capacity(self.u.len());
        for ((x, &ui), dof) in m.inputs().iter().zip(&self.u).zip(&self.dof) {
            let mut members = vec![("input", text(&x.id)), ("u", hex(ui))];
            if let (true, Some(nu)) = (self.welch, *dof) {
                members.push(("nu", hex(nu)));
            }
            u.push(object(members));
        }
        Ok(sha256_digest(&canonical(&object(vec![("groups", Json::Arr(groups)), ("u", Json::Arr(u))]))?))
    }
}

// ------------------------------------------------------------------ rules 6 to 9

/// The non-zero sensitivities of one value: `(ordinal of the input, c)`, ascending.
type Row = Vec<(usize, f64)>;

/// Variance of a value, and what its parts are.
struct Variance {
    u: f64,
    cancelled: bool,
    nu_eff: Dof,
    dof_floor: bool,
    group_dof: bool,
}

/// `|w|` below which the last digits of a product may be lost: `2^-500`.
const TINY: f64 = f64::from_bits(523 << 52);

fn underflow(op: &'static str) -> CombError {
    CombError::Num(NumError::Domain { op, detail: "underflow" })
}

/// The terms of one group, pair by pair (rule 6).
fn pairs(g: &Group<'_>, w: &[f64], out: &mut Vec<f64>) {
    for (i, (&a, row)) in g.members.iter().zip(&g.of.matrix).enumerate() {
        for (&b, &rho) in g.members.iter().zip(row).skip(i + 1) {
            if w[a] != 0.0 && w[b] != 0.0 && rho != 0.0 {
                out.extend(parts(2.0 * rho, w[a], w[b]));
            }
        }
    }
}

/// The smaller of the degrees of freedom there are.
fn least(of: &[Option<f64>]) -> Option<f64> {
    of.iter().copied().flatten().reduce(|a, b| if b < a { b } else { a })
}

/// Variance of the value with the sensitivities `row`, for the standard uncertainties `u`.
fn variance(x: &Inputs<'_>, u: &[f64], row: &Row) -> Result<Variance, CombError> {
    const OP: &str = "unc.prop.lpu.variance";
    let none = Variance { u: 0.0, cancelled: false, nu_eff: Dof::Infinite, dof_floor: false, group_dof: false };
    let mut w = vec![0.0; u.len()];
    let (mut largest, mut any) = (0.0, false);
    for &(i, c) in row {
        w[i] = check_finite(OP, c * u[i])?;
        any |= c != 0.0 && u[i] != 0.0;
        if w[i].abs() > largest {
            largest = w[i].abs();
        }
    }
    if !any {
        return Ok(none);
    }
    if largest < TINY {
        return Err(underflow(OP));
    }
    let scale = scale_for(largest);
    for &(i, _) in row {
        w[i] *= scale;
    }

    let squares = |of: &mut Vec<f64>, i: usize| of.extend(parts(1.0, w[i], w[i]));
    let mut terms = Vec::new();
    for &(i, _) in row {
        squares(&mut terms, i);
    }
    let total = red::sum(&terms)?;
    let (mut widest, alone) = (0, terms.len());
    for g in &x.groups {
        let before = terms.len();
        pairs(g, &w, &mut terms);
        if terms.len() > before && g.members.len() > widest {
            widest = g.members.len();
        }
    }
    let v = if terms.len() > alone { red::sum(&terms)? } else { total };
    let limit = (widest as f64 * CORR_TAU_FACTOR) * total;
    if widest > 0 && v <= limit {
        let u = check_finite(OP, f::sqrt(limit)? / scale)?;
        let dof: Vec<_> = row.iter().filter(|&&(i, _)| w[i] != 0.0).map(|&(i, _)| x.dof[i]).collect();
        let nu = least(&dof);
        return Ok(Variance { u, cancelled: true, nu_eff: nu.map_or(Dof::Infinite, Dof::Finite), ..none });
    }
    let u = check_finite(OP, f::sqrt(v)? / scale)?;

    // Rule 9: (v_g / v)^2 / nu_g of every independent part.
    let mut shares = Vec::new();
    for &(i, _) in row {
        if let (false, Some(nu)) = (x.grouped[i], x.dof[i]) {
            let mut own = Vec::new();
            squares(&mut own, i);
            let q = red::sum(&own)? / v;
            shares.push(q * q / nu);
        }
    }
    let mut group_dof = false;
    for g in &x.groups {
        let taking_part: Vec<usize> = g.members.iter().copied().filter(|&i| w[i] != 0.0).collect();
        let dof: Vec<_> = taking_part.iter().map(|&i| x.dof[i]).collect();
        let Some(nu) = least(&dof) else {
            continue;
        };
        group_dof |= dof.iter().any(|d| *d != Some(nu));
        let mut sizes = Vec::new();
        for (&i, line) in g.members.iter().zip(&g.of.matrix) {
            let mut own = Vec::new();
            for (&j, &rho) in g.members.iter().zip(line) {
                own.extend(parts(rho, w[i], w[j]));
            }
            let a = red::sum(&own)?;
            group_dof |= a < 0.0;
            sizes.push(a.abs());
        }
        let q = red::sum(&sizes)? / v;
        shares.push(q * q / nu);
    }
    let sum = red::sum(&shares)?;
    let nu_eff = 1.0 / sum;
    // One degree of freedom by itself may give a little less than 1.
    let dof_floor = nu_eff < 1.0 - 1e-9;
    let nu_eff = if nu_eff.is_finite() { Dof::Finite(if nu_eff < 1.0 { 1.0 } else { nu_eff }) } else { Dof::Infinite };
    Ok(Variance { u, cancelled: false, nu_eff, dof_floor, group_dof })
}

// ------------------------------------------------------------------ the graph

/// The value slots (see the module documentation).
struct Slots<'m> {
    of: BTreeMap<(&'m str, &'m str), usize>,
    len: usize,
}

fn slots(m: &UncertaintyModel) -> Slots<'_> {
    let mut of = BTreeMap::new();
    for (k, x) in m.inputs().iter().enumerate() {
        of.insert((x.id.as_str(), VALUE_PORT), k);
    }
    let mut len = m.inputs().len();
    for op in m.operators() {
        for p in &op.ports_out {
            of.insert((op.id.as_str(), p.name.as_str()), len);
            len += 1;
        }
    }
    Slots { of, len }
}

impl Slots<'_> {
    fn find(&self, node: &str, port: &str) -> Result<usize, CombError> {
        self.of.get(&(node, port)).copied().ok_or(CombError::Internal { detail: "unresolved_edge" })
    }
}

/// Rule 5 for one row of a Jacobian.
fn chain(jac: &[f64], sources: &[usize], rows: &[Row]) -> Result<Row, CombError> {
    const OP: &str = "unc.prop.lpu.chain";
    let size = sources.iter().fold(0usize, |n, &s| n.saturating_add(rows[s].len()));
    if size > MAX_ENTRIES {
        return Err(CombError::TooLarge);
    }
    let mut terms: Vec<(usize, f64)> = Vec::new();
    terms.try_reserve_exact(size).map_err(|_| CombError::Allocation)?;
    for (&d, &s) in jac.iter().zip(sources) {
        for &(i, c) in &rows[s] {
            let x = check_finite(OP, d * c)?;
            if x == 0.0 && d != 0.0 && c != 0.0 {
                return Err(underflow(OP));
            }
            terms.push((i, x));
        }
    }
    // Stable: the columns stay in order within one input.
    terms.sort_by_key(|&(i, _)| i);
    let mut out = Vec::new();
    for of_one in terms.chunk_by(|a, b| a.0 == b.0) {
        let c = red::sum(&of_one.iter().map(|&(_, x)| x).collect::<Vec<_>>())?;
        if c != 0.0 {
            out.push((of_one[0].0, c));
        }
    }
    Ok(out)
}

/// Linear propagation at a point where the model has been evaluated: `values` has one value
/// per value slot. `declared` gives degrees of freedom to inputs by ID. See the module
/// documentation for the rules.
pub fn combine(
    model: &ValidModel,
    values: &[f64],
    tangents: &TangentTable,
    declared: &[(String, f64)],
    profile: &LpuProfile,
) -> Result<LpuResult, CombError> {
    profile.check()?;
    let m = model.model();
    let x = read_inputs(m, declared, profile.k_mode)?;
    let slots = slots(m);
    if values.len() != slots.len || values.iter().any(|v| !v.is_finite()) {
        return Err(CombError::Values);
    }

    let mut rows: Vec<Row> = Vec::new();
    rows.try_reserve_exact(slots.len).map_err(|_| CombError::Allocation)?;
    rows.extend((0..m.inputs().len()).map(|i| vec![(i, 1.0)]));
    rows.resize(slots.len, Vec::new());
    let mut u_of: Vec<Option<f64>> = vec![None; slots.len];
    let mut kinks = Vec::new();
    // Whether a value depends on an operator with a kink in reach.
    let mut kinked = vec![false; slots.len];
    let mut entries = m.inputs().len();
    for id in model.order() {
        let Ok(at) = m.operators().binary_search_by(|o| o.id.as_bytes().cmp(id.as_bytes())) else {
            continue;
        };
        let op: &OperatorNode = &m.operators()[at];
        let mut sources = Vec::new();
        for e in input_sources(m, op) {
            sources.push(slots.find(&e.node, &e.port)?);
        }
        let units = op.ports_in.iter().flat_map(|p| (0..p.arity).map(|_| p.unit));
        let point: Vec<ScalarView> =
            sources.iter().zip(units).map(|(&s, unit)| ScalarView { value: values[s], unit }).collect();
        let tangent = tangents.operator_jacobian(op, &point);
        let tangent = tangent.map_err(|error| CombError::Tangent { node: id.clone(), error })?;
        for (r, p) in op.ports_out.iter().enumerate() {
            let row = chain(tangent.jac.row(r)?, &sources, &rows)?;
            entries = entries.saturating_add(row.len());
            if entries > MAX_ENTRIES {
                return Err(CombError::TooLarge);
            }
            rows[slots.find(&op.id, &p.name)?] = row;
        }
        let before = kinks.len();
        for k in &tangent.kinks {
            let s = sources[k.input_component];
            let u = match u_of[s] {
                Some(u) => u,
                None if s < x.sd.len() => x.sd[s],
                None => variance(&x, &x.sd, &rows[s])?.u,
            };
            u_of[s] = Some(u);
            if k.margin < profile.kink_factor * u {
                kinks.push(KinkHit { operator: id.clone(), component: k.input_component, margin: k.margin + 0.0, u });
            }
        }
        if kinks.len() > before || sources.iter().any(|&s| kinked[s]) {
            for p in &op.ports_out {
                kinked[slots.find(&op.id, &p.name)?] = true;
            }
        }
    }

    let mut outputs = Vec::with_capacity(m.outputs().len());
    for o in m.outputs() {
        let e = m.edges().iter().find(|e| e.to.node == o.id && e.to.port == VALUE_PORT);
        let e = e.ok_or(CombError::Internal { detail: "output_edge" })?;
        let s = slots.find(&e.from.node, &e.from.port)?;
        let v = variance(&x, &x.u, &rows[s])?;
        let (k, nu_eff) = match profile.k_mode {
            KMode::Fixed { k } => (k, None),
            KMode::WelchSatterthwaite { p } => {
                let nu = if let Dof::Finite(nu) = v.nu_eff { Some(nu) } else { None };
                (coverage_factor(p, nu)?, Some(v.nu_eff))
            }
        };
        let mut sensitivities = vec![0.0; m.inputs().len()];
        for &(i, c) in &rows[s] {
            sensitivities[i] = c;
        }
        outputs.push(LpuOutput {
            id: o.id.clone(),
            unit: o.unit,
            y: values[s] + 0.0,
            u_c: v.u,
            nu_eff,
            k,
            u_expanded: check_finite("unc.prop.lpu.expanded", k * v.u)?,
            sensitivities,
            cancelled: v.cancelled,
            dof_floor: nu_eff.is_some() && v.dof_floor,
            group_dof: nu_eff.is_some() && v.group_dof,
            kink_in_reach: kinked[s],
        });
    }
    let mut moved = false;
    for (input, value) in m.inputs().iter().zip(values) {
        moved |= input.distribution.expectation()? != *value;
    }
    let estimates = moved.then(|| values.iter().take(m.inputs().len()).copied().collect());
    let covariance_digest = x.digest(m)?;
    Ok(LpuResult { model_digest: m.digest(), covariance_digest, estimates, profile: *profile, outputs, kinks })
}
