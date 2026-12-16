//! Thermal expansion contributor operator. Spec node `UNC.MODEL.CONTRIB.THERM`, algorithm
//! [`ALGORITHM_ID`] = `unc.contrib.thermal@1.0.0`.
//!
//! Lengths are stated at the reference temperature of 20 °C (ISO 1). A part that is warmer
//! is longer, and a warmer scale reads shorter, so a length read off a scale at another
//! temperature deviates from the length at 20 °C.
//!
//! # Deviation (REQ-UNC.MODEL.CONTRIB.THERM-001)
//!
//! [`length_deviation`] returns, in metres,
//! `dL = L * (alpha_p * (t_p - T0) - alpha_s * (t_s - T0))`, with the length `L`, the
//! expansion coefficient and temperature of the part (`alpha_p`, `t_p`) and of the scale
//! (`alpha_s`, `t_s`), and `T0 =` [`T0_KELVIN`]. The sign is that of the reading: `dL > 0`
//! means the instrument reads too long. An instrument without a scale (or with one that
//! compensates itself) has no scale term: the scale is `None`, not a coefficient of zero
//! with an invented temperature (REQ-003).
//!
//! The formula keeps the terms of first order in the two expansions `a = alpha_p (t_p - T0)`
//! and `b = alpha_s (t_s - T0)`. Exactly, a reading exceeds the length at 20 °C by
//! `(a - b) / (1 + b)` of it. What is left out is `(a - b) b` of the length if `L` is the length
//! at 20 °C, and `(a - b) a` if it is the reading: at most `1.8e-7` at the corners of the shipped
//! contributor's ranges (`30e-6 /K` and 10 K, part and scale in opposite directions), and
//! `5e-10` for a steel part 2 K off. A coefficient that changes with temperature is not modelled.
//!
//! # Near 20 °C a linear propagation gives too little
//!
//! `alpha (t - T0)` is a product of two uncertain quantities. At `t = T0` its derivative with
//! respect to `alpha` is zero, so the law of propagation of uncertainty (first order, REQ-004)
//! has no term for the coefficient, although `L * u(alpha) * u(t)` remains for each body. How
//! much that is, for a temperature estimate of exactly 20 °C:
//!
//! - steel, `(11.5 ± 1)e-6 /K` at ± 0.5 K: the linear result is 0.4 % too low;
//! - an alloy with low expansion, `(1.2 ± 1)e-6 /K` at ± 0.5 K: 23 % too low;
//! - a scale of `(0 ± 0.1)e-6 /K` at ± 1 K: zero instead of `1e-7 * L`.
//!
//! So it matters where `u(alpha)` is not small beside `alpha`. Propagation of distributions
//! (`UNC.PROP.MCM`) has the term, and the comparison of both (`UNC.PROP.VALID`) shows the gap.
//!
//! # Rules (pinned; first failure wins)
//!
//! 1. Inputs in the order `length`, `alpha_part`, `t_part`, `alpha_scale`, `t_scale`: NaN or
//!    an infinity is `invalid_input{name, not_finite}`; a length below zero is
//!    `invalid_input{length, negative}` (`-0.0` is read as zero); a temperature not above
//!    zero kelvin is `invalid_input{name, not_positive}`. An expansion coefficient may be
//!    negative (some materials shrink when heated).
//! 2. Part: `d_p = t_p - T0`, `a = alpha_p * d_p`. Scale: `d_s = t_s - T0`,
//!    `b = alpha_s * d_s`. `r = a - b`, or `r = a` without a scale. `dL = L * r`. Each
//!    operation is rounded once, in this order, without FMA.
//! 3. A result that is not finite is `numeric`; zeros are written as `+0.0`.
//!
//! # Partial derivatives (REQ-UNC.MODEL.CONTRIB.THERM-002)
//!
//! [`length_partials`]: `d/dL = r`, `d/dalpha_p = L * d_p`, `d/dt_p = L * alpha_p`,
//! `d/dalpha_s = -(L * d_s)`, `d/dt_s = -(L * alpha_s)`, from the same rounded `d_p`, `d_s`
//! and `r`.
//!
//! # Accuracy
//!
//! With `u = 2^-53`, the inputs and the double [`T0_KELVIN`] taken as exact and no subnormal
//! intermediate: `|computed - dL| <= REL_BOUND * L * (|alpha_p * d_p| + |alpha_s * d_s|)`
//! with [`REL_BOUND`] `= 4.0001 u`. The bound is relative to the two expansions, not to
//! their difference: when part and scale expand alike, `dL` is small and its relative error
//! is not bounded, while the absolute error stays far below an atom. The same factor bounds
//! every partial derivative against its own magnitude (`d/dL` against the two expansions).
//! Between 146.6 K and 586.3 K the temperature differences are exact.
//! `fixtures/unc/model/contrib/therm_cases.json` checks these bounds and the exact bit
//! patterns against an independent Python model with rational arithmetic.
//!
//! # The operator in a sub-graph
//!
//! The node takes the length as its one parameter ([`PARAM_KEYS`]) and the thermal quantities
//! as input ports in the order of [`INPUT_PORTS`]: `alpha_part` (`si:K-1`), `t_part` (`si:K`)
//! and, when the instrument has a scale, `alpha_scale` and `t_scale`. The number of inputs
//! decides: two (no scale) or four; any other count is `invalid_input{inputs, input_count}`.
//! Its one output port [`OUTPUT_PORT`] `deviation` is `dL` in metres.
//!
//! The length is a parameter, not an uncertain input: the uncertainty `u(L)` of the length
//! adds `|r| * u(L)` to the deviation, at most `6e-4 * u(L)` over the shipped ranges, and the
//! length's own uncertainty is in the budget already through its own contributors. Its
//! partial derivative is still given by [`length_partials`].
//!
//! Determinism: D0. KNP-1: no FMA, no `f64::min`/`max`, a NaN is always an error, no hash
//! containers, no panics. The inputs are claimed values from certificates, data sheets and
//! thermometers, so the deviation is derived from those claims (D-045).

