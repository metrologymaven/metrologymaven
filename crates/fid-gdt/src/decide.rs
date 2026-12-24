//! `check.decide_result@1`: compares one result with the limits of its characteristic under a
//! decision rule the caller names, with the expanded uncertainty the caller states (D-071).
//!
//! A result on its own is never a pass or a fail: its record says `NOT_DECIDABLE` until a rule is
//! bound and an uncertainty evaluated (`UNC.DEC.BIND`, `UNC.UEC.DECL`). This read gives a person an
//! answer before those writes exist. It writes nothing, and it cannot make the answer look better
//! founded than it is: the uncertainty is class UEC-1 with method `DECLARED`, so every answer says
//! `claimed_uncertainty` and `provisional_uncertainty`.
//!
//! The decision itself is `fid_kdec::evaluate`; this module only builds its input. The limits are
//! exact decimals of the authored text: limits of size as drawn, deviations added to the nominal,
//! or 0 to the tolerance value of a feature control frame. Angles in units other than the radian
//! are the only limits that are rounded (pi/180 to 30 digits). A result within [`ON_LIMIT`] of a
//! limit is on it, and conforms.
//!
//! The value alone does not decide: CONFORMS and NONCONFORMS both need a proof about the whole feature
//! ([`crate::conform`]), and without one the answer is NOT_DECIDABLE, with the reason and the next step
//! in words.

use crate::chars::model::charac::Target;
use crate::chars::model::{Characteristic, ToleranceLimits, Wire};
use crate::chars::record::decided::RECORD_DECISION_COMMAND;
use crate::conform::{self, Question};
use crate::evidence::{self, Evidence};
use crate::rules::{definition, Shape};
use fid_canon::CValue;
use fid_geo_frame::units::{AngleUnit, LengthUnit, Unit};
pub use fid_kdec::eval::Tolerance;
use fid_kdec::eval::{evaluate, EvalInput, DEFAULT_WARN_RATIO};
use fid_kdec::{Catalog, DecisionRule, RuleParams, RuleRef};
use fid_kunc::{EvidenceClass, Expanded, Method, ModelRef, PrincipalKind, SourceKind, SourceRef, StatementParts};
use fid_kunc::{Provenance, UncertaintyStatement};
use fid_num::kdec::Decimal;
use fid_registry::{CommandDef, DefError};
use fid_types::Digest;
use std::fmt;

/// Command ID.
pub const DECIDE_COMMAND: &str = "check.decide_result@1";
/// Longest statement of where an uncertainty comes from, in bytes.
pub const MAX_BASIS_BYTES: usize = 256;

/// Why no decision could be made.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DecideError {
    /// A parameter is wrong.
    Bad { reason: &'static str },
    /// The characteristic gives no limits this command can read.
    NoLimits { reason: &'static str },
    /// The uncertainty, the rule or the evaluation was refused.
    Refused { code: &'static str, detail: String },
}

impl DecideError {
    /// Why there are no limits, or the code of another refusal.
    pub fn reason(&self) -> &'static str {
        match self {
            DecideError::NoLimits { reason } => reason,
            _ => self.code(),
        }
    }

    /// The stable code.
    pub fn code(&self) -> &'static str {
        match self {
            DecideError::Bad { .. } => "bad_params",
            DecideError::NoLimits { .. } => "no_limits",
            DecideError::Refused { code, .. } => code,
        }
    }
}

impl fmt::Display for DecideError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            DecideError::Bad { reason } | DecideError::NoLimits { reason } => write!(f, "{}{{{reason}}}", self.code()),
            DecideError::Refused { code, detail } => write!(f, "{code}{{{}}}", detail.escape_debug()),
        }
    }
}

impl std::error::Error for DecideError {}

fn text(s: &str) -> CValue {
    CValue::Str(s.to_owned())
}

fn obj<const N: usize>(items: [(&str, CValue); N]) -> CValue {
    CValue::Obj(items.into_iter().map(|(k, v)| (k.to_owned(), v)).collect())
}

/// SI units in one `symbol`, exact for a length.
fn factor(symbol: &str) -> Option<&'static str> {
    Some(match Unit::from_symbol(symbol)? {
        Unit::Length(u) => match u {
            LengthUnit::M => "1",
            LengthUnit::Cm => "0.01",
            LengthUnit::Mm => "0.001",
            LengthUnit::Um => "0.000001",
            LengthUnit::Nm => "0.000000001",
            LengthUnit::In => "0.0254",
            LengthUnit::Ft => "0.3048",
            LengthUnit::Thou => "0.0000254",
        },
        Unit::Angle(u) => match u {
            AngleUnit::Rad => "1",
            AngleUnit::Deg => "0.0174532925199432957692369076849",
            AngleUnit::Arcmin => "0.000290888208665721596153948461415",
            AngleUnit::Arcsec => "0.00000484813681109535993589914102358",
            AngleUnit::Gon => "0.0157079632679489661923132169164",
        },
    })
}

