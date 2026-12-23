//! Product and quotient of a budget. Spec node `UNC.MODEL.CONTRIB.PROD`, algorithm [`ALGORITHM_ID`] =
//! `unc.op.product@1.0.0`.
//!
//! [`value`] returns `y = f x_1^p_1 ... x_n^p_n` with whole powers.
//!
//! # Rules (pinned; first failure wins)
//!
//! 1. Parameters: a finite factor other than zero, without a unit; 1 to [`MAX_TERMS`] terms in order, each with a
//!    port name that no other term has, a power from -[`MAX_POWER`] to [`MAX_POWER`] other than zero and a unit.
//!    The metres and kelvins of the terms have to give those of the result (`dimension`). A radian counts as 1.
//! 2. There is exactly one value for each term (`input_count`), and each is a finite number (`not_finite`).
//! 3. A zero with a negative power is `division_by_zero`.
//! 4. The values with a positive power are multiplied onto `f` in the order of the terms, those with a negative
//!    power onto 1, and the first is divided by the second. A partial product that overflows, or that is zero or
//!    subnormal although no value above the line is zero, is `numeric`: it would hide a loss of digits.
//!
//! # Accuracy
//!
//! There are `k = |p_1| + ... + |p_n|` rounded operations, so with `u = 2^-53` the relative error is at most
//! `k u / (1 - k u)`, which is below [`REL_BOUND`]` * k`. `fixtures/unc/model/contrib/product_cases.json` checks it
//! against exact rational arithmetic in Python.
//!
//! # Derivatives
//!
//! `d y / d x_i = p_i f x_i^(p_i - 1)` times the other powers, by the same rules, with one operation more.
//!
//! Determinism: D0. KNP-1: no FMA, no `f64::min`/`max`.

use core::fmt;

use fid_kci::kci::json::{to_canonical, Json};
use fid_kci::AlgorithmId;
use fid_num::la::Mat;

use crate::dist::UnitCode;
use crate::model::OperatorNode;
use crate::prop::lpu::tan::{OperatorTangent, ProviderError, SamplePoint, ScalarView, TangentOut};

/// Algorithm ID of the operator.
pub const ALGORITHM_ID: &str = "unc.op.product@1.0.0";
/// Most terms.
pub const MAX_TERMS: usize = 16;
/// Largest power, and the smallest is its negative.
pub const MAX_POWER: i8 = 4;
/// The output port.
pub const OUTPUT_PORT: &str = "y";
/// Relative error of one operation (see the module documentation).
pub const REL_BOUND: f64 = 1.01 * (f64::EPSILON / 2.0);

/// Why the operator has no result.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProductError {
    /// The parameters are refused, with the reason.
    Params(&'static str),
    /// Not one value for each term.
    InputCount,
    /// A value is no finite number.
    NotFinite,
    /// A value under the line is zero.
    DivisionByZero,
    /// A partial product is too large or too small.
    Numeric,
    /// A value is not in the unit of its term.
    Unit,
}

impl ProductError {
    /// Stable code.
    pub const fn code(&self) -> &'static str {
        match self {
            ProductError::Params(reason) => reason,
            ProductError::InputCount => "input_count",
            ProductError::NotFinite => "not_finite",
            ProductError::DivisionByZero => "division_by_zero",
            ProductError::Numeric => "numeric",
            ProductError::Unit => "unit",
        }
    }
}

impl fmt::Display for ProductError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.code())
    }
}

impl std::error::Error for ProductError {}

/// One term `x^p`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Power {
    /// The input port that `x` comes in at.
    pub port: String,
    /// The unit of `x`.
    pub unit: UnitCode,
    /// The power.
    pub power: i8,
}

/// The parameters. JSON form: `{"factor","terms":[{"port","power","unit"}..],"unit"}`, the factor as 16 lowercase
/// hex digits of the IEEE-754 bits, a power as a decimal text, in the order of the input ports.
#[derive(Debug, Clone, PartialEq)]
pub struct ProductParams {
    factor: f64,
    terms: Vec<Power>,
    unit: UnitCode,
}

