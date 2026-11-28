//! Acceptance criteria of spec node UNC.INST.WEIGHT (AC-1 .. AC-5) plus the rule checks of
//! `fid_kunc::inst::weight`.
//!
//! Expected values come from the independent Python reference
//! `fixtures/unc/weight/make_cases.py` (exact rational inverses printed to 50 digits, a
//! 400-bit eigenvalue oracle, and a bit model of the documented rules), never from this
//! crate; the refusal codes there are hand-labelled from the module rules. AC-5 (bit identity
//! on x86-64, ARM64 and wasm32) is the bit comparison with the Python model on every case,
//! run by CI on every target.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use core::cmp::Ordering;

use fid_kunc::inst::sph::{sph_cov, SphParams};
use fid_kunc::inst::weight::{
    weights, weights_batch, weights_batch_cov3, weights_cov3, weights_with_sweep_limit, CovarianceReason, PolicyReason,
    Weight, WeightError, WeightPolicy, WhiteningForm, ALGORITHM_ID, EXACT_ACC_BITS, MARGIN_FACTOR, MAX_N, RANK_TOL_MIN,
    TOL_1E12, WHITEN_REL_ERR, W_REL_ERR,
};
use fid_num::la::EIG_MAX_SWEEPS;
use fid_num::NumError;

const FIX: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../fixtures/unc/weight/");
const U: f64 = 1.0 / 9_007_199_254_740_992.0;

// ------------------------------------------------------------------ a small JSON reader

/// The fixtures hold only objects, arrays and strings without escapes.
#[derive(Debug, Clone)]
enum J {
    S(String),
    A(Vec<J>),
    O(Vec<(String, J)>),
}

