//! Acceptance criteria of spec node UNC.INST.PORT.OPT (AC-1 .. AC-4) plus the rule checks of
//! `fid_kunc::inst::opt`.
//!
//! Expected values come from the independent Python reference
//! `fixtures/unc/inst/port/make_opt_cases.py` (a 50-digit decimal reference of the spec's
//! formula that knows nothing about the evaluation order, a bit model of the documented
//! order, and exact rational labels of the incidence limit and the discriminant), never
//! from this crate, or are hand-labelled from the rules in the module documentation (the
//! refusal cases). The bit comparison runs on x86-64, ARM64 and wasm32 in CI.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fid_kunc::inst::opt::{
    opt_cov, OptCov, OptParams, ALGORITHM_ID, ANISOTROPY_MIN, EXACT_ACC_BITS, INCIDENCE_TOL_ABS, INCIDENCE_TOL_REL,
    INC_MAX_LIMIT, INC_POWER_MAX, REL_FROBENIUS_BOUND, SIGMA_MIN, THETA_VALIDATED,
};
use fid_kunc::inst::{Cov3, InstError, ModelRange, RangeAxis, ValueReason};
use fid_num::NumError;

const FIX: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../fixtures/unc/inst/port/");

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
    fn vec3(&self) -> [f64; 3] {
        let v: Vec<f64> = self.a().iter().map(J::f).collect();
        [v[0], v[1], v[2]]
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
    value(b, &mut i)
}

fn fixture() -> J {
    let bytes = std::fs::read(format!("{FIX}opt_cases.json")).unwrap();
    assert!(!bytes.contains(&b'\r'), "opt_cases.json must have LF line endings");
    let doc = parse_json(&bytes);
    assert_eq!(doc.get("algorithm").s(), ALGORITHM_ID);
    assert_eq!(doc.get("seed").s(), "0x4f5054");
    doc
}

fn params_of(case: &J) -> OptParams {
    let p = case.get("params");
    OptParams {
        beam_c0: p.get("beam_c0").f(),
        beam_c1: p.get("beam_c1").f(),
        beam_c2: p.get("beam_c2").f(),
        inc_power: p.get("inc_power").f(),
        inc_max: p.get("inc_max").f(),
        lat_c0: p.get("lat_c0").f(),
        lat_c1: p.get("lat_c1").f(),
    }
}

fn call(case: &J) -> Result<OptCov, InstError> {
    opt_cov(
        &params_of(case),
        case.get("p").vec3(),
        case.get("origin").vec3(),
        case.get("b").vec3(),
        case.get("n").vec3(),
    )
}

fn run(case: &J) -> OptCov {
    let name = case.get("name").s();
    call(case).unwrap_or_else(|e| panic!("{name}: {e}"))
}

/// Relative Frobenius distance of `cov` from the 50-digit reference (each entry rounded once
/// to the nearest double by `str::parse`, which adds at most half an ulp per entry). Both are
/// divided by the largest reference entry first, so tiny covariances do not underflow.
fn rel_frobenius(cov: &Cov3, reference: &[J]) -> f64 {
    let rows = cov.rows();
    let want: Vec<f64> = reference.iter().map(|r| r.s().parse().unwrap()).collect();
    let scale = want.iter().fold(0.0_f64, |m, w| if w.abs() > m { w.abs() } else { m });
    assert!(scale > 0.0);
    let mut num = 0.0_f64;
    let mut den = 0.0_f64;
    for (k, w) in want.iter().enumerate() {
        let (got, w) = (rows[k / 3][k % 3] / scale, w / scale);
        num += (got - w) * (got - w);
        den += w * w;
    }
    assert!(den > 0.0);
    (num / den).sqrt()
}

const FLAG_CODES: [&str; 7] = [
    "incidence_near_limit",
    "incidence_outside_validated",
    "beam_slope_negative",
    "singular",
    "anisotropy_extreme",
    "zero_covariance",
    "scale_below_validated",
];

