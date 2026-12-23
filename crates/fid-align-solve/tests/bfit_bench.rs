//! ALN.BFIT.BENCH acceptance criteria AC-1 to AC-5, REQ-001 to REQ-006 on the realised data,
//! and every refusal of the generator, the harness and the results reader.
//!
//! Expected values come from outside this crate: `fixtures/aln/bfit/bench-v1/manifest.json`,
//! written by the independent Python reference `make_corpus.py` next to it (the corpus digest,
//! the 12 case digests, the timing digest and the counts). Never from running this crate.
//! Gate, boundary and refusal expectations are hand-labelled from the leaf's rules.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::needless_range_loop)]

mod bench;

use core::f64::consts::PI;
use std::time::Duration;

use bench::corpus::{
    generate, generate_timing, parse_seed, timing_digest, BenchCase, BenchError, Corpus, Family, Pose, CASES,
    CLOUD_POINTS, DEFAULT_SEED, NOISE_SIGMA_M, PER_FAMILY, TIMING_SIZE,
};
use bench::harness::{
    accuracy_gate, family_stats, measure, rotation_error, run, run_cases, run_timing, sum_within, timing_gate,
    translation_error, AccuracyGate, BenchRun, BenchSolver, BestfitSolver, CaseOutcome, CaseResult, Cloud, GateFailure,
    Hardware, PoseError, SolverFailure, StubSolver, TimingGate, TimingResult, MAX_DEFECT, ROTATION_TOL_RAD,
    TIMING_LIMIT, TRANSLATION_TOL_M,
};
use bench::results::{read_results, results_json, write_results, Provenance, ReadError, RESULTS_FORMAT};
use fid_align_solve::{Metric, StopCriteria};
use fid_kci::kci::json::{to_canonical, Json};
use fid_types::Digest;

// ------------------------------------------------------------------ the manifest

fn manifest() -> String {
    let file = format!("{}/fixtures/aln/bfit/bench-v1/manifest.json", fid_testkit::WORKSPACE_ROOT);
    let text = String::from_utf8(std::fs::read(file).unwrap()).unwrap();
    assert!(!text.contains('\r'), "LF line endings");
    text
}

/// Every value of `"key": <value>` in document order (strings unquoted).
fn values(text: &str, key: &str) -> Vec<String> {
    let pat = format!("\"{key}\": ");
    let mut out = Vec::new();
    let mut rest = text;
    while let Some(at) = rest.find(&pat) {
        rest = &rest[at + pat.len()..];
        let v = if let Some(r) = rest.strip_prefix('"') {
            r[..r.find('"').unwrap()].to_string()
        } else {
            rest[..rest.find(|c: char| !c.is_ascii_digit()).unwrap()].to_string()
        };
        out.push(v);
    }
    out
}

fn kernel_version() -> String {
    env!("CARGO_PKG_VERSION").to_string()
}

fn provenance(corpus: &Corpus, timing: &Digest) -> Provenance {
    Provenance {
        corpus_digest: corpus.digest(),
        timing_digest: *timing,
        seed: corpus.seed(),
        kernel_version: kernel_version(),
    }
}

fn expected_timing_digest() -> Digest {
    let m = manifest();
    let d = values(&m, "digest");
    assert_eq!(d.len(), CASES as usize + 1, "12 case digests then the timing digest");
    Digest::parse(&d[CASES as usize]).unwrap()
}

// ------------------------------------------------------------------ realised-data helpers

fn angle_of(r: &[[f64; 3]; 3]) -> f64 {
    let (s0, s1, s2) = (r[2][1] - r[1][2], r[0][2] - r[2][0], r[1][0] - r[0][1]);
    let s = fid_num::f::sqrt((s0 * s0 + s1 * s1) + s2 * s2).unwrap() * 0.5;
    let c = (((r[0][0] + r[1][1]) + r[2][2]) - 1.0) * 0.5;
    fid_num::f::atan2(s, c).unwrap()
}

fn norm(v: &[f64; 3]) -> f64 {
    fid_num::f::sqrt((v[0] * v[0] + v[1] * v[1]) + v[2] * v[2]).unwrap()
}

fn check_basin(case: &BenchCase) {
    let p = case.true_pose();
    // REQ-002 on the realised pose: rotation at most 2 degrees, translation at most 1 % of the
    // bounding-box diagonal, recomputed here from the mesh's own bounding box.
    let angle = angle_of(&p.r);
    assert!(angle <= 2.0 * PI / 180.0, "{}: angle {angle}", case.id());
    assert!(angle > 0.0, "{}: a non-trivial rotation", case.id());
    let bb = case.reference().aabb().unwrap();
    let e = [bb.max()[0] - bb.min()[0], bb.max()[1] - bb.min()[1], bb.max()[2] - bb.min()[2]];
    let diag = norm(&e);
    assert_eq!(diag.to_bits(), case.diagonal().to_bits(), "{}: diagonal", case.id());
    assert!(norm(&p.t) <= 0.01 * diag, "{}: |t| {} vs diag {diag}", case.id(), norm(&p.t));
    assert!(
        bench::harness::orthonormality_defect(&p.r) <= 4.0 * bench::harness::U,
        "{}: R is a rounded rotation",
        case.id()
    );
}

fn check_noise(case: &BenchCase) {
    // REQ-001 on the realised data: the noisy cloud is the clean one displaced by a Gaussian
    // of standard deviation 10 um. The RMS displacement over 50,000 points has a relative
    // standard error of about 1 / sqrt(2 * 50,000) = 0.32 %; 2 % is more than 6 of those.
    let (m, n) = (case.measured(), case.noisy());
    assert_eq!(m.len(), n.len());
    let mut sum_sq = 0.0;
    for i in 0..m.len() {
        let d = [n[i][0] - m[i][0], n[i][1] - m[i][1], n[i][2] - m[i][2]];
        sum_sq += (d[0] * d[0] + d[1] * d[1]) + d[2] * d[2];
    }
    let rms = fid_num::f::sqrt(sum_sq / m.len() as f64).unwrap();
    assert!((0.98 * NOISE_SIGMA_M..=1.02 * NOISE_SIGMA_M).contains(&rms), "{}: realised rms {rms}", case.id());
}

// ------------------------------------------------------------------ AC-1, REQ-001, REQ-002

