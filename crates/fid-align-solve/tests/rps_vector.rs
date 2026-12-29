//! ALN.RPS.VECTOR.LOOP acceptance criteria AC-1 to AC-4 plus REQ-002, REQ-003, REQ-005,
//! REQ-007 and every refusal.
//!
//! Expected values come from outside this crate:
//!
//! - AC-1 and the least-squares cases: `fixtures/aln/rps/vector/panel_hits.json`, written by the
//!   independent Python reference `make_vector_fixtures.py` next to it: a curved sheet-metal
//!   panel with flanges, eight vector points with exact rational unit vectors, hits from an
//!   exact rational placement (about 1 mm and 0.5 degree), the expected pose (the inverse
//!   placement) and the expected deviations; for the noisy case the least-squares optimum by a
//!   separate 70-digit decimal Gauss-Newton. Never from running this crate.
//! - AC-2 (all six vectors parallel: rank 3), the five-lock rank 5 and the refusals are
//!   hand-labelled from the leaf's rules.
//! - AC-3 uses a test double that never settles.
//! - AC-4: run twice in-process, and the output pin at the end (a regression pin of this
//!   crate's own output bits, recorded from a local x86-64 run and checked by CI on every
//!   target) shows that every platform produces the same bits.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use core::cell::Cell;

use fid_align_solve::{
    solve_vector_points, Counterpart, DeviationProvider, HitProvider, PointStatus, ProviderError, RejectReason,
    SourceRef, ThresholdBasis, VectorError, VectorMode, VectorOutput, VectorParams, VectorPoint, VectorProvisional,
    VectorStatus, DEFAULT_VECTOR_MAX_ITERATIONS, DEFAULT_VECTOR_THRESHOLD_M, INNER_NLLS, MAX_VECTOR_ITERATIONS,
    MAX_VECTOR_POINTS, RPS_RANK_REL, THRESHOLD_FLOOR_M, THRESHOLD_REL, VECTOR_ALGORITHM_ID, VECTOR_DETERMINISM,
    VECTOR_SIDE_EFFECT,
};
use fid_geo_frame::Rigid;
use fid_kci::kci::{to_hex, Sha256};
use fid_solv::nlls::Method;
use fid_types::{Determinism, SideEffect};

type V3 = [f64; 3];
type M3 = [[f64; 3]; 3];

/// AC-1: the locked deviations of a noise-free case (REQ-006).
const LOCKED_TOL: f64 = 1e-9;
/// Noise-free cases: pose entries and deviations against the exact construction.
const EXACT_TOL: f64 = 1e-12;
/// The noisy least-squares case against the decimal optimum.
const LSQ_TOL: f64 = 1e-10;

// ------------------------------------------------------------------ a small JSON reader

#[derive(Debug, Clone, PartialEq)]
enum J {
    Bool(bool),
    Num(String),
    Str(String),
    Arr(Vec<J>),
    Obj(Vec<(String, J)>),
}

struct P<'a> {
    b: &'a [u8],
    i: usize,
}

impl P<'_> {
    fn ws(&mut self) {
        while self.i < self.b.len() && matches!(self.b[self.i], b' ' | b'\n' | b'\r' | b'\t') {
            self.i += 1;
        }
    }

    fn eat(&mut self, c: u8) {
        self.ws();
        assert_eq!(self.b[self.i], c, "expected {} at {}", c as char, self.i);
        self.i += 1;
    }

    fn lit(&mut self, word: &[u8]) {
        assert_eq!(&self.b[self.i..self.i + word.len()], word);
        self.i += word.len();
    }

    fn value(&mut self) -> J {
        self.ws();
        match self.b[self.i] {
            b'{' => {
                self.i += 1;
                let mut out: Vec<(String, J)> = Vec::new();
                self.ws();
                if self.b[self.i] == b'}' {
                    self.i += 1;
                    return J::Obj(out);
                }
                loop {
                    self.ws();
                    let J::Str(k) = self.value() else { panic!("object key") };
                    assert!(out.iter().all(|(o, _)| *o != k), "duplicate key {k}");
                    self.eat(b':');
                    let v = self.value();
                    out.push((k, v));
                    self.ws();
                    let c = self.b[self.i];
                    self.i += 1;
                    match c {
                        b',' => continue,
                        b'}' => return J::Obj(out),
                        _ => panic!("bad object at {}", self.i),
                    }
                }
            }
            b'[' => {
                self.i += 1;
                let mut out = Vec::new();
                self.ws();
                if self.b[self.i] == b']' {
                    self.i += 1;
                    return J::Arr(out);
                }
                loop {
                    out.push(self.value());
                    self.ws();
                    let c = self.b[self.i];
                    self.i += 1;
                    match c {
                        b',' => continue,
                        b']' => return J::Arr(out),
                        _ => panic!("bad array at {}", self.i),
                    }
                }
            }
            b'"' => {
                self.i += 1;
                let start = self.i;
                while self.b[self.i] != b'"' {
                    assert_ne!(self.b[self.i], b'\\', "escapes are not used by the fixture");
                    self.i += 1;
                }
                let s = std::str::from_utf8(&self.b[start..self.i]).unwrap().to_string();
                self.i += 1;
                J::Str(s)
            }
            b't' => {
                self.lit(b"true");
                J::Bool(true)
            }
            b'f' => {
                self.lit(b"false");
                J::Bool(false)
            }
            _ => {
                let start = self.i;
                while self.i < self.b.len() && matches!(self.b[self.i], b'-' | b'+' | b'.' | b'e' | b'E' | b'0'..=b'9')
                {
                    self.i += 1;
                }
                J::Num(std::str::from_utf8(&self.b[start..self.i]).unwrap().to_string())
            }
        }
    }
}