use core::fmt;

use fid_kci::kci::json::{to_canonical, Json};
use fid_kci::AlgorithmId;
use fid_num::la::Mat;
use fid_num::NumError;

use crate::dist::UnitCode;
use crate::prop::lpu::tan::{OperatorTangent, ProviderError, SamplePoint, ScalarView, TangentOut};

/// Algorithm ID of the operator.
pub const ALGORITHM_ID: &str = "unc.contrib.thermal@1.0.0";

/// The reference temperature 20 °C of ISO 1, in kelvin: the double nearest to `293.15`.
pub const T0_KELVIN: f64 = 293.15;

/// Factor of the accuracy bound (see the module documentation): `4.0001 * 2^-53`.
pub const REL_BOUND: f64 = 4.0001 * (f64::EPSILON / 2.0);

/// The operator's input ports with their units, in port order. A node without a scale has
/// the first two only.
pub const INPUT_PORTS: [(&str, UnitCode); 4] = [
    ("alpha_part", UnitCode::PerKelvin),
    ("t_part", UnitCode::Kelvin),
    ("alpha_scale", UnitCode::PerKelvin),
    ("t_scale", UnitCode::Kelvin),
];

/// Number of input ports of a node without a scale.
pub const PART_PORTS: usize = 2;

/// The operator's output port: the length deviation (`si:m`).
pub const OUTPUT_PORT: &str = "deviation";

/// The operator parameter keys.
pub const PARAM_KEYS: [&str; 1] = ["length"];

const OP: &str = "unc.contrib.thermal";

/// An expansion coefficient and a temperature, of the part or of the scale.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Body {
    /// Linear thermal expansion coefficient (1/K).
    pub alpha: f64,
    /// Temperature (K).
    pub t: f64,
}

/// The inputs of [`length_deviation`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Thermal {
    /// The length `L` (m).
    pub length: f64,
    /// The part.
    pub part: Body,
    /// The scale, or `None` for an instrument without one.
    pub scale: Option<Body>,
}

/// The partial derivatives of the deviation with respect to every input.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Partials {
    /// With respect to the length (dimensionless).
    pub length: f64,
    /// With respect to the part's coefficient (m K) and temperature (m/K).
    pub part: Body,
    /// The same for the scale, when there is one.
    pub scale: Option<Body>,
}

/// Why an input or a parameter is refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InputReason {
    /// `not_finite`: NaN or an infinity.
    NotFinite,
    /// `negative`: a length below zero.
    Negative,
    /// `not_positive`: a temperature at or below zero kelvin.
    NotPositive,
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
    /// `input_count`: the node has neither two nor four input components.
    InputCount,
    /// `unit`: an input component is not in its port's unit.
    Unit,
}

impl InputReason {
    /// Stable code.
    pub const fn code(self) -> &'static str {
        match self {
            InputReason::NotFinite => "not_finite",
            InputReason::Negative => "negative",
            InputReason::NotPositive => "not_positive",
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
pub enum ThermalError {
    /// `invalid_input`: the named input or parameter is refused.
    InvalidInput { name: &'static str, reason: InputReason },
    /// `numeric`: a result overflows; carries the `fid-num` error.
    Numeric(NumError),
}

impl ThermalError {
    /// Stable code.
    pub const fn code(&self) -> &'static str {
        match self {
            ThermalError::InvalidInput { .. } => "invalid_input",
            ThermalError::Numeric(_) => "numeric",
        }
    }
}

impl fmt::Display for ThermalError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ThermalError::InvalidInput { name, reason } => write!(f, "invalid_input{{{name}: {}}}", reason.code()),
            ThermalError::Numeric(e) => write!(f, "numeric: {e}"),
        }
    }
}

