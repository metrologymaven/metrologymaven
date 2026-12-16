//! Acceptance criteria of spec node UNC.MODEL.CONTRIB.THERM on the kernel side (AC-1, AC-2 and
//! the combination of AC-3) plus every rule and refusal of `fid_kunc::contrib::thermal`. The
//! expanded sub-graphs, AC-4 (`out_of_range`) and the source kinds are tested in `fid-unc`
//! (`tests/contrib_thermal.rs`), where expansion lives.
//!
//! Expected values come from the independent Python reference
//! `fixtures/unc/model/contrib/make_therm_cases.py` (rational arithmetic for the exact values,
//! and a bit model of the documented order), never from this crate, or are hand-labelled from
//! the rules in the module documentation.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fid_kci::kci::json::Json;
use fid_kci::AlgorithmId;
use fid_kunc::contrib::thermal::{
    length_deviation, length_partials, Body, InputReason, Partials, Thermal, ThermalError, ThermalParams,
    ThermalTangent, ALGORITHM_ID, INPUT_PORTS, PARAM_KEYS, REL_BOUND, T0_KELVIN,
};
use fid_kunc::dist::UnitCode;
use fid_kunc::prop::lpu::tan::{OperatorTangent, ScalarView, TanError, TangentTable};
use fid_kunc::tangent_harness::check_provider;
use fid_num::NumError;

const CASES: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../fixtures/unc/model/contrib/therm_cases.json");

// ------------------------------------------------------------------ a small JSON reader

/// The fixture holds only objects, arrays and strings without escapes.
#[derive(Debug, Clone)]
enum J {
    S(String),
    A(Vec<J>),
    O(Vec<(String, J)>),
}

impl J {
    fn opt(&self, key: &str) -> Option<&J> {
        match self {
            J::O(m) => m.iter().find(|(k, _)| k == key).map(|(_, v)| v),
            _ => panic!("not an object at {key}"),
        }
    }
    fn get(&self, key: &str) -> &J {
        self.opt(key).unwrap_or_else(|| panic!("missing {key}"))
    }
    fn s(&self) -> &str {
        match self {
            J::S(s) => s,
            _ => panic!("not a string"),
        }
    }
    fn a(&self) -> &[J] {
        match self {
            J::A(v) => v,
            _ => panic!("not an array"),
        }
    }
    fn bits(&self) -> u64 {
        u64::from_str_radix(self.s(), 16).unwrap()
    }
    fn f(&self) -> f64 {
        f64::from_bits(self.bits())
    }
}

fn parse_json(b: &[u8]) -> J {
    fn ws(b: &[u8], i: &mut usize) {
        while *i < b.len() && b[*i].is_ascii_whitespace() {
            *i += 1;
        }
    }
    fn string(b: &[u8], i: &mut usize) -> String {
        assert_eq!(b[*i], b'"');
        let start = *i + 1;
        let end = start + b[start..].iter().position(|&c| c == b'"').unwrap();
        assert!(!b[start..end].contains(&b'\\'));
        *i = end + 1;
        String::from_utf8(b[start..end].to_vec()).unwrap()
    }
    fn value(b: &[u8], i: &mut usize) -> J {
        ws(b, i);
        match b[*i] {
            b'"' => J::S(string(b, i)),
            b'[' => {
                *i += 1;
                let mut v = Vec::new();
                loop {
                    ws(b, i);
                    if b[*i] == b']' {
                        *i += 1;
                        return J::A(v);
                    }
                    v.push(value(b, i));
                    ws(b, i);
                    if b[*i] == b',' {
                        *i += 1;
                    }
                }
            }
            b'{' => {
                *i += 1;
                let mut m = Vec::new();
                loop {
                    ws(b, i);
                    if b[*i] == b'}' {
                        *i += 1;
                        return J::O(m);
                    }
                    let k = string(b, i);
                    ws(b, i);
                    assert_eq!(b[*i], b':');
                    *i += 1;
                    m.push((k, value(b, i)));
                    ws(b, i);
                    if b[*i] == b',' {
                        *i += 1;
                    }
                }
            }
            c => panic!("unexpected byte {c}"),
        }
    }
    let mut i = 0;
    let v = value(b, &mut i);
    ws(b, &mut i);
    assert_eq!(i, b.len());
    v
}

fn fixture() -> J {
    parse_json(&std::fs::read(CASES).unwrap())
}

// ------------------------------------------------------------------ helpers

