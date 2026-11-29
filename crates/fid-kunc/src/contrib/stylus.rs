//! Probe and stylus qualification contributor operator. Spec node
//! `UNC.MODEL.CONTRIB.STYLUS`, algorithm [`ALGORITHM_ID`] = `unc.contrib.stylus_radius@1.0.0`.
//!
//! A probe qualification measures a calibrated reference sphere and fits a sphere to the
//! points. The effective tip radius it finds enters every size result through the radius
//! correction, so its uncertainty is a contributor of every size characteristic.
//!
//! # Tip radius standard uncertainty (REQ-UNC.MODEL.CONTRIB.STYLUS-001)
//!
//! [`stylus_radius`] returns, in metres,
//! `u_r = sqrt((U_ref / (2 k))^2 + u_fit^2 + (F / (2 sqrt 3))^2)`, where `U_ref` is the
//! expanded uncertainty of the reference sphere diameter and `k` its coverage factor (from
//! the certificate), `u_fit` the standard uncertainty of the fitted sphere radius and `F` the
//! form residual range (from the qualification record). The diameter uncertainty is halved
//! to a radius uncertainty, and the form residual is taken as rectangular over its range
//! (`F / (2 sqrt 3)` is the standard deviation of a rectangle of width `F`), a conservative
//! project choice that the spec marks for review `[unverified]`.
//!
//! # Rules (pinned; first failure wins)
//!
//! 1. Inputs in the order `u_ref_expanded`, `coverage_factor`, `u_fit`, `form_range`: NaN or
//!    an infinity is `invalid_input{name, not_finite}`. `u_ref_expanded` and
//!    `coverage_factor` must be above zero (`invalid_input{name, not_positive}`, `-0.0`
//!    included): a zero expanded uncertainty would claim a perfect reference sphere, and the
//!    coverage factor divides. `u_fit` and `form_range` must not be below zero
//!    (`invalid_input{name, negative}`; `-0.0` is read as zero).
//! 2. `a = U_ref / (2 k)`, rounded once: `(U_ref * 0.5) / k` when `U_ref >= 2^-1021` (the
//!    halving is then exact), else `(U_ref / k) * 0.5` (the quotient cannot overflow there).
//!    A non-finite `a` (the exact value is above `f64::MAX`) is `numeric`.
//! 3. `c = F / s12` with `s12 = fid_num::f::sqrt(12.0)`, the correctly rounded `2 sqrt 3`.
//! 4. `u_r = fid_num::red::norm2([a, u_fit, c])`, in that order: the elements are scaled by
//!    a power of two, their squares summed by the fixed compensated rule and the square root
//!    scaled back, so no intermediate overflows unless the result does (`numeric`).
//! 5. `u_r == 0` can only happen when every element of the norm is zero: `a` and `c`
//!    underflowed to zero (or `F = 0`) and `u_fit = 0`, for example `U_ref = F = 5e-324`
//!    with `k = 1`, where both `2^-1075` quotients round to zero. It is
//!    `invalid_input{u_r, underflow}`, never a zero uncertainty.
//!
//! # Accuracy
//!
//! With `u = 2^-53` and the inputs taken as exact: `a` carries one rounding (relative `u`, or
//! `2^-1074` absolute when subnormal), `c` two (`2u + 2u^2`, or `2^-1075` absolute), and
//! `norm2` of the three at most `2u + 6u^2` relative plus `2^-1075` when the result is
//! subnormal. Hence `|computed - u_r| <= REL_BOUND * u_r + ABS_FLOOR`, with
//! [`REL_BOUND`] `= 4.0001 u` and [`ABS_FLOOR`] `= 2^-1072`. The fixture
//! `fixtures/unc/model/contrib/stylus_cases.json` checks this bound and the exact bit
//! patterns of an independent Python model of the pinned order on 244 cases (AC-1, 216
//! seeded and 27 boundary cases; 226 values and 18 refusals), subnormal and near-overflow
//! inputs included; AC-1's value is within 1 ulp of the decimal `sqrt(0.05) * 1e-6`.
//!
//! # Orientation and sensitivity (REQ-UNC.MODEL.CONTRIB.STYLUS-002)
//!
//! A tip radius that is too large by `dr` makes an external diameter read `2 dr` too large
//! and an internal diameter `2 dr` too small; a radius characteristic moves by `dr`.
//! [`Orientation`] selects the sensitivity `s`: `+2` external diameter, `-2` internal
//! diameter, `+1` external radius, `-1` internal radius. In operator parameters the
//! orientation is spelled as its sensitivity (any other value is
//! `invalid_input{orientation, not_an_orientation}`), because `contributor/v1` parameters
//! are numbers.
//!
//! # The operator in a sub-graph
//!
//! In the contributor `uc:stylus-qual@1.0.0` the operator node has one input port
//! [`INPUT_PORT`] `r` (`si:m`): the tip radius deviation `dr`, an input node whose
//! distribution is `N(0, u_r)` in metres (set by `fid-unc`'s typed expansion and checked by
//! `expand` against [`stylus_radius`] of the node's parameters). Its one output port
//! [`OUTPUT_PORT`] `size` (`si:m`) is `size = s * dr`, exact (a multiplication by `+-1` or
//! `+-2`) unless it overflows. The node's parameters ([`StylusParams`]) carry the
//! qualification values and the orientation, so the node records where `u_r` came from and
//! refuses parameters the operator cannot apply. [`size_deviation`] evaluates the node and
//! [`StylusTangent`] gives LPU its derivative `s` (`UNC.PROP.LPU.TAN`), exactly `-2` for an
//! internal diameter.
//!
//! `dr` is modelled as normal with standard deviation `u_r`, so a Monte Carlo evaluation
//! samples a normal tip radius deviation although one of its three terms (the form residual)
//! is taken as rectangular: the rectangular term is folded into `u_r` and not sampled as a
//! rectangle. LPU is unaffected (it uses `u_r` only); for MCM this is an approximation
//! `[unverified]`.
//!
//! Determinism: D0. KNP-1: no FMA, no `f64::min`/`max`, the square root and the reduction
//! only through `fid-num`, a NaN is always an error, no hash containers, no panics. The
//! inputs are claimed certificate and qualification values, so `u_r` is derived from those
//! claims, never measured (D-045).