#[test]
fn ac1_corpus_digest_matches_the_independent_reference_and_the_data_meets_req001_req002() {
    let m = manifest();
    assert_eq!(values(&m, "format"), ["fid.aln.bfit.bench/v1"]);
    assert_eq!(values(&m, "seed"), ["7"]);
    let corpus = generate(DEFAULT_SEED).unwrap();
    let digests = values(&m, "digest");
    let ids = values(&m, "id");
    let verts = values(&m, "vertices");
    let tris = values(&m, "triangles");
    assert_eq!(corpus.cases().len(), CASES as usize);
    for (k, c) in corpus.cases().iter().enumerate() {
        assert_eq!(c.id(), ids[k]);
        assert_eq!(c.digest().as_str(), digests[k], "case {}", c.id());
        assert_eq!(c.vertices().len().to_string(), verts[k]);
        assert_eq!(c.triangles().len().to_string(), tris[k]);
    }
    assert_eq!(corpus.digest().as_str(), values(&m, "corpus_digest")[0]);

    // REQ-001: 12 meshes, 4 per family, 50,000 points per cloud; closed solids for the
    // prismatic and cylinder families, an open oriented patch for the freeform family.
    for f in Family::ALL {
        assert_eq!(corpus.cases().iter().filter(|c| c.family() == f).count(), PER_FAMILY as usize);
    }
    for c in corpus.cases() {
        assert_eq!(c.measured().len(), CLOUD_POINTS);
        assert_eq!(c.noisy().len(), CLOUD_POINTS);
        let facts = c.reference().facts();
        assert_eq!(facts.degenerate, 0);
        assert!(facts.oriented, "{}", c.id());
        assert_eq!(facts.components, 1, "{}", c.id());
        match c.family() {
            Family::Freeform => assert!(!facts.closed && facts.boundary_edges == 4 * 32),
            _ => assert!(facts.closed, "{}", c.id()),
        }
        check_basin(c);
        check_noise(c);
    }
    // The same seed gives the same bytes; another seed does not.
    assert_eq!(generate(DEFAULT_SEED).unwrap().digest(), corpus.digest());
}

#[test]
fn another_seed_gives_another_corpus() {
    let a = generate(8).unwrap();
    assert_ne!(a.digest().as_str(), values(&manifest(), "corpus_digest")[0]);
}

// ------------------------------------------------------------------ AC-2, AC-3, AC-5

fn runs(corpus: &Corpus) -> (BenchRun, BenchRun) {
    let exact = run(&mut StubSolver { bias_m: 0.0 }, corpus, None);
    let biased = run(&mut StubSolver { bias_m: 2e-9 }, corpus, None);
    (exact, biased)
}

#[test]
fn ac2_ac3_ac5_stub_runs_gate_statistics_and_results_file() {
    let corpus = generate(DEFAULT_SEED).unwrap();
    let (exact, biased) = runs(&corpus);

    // AC-2: the exact stub passes; every noise-free case was checked twice.
    assert!(exact.gate.passed());
    assert_eq!(exact.gate.cases, 12);
    assert_eq!(exact.gate.checks, 24);
    for c in &exact.clean {
        let CaseOutcome::Solved(e) = &c.outcome else { panic!("{} not solved", c.id) };
        assert_eq!(e.translation_m, 0.0, "{}", c.id);
        assert!(e.translation_bound_m < 1e-15 && e.rotation_rad < 1e-15 && e.rotation_bound_rad < 1e-12, "{e:?}");
    }
    // AC-2: a 2e-9 m translation bias fails every case and names it, for translation only.
    assert!(!biased.gate.passed());
    assert_eq!(biased.gate.checks, 24);
    let named: Vec<&str> = biased.gate.failures.iter().map(|f| f.id.as_str()).collect();
    let all: Vec<&str> = corpus.cases().iter().map(BenchCase::id).collect();
    assert_eq!(named, all);
    for f in &biased.gate.failures {
        assert_eq!(f.reasons, ["translation"]);
    }
    for c in &biased.clean {
        let CaseOutcome::Solved(e) = &c.outcome else { panic!() };
        assert!((e.translation_m - 2e-9).abs() < 1e-15, "{}: {}", c.id, e.translation_m);
    }

    // AC-3: per family, mean and max of both errors over the noisy cases, no pass/fail field.
    assert_eq!(exact.noisy.len(), 3);
    for (f, s) in Family::ALL.iter().zip(&biased.noisy) {
        assert_eq!(s.family, *f);
        assert_eq!((s.cases, s.solved), (4, 4));
        assert!(s.solver_failures.is_empty());
        let (tm, tx) = (s.translation_mean_m.unwrap(), s.translation_max_m.unwrap());
        assert!((tm - 2e-9).abs() < 1e-15 && (tx - 2e-9).abs() < 1e-15 && tm <= tx);
        assert!(s.rotation_mean_rad.unwrap() <= s.rotation_max_rad.unwrap());
    }
    let timing = expected_timing_digest();
    let prov = provenance(&corpus, &timing);
    let doc = results_json(&prov, &[exact.clone(), biased.clone()]);
    let Json::Obj(top) = &doc else { panic!() };
    let Json::Arr(run_docs) = &top.iter().find(|(k, _)| k == "runs").unwrap().1 else { panic!() };
    for r in run_docs {
        let Json::Obj(r) = r else { panic!() };
        let Json::Arr(noisy) = &r.iter().find(|(k, _)| k == "noisy").unwrap().1 else { panic!() };
        assert_eq!(noisy.len(), 3);
        for fam in noisy {
            let Json::Obj(fam) = fam else { panic!() };
            let mut keys: Vec<&str> = fam.iter().map(|(k, _)| k.as_str()).collect();
            keys.sort_unstable();
            assert_eq!(
                keys,
                [
                    "cases",
                    "family",
                    "rotation_max_rad",
                    "rotation_mean_rad",
                    "solved",
                    "solver_failures",
                    "translation_max_m",
                    "translation_mean_m"
                ],
                "no pass/fail field for noisy statistics"
            );
        }
    }

    // AC-5: the results file holds the corpus digest, the algorithm IDs and the kernel
    // version, and reads back (the writer never emits what the reader refuses).
    let target = std::path::PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("aln-bfit-bench-results.json");
    let bytes = write_results(&target, &prov, &[exact, biased]).unwrap();
    let on_disk = std::fs::read(&target).unwrap();
    assert_eq!(on_disk, bytes);
    let summary = read_results(&on_disk).unwrap();
    assert_eq!(summary.corpus_digest, corpus.digest());
    assert_eq!(summary.corpus_digest.as_str(), values(&manifest(), "corpus_digest")[0]);
    let ids: Vec<String> = summary.algorithms.iter().map(ToString::to_string).collect();
    assert_eq!(ids, ["bench.stub.exact@1.0.0", "bench.stub.biased@1.0.0"]);
    assert_eq!(summary.kernel_version, kernel_version());
    assert_eq!(summary.seed, 7);
    assert_eq!(to_canonical(&summary.document).unwrap(), on_disk);
    let text = String::from_utf8(on_disk).unwrap();
    assert!(text.contains("\"format\":\"fid.aln.bfit.bench.results/1\""));
    assert!(text.contains("\"translation_tol_m\":\"1e-9\""), "the gate's tolerances are recorded");
    assert!(text.contains("\"verdict\":\"pass\"") && text.contains("\"verdict\":\"fail\""));
}

