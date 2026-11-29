//! Acceptance criteria of spec node UNC.MODEL.CONTRIB.STYLUS on the kernel side (AC-1, the
//! sensitivities of AC-2) plus every rule and refusal of `fid_kunc::contrib::stylus`.
//! AC-2 on the expanded sub-graph and AC-3 (`source_kind_not_accepted`) are tested in
//! `fid-unc` (`tests/contrib_stylus.rs`), where expansion lives.
//!
//! Expected values come from the independent Python reference
//! `fixtures/unc/model/contrib/make_stylus_cases.py` (rational arithmetic for the exact
//! value, and a bit model of the documented order), never from this crate, or are
//! hand-labelled from the rules in the module documentation.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fid_kci::kci::json::Json;
use fid_kunc::contrib::stylus::{
    size_deviation, size_slope, stylus_radius, InputReason, Orientation, StylusError, StylusParams, StylusQual,
    StylusTangent, ABS_FLOOR, ALGORITHM_ID, PARAM_KEYS, REL_BOUND,
};
use fid_kunc::dist::UnitCode;
use fid_kunc::prop::lpu::tan::{OperatorTangent, ScalarView, TanError, TangentTable};
use fid_kunc::tangent_harness::check_provider;
use fid_num::NumError;

const CASES: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../fixtures/unc/model/contrib/stylus_cases.json");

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

const AC1: StylusQual = StylusQual { u_ref_expanded: 0.4e-6, coverage_factor: 2.0, u_fit: 0.1e-6, form_range: 0.6e-6 };

fn qual(u_ref_expanded: f64, coverage_factor: f64, u_fit: f64, form_range: f64) -> StylusQual {
    StylusQual { u_ref_expanded, coverage_factor, u_fit, form_range }
}

fn bad(name: &'static str, reason: InputReason) -> StylusError {
    StylusError::InvalidInput { name, reason }
}

fn orientation(code: &str) -> Orientation {
    Orientation::ALL.into_iter().find(|o| o.code() == code).unwrap()
}

/// The distance from `x > 0` to the next double up.
fn ulp(x: f64) -> f64 {
    f64::from_bits(x.to_bits() + 1) - x
}

fn hex(x: f64) -> Json {
    Json::Str(format!("{:016x}", x.to_bits()))
}

fn params_json(members: &[(&str, Json)]) -> Json {
    Json::Obj(members.iter().map(|(k, v)| ((*k).to_string(), v.clone())).collect())
}

fn ac1_members() -> Vec<(&'static str, Json)> {
    vec![
        ("coverage_factor", hex(2.0)),
        ("form_range", hex(0.6e-6)),
        ("orientation", hex(-2.0)),
        ("u_fit", hex(0.1e-6)),
        ("u_ref_expanded", hex(0.4e-6)),
    ]
}

// ------------------------------------------------------------------ AC-1

/// AC-1: U_ref = 0.4 um, k = 2, u_fit = 0.1 um, F = 0.6 um gives
/// u_r = sqrt(0.01 + 0.01 + 0.03) * 1e-6 m within 1 ulp. The fixture brackets the exact
/// decimal value between two adjacent doubles; both lie within one ulp of the result, so
/// the exact value does too.
#[test]
fn ac1_within_one_ulp_of_the_decimal_value() {
    let fx = fixture();
    let r = stylus_radius(&AC1).unwrap();
    let (lo, hi) = (fx.get("ac1_decimal_lo").f(), fx.get("ac1_decimal_hi").f());
    assert!(lo <= hi && f64::from_bits(lo.to_bits() + 1) >= hi);
    assert!(r - ulp(r) <= lo && hi <= r + ulp(r), "r = {r:e}, lo = {lo:e}, hi = {hi:e}");
    // And it is the value of the fixture's first case, bit for bit.
    assert_eq!(r.to_bits(), fx.get("cases").a()[0].get("u_r").bits());
}

// ------------------------------------------------------------------ the fixture cases