use core::fmt;

use fid_kci::kci::json::{to_canonical, Json};
use fid_kci::AlgorithmId;
use fid_num::la::Mat;
use fid_num::NumError;

use crate::dist::UnitCode;
use crate::prop::lpu::tan::{OperatorTangent, ProviderError, SamplePoint, ScalarView, TangentOut};

/// Algorithm ID of the operator.
pub const ALGORITHM_ID: &str = "unc.contrib.stylus_radius@1.0.0";

/// Relative part of the accuracy bound of [`stylus_radius`]: `4.0001 * 2^-53`.
pub const REL_BOUND: f64 = 4.0001 * (f64::EPSILON / 2.0);

/// Absolute part of the accuracy bound of [`stylus_radius`] (subnormal roundings): `2^-1072`.
pub const ABS_FLOOR: f64 = f64::MIN_POSITIVE / 1_125_899_906_842_624.0;

/// The operator's input port: the tip radius deviation `dr` (`si:m`).
pub const INPUT_PORT: &str = "r";

/// The operator's output port: the size deviation (`si:m`).
pub const OUTPUT_PORT: &str = "size";

/// The operator parameter keys, in canonical (sorted) order.
pub const PARAM_KEYS: [&str; 5] = ["coverage_factor", "form_range", "orientation", "u_fit", "u_ref_expanded"];

/// Smallest `U_ref` whose halving is exact: `2^-1021`.
const HALVING_EXACT_MIN: f64 = f64::MIN_POSITIVE * 2.0;

const OP: &str = "unc.contrib.stylus_radius";

/// The four qualification values of [`stylus_radius`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct StylusQual {
    /// Expanded uncertainty `U_ref` of the reference sphere diameter (m), from the
    /// certificate.
    pub u_ref_expanded: f64,
    /// Coverage factor `k` of `U_ref`, from the certificate.
    pub coverage_factor: f64,
    /// Standard uncertainty `u_fit` of the fitted sphere radius (m), from the qualification
    /// record.
    pub u_fit: f64,
    /// Form residual range `F` of the qualification fit (m), from the qualification record.
    pub form_range: f64,
}

/// The kind of size characteristic the tip radius correction acts on (REQ-002).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Orientation {
    /// `external_diameter`: sensitivity `+2`.
    ExternalDiameter,
    /// `internal_diameter`: sensitivity `-2`.
    InternalDiameter,
    /// `external_radius`: sensitivity `+1`.
    ExternalRadius,
    /// `internal_radius`: sensitivity `-1`.
    InternalRadius,
}