impl std::error::Error for ThermalError {}

const fn invalid(name: &'static str, reason: InputReason) -> ThermalError {
    ThermalError::InvalidInput { name, reason }
}

fn finite(name: &'static str, v: f64) -> Result<f64, ThermalError> {
    if v.is_finite() {
        Ok(v)
    } else {
        Err(invalid(name, InputReason::NotFinite))
    }
}

/// A finite result with zeros written as `+0.0`; anything else is `numeric`.
fn result(v: f64) -> Result<f64, ThermalError> {
    fid_num::check_finite(OP, v).map(|v| v + 0.0).map_err(ThermalError::Numeric)
}

fn length_of(v: f64) -> Result<f64, ThermalError> {
    if finite("length", v)? < 0.0 {
        Err(invalid("length", InputReason::Negative))
    } else {
        Ok(v)
    }
}

/// The coefficient and the difference `t - T0` of one body.
fn body(names: (&'static str, &'static str), b: Body) -> Result<(f64, f64), ThermalError> {
    let alpha = finite(names.0, b.alpha)?;
    if finite(names.1, b.t)? <= 0.0 {
        return Err(invalid(names.1, InputReason::NotPositive));
    }
    Ok((alpha, b.t - T0_KELVIN))
}

/// The checked inputs and the intermediates of rule 2.
struct Terms {
    length: f64,
    part: (f64, f64),
    scale: Option<(f64, f64)>,
    /// `r`: the relative deviation.
    r: f64,
}

fn terms(q: &Thermal) -> Result<Terms, ThermalError> {
    let length = length_of(q.length)?;
    let part = body(("alpha_part", "t_part"), q.part)?;
    let scale = match q.scale {
        Some(s) => Some(body(("alpha_scale", "t_scale"), s)?),
        None => None,
    };
    let a = part.0 * part.1;
    let r = match scale {
        Some((alpha, d)) => a - alpha * d,
        None => a,
    };
    Ok(Terms { length, part, scale, r })
}

/// The length deviation `dL` in metres (module rules 1 to 3).
pub fn length_deviation(q: &Thermal) -> Result<f64, ThermalError> {
    let t = terms(q)?;
    result(t.length * t.r)
}

/// The partial derivatives of [`length_deviation`] with respect to every input. Inputs that
/// [`length_deviation`] refuses are refused here too, with the same error.
pub fn length_partials(q: &Thermal) -> Result<Partials, ThermalError> {
    let t = terms(q)?;
    result(t.length * t.r)?;
    let by = |(alpha, d): (f64, f64), sign: f64| -> Result<Body, ThermalError> {
        Ok(Body { alpha: result(sign * (t.length * d))?, t: result(sign * (t.length * alpha))? })
    };
    Ok(Partials {
        length: result(t.r)?,
        part: by(t.part, 1.0)?,
        scale: match t.scale {
            Some(s) => Some(by(s, -1.0)?),
            None => None,
        },
    })
}

/// The operator parameters of a thermal sub-graph node: the length.
///
/// JSON form (kernel convention): an object with exactly the keys of [`PARAM_KEYS`], the
/// value a string of 16 lowercase hex digits holding the IEEE-754 bits of a finite double
/// other than `-0.0`. Anything else is `invalid_input{params, ..}` or, for a bad value,
/// `invalid_input{length, not_canonical_f64}`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ThermalParams {
    /// The length `L` (m).
    pub length: f64,
}