// ------------------------------------------------------------------ AC-4, REQ-005

#[test]
fn ac4_timing_case_sizes_digest_and_wall_time() {
    let case = generate_timing(DEFAULT_SEED).unwrap();
    assert_eq!(case.measured().len(), 1_000_000);
    assert_eq!(case.triangles().len(), 1_000_000);
    assert_eq!(case.reference().triangle_count(), 1_000_000);
    assert_eq!(TIMING_SIZE, 1_000_000);
    assert!(case.noisy().is_empty());
    check_basin(&case);
    let m = manifest();
    assert_eq!(values(&m, "points"), ["1000000"]);
    assert_eq!(timing_digest(DEFAULT_SEED, &case), expected_timing_digest());

    let result = run_timing(&mut StubSolver { bias_m: 0.0 }, &case, &Hardware::Unqualified);
    assert_eq!((result.points, result.triangles), (1_000_000, 1_000_000));
    assert_eq!(result.gate, TimingGate::NotRun { reason: "hardware_not_reference" });
    assert!(!result.gate.is_provisional());
    assert!(matches!(result.outcome, CaseOutcome::Solved(_)));
    let mut r = BenchRun {
        algorithm: "bench.stub.exact@1.0.0".to_string(),
        clean: Vec::new(),
        gate: accuracy_gate(&[]),
        noisy: family_stats(&[]),
        timing: Some(result.clone()),
    };
    let prov = Provenance {
        corpus_digest: Digest::parse(&values(&m, "corpus_digest")[0]).unwrap(),
        timing_digest: expected_timing_digest(),
        seed: 7,
        kernel_version: kernel_version(),
    };
    let text = String::from_utf8(to_canonical(&results_json(&prov, &[r.clone()])).unwrap()).unwrap();
    assert!(text.contains("\"points\":\"1000000\"") && text.contains("\"triangles\":\"1000000\""));
    assert!(text.contains(&format!("\"wall_time_ns\":\"{}\"", result.wall.as_nanos())), "the wall time is recorded");
    // Not evaluated: provisional is not applicable, and the wall time is not a claim (D-045).
    assert!(text.contains("\"gate\":\"not_run:hardware_not_reference\""));
    assert!(text.contains("\"provisional\":\"not_applicable\""));
    assert!(text.contains("\"wall_time_basis\":\"environment_dependent_not_a_claim\""));
    assert!(text.contains("\"timed_scope\":\"stub_return\""));
    read_results(text.as_bytes()).unwrap();
    // A claimed reference machine evaluates the gate, labelled provisional.
    r.timing =
        Some(run_timing(&mut StubSolver { bias_m: 0.0 }, &case, &Hardware::ClaimedReference { id: "ref-1".into() }));
    let text = String::from_utf8(to_canonical(&results_json(&prov, &[r])).unwrap()).unwrap();
    assert!(text.contains("\"hardware_claim\":\"ref-1\"") && text.contains("\"provisional\":\"true\""));
    read_results(text.as_bytes()).unwrap();
}

#[test]
fn timing_gate_boundaries() {
    let hw = Hardware::ClaimedReference { id: "ref-1".to_string() };
    assert_eq!(TIMING_LIMIT, Duration::from_secs(5));
    assert_eq!(timing_gate(Duration::from_secs(5), &hw), TimingGate::Pass { hardware: "ref-1".into() });
    assert_eq!(
        timing_gate(Duration::from_secs(5) + Duration::from_nanos(1), &hw),
        TimingGate::Fail { hardware: "ref-1".into() }
    );
    assert!(timing_gate(Duration::ZERO, &hw).is_provisional());
    assert!(timing_gate(Duration::from_secs(9), &hw).is_provisional());
    assert_eq!(
        timing_gate(Duration::from_secs(9), &Hardware::Unqualified),
        TimingGate::NotRun { reason: "hardware_not_reference" }
    );
}

// ------------------------------------------------------------------ gate boundaries and refusals

fn solved(t: f64, tb: f64, r: f64, rb: f64) -> CaseOutcome {
    CaseOutcome::Solved(PoseError {
        translation_m: t,
        translation_bound_m: tb,
        rotation_rad: r,
        rotation_bound_rad: rb,
    })
}

fn result(id: &str, family: Family, outcome: CaseOutcome) -> CaseResult {
    CaseResult { id: id.to_string(), family, outcome }
}

#[test]
fn sum_within_is_exact_at_the_limit() {
    let tol = TRANSLATION_TOL_M;
    assert!(sum_within(tol, 0.0, tol));
    assert!(sum_within(0.0, tol, tol));
    assert!(!sum_within(f64::from_bits(tol.to_bits() + 1), 0.0, tol));
    // 1e-9 + 2^-200 rounds to 1e-9 but exceeds it: refused.
    let tiny = 2f64.powi(-200);
    assert_eq!(tol + tiny, tol);
    assert!(!sum_within(tol, tiny, tol));
    // A sum that rounds up onto the limit from below passes only when it is truly below.
    let below = f64::from_bits(tol.to_bits() - 1);
    assert!(sum_within(below, tiny, tol));
    assert!(sum_within(0.5e-9, 0.5e-9, tol));
}

#[test]
fn accuracy_gate_boundaries_reasons_and_counts() {
    let next = |x: f64| f64::from_bits(x.to_bits() + 1);
    let rs = [
        result("at-limit", Family::Prismatic, solved(TRANSLATION_TOL_M, 0.0, ROTATION_TOL_RAD, 0.0)),
        result("t-over", Family::Prismatic, solved(next(TRANSLATION_TOL_M), 0.0, 0.0, 0.0)),
        result("r-over", Family::Freeform, solved(0.0, 0.0, next(ROTATION_TOL_RAD), 0.0)),
        result("bound-over", Family::Freeform, solved(0.5e-9, next(0.5e-9), 0.0, 0.0)),
        result("both", Family::Cylinder, solved(1.0, 0.0, 1e-3, 0.0)),
        result("refused", Family::Cylinder, CaseOutcome::Failed { code: "not_converged".to_string() }),
    ];
    let g = accuracy_gate(&rs);
    assert!(!g.passed());
    assert_eq!((g.cases, g.checks), (6, 10));
    let want = [
        ("t-over", vec!["translation"]),
        ("r-over", vec!["rotation"]),
        ("bound-over", vec!["translation"]),
        ("both", vec!["translation", "rotation"]),
        ("refused", vec!["solver_failed:not_converged"]),
    ];
    let got: Vec<(&str, Vec<&str>)> =
        g.failures.iter().map(|f| (f.id.as_str(), f.reasons.iter().map(String::as_str).collect())).collect();
    assert_eq!(got, want);
    // Only the at-limit case: passes.
    assert!(accuracy_gate(&rs[..1]).passed());
    // Nothing checked is never a pass.
    let empty = accuracy_gate(&[]);
    assert_eq!(empty, AccuracyGate { cases: 0, checks: 0, failures: Vec::<GateFailure>::new() });
    assert!(!empty.passed());
}