impl Orientation {
    /// Every orientation, in declaration order.
    pub const ALL: [Orientation; 4] = [
        Orientation::ExternalDiameter,
        Orientation::InternalDiameter,
        Orientation::ExternalRadius,
        Orientation::InternalRadius,
    ];

    /// Stable code.
    pub const fn code(self) -> &'static str {
        match self {
            Orientation::ExternalDiameter => "external_diameter",
            Orientation::InternalDiameter => "internal_diameter",
            Orientation::ExternalRadius => "external_radius",
            Orientation::InternalRadius => "internal_radius",
        }
    }

    /// The sensitivity of the characteristic to the tip radius: `+2`, `-2`, `+1` or `-1`.
    pub const fn sensitivity(self) -> f64 {
        match self {
            Orientation::ExternalDiameter => 2.0,
            Orientation::InternalDiameter => -2.0,
            Orientation::ExternalRadius => 1.0,
            Orientation::InternalRadius => -1.0,
        }
    }

    /// The orientation whose sensitivity is exactly `v` (bit-equal), else
    /// `invalid_input{orientation, not_an_orientation}`.
    pub fn from_sensitivity(v: f64) -> Result<Orientation, StylusError> {
        Orientation::ALL
            .into_iter()
            .find(|o| o.sensitivity().to_bits() == v.to_bits())
            .ok_or(invalid("orientation", InputReason::NotAnOrientation))
    }
}

/// Why an input or a parameter is refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InputReason {
    /// `not_finite`: NaN or an infinity.
    NotFinite,
    /// `negative`: below zero.
    Negative,
    /// `not_positive`: zero (either sign) or below.
    NotPositive,
    /// `underflow`: the uncertainty rounded to zero (rule 5).
    Underflow,
    /// `not_an_orientation`: not one of the four sensitivities.
    NotAnOrientation,
    /// `not_json`: the parameter bytes are not a kernel JSON document.
    NotJson,
    /// `not_object`: the parameter set is not a JSON object.
    NotObject,
    /// `missing_key`: a parameter key is absent.
    MissingKey,
    /// `unknown_key`: a key outside [`PARAM_KEYS`].
    UnknownKey,
    /// `duplicate_key`: a key appears twice.
    DuplicateKey,
    /// `not_canonical_f64`: not 16 lowercase hex digits of a finite double other than `-0.0`.
    NotCanonicalF64,
    /// `input_count`: the node does not have exactly one input component.
    InputCount,
    /// `unit`: the input component is not in `si:m`.
    Unit,
}

impl InputReason {
    /// Stable code.
    pub const fn code(self) -> &'static str {
        match self {
            InputReason::NotFinite => "not_finite",
            InputReason::Negative => "negative",
            InputReason::NotPositive => "not_positive",
            InputReason::Underflow => "underflow",
            InputReason::NotAnOrientation => "not_an_orientation",
            InputReason::NotJson => "not_json",
            InputReason::NotObject => "not_object",
            InputReason::MissingKey => "missing_key",
            InputReason::UnknownKey => "unknown_key",
            InputReason::DuplicateKey => "duplicate_key",
            InputReason::NotCanonicalF64 => "not_canonical_f64",
            InputReason::InputCount => "input_count",
            InputReason::Unit => "unit",
        }
    }
}

/// Errors of the operator.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StylusError {
    /// `invalid_input`: the named input or parameter is refused.
    InvalidInput { name: &'static str, reason: InputReason },
    /// `numeric`: a result overflows; carries the `fid-num` error.
    Numeric(NumError),
}

impl StylusError {
    /// Stable code.
    pub const fn code(&self) -> &'static str {
        match self {
            StylusError::InvalidInput { .. } => "invalid_input",
            StylusError::Numeric(_) => "numeric",
        }
    }
}

impl fmt::Display for StylusError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            StylusError::InvalidInput { name, reason } => write!(f, "invalid_input{{{name}: {}}}", reason.code()),
            StylusError::Numeric(e) => write!(f, "numeric: {e}"),
        }
    }
}

impl std::error::Error for StylusError {}

const fn invalid(name: &'static str, reason: InputReason) -> StylusError {
    StylusError::InvalidInput { name, reason }
}

fn finite(name: &'static str, v: f64) -> Result<f64, StylusError> {
    if v.is_finite() {
        Ok(v)
    } else {
        Err(invalid(name, InputReason::NotFinite))
    }
}