/// Every fixture case: the same refusal, or the same bits of `u_r` and of the sub-graph
/// node's output, and `u_r` within `REL_BOUND * u_r + ABS_FLOOR` of the exact value.
#[test]
fn fixture_cases_match_bits_errors_and_bound() {
    let fx = fixture();
    assert_eq!(fx.get("algorithm").s(), ALGORITHM_ID);
    assert_eq!(fx.get("abs_floor").f().to_bits(), ABS_FLOOR.to_bits());
    let cases = fx.get("cases").a();
    let (mut values, mut refusals) = (0usize, 0usize);
    for (i, c) in cases.iter().enumerate() {
        let q = qual(
            c.get("u_ref_expanded").f(),
            c.get("coverage_factor").f(),
            c.get("u_fit").f(),
            c.get("form_range").f(),
        );
        let p = StylusParams { qual: q, orientation: orientation(c.get("orientation").s()) };
        let dr = c.get("dr").f();
        let got = size_deviation(&p, dr);
        if let Some(e) = c.opt("error") {
            let Err(err) = got else { panic!("case {i}: expected a refusal") };
            assert_eq!(err.code(), e.get("code").s(), "case {i}");
            if let StylusError::InvalidInput { name, reason } = err {
                assert_eq!(name, e.get("name").s(), "case {i}");
                assert_eq!(reason.code(), e.get("reason").s(), "case {i}");
            } else {
                assert!(e.opt("name").is_none(), "case {i}");
            }
            refusals += 1;
            continue;
        }
        let size = got.unwrap_or_else(|e| panic!("case {i}: {e}"));
        assert_eq!(size.to_bits(), c.get("size").bits(), "case {i}: size");
        let u_r = stylus_radius(&q).unwrap();
        assert_eq!(u_r.to_bits(), c.get("u_r").bits(), "case {i}: u_r");
        let (lo, hi) = (c.get("exact_lo").f(), c.get("exact_hi").f());
        let bound = REL_BOUND * hi + ABS_FLOOR;
        assert!(u_r - hi <= bound && lo - u_r <= bound, "case {i}: outside the bound");
        values += 1;
    }
    assert_eq!(values + refusals, fx.get("count").s().parse::<usize>().unwrap());
    assert_eq!(values, fx.get("count_ok").s().parse::<usize>().unwrap());
    assert_eq!((values, refusals), (226, 18));
}

#[test]
fn bound_constants() {
    assert_eq!(ABS_FLOOR.to_bits(), 4, "2^-1072 is four times the smallest subnormal");
    assert_eq!(REL_BOUND.to_bits(), (4.0001 / 9_007_199_254_740_992.0_f64).to_bits(), "4.0001 * 2^-53");
}

// ------------------------------------------------------------------ rules and refusals

/// Rule 1, in the pinned order: the first failing input wins.
#[test]
fn input_refusals_in_pinned_order() {
    let nan = f64::NAN;
    let inf = f64::INFINITY;
    let cases = [
        (qual(nan, 0.0, -1.0, -1.0), bad("u_ref_expanded", InputReason::NotFinite)),
        (qual(-inf, 2.0, 0.0, 0.0), bad("u_ref_expanded", InputReason::NotFinite)),
        (qual(0.0, nan, 0.0, 0.0), bad("u_ref_expanded", InputReason::NotPositive)),
        (qual(-0.0, 2.0, 0.0, 0.0), bad("u_ref_expanded", InputReason::NotPositive)),
        (qual(-1e-6, 2.0, 0.0, 0.0), bad("u_ref_expanded", InputReason::NotPositive)),
        (qual(1e-6, inf, nan, nan), bad("coverage_factor", InputReason::NotFinite)),
        (qual(1e-6, 0.0, nan, nan), bad("coverage_factor", InputReason::NotPositive)),
        (qual(1e-6, -0.0, 0.0, 0.0), bad("coverage_factor", InputReason::NotPositive)),
        (qual(1e-6, -2.0, 0.0, 0.0), bad("coverage_factor", InputReason::NotPositive)),
        (qual(1e-6, 2.0, nan, -1.0), bad("u_fit", InputReason::NotFinite)),
        (qual(1e-6, 2.0, -5e-324, nan), bad("u_fit", InputReason::Negative)),
        (qual(1e-6, 2.0, 0.0, inf), bad("form_range", InputReason::NotFinite)),
        (qual(1e-6, 2.0, 0.0, -1e-9), bad("form_range", InputReason::Negative)),
    ];
    for (q, want) in cases {
        assert_eq!(stylus_radius(&q), Err(want), "{q:?}");
    }
    // -0.0 is zero for u_fit and F.
    assert_eq!(stylus_radius(&qual(1e-6, 2.0, -0.0, -0.0)), stylus_radius(&qual(1e-6, 2.0, 0.0, 0.0)));
}