/// Every check of one accepted fixture case: predicted bits, labels, and accuracy (AC-1) when
/// no flag is set. Returns whether the accuracy was checked.
fn check_case(case: &J) -> bool {
    let name = case.get("name").s();
    let out = run(case);
    let want_bits: Vec<u64> = case.get("cov_bits").a().iter().map(J::bits).collect();
    assert_eq!(out.cov().to_bits().to_vec(), want_bits, "{name}: bits");
    let scalars = [
        ("range", out.range()),
        ("incidence", out.incidence()),
        ("cos_incidence", out.cos_incidence()),
        ("incidence_factor", out.incidence_factor()),
        ("sigma_beam", out.sigma_beam()),
        ("sigma_lat", out.sigma_lat()),
    ];
    for (key, got) in scalars {
        assert_eq!(got.to_bits(), case.get(key).bits(), "{name}: {key}");
    }
    let beam: Vec<u64> = case.get("beam").a().iter().map(J::bits).collect();
    assert_eq!(out.beam().map(f64::to_bits).to_vec(), beam, "{name}: beam");
    let flags: Vec<&str> = case.get("flags").a().iter().map(J::s).collect();
    assert_eq!(out.flags().codes(), flags, "{name}: flags");
    assert!(flags.iter().all(|f| FLAG_CODES.contains(f)), "{name}");
    assert_eq!(out.flags().is_validated(), flags.is_empty(), "{name}");
    // Exact symmetry and +0 (never -0) everywhere.
    let rows = out.cov().rows();
    for (i, row) in rows.iter().enumerate() {
        for (l, v) in row.iter().enumerate() {
            assert_eq!(v.to_bits(), rows[l][i].to_bits(), "{name}: symmetry");
            assert!(v.to_bits() != (-0.0_f64).to_bits(), "{name}: -0");
        }
    }
    if !flags.is_empty() {
        return false;
    }
    let e = rel_frobenius(out.cov(), case.get("cov_ref").a());
    assert!(e <= 1e-14, "{name}: relative Frobenius error {e:e}");
    assert!(e <= REL_FROBENIUS_BOUND + 2e-16, "{name}: relative Frobenius error {e:e} above the stated bound");
    true
}

fn flag_count(cases: &[J], code: &str) -> usize {
    cases.iter().filter(|c| c.opt("flags").is_some_and(|f| f.a().iter().any(|x| x.s() == code))).count()
}

fn by_name<'a>(cases: &'a [J], name: &str) -> &'a J {
    cases.iter().find(|c| c.get("name").s() == name).unwrap_or_else(|| panic!("no case {name}"))
}

// ------------------------------------------------------------------ AC-1

/// AC-1: 150 seeded cases (seed 0x4F5054), each within 1e-14 relative Frobenius norm of the
/// 50-digit reference, and every value equal to the bits of the Python model of the
/// documented order.
#[test]
fn ac1_seeded_cases() {
    let doc = fixture();
    let cases = doc.get("cases").a();
    assert_eq!(cases.len(), 150);
    let mut checked = 0;
    for case in cases {
        assert!(check_case(case), "{}: a seeded case carries a flag", case.get("name").s());
        checked += 1;
    }
    assert_eq!(checked, 150);
    // The draw covers the four power paths (0, 1, 2 and exp-ln) and non-unit directions.
    let powers: Vec<f64> = cases.iter().map(|c| params_of(c).inc_power).collect();
    for p in [0.0, 1.0, 2.0] {
        assert!(powers.contains(&p), "inc_power {p}");
    }
    assert!(powers.iter().any(|p| *p != 0.0 && *p != 1.0 && *p != 2.0));
    assert!(cases.iter().any(|c| params_of(c).beam_c2 == 0.0));
}

/// Boundary and flagged cases: bits and flags everywhere, accuracy where no flag is set.
#[test]
fn edges_and_flags() {
    let doc = fixture();
    let edges = doc.get("edges").a();
    assert_eq!(edges.len(), 40);
    let mut checked = 0;
    for case in edges {
        if check_case(case) {
            checked += 1;
        }
    }
    // 17 edges carry at least one flag.
    assert_eq!(checked, 23);
    assert_eq!(flag_count(edges, "beam_slope_negative"), 2);
    assert_eq!(flag_count(edges, "singular"), 5);
    assert_eq!(flag_count(edges, "anisotropy_extreme"), 8);
    assert_eq!(flag_count(edges, "zero_covariance"), 3);
    assert_eq!(flag_count(edges, "scale_below_validated"), 4);
    assert_eq!(flag_count(edges, "incidence_outside_validated"), 4);
    assert_eq!(flag_count(edges, "incidence_near_limit"), 1);
    // Review of #693: a zero sigma is flagged singular, never validated.
    for name in ["lat-zero", "beam-zero"] {
        let out = run(by_name(edges, name));
        assert_eq!(out.flags().codes(), ["singular", "anisotropy_extreme"], "{name}");
        assert!(out.flags().singular() && !out.flags().is_validated(), "{name}");
    }
    // The exact anisotropy threshold: the double nearest 1e-6 lies below 10^-6.
    assert!(run(by_name(edges, "anisotropy-double-1e-6")).flags().anisotropy_extreme());
    assert!(run(by_name(edges, "anisotropy-above-1e-6")).flags().is_validated());
    assert!(run(by_name(edges, "lat-dominant")).flags().is_validated());
    // The double root at r = 4: the numerator is exactly zero, so sigma_b is +0.
    assert_eq!(run(by_name(edges, "c1-double-root")).sigma_beam().to_bits(), 0);
    // Scaling b by a power of two changes no bit.
    let one = run(by_name(edges, "power-one"));
    for name in ["b-scaled-up", "b-scaled-down"] {
        let s = run(by_name(edges, name));
        assert_eq!(s.cov().to_bits(), one.cov().to_bits(), "{name}");
        assert_eq!(s.beam(), one.beam(), "{name}");
    }
    // An exact zero incidence at inc_max = 0 is not a tie.
    let z = run(by_name(edges, "theta-zero-inc-max-zero"));
    assert_eq!((z.incidence().to_bits(), z.cos_incidence()), (0, 1.0));
    assert!(z.flags().is_validated());
    // The exact rounding ties (module rule 9): 3.5 and 6.5 units of 2^-1074 round to even.
    let t = run(by_name(edges, "subnormal-ties"));
    assert_eq!((t.sigma_lat().to_bits(), t.sigma_beam().to_bits()), (4, 6));
    assert_eq!(run(by_name(edges, "poly-tie-down")).sigma_beam(), 2.0_f64.powi(-10));
    assert_eq!(run(by_name(edges, "poly-tie-up")).sigma_beam(), 2.0_f64.powi(-10) + 2.0_f64.powi(-61));
}