const STEEL: Body = Body { alpha: 11.5e-6, t: 295.15 };
const GLASS: Body = Body { alpha: 8.0e-6, t: 291.15 };
/// The part of AC-1, AC-3 and AC-4: 0.1 m, no scale.
const AC1: Thermal = Thermal { length: 0.1, part: STEEL, scale: None };

fn bad(name: &'static str, reason: InputReason) -> ThermalError {
    ThermalError::InvalidInput { name, reason }
}

fn inputs_of(c: &J) -> Thermal {
    let scale = c.opt("alpha_scale").map(|a| Body { alpha: a.f(), t: c.get("t_scale").f() });
    let part = Body { alpha: c.get("alpha_part").f(), t: c.get("t_part").f() };
    Thermal { length: c.get("length").f(), part, scale }
}

/// The partials in the fixture's order: length, part, scale.
fn listed(p: &Partials) -> Vec<f64> {
    let mut v = vec![p.length, p.part.alpha, p.part.t];
    if let Some(s) = p.scale {
        v.extend([s.alpha, s.t]);
    }
    v
}

fn bits(v: &[f64]) -> Vec<u64> {
    v.iter().map(|x| x.to_bits()).collect()
}

/// `|alpha_p * d_p| + |alpha_s * d_s|`: what the accuracy bound of the deviation is relative to.
fn expansions(q: &Thermal) -> f64 {
    [Some(q.part), q.scale].iter().flatten().map(|b| (b.alpha * (b.t - T0_KELVIN)).abs()).sum()
}

/// Checks one case against the fixture's bit patterns, or against its refusal.
fn check_case(c: &J) -> bool {
    let q = inputs_of(c);
    if let Some(e) = c.opt("error") {
        let got = length_deviation(&q).unwrap_err();
        assert_eq!(got.code(), e.get("code").s(), "{q:?}");
        if let Some(name) = e.opt("name") {
            assert_eq!(got.to_string(), format!("invalid_input{{{}: {}}}", name.s(), e.get("reason").s()), "{q:?}");
        }
        assert_eq!(length_partials(&q).unwrap_err(), got, "{q:?}");
        return false;
    }
    assert_eq!(length_deviation(&q).unwrap().to_bits(), c.get("deviation").bits(), "{q:?}");
    if let Some(e) = c.opt("partials_error") {
        assert_eq!(length_partials(&q).unwrap_err().code(), e.get("code").s(), "{q:?}");
        return false;
    }
    let want: Vec<u64> = c.get("partials").a().iter().map(J::bits).collect();
    assert_eq!(bits(&listed(&length_partials(&q).unwrap())), want, "{q:?}");
    true
}

// ------------------------------------------------------------------ AC-1, AC-2

/// AC-1: 0.1 m of 11.5e-6 /K at 295.15 K deviates by 2.3e-6 m within 1 ulp, with no scale and
/// with a scale of coefficient 0.
#[test]
fn ac1_within_one_ulp() {
    let want = fixture().get("ac1_decimal").bits();
    for scale in [None, Some(Body { alpha: 0.0, t: 295.15 })] {
        let got = length_deviation(&Thermal { scale, ..AC1 }).unwrap().to_bits();
        assert!(got.abs_diff(want) <= 1, "{got:016x} {want:016x}");
    }
    assert_eq!(T0_KELVIN.to_bits(), fixture().get("t0").bits());
}

/// AC-2: the 50 seeded cases match the reference bit for bit, and lie within the stated bound
/// of the exact values.
#[test]
fn ac2_seeded_cases_match_the_reference() {
    let f = fixture();
    let cases = f.get("cases").a();
    assert_eq!((cases.len(), f.get("count").s()), (50, "50"));
    let mut scales = 0;
    for c in cases {
        assert!(check_case(c));
        let q = inputs_of(c);
        scales += usize::from(q.scale.is_some());
        let exact = c.get("exact");
        // `exact` is the exact value rounded to nearest: half an ulp is added to the bound.
        let near = |got: f64, want: f64, size: f64| {
            assert!((got - want).abs() <= REL_BOUND * size + f64::EPSILON / 2.0 * want.abs(), "{q:?} {got} {want}");
        };
        let size = expansions(&q);
        near(length_deviation(&q).unwrap(), exact.get("deviation").f(), q.length * size);
        for (k, (got, want)) in
            listed(&length_partials(&q).unwrap()).into_iter().zip(exact.get("partials").a()).enumerate()
        {
            near(got, want.f(), if k == 0 { size } else { want.f().abs() });
        }
    }
    assert_eq!(scales, 40);
}