fn numeric(e: fid_num::NumError) -> DecideError {
    DecideError::Refused { code: "limit_out_of_range", detail: e.to_string() }
}

/// An authored quantity in SI units.
fn si(q: &impl Wire) -> Result<Decimal, DecideError> {
    let v = q.to_value();
    let member = |k: &str| match &v {
        CValue::Obj(o) => o.get(k).and_then(|x| if let CValue::Str(s) = x { Some(s.as_str()) } else { None }),
        _ => None,
    };
    let (Some(value), Some(unit)) = (member("text"), member("unit")) else {
        return Err(DecideError::NoLimits { reason: "quantity" });
    };
    let unit = factor(unit).ok_or(DecideError::NoLimits { reason: "unit" })?;
    let value = Decimal::parse(value.trim_start_matches('+')).map_err(numeric)?;
    value.mul(&Decimal::parse(unit).map_err(numeric)?).map_err(numeric)
}

/// `a + b`, exact.
fn add(a: &Decimal, b: &Decimal) -> Result<Decimal, DecideError> {
    let far = || DecideError::NoLimits { reason: "digits" };
    let exp = a.exp10().min(b.exp10());
    let scaled = |d: &Decimal| -> Option<i128> {
        let up = 10_u128.checked_pow(u32::try_from(d.exp10() - exp).ok()?)?;
        let c = i128::try_from(d.coeff().checked_mul(up)?).ok()?;
        Some(if d.is_negative() { -c } else { c })
    };
    let sum = match (scaled(a), scaled(b)) {
        (Some(a), Some(b)) => a.checked_add(b).ok_or_else(far)?,
        _ => return Err(far()),
    };
    Decimal::new(sum < 0, sum.unsigned_abs(), exp).map_err(numeric)
}

/// The nominal length or angle of a characteristic in SI units, and that unit.
pub fn nominal(char: &Characteristic) -> Option<(Decimal, &'static str)> {
    match char.parts().nominal.as_ref()?.target.as_ref()? {
        Target::Length(q) => Some((si(q).ok()?, "si:m")),
        Target::Angle(q) => Some((si(q).ok()?, "si:rad")),
    }
}

/// The limits of a characteristic in SI units: `si:m`, or `si:rad` for an angle.
pub fn limits(char: &Characteristic) -> Result<Tolerance, DecideError> {
    let none = |reason| DecideError::NoLimits { reason };
    let parts = char.parts();
    if let Some(fcf) = &parts.fcf {
        let segment = match fcf.parts().segments.as_slice() {
            [one] => one,
            _ => return Err(none("composite_tolerance")),
        };
        let usl = segment.tolerance.as_ref().ok_or(none("tolerance_per_unit"))?;
        return Ok(Tolerance { lsl: None, usl: Some(si(usl)?), unit: "si:m".to_owned() });
    }
    let dimension = parts.dimension.as_ref().ok_or(none("no_tolerance"))?;
    let (min, max, as_limits, unit) = match &dimension.limits {
        ToleranceLimits::Linear(l) => {
            (l.min.as_ref().map(si).transpose()?, l.max.as_ref().map(si).transpose()?, l.as_limits, "si:m")
        }
        ToleranceLimits::Angular(l) => {
            (l.min.as_ref().map(si).transpose()?, l.max.as_ref().map(si).transpose()?, l.as_limits, "si:rad")
        }
        ToleranceLimits::Fit(_) => return Err(none("limits_and_fits")),
        ToleranceLimits::Defined(_) => return Err(none("defined_elsewhere")),
        ToleranceLimits::NotToleranced(_) => return Err(none("not_toleranced")),
    };
    let (lsl, usl) = if as_limits {
        (min, max)
    } else {
        let target = parts.nominal.as_ref().and_then(|n| n.target.as_ref()).ok_or(none("no_nominal"))?;
        let target = match (target, unit) {
            (Target::Length(q), "si:m") => si(q)?,
            (Target::Angle(q), "si:rad") => si(q)?,
            _ => return Err(none("nominal_of_another_kind")),
        };
        let at = |d: Option<Decimal>| d.map(|d| add(&target, &d)).transpose();
        (at(min)?, at(max)?)
    };
    if lsl.is_none() && usl.is_none() {
        return Err(none("no_limit"));
    }
    Ok(Tolerance { lsl, usl, unit: unit.to_owned() })
}