impl J {
    fn at(&self, key: &str) -> &J {
        match self {
            J::Obj(m) => m.iter().find(|(k, _)| k == key).map(|(_, v)| v).unwrap_or_else(|| panic!("missing {key}")),
            _ => panic!("not an object"),
        }
    }

    fn arr(&self) -> &[J] {
        match self {
            J::Arr(v) => v,
            _ => panic!("not an array"),
        }
    }

    fn f(&self) -> f64 {
        match self {
            J::Num(s) => s.parse().unwrap(),
            _ => panic!("not a number: {self:?}"),
        }
    }

    fn b(&self) -> bool {
        match self {
            J::Bool(b) => *b,
            _ => panic!("not a bool"),
        }
    }

    fn s(&self) -> &str {
        match self {
            J::Str(s) => s,
            _ => panic!("not a string"),
        }
    }

    fn f3(&self) -> V3 {
        let a = self.arr();
        assert_eq!(a.len(), 3);
        [a[0].f(), a[1].f(), a[2].f()]
    }

    fn m3(&self) -> M3 {
        let a = self.arr();
        assert_eq!(a.len(), 3);
        [a[0].f3(), a[1].f3(), a[2].f3()]
    }
}

fn load() -> J {
    let rel = "aln/rps/vector/panel_hits.json";
    let text = std::fs::read(format!("{}/fixtures/{rel}", fid_testkit::WORKSPACE_ROOT)).unwrap();
    let mut p = P { b: &text, i: 0 };
    let v = p.value();
    p.ws();
    assert_eq!(p.i, text.len(), "trailing bytes in {rel}");
    v
}

// ------------------------------------------------------------------ fixture cases

struct Case {
    name: String,
    points: Vec<VectorPoint>,
    hits: Vec<V3>,
    mode: VectorMode,
    rotation: M3,
    translation: V3,
    deviation: Vec<f64>,
}

fn cases() -> Vec<Case> {
    let fx = load();
    let pts = fx.at("points").arr();
    let mut out = Vec::new();
    for c in fx.at("cases").arr() {
        let locked: Vec<bool> = c.at("locked").arr().iter().map(J::b).collect();
        assert_eq!(locked.len(), pts.len());
        let points = pts
            .iter()
            .zip(&locked)
            .enumerate()
            .map(|(i, (p, &l))| VectorPoint {
                name: p.at("name").s().to_string(),
                nominal: p.at("nominal").f3(),
                vector: p.at("vector").f3(),
                locked: l,
                source: SourceRef::Hit(i as u64),
            })
            .collect();
        let mode = match c.at("mode").s() {
            "exact" => VectorMode::Exact,
            "least_squares" => VectorMode::LeastSquares,
            m => panic!("mode {m}"),
        };
        out.push(Case {
            name: c.at("name").s().to_string(),
            points,
            hits: c.at("hits").arr().iter().map(J::f3).collect(),
            mode,
            rotation: c.at("expected_rotation").m3(),
            translation: c.at("expected_translation").f3(),
            deviation: c.at("expected_deviation").arr().iter().map(J::f).collect(),
        });
    }
    out
}

fn case(name: &str) -> Case {
    cases().into_iter().find(|c| c.name == name).unwrap()
}

fn run(c: &Case, params: &VectorParams, start: &Rigid) -> Result<VectorOutput, VectorError> {
    let provider = HitProvider::new(&c.points, &c.hits).unwrap();
    solve_vector_points(&c.points, &provider, params, start)
}

fn check_pose(out: &VectorOutput, c: &Case, tol: f64) {
    let pose = out.final_pose().unwrap().pose();
    for (i, ((row, want_row), (t, want_t))) in
        pose.r().iter().zip(&c.rotation).zip(pose.t().iter().zip(&c.translation)).enumerate()
    {
        for (j, (x, want)) in row.iter().zip(want_row).enumerate() {
            assert!((x - want).abs() <= tol, "{}: R[{i}][{j}] {x} vs {want}", c.name);
        }
        assert!((t - want_t).abs() <= tol, "{}: t[{i}] {t} vs {want_t}", c.name);
    }
}

fn check_deviations(out: &VectorOutput, c: &Case, tol: f64) {
    for (p, (r, want)) in c.points.iter().zip(out.points().iter().zip(&c.deviation)) {
        let got = r.deviation_m.unwrap();
        assert!((got - want).abs() <= tol, "{} {}: deviation {got:e} vs {want:e}", c.name, p.name);
        if p.locked && c.name != "lsq8_noisy" {
            assert!(got.abs() <= LOCKED_TOL, "{} {}: locked deviation {got:e}", c.name, p.name);
        }
    }
}

fn reason(code: &str) -> RejectReason {
    RejectReason::new(code).unwrap()
}

// ------------------------------------------------------------------ AC-1, REQ-002, REQ-007