#[test]
fn boundary_cases_match_the_reference() {
    let f = fixture();
    let (mut values, mut refused) = (0, 0);
    for c in f.get("edge").a() {
        if check_case(c) {
            values += 1;
        } else {
            refused += 1;
        }
    }
    assert_eq!((values, refused), (13, 17));
}

/// REQ-002: the partials agree with central differences of the deviation at a 1e-6 relative
/// step within 1e-8 relative, plus the rounding of the two evaluations.
#[test]
fn req_002_central_differences() {
    let get = |q: &Thermal, k: usize| {
        let s = q.scale.unwrap_or(GLASS);
        [q.length, q.part.alpha, q.part.t, s.alpha, s.t][k]
    };
    let set = |q: &Thermal, k: usize, v: f64| {
        let mut q = *q;
        match k {
            0 => q.length = v,
            1 => q.part.alpha = v,
            2 => q.part.t = v,
            3 => q.scale.as_mut().unwrap().alpha = v,
            _ => q.scale.as_mut().unwrap().t = v,
        }
        q
    };
    let mut entries = 0;
    for c in fixture().get("cases").a() {
        let q = inputs_of(c);
        for (k, d) in listed(&length_partials(&q).unwrap()).into_iter().enumerate() {
            let x = get(&q, k);
            let (up, down) = (x + 1e-6 * x, x - 1e-6 * x);
            let eval = |v: f64| length_deviation(&set(&q, k, v)).unwrap();
            let slope = (eval(up) - eval(down)) / (up - down);
            let rounding = 4.0 * REL_BOUND * q.length * expansions(&q) / (up - down);
            assert!((slope - d).abs() <= 1e-8 * d.abs() + rounding, "{q:?} {k}: {slope} {d}");
            entries += 1;
        }
    }
    assert_eq!(entries, 40 * 5 + 10 * 3);
}

// ------------------------------------------------------------------ rules

/// The sign is that of the reading: a warm part reads long, a warm scale reads short, and
/// equal expansions cancel exactly.
#[test]
fn signs() {
    let warm = Body { alpha: 10e-6, t: 303.15 };
    let cold = Body { alpha: 10e-6, t: 283.15 };
    let at_20 = Body { alpha: 10e-6, t: T0_KELVIN };
    let dev = |part, scale| length_deviation(&Thermal { length: 1.0, part, scale: Some(scale) }).unwrap();
    assert!(dev(warm, at_20) > 0.99e-4 && dev(at_20, warm) < -0.99e-4);
    assert!(dev(cold, at_20) < -0.99e-4 && dev(at_20, cold) > 0.99e-4);
    assert!(dev(warm, cold) > 1.99e-4);
    assert_eq!(dev(warm, warm).to_bits(), 0);
}

/// A zero length or a zero difference gives +0.0, never -0.0.
#[test]
fn zeros_are_positive() {
    let cold = Body { alpha: 11.5e-6, t: 283.15 };
    for length in [0.0, -0.0] {
        let q = Thermal { length, part: cold, scale: Some(cold) };
        assert_eq!(length_deviation(&q).unwrap().to_bits(), 0);
        let p = length_partials(&q).unwrap();
        assert_eq!(bits(&listed(&p)), [0; 5], "{p:?}");
    }
    let shrinks = Body { alpha: -0.0, t: 303.15 };
    assert_eq!(length_deviation(&Thermal { length: 1.0, part: shrinks, scale: None }).unwrap().to_bits(), 0);
}

#[test]
fn error_codes_and_display() {
    let e = length_deviation(&Thermal { length: f64::MAX, part: Body { alpha: 1.0, t: 400.0 }, scale: None });
    let e = e.unwrap_err();
    assert!(matches!(e, ThermalError::Numeric(NumError::Infinite { .. })), "{e:?}");
    assert_eq!(e.code(), "numeric");
    assert!(e.to_string().starts_with("numeric: "));
    // Every partial is at most 1e300 here, the deviation is 1e450: both refuse.
    let huge = Thermal { length: 1e150, part: Body { alpha: 1e150, t: 1e150 }, scale: None };
    assert_eq!(length_deviation(&huge).unwrap_err().code(), "numeric");
    assert_eq!(length_partials(&huge).unwrap_err(), length_deviation(&huge).unwrap_err());
    let codes = [
        (InputReason::NotFinite, "not_finite"),
        (InputReason::Negative, "negative"),
        (InputReason::NotPositive, "not_positive"),
        (InputReason::NotJson, "not_json"),
        (InputReason::NotObject, "not_object"),
        (InputReason::MissingKey, "missing_key"),
        (InputReason::UnknownKey, "unknown_key"),
        (InputReason::DuplicateKey, "duplicate_key"),
        (InputReason::NotCanonicalF64, "not_canonical_f64"),
        (InputReason::InputCount, "input_count"),
        (InputReason::Unit, "unit"),
    ];
    for (r, code) in codes {
        assert_eq!(bad("x", r).to_string(), format!("invalid_input{{x: {code}}}"));
        assert_eq!(bad("x", r).code(), "invalid_input");
    }
}

