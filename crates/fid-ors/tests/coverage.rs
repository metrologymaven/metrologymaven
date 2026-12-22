//! `UNC.ORS.UNC.HARNESS`. The band comes from exact rational arithmetic in Python, and from the
//! binomial quantiles of R and SciPy (`fixtures/ors/unc/`).
//!
//! **The stub.** `test.uniform_error` measures the truth with an error uniform in ±1 mm, and
//! `test.interval_stub` reports the measured value ±p mm. So the interval holds the truth with
//! probability p exactly, and no distribution function is needed to say so.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fid_canon::{parse, CValue};
use fid_ors::coverage::{
    band, contains, count, run_case, shard, CoverageOutcome, Direction, Dispatch, Reported, Seed, Simulate, UncCase,
};
use std::path::Path;

const SEED_7: &str = "b20559c301ab35f5ded5c351d6b3d414";

fn read(name: &str) -> Vec<u8> {
    std::fs::read(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/ors/unc").join(name)).unwrap()
}

fn json(name: &str) -> CValue {
    parse(&read(name)).unwrap()
}

fn at<'a>(v: &'a CValue, key: &str) -> &'a CValue {
    let CValue::Obj(o) = v else { panic!() };
    o.get(key).unwrap_or_else(|| panic!("no {key}"))
}

fn arr(v: &CValue) -> &[CValue] {
    let CValue::Arr(a) = v else { panic!() };
    a
}

fn int(v: &CValue) -> u64 {
    let CValue::Num(x) = v else { panic!() };
    *x as u64
}

struct Uniform;

impl Simulate for Uniform {
    fn simulate(&self, case: &UncCase, seed: &Seed) -> Result<CValue, String> {
        if case.generator() != "test.uniform_error" {
            return Err("unknown generator".to_owned());
        }
        let half = case.param("half_width").and_then(fid_ors::coverage::number).ok_or("half_width")?;
        // 53 bits of the seed, which SHA-256 made, as a number in [-1, 1).
        let bits = u128::from_be_bytes(*seed) >> 75;
        let error = (bits as f64 / (1_u64 << 52) as f64 - 1.0) * half;
        Ok(CValue::Num(case.truth()[0] + error * 1e-3))
    }
}

/// Intervals of the coverage `.0`.
struct Stub(f64);

impl Dispatch for Stub {
    fn evaluate(&self, case: &UncCase, measurement: &CValue, _: &Seed) -> Result<Reported, String> {
        assert_eq!(case.aim(), "test.interval_stub@1");
        let CValue::Num(y) = measurement else { return Err("no number".to_owned()) };
        Ok(Reported::Interval { low: y - self.0 * 1e-3, high: y + self.0 * 1e-3 })
    }
}

fn case() -> UncCase {
    UncCase::parse(&read("stub_case.json")).unwrap()
}

fn edited(from: &str, to: &str) -> Vec<u8> {
    let text = String::from_utf8(read("stub_case.json")).unwrap();
    assert!(text.contains(from), "{from}");
    text.replace(from, to).into_bytes()
}

#[test]
fn ac1_the_band_for_1000_repetitions() {
    let want = json("band_1000.json");
    assert_eq!(band(1000), (int(at(&want, "low")), int(at(&want, "high"))));
}

/// By hand: with one repetition a miss has probability 1/20, above 1/200, so nothing is excluded.
/// With two, two misses have 1/400: the count 0 is excluded and 1 is not.
#[test]
fn the_band_of_a_few_repetitions() {
    assert_eq!((band(1), band(2)), ((0, 1), (1, 2)));
}

#[test]
fn ac_h3_r_and_scipy_give_the_same_band() {
    let doc = json("band_qbinom.json");
    for program in ["r", "scipy"] {
        let bands = arr(at(at(&doc, program), "bands"));
        let sizes: Vec<u64> = bands.iter().map(|b| int(&arr(b)[0])).collect();
        assert_eq!(sizes, [1000, 2000, 5000, 10_000]);
        for b in bands.iter().map(arr) {
            assert_eq!(band(int(&b[0])), (int(&b[1]), int(&b[2])), "{program}");
        }
    }
}