/// A result closer than this to a limit is on the limit (1 pm, or 1e-12 rad): far below what any
/// machine measures and above the rounding of the fits. Limits are exact decimals and results are
/// binary64, so 0.05 mm as a result is a little less or a little more than the limit 0.050 mm.
pub const ON_LIMIT: f64 = 1e-12;

/// What the caller states.
#[derive(Debug, Clone, Copy)]
pub struct DecideRequest<'a> {
    /// A rule of the catalog, for example `dr:simple-acceptance@1`.
    pub rule: &'a str,
    /// The expanded uncertainty: a number and `mm` or `deg`.
    pub expanded_uncertainty: (f64, &'a str),
    /// Its coverage factor.
    pub coverage_factor: f64,
    /// Where the uncertainty comes from, in the caller's words.
    pub basis: &'a str,
    /// What the uncertainty is that of: [`THIS_VALUE`], or something else that is not enough.
    pub uncertainty_of: Option<&'a str>,
    /// No measured point is further than this from the surface of the part: a number and a unit of
    /// length.
    pub point_error: Option<(f64, &'a str)>,
}

/// The uncertainty is that of the value that is decided on.
pub const THIS_VALUE: &str = "this_value";
/// What a caller can say about the uncertainty.
const UNCERTAINTY_OF: [&str; 4] = [THIS_VALUE, "size", "single_point", "machine"];

/// `value`, or if it is on a limit ([`ON_LIMIT`]) or on the limit of what a guard band of `r` times
/// the expanded uncertainty accepts, a value just within it.
fn on_limit(value: f64, expanded: f64, tolerance: &Tolerance, rule: &DecisionRule) -> Option<f64> {
    let held_back = match rule.params() {
        RuleParams::GuardBand { r } => r.as_ref()?.to_f64("r").ok()? * expanded,
        _ => 0.0,
    };
    let near = |limit: f64| (value - limit).abs() <= ON_LIMIT;
    let at = |d: &Option<Decimal>| d.as_ref().map(|d| d.to_f64()).transpose().ok();
    if let Some(upper) = at(&tolerance.usl)?.map(|x| x - held_back).filter(|x| near(*x)) {
        return Some(upper - ON_LIMIT);
    }
    Some(match at(&tolerance.lsl)?.map(|x| x + held_back).filter(|x| near(*x)) {
        Some(lower) => lower + ON_LIMIT,
        None => value,
    })
}

const NOT_DECIDABLE: &str = "NOT_DECIDABLE";

/// Decides `value` (SI units) against the limits of `char`. `bonus` is what a material condition
/// adds to the tolerance of its frame, in metres. `person` says whether a person or a program states
/// the uncertainty. `proof` is what the check leaves open.
pub fn decide(
    char: &Characteristic,
    value: f64,
    bonus: Option<f64>,
    person: bool,
    req: &DecideRequest<'_>,
    proof: &Evidence,
) -> Result<CValue, DecideError> {
    let bad = |reason| DecideError::Bad { reason };
    let refused = |code, e: &dyn fmt::Display| DecideError::Refused { code, detail: e.to_string() };
    let mut tolerance = limits(char)?;
    if let (Some(bonus), Some(usl)) = (bonus, &tolerance.usl) {
        if !(bonus.is_finite() && bonus >= 0.0 && char.parts().fcf.is_some()) {
            return Err(bad("bonus"));
        }
        // To a femtometre, which is far below what a result says.
        tolerance.usl = Some(add(usl, &Decimal::parse(&format!("{bonus:.15}")).map_err(numeric)?)?);
    }
    let (stated, unit) = req.expanded_uncertainty;
    let of_angle = matches!(Unit::from_symbol(unit), Some(Unit::Angle(_)));
    if of_angle != (tolerance.unit == "si:rad") {
        return Err(bad("unit is not one of this characteristic"));
    }
    if req.basis.is_empty() || req.basis.len() > MAX_BASIS_BYTES || req.basis.chars().any(char::is_control) {
        return Err(bad("basis"));
    }
    let scale = Decimal::parse(factor(unit).ok_or(bad("unit"))?).and_then(|d| d.to_f64()).map_err(numeric)?;
    let expanded = stated * scale;
    if !(expanded.is_finite() && expanded > 0.0 && req.coverage_factor.is_finite() && req.coverage_factor >= 1.0) {
        return Err(bad("the uncertainty and its coverage factor must be greater than 0 and at least 1"));
    }
    let digest = |s: &str| Digest::from_bytes(fid_canon::digest_bytes(s.as_bytes()).0);
    let mut parts = StatementParts::new(EvidenceClass::Uec1);
    parts.method = Some(Method::Declared);
    parts.unit = Some(tolerance.unit.clone());
    parts.expanded = Some(Expanded { value: expanded, k: req.coverage_factor });
    parts.u_std = Some(expanded / req.coverage_factor);
    parts.model =
        Some(ModelRef { id: "um:declared".to_owned(), semver: "1.0.0".to_owned(), digest: digest("um:declared") });
    parts.sources = vec![SourceRef {
        kind: SourceKind::Declared,
        id: "stated".to_owned(),
        digest: digest(req.basis),
        unverified: false,
    }];
    parts.provenance = Provenance {
        principal: Some("caller".to_owned()),
        principal_kind: Some(if person { PrincipalKind::Human } else { PrincipalKind::Agent }),
        proposal: !person,
        ..Provenance::default()
    };
    let statement = UncertaintyStatement::new(parts).map_err(|e| refused("uncertainty_refused", &e))?;
    let rule = RuleRef::parse(req.rule).map_err(|e| refused("bad_rule", &e))?;
    let rule = Catalog::builtin().and_then(|c| c.resolve(&rule)).map_err(|e| refused("bad_rule", &e))?;
    let warn_ratio = Decimal::parse(DEFAULT_WARN_RATIO).map_err(numeric)?;
    let at = |value: f64| {
        let on = on_limit(value, expanded, &tolerance, &rule).ok_or(bad("rule"))?;
        let input = EvalInput { value: on, statement: &statement, tolerance: &tolerance, rule: &rule, warn_ratio };
        evaluate(&input).map_err(|e| refused(e.code(), &e))
    };
    let record = at(value)?;
    if req.uncertainty_of.is_some_and(|of| !UNCERTAINTY_OF.contains(&of)) {
        return Err(bad("uncertainty_of"));
    }
    let point_error = match req.point_error {
        None => None,
        Some((e, unit)) => {
            let scale = factor(unit).filter(|_| matches!(Unit::from_symbol(unit), Some(Unit::Length(_))));
            let scale = Decimal::parse(scale.ok_or(bad("point_error"))?).and_then(|d| d.to_f64()).map_err(numeric)?;
            Some(e * scale).filter(|e| e.is_finite() && *e >= 0.0).ok_or(bad("point_error")).map(Some)?
        }
    };
    let bits = |d: &Option<Decimal>| d.as_ref().map(Decimal::to_f64).transpose().map_err(numeric);
    let numbers = (bits(&tolerance.lsl)?, bits(&tolerance.usl)?);
    let question = Question {
        limits: numbers,
        u: expanded,
        of_this_value: req.uncertainty_of == Some(THIS_VALUE),
        point_error,
        open: &proof.gaps,
    };
    let kernel = record.outcome();
    let mut accept = |v: f64| at(v).is_ok_and(|r| r.outcome().accepts());
    // The words for the outcome come from the evidence, so there is no other way to them.
    let (mut advice, mut holds_if) = (None, CValue::Null);
    let (outcome, gaps) = match (&proof.proof, kernel.reason()) {
        // What the kernel cannot decide by itself keeps its own reason.
        (_, Some(_)) => (NOT_DECIDABLE, proof.open()),
        (None, None) => (NOT_DECIDABLE, proof.open()),
        (Some(p), None) => match conform::prove(p, &question, &mut accept) {
            Ok(evidence) => {
                holds_if = text(evidence.holds_if());
                (evidence.outcome(), Vec::new())
            }
            Err(gaps) => match conform::refute(p, &question) {
                Some(evidence) => {
                    advice = Some(evidence.advice());
                    holds_if = text(evidence.holds_if());
                    (evidence.outcome(), Vec::new())
                }
                None => (NOT_DECIDABLE, gaps),
            },
        },
    };
    let verdict = evidence::verdict(outcome, if let CValue::Str(what) = &holds_if { Some(what) } else { None });
    let limit = |d: &Option<Decimal>| match d {
        None => Ok(CValue::Null),
        Some(d) => d.to_f64().map(|v| readable(v, &tolerance.unit)).map_err(numeric),
    };
    let kernel_flags = record.flags().iter().map(|f| f.wire().to_owned());
    let mut flags: Vec<String> = kernel_flags.chain(proof.flags.iter().cloned()).collect();
    flags.sort();
    flags.dedup();
    let reason = match (kernel.reason(), gaps.first()) {
        (Some(r), _) => text(r.wire()),
        (None, Some(gap)) => text(gap.code),
        (None, None) => CValue::Null,
    };
    // The probability is that of the value alone, so it goes only with a decision that agrees with it.
    let probability = match outcome {
        NOT_DECIDABLE => CValue::Null,
        _ => record.p_conformance().map_or(CValue::Null, CValue::Num),
    };
    let [judged_on, stated_by, points] = proof.facts(Some(numbers));
    Ok(obj([
        ("advice", advice.map_or(CValue::Null, |a| text(&a))),
        ("basis", text(req.basis)),
        ("claimed", CValue::Bool(record.decision().is_claimed())),
        ("coverage_factor", CValue::Num(req.coverage_factor)),
        ("expanded_uncertainty", readable(expanded, &tolerance.unit)),
        ("flags", CValue::Arr(flags.iter().map(|f| text(f)).collect())),
        (evidence::HOLDS_IF, holds_if),
        judged_on,
        stated_by,
        ("limitations", CValue::Arr(proof.limitations.iter().map(|l| text(l)).collect())),
        ("lower_limit", limit(&tolerance.lsl)?),
        ("not_proven", evidence::gaps_value(&gaps)),
        ("outcome", text(outcome)),
        points,
        ("point_error", point_error.map_or(CValue::Null, |e| readable(e, "si:m"))),
        ("probability_conforming", probability),
        ("reason", reason),
        ("rule", text(&rule.rule_ref().to_string())),
        ("uncertainty_of", req.uncertainty_of.map_or(CValue::Null, text)),
        ("upper_limit", limit(&tolerance.usl)?),
        ("value", readable(value, &tolerance.unit)),
        (evidence::VERDICT, text(&verdict)),
    ]))
}

/// `{"mm": number}`, `{"deg": number}` or `{"number": number}` for a value in `si:m`, `si:rad` or
/// `si:1`. The key names the unit, so that no value can be read in the wrong one.
pub fn readable(si: f64, unit: &str) -> CValue {
    let (key, value) = match unit {
        "si:m" => ("mm", si * 1e3),
        "si:rad" => ("deg", si * (180.0 / std::f64::consts::PI)),
        _ => ("number", si),
    };
    // -0 is written as 0.
    obj([(key, CValue::Num(value + 0.0))])
}

fn described(types: &[&str], kind: &str, unit: &str, d: &str) -> CValue {
    let types = match types {
        [one] => text(one),
        _ => CValue::Arr(types.iter().map(|t| text(t)).collect()),
    };
    obj([("description", text(d)), ("type", types), ("x-quantity", text(kind)), ("x-unit", text(unit))])
}

/// The schema of [`readable`] for these keys.
pub fn measured_schema(types: &[&str], keys: &[&str]) -> CValue {
    let of = |k: &str| match k {
        "mm" => described(&["number"], "length", "mm", "In millimetres."),
        "deg" => described(&["number"], "angle", "deg", "In degrees."),
        _ => described(&["number"], "dimensionless", "1", "A plain number."),
    };
    let types = match types {
        [one] => text(one),
        _ => CValue::Arr(types.iter().map(|t| text(t)).collect()),
    };
    let says = match keys {
        ["mm"] => "One value under the key mm, in millimetres.",
        ["deg"] => "One value under the key deg, in degrees and not in radians.",
        [_, _] => "One value under the key of its unit: mm for millimetres, deg for degrees.",
        _ => "One value under the key of its unit: mm for millimetres, deg for degrees, number for a plain number.",
    };
    obj([
        ("additionalProperties", CValue::Bool(false)),
        ("description", text(says)),
        ("maxProperties", CValue::Num(1.0)),
        ("minProperties", CValue::Num(1.0)),
        ("properties", CValue::Obj(keys.iter().map(|k| ((*k).to_owned(), of(k))).collect())),
        ("type", types),
    ])
}

/// The members that [`decide`] gives; the host adds `char`, `interpretation`, `label`, `run`, `stage`, its
/// label and `point_error_basis`, and whether the decision is `stored`.
const RESULT: [(&str, &[&str]); 29] = [
    ("advice", &["string", "null"]),
    ("basis", &["string"]),
    ("char", &["string"]),
    ("claimed", &["boolean"]),
    ("coverage_factor", &["number"]),
    ("expanded_uncertainty", &["object"]),
    ("flags", &["array"]),
    (evidence::HOLDS_IF, &["string", "null"]),
    ("interpretation", &["string"]),
    ("judged_on", &["array"]),
    ("label", &["string"]),
    ("limitations", &["array"]),
    ("lower_limit", &["object", "null"]),
    ("not_proven", &["array"]),
    (evidence::STATED_BY, &["string", "null"]),
    ("outcome", &["string"]),
    ("point_error", &["object", "null"]),
    ("point_error_basis", &["string", "null"]),
    ("points_in_limits", &["object", "null"]),
    ("probability_conforming", &["number", "null"]),
    ("reason", &["string", "null"]),
    ("rule", &["string"]),
    ("run", &["string"]),
    ("stored", &["boolean"]),
    ("stored_note", &["string"]),
    ("uncertainty_of", &["string", "null"]),
    ("upper_limit", &["object", "null"]),
    ("value", &["object"]),
    (evidence::VERDICT, &["string"]),
];

/// The registry definitions: `check.decide_result@1` (R1), a pure function of the committed result and
/// the parameters, and `check.record_decision@1` (W2), which keeps the same decision.
pub fn command_defs() -> Result<[CommandDef; 2], DefError> {
    let try_it = shaped(DECIDE_COMMAND, "Decide on a result", "Compares a result with the limits of its characteristic under a decision rule and a stated uncertainty. Nothing is recorded; check.record_decision does the same and records it. The answer is marked as claimed. CONFORMS and NONCONFORMS both need a proof about the whole feature; without one the answer is NOT_DECIDABLE, and not_proven says why and what to do next.", "R1")?;
    let keep = shaped(RECORD_DECISION_COMMAND, "Record the decision on a result", "Works out the decision on a result as check.decide_result does and records it for lists and reports, with the rule, the limits, the uncertainty, what was stated and who asked. It counts for this result only: after another check or a change of the characteristic it is out of date. Earlier decisions stay visible.", "W2")?;
    Ok([try_it, keep])
}

fn shaped(
    id: &'static str,
    title: &'static str,
    description: &'static str,
    class: &'static str,
) -> Result<CommandDef, DefError> {
    let strs = |items: &[&str]| CValue::Arr(items.iter().map(|s| text(s)).collect());
    let words = |max: usize, d: &str| {
        obj([("description", text(d)), ("maxLength", CValue::Num(max as f64)), ("type", text("string"))])
    };
    let params = obj([
        ("basis", words(MAX_BASIS_BYTES, "Where the uncertainty comes from, for example a calibration certificate.")),
        ("char", words(128, "The characteristic.")),
        (
            "coverage_factor",
            described(&["number"], "dimensionless", "1", "The coverage factor that the expanded uncertainty was stated with, often 2. A guard band is r times the expanded uncertainty as stated, so one stated with a smaller factor holds back less."),
        ),
        ("expanded_uncertainty", measured_schema(&["object"], &["deg", "mm"])),
        ("point_error", {
            let mut schema = measured_schema(&["object"], &["mm"]);
            if let CValue::Obj(o) = &mut schema {
                o.insert("description".to_owned(), text("How far a single measured point can be from the surface of the part. Add up the probing error on the test certificate of the machine, for the stylus used, its error of length over the size of the feature and its datum, what the temperature changed during the measurement, and how far the part can have moved in its setup. It is not the uncertainty U. Without it there is no decision. In millimetres, under the key mm."));
            }
            schema
        }),
        ("point_error_basis", words(MAX_BASIS_BYTES, "Where the error of a point comes from, for example the test certificate of the machine and the temperature during the measurement. A recorded decision needs it.")),
        ("rule", words(128, "The decision rule: dr:simple-acceptance@1 or dr:guard-band(r=1)@1. A rule on a probability gets no answer from a stated uncertainty.")),
        ("run", words(128, "The inspection run.")),
        ("stage", words(128, "The stage whose result it is, which is one piece. It can be left out when one piece has a result, or for the active stage.")),
        (
            "uncertainty_of",
            obj([
                ("description", text("What the uncertainty is that of. Only that of this value, a form or a direction included, leads to a decision; that of a size, of a single point or of the machine does not say how far this value can be off.")),
                ("enum", strs(&UNCERTAINTY_OF)),
                ("type", text("string")),
            ]),
        ),
    ]);
    let object = |required: CValue, properties: CValue| {
        obj([
            ("additionalProperties", CValue::Bool(false)),
            ("properties", properties),
            ("required", required),
            ("type", text("object")),
        ])
    };
    let of = |k: &str, types: &[&str]| {
        match types {
        ["object", ..] => measured_schema(types, &["deg", "mm"]),
        ["number", ..] => described(types, "dimensionless", "1", k),
        _ if k == evidence::HOLDS_IF => obj([
            ("description", text("What has to be true for a CONFORMS or a NONCONFORMS, to be read after \"if\". Show the two together: the program cannot see the surface between the points.")),
            ("type", strs(types)),
        ]),
        _ if k == evidence::VERDICT => obj([("description", text(evidence::VERDICT_SAYS)), ("type", strs(types))]),
        _ => obj([("type", strs(types))]),
    }
    };
    let mut result: std::collections::BTreeMap<String, CValue> =
        RESULT.iter().map(|(k, t)| ((*k).to_owned(), of(k, t))).collect();
    result.extend(evidence::schemas().map(|(k, v)| (k.to_owned(), v)));
    result.extend(crate::piece_schemas().map(|(k, v)| (k.to_owned(), v)));
    let result = CValue::Obj(result);
    definition(Shape {
        id,
        title,
        description,
        params: object(strs(&["basis", "char", "coverage_factor", "expanded_uncertainty", "rule", "run"]), params),
        result: object(
            CValue::Arr(
                RESULT.iter().map(|(k, _)| *k).chain(crate::piece_schemas().map(|(k, _)| k)).map(text).collect(),
            ),
            result,
        ),
        class,
        also: &[],
    })
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    fn char(json: &str) -> Characteristic {
        Characteristic::from_value(&fid_canon::parse(json.as_bytes()).unwrap()).unwrap()
    }

    const FLAT: &str = r#"{"definition":{},"fcf":{"segments":[{"tolerance":{"text":"0.050","unit":"mm"}}],
        "symbol":"Flatness"},"id":"c17","kind":{"qif":"Flatness"}}"#;
    const BORE: &str = r#"{"definition":{},"dimension":{"limits":{"linear":{"as_limits":false,
        "max":{"text":"0.10","unit":"mm"},"min":{"text":"-0.050","unit":"mm"}}}},"id":"c32",
        "kind":{"qif":"Diameter"},"nominal":{"target":{"length":{"text":"25.400","unit":"mm"}}}}"#;

    fn asked(rule: &str, u: f64) -> DecideRequest<'_> {
        let expanded_uncertainty = (u * 1e-3, "mm");
        DecideRequest {
            rule,
            expanded_uncertainty,
            coverage_factor: 2.0,
            basis: "test",
            uncertainty_of: Some(THIS_VALUE),
            point_error: Some((0.0, "mm")),
        }
    }

    fn with(proof: Option<conform::Proof>, mut evidence: Evidence) -> Evidence {
        evidence.proof = proof;
        evidence
    }

    /// The outcome and its reason for a value in mm that holds between `low` and `high` mm.
    fn of(c: &str, (low, mm, high): (f64, f64, f64), bonus: Option<f64>, req: &DecideRequest<'_>) -> (String, CValue) {
        let proof = conform::numbers_only(c == FLAT, mm * 1e-3, (low * 1e-3, high * 1e-3));
        let proof = with(Some(proof), Evidence::default());
        let CValue::Obj(o) = decide(&char(c), mm * 1e-3, bonus, true, req, &proof).unwrap() else { panic!() };
        assert_eq!(o["claimed"], CValue::Bool(true));
        let CValue::Str(s) = &o["outcome"] else { panic!() };
        assert_eq!(s == "NOT_DECIDABLE", o["reason"] != CValue::Null, "{o:?}");
        (s.clone(), o["reason"].clone())
    }

    fn outcome(c: &str, mm: f64, rule: &str, u: f64) -> String {
        of(c, (mm, mm, mm), None, &asked(rule, u)).0
    }

    /// Limits by hand: 25.400 - 0.050 = 25.350 and 25.400 + 0.10 = 25.500, exactly.
    #[test]
    fn limits_are_exact_decimals_of_the_text() {
        let t = limits(&char(BORE)).unwrap();
        assert_eq!(t.lsl, Some(Decimal::parse("0.02535").unwrap()));
        assert_eq!(t.usl, Some(Decimal::parse("0.0255").unwrap()));
        let t = limits(&char(FLAT)).unwrap();
        assert_eq!((t.lsl, t.usl), (None, Some(Decimal::parse("0.00005").unwrap())));
    }

    /// Flatness limit 0.050 mm and U = 4 um: a tolerance zone is kept with U to spare whatever the
    /// rule, so up to 0.046 mm, and a bad place is proven from 0.054 mm on. Between 25.350 and
    /// 25.500 mm simple acceptance passes the limits themselves, and a guard band of 1 U holds 4 um
    /// back at each. A rule on a probability gets no answer: nobody stated the distribution behind a
    /// declared uncertainty, and the kernel does not take it as normal.
    #[test]
    fn the_rule_decides_and_the_answer_is_marked_as_claimed() {
        let (simple, guard) = ("dr:simple-acceptance@1", "dr:guard-band(r=1)@1");
        let (yes, no, open) = ("CONFORMS", "NONCONFORMS", "NOT_DECIDABLE");
        for (c, mm, by_value, guarded) in [
            (FLAT, 0.045, yes, yes),
            // On a limit it conforms, whichever side the binary number is on; 2 nm beyond, it does not.
            (FLAT, 0.046, yes, yes),
            (FLAT, 0.046_002, open, open),
            (FLAT, 0.0539, open, open),
            (FLAT, 0.0541, no, no),
            (BORE, 25.350, yes, open),
            (BORE, 25.349_998, open, open),
            (BORE, 25.354, yes, yes),
            (BORE, 25.353_998, yes, open),
            (BORE, 25.496, yes, yes),
            (BORE, 25.500, yes, open),
            (BORE, 25.500_002, open, open),
            (BORE, 25.5041, no, no),
            (BORE, 25.3459, no, no),
        ] {
            assert_eq!(outcome(c, mm, simple, 4.0), by_value, "{mm}");
            assert_eq!(outcome(c, mm, guard, 4.0), guarded, "{mm}");
        }
        // A bonus of 0.02 mm moves the limit from 0.05 to 0.07 mm.
        for (mm, want) in [(0.066, yes), (0.067, open), (0.0739, open), (0.0741, no)] {
            assert_eq!(of(FLAT, (mm, mm, mm), Some(2e-5), &asked(simple, 4.0)).0, want, "{mm}");
        }
        assert_eq!(outcome(FLAT, 0.040, "dr:iso14253-1:2017/default@1", 4.0), open);
        // Between the limits of the bore, 0.15 mm apart, there is room for U = 0.075 mm and no more.
        assert_eq!(outcome(BORE, 25.4, simple, 75.0), yes);
        assert_eq!(of(BORE, (25.4, 25.4, 25.4), None, &asked(simple, 76.0)).1, text("uncertainty_too_large"));
    }

    /// The whole feature has to pass, at both ends of what it can be.
    #[test]
    fn what_the_check_leaves_open_is_never_a_pass() {
        let (simple, guard) = ("dr:simple-acceptance@1", "dr:guard-band(r=1)@1");
        for (range, rule, outcome, reason) in [
            ((25.351, 25.4, 25.499), simple, "CONFORMS", CValue::Null),
            ((25.351, 25.4, 25.499), guard, "NOT_DECIDABLE", text("uncertainty_too_large")),
            ((25.349, 25.4, 25.499), simple, "NOT_DECIDABLE", text("range_not_within")),
            ((f64::NAN, 25.4, 25.499), simple, "NOT_DECIDABLE", text("not_proven")),
            ((25.349, 25.4, 25.7), simple, "NONCONFORMS", CValue::Null),
        ] {
            assert_eq!(of(BORE, range, None, &asked(rule, 4.0)), (outcome.to_owned(), reason), "{range:?} {rule}");
        }
        // Without a proof, with a reason of the check, or without a word about the uncertainty there is
        // no decision either way.
        let mut axis = Evidence::default();
        axis.leaves_open("least_squares_axis");
        let known = |mm: f64| Some(conform::numbers_only(false, mm * 1e-3, (mm * 1e-3, mm * 1e-3)));
        for mm in [25.4, 25.6] {
            let open = with(known(mm), axis.clone());
            let whole = with(known(mm), Evidence::default());
            let size = DecideRequest { uncertainty_of: Some("size"), ..asked(simple, 4.0) };
            let silent = DecideRequest { uncertainty_of: None, ..size };
            for (proof, req, reason) in [
                (&Evidence::default(), asked(simple, 4.0), "no_proof_yet"),
                (&axis, asked(simple, 4.0), "least_squares_axis"),
                (&open, asked(simple, 4.0), "least_squares_axis"),
                (&whole, size, "uncertainty_of_something_else"),
                (&whole, silent, "uncertainty_of_something_else"),
            ] {
                let CValue::Obj(o) = decide(&char(BORE), mm * 1e-3, None, true, &req, proof).unwrap() else { panic!() };
                assert_eq!((&o["outcome"], &o["reason"]), (&text("NOT_DECIDABLE"), &text(reason)), "{mm}");
                assert_eq!(o["probability_conforming"], CValue::Null);
            }
        }
    }

    #[test]
    fn what_cannot_be_decided_is_refused() {
        let req = |rule, unit, u| DecideRequest { expanded_uncertainty: (u, unit), ..asked(rule, 1.0) };
        let code =
            |r: DecideRequest<'_>| decide(&char(FLAT), 1e-5, None, true, &r, &Evidence::default()).unwrap_err().code();
        assert_eq!(code(req("dr:simple-acceptance@1", "deg", 1.0)), "bad_params");
        assert_eq!(code(req("dr:simple-acceptance@1", "mm", 0.0)), "bad_params");
        assert_eq!(code(req("dr:none@1", "mm", 1.0)), "bad_rule");
        assert_eq!(
            code(DecideRequest { uncertainty_of: Some("all"), ..asked("dr:simple-acceptance@1", 1.0) }),
            "bad_params"
        );
        assert_eq!(command_defs().unwrap().map(|d| d.id), ["check.decide_result", "check.record_decision"]);
    }
}