/// Rule 5: a result that rounds to zero is refused, never returned as a zero uncertainty.
#[test]
fn underflow_is_refused() {
    // 2^-1074 / 2 is a tie between 0 and 2^-1074 and rounds to even, zero.
    assert_eq!(stylus_radius(&qual(5e-324, 1.0, 0.0, 0.0)), Err(bad("u_r", InputReason::Underflow)));
    // F / sqrt(12) underflows the same way: 5e-324 / 3.46 rounds to zero.
    assert_eq!(stylus_radius(&qual(5e-324, 1.0, 0.0, 5e-324)), Err(bad("u_r", InputReason::Underflow)));
    // With any u_fit or F the result is not zero.
    assert_eq!(stylus_radius(&qual(5e-324, 1.0, 5e-324, 0.0)), Ok(5e-324));
}

/// Rule 2: an `a` above f64::MAX is `numeric`, from this operator; a result above it is
/// `numeric` from the reduction.
#[test]
fn overflow_is_numeric() {
    assert_eq!(
        stylus_radius(&qual(1e300, 1e-10, 0.0, 0.0)),
        Err(StylusError::Numeric(NumError::Infinite { op: "unc.contrib.stylus_radius", index: None }))
    );
    let e = stylus_radius(&qual(f64::MAX, 0.5, f64::MAX, 0.0)).unwrap_err();
    assert_eq!(e.code(), "numeric");
    assert!(matches!(e, StylusError::Numeric(NumError::Infinite { op: "red.norm2", .. })), "{e:?}");
    // The slope refuses parameters the operator cannot apply; the output overflows on its own.
    let max_radius =
        StylusParams { qual: qual(f64::MAX, 0.5, f64::MAX, 0.0), orientation: Orientation::ExternalRadius };
    assert_eq!(size_slope(&max_radius).unwrap_err().code(), "numeric");
    let p = StylusParams { qual: AC1, orientation: Orientation::ExternalDiameter };
    assert_eq!(size_deviation(&p, f64::MAX).unwrap_err().code(), "numeric");
    let p = StylusParams { qual: AC1, orientation: Orientation::InternalRadius };
    assert_eq!(size_deviation(&p, f64::MAX), Ok(-f64::MAX));
}

/// The slope is exactly `s`; the output is `s * dr`, `dr` is checked first, then the
/// parameters, and `-0.0` is written as `+0.0`.
#[test]
fn size_deviation_rules() {
    for o in Orientation::ALL {
        let p = StylusParams { qual: AC1, orientation: o };
        assert_eq!(size_slope(&p).unwrap().to_bits(), o.sensitivity().to_bits());
    }
    let p = StylusParams { qual: AC1, orientation: Orientation::InternalDiameter };
    assert_eq!(size_slope(&p), Ok(-2.0));
    assert_eq!(size_deviation(&p, 0.5e-6), Ok(-1e-6));
    assert_eq!(size_deviation(&p, 5e-324), Ok(-1e-323));
    assert_eq!(size_deviation(&p, -0.0).unwrap().to_bits(), 0);
    assert_eq!(size_deviation(&p, 0.0).unwrap().to_bits(), 0);
    let invalid = StylusParams { qual: qual(f64::NAN, 2.0, 0.0, 0.0), orientation: Orientation::InternalDiameter };
    assert_eq!(size_slope(&invalid), Err(bad("u_ref_expanded", InputReason::NotFinite)));
    assert_eq!(size_deviation(&invalid, f64::NAN), Err(bad("r", InputReason::NotFinite)));
    assert_eq!(size_deviation(&invalid, f64::INFINITY), Err(bad("r", InputReason::NotFinite)));
    assert_eq!(size_deviation(&invalid, 1.0), Err(bad("u_ref_expanded", InputReason::NotFinite)));
}