#[test]
fn ac1_exact_six_locks_on_the_panel() {
    let c = case("exact6");
    assert_eq!(c.points.len(), 8);
    assert_eq!(c.points.iter().filter(|p| p.locked).count(), 6);
    let out = run(&c, &VectorParams::DEFAULT, &Rigid::IDENTITY).unwrap();
    assert_eq!(out.status(), VectorStatus::Converged);
    assert!(out.last_iteration() <= 3, "converged after {} iterations", out.last_iteration());
    assert_eq!(out.mode(), VectorMode::Exact);
    assert_eq!(out.mode(), c.mode);
    assert!(out.not_converged_pose().is_none());
    check_pose(&out, &c, EXACT_TOL);
    check_deviations(&out, &c, EXACT_TOL);
    assert_eq!(out.algorithm_id(), VECTOR_ALGORITHM_ID);
    assert_eq!(VECTOR_ALGORITHM_ID, "align.rps.vector_points@1.0.0");

    // REQ-007: every point with its deviation and status; unlocked ones reported, not fitted.
    for (p, r) in c.points.iter().zip(out.points()) {
        let want = if p.locked { PointStatus::Locked } else { PointStatus::NotLocked };
        assert_eq!(r.status, want, "{}", p.name);
        assert!(r.offset_m.is_some());
    }
    assert_eq!(out.points()[3].status.code(), "not_locked");
    assert!(out.excluded().is_empty());
    let rep = out.report();
    assert_eq!(rep.len(), 8);
    assert_eq!(rep.stats().n_used(), 6);
    assert_eq!(rep.stats().n_rejected(), 2);
    for (i, p) in c.points.iter().enumerate() {
        let e = rep.entry(i).unwrap();
        assert_eq!(e.used, p.locked);
        assert_eq!(e.reason, if p.locked { None } else { Some("not_locked") });
        assert_eq!(e.residual.value().to_bits(), out.points()[i].deviation_m.unwrap().to_bits());
        assert_eq!(e.kind.as_str(), if p.locked { "locked_direction" } else { "point" });
    }

    // REQ-005: history, stop reason and per-iteration change.
    let h = out.history();
    assert_eq!(h.len() as u64, out.last_iteration());
    assert_eq!(h.stopped_by().to_string(), "converged(deviation_change)");
    let it = out.iterations();
    assert_eq!(it.len() as u64, out.last_iteration() + 1);
    assert!(it[0].max_change_m.is_none() && it[0].inner.is_none() && it[0].d_translation.is_none());
    let last = it.last().unwrap();
    assert!(last.max_change_m.unwrap() < DEFAULT_VECTOR_THRESHOLD_M);
    assert!(!last.exclusions_changed);
    // The first solve moves the locked deviations by millimetres: not yet converged.
    assert!(it[1].max_change_m.unwrap() > 1e-4);
    for row in &it[1..] {
        assert_eq!(row.rank, 6);
        assert_eq!(row.n_effective, 6);
        assert!(row.inner.is_some());
    }
    // ALN.QA.COND on the final state, with the history attached.
    let d = out.diagnostics();
    assert_eq!(d.n_rows(), 6);
    assert_eq!(d.singular_values().len(), 6);
    assert!(d.history().is_some());
    // D-045: the default threshold is recorded as unverified.
    assert_eq!(
        out.provisional(),
        &[
            VectorProvisional::RankThreshold,
            VectorProvisional::DefaultChangeThreshold,
            VectorProvisional::InnerStopRule,
            VectorProvisional::ThresholdResolution,
            VectorProvisional::DefaultCondThreshold,
        ]
    );
    assert_eq!(out.params().basis(), ThresholdBasis::DefaultUnverified);
}

#[test]
fn req004_seven_locks_are_least_squares() {
    let c = case("lsq7");
    assert_eq!(c.points.iter().filter(|p| p.locked).count(), 7);
    let out = run(&c, &VectorParams::DEFAULT, &Rigid::IDENTITY).unwrap();
    assert_eq!(out.status(), VectorStatus::Converged);
    assert_eq!(out.mode(), VectorMode::LeastSquares);
    assert_eq!(out.mode(), c.mode);
    assert!(out.last_iteration() <= 3);
    check_pose(&out, &c, EXACT_TOL);
    check_deviations(&out, &c, EXACT_TOL);
}

#[test]
fn req002_noisy_least_squares_matches_the_decimal_optimum() {
    let c = case("lsq8_noisy");
    let params = VectorParams::new(1e-9, 20).unwrap();
    let out = run(&c, &params, &Rigid::IDENTITY).unwrap();
    assert_eq!(out.status(), VectorStatus::Converged);
    assert_eq!(out.mode(), VectorMode::LeastSquares);
    check_pose(&out, &c, LSQ_TOL);
    check_deviations(&out, &c, LSQ_TOL);
    // The deviations are real (about 5e-6 m), so the report statistics are not trivial.
    assert!(out.report().stats().rms().unwrap().value() > 1e-6);
    assert!(!out.provisional().contains(&VectorProvisional::DefaultChangeThreshold));
    assert_eq!(out.params().basis(), ThresholdBasis::Caller);
}

#[test]
fn a_start_at_the_solution_converges_after_one_solve() {
    let c = case("exact6");
    let start = Rigid::new(c.rotation, c.translation).unwrap();
    let out = run(&c, &VectorParams::DEFAULT, &start).unwrap();
    assert_eq!(out.status(), VectorStatus::Converged);
    assert_eq!(out.last_iteration(), 1);
    check_pose(&out, &c, EXACT_TOL);
}

// ------------------------------------------------------------------ AC-2, REQ-003

fn parallel_points() -> Vec<VectorPoint> {
    let xy = [[0.0, 0.0], [0.25, 0.0], [0.0, 0.25], [0.25, 0.25], [-0.125, 0.375], [0.375, -0.125]];
    xy.iter()
        .enumerate()
        .map(|(i, p)| VectorPoint {
            name: format!("p{i}"),
            nominal: [p[0], p[1], 0.03125 * i as f64],
            vector: [0.0, 0.0, 1.0],
            locked: true,
            source: SourceRef::Hit(i as u64),
        })
        .collect()
}