// ------------------------------------------------------------------ AC-2

/// AC-2: with theta = 0 (b exactly antiparallel to n) the incidence is +0, cos and the factor
/// are exactly 1 and sigma_b is the polynomial at the returned range within 1 ulp (the
/// oracle also checks the exact range cases against the exact polynomial).
#[test]
fn ac2_theta_zero() {
    let doc = fixture();
    let cases = doc.get("theta_zero").a();
    assert_eq!(cases.len(), 8);
    let mut exact = 0;
    for case in cases {
        let name = case.get("name").s();
        assert!(check_case(case), "{name}");
        let out = run(case);
        assert_eq!(out.incidence().to_bits(), 0, "{name}");
        assert_eq!((out.cos_incidence(), out.incidence_factor()), (1.0, 1.0), "{name}");
        let poly: f64 = case.get("poly_at_range").s().parse().unwrap();
        let ulps = out.sigma_beam().to_bits().abs_diff(poly.to_bits());
        assert!(ulps <= 1, "{name}: {ulps} ulp from the polynomial");
        if case.get("exact_range").s() == "yes" {
            exact += 1;
        }
    }
    assert_eq!(exact, 5);
    // The same with every power: the factor is 1, so the bits do not depend on inc_power.
    let at = |power: f64| {
        let q = OptParams { inc_power: power, ..base() };
        opt_cov(&q, [3.0, 4.0, 12.0], [0.0; 3], [3.0, 4.0, 12.0], [-3.0, -4.0, -12.0]).unwrap()
    };
    let first = at(0.0);
    assert_eq!(first.range(), 13.0);
    for power in [0.3, 1.0, 1.7, 2.0] {
        let out = at(power);
        assert_eq!(out.incidence_factor(), 1.0);
        assert_eq!(out.sigma_beam().to_bits(), first.sigma_beam().to_bits(), "{power}");
        assert_eq!(out.cov().to_bits(), first.cov().to_bits(), "{power}");
    }
}

// ------------------------------------------------------------------ AC-3 and the incidence limit

fn base() -> OptParams {
    OptParams { beam_c0: 5e-4, beam_c1: 1e-4, beam_c2: 2e-6, inc_power: 1.0, inc_max: 1.3, lat_c0: 2e-4, lat_c1: 3e-5 }
}

const P: [f64; 3] = [0.4, -1.1, 3.7];
const O: [f64; 3] = [0.1, 0.2, -0.3];
const B: [f64; 3] = [0.3, -1.3, 4.0];
const N: [f64; 3] = [-0.2, 0.9, -0.6];
const Z: [f64; 3] = [0.0, 0.0, 1.0];

fn out_of_range(e: InstError) -> ModelRange {
    match e {
        InstError::OutOfModelRange(m) => m,
        other => panic!("expected out_of_model_range, got {other:?}"),
    }
}