// ------------------------------------------------------------------ AC-2 (kernel side)

/// REQ-002: +2 external diameter, -2 internal diameter, +1 external radius, -1 internal
/// radius; only those four values spell an orientation.
#[test]
fn orientations_and_sensitivities() {
    let want = [
        (Orientation::ExternalDiameter, "external_diameter", 2.0),
        (Orientation::InternalDiameter, "internal_diameter", -2.0),
        (Orientation::ExternalRadius, "external_radius", 1.0),
        (Orientation::InternalRadius, "internal_radius", -1.0),
    ];
    assert_eq!(Orientation::ALL.len(), want.len());
    for (o, code, s) in want {
        assert_eq!(o.code(), code);
        assert_eq!(o.sensitivity().to_bits(), f64::to_bits(s));
        assert_eq!(Orientation::from_sensitivity(s), Ok(o));
    }
    for v in [0.0, -0.0, 0.5, 3.0, -1.5, 2.0 + f64::EPSILON * 2.0, f64::NAN, f64::INFINITY] {
        assert_eq!(Orientation::from_sensitivity(v), Err(bad("orientation", InputReason::NotAnOrientation)), "{v}");
    }
}

// ------------------------------------------------------------------ parameter objects

#[test]
fn params_round_trip_through_canonical_bytes() {
    for o in Orientation::ALL {
        let p = StylusParams { qual: AC1, orientation: o };
        let bytes = p.canonical_bytes().unwrap();
        assert_eq!(StylusParams::from_canonical(&bytes), Ok(p));
        let text = String::from_utf8(bytes).unwrap();
        // Keys in canonical order, every value 16 lowercase hex digits.
        let keys: Vec<&str> = text.split('"').skip(1).step_by(4).collect();
        assert_eq!(keys, PARAM_KEYS);
    }
    // -0.0 is written as +0.0.
    let p = StylusParams { qual: qual(1e-6, 2.0, -0.0, 0.0), orientation: Orientation::ExternalRadius };
    let text = String::from_utf8(p.canonical_bytes().unwrap()).unwrap();
    assert!(text.contains("\"u_fit\":\"0000000000000000\""), "{text}");
    // A non-finite value cannot be written.
    let p = StylusParams { qual: qual(f64::NAN, 2.0, 0.0, 0.0), orientation: Orientation::ExternalRadius };
    assert_eq!(p.to_json(), Err(bad("u_ref_expanded", InputReason::NotFinite)));
    assert_eq!(p.canonical_bytes(), Err(bad("u_ref_expanded", InputReason::NotFinite)));
}