#[test]
fn ac2_a_calibrated_interval_passes_and_a_short_one_fails() {
    let c = case();
    let CoverageOutcome::Passed(good) = run_case(&c, &Uniform, &Stub(0.95), false, 1) else { panic!() };
    assert_eq!((good.n, good.band), (1000, (931, 967)));
    let CoverageOutcome::Failed(bad, direction) = run_case(&c, &Uniform, &Stub(0.90), false, 1) else { panic!() };
    assert_eq!((direction, bad.band, bad.model), (Direction::Undercover, (931, 967), c.model().1));
    assert!((860..931).contains(&bad.count), "{}", bad.count);
    let long = run_case(&c, &Uniform, &Stub(1.0), false, 1);
    assert!(matches!(&long, CoverageOutcome::Failed(o, Direction::Overcover) if o.count == 1000), "{long:?}");
    let v = CoverageOutcome::Failed(bad.clone(), direction).to_value();
    assert_eq!(at(&v, "direction"), &CValue::Str("undercover".into()));
    assert_eq!((int(at(&v, "count")), int(at(&v, "n"))), (bad.count, 1000));
    assert_eq!(at(&v, "model_digest"), &CValue::Str(c.model().1.as_str().into()));
}

#[test]
fn ac3_shards_do_not_change_the_count() {
    let c = case();
    let one = run_case(&c, &Uniform, &Stub(0.95), false, 1);
    for shards in [2, 3, 4, 7, 1000, 5000] {
        assert_eq!(run_case(&c, &Uniform, &Stub(0.95), false, shards), one, "{shards}");
    }
    let mut next = 0;
    for i in 0..7 {
        let part = shard(1000, i, 7);
        assert_eq!(part.start, next);
        next = part.end;
    }
    assert_eq!(next, 1000);
}

#[test]
fn ac4_an_incomplete_case_is_not_run() {
    let code = |bytes: &[u8]| {
        let e = UncCase::parse(bytes).unwrap_err();
        (e.code(), e.field())
    };
    assert_eq!(code(&edited("\"n\": 1000", "\"n\": 500")), ("case_incomplete", "n"));
    assert_eq!(code(&edited("\"n\": 1000", "\"n\": 999")), ("case_incomplete", "n"));
    assert_eq!(code(&edited("[\n   \"0x3f99999999999999\"\n  ]", "[]")), ("case_incomplete", "true_value.values"));
    let without = |key: &str| {
        let CValue::Obj(mut o) = json("stub_case.json") else { panic!() };
        o.remove(key).unwrap();
        code(&fid_canon::to_canonical_bytes(&CValue::Obj(o)).unwrap())
    };
    for key in ["true_value", "generator", "model", "base_seed", "n", "nightly", "aim"] {
        assert_eq!(without(key), ("case_incomplete", key));
    }
    assert_eq!(code(&edited("\"n\": 1000", "\"n\": 1000.5")), ("case_invalid", "n"));
    assert_eq!(code(&edited("\"n\": 1000", "\"N\": 1000")), ("case_invalid", "case"));
    assert_eq!(code(&edited("0x3f99999999999999", "0x7ff0000000000000")), ("case_invalid", "true_value.values"));
}

#[test]
fn ac5_a_nightly_case_waits_for_the_night() {
    let c = UncCase::parse(&edited("\"nightly\": false", "\"nightly\": true")).unwrap();
    let by_day = run_case(&c, &Uniform, &Stub(0.95), false, 1);
    assert_eq!(by_day, CoverageOutcome::NotRun);
    assert!(!by_day.passed());
    assert!(run_case(&c, &Uniform, &Stub(0.95), true, 1).passed());
}

/// REQ-002: the seed is SHA-256(base seed, case ID, i) cut to 128 bits. The expected value is that
/// of `hashlib`: `sha256(bytes.fromhex(base) + b"ors:unc/interval_stub.001" + (7).to_bytes(8))`.
#[test]
fn a_repetition_has_its_own_seed() {
    let c = case();
    let hex: String = c.seed(7).iter().map(|b| format!("{b:02x}")).collect();
    assert_eq!(hex, SEED_7);
    assert_ne!(c.seed(7), c.seed(8));
}