/// Metres and kelvins of a unit.
fn dimension(unit: UnitCode) -> (i32, i32) {
    match unit {
        UnitCode::Metre => (1, 0),
        UnitCode::Kelvin => (0, 1),
        UnitCode::PerKelvin => (0, -1),
        UnitCode::Radian | UnitCode::One => (0, 0),
    }
}

fn members<'j, const N: usize>(v: &'j Json, keys: [&str; N]) -> Result<[&'j Json; N], ProductError> {
    let bad = |reason| Err(ProductError::Params(reason));
    let Json::Obj(all) = v else { return bad("not_object") };
    if all.iter().any(|(k, _)| !keys.contains(&k.as_str())) {
        return bad("unknown_key");
    }
    if all.len() > N {
        return bad("duplicate_key");
    }
    let mut out = [v; N];
    for (slot, key) in out.iter_mut().zip(keys) {
        *slot = all.iter().find(|(k, _)| k == key).map(|(_, v)| v).ok_or(ProductError::Params("missing_key"))?;
    }
    Ok(out)
}

fn unit_of(v: &Json) -> Result<UnitCode, ProductError> {
    let Json::Str(s) = v else { return Err(ProductError::Params("unit")) };
    UnitCode::parse(s).ok_or(ProductError::Params("unit"))
}

fn factor_of(v: &Json) -> Result<f64, ProductError> {
    let bad = ProductError::Params("not_canonical_f64");
    let Json::Str(s) = v else { return Err(bad) };
    if s.len() != 16 || !s.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)) {
        return Err(bad);
    }
    u64::from_str_radix(s, 16).map(f64::from_bits).map_err(|_| bad)
}

fn power_of(v: &Json) -> Result<i8, ProductError> {
    let bad = ProductError::Params("power");
    let Json::Str(s) = v else { return Err(bad) };
    let power: i8 = s.parse().map_err(|_| bad)?;
    // One spelling: no plus sign and no leading zero.
    if power.to_string() == *s {
        Ok(power)
    } else {
        Err(bad)
    }
}

impl ProductParams {
    /// Checks the parameters (module rule 1).
    pub fn new(factor: f64, terms: Vec<Power>, unit: UnitCode) -> Result<ProductParams, ProductError> {
        let bad = |reason| Err(ProductError::Params(reason));
        if !factor.is_finite() {
            return bad("factor_not_finite");
        }
        if factor == 0.0 {
            return bad("factor_zero");
        }
        if terms.is_empty() || terms.len() > MAX_TERMS {
            return bad("term_count");
        }
        let (mut metres, mut kelvins) = (0, 0);
        for (i, t) in terms.iter().enumerate() {
            if t.power == 0 || !(-MAX_POWER..=MAX_POWER).contains(&t.power) {
                return bad("power");
            }
            if t.port.is_empty() || terms.iter().take(i).any(|other| other.port == t.port) {
                return bad("port_name");
            }
            let (m, k) = dimension(t.unit);
            metres += m * i32::from(t.power);
            kelvins += k * i32::from(t.power);
        }
        if (metres, kelvins) != dimension(unit) {
            return bad("dimension");
        }
        Ok(ProductParams { factor, terms, unit })
    }

    /// The factor.
    pub fn factor(&self) -> f64 {
        self.factor
    }

    /// The terms, in order.
    pub fn terms(&self) -> &[Power] {
        &self.terms
    }

    /// The unit of the result.
    pub fn unit(&self) -> UnitCode {
        self.unit
    }