// ------------------------------------------------------------------ parameters

#[test]
fn params_round_trip_and_refusals() {
    for length in [0.0, 0.1, 10.0] {
        let p = ThermalParams { length };
        let bytes = p.canonical_bytes().unwrap();
        assert_eq!(bytes, format!("{{\"length\":\"{:016x}\"}}", length.to_bits()).into_bytes());
        assert_eq!(ThermalParams::from_canonical(&bytes).unwrap(), p);
    }
    assert_eq!(PARAM_KEYS, ["length"]);
    let zero = ThermalParams { length: -0.0 }.canonical_bytes().unwrap();
    assert_eq!(zero, br#"{"length":"0000000000000000"}"#);
    let e = ThermalParams { length: f64::NAN }.to_json().unwrap_err();
    assert_eq!(e, bad("length", InputReason::NotFinite));

    let cases: [(&[u8], ThermalError); 12] = [
        (b"", bad("params", InputReason::NotJson)),
        (br#"{"length":1.5}"#, bad("params", InputReason::NotJson)),
        (b"[]", bad("params", InputReason::NotObject)),
        (b"{}", bad("params", InputReason::MissingKey)),
        (br#"{"width":"3ff0000000000000"}"#, bad("params", InputReason::UnknownKey)),
        (br#"{"length":"3ff0000000000000","t0":"3ff0000000000000"}"#, bad("params", InputReason::UnknownKey)),
        (br#"{"length":[]}"#, bad("length", InputReason::NotCanonicalF64)),
        (br#"{"length":"3FF0000000000000"}"#, bad("length", InputReason::NotCanonicalF64)),
        (br#"{"length":"3ff000000000000"}"#, bad("length", InputReason::NotCanonicalF64)),
        (br#"{"length":"+ff0000000000000"}"#, bad("length", InputReason::NotCanonicalF64)),
        (br#"{"length":"7ff0000000000000"}"#, bad("length", InputReason::NotCanonicalF64)),
        (br#"{"length":"8000000000000000"}"#, bad("length", InputReason::NotCanonicalF64)),
    ];
    for (bytes, want) in cases {
        assert_eq!(ThermalParams::from_canonical(bytes).unwrap_err(), want, "{}", String::from_utf8_lossy(bytes));
    }
    let v = || Json::Str("3ff0000000000000".to_string());
    let twice = Json::Obj(vec![("length".to_string(), v()), ("length".to_string(), v())]);
    assert_eq!(ThermalParams::from_json(&twice).unwrap_err(), bad("params", InputReason::DuplicateKey));
}

#[test]
fn inputs_are_two_or_four() {
    let p = ThermalParams { length: 0.1 };
    assert_eq!(p.with_inputs(&[STEEL.alpha, STEEL.t]).unwrap(), AC1);
    let q = p.with_inputs(&[STEEL.alpha, STEEL.t, GLASS.alpha, GLASS.t]).unwrap();
    assert_eq!(q, Thermal { scale: Some(GLASS), ..AC1 });
    for n in [0, 1, 3, 5] {
        assert_eq!(p.with_inputs(&vec![1.0; n]).unwrap_err(), bad("inputs", InputReason::InputCount), "{n}");
    }
}

// ------------------------------------------------------------------ the tangent provider

fn views(values: &[f64]) -> Vec<ScalarView> {
    values.iter().zip(INPUT_PORTS).map(|(&value, (_, unit))| ScalarView { value, unit }).collect()
}

fn table() -> TangentTable {
    let mut t = TangentTable::new();
    t.register(Box::new(ThermalTangent::new().unwrap())).unwrap();
    t
}

#[test]
fn tangent_provider() {
    let provider = ThermalTangent::new().unwrap();
    let eval = |params: &[u8], x: &[f64]| -> Result<Vec<f64>, String> {
        let q = ThermalParams::from_canonical(params).and_then(|p| p.with_inputs(x)).map_err(|e| e.to_string())?;
        length_deviation(&q).map(|v| vec![v]).map_err(|e| e.to_string())
    };
    let report = check_provider(&provider, &eval).unwrap();
    assert_eq!((report.points, report.entries), (2, 6));

    // The Jacobian is the partials in port order, with and without a scale.
    let id = AlgorithmId::parse(ALGORITHM_ID).unwrap();
    let params = ThermalParams { length: 0.1 }.canonical_bytes().unwrap();
    for q in [AC1, Thermal { scale: Some(GLASS), ..AC1 }] {
        let d = listed(&length_partials(&q).unwrap());
        let x = [STEEL.alpha, STEEL.t, GLASS.alpha, GLASS.t];
        let out = table().jacobian(&id, &params, &views(&x[..d.len() - 1]), 1).unwrap();
        assert_eq!((out.jac.rows(), out.jac.cols()), (1, d.len() - 1));
        assert_eq!(bits(out.jac.data()), bits(&d[1..]));
        assert!(out.kinks.is_empty());
    }
}

#[test]
fn tangent_provider_refusals() {
    let provider = ThermalTangent::new().unwrap();
    let params = ThermalParams { length: 0.1 }.canonical_bytes().unwrap();
    let detail = |params: &[u8], x: &[ScalarView]| provider.jacobian(params, x).unwrap_err().detail;
    let x = views(&[STEEL.alpha, STEEL.t, GLASS.alpha, GLASS.t]);
    assert_eq!(detail(b"[]", &x), "invalid_input{params: not_object}");
    assert_eq!(detail(&params, &x[..3]), "invalid_input{inputs: input_count}");
    for (k, (name, _)) in INPUT_PORTS.into_iter().enumerate() {
        let mut wrong = x.clone();
        wrong[k].unit = UnitCode::One;
        assert_eq!(detail(&params, &wrong), format!("invalid_input{{{name}: unit}}"));
    }
    let frozen = views(&[STEEL.alpha, 0.0]);
    assert_eq!(detail(&params, &frozen), "invalid_input{t_part: not_positive}");
    let id = AlgorithmId::parse("unc.contrib.thermal@1.0.1").unwrap();
    assert!(matches!(table().jacobian(&id, &params, &x, 1), Err(TanError::NoDerivative { .. })));
}

// ------------------------------------------------------------------ AC-3

/// AC-3: the root sum of squares of sensitivity times input uncertainty, from the operator's
/// own Jacobian, equals the closed form. (No LPU engine exists yet, so the test combines.)
#[test]
fn ac3_combined_uncertainty() {
    let id = AlgorithmId::parse(ALGORITHM_ID).unwrap();
    let params = ThermalParams { length: 0.1 }.canonical_bytes().unwrap();
    let out = table().jacobian(&id, &params, &views(&[STEEL.alpha, STEEL.t]), 1).unwrap();
    let (u_alpha, u_t) = (1e-6, 0.2);
    let got = (out.jac.data()[0] * u_alpha).hypot(out.jac.data()[1] * u_t);
    let want = ((0.1f64 * 11.5e-6 * 0.2).powi(2) + (0.1f64 * 2.0 * 1e-6).powi(2)).sqrt();
    assert!((got - want).abs() <= 1e-12 * want, "{got} {want}");
}

// ------------------------------------------------------------------ units and card

#[test]
fn temperature_units_round_trip() {
    for (unit, code) in [(UnitCode::Kelvin, "si:K"), (UnitCode::PerKelvin, "si:K-1")] {
        assert_eq!(unit.as_str(), code);
        assert_eq!(UnitCode::parse(code), Some(unit));
    }
    for other in ["si:k", "K", "si:K-2", "si:degC"] {
        assert_eq!(UnitCode::parse(other), None, "{other}");
    }
}

#[test]
fn spec_card() {
    let card = fid_kci::parse_card(include_str!("../cards/unc.contrib.thermal@1.0.0.toml")).unwrap();
    let id = AlgorithmId::parse(ALGORITHM_ID).unwrap();
    let report = fid_kci::check(&[id], std::slice::from_ref(&card.id));
    assert!(report.is_clean(), "{report:?}");
    assert_eq!(card.determinism, "D0");
    assert_eq!(card.input_arity, fid_kci::InputArity::between(2, 4).unwrap());
}