fn first_case() -> BenchCase {
    generate(DEFAULT_SEED).unwrap().cases()[0].clone()
}

#[test]
fn measure_refuses_bad_poses_with_their_codes() {
    let case = first_case();
    let c = bench::harness::centroid(case.measured());
    let truth = *case.true_pose();
    let code = |p: &Pose| match measure(p, &case, &c) {
        CaseOutcome::Failed { code } => code,
        CaseOutcome::Solved(e) => panic!("solved: {e:?}"),
    };
    let mut nan = truth;
    nan.t[1] = f64::NAN;
    assert_eq!(code(&nan), "non_finite_pose");
    let mut inf = truth;
    inf.r[2][2] = f64::INFINITY;
    assert_eq!(code(&inf), "non_finite_pose");
    let mut scaled = truth;
    for row in scaled.r.iter_mut() {
        for x in row.iter_mut() {
            *x *= 0.5;
        }
    }
    assert_eq!(code(&scaled), "non_orthonormal_pose");
    // Defect just above 2^-40 is refused; a rounded rotation is accepted.
    let mut skew = truth;
    skew.r[0][0] += 4.0 * MAX_DEFECT;
    assert_eq!(code(&skew), "non_orthonormal_pose");
    // A half-turn about z is orthonormal but beyond the bounded range.
    let mut flip = truth;
    flip.r = [[-1.0, 0.0, 0.0], [0.0, -1.0, 0.0], [0.0, 0.0, 1.0]];
    assert_eq!(code(&flip), "rotation_out_of_range");
    // An overflowing translation error is a numeric failure, not a pass.
    let mut far = truth;
    far.t = [1e300, 1e300, 1e300];
    assert!(code(&far).starts_with("numeric:"), "{}", code(&far));
    assert!(matches!(measure(&truth, &case, &c), CaseOutcome::Solved(_)));
}

#[test]
fn error_measures_are_invariant_to_the_measured_origin() {
    // A pure rotation error about the centroid c moves c by nothing: the translation error is
    // zero there up to rounding, wherever the frame origin is, and the angle is reported.
    let id = Pose { r: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]], t: [0.0; 3] };
    // The 7-24-25 rotation about z: cos 24/25, sin 7/25 (each rounded once).
    let (cz, sz) = (0.96f64, 0.28f64);
    let r = [[cz, -sz, 0.0], [sz, cz, 0.0], [0.0, 0.0, 1.0]];
    for c in [[0.0, 0.0, 0.0], [10.0, -3.0, 2.5], [1e3, 1e3, -1e3]] {
        // est: x -> R (x - c) + c.
        let rc = [r[0][0] * c[0] + r[0][1] * c[1], r[1][0] * c[0] + r[1][1] * c[1], c[2]];
        let est = Pose { r, t: [c[0] - rc[0], c[1] - rc[1], c[2] - rc[2]] };
        let (te, tb) = translation_error(&est, &id, &c).unwrap();
        assert!(te <= 1e-12, "centre {c:?}: {te}");
        assert!(tb <= 1e-11, "centre {c:?}: bound {tb}");
        let (re, rb) = rotation_error(&est, &id).unwrap();
        // atan(7/24) = 0.283794109208327845625703234205... (series, 50 digits); the
        // literal is the nearest double.
        assert!((re - 0.28379410920832787).abs() <= 1e-15 + rb, "{re}");
        assert!(rb <= 1e-11, "{rb}");
    }
    // A pure translation offset gives that distance at every centroid.
    let est = Pose { r: id.r, t: [3e-9, 4e-9, 0.0] };
    for c in [[0.0, 0.0, 0.0], [5.0, 5.0, 5.0]] {
        // Away from the origin the images carry the rounding of R c + t (about 1e-15 at
        // |c| = 5 m); the reported bound covers it.
        let (te, tb) = translation_error(&est, &id, &c).unwrap();
        assert!((te - 5e-9).abs() <= tb + 1e-23, "{te} (bound {tb})");
        assert!(tb <= 1e-13, "{tb}");
    }
}

/// A solver that refuses one case and returns the truth otherwise.
struct Picky;

impl BenchSolver for Picky {
    fn algorithm_id(&self) -> &str {
        "bench.stub.picky@1.0.0"
    }

    fn timed_scope(&self) -> &str {
        "stub_return"
    }

    fn solve(&mut self, case: &BenchCase, cloud: Cloud) -> Result<Pose, SolverFailure> {
        if case.family() == Family::Cylinder && cloud == Cloud::Noisy {
            return Err(SolverFailure { code: "not_converged".to_string() });
        }
        Ok(*case.true_pose())
    }
}

#[test]
fn family_statistics_list_failures_and_never_invent_values() {
    let rs = [
        result("p0", Family::Prismatic, solved(1e-6, 0.0, 2e-6, 0.0)),
        result("p1", Family::Prismatic, solved(3e-6, 0.0, 1e-6, 0.0)),
        result("c0", Family::Cylinder, CaseOutcome::Failed { code: "not_converged".to_string() }),
    ];
    let s = family_stats(&rs);
    assert_eq!(s.len(), 3);
    assert_eq!((s[0].cases, s[0].solved), (2, 2));
    assert_eq!(s[0].translation_mean_m, Some(2e-6));
    assert_eq!(s[0].translation_max_m, Some(3e-6));
    assert_eq!(s[0].rotation_mean_rad, Some(1.5e-6));
    assert_eq!(s[0].rotation_max_rad, Some(2e-6));
    assert_eq!((s[1].cases, s[1].solved), (0, 0));
    assert_eq!(s[1].translation_mean_m, None);
    assert_eq!((s[2].cases, s[2].solved), (1, 0));
    assert_eq!(s[2].solver_failures, [("c0".to_string(), "not_converged".to_string())]);
    assert_eq!(s[2].rotation_max_rad, None);
    let text = String::from_utf8(
        to_canonical(&results_json(
            &Provenance {
                corpus_digest: Digest::parse(&values(&manifest(), "corpus_digest")[0]).unwrap(),
                timing_digest: expected_timing_digest(),
                seed: 7,
                kernel_version: kernel_version(),
            },
            &[BenchRun {
                algorithm: "bench.stub.picky@1.0.0".into(),
                clean: Vec::new(),
                gate: accuracy_gate(&[]),
                noisy: s,
                timing: None,
            }],
        ))
        .unwrap(),
    )
    .unwrap();
    assert!(text.contains("\"translation_mean_m\":\"none\""));
    assert!(text.contains("\"solver_failures\":[{\"code\":\"not_converged\",\"id\":\"c0\"}]"));
    assert!(text.contains("\"timing\":{\"reason\":\"no_timing_case\",\"status\":\"not_run\"}"));
    assert!(text.contains("\"verdict\":\"fail\""), "an empty gate is not a pass");
}

