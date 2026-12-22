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
//! The value alone does not make a part conform: what [`crate::evidence`] leaves open turns a
//! CONFORMS into NOT_DECIDABLE, with the reason in words, and for the axis of a hole or shaft a
//! NONCONFORMS too.

use crate::chars::model::charac::Target;
use crate::chars::model::{Characteristic, ToleranceLimits, Wire};
use crate::evidence::{self, Evidence};
use crate::rules::{definition, Shape};
use fid_canon::CValue;
use fid_geo_frame::units::{AngleUnit, LengthUnit, Unit};
use fid_kdec::eval::{evaluate, EvalInput, Tolerance, DEFAULT_WARN_RATIO};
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
}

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
    let mut gaps = proof.gaps.clone();
    if let Some(range) = &proof.range {
        // Each of them has to pass the same rule.
        if !range.all(&tolerance, |v| at(v).is_ok_and(|r| r.outcome().accepts())) {
            gaps.push(range.gap(&tolerance.unit));
        }
    }
    let limit = |d: &Option<Decimal>| match d {
        None => Ok(CValue::Null),
        Some(d) => d.to_f64().map(|v| readable(v, &tolerance.unit)).map_err(numeric),
    };
    let outcome = record.outcome();
    // What the kernel cannot decide by itself keeps its own reason.
    let open = match outcome.reason() {
        Some(_) => None,
        None if outcome.accepts() => gaps.first(),
        None => gaps.iter().find(|g| g.of_value()),
    };
    let kernel_flags = record.flags().iter().map(|f| f.wire().to_owned());
    let mut flags: Vec<String> = kernel_flags.chain(proof.flags.iter().cloned()).collect();
    flags.sort();
    flags.dedup();
    let (probability, reason) = match open {
        Some(gap) => (CValue::Null, text(gap.code)),
        None => (
            record.p_conformance().map_or(CValue::Null, CValue::Num),
            outcome.reason().map_or(CValue::Null, |r| text(r.wire())),
        ),
    };
    Ok(obj([
        ("basis", text(req.basis)),
        ("claimed", CValue::Bool(record.decision().is_claimed())),
        ("coverage_factor", CValue::Num(req.coverage_factor)),
        ("expanded_uncertainty", readable(expanded, &tolerance.unit)),
        ("flags", CValue::Arr(flags.iter().map(|f| text(f)).collect())),
        ("limitations", CValue::Arr(proof.limitations.iter().map(|l| text(l)).collect())),
        ("lower_limit", limit(&tolerance.lsl)?),
        ("not_proven", evidence::gaps_value(&gaps)),
        ("outcome", text(if open.is_some() { "NOT_DECIDABLE" } else { outcome.wire() })),
        ("probability_conforming", probability),
        ("reason", reason),
        ("rule", text(&rule.rule_ref().to_string())),
        ("upper_limit", limit(&tolerance.usl)?),
        ("value", readable(value, &tolerance.unit)),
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
    obj([
        ("additionalProperties", CValue::Bool(false)),
        ("description", text("One value; the key is its unit.")),
        ("properties", CValue::Obj(keys.iter().map(|k| ((*k).to_owned(), of(k))).collect())),
        ("type", types),
    ])
}

/// The members that [`decide`] gives; the host adds `char`, `interpretation`, `label` and `run`.
const RESULT: [(&str, &[&str]); 18] = [
    ("basis", &["string"]),
    ("char", &["string"]),
    ("claimed", &["boolean"]),
    ("coverage_factor", &["number"]),
    ("expanded_uncertainty", &["object"]),
    ("flags", &["array"]),
    ("interpretation", &["string"]),
    ("label", &["string"]),
    ("limitations", &["array"]),
    ("lower_limit", &["object", "null"]),
    ("not_proven", &["array"]),
    ("outcome", &["string"]),
    ("probability_conforming", &["number", "null"]),
    ("reason", &["string", "null"]),
    ("rule", &["string"]),
    ("run", &["string"]),
    ("upper_limit", &["object", "null"]),
    ("value", &["object"]),
];

/// The registry definition: R1, a pure function of the committed result and the parameters.
pub fn command_def() -> Result<CommandDef, DefError> {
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
        ("rule", words(128, "The decision rule: dr:simple-acceptance@1 or dr:guard-band(r=1)@1. A rule on a probability gets no answer from a stated uncertainty.")),
        ("run", words(128, "The inspection run.")),
    ]);
    let object = |required: CValue, properties: CValue| {
        obj([
            ("additionalProperties", CValue::Bool(false)),
            ("properties", properties),
            ("required", required),
            ("type", text("object")),
        ])
    };
    let of = |k: &str, types: &[&str]| match types {
        ["object", ..] => measured_schema(types, &["deg", "mm"]),
        ["number", ..] => described(types, "dimensionless", "1", k),
        _ => obj([("type", strs(types))]),
    };
    let mut result: std::collections::BTreeMap<String, CValue> =
        RESULT.iter().map(|(k, t)| ((*k).to_owned(), of(k, t))).collect();
    result.extend(evidence::schemas().map(|(k, v)| (k.to_owned(), v)));
    let result = CValue::Obj(result);
    definition(Shape {
        id: DECIDE_COMMAND,
        title: "Decide on a result",
        description: "Compares a result with the limits of its characteristic under a decision rule and a stated uncertainty. Nothing is recorded, and the answer is marked as claimed. A value within the limits whose check leaves something open is NOT_DECIDABLE, and not_proven says why and what to do.",
        params: object(strs(&["basis", "char", "coverage_factor", "expanded_uncertainty", "rule", "run"]), params),
        result: object(CValue::Arr(RESULT.iter().map(|(k, _)| text(k)).collect()), result),
        class: "R1",
        human_only: false,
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

    fn outcome(c: &str, mm: f64, rule: &str, u: f64) -> (String, CValue) {
        let req = DecideRequest { rule, expanded_uncertainty: (u * 1e-3, "mm"), coverage_factor: 2.0, basis: "test" };
        let CValue::Obj(o) = decide(&char(c), mm * 1e-3, None, true, &req, &Evidence::default()).unwrap() else {
            panic!()
        };
        assert_eq!(o["claimed"], CValue::Bool(true));
        let CValue::Str(s) = &o["outcome"] else { panic!() };
        (s.clone(), o["probability_conforming"].clone())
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

    /// Flatness limit 0.050 mm and U = 4 um. The value alone passes up to 0.050 mm; with a guard band
    /// of 1 U it passes up to 0.046 mm. A rule on a probability gets no answer: nobody stated the
    /// distribution behind a declared uncertainty, and the kernel does not take it as normal.
    #[test]
    fn the_rule_decides_and_the_answer_is_marked_as_claimed() {
        let (simple, guard) = ("dr:simple-acceptance@1", "dr:guard-band(r=1)@1");
        for (mm, by_value, guarded) in
            [(0.045, "CONFORMS", "CONFORMS"), (0.047, "CONFORMS", "NONCONFORMS"), (0.051, "NONCONFORMS", "NONCONFORMS")]
        {
            assert_eq!(outcome(FLAT, mm, simple, 4.0).0, by_value, "{mm}");
            assert_eq!(outcome(FLAT, mm, guard, 4.0).0, guarded, "{mm}");
        }
        // On a limit it conforms, whichever side the binary number is on; 2 nm beyond, it does not.
        for (mm, u, rule) in [(0.05, 4.0, simple), (0.046, 4.0, guard), (0.047, 3.0, guard), (0.049, 1.0, guard)] {
            assert_eq!(outcome(FLAT, mm, rule, u).0, "CONFORMS", "{mm}");
            assert_eq!(outcome(FLAT, mm + 2e-6, rule, u).0, "NONCONFORMS", "{mm}");
        }
        for (mm, beyond) in [(25.35, -2e-6), (25.5, 2e-6)] {
            assert_eq!(outcome(BORE, mm, simple, 4.0).0, "CONFORMS", "{mm}");
            assert_eq!(outcome(BORE, mm + beyond, simple, 4.0).0, "NONCONFORMS", "{mm}");
        }
        assert_eq!(outcome(BORE, 25.349, simple, 4.0).0, "NONCONFORMS");
        assert_eq!(outcome(BORE, 25.351, simple, 4.0).0, "CONFORMS");
        // A bonus of 0.02 mm moves the limit from 0.05 to 0.07 mm.
        let req =
            DecideRequest { rule: simple, expanded_uncertainty: (4e-3, "mm"), coverage_factor: 2.0, basis: "test" };
        for (mm, want) in [(0.069, "CONFORMS"), (0.07, "CONFORMS"), (0.071, "NONCONFORMS")] {
            let CValue::Obj(o) = decide(&char(FLAT), mm * 1e-3, Some(2e-5), true, &req, &Evidence::default()).unwrap()
            else {
                panic!()
            };
            assert_eq!(o["outcome"], text(want), "{mm}");
        }
        let iso = "dr:iso14253-1:2017/default@1";
        assert_eq!(outcome(FLAT, 0.040, iso, 4.0), ("NOT_DECIDABLE".to_owned(), CValue::Null));
    }

    /// 25.351 to 25.499 mm within 25.350 to 25.500 mm conforms, but not with 4 um held back at each
    /// end; an open question leaves a bad value bad, but
    /// for that about the axis, which can be off either way.
    #[test]
    fn what_the_check_leaves_open_is_never_a_pass() {
        let range = |low, high| Some(evidence::Range { low, high, code: "size_varies" });
        let mut axis = Evidence::default();
        axis.leaves_open("least_squares_axis");
        let whole = |low: f64, high: f64| Evidence { range: range(low * 1e-3, high * 1e-3), ..Evidence::default() };
        let (simple, guard) = ("dr:simple-acceptance@1", "dr:guard-band(r=1)@1");
        for (mm, rule, proof, outcome, reason) in [
            (25.4, simple, whole(25.351, 25.499), "CONFORMS", CValue::Null),
            (25.4, guard, whole(25.351, 25.499), "NOT_DECIDABLE", text("size_varies")),
            (25.4, simple, whole(25.349, 25.499), "NOT_DECIDABLE", text("size_varies")),
            (25.4, simple, whole(f64::NEG_INFINITY, 25.499), "NOT_DECIDABLE", text("size_varies")),
            (25.4, simple, axis.clone(), "NOT_DECIDABLE", text("least_squares_axis")),
            (25.6, simple, axis.clone(), "NOT_DECIDABLE", text("least_squares_axis")),
            (25.6, simple, whole(25.349, 25.7), "NONCONFORMS", CValue::Null),
        ] {
            let req = DecideRequest { rule, expanded_uncertainty: (4e-3, "mm"), coverage_factor: 2.0, basis: "t" };
            let CValue::Obj(o) = decide(&char(BORE), mm * 1e-3, None, true, &req, &proof).unwrap() else { panic!() };
            assert_eq!((&o["outcome"], &o["reason"]), (&text(outcome), &reason), "{mm} {rule} {proof:?}");
        }
    }

    #[test]
    fn what_cannot_be_decided_is_refused() {
        let req =
            |rule, unit, u| DecideRequest { rule, expanded_uncertainty: (u, unit), coverage_factor: 2.0, basis: "t" };
        let code =
            |r: DecideRequest<'_>| decide(&char(FLAT), 1e-5, None, true, &r, &Evidence::default()).unwrap_err().code();
        assert_eq!(code(req("dr:simple-acceptance@1", "deg", 1.0)), "bad_params");
        assert_eq!(code(req("dr:simple-acceptance@1", "mm", 0.0)), "bad_params");
        assert_eq!(code(req("dr:none@1", "mm", 1.0)), "bad_rule");
        assert_eq!(command_def().unwrap().id, "check.decide_result");
    }
}