fn positive(name: &'static str, v: f64) -> Result<f64, StylusError> {
    if finite(name, v)? > 0.0 {
        Ok(v)
    } else {
        Err(invalid(name, InputReason::NotPositive))
    }
}

fn non_negative(name: &'static str, v: f64) -> Result<f64, StylusError> {
    if finite(name, v)? < 0.0 {
        Err(invalid(name, InputReason::Negative))
    } else {
        // `-0.0` becomes `+0.0`.
        Ok(v + 0.0)
    }
}

/// The standard uncertainty `u_r` of the effective tip radius, in metres (module rules 1
/// to 5).
pub fn stylus_radius(q: &StylusQual) -> Result<f64, StylusError> {
    let u_ref = positive("u_ref_expanded", q.u_ref_expanded)?;
    let k = positive("coverage_factor", q.coverage_factor)?;
    let u_fit = non_negative("u_fit", q.u_fit)?;
    let form = non_negative("form_range", q.form_range)?;
    let a = if u_ref >= HALVING_EXACT_MIN { (u_ref * 0.5) / k } else { (u_ref / k) * 0.5 };
    let a = fid_num::check_finite(OP, a).map_err(StylusError::Numeric)?;
    let s12 = fid_num::f::sqrt(12.0).map_err(StylusError::Numeric)?;
    let c = form / s12;
    let u_r = fid_num::red::norm2(&[a, u_fit, c]).map_err(StylusError::Numeric)?;
    if u_r == 0.0 {
        return Err(invalid("u_r", InputReason::Underflow));
    }
    Ok(u_r)
}

/// The operator parameters of a `uc:stylus-qual` sub-graph node: the qualification values
/// and the orientation.
///
/// JSON form (kernel convention): an object with exactly the keys of [`PARAM_KEYS`], each a
/// string of 16 lowercase hex digits holding the IEEE-754 bits of a finite double other than
/// `-0.0` (`orientation` holds the sensitivity). Anything else is `invalid_input{params, ..}`
/// or, for a bad value, `invalid_input{<key>, not_canonical_f64}`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct StylusParams {
    /// The qualification values.
    pub qual: StylusQual,
    /// The characteristic's orientation.
    pub orientation: Orientation,
}

fn hex_f64(name: &'static str, v: &Json) -> Result<f64, StylusError> {
    let bad = invalid(name, InputReason::NotCanonicalF64);
    let Json::Str(s) = v else {
        return Err(bad);
    };
    if s.len() != 16 || !s.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)) {
        return Err(bad);
    }
    let bits = u64::from_str_radix(s, 16).map_err(|_| bad)?;
    let x = f64::from_bits(bits);
    if !x.is_finite() || bits == 0x8000_0000_0000_0000 {
        return Err(bad);
    }
    Ok(x)
}

fn to_hex(x: f64) -> String {
    // `-0.0` is written as `+0.0`, so every value has one spelling.
    format!("{:016x}", (x + 0.0).to_bits())
}

impl StylusParams {
    /// Reads the parameter object (see the type documentation). Values are only spelled
    /// here; [`stylus_radius`] checks them.
    pub fn from_json(v: &Json) -> Result<StylusParams, StylusError> {
        let Json::Obj(members) = v else {
            return Err(invalid("params", InputReason::NotObject));
        };
        let mut vals: [Option<f64>; 5] = [None; 5];
        for (key, value) in members {
            let Some((name, slot)) = PARAM_KEYS.into_iter().zip(vals.iter_mut()).find(|(k, _)| *k == key.as_str())
            else {
                return Err(invalid("params", InputReason::UnknownKey));
            };
            if slot.is_some() {
                return Err(invalid("params", InputReason::DuplicateKey));
            }
            *slot = Some(hex_f64(name, value)?);
        }
        let [Some(coverage_factor), Some(form_range), Some(orientation), Some(u_fit), Some(u_ref_expanded)] = vals
        else {
            return Err(invalid("params", InputReason::MissingKey));
        };
        Ok(StylusParams {
            qual: StylusQual { u_ref_expanded, coverage_factor, u_fit, form_range },
            orientation: Orientation::from_sensitivity(orientation)?,
        })
    }

    /// Reads the RFC 8785 bytes of a parameter object (the bytes an Uncertainty Model's
    /// `params_digest` is taken over). Bytes outside the kernel JSON subset are
    /// `invalid_input{params, not_json}`.
    pub fn from_canonical(bytes: &[u8]) -> Result<StylusParams, StylusError> {
        let v = crate::model::reader::read(bytes).map_err(|_| invalid("params", InputReason::NotJson))?;
        StylusParams::from_json(&v)
    }