#[test]
fn ac2_six_parallel_vectors_have_rank_three() {
    let pts = parallel_points();
    let hits: Vec<V3> = pts.iter().map(|p| [p.nominal[0], p.nominal[1], p.nominal[2] + 1e-4]).collect();
    let provider = HitProvider::new(&pts, &hits).unwrap();
    let err = solve_vector_points(&pts, &provider, &VectorParams::DEFAULT, &Rigid::IDENTITY).unwrap_err();
    assert_eq!(err.code(), "rps_dof_mismatch");
    assert_eq!(err, VectorError::RpsDofMismatch { iteration: 0, locks: 6, effective: 6, rank: 3, excluded: vec![] });
    assert_eq!(err.iteration(), Some(0));
}

#[test]
fn five_locks_have_rank_five() {
    let mut c = case("exact6");
    c.points[7].locked = false; // e1, the only lock along x
    let err = run(&c, &VectorParams::DEFAULT, &Rigid::IDENTITY).unwrap_err();
    assert_eq!(err, VectorError::RpsDofMismatch { iteration: 0, locks: 5, effective: 5, rank: 5, excluded: vec![] });
}

// ------------------------------------------------------------------ AC-3

/// Shifts every counterpart by 0.1 mm along +z on every other evaluation: never settles.
struct Alternating<'a> {
    hits: &'a [V3],
    calls: Cell<usize>,
}

impl DeviationProvider for Alternating<'_> {
    fn counterpart(&self, i: usize, _pose: &Rigid) -> Result<Counterpart, ProviderError> {
        let c = self.calls.get();
        self.calls.set(c + 1);
        let round = c / self.hits.len();
        let h = self.hits[i];
        let dz = if round.is_multiple_of(2) { 0.0 } else { 1e-4 };
        Ok(Counterpart::At([h[0], h[1], h[2] + dz]))
    }
}

#[test]
fn ac3_a_provider_that_never_settles_stops_at_the_limit() {
    let c = case("exact6");
    let provider = Alternating { hits: &c.hits, calls: Cell::new(0) };
    let params = VectorParams::new(DEFAULT_VECTOR_THRESHOLD_M, 5).unwrap();
    let out = solve_vector_points(&c.points, &provider, &params, &Rigid::IDENTITY).unwrap();
    assert_eq!(out.status(), VectorStatus::NotConverged);
    assert_eq!(out.status().code(), "not_converged");
    assert_eq!(out.history().len(), 5);
    assert_eq!(out.last_iteration(), 5);
    assert_eq!(out.iterations().len(), 6);
    assert_eq!(out.history().stopped_by().to_string(), "limit(max_iterations)");
    assert!(out.final_pose().is_none(), "a non-converged pose is never final");
    assert!(out.not_converged_pose().is_some());
    for row in &out.iterations()[1..] {
        assert!(row.max_change_m.unwrap() >= DEFAULT_VECTOR_THRESHOLD_M);
    }
    assert_eq!(provider.calls.get(), 6 * c.hits.len());
}

// ------------------------------------------------------------------ AC-4

#[test]
fn ac4_repeatable() {
    for c in cases() {
        let a = run(&c, &VectorParams::DEFAULT, &Rigid::IDENTITY).unwrap();
        let b = run(&c, &VectorParams::DEFAULT, &Rigid::IDENTITY).unwrap();
        assert_eq!(a, b, "{}", c.name);
    }
}

/// Output-bit pin: a regression pin of this crate's own output (the returned pose, every
/// deviation and offset, the report digest and the history digest of every fixture case),
/// recorded from a local x86-64 run and checked by CI on every target (Linux, Windows, macOS,
/// wasm32). The expected values above come from the independent reference; this pin only
/// shows that every platform produces the same bits (AC-4).
const OUTPUT_PIN: &str = "18ef65e3613fc642933e546efa04097f12747d1f4299ddc0899cef22dd1c54e5";

#[test]
fn ac4_output_bits_pinned() {
    let mut h = Sha256::new();
    for c in cases() {
        let out = run(&c, &VectorParams::DEFAULT, &Rigid::IDENTITY).unwrap();
        h.update(c.name.as_bytes());
        let pose = out.final_pose().unwrap().pose();
        for row in pose.r() {
            for x in row {
                h.update(&x.to_le_bytes());
            }
        }
        for x in pose.t() {
            h.update(&x.to_le_bytes());
        }
        for r in out.points() {
            h.update(&r.deviation_m.unwrap().to_le_bytes());
            for x in r.offset_m.unwrap() {
                h.update(&x.to_le_bytes());
            }
        }
        h.update(out.report().digest().as_str().as_bytes());
        h.update(out.history().digest().as_str().as_bytes());
    }
    let pin = to_hex(&h.finish());
    assert_eq!(pin, OUTPUT_PIN, "output bits changed on {}", std::env::consts::ARCH);
}

// ------------------------------------------------------------------ exclusions

/// The hit provider, but with some points excluded on some evaluations.
struct Excluding<'a> {
    inner: HitProvider<'a>,
    n: usize,
    /// `(point, rounds)`: excluded on these evaluation rounds (`None`: on every round).
    rule: Vec<(usize, Option<Vec<usize>>)>,
    reason: &'static str,
    calls: Cell<usize>,
}

