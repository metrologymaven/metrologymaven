//! The weighted sum of a budget. Spec node `UNC.MODEL.CONTRIB.LIN`, algorithm [`ALGORITHM_ID`] =
//! `unc.op.linear@1.0.0`.
//!
//! [`value`] returns `y = c_1 x_1 + ... + c_n x_n`. It joins the measured value and the deviations of a
//! budget into the quantity that is reported.
//!
//! # Units
//!
//! Each term has the unit of its input and the operator has the unit of `y`. The factor `c_i` carries what
//! lies between: with `x_i` in `si:K` and `y` in `si:m` it is in m/K. The units are in the parameters, and
//! [`LinearParams::check_ports`] refuses a node whose ports have others. A factor of 1 between an angle
//! and a length is therefore written down as such and not assumed.
//!
//! # Rules (pinned; first failure wins)
//!
//! 1. Parameters: 1 to [`MAX_TERMS`] terms in order, each with a port name that no other term has, a unit
//!    and a finite factor other than zero. A term with the factor zero would be an input without effect,
//!    which is a mistake or a contribution that somebody took out without saying so.
//! 2. There is exactly one value for each term (`input_count`). A missing one is never read as zero.
//! 3. A value that is no finite number is `not_finite`.
//! 4. The products are rounded once each and added by the fixed compensated rule of
//!    `fid_num::red::dot`, in the order of the terms, without FMA. A result or a product that overflows is
//!    `numeric`. Zeros are written as `+0.0`.
//!
//! # Correlation
//!
//! The operator knows nothing about how its inputs go together. That is said by the correlation groups of
//! the model, and by nothing else.
//!
//! # Accuracy
//!
//! With `u = 2^-53`, the inputs taken as exact and no subnormal product:
//! `|computed - y| <= REL_BOUND * (|c_1 x_1| + ... + |c_n x_n|)` with [`REL_BOUND`] `= 2.001 u`. The bound is
//! relative to the terms and not to their sum, so where they cancel the relative error of `y` is not bounded.
//! `fixtures/unc/model/contrib/linear_cases.json` checks it against exact rational arithmetic in Python.
//!
//! # Derivatives
//!
//! `d y / d x_i = c_i`, exactly.
//!
//! Determinism: D0. KNP-1: no FMA, no `f64::min`/`max`, the sum only through `fid-num`.

use core::fmt;

use fid_kci::kci::json::{to_canonical, Json};
use fid_kci::AlgorithmId;
use fid_num::la::Mat;
use fid_num::{red, NumError};

use crate::dist::UnitCode;
use crate::model::OperatorNode;
use crate::prop::lpu::tan::{OperatorTangent, ProviderError, SamplePoint, ScalarView, TangentOut};

/// Algorithm ID of the operator.
pub const ALGORITHM_ID: &str = "unc.op.linear@1.0.0";
/// Most terms.
pub const MAX_TERMS: usize = 64;
/// The output port.
pub const OUTPUT_PORT: &str = "y";
/// Factor of the accuracy bound (see the module documentation).
pub const REL_BOUND: f64 = 2.001 * (f64::EPSILON / 2.0);

const OP: &str = "unc.op.linear";

/// Why the operator has no result.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LinearError {
    /// The parameters are refused, with the reason.
    Params(&'static str),
    /// Not one value for each term.
    InputCount,
    /// A value is no finite number.
    NotFinite,
    /// A product or the sum overflows.
    Numeric(NumError),
    /// A value is not in the unit of its term.
    Unit,
}

impl LinearError {
    /// Stable code.
    pub const fn code(&self) -> &'static str {
        match self {
            LinearError::Params(reason) => reason,
            LinearError::InputCount => "input_count",
            LinearError::NotFinite => "not_finite",
            LinearError::Numeric(_) => "numeric",
            LinearError::Unit => "unit",
        }
    }
}

impl fmt::Display for LinearError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.code())
    }
}

impl std::error::Error for LinearError {}

/// One term `c x`.
#[derive(Debug, Clone, PartialEq)]
pub struct Term {
    /// The input port that `x` comes in at.
    pub port: String,
    /// The unit of `x`.
    pub unit: UnitCode,
    /// The factor, in the unit of the result over `unit`.
    pub factor: f64,
}