#[test]
fn params_refusals() {
    let ok = params_json(&ac1_members());
    assert!(StylusParams::from_json(&ok).is_ok());
    // Not an object.
    assert_eq!(StylusParams::from_json(&Json::Arr(vec![])), Err(bad("params", InputReason::NotObject)));
    assert_eq!(StylusParams::from_json(&Json::Str("x".into())), Err(bad("params", InputReason::NotObject)));
    // A missing key, whichever it is.
    for skip in 0..PARAM_KEYS.len() {
        let mut m = ac1_members();
        m.remove(skip);
        assert_eq!(StylusParams::from_json(&params_json(&m)), Err(bad("params", InputReason::MissingKey)));
    }
    // An unknown key, including a near miss.
    for key in ["k", "u_ref", "Orientation", "tip_radius"] {
        let mut m = ac1_members();
        m.push((key, hex(1.0)));
        assert_eq!(StylusParams::from_json(&params_json(&m)), Err(bad("params", InputReason::UnknownKey)), "{key}");
    }
    // A duplicate key (the JSON reader refuses it in bytes; an in-memory object is checked too).
    let mut m = ac1_members();
    m.push(("u_fit", hex(0.1e-6)));
    assert_eq!(StylusParams::from_json(&params_json(&m)), Err(bad("params", InputReason::DuplicateKey)));
    // Values that are not the canonical spelling of a finite double.
    let bad_values = [
        Json::Str("3FF0000000000000".into()),
        Json::Str("3ff000000000000".into()),
        Json::Str("3ff00000000000000".into()),
        Json::Str("3ff000000000000g".into()),
        Json::Str("+ff0000000000000".into()),
        Json::Str("7ff8000000000000".into()),
        Json::Str("7ff0000000000000".into()),
        Json::Str("fff0000000000000".into()),
        Json::Str("8000000000000000".into()),
        Json::Str(String::new()),
        Json::Arr(vec![]),
        Json::Obj(vec![]),
    ];
    for v in bad_values {
        let mut m = ac1_members();
        m[3] = ("u_fit", v.clone());
        assert_eq!(StylusParams::from_json(&params_json(&m)), Err(bad("u_fit", InputReason::NotCanonicalF64)), "{v:?}");
    }
    // An orientation outside the four sensitivities.
    let mut m = ac1_members();
    m[2] = ("orientation", hex(0.5));
    assert_eq!(StylusParams::from_json(&params_json(&m)), Err(bad("orientation", InputReason::NotAnOrientation)));
    // Values are only spelled here: a zero U_ref is read, and refused by the operator.
    let mut m = ac1_members();
    m[4] = ("u_ref_expanded", hex(0.0));
    let p = StylusParams::from_json(&params_json(&m)).unwrap();
    assert_eq!(size_deviation(&p, 1.0), Err(bad("u_ref_expanded", InputReason::NotPositive)));
}

#[test]
fn params_bytes_outside_the_kernel_subset_are_not_json() {
    let good = StylusParams { qual: AC1, orientation: Orientation::ExternalRadius }.canonical_bytes().unwrap();
    let mut bom = vec![0xef, 0xbb, 0xbf];
    bom.extend_from_slice(&good);
    let mut ctrl = good;
    ctrl.insert(1, 0x07);
    let dup = br#"{"coverage_factor":"4000000000000000","coverage_factor":"4000000000000000"}"#.to_vec();
    for bytes in
        [bom, ctrl, dup, b"".to_vec(), b"{".to_vec(), b"{\"a\":1}".to_vec(), b"{\"u_fit\":\"\\u0030\"}".to_vec()]
    {
        assert_eq!(StylusParams::from_canonical(&bytes), Err(bad("params", InputReason::NotJson)), "{bytes:?}");
    }
}

// ------------------------------------------------------------------ errors

#[test]
fn error_codes_and_display() {
    assert_eq!(bad("u_fit", InputReason::Negative).code(), "invalid_input");
    assert_eq!(bad("u_fit", InputReason::Negative).to_string(), "invalid_input{u_fit: negative}");
    let n = StylusError::Numeric(NumError::Infinite { op: "red.norm2", index: None });
    assert_eq!(n.code(), "numeric");
    assert_eq!(n.to_string(), "numeric: red.norm2: infinite value");
    for (r, code) in [
        (InputReason::NotFinite, "not_finite"),
        (InputReason::Negative, "negative"),
        (InputReason::NotPositive, "not_positive"),
        (InputReason::Underflow, "underflow"),
        (InputReason::NotAnOrientation, "not_an_orientation"),
        (InputReason::NotJson, "not_json"),
        (InputReason::NotObject, "not_object"),
        (InputReason::MissingKey, "missing_key"),
        (InputReason::UnknownKey, "unknown_key"),
        (InputReason::DuplicateKey, "duplicate_key"),
        (InputReason::NotCanonicalF64, "not_canonical_f64"),
        (InputReason::InputCount, "input_count"),
        (InputReason::Unit, "unit"),
    ] {
        assert_eq!(r.code(), code);
    }
}

// ------------------------------------------------------------------ tangent provider

fn dr(value: f64) -> ScalarView {
    ScalarView { value, unit: UnitCode::Metre }
}