/// AC-3: inc_max = 1.2 rad and theta = 1.25 rad is `out_of_model_range{incidence, 1.2}`
/// with no covariance.
#[test]
fn ac3_out_of_model_range() {
    let n = [fid_num::f::sin(1.25).unwrap(), 0.0, -fid_num::f::cos(1.25).unwrap()];
    let e = opt_cov(&OptParams { inc_max: 1.2, ..base() }, P, O, Z, n).unwrap_err();
    assert_eq!(e.code(), "out_of_model_range");
    assert!(e.to_string().starts_with("out_of_model_range{incidence, 1.2}"), "{e}");
    let m = out_of_range(e);
    assert_eq!((m.axis(), m.axis().code(), m.bound()), (RangeAxis::Incidence, "incidence", 1.2));
    assert!((m.value() - 1.25).abs() <= 1e-15, "{}", m.value());
    assert!(!m.near_limit());
    // The same point is accepted under inc_max = 1.25 + 1e-9, outside the validated domain.
    let ok = opt_cov(&OptParams { inc_max: 1.25 + 1e-9, ..base() }, P, O, Z, n).unwrap();
    assert_eq!(ok.flags().codes(), ["incidence_outside_validated"]);
}

/// Module rule 7 against the oracle: 70 points on and around theta = inc_max for five limits
/// (including `FRAC_PI_2`) and the exact refusals (perpendicular, back-facing, along the
/// beam), each labelled by the bit model; the oracle checked that the exact label differs
/// only where `near_limit` is reported.
#[test]
fn incidence_limit_cases() {
    let doc = fixture();
    let cases = doc.get("incidence_cases").a();
    assert_eq!(cases.len(), 70);
    let (mut acc, mut refd, mut near) = (0, 0, 0);
    for case in cases {
        let name = case.get("name").s();
        match case.get("expect").s() {
            "accepted" => {
                check_case(case);
                acc += 1;
                near += usize::from(run(case).flags().incidence_near_limit());
            }
            "refused" => {
                let m = out_of_range(call(case).unwrap_err());
                assert_eq!(m.bound().to_bits(), params_of(case).inc_max.to_bits(), "{name}");
                assert_eq!(m.value().to_bits(), case.get("incidence").bits(), "{name}");
                assert_eq!(m.near_limit(), case.get("near_limit").s() == "yes", "{name}");
                refd += 1;
                near += usize::from(m.near_limit());
            }
            other => panic!("{name}: {other}"),
        }
    }
    assert_eq!((acc, refd), (42, 28));
    assert!(near > 0);
    let ac3 = by_name(cases, "ac3");
    assert_eq!(params_of(ac3).inc_max, 1.2);
    // The exact refusals are never near the limit.
    for name in ["perpendicular", "back-facing", "along-beam", "inc-max-zero"] {
        assert!(!out_of_range(call(by_name(cases, name)).unwrap_err()).near_limit(), "{name}");
    }
}

// ------------------------------------------------------------------ AC-4 and refusals

fn bad_param(name: &'static str, reason: ValueReason) -> InstError {
    InstError::InvalidParameter { name, reason }
}

fn bad_dir(name: &'static str, reason: ValueReason) -> InstError {
    InstError::InvalidDirection { name, reason }
}

fn bad_obs(name: &'static str) -> InstError {
    InstError::InvalidObservation { name, reason: ValueReason::NotFinite }
}

/// AC-4: inc_power = 3 is `invalid_parameter`.
#[test]
fn ac4_error_path() {
    let e = opt_cov(&OptParams { inc_power: 3.0, ..base() }, P, O, B, N).unwrap_err();
    assert_eq!(e, bad_param("inc_power", ValueReason::OutOfRange));
    assert_eq!(e.code(), "invalid_parameter");
    assert_eq!(e.to_string(), "invalid_parameter{inc_power: out_of_range}");
}

/// Parameters, point, origin, beam, normal and the expected refusal.
type RefusalCase = (OptParams, [f64; 3], [f64; 3], [f64; 3], [f64; 3], InstError);

/// The signature of `opt_cov`.
type OptFn = fn(&OptParams, [f64; 3], [f64; 3], [f64; 3], [f64; 3]) -> Result<OptCov, InstError>;

fn next_up(x: f64) -> f64 {
    assert!(x > 0.0 && x.is_finite());
    f64::from_bits(x.to_bits() + 1)
}