/// The parameters. JSON form: `{"terms":[{"factor","port","unit"}..],"unit"}`, a factor as 16 lowercase hex
/// digits of the IEEE-754 bits, in the order of the input ports.
#[derive(Debug, Clone, PartialEq)]
pub struct LinearParams {
    terms: Vec<Term>,
    unit: UnitCode,
}

fn member<'j>(v: &'j Json, keys: &[&str], key: &str) -> Result<&'j Json, LinearError> {
    let Json::Obj(members) = v else { return Err(LinearError::Params("not_object")) };
    if members.iter().any(|(k, _)| !keys.contains(&k.as_str())) {
        return Err(LinearError::Params("unknown_key"));
    }
    if members.len() > keys.len() {
        return Err(LinearError::Params("duplicate_key"));
    }
    members.iter().find(|(k, _)| k == key).map(|(_, v)| v).ok_or(LinearError::Params("missing_key"))
}

fn unit_of(v: &Json) -> Result<UnitCode, LinearError> {
    let Json::Str(s) = v else { return Err(LinearError::Params("unit")) };
    UnitCode::parse(s).ok_or(LinearError::Params("unit"))
}

fn factor_of(v: &Json) -> Result<f64, LinearError> {
    let bad = LinearError::Params("not_canonical_f64");
    let Json::Str(s) = v else { return Err(bad) };
    if s.len() != 16 || !s.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)) {
        return Err(bad);
    }
    u64::from_str_radix(s, 16).map(f64::from_bits).map_err(|_| bad)
}

impl LinearParams {
    /// Checks the terms (module rule 1).
    pub fn new(terms: Vec<Term>, unit: UnitCode) -> Result<LinearParams, LinearError> {
        if terms.is_empty() || terms.len() > MAX_TERMS {
            return Err(LinearError::Params("term_count"));
        }
        for (i, t) in terms.iter().enumerate() {
            if !t.factor.is_finite() {
                return Err(LinearError::Params("factor_not_finite"));
            }
            if t.factor == 0.0 {
                return Err(LinearError::Params("factor_zero"));
            }
            if t.port.is_empty() || terms.iter().take(i).any(|other| other.port == t.port) {
                return Err(LinearError::Params("port_name"));
            }
        }
        Ok(LinearParams { terms, unit })
    }

    /// The terms, in order.
    pub fn terms(&self) -> &[Term] {
        &self.terms
    }

    /// The unit of the result.
    pub fn unit(&self) -> UnitCode {
        self.unit
    }

    /// Reads the parameter object.
    pub fn from_json(v: &Json) -> Result<LinearParams, LinearError> {
        const KEYS: [&str; 2] = ["terms", "unit"];
        const TERM: [&str; 3] = ["factor", "port", "unit"];
        let unit = unit_of(member(v, &KEYS, "unit")?)?;
        let Json::Arr(rows) = member(v, &KEYS, "terms")? else { return Err(LinearError::Params("terms")) };
        if rows.len() > MAX_TERMS {
            return Err(LinearError::Params("term_count"));
        }
        let mut terms = Vec::with_capacity(rows.len());
        for row in rows {
            let Json::Str(port) = member(row, &TERM, "port")? else { return Err(LinearError::Params("port_name")) };
            let factor = factor_of(member(row, &TERM, "factor")?)?;
            terms.push(Term { port: port.clone(), unit: unit_of(member(row, &TERM, "unit")?)?, factor });
        }
        LinearParams::new(terms, unit)
    }

    /// Reads the RFC 8785 bytes of a parameter object.
    pub fn from_canonical(bytes: &[u8]) -> Result<LinearParams, LinearError> {
        let v = crate::model::reader::read(bytes).map_err(|_| LinearError::Params("not_json"))?;
        LinearParams::from_json(&v)
    }

    /// The parameter object.
    pub fn to_json(&self) -> Json {
        let text = |s: &str| Json::Str(s.to_owned());
        let terms = self.terms.iter().map(|t| {
            Json::Obj(vec![
                ("factor".to_owned(), Json::Str(format!("{:016x}", t.factor.to_bits()))),
                ("port".to_owned(), text(&t.port)),
                ("unit".to_owned(), text(t.unit.as_str())),
            ])
        });
        Json::Obj(vec![("terms".to_owned(), Json::Arr(terms.collect())), ("unit".to_owned(), text(self.unit.as_str()))])
    }