impl DeviationProvider for Excluding<'_> {
    fn counterpart(&self, i: usize, pose: &Rigid) -> Result<Counterpart, ProviderError> {
        let c = self.calls.get();
        self.calls.set(c + 1);
        let round = c / self.n;
        for (p, rounds) in &self.rule {
            if *p == i && rounds.as_ref().is_none_or(|r| r.contains(&round)) {
                return Ok(Counterpart::Excluded(reason(self.reason)));
            }
        }
        self.inner.counterpart(i, pose)
    }
}

fn excluding<'a>(c: &'a Case, rule: Vec<(usize, Option<Vec<usize>>)>, reason: &'static str) -> Excluding<'a> {
    Excluding {
        inner: HitProvider::new(&c.points, &c.hits).unwrap(),
        n: c.points.len(),
        rule,
        reason,
        calls: Cell::new(0),
    }
}

#[test]
fn req007_an_excluded_lock_is_reported_with_its_reason() {
    let c = case("lsq7");
    let provider = excluding(&c, vec![(3, None)], "probe_skipped");
    let out = solve_vector_points(&c.points, &provider, &VectorParams::DEFAULT, &Rigid::IDENTITY).unwrap();
    assert_eq!(out.status(), VectorStatus::Converged);
    assert_eq!(out.mode(), VectorMode::Exact, "six effective locks after the exclusion");
    assert_eq!(out.excluded(), &[3]);
    let r = &out.points()[3];
    assert_eq!(r.status, PointStatus::Excluded(reason("probe_skipped")));
    assert_eq!(r.status.code(), "probe_skipped");
    assert!(r.deviation_m.is_none() && r.offset_m.is_none(), "an excluded point has no deviation");
    let e = out.report().entry(3).unwrap();
    assert!(!e.used);
    assert_eq!(e.reason, Some("probe_skipped"));
    assert!(e.vector.is_none());
    assert_eq!(out.report().stats().n_used(), 6);
    // The other points are still the exact construction.
    check_pose(&out, &c, EXACT_TOL);
    for (i, row) in out.iterations().iter().enumerate() {
        assert_eq!(row.n_excluded, 1, "iteration {i}");
        assert_eq!(row.mode, VectorMode::Exact);
    }
}

#[test]
fn req003_an_exclusion_that_leaves_five_locks_is_a_dof_mismatch() {
    let c = case("exact6");
    let provider = excluding(&c, vec![(7, None)], "no_contact");
    let err = solve_vector_points(&c.points, &provider, &VectorParams::DEFAULT, &Rigid::IDENTITY).unwrap_err();
    assert_eq!(err, VectorError::RpsDofMismatch { iteration: 0, locks: 6, effective: 5, rank: 5, excluded: vec![7] });
}

#[test]
fn a_changing_exclusion_set_is_never_read_as_settled() {
    let c = case("lsq7");
    // s4 is excluded on evaluation round 1 only.
    let provider = excluding(&c, vec![(3, Some(vec![1]))], "probe_skipped");
    let out = solve_vector_points(&c.points, &provider, &VectorParams::DEFAULT, &Rigid::IDENTITY).unwrap();
    let it = out.iterations();
    assert!(it[1].exclusions_changed && it[2].exclusions_changed);
    assert_eq!(it[1].n_effective, 6);
    assert_eq!(it[2].n_effective, 7);
    assert_eq!(out.status(), VectorStatus::Converged);
    assert!(out.last_iteration() >= 3);
    assert!(!it.last().unwrap().exclusions_changed);
    check_pose(&out, &c, EXACT_TOL);
}

#[test]
fn a_not_locked_exclusion_reason_is_refused() {
    let c = case("exact6");
    let provider = excluding(&c, vec![(3, None)], "not_locked");
    let err = solve_vector_points(&c.points, &provider, &VectorParams::DEFAULT, &Rigid::IDENTITY).unwrap_err();
    assert_eq!(err, VectorError::BadExclusionReason { iteration: 0, point: 3 });
    assert_eq!(err.code(), "bad_exclusion_reason");
}

// ------------------------------------------------------------------ provider faults

struct Faulty {
    at_round: usize,
    nan: bool,
    n: usize,
    calls: Cell<usize>,
    hits: Vec<V3>,
}

impl DeviationProvider for Faulty {
    fn counterpart(&self, i: usize, _pose: &Rigid) -> Result<Counterpart, ProviderError> {
        let c = self.calls.get();
        self.calls.set(c + 1);
        if c / self.n == self.at_round && i == 2 {
            if self.nan {
                return Ok(Counterpart::At([f64::NAN, 0.0, 0.0]));
            }
            return Err(ProviderError::new("surface_lookup_failed"));
        }
        Ok(Counterpart::At(self.hits[i]))
    }
}

#[test]
fn provider_errors_pass_through_with_point_and_iteration() {
    let c = case("exact6");
    let provider = Faulty { at_round: 1, nan: false, n: 8, calls: Cell::new(0), hits: c.hits.clone() };
    let err = solve_vector_points(&c.points, &provider, &VectorParams::DEFAULT, &Rigid::IDENTITY).unwrap_err();
    assert_eq!(
        err,
        VectorError::Provider { iteration: 1, point: 2, error: ProviderError::new("surface_lookup_failed") }
    );
    assert_eq!(err.code(), "provider_error");
    assert_eq!(err.iteration(), Some(1));
    assert!(err.to_string().contains("surface_lookup_failed"));
}