/// Module rules 1 to 4 (hand-labelled): first failure in the documented order.
#[test]
fn refusals_in_order() {
    use ValueReason::{BelowMinimumNorm, Negative, NegativeInRange, NotFinite, OutOfRange};
    let nan = f64::NAN;
    let inf = f64::INFINITY;
    let q = base();
    let cases: [RefusalCase; 26] = [
        (OptParams { beam_c0: nan, ..q }, P, O, B, N, bad_param("beam_c0", NotFinite)),
        (OptParams { lat_c1: -inf, ..q }, P, O, B, N, bad_param("lat_c1", NotFinite)),
        // Every non-finite parameter is reported before any sign or range refusal.
        (OptParams { beam_c0: -1.0, lat_c1: nan, ..q }, P, O, B, N, bad_param("lat_c1", NotFinite)),
        (OptParams { inc_max: inf, inc_power: 5.0, ..q }, P, O, B, N, bad_param("inc_max", NotFinite)),
        (OptParams { beam_c0: -5e-324, ..q }, P, O, B, N, bad_param("beam_c0", Negative)),
        // beam_c1 < 0: refused with beam_c2 = 0, or with a positive root.
        (OptParams { beam_c1: -1e-9, beam_c2: 0.0, ..q }, P, O, B, N, bad_param("beam_c1", NegativeInRange)),
        (OptParams { beam_c1: -1e-3, ..q }, P, O, B, N, bad_param("beam_c1", NegativeInRange)),
        (OptParams { beam_c0: 0.0, beam_c1: -1e-9, ..q }, P, O, B, N, bad_param("beam_c1", NegativeInRange)),
        // beam_c1 < 0 with beam_c2 < 0: beam_c1 comes first.
        (OptParams { beam_c1: -1e-9, beam_c2: -1.0, ..q }, P, O, B, N, bad_param("beam_c1", NegativeInRange)),
        (OptParams { beam_c2: -1e-12, ..q }, P, O, B, N, bad_param("beam_c2", Negative)),
        (OptParams { inc_power: -5e-324, ..q }, P, O, B, N, bad_param("inc_power", OutOfRange)),
        (OptParams { inc_power: next_up(2.0), ..q }, P, O, B, N, bad_param("inc_power", OutOfRange)),
        (OptParams { inc_max: -1e-300, ..q }, P, O, B, N, bad_param("inc_max", Negative)),
        (OptParams { inc_max: next_up(INC_MAX_LIMIT), ..q }, P, O, B, N, bad_param("inc_max", OutOfRange)),
        (OptParams { inc_max: 2.0, ..q }, P, O, B, N, bad_param("inc_max", OutOfRange)),
        (OptParams { lat_c0: -1e-6, ..q }, P, O, B, N, bad_param("lat_c0", Negative)),
        (OptParams { lat_c1: -1e-6, ..q }, P, O, B, N, bad_param("lat_c1", Negative)),
        // Parameters before the observation, the observation before the directions.
        (OptParams { lat_c1: -1.0, ..q }, [nan; 3], O, [nan; 3], N, bad_param("lat_c1", Negative)),
        (q, [0.0, inf, nan], O, [nan; 3], N, bad_obs("p_y")),
        (q, P, [0.0, 0.0, -inf], [0.0; 3], N, bad_obs("origin_z")),
        (q, P, O, [0.0, nan, 0.0], [nan; 3], bad_dir("b_y", NotFinite)),
        (q, P, O, [0.0, -0.0, 0.0], [nan; 3], bad_dir("b", BelowMinimumNorm)),
        (q, P, O, B, [inf, 0.0, 0.0], bad_dir("n_x", NotFinite)),
        (q, P, O, B, [-0.0; 3], bad_dir("n", BelowMinimumNorm)),
        (q, P, O, B, [0.0, 0.0, nan], bad_dir("n_z", NotFinite)),
        (q, [nan, 0.0, 0.0], [inf; 3], B, N, bad_obs("p_x")),
    ];
    for (params, p, o, b, n, want) in cases {
        assert_eq!(opt_cov(&params, p, o, b, n).unwrap_err(), want, "{params:?} {p:?} {o:?} {b:?} {n:?}");
    }
    // The accepted edges of rule 2: -0.0 parameters, inc_power 0 and 2, inc_max 0 and the
    // largest double below pi/2, and the smallest non-zero direction.
    let edge = [
        OptParams { beam_c0: -0.0, lat_c0: -0.0, lat_c1: -0.0, ..q },
        OptParams { inc_power: -0.0, ..q },
        OptParams { inc_power: INC_POWER_MAX, ..q },
        OptParams { inc_max: INC_MAX_LIMIT, ..q },
    ];
    for params in edge {
        assert!(opt_cov(&params, P, O, B, N).is_ok(), "{params:?}");
    }
    assert!(opt_cov(&OptParams { inc_max: 0.0, ..q }, P, O, Z, [0.0, 0.0, -1.0]).is_ok());
    assert!(opt_cov(&q, P, O, [0.0, 5e-324, 0.0], [0.0, -1.0, 0.1]).is_ok());
    assert!(opt_cov(&q, P, O, B, [0.0, 0.0, -5e-324]).is_ok());
}