    /// RFC 8785 bytes of [`Self::to_json`].
    pub fn canonical_bytes(&self) -> Result<Vec<u8>, LinearError> {
        to_canonical(&self.to_json()).map_err(|_| LinearError::Params("not_json"))
    }

    /// Whether the ports of `op` are those of the terms: the same names in the same order, one edge each,
    /// the same units, and one output `y` in the unit of the result. Values come to the operator without a
    /// name or a unit, so this has to be looked at before.
    pub fn check_ports(&self, op: &OperatorNode) -> bool {
        let same = |(t, p): (&Term, &crate::model::InPort)| t.port == p.name && t.unit == p.unit && p.arity == 1;
        self.terms.len() == op.ports_in.len()
            && self.terms.iter().zip(&op.ports_in).all(same)
            && matches!(op.ports_out.as_slice(), [y] if y.name == OUTPUT_PORT && y.unit == self.unit)
    }
}

/// `y` for the values `x`, one for each term (module rules 2 to 4).
pub fn value(p: &LinearParams, x: &[f64]) -> Result<f64, LinearError> {
    if x.len() != p.terms.len() {
        return Err(LinearError::InputCount);
    }
    if x.iter().any(|x| !x.is_finite()) {
        return Err(LinearError::NotFinite);
    }
    let c: Vec<f64> = p.terms.iter().map(|t| t.factor).collect();
    let y = red::dot(&c, x).map_err(LinearError::Numeric)?;
    fid_num::check_finite(OP, y).map(|y| y + 0.0).map_err(LinearError::Numeric)
}

/// The derivatives for LPU: the factors.
#[derive(Debug, Clone)]
pub struct LinearTangent {
    id: AlgorithmId,
}

impl LinearTangent {
    /// The provider for [`ALGORITHM_ID`].
    pub fn new() -> Result<LinearTangent, fid_kci::CardError> {
        Ok(LinearTangent { id: AlgorithmId::parse(ALGORITHM_ID)? })
    }
}

fn provider_error(e: LinearError) -> ProviderError {
    ProviderError::new(e.code(), &e.to_string())
}

impl OperatorTangent for LinearTangent {
    fn alg_id(&self) -> &AlgorithmId {
        &self.id
    }

    fn jacobian(&self, params: &[u8], inputs: &[ScalarView]) -> Result<TangentOut, ProviderError> {
        let p = LinearParams::from_canonical(params).map_err(provider_error)?;
        let x: Vec<f64> = inputs.iter().map(|i| i.value).collect();
        // Where there is no value there is no derivative.
        value(&p, &x).map_err(provider_error)?;
        if inputs.iter().zip(&p.terms).any(|(i, t)| i.unit != t.unit) {
            return Err(provider_error(LinearError::Unit));
        }
        let row: Vec<f64> = p.terms.iter().map(|t| t.factor).collect();
        let jac = Mat::new(1, row.len(), row).map_err(|e| provider_error(LinearError::Numeric(e)))?;
        Ok(TangentOut { jac, kinks: Vec::new() })
    }

    /// A length with a deviation, and one with the effect of a temperature.
    fn sample_points(&self) -> Vec<SamplePoint> {
        let term = |port: &str, unit, factor| Term { port: port.to_owned(), unit, factor };
        let point = |terms: Vec<Term>, x: &[f64]| -> Result<SamplePoint, LinearError> {
            let inputs = terms.iter().zip(x).map(|(t, &value)| ScalarView { value, unit: t.unit }).collect();
            Ok(SamplePoint { params: LinearParams::new(terms, UnitCode::Metre)?.canonical_bytes()?, inputs })
        };
        let metre = UnitCode::Metre;
        let points: Result<Vec<SamplePoint>, LinearError> = [
            point(vec![term("indication", metre, 1.0), term("deviation", metre, -1.0)], &[0.025, 2e-6]),
            point(vec![term("indication", metre, 1.0), term("t", UnitCode::Kelvin, -2.3e-6)], &[0.2, 1.5]),
        ]
        .into_iter()
        .collect();
        points.unwrap_or_default()
    }
}