    /// The parameter object. A non-finite value is `invalid_input{<key>, not_finite}`.
    pub fn to_json(&self) -> Result<Json, StylusError> {
        let q = &self.qual;
        let vals = [q.coverage_factor, q.form_range, self.orientation.sensitivity(), q.u_fit, q.u_ref_expanded];
        let mut members = Vec::with_capacity(PARAM_KEYS.len());
        for (key, v) in PARAM_KEYS.into_iter().zip(vals) {
            members.push((key.to_string(), Json::Str(to_hex(finite(key, v)?))));
        }
        Ok(Json::Obj(members))
    }

    /// RFC 8785 bytes of [`Self::to_json`].
    pub fn canonical_bytes(&self) -> Result<Vec<u8>, StylusError> {
        // The keys are distinct and the object is flat, so the writer cannot fail; a failure
        // would still be reported, never hidden.
        to_canonical(&self.to_json()?).map_err(|_| invalid("params", InputReason::NotJson))
    }
}

/// The slope of the sub-graph node, `d size / d dr = s`, after the parameters pass
/// [`stylus_radius`] (so a node whose qualification values the operator cannot apply is
/// refused, never differentiated).
pub fn size_slope(p: &StylusParams) -> Result<f64, StylusError> {
    stylus_radius(&p.qual)?;
    Ok(p.orientation.sensitivity())
}

/// The sub-graph node's output `size = s * dr` in metres for the tip radius deviation `dr`
/// (`-0.0` written as `+0.0`). A non-finite `dr` is `invalid_input{r, not_finite}`, checked
/// first; then the parameters through [`stylus_radius`]; an overflow is `numeric`.
pub fn size_deviation(p: &StylusParams, dr: f64) -> Result<f64, StylusError> {
    let dr = finite("r", dr)?;
    let s = size_slope(p)?;
    fid_num::check_finite(OP, s * dr).map(|v| v + 0.0).map_err(StylusError::Numeric)
}

/// The tangent provider of the operator for LPU (`UNC.PROP.LPU.TAN`): a 1x1 Jacobian
/// `[[s]]` with respect to `dr`, no kink hints.
#[derive(Debug, Clone)]
pub struct StylusTangent {
    id: AlgorithmId,
}

impl StylusTangent {
    /// The provider for [`ALGORITHM_ID`].
    pub fn new() -> Result<StylusTangent, fid_kci::CardError> {
        Ok(StylusTangent { id: AlgorithmId::parse(ALGORITHM_ID)? })
    }
}

fn provider_error(e: StylusError) -> ProviderError {
    ProviderError::new(e.code(), &e.to_string())
}

impl OperatorTangent for StylusTangent {
    fn alg_id(&self) -> &AlgorithmId {
        &self.id
    }

    fn jacobian(&self, params: &[u8], inputs: &[ScalarView]) -> Result<TangentOut, ProviderError> {
        let p = StylusParams::from_canonical(params).map_err(provider_error)?;
        let [dr] = inputs else {
            return Err(provider_error(invalid("r", InputReason::InputCount)));
        };
        if dr.unit != UnitCode::Metre {
            return Err(provider_error(invalid("r", InputReason::Unit)));
        }
        finite("r", dr.value).map_err(provider_error)?;
        let t = size_slope(&p).map_err(provider_error)?;
        let jac = Mat::new(1, 1, vec![t]).map_err(|e| provider_error(StylusError::Numeric(e)))?;
        Ok(TangentOut { jac, kinks: Vec::new() })
    }

    /// The AC-1 qualification in each orientation, at `dr = 0.75 um`. All four points or none:
    /// if any parameter set could not be written the list is empty and the harness refuses
    /// the provider (`no_sample_points`), so a failure is never silent.
    fn sample_points(&self) -> Vec<SamplePoint> {
        let qual = StylusQual { u_ref_expanded: 0.4e-6, coverage_factor: 2.0, u_fit: 0.1e-6, form_range: 0.6e-6 };
        let points: Result<Vec<SamplePoint>, StylusError> = Orientation::ALL
            .into_iter()
            .map(|orientation| {
                let params = StylusParams { qual, orientation }.canonical_bytes()?;
                Ok(SamplePoint { params, inputs: vec![ScalarView { value: 0.75e-6, unit: UnitCode::Metre }] })
            })
            .collect();
        points.unwrap_or_default()
    }
}