/// Module rule 2: `beam_c1 < 0` is accepted exactly when `beam_c2 > 0` and
/// `beam_c1² <= 4 beam_c0 beam_c2`, labelled by the oracle's exact rational comparison on
/// and around the double root (and on three exact dyadic double roots).
#[test]
fn discriminant_exact() {
    let doc = fixture();
    let cases = doc.get("disc_cases").a();
    assert_eq!(cases.len(), 66);
    let mut seen = [0_usize; 2];
    for case in cases {
        let q = OptParams {
            beam_c0: case.get("beam_c0").f(),
            beam_c1: case.get("beam_c1").f(),
            beam_c2: case.get("beam_c2").f(),
            ..base()
        };
        let got = opt_cov(&q, P, O, B, N);
        match case.get("expect").s() {
            "accepted" => {
                let out = got.unwrap_or_else(|e| panic!("{q:?}: {e}"));
                assert!(out.flags().beam_slope_negative() && !out.flags().is_validated());
                seen[0] += 1;
            }
            "refused" => {
                assert_eq!(got.unwrap_err(), bad_param("beam_c1", ValueReason::NegativeInRange), "{q:?}");
                seen[1] += 1;
            }
            other => panic!("{other}"),
        }
    }
    assert!(seen.iter().all(|n| *n > 0), "{seen:?}");
}

/// Overflows and underflows are `numeric`, never an infinite or NaN covariance.
#[test]
fn numeric_paths() {
    let numeric = |params: OptParams, p: [f64; 3], o: [f64; 3], b: [f64; 3], n: [f64; 3]| {
        let e = opt_cov(&params, p, o, b, n).unwrap_err();
        assert_eq!(e.code(), "numeric", "{e:?}");
        match e {
            InstError::Numeric(inner) => inner,
            other => panic!("{other:?}"),
        }
    };
    let q = base();
    let max = f64::MAX;
    // p - o overflows.
    let e = numeric(q, [max, 0.0, 0.0], [-max, 0.0, 0.0], B, N);
    assert!(matches!(e, NumError::Infinite { .. }), "{e:?}");
    // The range overflows (sqrt(3) * MAX).
    numeric(q, [max; 3], [0.0; 3], B, N);
    // The polynomial overflows (r² = 1e400), and sigma_l with it.
    numeric(OptParams { beam_c2: 1.0, ..q }, [1e200, 0.0, 0.0], [0.0; 3], B, N);
    numeric(OptParams { beam_c1: 0.0, beam_c2: 0.0, lat_c1: max, ..q }, [4.0, 0.0, 0.0], [0.0; 3], B, N);
    // cos(theta) underflows to zero at inc_max = FRAC_PI_2: x = 2^-1074, n_b n_n = 2.69.
    let at_limit = OptParams { inc_max: INC_MAX_LIMIT, ..q };
    let e = numeric(at_limit, P, O, Z, [1.9, 1.9, -5e-324]);
    assert!(matches!(e, NumError::Domain { detail: "cosine of the incidence underflows to zero", .. }), "{e:?}");
    // The incidence factor underflows: c = 1e-200, c² and c^1.9 are zero.
    let grazing = [1.0, 0.0, -1e-200];
    for power in [2.0, 1.9] {
        let e = numeric(OptParams { inc_power: power, ..at_limit }, P, O, Z, grazing);
        assert!(matches!(e, NumError::Domain { detail: "incidence factor underflows to zero", .. }), "{e:?}");
    }
    // sigma_b itself overflows (1e200 / 1e-200), or only its square in the covariance.
    numeric(OptParams { beam_c0: 1e200, ..at_limit }, P, O, Z, grazing);
    numeric(at_limit, P, O, Z, grazing);
    // A huge but finite range is fine with range-independent coefficients.
    let flat = OptParams { beam_c1: 0.0, beam_c2: 0.0, lat_c1: 0.0, ..q };
    let out = opt_cov(&flat, [1e300, 1e300, 1e300], [0.0; 3], B, N).unwrap();
    assert!(out.range() > 1e300 && out.flags().is_validated());
}