#[test]
fn a_refusing_solver_is_reported_not_dropped() {
    let corpus = generate(DEFAULT_SEED).unwrap();
    let r = run(&mut Picky, &corpus, None);
    assert!(r.gate.passed(), "noise-free cases were all solved");
    let cyl = &r.noisy[2];
    assert_eq!((cyl.cases, cyl.solved), (4, 0));
    let failed: Vec<&str> = cyl.solver_failures.iter().map(|(id, _)| id.as_str()).collect();
    assert_eq!(failed, ["cylinder-0", "cylinder-1", "cylinder-2", "cylinder-3"]);
    assert_eq!(cyl.translation_mean_m, None);
}

// ------------------------------------------------------------------ seeds and writing

#[test]
fn seeds_have_one_spelling() {
    assert_eq!(parse_seed("7").unwrap(), 7);
    assert_eq!(parse_seed("0").unwrap(), 0);
    assert_eq!(parse_seed("18446744073709551615").unwrap(), u64::MAX);
    let reason = |t: &str| match parse_seed(t) {
        Err(BenchError::InvalidSeed { text, reason }) => {
            assert_eq!(text, t);
            reason
        }
        other => panic!("{t:?}: {other:?}"),
    };
    assert_eq!(reason(""), "empty");
    assert_eq!(reason("+7"), "not_decimal_digits");
    assert_eq!(reason("-1"), "not_decimal_digits");
    assert_eq!(reason(" 7"), "not_decimal_digits");
    assert_eq!(reason("7\n"), "not_decimal_digits");
    assert_eq!(reason("0x7"), "not_decimal_digits");
    assert_eq!(reason("07"), "leading_zero");
    assert_eq!(reason("00"), "leading_zero");
    assert_eq!(reason("18446744073709551616"), "out_of_range");
    assert_eq!(BenchError::InvalidSeed { text: String::new(), reason: "empty" }.code(), "invalid_seed");
}

fn tiny_prov() -> Provenance {
    Provenance {
        corpus_digest: Digest::parse(&values(&manifest(), "corpus_digest")[0]).unwrap(),
        timing_digest: expected_timing_digest(),
        seed: 7,
        kernel_version: kernel_version(),
    }
}

fn tiny_run() -> BenchRun {
    let clean = vec![result("p0", Family::Prismatic, solved(0.0, 1e-17, 0.0, 1e-14))];
    BenchRun {
        algorithm: "bench.stub.exact@1.0.0".to_string(),
        gate: accuracy_gate(&clean),
        clean,
        noisy: family_stats(&[]),
        timing: None,
    }
}

#[test]
fn write_failed_names_the_target() {
    let dir = std::path::PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("no-such-dir-aln-bfit-bench");
    let _ = std::fs::remove_dir_all(&dir);
    let target = dir.join("results.json");
    match write_results(&target, &tiny_prov(), &[tiny_run()]) {
        Err(e @ BenchError::WriteFailed { .. }) => {
            assert_eq!(e.code(), "write_failed");
            let BenchError::WriteFailed { target: t, reason } = e else { unreachable!() };
            assert_eq!(t, target.display().to_string());
            assert!(!reason.is_empty());
        }
        other => panic!("{other:?}"),
    }
    assert!(!target.exists());
}

#[test]
fn the_writer_refuses_what_the_reader_would_refuse() {
    let dir = std::path::PathBuf::from(env!("CARGO_TARGET_TMPDIR"));
    let target = dir.join("aln-bfit-bench-unreadable.json");
    let _ = std::fs::remove_file(&target);
    let mut bad_id = tiny_run();
    bad_id.algorithm = "Not An ID".to_string();
    let mut bad_code = tiny_run();
    bad_code.clean = vec![result("p0", Family::Prismatic, CaseOutcome::Failed { code: "boom\u{7}".to_string() })];
    bad_code.gate = accuracy_gate(&bad_code.clean);
    let cases = [
        (bad_id, "would_not_read_back:Malformed { field: \"algorithms\" }"),
        (bad_code, "would_not_read_back:ControlCharacter"),
    ];
    for (run, want) in cases {
        match write_results(&target, &tiny_prov(), &[run]) {
            Err(BenchError::WriteFailed { reason, .. }) => assert!(reason.starts_with(want), "{reason}"),
            other => panic!("{other:?}"),
        }
        assert!(!target.exists(), "nothing is written");
    }
    let mut bad_version = tiny_prov();
    bad_version.kernel_version = "1.0".to_string();
    assert!(matches!(write_results(&target, &bad_version, &[tiny_run()]), Err(BenchError::WriteFailed { .. })));
    assert!(!target.exists());
    // A good document is written and reads back.
    let bytes = write_results(&target, &tiny_prov(), &[tiny_run()]).unwrap();
    assert_eq!(std::fs::read(&target).unwrap(), bytes);
    read_results(&bytes).unwrap();
}

#[test]
fn a_hand_built_gate_cannot_override_the_clean_results() {
    // A forged pass next to a failing noise-free case: the writer recomputes the gate.
    let mut forged = tiny_run();
    forged.clean = vec![result("p0", Family::Prismatic, solved(2e-9, 0.0, 0.0, 0.0))];
    forged.gate = AccuracyGate { cases: 1, checks: 2, failures: Vec::new() };
    assert!(forged.gate.passed());
    let text = String::from_utf8(to_canonical(&results_json(&tiny_prov(), &[forged])).unwrap()).unwrap();
    assert!(text.contains("\"verdict\":\"fail\"") && !text.contains("\"verdict\":\"pass\""), "{text}");
    assert!(text.contains("\"failures\":[{\"id\":\"p0\",\"reasons\":[\"translation\"]}]"));
    // The verdict is labelled with the unverified rules it rests on.
    assert!(text.contains("\"provisional_rules\":[\"REQ-ALN.BFIT.BENCH-003\",\"max_orthonormality_defect\"]"));
}

// ------------------------------------------------------------------ the reader

fn good_bytes() -> Vec<u8> {
    to_canonical(&results_json(&tiny_prov(), &[tiny_run()])).unwrap()
}

fn replace(bytes: &[u8], from: &str, to: &str) -> Vec<u8> {
    let t = String::from_utf8(bytes.to_vec()).unwrap();
    assert!(t.contains(from), "{from}");
    t.replacen(from, to, 1).into_bytes()
}