fn hex_f64(name: &'static str, v: &Json) -> Result<f64, ThermalError> {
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

impl ThermalParams {
    /// Reads the parameter object (see the type documentation). The value is only spelled
    /// here; [`length_deviation`] checks it.
    pub fn from_json(v: &Json) -> Result<ThermalParams, ThermalError> {
        let Json::Obj(members) = v else {
            return Err(invalid("params", InputReason::NotObject));
        };
        let mut length = None;
        for (key, value) in members {
            if key != "length" {
                return Err(invalid("params", InputReason::UnknownKey));
            }
            if length.is_some() {
                return Err(invalid("params", InputReason::DuplicateKey));
            }
            length = Some(hex_f64("length", value)?);
        }
        Ok(ThermalParams { length: length.ok_or(invalid("params", InputReason::MissingKey))? })
    }

    /// Reads the RFC 8785 bytes of a parameter object (the bytes an Uncertainty Model's
    /// `params_digest` is taken over). Bytes outside the kernel JSON subset are
    /// `invalid_input{params, not_json}`.
    pub fn from_canonical(bytes: &[u8]) -> Result<ThermalParams, ThermalError> {
        let v = crate::model::reader::read(bytes).map_err(|_| invalid("params", InputReason::NotJson))?;
        ThermalParams::from_json(&v)
    }

    /// The parameter object. A non-finite length is `invalid_input{length, not_finite}`.
    pub fn to_json(&self) -> Result<Json, ThermalError> {
        // `-0.0` is written as `+0.0`, so every value has one spelling.
        let bits = (finite("length", self.length)? + 0.0).to_bits();
        Ok(Json::Obj(vec![("length".to_string(), Json::Str(format!("{bits:016x}")))]))
    }

    /// RFC 8785 bytes of [`Self::to_json`].
    pub fn canonical_bytes(&self) -> Result<Vec<u8>, ThermalError> {
        // One key in a flat object, so the writer cannot fail; a failure would still be
        // reported, never hidden.
        to_canonical(&self.to_json()?).map_err(|_| invalid("params", InputReason::NotJson))
    }

    /// The operator inputs of a node with these parameters and the input components
    /// `inputs`, in port order.
    pub fn with_inputs(&self, inputs: &[f64]) -> Result<Thermal, ThermalError> {
        let (part, scale) = match *inputs {
            [alpha, t] => (Body { alpha, t }, None),
            [alpha, t, sa, st] => (Body { alpha, t }, Some(Body { alpha: sa, t: st })),
            _ => return Err(invalid("inputs", InputReason::InputCount)),
        };
        Ok(Thermal { length: self.length, part, scale })
    }
}

/// The tangent provider of the operator for LPU (`UNC.PROP.LPU.TAN`): a 1x2 or 1x4 Jacobian
/// with respect to the node's inputs in port order, no kink hints.
#[derive(Debug, Clone)]
pub struct ThermalTangent {
    id: AlgorithmId,
}

impl ThermalTangent {
    /// The provider for [`ALGORITHM_ID`].
    pub fn new() -> Result<ThermalTangent, fid_kci::CardError> {
        Ok(ThermalTangent { id: AlgorithmId::parse(ALGORITHM_ID)? })
    }
}

fn provider_error(e: ThermalError) -> ProviderError {
    ProviderError::new(e.code(), &e.to_string())
}

impl OperatorTangent for ThermalTangent {
    fn alg_id(&self) -> &AlgorithmId {
        &self.id
    }

    fn jacobian(&self, params: &[u8], inputs: &[ScalarView]) -> Result<TangentOut, ProviderError> {
        let p = ThermalParams::from_canonical(params).map_err(provider_error)?;
        let values: Vec<f64> = inputs.iter().map(|i| i.value).collect();
        let q = p.with_inputs(&values).map_err(provider_error)?;
        for (i, (name, unit)) in inputs.iter().zip(INPUT_PORTS) {
            if i.unit != unit {
                return Err(provider_error(invalid(name, InputReason::Unit)));
            }
        }
        let d = length_partials(&q).map_err(provider_error)?;
        let mut row = vec![d.part.alpha, d.part.t];
        if let Some(s) = d.scale {
            row.extend([s.alpha, s.t]);
        }
        let jac = Mat::new(1, row.len(), row).map_err(|e| provider_error(ThermalError::Numeric(e)))?;
        Ok(TangentOut { jac, kinks: Vec::new() })
    }

    /// A 0.1 m steel part at 22 °C without a scale, and a 1 m aluminium part at 25 °C read
    /// off a glass scale at 18 °C. Both points or none: if a parameter set could not be
    /// written the list is empty and the harness refuses the provider (`no_sample_points`).
    fn sample_points(&self) -> Vec<SamplePoint> {
        let point = |length: f64, values: &[f64]| -> Result<SamplePoint, ThermalError> {
            let params = ThermalParams { length }.canonical_bytes()?;
            let inputs = values.iter().zip(INPUT_PORTS).map(|(&value, (_, unit))| ScalarView { value, unit }).collect();
            Ok(SamplePoint { params, inputs })
        };
        let points: Result<Vec<SamplePoint>, ThermalError> =
            [point(0.1, &[11.5e-6, 295.15]), point(1.0, &[23.0e-6, 298.15, 8.0e-6, 291.15])].into_iter().collect();
        points.unwrap_or_default()
    }
}