/// The provider's Jacobian is `[[s]]` exactly and passes the central-difference harness of
/// UNC.PROP.LPU.TAN at its four sample points.
#[test]
fn tangent_provider() {
    let provider = StylusTangent::new().unwrap();
    assert_eq!(provider.alg_id().to_string(), ALGORITHM_ID);
    let eval = |params: &[u8], x: &[f64]| -> Result<Vec<f64>, String> {
        let p = StylusParams::from_canonical(params).map_err(|e| e.to_string())?;
        let [v] = x else { return Err("arity".into()) };
        size_deviation(&p, *v).map(|v| vec![v]).map_err(|e| e.to_string())
    };
    let report = check_provider(&provider, &eval).unwrap();
    assert_eq!((report.points, report.entries), (4, 4));

    let mut table = TangentTable::new();
    table.register(Box::new(StylusTangent::new().unwrap())).unwrap();
    let id = fid_kci::AlgorithmId::parse(ALGORITHM_ID).unwrap();
    for o in Orientation::ALL {
        let params = StylusParams { qual: AC1, orientation: o }.canonical_bytes().unwrap();
        let out = table.jacobian(&id, &params, &[dr(-1.25e-6)], 1).unwrap();
        assert_eq!(out.jac.get(0, 0).unwrap().to_bits(), o.sensitivity().to_bits());
        assert!(out.kinks.is_empty());
    }
}

#[test]
fn tangent_provider_refusals() {
    let provider = StylusTangent::new().unwrap();
    let params = StylusParams { qual: AC1, orientation: Orientation::InternalDiameter }.canonical_bytes().unwrap();
    let e = provider.jacobian(b"[]", &[dr(0.0)]).unwrap_err();
    assert_eq!((e.code, e.detail.as_str()), ("invalid_input", "invalid_input{params: not_object}"));
    let e = provider.jacobian(&params, &[]).unwrap_err();
    assert_eq!(e.detail, "invalid_input{r: input_count}");
    let e = provider.jacobian(&params, &[dr(0.0), dr(0.0)]).unwrap_err();
    assert_eq!(e.detail, "invalid_input{r: input_count}");
    let e = provider.jacobian(&params, &[ScalarView { value: 0.0, unit: UnitCode::One }]).unwrap_err();
    assert_eq!(e.detail, "invalid_input{r: unit}");
    let e = provider.jacobian(&params, &[dr(f64::NAN)]).unwrap_err();
    assert_eq!(e.detail, "invalid_input{r: not_finite}");
    let overflow =
        StylusParams { qual: qual(f64::MAX, 0.5, f64::MAX, 0.0), orientation: Orientation::InternalDiameter };
    let e = provider.jacobian(&overflow.canonical_bytes().unwrap(), &[dr(0.0)]).unwrap_err();
    assert_eq!(e.code, "numeric");
    // Through the table, a provider failure is passed through typed.
    let mut table = TangentTable::new();
    table.register(Box::new(StylusTangent::new().unwrap())).unwrap();
    let id = fid_kci::AlgorithmId::parse(ALGORITHM_ID).unwrap();
    let err = table.jacobian(&id, b"{}", &[dr(0.0)], 1).unwrap_err();
    assert_eq!(err.code(), "tangent_provider_error");
    assert!(
        matches!(err, TanError::Provider { ref error, .. } if error.detail == "invalid_input{params: missing_key}")
    );
}

// ------------------------------------------------------------------ spec card

/// The spec card parses (KRN.MAN.CARD schema and standards-text check) and matches the ID.
#[test]
fn spec_card() {
    let card = fid_kci::parse_card(include_str!("../cards/unc.contrib.stylus_radius@1.0.0.toml")).unwrap();
    let id = fid_kci::AlgorithmId::parse(ALGORITHM_ID).unwrap();
    let report = fid_kci::check(&[id], std::slice::from_ref(&card.id));
    assert!(report.is_clean(), "{report:?}");
    assert_eq!(card.determinism, "D0");
    // The sub-graph node takes one input blob, z; the signature binding stops compiling if
    // that changes.
    let _: fn(&StylusParams, f64) -> Result<f64, StylusError> = size_deviation;
    assert_eq!(card.input_arity, fid_kci::InputArity::exactly(1));
}