#[test]
fn a_nan_counterpart_is_nan_in_iteration() {
    let c = case("exact6");
    let provider = Faulty { at_round: 2, nan: true, n: 8, calls: Cell::new(0), hits: c.hits.clone() };
    let err = solve_vector_points(&c.points, &provider, &VectorParams::DEFAULT, &Rigid::IDENTITY).unwrap_err();
    assert_eq!(err, VectorError::NanInIteration { iteration: 2, point: Some(2), op: "counterpart" });
    assert_eq!(err.code(), "nan_in_iteration");
}

#[test]
fn hit_provider_out_of_range_point_is_a_provider_error() {
    let c = case("exact6");
    let provider = HitProvider::new(&c.points[..7], &c.hits).unwrap();
    let err = solve_vector_points(&c.points, &provider, &VectorParams::DEFAULT, &Rigid::IDENTITY).unwrap_err();
    assert_eq!(err, VectorError::Provider { iteration: 0, point: 7, error: ProviderError::new("point_out_of_range") });
}

// ------------------------------------------------------------------ the pose parameterisation

#[test]
fn a_rotation_beyond_the_gimbal_guard_is_refused_under_its_own_code() {
    let c = case("exact6");
    // The part is turned 90 degrees about +y (x' = z, z' = -x, exact): the pose needs
    // b = -90 degrees, beyond B_MAX (80 degrees) from the identity start.
    let hits: Vec<V3> = c.points.iter().map(|p| [p.nominal[2], p.nominal[1], -p.nominal[0]]).collect();
    let provider = HitProvider::new(&c.points, &hits).unwrap();
    let err = solve_vector_points(&c.points, &provider, &VectorParams::DEFAULT, &Rigid::IDENTITY).unwrap_err();
    assert_eq!(err.code(), "lock_parameterisation_singular", "{err}");
    assert_eq!(err.iteration(), Some(1));
}

// ------------------------------------------------------------------ refusals before the run

fn base() -> (Vec<VectorPoint>, Vec<V3>) {
    let c = case("exact6");
    (c.points, c.hits)
}

fn refused(points: &[VectorPoint], hits: &[V3]) -> VectorError {
    let provider = HitProvider::new(points, hits).unwrap();
    solve_vector_points(points, &provider, &VectorParams::DEFAULT, &Rigid::IDENTITY).unwrap_err()
}

#[test]
fn input_refusals() {
    let (pts, hits) = base();
    assert_eq!(refused(&[], &hits), VectorError::NoPoints);

    let many: Vec<VectorPoint> = (0..=MAX_VECTOR_POINTS)
        .map(|i| VectorPoint { name: format!("p{i}"), source: SourceRef::Hit(0), ..pts[0].clone() })
        .collect();
    let provider = HitProvider::new(&pts, &hits).unwrap();
    let err = solve_vector_points(&many, &provider, &VectorParams::DEFAULT, &Rigid::IDENTITY).unwrap_err();
    assert_eq!(err, VectorError::InputLimit { what: "points", count: MAX_VECTOR_POINTS + 1, max: MAX_VECTOR_POINTS });
    assert_eq!(err.code(), "input_limit");

    for (name, why) in [
        ("", "empty"),
        ("a\nb", "control_character"),
        ("\u{feff}s1", "byte_order_mark"),
        ("x\u{7f}", "control_character"),
    ] {
        let mut p = pts.clone();
        p[4].name = name.to_string();
        assert_eq!(refused(&p, &hits), VectorError::InvalidName { index: 4, reason: why }, "{name:?}");
    }
    let mut p = pts.clone();
    p[1].name = "n".repeat(129);
    assert_eq!(refused(&p, &hits), VectorError::InvalidName { index: 1, reason: "too_long" });

    let mut p = pts.clone();
    p[2].nominal[1] = f64::NAN;
    assert_eq!(refused(&p, &hits), VectorError::NanInput { index: 2, field: "nominal" });
    let mut p = pts.clone();
    p[5].vector[0] = f64::INFINITY;
    assert_eq!(refused(&p, &hits), VectorError::NanInput { index: 5, field: "vector" });

    let mut p = pts.clone();
    p[6].vector = [0.0, 1.0 + 2e-12, 0.0];
    let err = refused(&p, &hits);
    assert_eq!(err.code(), "non_unit_vector");
    assert!(matches!(err, VectorError::NonUnitVector { index: 6, .. }));
    // Within the tolerance is accepted.
    let mut p = pts.clone();
    p[6].vector = [0.0, 1.0 + 4e-13, 0.0];
    let provider = HitProvider::new(&p, &hits).unwrap();
    assert!(solve_vector_points(&p, &provider, &VectorParams::DEFAULT, &Rigid::IDENTITY).is_ok());

    let mut p = pts.clone();
    p[6].name = "s2".to_string();
    assert_eq!(refused(&p, &hits), VectorError::DuplicateName { first: 1, second: 6 });
    assert_eq!(VectorError::DuplicateName { first: 1, second: 6 }.code(), "duplicate_name");
}

#[test]
fn parameter_refusals() {
    for t in [0.0, -1e-6, f64::NAN, f64::INFINITY] {
        let err = VectorParams::new(t, 10).unwrap_err();
        assert_eq!(err.code(), "invalid_threshold", "{t}");
    }
    for m in [0, MAX_VECTOR_ITERATIONS + 1] {
        assert_eq!(VectorParams::new(1e-6, m).unwrap_err(), VectorError::InvalidMaxIterations { value: m });
    }
    assert!(VectorParams::new(1e-6, MAX_VECTOR_ITERATIONS).is_ok());
    let d = VectorParams::default();
    assert_eq!(d, VectorParams::DEFAULT);
    assert_eq!(d.threshold_m(), 1e-6);
    assert_eq!(d.max_iterations(), 50);
    assert_eq!(DEFAULT_VECTOR_MAX_ITERATIONS, 50);
}