impl J {
    fn get(&self, key: &str) -> &J {
        self.opt(key).unwrap_or_else(|| panic!("missing {key}"))
    }
    fn opt(&self, key: &str) -> Option<&J> {
        match self {
            J::O(m) => m.iter().find(|(k, _)| k == key).map(|(_, v)| v),
            _ => panic!("not an object at {key}"),
        }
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
    fn usize(&self) -> usize {
        self.s().parse().unwrap()
    }
    fn boolean(&self) -> bool {
        match self.s() {
            "true" => true,
            "false" => false,
            other => panic!("not a boolean: {other}"),
        }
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

fn fixture(name: &str) -> J {
    let bytes = std::fs::read(format!("{FIX}{name}")).unwrap();
    assert!(!bytes.contains(&b'\r'), "{name} must have LF line endings");
    let j = parse_json(&bytes);
    assert_eq!(j.get("algorithm").s(), ALGORITHM_ID);
    j
}

fn data_of(case: &J) -> (usize, Vec<f64>) {
    (case.get("n").usize(), case.get("data").a().iter().map(J::f).collect())
}

fn policy_of(case: &J) -> WeightPolicy {
    match case.get("policy").s() {
        "strict" => WeightPolicy::Strict,
        p => {
            let hex = p.strip_prefix("pseudo:").unwrap();
            WeightPolicy::Pseudo { rank_tol: f64::from_bits(u64::from_str_radix(hex, 16).unwrap()) }
        }
    }
}

fn bits_of(j: &J) -> Vec<u64> {
    j.a().iter().map(J::bits).collect()
}

fn ordering(s: &str) -> Ordering {
    match s {
        "less" => Ordering::Less,
        "equal" => Ordering::Equal,
        "greater" => Ordering::Greater,
        other => panic!("bad ordering {other}"),
    }
}

/// Checks one result against the model's expectation (bits, flags, refusal details).
fn check_case(case: &J, got: &Result<Weight, WeightError>) {
    let name = case.get("name").s();
    let expect = case.get("expect");
    if let Some(ok) = expect.opt("ok") {
        let w = got.as_ref().unwrap_or_else(|e| panic!("{name}: expected ok, got {e}"));
        assert_eq!(w.w().to_bits(), bits_of(ok.get("w")), "{name}: W bits");
        assert_eq!(w.whitening().to_bits(), bits_of(ok.get("whitening")), "{name}: whitening bits");
        assert_eq!(w.whitening().rows(), ok.get("whitening_rows").usize(), "{name}");
        assert_eq!(w.whitening().cols(), w.w().cols(), "{name}");
        let form = match ok.get("form").s() {
            "lower_triangular" => WhiteningForm::LowerTriangular,
            _ => WhiteningForm::Eigenbasis,
        };
        assert_eq!(w.whitening_form(), form, "{name}");
        assert_eq!(w.rank(), ok.get("rank").usize(), "{name}");
        assert_eq!(w.cond().to_bits(), ok.get("cond").bits(), "{name}: cond");
        assert_eq!(w.positive_definite(), ok.get("positive_definite").boolean(), "{name}");
        let flags: Vec<&str> = ok.get("flags").a().iter().map(J::s).collect();
        assert_eq!(w.flags().codes(), flags, "{name}: flags");
        assert_eq!(w.flags().is_validated(), flags.is_empty(), "{name}");
        return;
    }
    let err = expect.get("err");
    let e = match got {
        Ok(_) => panic!("{name}: expected {}, got ok", err.get("code").s()),
        Err(e) => *e,
    };
    assert_eq!(e.code(), err.get("code").s(), "{name}: {e}");
    match e {
        WeightError::DimensionMismatch { n, len } => {
            assert_eq!((n, len), (err.get("n").usize(), err.get("len").usize()), "{name}");
        }
        WeightError::DimensionUnsupported { n } => assert_eq!(n, err.get("n").usize(), "{name}"),
        WeightError::InvalidPolicy(r) => assert_eq!(r.code(), err.get("reason").s(), "{name}"),
        WeightError::InvalidCovariance(r) => {
            assert_eq!(r.code(), err.get("reason").s(), "{name}");
            match r {
                CovarianceReason::NotFinite { index } => assert_eq!(index, err.get("index").usize(), "{name}"),
                CovarianceReason::NotSymmetric { i, j } => {
                    assert_eq!((i, j), (err.get("i").usize(), err.get("j").usize()), "{name}");
                }
                CovarianceReason::NegativeEigenvalue(d) => {
                    assert_eq!(d.lambda_min().to_bits(), err.get("lambda_min").bits(), "{name}");
                    assert_eq!(d.limit().to_bits(), err.get("limit").bits(), "{name}");
                    assert_eq!(d.near_limit(), err.get("near_limit").boolean(), "{name}");
                }
            }
        }
        WeightError::UnsupportedScale => {}
        WeightError::IllConditioned(d) => {
            assert_eq!(d.positive_definite(), err.get("positive_definite").boolean(), "{name}");
            assert_eq!(d.det_sign(), ordering(err.get("det_sign").s()), "{name}");
            assert_eq!(d.cond().to_bits(), err.get("cond").bits(), "{name}");
            assert_eq!(d.near_limit(), err.get("near_limit").boolean(), "{name}");
        }
        WeightError::Numeric(ne) => {
            assert_eq!(err.get("kind").s(), "infinite", "{name}");
            let index = err.get("index").usize();
            assert_eq!(ne, NumError::Infinite { op: "unc.inst.weights", index: Some(index) }, "{name}");
        }
        other => panic!("{name}: unexpected {other}"),
    }
}

fn run_file(name: &str) -> usize {
    let j = fixture(name);
    let cases = j.get("cases").a();
    for case in cases {
        let (n, data) = data_of(case);
        check_case(case, &weights(n, &data, policy_of(case)));
    }
    cases.len()
}

fn between(x: f64, lo: f64, hi: f64) -> bool {
    lo < x && x < hi
}

fn abs_max(v: &[f64]) -> f64 {
    let mut m = 0.0_f64;
    for x in v {
        if x.abs() > m {
            m = x.abs();
        }
    }
    m
}

fn rel_close(got: f64, want: f64, rel: f64) -> bool {
    (got - want).abs() <= rel * want.abs()
}

fn mat_mul(n: usize, a: &[f64], b: &[f64]) -> Vec<f64> {
    let mut out = vec![0.0; n * n];
    for i in 0..n {
        for j in 0..n {
            let mut acc = 0.0;
            for k in 0..n {
                acc += a[i * n + k] * b[k * n + j];
            }
            out[i * n + j] = acc;
        }
    }
    out
}

fn get_all(m: &fid_kunc::inst::weight::SmallMat) -> Vec<f64> {
    let mut v = Vec::new();
    for i in 0..m.rows() {
        for j in 0..m.cols() {
            v.push(m.get(i, j).unwrap());
        }
    }
    v
}

// ------------------------------------------------------------------ AC-1, AC-5

/// AC-1: 50 seeded SPD 3x3 covariances (seed 0x57454947, condition 1 to 1e8): the REQ-001
/// residual bound, W within 1e-12 relative of the 50-digit reference (entrywise, and within
/// the stated W_REL_ERR), and (AC-5) every output bit equal to the Python model.
#[test]
fn ac1_spd_cases_match_the_reference() {
    let j = fixture("spd_cases.json");
    assert_eq!(j.get("seed").s(), "0x57454947");
    let cases = j.get("cases").a();
    assert_eq!(cases.len(), 50);
    let mut max_cond = 0.0_f64;
    for case in cases {
        let name = case.get("name").s();
        let (n, data) = data_of(case);
        assert_eq!(n, 3);
        let got = weights(n, &data, WeightPolicy::Strict);
        check_case(case, &got);
        let w = got.unwrap();
        assert!(w.flags().is_validated(), "{name}");
        assert_eq!(w.rank(), 3);
        let wv = get_all(w.w());
        let refs: Vec<f64> = case.get("w_ref").a().iter().map(|r| r.s().parse::<f64>().unwrap()).collect();
        for (k, (&g, &r)) in wv.iter().zip(&refs).enumerate() {
            assert!(rel_close(g, r, 1e-12), "{name}: W[{k}] {g} vs {r}");
            // The reference is itself rounded to binary64 (half an ulp).
            assert!(rel_close(g, r, W_REL_ERR + U), "{name}: W[{k}] beyond W_REL_ERR");
        }
        // REQ-001: ||W S - I||_max <= 1e-12 cond(S) (the product here is rounded too, which the
        // bound leaves ample room for).
        let cond_ref: f64 = case.get("cond_ref").s().parse().unwrap();
        if cond_ref > max_cond {
            max_cond = cond_ref;
        }
        let ws = mat_mul(3, &wv, &data);
        for i in 0..3 {
            for k in 0..3 {
                let r = ws[i * 3 + k] - if i == k { 1.0 } else { 0.0 };
                assert!(r.abs() <= 1e-12 * cond_ref, "{name}: residual {r}");
            }
        }
        // The condition estimate agrees with the oracle condition number.
        assert!(rel_close(w.cond(), cond_ref, 1e-6), "{name}: cond {} vs {cond_ref}", w.cond());
        // The whitening factor: lower-triangular, and L^-1 S L^-T = I.
        let l = get_all(w.whitening());
        assert_eq!(w.whitening_form(), WhiteningForm::LowerTriangular);
        assert!(l[1] == 0.0 && l[2] == 0.0 && l[5] == 0.0, "{name}");
        let ls = mat_mul(3, &l, &data);
        let lt: Vec<f64> = (0..9).map(|k| l[(k % 3) * 3 + k / 3]).collect();
        let lslt = mat_mul(3, &ls, &lt);
        for i in 0..3 {
            for k in 0..3 {
                let r = lslt[i * 3 + k] - if i == k { 1.0 } else { 0.0 };
                assert!(r.abs() <= 1e-12 * cond_ref, "{name}: whitening residual {r}");
            }
        }
    }
    assert!(max_cond > 9.9e7, "the fixture reaches condition 1e8");
}

/// AC-1 under the pseudo policy: a well-conditioned covariance gets the same full-rank
/// inverse, bit for bit.
#[test]
fn pseudo_policy_on_spd_is_the_inverse() {
    let j = fixture("spd_cases.json");
    for case in j.get("cases").a().iter().take(10) {
        let (n, data) = data_of(case);
        let strict = weights(n, &data, WeightPolicy::Strict).unwrap();
        let pseudo = weights(n, &data, WeightPolicy::Pseudo { rank_tol: 1e-9 }).unwrap();
        assert_eq!(strict.w().to_bits(), pseudo.w().to_bits());
        assert_eq!(strict.whitening().to_bits(), pseudo.whitening().to_bits());
        assert_eq!(strict.flags(), pseudo.flags());
    }
}

// ------------------------------------------------------------------ AC-2

/// AC-2: non-symmetric, non-finite and indefinite covariances fail with
/// `invalid_covariance` (with the reason, position or eigenvalue details), under both
/// policies.
#[test]
fn ac2_indefinite_is_refused() {
    let j = fixture("indefinite.json");
    for case in j.get("cases").a() {
        assert_eq!(case.get("expect").get("err").get("code").s(), "invalid_covariance");
    }
    assert_eq!(run_file("indefinite.json"), 18);
}

// ------------------------------------------------------------------ AC-3

/// AC-3: a rank-2 covariance (a point on a plane): `ill_conditioned` (exactly singular)
/// under strict; rank 2 with `rank_deficient` under pseudo, and the pseudo-inverse satisfies
/// the Moore-Penrose identities to rounding.
#[test]
fn ac3_rank2_strict_and_pseudo() {
    assert_eq!(run_file("rank2.json"), 2);
    let j = fixture("rank2.json");
    let case = &j.get("cases").a()[0];
    let (n, data) = data_of(case);
    match weights(n, &data, WeightPolicy::Strict) {
        Err(WeightError::IllConditioned(d)) => {
            assert!(!d.positive_definite());
            assert_eq!(d.det_sign(), Ordering::Equal);
            assert!(d.cond() > 1e12);
        }
        other => panic!("{other:?}"),
    }
    let w = weights(n, &data, WeightPolicy::Pseudo { rank_tol: 1e-9 }).unwrap();
    assert_eq!(w.rank(), 2);
    assert!(w.flags().rank_deficient() && w.flags().pseudo_inverse());
    assert!(!w.flags().is_validated());
    assert_eq!(w.whitening_form(), WhiteningForm::Eigenbasis);
    assert_eq!((w.whitening().rows(), w.whitening().cols()), (2, 3));
    let wv = get_all(w.w());
    let sws = mat_mul(3, &mat_mul(3, &data, &wv), &data);
    let wsw = mat_mul(3, &mat_mul(3, &wv, &data), &wv);
    let smax = abs_max(&data);
    let wmax = abs_max(&wv);
    for (k, (a, b)) in sws.iter().zip(&data).enumerate() {
        assert!((a - b).abs() <= 1e-9 * smax, "S W S = S at {k}");
    }
    for (k, (a, b)) in wsw.iter().zip(&wv).enumerate() {
        assert!((a - b).abs() <= 1e-9 * wmax, "W S W = W at {k}");
    }
}

// ------------------------------------------------------------------ AC-4

/// AC-4: AC-1's 50 matrices as one batch give the single-call outputs bit for bit, in order.
#[test]
fn ac4_batch_equals_single_calls() {
    let j = fixture("spd_cases.json");
    let cases = j.get("cases").a();
    let mut all = Vec::new();
    for case in cases {
        all.extend(data_of(case).1);
    }
    let batch = weights_batch(3, &all, WeightPolicy::Strict).unwrap();
    assert_eq!(batch.len(), 50);
    for (case, got) in cases.iter().zip(&batch) {
        check_case(case, got);
        let (n, data) = data_of(case);
        let single = weights(n, &data, WeightPolicy::Strict).unwrap();
        let got = got.as_ref().unwrap();
        assert_eq!(got.w().to_bits(), single.w().to_bits());
        assert_eq!(got.whitening().to_bits(), single.whitening().to_bits());
        assert_eq!(got.cond().to_bits(), single.cond().to_bits());
        assert_eq!(got.flags(), single.flags());
    }
}

/// A batch carries each observation's own refusal, in order, and refuses a bad shape, an
/// unsupported dimension, an empty batch or a bad policy as a whole.
#[test]
fn batch_refusals() {
    let good = [4e-12];
    let mixed = [4e-12, -1.0, f64::NAN, 0.0];
    let out = weights_batch(1, &mixed, WeightPolicy::Strict).unwrap();
    assert_eq!(out.len(), 4);
    assert!(out[0].is_ok());
    assert_eq!(out[1].as_ref().unwrap_err().code(), "invalid_covariance");
    assert_eq!(out[2].as_ref().unwrap_err(), &WeightError::InvalidCovariance(CovarianceReason::NotFinite { index: 0 }));
    assert_eq!(out[3].as_ref().unwrap_err().code(), "ill_conditioned");
    for (i, r) in out.iter().enumerate() {
        assert_eq!(r, &weights(1, &mixed[i..=i], WeightPolicy::Strict));
    }
    assert_eq!(weights_batch(0, &good, WeightPolicy::Strict), Err(WeightError::DimensionMismatch { n: 0, len: 1 }));
    assert_eq!(weights_batch(4, &good, WeightPolicy::Strict), Err(WeightError::DimensionUnsupported { n: 4 }));
    assert_eq!(
        weights_batch(3, &[0.0; 10], WeightPolicy::Strict),
        Err(WeightError::DimensionMismatch { n: 3, len: 10 })
    );
    assert_eq!(weights_batch(2, &[], WeightPolicy::Strict), Err(WeightError::EmptyBatch));
    assert_eq!(
        weights_batch(1, &good, WeightPolicy::Pseudo { rank_tol: 2.0 }),
        Err(WeightError::InvalidPolicy(PolicyReason::NotBelowOne))
    );
    assert_eq!(weights_batch_cov3(&[], WeightPolicy::Strict), Err(WeightError::EmptyBatch));
}

/// The `Cov3` entry points equal the dense ones on the same entries.
#[test]
fn cov3_entry_points() {
    let params = SphParams::uncorrelated(1e-5, 2e-6, 5e-6, 5e-6);
    let covs: Vec<_> = [(5.0, 0.3, 0.1), (12.0, -1.0, 0.4), (40.0, 2.5, -0.2)]
        .iter()
        .map(|&(r, az, el)| *sph_cov(&params, r, az, el).unwrap().cov())
        .collect();
    let batch = weights_batch_cov3(&covs, WeightPolicy::Strict).unwrap();
    for (cov, got) in covs.iter().zip(&batch) {
        let flat: Vec<f64> = cov.rows().iter().flatten().copied().collect();
        let dense = weights(3, &flat, WeightPolicy::Strict);
        assert_eq!(got, &dense);
        assert_eq!(&weights_cov3(cov, WeightPolicy::Strict), &dense);
        assert!(dense.unwrap().flags().is_validated());
    }
    assert_eq!(
        weights_batch_cov3(&covs, WeightPolicy::Pseudo { rank_tol: f64::NAN }),
        Err(WeightError::InvalidPolicy(PolicyReason::NotFinite))
    );
}

// ------------------------------------------------------------------ rules, edges, errors

/// Every other refusal, flag and path of the module rules, against the Python model.
#[test]
fn edge_cases_match_the_model() {
    assert_eq!(run_file("edge_cases.json"), 26);
}

/// A non-converged eigendecomposition is an error, never a result (rule 4).
#[test]
fn no_convergence_is_numeric() {
    let j = fixture("spd_cases.json");
    let (n, data) = data_of(&j.get("cases").a()[1]);
    assert_eq!(
        weights_with_sweep_limit(n, &data, WeightPolicy::Strict, 0),
        Err(WeightError::Numeric(NumError::NoConvergence { op: "la.sym_eig", sweeps: 0 }))
    );
    assert_eq!(
        weights_with_sweep_limit(n, &data, WeightPolicy::Strict, EIG_MAX_SWEEPS),
        weights(n, &data, WeightPolicy::Strict)
    );
}

/// Codes, accessors, Display forms and the stated constants.
#[test]
fn accessors_codes_and_constants() {
    assert_eq!(ALGORITHM_ID, "unc.inst.weights@1.0.0");
    assert_eq!(MAX_N, 3);
    assert_eq!(EXACT_ACC_BITS, 6400);
    assert_eq!((TOL_1E12, RANK_TOL_MIN, MARGIN_FACTOR), (1e-12, 1e-12, 16.0));
    // (1+u)^2/(1-u) - 1 = 3u + 4u^2 + .. and (1+u)^2/(1-u)^4 - 1 = 6u + 15u^2 + ..; the
    // oracle checks these exactly.
    assert!(between(W_REL_ERR, 3.0 * U, 3.001 * U));
    assert!(between(WHITEN_REL_ERR, 6.0 * U, 6.001 * U));

    let w = weights(2, &[4e-10, 1e-10, 1e-10, 9e-10], WeightPolicy::Strict).unwrap();
    assert_eq!(w.w().get(0, 1), w.w().get(1, 0));
    assert_eq!(w.w().get(2, 0), None);
    assert_eq!(w.w().get(0, 2), None);
    assert_eq!(w.whitening().get(0, 1), Some(0.0));
    assert!(w.positive_definite());
    assert!(w.flags().codes().is_empty());
    assert!(!w.flags().cond_near_limit() && !w.flags().pseudo_inverse());
    assert!(!w.flags().rank_deficient() && !w.flags().output_underflow());

    let tie = weights(2, &[1.0, 0.0, 0.0, 1e-12], WeightPolicy::Strict).unwrap();
    assert!(tie.flags().cond_near_limit() && !tie.flags().is_validated());
    let under = weights(1, &[f64::from_bits(0x7fe0_0000_0000_0000)], WeightPolicy::Strict).unwrap();
    assert!(under.flags().output_underflow() && !under.flags().is_validated());
    assert_eq!(under.w().get(0, 0), Some(f64::from_bits(0x0008_0000_0000_0000)));

    for (r, code) in [
        (PolicyReason::NotFinite, "not_finite"),
        (PolicyReason::BelowMinimum, "below_minimum"),
        (PolicyReason::NotBelowOne, "not_below_one"),
    ] {
        assert_eq!(r.code(), code);
    }
    let errors: Vec<(Result<Weight, WeightError>, &str)> = vec![
        (weights(0, &[], WeightPolicy::Strict), "dimension_mismatch{n 0, len 0}"),
        (weights(5, &[0.0; 25], WeightPolicy::Strict), "dimension_unsupported{n 5}"),
        (weights(1, &[1.0], WeightPolicy::Pseudo { rank_tol: 0.0 }), "invalid_policy{rank_tol: below_minimum}"),
        (weights(1, &[f64::INFINITY], WeightPolicy::Strict), "invalid_covariance{not_finite at 0}"),
        (weights(2, &[1.0, 0.5, 0.25, 1.0], WeightPolicy::Strict), "invalid_covariance{not_symmetric at (0, 1)}"),
        (weights(1, &[-1.0], WeightPolicy::Strict), "invalid_covariance{negative_eigenvalue -1 below -0.000000000001}"),
        (weights(1, &[1e-310], WeightPolicy::Strict), "unsupported_scale"),
        (weights(1, &[0.0], WeightPolicy::Strict), "ill_conditioned{cond inf, not positive definite, singular}"),
    ];
    for (got, text) in errors {
        assert_eq!(got.unwrap_err().to_string(), text);
    }
    let tie = weights(2, &[1.0, 0.0, 0.0, -1.0000000000001e-12], WeightPolicy::Strict).unwrap_err().to_string();
    assert_eq!(
        tie,
        "invalid_covariance{negative_eigenvalue -0.0000000000010000000000001 below -0.000000000001, near_limit}"
    );
    let ill = weights(2, &[1.0, 0.0, 0.0, 9.99e-13], WeightPolicy::Strict).unwrap_err().to_string();
    assert!(ill.starts_with("ill_conditioned{cond 1001001001001.") && ill.ends_with(", near_limit}"), "{ill}");
    assert!(!ill.contains("singular") && !ill.contains("not positive"), "{ill}");
    assert_eq!(WeightError::EmptyBatch.to_string(), "empty_batch");
    assert_eq!(WeightError::AllocationFailed.to_string(), "allocation_failed");
    assert_eq!(WeightError::AllocationFailed.code(), "allocation_failed");
    let num = WeightError::from(NumError::Infinite { op: "x", index: Some(2) });
    assert_eq!(num.code(), "numeric");
    assert!(num.to_string().starts_with("numeric{Infinite"));
    let e: &dyn std::error::Error = &WeightError::EmptyBatch;
    assert!(e.source().is_none());

    // Equality of the details is bitwise.
    let a = weights(1, &[-1.0], WeightPolicy::Strict).unwrap_err();
    let b = weights(1, &[-1.0], WeightPolicy::Pseudo { rank_tol: 1e-6 }).unwrap_err();
    assert_eq!(a, b);
    assert_ne!(a, weights(1, &[-2.0], WeightPolicy::Strict).unwrap_err());
    let c = weights(1, &[0.0], WeightPolicy::Strict).unwrap_err();
    assert_ne!(c, weights(2, &[1.0, 0.0, 0.0, 9.99e-13], WeightPolicy::Strict).unwrap_err());
}

/// The spec card parses (KRN.MAN.CARD schema and standards-text check) and matches the ID.
#[test]
fn spec_card() {
    let card = fid_kci::parse_card(include_str!("../cards/unc.inst.weights@1.0.0.toml")).unwrap();
    let id = fid_kci::AlgorithmId::parse(ALGORITHM_ID).unwrap();
    let report = fid_kci::check(&[id], std::slice::from_ref(&card.id));
    assert!(report.is_clean(), "{report:?}");
    assert_eq!(card.determinism, "D0");
    // `weights` takes three data inputs (dimension, entries, policy); the binding stops
    // compiling if the signature changes.
    let _: fn(usize, &[f64], WeightPolicy) -> Result<Weight, WeightError> = weights;
    assert_eq!(card.input_arity, fid_kci::InputArity::exactly(3));
}