    /// Reads the parameter object.
    pub fn from_json(v: &Json) -> Result<ProductParams, ProductError> {
        let [factor, rows, unit] = members(v, ["factor", "terms", "unit"])?;
        let Json::Arr(rows) = rows else { return Err(ProductError::Params("terms")) };
        if rows.len() > MAX_TERMS {
            return Err(ProductError::Params("term_count"));
        }
        let mut terms = Vec::with_capacity(rows.len());
        for row in rows {
            let [port, power, unit] = members(row, ["port", "power", "unit"])?;
            let Json::Str(port) = port else { return Err(ProductError::Params("port_name")) };
            terms.push(Power { port: port.clone(), unit: unit_of(unit)?, power: power_of(power)? });
        }
        ProductParams::new(factor_of(factor)?, terms, unit_of(unit)?)
    }

    /// Reads the RFC 8785 bytes of a parameter object.
    pub fn from_canonical(bytes: &[u8]) -> Result<ProductParams, ProductError> {
        let v = crate::model::reader::read(bytes).map_err(|_| ProductError::Params("not_json"))?;
        ProductParams::from_json(&v)
    }

    /// The parameter object.
    pub fn to_json(&self) -> Json {
        let object = |members: [(&str, String); 3]| members.map(|(k, v)| (k.to_owned(), Json::Str(v))).to_vec();
        let terms = self.terms.iter().map(|t| {
            let unit = t.unit.as_str().to_owned();
            Json::Obj(object([("port", t.port.clone()), ("power", t.power.to_string()), ("unit", unit)]))
        });
        Json::Obj(vec![
            ("factor".to_owned(), Json::Str(format!("{:016x}", self.factor.to_bits()))),
            ("terms".to_owned(), Json::Arr(terms.collect())),
            ("unit".to_owned(), Json::Str(self.unit.as_str().to_owned())),
        ])
    }

    /// RFC 8785 bytes of [`Self::to_json`].
    pub fn canonical_bytes(&self) -> Result<Vec<u8>, ProductError> {
        to_canonical(&self.to_json()).map_err(|_| ProductError::Params("not_json"))
    }

    /// Whether the ports of `op` are those of the terms: the same names in the same order, one edge each,
    /// the same units, and one output `y` in the unit of the result.
    pub fn check_ports(&self, op: &OperatorNode) -> bool {
        let same = |(t, p): (&Power, &crate::model::InPort)| t.port == p.name && t.unit == p.unit && p.arity == 1;
        self.terms.len() == op.ports_in.len()
            && self.terms.iter().zip(&op.ports_in).all(same)
            && matches!(op.ports_out.as_slice(), [y] if y.name == OUTPUT_PORT && y.unit == self.unit)
    }
}

/// `start` times each value as often as `power` says for it (module rule 4).
fn times(start: f64, x: &[f64], power: impl Fn(usize) -> i8) -> Result<f64, ProductError> {
    let used = |i: usize| power(i) > 0;
    if x.iter().enumerate().any(|(i, x)| used(i) && *x == 0.0) {
        return Ok(0.0);
    }
    let mut out = start;
    for (i, x) in x.iter().enumerate() {
        for _ in 0..power(i) {
            out *= x;
            if !out.is_normal() {
                return Err(ProductError::Numeric);
            }
        }
    }
    Ok(out)
}

/// `factor` times the values to these powers.
fn product(factor: f64, x: &[f64], powers: &[i8]) -> Result<f64, ProductError> {
    let of = |i: usize| powers.get(i).copied().unwrap_or(0);
    if x.iter().enumerate().any(|(i, x)| of(i) < 0 && *x == 0.0) {
        return Err(ProductError::DivisionByZero);
    }
    let above = times(factor, x, of)?;
    let below = times(1.0, x, |i| -of(i))?;
    if above == 0.0 {
        return Ok(0.0);
    }
    let y = above / below;
    if y.is_normal() {
        Ok(y)
    } else {
        Err(ProductError::Numeric)
    }
}