#[test]
fn a_threshold_below_the_resolution_floor_is_refused() {
    let c = case("exact6");
    // The panel's coordinates reach about 1.9 m: the floor is about 1.1e-13 m.
    let params = VectorParams::new(1e-14, 10).unwrap();
    let err = run(&c, &params, &Rigid::IDENTITY).unwrap_err();
    let VectorError::ThresholdBelowResolution { threshold, floor, iteration } = err else { panic!("{err:?}") };
    assert_eq!((threshold, iteration), (1e-14, 0));
    assert!((1e-13..2e-13).contains(&floor), "{floor:e}");
    // Small coordinates: the absolute floor applies, and underflow cannot lower it.
    let mut pts = parallel_points();
    for (i, p) in pts.iter_mut().enumerate() {
        p.nominal = [1e-300 * i as f64, 0.0, 0.0];
    }
    let hits: Vec<V3> = pts.iter().map(|p| p.nominal).collect();
    let provider = HitProvider::new(&pts, &hits).unwrap();
    let params = VectorParams::new(1e-16, 10).unwrap();
    let err = solve_vector_points(&pts, &provider, &params, &Rigid::IDENTITY).unwrap_err();
    assert_eq!(err, VectorError::ThresholdBelowResolution { threshold: 1e-16, floor: THRESHOLD_FLOOR_M, iteration: 0 });
}

#[test]
fn hit_provider_refusals() {
    let (pts, hits) = base();
    let mut p = pts.clone();
    p[3].source = SourceRef::Surface(9);
    assert_eq!(
        HitProvider::new(&p, &hits).unwrap_err(),
        VectorError::InvalidHitSource { index: 3, reason: "not_a_hit" }
    );
    let mut p = pts.clone();
    p[2].source = SourceRef::Hit(8);
    assert_eq!(
        HitProvider::new(&p, &hits).unwrap_err(),
        VectorError::InvalidHitSource { index: 2, reason: "hit_out_of_range" }
    );
    let mut p = pts.clone();
    p[6].source = SourceRef::Hit(1);
    assert_eq!(
        HitProvider::new(&p, &hits).unwrap_err(),
        VectorError::InvalidHitSource { index: 6, reason: "shared_hit" }
    );
    let mut h = hits.clone();
    h[5][2] = f64::NEG_INFINITY;
    assert_eq!(HitProvider::new(&pts, &h).unwrap_err(), VectorError::NanInput { index: 5, field: "hit" });
    // Sources may name the hits in any order.
    let base_run = {
        let provider = HitProvider::new(&pts, &hits).unwrap();
        solve_vector_points(&pts, &provider, &VectorParams::DEFAULT, &Rigid::IDENTITY).unwrap()
    };
    let mut p = pts.clone();
    let mut h = hits.clone();
    h.swap(0, 7);
    p[0].source = SourceRef::Hit(7);
    p[7].source = SourceRef::Hit(0);
    let provider = HitProvider::new(&p, &h).unwrap();
    let out = solve_vector_points(&p, &provider, &VectorParams::DEFAULT, &Rigid::IDENTITY).unwrap();
    assert_eq!(out.final_pose(), base_run.final_pose());
}

// ------------------------------------------------------------------ constants

#[test]
fn pinned_constants() {
    assert_eq!(VECTOR_DETERMINISM, Determinism::D0);
    assert_eq!(VECTOR_SIDE_EFFECT, SideEffect::R1);
    assert_eq!(THRESHOLD_REL, f64::from_bits((1023 - 44) << 52));
    assert_eq!(RPS_RANK_REL, 1e-9);
    assert_eq!(INNER_NLLS.method, Method::GaussNewton);
    assert_eq!(MAX_VECTOR_POINTS, 4096);
    assert_eq!(VectorMode::Exact.code(), "exact");
    assert_eq!(VectorMode::LeastSquares.code(), "least_squares");
    assert_eq!(VectorStatus::Converged.code(), "converged");
    assert_eq!(PointStatus::Locked.code(), "locked");
    assert_eq!(VectorProvisional::RankThreshold.code(), "rank_threshold");
}

/// The AC-1 panel shrunk by `scale` and moved `offset` metres along +x from the frame origin,
/// with its hits transformed the same way (so an exact rigid solution still exists).
fn far_panel(scale: f64, offset: f64) -> (Vec<VectorPoint>, Vec<V3>) {
    let c = case("exact6");
    let pts: Vec<VectorPoint> = c
        .points
        .iter()
        .map(|p| VectorPoint {
            nominal: [p.nominal[0] * scale + offset, p.nominal[1] * scale, p.nominal[2] * scale],
            ..p.clone()
        })
        .collect();
    let hits: Vec<V3> = c.hits.iter().map(|h| [h[0] * scale + offset, h[1] * scale, h[2] * scale]).collect();
    (pts, hits)
}

fn far_run(scale: f64, offset: f64) -> Result<VectorOutput, VectorError> {
    let (pts, hits) = far_panel(scale, offset);
    let provider = HitProvider::new(&pts, &hits).unwrap();
    solve_vector_points(&pts, &provider, &VectorParams::new(1e-2, 10).unwrap(), &Rigid::IDENTITY)
}