/// A one-run document with a timing block whose gate was not evaluated.
fn timed_bytes() -> Vec<u8> {
    let mut r = tiny_run();
    r.timing = Some(TimingResult {
        points: 1,
        triangles: 1,
        wall: Duration::from_nanos(5),
        scope: "stub_return".to_string(),
        outcome: solved(0.0, 0.0, 0.0, 0.0),
        gate: TimingGate::NotRun { reason: "hardware_not_reference" },
    });
    to_canonical(&results_json(&tiny_prov(), &[r])).unwrap()
}

#[test]
fn reader_accepts_what_the_writer_emits_and_refuses_everything_else() {
    let good = good_bytes();
    let s = read_results(&good).unwrap();
    assert_eq!(s.kernel_version, kernel_version());
    assert_eq!(s.algorithms.len(), 1);

    let mut bom = vec![0xEF, 0xBB, 0xBF];
    bom.extend_from_slice(&good);
    assert_eq!(read_results(&bom), Err(ReadError::ByteOrderMark));

    let ctl = replace(&good, "bench.stub.exact@1.0.0\"", "bench.stub.exact@1.0.0\u{1}\"");
    assert!(matches!(read_results(&ctl), Err(ReadError::ControlCharacter { .. })), "{:?}", read_results(&ctl));
    let esc = replace(&good, "\"p0\"", "\"p\\u00010\"");
    assert!(matches!(read_results(&esc), Err(ReadError::ControlCharacter { .. })), "{:?}", read_results(&esc));
    let del = replace(&good, "\"p0\"", "\"p\u{7f}0\"");
    assert!(matches!(read_results(&del), Err(ReadError::ControlCharacter { .. })));

    let spaced = replace(&good, "{\"algorithms\"", "{ \"algorithms\"");
    assert!(matches!(read_results(&spaced), Err(ReadError::Syntax { .. })), "{:?}", read_results(&spaced));
    // Reordered keys and a duplicate key parse but are not canonical.
    let t = String::from_utf8(good.clone()).unwrap();
    let cd_at = t.find("\"corpus_digest\":").unwrap();
    let fmt_at = t.find("\"format\":").unwrap();
    let ver_at = t.find("\"kernel_version\":").unwrap();
    let (cd, fmt) = (&t[cd_at..fmt_at], &t[fmt_at..ver_at]);
    let swapped = t.replacen(&format!("{cd}{fmt}"), &format!("{fmt}{cd}"), 1);
    assert_ne!(swapped, t);
    assert_eq!(read_results(swapped.as_bytes()), Err(ReadError::NotCanonical));
    let doubled = t.replacen(fmt, &format!("{fmt}{fmt}"), 1);
    assert_eq!(read_results(doubled.as_bytes()), Err(ReadError::NotCanonical));

    let trailing = [good.as_slice(), b"\n"].concat();
    assert!(matches!(read_results(&trailing), Err(ReadError::Syntax { what: "trailing_bytes", .. })));
    assert!(matches!(read_results(b""), Err(ReadError::Syntax { what: "unexpected_end", .. })));
    assert!(matches!(read_results(b"7"), Err(ReadError::Syntax { what: "unexpected_byte", .. })));

    let v2 = replace(&good, RESULTS_FORMAT, "fid.aln.bfit.bench.results/2");
    assert_eq!(read_results(&v2), Err(ReadError::UnsupportedFormat { found: "fid.aln.bfit.bench.results/2".into() }));
    let bad_digest = replace(&good, "\"corpus_digest\":\"sha256:", "\"corpus_digest\":\"sha1:");
    assert_eq!(read_results(&bad_digest), Err(ReadError::Malformed { field: "corpus_digest" }));
    let bad_version =
        replace(&good, &format!("\"kernel_version\":\"{}\"", kernel_version()), "\"kernel_version\":\"01.0.0\"");
    assert_eq!(read_results(&bad_version), Err(ReadError::Malformed { field: "kernel_version" }));
    let bad_seed = replace(&good, "\"seed\":\"7\"", "\"seed\":\"07\"");
    assert_eq!(read_results(&bad_seed), Err(ReadError::Malformed { field: "seed" }));
    let bad_alg = replace(&good, "\"algorithms\":[\"bench.stub.exact@1.0.0\"]", "\"algorithms\":[\"stub\"]");
    assert_eq!(read_results(&bad_alg), Err(ReadError::Malformed { field: "algorithms" }));
    let no_alg = replace(&good, "\"algorithms\":[\"bench.stub.exact@1.0.0\"]", "\"algorithms\":[]");
    assert_eq!(read_results(&no_alg), Err(ReadError::Malformed { field: "algorithms" }));
    let missing = replace(&good, &format!("\"kernel_version\":\"{}\",", kernel_version()), "");
    assert_eq!(read_results(&missing), Err(ReadError::Missing { field: "kernel_version" }));

    // Syntax refusals, each with its reason.
    let what = |b: &[u8]| match read_results(b) {
        Err(ReadError::Syntax { what, .. }) => what,
        other => panic!("{:?}: {other:?}", String::from_utf8_lossy(b)),
    };
    assert_eq!(what(br#"{"a"}"#), "expected_colon");
    assert_eq!(what(br#"{7:"a"}"#), "expected_string");
    assert_eq!(what(br#"["a"x"#), "bad_array");
    assert_eq!(what(br#"{"a":"b"x"#), "bad_object");
    assert_eq!(what(br#""\q""#), "bad_escape");
    assert_eq!(what(br#""\u0041""#), "bad_escape");
    assert_eq!(what(br#""\u00zz""#), "bad_escape");
    assert_eq!(what(b"\"\xff\""), "invalid_utf8");
    assert_eq!(what(br#"["a""#), "unexpected_end");
    // Well-formed but not a results document.
    assert_eq!(read_results(b"[]"), Err(ReadError::Malformed { field: "format" }));
    assert_eq!(read_results(br#"{"a":"b"}"#), Err(ReadError::Missing { field: "format" }));

    // Per-run fields: each one missing or inconsistent is refused, naming the run and field.
    let timed = timed_bytes();
    read_results(&timed).unwrap();
    let missing = |from: &str, field: &'static str| {
        assert_eq!(read_results(&replace(&timed, from, "")), Err(ReadError::RunMissing { run: 0, field }), "{from}");
    };
    let malformed = |from: &str, to: &str, field: &'static str| {
        assert_eq!(read_results(&replace(&timed, from, to)), Err(ReadError::RunMalformed { run: 0, field }), "{from}");
    };
    missing("\"algorithm\":\"bench.stub.exact@1.0.0\",", "algorithm");
    malformed("\"algorithm\":\"bench.stub.exact@1.0.0\",", "\"algorithm\":\"bench.stub.other@1.0.0\",", "algorithm");
    let renamed = replace(&timed, "\"gate\":{\"cases\"", "\"gatx\":{\"cases\"");
    assert_eq!(read_results(&renamed), Err(ReadError::RunMissing { run: 0, field: "gate" }));
    missing(",\"verdict\":\"pass\"", "gate.verdict");
    malformed("\"verdict\":\"pass\"", "\"verdict\":\"fail\"", "gate.verdict");
    malformed("\"verdict\":\"pass\"", "\"verdict\":\"maybe\"", "gate.verdict");
    missing(",\"translation_tol_m\":\"1e-9\"", "gate.translation_tol_m");
    malformed("\"translation_tol_m\":\"1e-9\"", "\"translation_tol_m\":\"1e-8\"", "gate.translation_tol_m");
    missing("\"rotation_tol_rad\":\"1e-9\",", "gate.rotation_tol_rad");
    let defect = format!("\"max_orthonormality_defect\":\"{:e}\",", MAX_DEFECT);
    missing(&defect, "gate.max_orthonormality_defect");
    malformed(&defect, "\"max_orthonormality_defect\":\"1e-6\",", "gate.max_orthonormality_defect");
    let rules = "\"provisional_rules\":[\"REQ-ALN.BFIT.BENCH-003\",\"max_orthonormality_defect\"],";
    missing(rules, "gate.provisional_rules");
    malformed(rules, "\"provisional_rules\":[],", "gate.provisional_rules");
    missing("\"cases\":\"1\",", "gate.cases");
    malformed("\"noisy\":[{", "\"noisy\":[\"x\",{", "noisy");
    malformed("\"solved\":\"0\"", "\"solvee\":\"0\"", "noisy.keys");
    let fam = "\"family\":\"prismatic\",\"rotation_max_rad\"";
    malformed(fam, "\"family\":\"prismatic\",\"pass\":\"true\",\"rotation_max_rad\"", "noisy.keys");
    malformed(fam, "\"family\":\"freeform\",\"rotation_max_rad\"", "noisy.family");
    missing("\"hardware_claim\":\"none\",", "timing.hardware_claim");
    missing("\"provisional\":\"not_applicable\",", "timing.provisional");
    malformed("\"provisional\":\"not_applicable\"", "\"provisional\":\"false\"", "timing.provisional");
    malformed("\"provisional\":\"not_applicable\"", "\"provisional\":\"true\"", "timing.provisional");
    malformed("\"gate\":\"not_run:hardware_not_reference\"", "\"gate\":\"pass\"", "timing.provisional");
    malformed("\"gate\":\"not_run:hardware_not_reference\"", "\"gate\":\"skipped\"", "timing.gate");
    missing(",\"wall_time_basis\":\"environment_dependent_not_a_claim\"", "timing.wall_time_basis");
    malformed(
        "\"wall_time_basis\":\"environment_dependent_not_a_claim\"",
        "\"wall_time_basis\":\"measured\"",
        "timing.wall_time_basis",
    );
    missing("\"timed_scope\":\"stub_return\",", "timing.timed_scope");
    missing(",\"wall_time_ns\":\"5\"", "timing.wall_time_ns");
    malformed("\"status\":\"run\"", "\"status\":\"maybe\"", "timing.status");

    let big = vec![b' '; bench::results::MAX_RESULTS_BYTES + 1];
    assert_eq!(read_results(&big), Err(ReadError::TooLarge { bytes: bench::results::MAX_RESULTS_BYTES + 1 }));
    let deep = format!("{}{}", "[".repeat(200), "]".repeat(200));
    assert_eq!(read_results(deep.as_bytes()), Err(ReadError::TooDeep));
}

// ------------------------------------------------------------------ the real solver

fn bestfit_solver() -> BestfitSolver {
    BestfitSolver {
        metric: Metric::PointToPlane,
        stop: StopCriteria {
            max_iterations: 100,
            translation_tol: 1e-13,
            rotation_tol: 1e-13,
            ..StopCriteria::default()
        },
        threads: 2,
    }
}

/// The end-to-end path with the real surface best-fit (`ALN.BFIT.ICP.LOOP`, point-to-plane)
/// on the first case of each family, clean and noisy: the noise-free gate passes and the
/// noisy statistics are reported. The whole corpus and the timing case are run by the
/// ignored test below (minutes in a debug build).
#[test]
fn real_bestfit_on_one_case_per_family_end_to_end() {
    let corpus = generate(DEFAULT_SEED).unwrap();
    let subset: Vec<BenchCase> = [0usize, 4, 8].iter().map(|&k| corpus.cases()[k].clone()).collect();
    let mut solver = bestfit_solver();
    assert_eq!(solver.timed_scope(), "bvh+bestfit", "the timed call includes building the BVH");
    let r = run_cases(&mut solver, &subset, None);
    assert_eq!(r.algorithm, Metric::PointToPlane.algorithm_id());
    assert!(r.gate.passed(), "{:?}", r.gate.failures);
    assert_eq!((r.gate.cases, r.gate.checks), (3, 6));
    for c in &r.clean {
        let CaseOutcome::Solved(e) = &c.outcome else { panic!("{}: {:?}", c.id, c.outcome) };
        // Far inside the gate: the noise-free clouds lie on the reference up to rounding.
        assert!(e.translation_m <= 1e-12 && e.rotation_rad <= 1e-12, "{}: {e:?}", c.id);
    }
    for s in &r.noisy {
        assert_eq!((s.cases, s.solved), (1, 1), "{:?}", s.family);
        assert!(s.solver_failures.is_empty());
        // Ungated; the 10 um noise moves the fit, so the error is reported, not zero.
        assert!(s.translation_max_m.unwrap() > 0.0 && s.rotation_max_rad.unwrap() > 0.0);
    }
    let doc = results_json(&provenance(&corpus, &expected_timing_digest()), &[r]);
    let bytes = to_canonical(&doc).unwrap();
    let back = read_results(&bytes).unwrap();
    assert_eq!(back.algorithms[0].to_string(), Metric::PointToPlane.algorithm_id());
}

/// The full published run: the real best-fit on all 12 cases, clean and noisy, and the
/// timing case (not gated: CI runners are not reference hardware). Writes
/// `aln-bfit-bench-v1-results.json` under the cargo target tmp dir. Run with
/// `cargo test --release -p fid-align-solve --test bfit_bench -- --ignored`.
#[test]
#[ignore = "minutes in a debug build; run explicitly to publish results"]
fn full_run_writes_the_results_file() {
    let corpus = generate(DEFAULT_SEED).unwrap();
    let timing = generate_timing(DEFAULT_SEED).unwrap();
    let mut solver = bestfit_solver();
    let r = run(&mut solver, &corpus, Some((&timing, &Hardware::Unqualified)));
    let target = std::path::PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("aln-bfit-bench-v1-results.json");
    let prov = provenance(&corpus, &timing_digest(DEFAULT_SEED, &timing));
    let bytes = write_results(&target, &prov, &[r]).unwrap();
    read_results(&bytes).unwrap();
}

/// ALN.BFIT.ICP.LOOP AC-1: every noise-free case of the corpus, at tight and at the default stopping criteria.
#[test]
#[ignore = "20 s with optimisation; run explicitly"]
fn every_case_is_recovered_point_to_plane() {
    let corpus = generate(DEFAULT_SEED).unwrap();
    for stop in [bestfit_solver().stop, StopCriteria::default()] {
        let r = run_cases(&mut BestfitSolver { stop, threads: 4, ..bestfit_solver() }, corpus.cases(), None);
        assert_eq!((r.gate.cases, r.gate.checks), (12, 24));
        assert!(r.gate.passed(), "{:?}", r.gate.failures);
    }
}

/// Every 50th point: 1,000 of a cloud.
fn sparse(points: &[[f64; 3]]) -> Vec<[f64; 3]> {
    points.iter().step_by(50).copied().collect()
}
fn pose_of(out: &fid_align_solve::BestfitOutput) -> Pose {
    let pose = out.final_pose().or(out.not_converged_pose()).unwrap().pose();
    Pose { r: pose.r(), t: pose.t() }
}
/// How far `pose` is from `from` in the measure of the monitor: the shift of the image of the origin, and the
/// turn.
fn apart(pose: &Pose, from: &Pose) -> (f64, f64) {
    let d: Vec<f64> = (0..3).map(|k| pose.t[k] - from.t[k]).collect();
    (d.iter().map(|x| x * x).sum::<f64>().sqrt(), rotation_error(pose, from).unwrap().0)
}

/// ALN.BFIT.ICP.LOOP AC-1 and AC-2, ALN.BFIT.STOP AC-8 (D-092): all 12 cases with both metrics at the default
/// criteria, clean and with noise. Every run ends `ok`, is within the tolerances of the solution, and no
/// further from it than the run itself estimates. The solution is the true pose for clean data, and with
/// noise what the same metric finds at tolerances a thousand times smaller. The two metrics agree far within the
/// tolerance, but not exactly: at the edges of the facets the plane is one between its neighbours.
#[test]
fn both_metrics_end_near_the_solution_and_say_how_near() {
    let solver = |metric, tol| BestfitSolver {
        metric,
        stop: StopCriteria { translation_tol: tol, rotation_tol: tol, ..StopCriteria::default() },
        threads: 4,
    };
    let (point, plane) = (Metric::PointToPoint, Metric::PointToPlane);
    for c in generate(DEFAULT_SEED).unwrap().cases() {
        for noisy in [false, true] {
            let points = sparse(if noisy { c.noisy() } else { c.measured() });
            for (metric, other) in [(point, plane), (plane, point)] {
                let tight = |metric| pose_of(&solver(metric, 1e-12).fit(c, &points).unwrap());
                let what = format!("{} {metric:?} noisy: {noisy}", c.id());
                let out = solver(metric, 1e-9).fit(c, &points).unwrap();
                assert!(out.final_pose().is_some(), "{what}: {:?}", out.verdict());
                assert!(out.last_iteration() <= 10, "{what}: {}", out.last_iteration());
                let solution = if noisy { tight(metric) } else { *c.true_pose() };
                let (shift, turn) = apart(&pose_of(&out), &solution);
                assert!(shift <= TRANSLATION_TOL_M && turn <= ROTATION_TOL_RAD, "{what}: {shift:e} {turn:e}");
                if noisy {
                    let (shift, turn) = apart(&tight(other), &solution);
                    assert!(shift <= 1e-10 && turn <= 1e-10, "{what}: metrics {shift:e} {turn:e} apart");
                }
                // 1e-13 for the rounding of the 1,000 measured points.
                let rest = out.rest().unwrap();
                assert!(shift <= rest.translation + 1e-13, "{what}: {shift:e} of {rest:?}");
                assert!(turn <= rest.rotation + 1e-13, "{what}: {turn:e} of {rest:?}");
            }
        }
    }
}

/// The faster step of point to point has the same objective: where it ends the ordinary step does not lead
/// away, on clean and on noisy data (REQ-009).
#[test]
fn the_faster_step_ends_where_the_ordinary_one_would() {
    let corpus = generate(DEFAULT_SEED).unwrap();
    for id in ["prismatic-1", "freeform-2", "cylinder-0"] {
        let c = corpus.cases().iter().find(|c| c.id() == id).unwrap();
        let points = sparse(c.noisy());
        let fit = |metric, limit, start: &Pose| {
            // The measured points are moved, so that the run starts at `start`.
            let moved: Vec<[f64; 3]> = points
                .iter()
                .map(|p| std::array::from_fn(|i| (0..3).map(|j| start.r[i][j] * p[j]).sum::<f64>() + start.t[i]))
                .collect();
            let stop = StopCriteria { max_iterations: limit, ..StopCriteria::default() };
            BestfitSolver { metric, stop, threads: 4 }.fit(c, &moved).unwrap()
        };
        let still = Pose { r: [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]], t: [0.0; 3] };
        let end = pose_of(&fit(Metric::PointToPoint, 100, &still));
        // The first step from there is always an ordinary one.
        let again = fit(Metric::PointToPoint, 1, &end);
        let (dt, dr) = (again.history().d_translations()[0], again.history().d_rotations()[0]);
        assert!(dt <= 1e-11 && dr <= 1e-10, "{id}: {dt:e} {dr:e}");
        // From a place 0.1 mm away the ordinary step does lead back, so that this test can fail.
        let off = Pose { t: std::array::from_fn(|k| end.t[k] + 1e-4), ..end };
        assert!(fit(Metric::PointToPoint, 1, &off).history().d_translations()[0] > 1e-6, "{id}");
    }
}

/// ALN.BFIT.ICP.LOOP AC-5: a million points on a million triangles, with 1 and with 8 threads.
#[test]
#[ignore = "a minute with optimisation; run explicitly"]
fn the_timing_case_does_not_depend_on_the_threads() {
    let case = generate_timing(DEFAULT_SEED).unwrap();
    let solve = |threads: usize| {
        let mut solver = BestfitSolver { threads, ..bestfit_solver() };
        let started = std::time::Instant::now();
        let r = run_cases(&mut solver, std::slice::from_ref(&case), None);
        eprintln!("{threads} threads: {:?}", started.elapsed());
        (r.clean, r.noisy)
    };
    let (one, eight) = (solve(1), solve(8));
    assert!(matches!(one.0[0].outcome, CaseOutcome::Solved(_)), "{:?}", one.0[0].outcome);
    assert_eq!(format!("{one:?}"), format!("{eight:?}"));
}