/// The flags and their bounds (module section on accuracy and flags), hand-labelled.
#[test]
fn flags_and_bounds() {
    let q = OptParams { beam_c1: 0.0, beam_c2: 0.0, lat_c1: 0.0, inc_power: 0.0, ..base() };
    let at = |s: f64| opt_cov(&OptParams { beam_c0: s, lat_c0: s, ..q }, P, O, B, N).unwrap();
    assert!(at(SIGMA_MIN).flags().is_validated());
    let below = at(SIGMA_MIN / 2.0);
    assert!(below.flags().scale_below_validated() && !below.flags().is_validated());
    assert_eq!(below.flags().codes(), ["scale_below_validated"]);
    // A subnormal non-zero range is flagged even with range-independent coefficients.
    let sub = opt_cov(&q, [f64::MIN_POSITIVE / 2.0, 0.0, 0.0], [0.0; 3], B, N).unwrap();
    assert!(sub.flags().scale_below_validated());
    assert!(opt_cov(&q, [f64::MIN_POSITIVE, 0.0, 0.0], [0.0; 3], B, N).unwrap().flags().is_validated());
    // The validated incidence ends at THETA_VALIDATED.
    let tilted = |theta: f64| [fid_num::f::sin(theta).unwrap(), 0.0, -fid_num::f::cos(theta).unwrap()];
    let wide = OptParams { inc_max: 1.56, ..base() };
    let inside = opt_cov(&wide, P, O, Z, tilted(0.99)).unwrap();
    assert!(inside.flags().is_validated() && inside.incidence() <= THETA_VALIDATED);
    let outside = opt_cov(&wide, P, O, Z, tilted(1.01)).unwrap();
    assert!(outside.flags().incidence_outside_validated() && !outside.flags().is_validated());
    // The near-limit tolerance: inside it on both sides, flagged; outside it, not.
    let m = OptParams { inc_max: 1.0, ..base() };
    let theta = opt_cov(&OptParams { inc_max: 1.1, ..m }, P, O, Z, tilted(0.9)).unwrap().incidence();
    let tol = INCIDENCE_TOL_ABS + INCIDENCE_TOL_REL * theta;
    let just_above = opt_cov(&OptParams { inc_max: theta, ..m }, P, O, Z, tilted(0.9)).unwrap();
    assert!(just_above.flags().incidence_near_limit() && !just_above.flags().is_validated());
    assert_eq!(just_above.flags().codes(), ["incidence_near_limit"]);
    let refused = opt_cov(&OptParams { inc_max: theta - tol / 2.0, ..m }, P, O, Z, tilted(0.9)).unwrap_err();
    assert!(out_of_range(refused).near_limit());
    let far = opt_cov(&OptParams { inc_max: theta - 4.0 * tol, ..m }, P, O, Z, tilted(0.9)).unwrap_err();
    assert!(!out_of_range(far).near_limit());
    assert!(opt_cov(&OptParams { inc_max: theta + 4.0 * tol, ..m }, P, O, Z, tilted(0.9))
        .unwrap()
        .flags()
        .is_validated());
    // A negative but admissible beam_c1.
    let neg = opt_cov(&OptParams { beam_c0: 1e-3, beam_c1: -1e-4, beam_c2: 1e-5, ..base() }, P, O, B, N).unwrap();
    assert_eq!(neg.flags().codes(), ["beam_slope_negative"]);
    // All sigmas zero: singular, not anisotropic (0 < 0 is false).
    let zero = OptParams { beam_c0: 0.0, beam_c1: 0.0, beam_c2: 0.0, lat_c0: 0.0, lat_c1: 0.0, ..base() };
    let z = opt_cov(&zero, P, O, B, N).unwrap();
    assert_eq!(z.flags().codes(), ["singular", "zero_covariance"]);
    assert!(z.cov().to_bits().iter().all(|b| *b == 0));
}

/// Review of #693: `singular` (a zero sigma) and `anisotropy_extreme`
/// (`10^6 min(sigma_b, sigma_l) < max(sigma_b, sigma_l)`, exactly), hand-labelled. With
/// `inc_power = 0` and range-free coefficients, `sigma_b = beam_c0` and `sigma_l = lat_c0`.
#[test]
fn singular_and_anisotropy_flags() {
    let q = OptParams { beam_c1: 0.0, beam_c2: 0.0, lat_c1: 0.0, inc_power: 0.0, ..base() };
    let at = |sb: f64, sl: f64| *opt_cov(&OptParams { beam_c0: sb, lat_c0: sl, ..q }, P, O, B, N).unwrap().flags();
    assert!(at(1.0, 1.0).is_validated());
    // Either sigma zero: singular and anisotropic.
    for (sb, sl) in [(0.0, 1e-4), (1e-4, 0.0)] {
        let f = at(sb, sl);
        assert_eq!(f.codes(), ["singular", "anisotropy_extreme"], "{sb} {sl}");
        assert!(f.singular() && f.anisotropy_extreme() && !f.is_validated());
    }
    // A ratio of exactly 10^-6 is not below it: 10^6 * 2^-30 is an exact double.
    let big = 1e6 * 2.0_f64.powi(-30);
    assert!(!at(big, 2.0_f64.powi(-30)).anisotropy_extreme());
    assert!(!at(2.0_f64.powi(-30), big).anisotropy_extreme());
    // ... one ulp less in the smaller sigma is.
    let below = f64::from_bits(2.0_f64.powi(-30).to_bits() - 1);
    assert!(at(big, below).anisotropy_extreme());
    assert!(at(below, big).anisotropy_extreme());
    // The double nearest 1e-6 is below 10^-6, the next one above.
    assert!(at(1.0, ANISOTROPY_MIN).anisotropy_extreme());
    assert!(at(1.0, f64::from_bits(ANISOTROPY_MIN.to_bits() + 1)).is_validated());
    assert!(at(f64::from_bits(ANISOTROPY_MIN.to_bits() + 1), 1.0).is_validated());
}