#[test]
fn a_small_panel_100_km_from_the_origin_still_converges() {
    // About 2 mm at 1e5 m: the inner solve's column-scaled condition is about 1.4e9.
    let out = far_run(1e-3, 1e5).unwrap();
    assert_eq!(out.status(), VectorStatus::Converged);
    let cond = out.iterations()[1].inner.unwrap().cond;
    assert!((1e9..2e9).contains(&cond), "{cond:e}");
    for (r, p) in out.points().iter().zip(&case("exact6").points) {
        if p.locked {
            assert!(r.deviation_m.unwrap().abs() <= LOCKED_TOL, "{}", p.name);
        }
    }
}

#[test]
fn the_inner_solvers_refusals_pass_through() {
    // The rank check (centroid pivot) passes in every case below, but the inner solve's
    // rotations pivot at the frame origin. The panel is about 2 mm; distances are along +x.
    for (offset, code) in [
        (3e7, "solver_iteration_limit"), // 30,000 km: the step never meets the step tolerance
        (1e8, "solver_ill_conditioned"), // 100,000 km: condition above 1e12
        (1e9, "solver_rank_deficient"),  // 1,000,000 km: numerical rank 4
    ] {
        let err = far_run(1e-3, offset).unwrap_err();
        assert_eq!(err.code(), code, "{offset:e}: {err}");
        assert_eq!(err.iteration(), Some(1));
        assert!(matches!(err, VectorError::Solver { iteration: 1, .. }), "{offset:e}");
    }
}

// ------------------------------------------------------------------ non-finite values in the run

/// Returns `q` for point `at`, the hits otherwise.
struct Planted {
    hits: Vec<V3>,
    at: usize,
    q: V3,
}

impl DeviationProvider for Planted {
    fn counterpart(&self, i: usize, _pose: &Rigid) -> Result<Counterpart, ProviderError> {
        Ok(Counterpart::At(if i == self.at { self.q } else { self.hits[i] }))
    }
}

#[test]
fn overflowing_moved_points_and_deviations_are_nan_in_iteration() {
    let c = case("exact6");
    // A start turning about +z by (0.6, 0.8): R q sums two 1.7e308 products.
    let start = Rigid::new([[0.6, -0.8, 0.0], [0.8, 0.6, 0.0], [0.0, 0.0, 1.0]], [0.0; 3]).unwrap();
    let p = Planted { hits: c.hits.clone(), at: 4, q: [1.7e308, -1.7e308, 0.0] };
    let err = solve_vector_points(&c.points, &p, &VectorParams::DEFAULT, &start).unwrap_err();
    assert_eq!(err, VectorError::NanInIteration { iteration: 0, point: Some(4), op: "moved" });
    // s3's vector is (7, 0, 24) / 25: the deviation sums two large products of one sign.
    let p = Planted { hits: c.hits.clone(), at: 2, q: [1.7e308, 0.0, 1.7e308] };
    let err = solve_vector_points(&c.points, &p, &VectorParams::DEFAULT, &Rigid::IDENTITY).unwrap_err();
    assert_eq!(err, VectorError::NanInIteration { iteration: 0, point: Some(2), op: "deviation" });
}

#[test]
fn an_overflowing_objective_is_nan_in_iteration() {
    let c = case("exact6");
    // A threshold large enough for the resolution floor of 1e200 m coordinates.
    let params = VectorParams::new(1e190, 3).unwrap();
    let p = Planted { hits: c.hits.clone(), at: 0, q: [0.0, 0.0, 1e200] };
    let err = solve_vector_points(&c.points, &p, &params, &Rigid::IDENTITY).unwrap_err();
    assert_eq!(err, VectorError::NanInIteration { iteration: 0, point: None, op: "objective" });
}

#[test]
fn an_overflowing_rank_scale_is_nan_in_iteration() {
    let params = VectorParams::new(1e300, 3).unwrap();
    // Six locks at x = 1.2e308: their centroid sum overflows.
    let mut pts = parallel_points();
    for p in pts.iter_mut() {
        p.nominal[0] = 1.2e308;
    }
    let hits: Vec<V3> = pts.iter().map(|p| p.nominal).collect();
    let provider = HitProvider::new(&pts, &hits).unwrap();
    let err = solve_vector_points(&pts, &provider, &params, &Rigid::IDENTITY).unwrap_err();
    assert_eq!(err, VectorError::NanInIteration { iteration: 0, point: None, op: "centroid" });
    // Alternating signs: the centroid is 0, but the length scale overflows.
    for (i, p) in pts.iter_mut().enumerate() {
        p.nominal[0] = if i % 2 == 0 { 1.2e308 } else { -1.2e308 };
    }
    let hits: Vec<V3> = pts.iter().map(|p| p.nominal).collect();
    let provider = HitProvider::new(&pts, &hits).unwrap();
    let err = solve_vector_points(&pts, &provider, &params, &Rigid::IDENTITY).unwrap_err();
    assert_eq!(err, VectorError::NanInIteration { iteration: 0, point: None, op: "length_scale" });
}

#[test]
fn hit_provider_input_limit() {
    let (pts, hits) = base();
    let many: Vec<VectorPoint> =
        (0..=MAX_VECTOR_POINTS).map(|i| VectorPoint { name: format!("p{i}"), ..pts[0].clone() }).collect();
    assert_eq!(
        HitProvider::new(&many, &hits).unwrap_err(),
        VectorError::InputLimit { what: "points", count: MAX_VECTOR_POINTS + 1, max: MAX_VECTOR_POINTS }
    );
}