#[test]
fn a_repetition_that_fails_is_named() {
    struct Breaks;
    impl Dispatch for Breaks {
        fn evaluate(&self, case: &UncCase, _: &CValue, seed: &Seed) -> Result<Reported, String> {
            if *seed == case.seed(300) || *seed == case.seed(900) {
                return Err("no model".to_owned());
            }
            Ok(Reported::Interval { low: 0.0, high: 1.0 })
        }
    }
    for shards in [1, 4] {
        let o = run_case(&case(), &Uniform, &Breaks, false, shards);
        assert_eq!(o, CoverageOutcome::Error { repetition: 300, detail: "no model".into() });
    }
}

/// REQ-004. By hand: for the covariance [[4, 0], [0, 1]] and k = 2 the ellipse has the half-axes 4
/// and 2. For [[2, 1], [1, 2]] the inverse is [[2, -1], [-1, 2]] / 3, so d = (1, 1) has 2/3 and
/// d = (1, -1) has 2.
#[test]
fn a_region_is_the_ellipsoid_of_its_covariance() {
    let region = |cov: [[f64; 2]; 2], k: f64| Reported::Region {
        center: vec![10.0, 20.0],
        covariance: cov.iter().map(|r| r.to_vec()).collect(),
        k,
    };
    let plain = region([[4.0, 0.0], [0.0, 1.0]], 2.0);
    for (truth, inside) in [([14.0, 20.0], true), ([14.001, 20.0], false), ([10.0, 22.0], true), ([13.0, 21.5], false)]
    {
        assert_eq!(contains(&plain, &truth), Ok(inside), "{truth:?}");
    }
    let tilted = region([[2.0, 1.0], [1.0, 2.0]], 1.0);
    assert_eq!(contains(&tilted, &[11.0, 21.0]), Ok(true));
    assert_eq!(contains(&tilted, &[11.0, 19.0]), Ok(false));
    for bad in [[[1.0, 2.0], [2.0, 1.0]], [[1.0, 0.1], [0.2, 1.0]], [[f64::NAN, 0.0], [0.0, 1.0]]] {
        assert_eq!(contains(&region(bad, 1.0), &[10.0, 20.0]), Err("region_invalid"));
    }
    assert_eq!(contains(&plain, &[10.0]), Err("region_invalid"));
    let interval = Reported::Interval { low: 1.0, high: 0.0 };
    assert_eq!(contains(&interval, &[0.5]), Err("interval_invalid"));
    assert_eq!(contains(&Reported::Interval { low: 0.0, high: 1.0 }, &[0.5, 0.5]), Err("interval_of_several_values"));
}

/// The runs that fail among those of the base seeds `list`, at true coverage `p`.
fn failures(list: &str, p: f64) -> (usize, usize) {
    let c = case();
    let seeds = json("seeds.json");
    let seeds: Vec<Seed> = arr(at(&seeds, list))
        .iter()
        .map(|s| {
            let CValue::Str(s) = s else { panic!() };
            u128::from_str_radix(s, 16).unwrap().to_be_bytes()
        })
        .collect();
    let (low, high) = band(c.n());
    let failed = seeds.iter().filter(|s| {
        let hits = count(&c.with_base_seed(**s), &Uniform, &Stub(p), 0..c.n()).unwrap();
        !(low..=high).contains(&hits)
    });
    (failed.count(), seeds.len())
}

#[test]
fn ac_h1_a_calibrated_interval_seldom_fails() {
    let (failed, of) = failures("coverage_0.95", 0.95);
    println!("H1: {failed} of {of} runs fail at true coverage 0.95 (at most 30)");
    assert_eq!(of, 2000);
    assert!(failed <= 30, "{failed}");
}

#[test]
fn ac_h2_a_miscalibrated_interval_is_found() {
    let (at_90, of) = failures("coverage_0.90", 0.90);
    let (at_92, of_92) = failures("coverage_0.92", 0.92);
    println!("H2: found {at_90} of {of} at 0.90 (at least 495) and {at_92} of {of_92} at 0.92 (at least 400)");
    assert_eq!((of, of_92), (500, 500));
    assert!(at_90 >= 495 && at_92 >= 400, "{at_90} {at_92}");
}