/// The incidence uses the exactly formed dot and cross products: a tiny angle is kept to
/// full relative precision (where acos of the rounded dot product would give zero or lose
/// half the digits), and the result does not depend on the length of b or n.
#[test]
fn small_incidence_is_accurate() {
    for t in [1e-3, 1e-8, 1e-12, 1e-100] {
        // n = (t, 0, -1) at the beam (0, 0, 1): theta = atan(t).
        let out = opt_cov(&base(), P, O, Z, [t, 0.0, -1.0]).unwrap();
        let want = fid_num::f::atan(t).unwrap();
        assert!(((out.incidence() - want) / want).abs() <= 4.0 * f64::EPSILON, "{t}: {}", out.incidence());
        let scaled = opt_cov(&base(), P, O, [0.0, 0.0, 2.0_f64.powi(700)], [t * 0.125, 0.0, -0.125]).unwrap();
        assert_eq!(scaled.incidence().to_bits(), out.incidence().to_bits(), "{t}");
    }
}

#[test]
fn accessors_and_codes() {
    assert_eq!(ALGORITHM_ID, "unc.inst.opt_cov@1.0.0");
    assert_eq!(EXACT_ACC_BITS, 6400);
    assert_eq!(SIGMA_MIN, 2.0_f64.powi(-480));
    assert_eq!(REL_FROBENIUS_BOUND, 64.0 * 2.0_f64.powi(-53));
    const _: () = assert!(REL_FROBENIUS_BOUND < 1e-14);
    assert_eq!((INCIDENCE_TOL_ABS, INCIDENCE_TOL_REL), (2.0_f64.powi(-52), 2.0_f64.powi(-51)));
    assert_eq!((INC_POWER_MAX, INC_MAX_LIMIT, THETA_VALIDATED), (2.0, core::f64::consts::FRAC_PI_2, 1.0));
    assert_eq!(ANISOTROPY_MIN, 1e-6);
    assert_eq!(ValueReason::NegativeInRange.code(), "negative_in_range");
    let out = opt_cov(&base(), P, O, B, N).unwrap();
    let c = out.cov();
    assert_eq!(c.get(0, 2), Some(c.rows()[0][2]));
    assert_eq!(c.get(0, 3), None);
    // A ModelRange is equal only to a bit-identical one; the Display form names the value.
    let n = [fid_num::f::sin(1.25).unwrap(), 0.0, -fid_num::f::cos(1.25).unwrap()];
    let a = opt_cov(&OptParams { inc_max: 1.2, ..base() }, P, O, Z, n).unwrap_err();
    let b = opt_cov(&OptParams { inc_max: 1.2, ..base() }, P, O, Z, n).unwrap_err();
    let other = opt_cov(&OptParams { inc_max: 1.1, ..base() }, P, O, Z, n).unwrap_err();
    assert_eq!(a, b);
    assert_ne!(a, other);
    let m = out_of_range(a);
    assert_eq!(a.to_string(), format!("out_of_model_range{{incidence, 1.2}} (value {})", m.value()));
    // A near-limit refusal says so in the Display form.
    let theta = opt_cov(&OptParams { inc_max: 1.3, ..base() }, P, O, Z, n).unwrap().incidence();
    let below = f64::from_bits(theta.to_bits() - 1);
    let near = opt_cov(&OptParams { inc_max: below, ..base() }, P, O, Z, n).unwrap_err();
    assert!(near.to_string().ends_with(", near_limit)"), "{near}");
}

/// The spec card parses (KRN.MAN.CARD schema and standards-text check) and matches the ID.
#[test]
fn spec_card() {
    let card = fid_kci::parse_card(include_str!("../cards/unc.inst.opt_cov@1.0.0.toml")).unwrap();
    let id = fid_kci::AlgorithmId::parse(ALGORITHM_ID).unwrap();
    let report = fid_kci::check(&[id], std::slice::from_ref(&card.id));
    assert!(report.is_clean(), "{report:?}");
    assert_eq!(card.determinism, "D0");
    // `opt_cov` takes five data inputs (parameters, point, origin, beam, normal); the binding
    // stops compiling if the signature changes.
    let _: OptFn = opt_cov;
    assert_eq!(card.input_arity, fid_kci::InputArity::exactly(5));
}