fn checked(p: &ProductParams, x: &[f64]) -> Result<Vec<i8>, ProductError> {
    if x.len() != p.terms.len() {
        return Err(ProductError::InputCount);
    }
    if x.iter().any(|x| !x.is_finite()) {
        return Err(ProductError::NotFinite);
    }
    Ok(p.terms.iter().map(|t| t.power).collect())
}

/// `y` for the values `x`, one for each term (module rules 2 to 4).
pub fn value(p: &ProductParams, x: &[f64]) -> Result<f64, ProductError> {
    product(p.factor, x, &checked(p, x)?)
}

/// The derivative of `y` by each value.
pub fn slopes(p: &ProductParams, x: &[f64]) -> Result<Vec<f64>, ProductError> {
    let mut powers = checked(p, x)?;
    let mut out = Vec::with_capacity(powers.len());
    for i in 0..powers.len() {
        let Some(power) = powers.get(i).copied() else { return Err(ProductError::InputCount) };
        let lowered = |powers: &mut [i8], to: i8| powers.get_mut(i).map(|slot| *slot = to);
        lowered(&mut powers, power - 1);
        let factor = p.factor * f64::from(power);
        if !factor.is_finite() {
            return Err(ProductError::Numeric);
        }
        out.push(product(factor, x, &powers)?);
        lowered(&mut powers, power);
    }
    Ok(out)
}

/// The derivatives for LPU.
#[derive(Debug, Clone)]
pub struct ProductTangent {
    id: AlgorithmId,
}

impl ProductTangent {
    /// The provider for [`ALGORITHM_ID`].
    pub fn new() -> Result<ProductTangent, fid_kci::CardError> {
        Ok(ProductTangent { id: AlgorithmId::parse(ALGORITHM_ID)? })
    }
}

fn provider_error(e: ProductError) -> ProviderError {
    ProviderError::new(e.code(), &e.to_string())
}

impl OperatorTangent for ProductTangent {
    fn alg_id(&self) -> &AlgorithmId {
        &self.id
    }

    fn jacobian(&self, params: &[u8], inputs: &[ScalarView]) -> Result<TangentOut, ProviderError> {
        let p = ProductParams::from_canonical(params).map_err(provider_error)?;
        let x: Vec<f64> = inputs.iter().map(|i| i.value).collect();
        // Where there is no value there is no derivative.
        value(&p, &x).map_err(provider_error)?;
        if inputs.iter().zip(&p.terms).any(|(i, t)| i.unit != t.unit) {
            return Err(provider_error(ProductError::Unit));
        }
        let row = slopes(&p, &x).map_err(provider_error)?;
        let jac = Mat::new(1, row.len(), row).map_err(|_| provider_error(ProductError::Numeric))?;
        Ok(TangentOut { jac, kinks: Vec::new() })
    }

    /// The expansion of a length, and a ratio of two lengths.
    fn sample_points(&self) -> Vec<SamplePoint> {
        let term = |port: &str, unit, power| Power { port: port.to_owned(), unit, power };
        let point = |terms: Vec<Power>, unit, x: &[f64]| -> Result<SamplePoint, ProductError> {
            let inputs = terms.iter().zip(x).map(|(t, &value)| ScalarView { value, unit: t.unit }).collect();
            Ok(SamplePoint { params: ProductParams::new(1.0, terms, unit)?.canonical_bytes()?, inputs })
        };
        let (metre, kelvin, per) = (UnitCode::Metre, UnitCode::Kelvin, UnitCode::PerKelvin);
        let points: Result<Vec<SamplePoint>, ProductError> = [
            point(
                vec![term("length", metre, 1), term("alpha", per, 1), term("t", kelvin, 1)],
                metre,
                &[0.1, 1.15e-5, 2.0],
            ),
            point(vec![term("a", metre, 2), term("b", metre, -2)], UnitCode::One, &[0.03, 0.04]),
        ]
        .into_iter()
        .collect();
        points.unwrap_or_default()
    }
}
