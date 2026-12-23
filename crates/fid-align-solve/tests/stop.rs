//! ALN.BFIT.STOP acceptance criteria AC-1 to AC-5. Every expected value comes from the
//! fixtures `fixtures/aln/bfit/stop-traces.json` and `stop-manifest.json`, written by the
//! independent Python reference `fixtures/aln/bfit/make_stop_traces.py` (whose traces carry
//! hand-written labels), never from running this crate.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fid_align_solve::{
    Converged, FitStatus, Next, StopCriteria, StopError, StopMonitor, Stopped, Verdict, DEFAULT_DIVERGENCE_WINDOW,
    DEFAULT_MAX_ITERATIONS, DEFAULT_OBJECTIVE_REL_TOL, DEFAULT_ROTATION_TOL, DEFAULT_TRANSLATION_TOL,
    STOP_CRITERIA_DECL,
};

// ------------------------------------------------------------------ a small JSON reader

#[derive(Debug, Clone, PartialEq)]
enum J {
    Null,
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

    fn value(&mut self) -> J {
        self.ws();
        match self.b[self.i] {
            b'{' => {
                self.i += 1;
                let mut out = Vec::new();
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
                    assert_ne!(self.b[self.i], b'\\', "escapes are not used by the fixtures");
                    self.i += 1;
                }
                let s = std::str::from_utf8(&self.b[start..self.i]).unwrap().to_string();
                self.i += 1;
                J::Str(s)
            }
            b't' => {
                self.i += 4;
                J::Bool(true)
            }
            b'f' => {
                self.i += 5;
                J::Bool(false)
            }
            b'n' => {
                self.i += 4;
                J::Null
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
    fn get(&self, key: &str) -> Option<&J> {
        match self {
            J::Obj(m) => m.iter().find(|(k, _)| k == key).map(|(_, v)| v),
            _ => panic!("not an object"),
        }
    }

    fn at(&self, key: &str) -> &J {
        self.get(key).unwrap_or_else(|| panic!("missing key {key}"))
    }

    fn arr(&self) -> &[J] {
        match self {
            J::Arr(v) => v,
            _ => panic!("not an array"),
        }
    }

    fn str(&self) -> &str {
        match self {
            J::Str(s) => s,
            _ => panic!("not a string"),
        }
    }

    /// A number, or the strings the reference uses for non-finite values.
    fn f(&self) -> f64 {
        match self {
            J::Num(s) => s.parse().unwrap(),
            J::Str(s) if s == "NaN" => f64::NAN,
            J::Str(s) if s == "Infinity" => f64::INFINITY,
            J::Str(s) if s == "-Infinity" => f64::NEG_INFINITY,
            _ => panic!("not a number: {self:?}"),
        }
    }

    fn u(&self) -> u64 {
        match self {
            J::Num(s) => s.parse().unwrap(),
            _ => panic!("not an integer"),
        }
    }
}

fn load(name: &str) -> J {
    let path = format!("{}/fixtures/aln/bfit/{name}", fid_testkit::WORKSPACE_ROOT);
    let text = std::fs::read(path).unwrap();
    let mut p = P { b: &text, i: 0 };
    let v = p.value();
    p.ws();
    assert_eq!(p.i, text.len(), "trailing bytes in {name}");
    v
}

fn settings(case: &J) -> Vec<(String, f64)> {
    case.at("settings").arr().iter().map(|s| (s.arr()[0].str().to_string(), s.arr()[1].f())).collect()
}

fn criteria(case: &J) -> Result<StopCriteria, StopError> {
    let owned = settings(case);
    let refs: Vec<(&str, f64)> = owned.iter().map(|(n, v)| (n.as_str(), *v)).collect();
    StopCriteria::from_settings(&refs)
}

fn steps(case: &J) -> Vec<(f64, f64, f64)> {
    case.at("steps").arr().iter().map(|s| (s.arr()[0].f(), s.arr()[1].f(), s.arr()[2].f())).collect()
}

fn same(a: f64, b: f64) -> bool {
    a.to_bits() == b.to_bits()
}

// ------------------------------------------------------------------ AC-1, AC-2, AC-3

/// AC-1 (and AC-2, AC-3 through the diverging and never-converging traces): every scripted
/// trace gives the reference's verdict at the reference's iteration, `continue` before it,
/// and the reference's best pose, status, pose and history criterion.
#[test]
fn ac1_traces_match_reference() {
    let fx = load("stop-traces.json");
    let traces = fx.at("traces").arr();
    assert!(traces.len() >= 15);
    for t in traces {
        let name = t.at("name").str();
        let e = t.at("expect");
        let mut m = StopMonitor::new(criteria(t).unwrap(), t.at("start_objective").f()).unwrap();
        let want_iter = e.at("iteration").u();
        let mut last = Verdict::Continue;
        for (k, (dt, dr, f)) in steps(t).into_iter().enumerate() {
            let k = k as u64 + 1;
            last = m.update(k, dt, dr, f).unwrap();
            if k < want_iter {
                assert_eq!(last, Verdict::Continue, "{name}: iteration {k}");
                assert!(m.outcome().is_none(), "{name}: outcome before the end");
            } else {
                break;
            }
        }
        assert_eq!(last.as_str(), e.at("verdict").str(), "{name}");
        assert_eq!(m.last_iteration(), want_iter, "{name}");
        let (bi, bo) = m.best();
        assert_eq!(bi, e.at("best_iteration").u(), "{name}");
        assert!(same(bo, e.at("best_objective").f()), "{name}: best objective {bo}");
        let out = m.outcome().unwrap();
        assert_eq!(out.verdict(), last, "{name}");
        assert_eq!(out.last_iteration(), want_iter, "{name}");
        assert_eq!(out.status().as_str(), e.at("status").str(), "{name}");
        assert_eq!(out.pose_iteration(), e.at("pose_iteration").u(), "{name}");
        assert!(same(out.pose_objective(), e.at("pose_objective").f()), "{name}");
        assert_eq!(out.stopped_by().unwrap().to_string(), e.at("stopped_by").str(), "{name}");
        match e.at("rest") {
            J::Null => assert_eq!(out.rest(), None, "{name}"),
            want => {
                let rest = out.rest().unwrap();
                assert!(same(rest.translation, want.arr()[0].f()), "{name}: {rest:?}");
                assert!(same(rest.rotation, want.arr()[1].f()), "{name}: {rest:?}");
            }
        }
        assert_eq!(out.advice().is_none(), out.status() == FitStatus::Ok, "{name}");
        // A finished monitor refuses further updates (the run cannot continue past its verdict).
        assert_eq!(m.update(want_iter + 1, 0.0, 0.0, 0.0), Err(StopError::Finished), "{name}");
    }
}

/// Every terminal verdict maps to its status: converged runs are `ok`, stopped runs are
/// `not_converged`, never the other way round (REQ-004, REQ-ALN.BFIT-007).
#[test]
fn stopped_is_never_ok() {
    let fx = load("stop-traces.json");
    let mut seen = [false; 4];
    for t in fx.at("traces").arr() {
        let mut m = StopMonitor::new(criteria(t).unwrap(), t.at("start_objective").f()).unwrap();
        for (k, (dt, dr, f)) in steps(t).into_iter().enumerate() {
            if m.update(k as u64 + 1, dt, dr, f).unwrap().is_terminal() {
                break;
            }
        }
        let out = m.outcome().unwrap();
        let (i, status) = match out.verdict() {
            Verdict::Converged(Converged::Increment) => (0, FitStatus::Ok),
            Verdict::Converged(Converged::Objective) => panic!("no run ends with this since D-092"),
            Verdict::Stopped(Stopped::Stalled) => (1, FitStatus::NotConverged),
            Verdict::Stopped(Stopped::MaxIterations) => (2, FitStatus::NotConverged),
            Verdict::Stopped(Stopped::Diverged) => (3, FitStatus::NotConverged),
            Verdict::Continue => panic!("non-terminal outcome"),
        };
        seen[i] = true;
        assert_eq!(out.status(), status);
        if status == FitStatus::NotConverged {
            assert_eq!(out.pose_iteration(), m.best().0, "stopped runs use the best pose");
        }
    }
    assert_eq!(seen, [true; 4], "the fixture covers every verdict");
}

/// AC-2: the objective rises on 5 iterations from the start: `stopped(diverged)` at iteration
/// 5, and the pose used is the lowest-objective one (the start pose, iteration 0). After an
/// improving phase the best pose is the improving phase's minimum.
#[test]
fn ac2_divergence_uses_best_pose() {
    let fx = load("stop-traces.json");
    let t = fx.at("traces").arr().iter().find(|t| t.at("name").str() == "diverges_from_start").unwrap();
    let mut m = StopMonitor::new(StopCriteria::default(), t.at("start_objective").f()).unwrap();
    let mut v = Verdict::Continue;
    for (k, (dt, dr, f)) in steps(t).into_iter().take(5).enumerate() {
        v = m.update(k as u64 + 1, dt, dr, f).unwrap();
    }
    assert_eq!(v, Verdict::Stopped(Stopped::Diverged));
    assert_eq!(m.last_iteration(), 5);
    let out = m.outcome().unwrap();
    assert_eq!(out.status(), FitStatus::NotConverged);
    assert_eq!(out.pose_iteration(), 0);
    assert_eq!(out.pose_objective(), 1.0);

    let t = fx.at("traces").arr().iter().find(|t| t.at("name").str() == "diverges_after_improving").unwrap();
    assert_eq!(t.at("expect").at("iteration").u(), 8);
    assert_eq!(t.at("expect").at("pose_iteration").u(), 3);
}

/// AC-3: a trace that never converges stops at iteration 100 with `stopped(max_iterations)`
/// and status `not_converged`, although the trace has more steps.
#[test]
fn ac3_never_converges() {
    let fx = load("stop-traces.json");
    let t = fx.at("traces").arr().iter().find(|t| t.at("name").str() == "oscillating_never_converges").unwrap();
    let s = steps(t);
    assert!(s.len() > 100);
    let mut m = StopMonitor::new(StopCriteria::default(), t.at("start_objective").f()).unwrap();
    let mut stopped_at = None;
    for (k, (dt, dr, f)) in s.into_iter().enumerate() {
        let v = m.update(k as u64 + 1, dt, dr, f).unwrap();
        if v.is_terminal() {
            assert_eq!(v, Verdict::Stopped(Stopped::MaxIterations));
            stopped_at = Some(k as u64 + 1);
            break;
        }
    }
    assert_eq!(stopped_at, Some(100));
    let out = m.outcome().unwrap();
    assert_eq!(out.status().as_str(), "not_converged");
    assert_eq!(out.stopped_by().unwrap().to_string(), "limit(max_iterations)");
}

/// A `-0.0` tolerance set directly on the struct (not through `from_settings`) is a zero
/// tolerance: the monitor stores it as `+0.0`, so an exact repeat (relative change `+0.0`)
/// still counts as a small change. Same trace and result as `custom_zero_rel_tol_exact_repeat`.
#[test]
fn negative_zero_tolerance_is_zero() {
    let fx = load("stop-traces.json");
    let t = fx.at("traces").arr().iter().find(|t| t.at("name").str() == "custom_zero_rel_tol_exact_repeat").unwrap();
    let e = t.at("expect");
    let c = StopCriteria { objective_rel_tol: -0.0, ..StopCriteria::default() };
    assert!(c.validate().is_ok());
    let mut m = StopMonitor::new(c, t.at("start_objective").f()).unwrap();
    assert_eq!(m.criteria().objective_rel_tol.to_bits(), 0.0f64.to_bits());
    let mut v = Verdict::Continue;
    for (k, (dt, dr, f)) in steps(t).into_iter().enumerate() {
        v = m.update(k as u64 + 1, dt, dr, f).unwrap();
        if v.is_terminal() {
            break;
        }
    }
    assert_eq!(v.as_str(), e.at("verdict").str());
    assert_eq!(v, Verdict::Stopped(Stopped::Stalled));
    assert_eq!(m.last_iteration(), e.at("iteration").u());
    assert_eq!(m.outcome().unwrap().stopped_by().unwrap().to_string(), "limit(objective_rel_tol)");
    // An increment tolerance of zero is stored as `+0.0` too. It cannot be met: what is left is never estimated
    // below the rounding of the data.
    let c = StopCriteria { translation_tol: -0.0, rotation_tol: -0.0, max_iterations: 4, ..StopCriteria::default() };
    let mut m = StopMonitor::new(c, 1.0).unwrap();
    assert_eq!(m.criteria().translation_tol.to_bits(), 0.0f64.to_bits());
    assert_eq!(m.update(1, 0.0, -0.0, 0.5), Ok(Verdict::Continue));
    assert_eq!(m.update(2, 0.0, -0.0, 0.5), Ok(Verdict::Stopped(Stopped::Stalled)));
    assert!(m.outcome().unwrap().rest().unwrap().translation > 0.0);
    assert!(m.outcome().unwrap().advice().unwrap().contains("below the rounding"));
}

/// The rounding of a step grows with the coordinates and with their distance from the origin. Steps that only
/// jitter are settled then, and an estimate says no less than they were.
#[test]
fn rounding_follows_the_extent_of_the_data() {
    let jitter = [(1e-3, 1e-3), (3e-12, 2e-14), (4e-12, 3e-14), (3.5e-12, 1e-14), (4e-12, 3e-14)];
    let run = |reach: f64, size: f64| {
        let mut m = StopMonitor::new(StopCriteria::default(), 1.0).unwrap().with_extent(reach, size, 0.0);
        for (k, (dt, dr)) in jitter.into_iter().enumerate() {
            let v = m.update(k as u64 + 1, dt, dr, 0.5).unwrap();
            if v.is_terminal() {
                return (v, m.rest());
            }
        }
        (Verdict::Continue, m.rest())
    };
    // 100 m away and 10 m large: 64 units of roundoff of 1000 m.
    let (v, rest) = run(100.0, 10.0);
    assert_eq!(v, Verdict::Converged(Converged::Increment));
    // Twice the last step, though that is taken for rounding.
    assert!(rest.unwrap().translation >= 2.0 * 3e-12);
    // Taken for data near the origin, the same steps do not shrink.
    assert_eq!(run(1.0, 1.0), (Verdict::Stopped(Stopped::Stalled), None));
    // A turn still to come moves far points by more: the lever goes into the shift.
    let near = StopMonitor::new(StopCriteria::default(), 1.0).unwrap();
    let rest = |mut m: StopMonitor| {
        for (k, s) in [1e-3, 1e-5, 1e-7].into_iter().enumerate() {
            m.update(k as u64 + 1, s, s, 0.5).unwrap();
        }
        m.rest().unwrap()
    };
    let (at, far) = (rest(near.clone()), rest(near.with_extent(1.0, 1.0, 5.0)));
    assert_eq!((far.rotation, far.translation), (at.rotation, at.translation + 5.0 * at.rotation));
    // Nonsense changes nothing.
    assert_eq!(run(f64::NAN, 0.0), run(1.0, 1.0));
}

/// Another way to step starts the estimate anew (D-092): a small first step of a slow method after large ones of
/// a fast one is no sign of being near.
#[test]
fn a_change_of_method_forgets_the_steps() {
    let steps = [1e-3, 1e-5, 1e-10, 0.97e-10, 0.97 * 0.97e-10];
    let run = |restart: Option<usize>| {
        let mut m = StopMonitor::new(StopCriteria { max_iterations: 5, ..StopCriteria::default() }, 1.0).unwrap();
        for (k, s) in steps.into_iter().enumerate() {
            if restart == Some(k) {
                m.restart();
            }
            if m.update(k as u64 + 1, s, s, 1.0 / (k + 2) as f64).unwrap().is_terminal() {
                break;
            }
        }
        (m.last_iteration(), m.outcome().unwrap().status())
    };
    assert_eq!(run(None), (3, FitStatus::Ok));
    assert_eq!(run(Some(2)), (5, FitStatus::NotConverged));
}

// ------------------------------------------------------------------ errors

/// NaN, infinite and negative inputs fail with the reference's code, input and iteration;
/// a refused update leaves the monitor unchanged.
#[test]
fn error_traces_match_reference() {
    let fx = load("stop-traces.json");
    for t in fx.at("error_traces").arr() {
        let name = t.at("name").str();
        let e = t.at("expect");
        let want_iter = e.at("iteration").u();
        let field = e.at("field").str();
        let check = |err: StopError| {
            assert_eq!(err.code(), e.at("error").str(), "{name}");
            assert_eq!(err.field(), Some(field), "{name}");
            match err {
                StopError::NanInIteration { iteration, .. } | StopError::InvalidIterationValue { iteration, .. } => {
                    assert_eq!(iteration, want_iter, "{name}")
                }
                other => panic!("{name}: {other:?}"),
            }
        };
        let mut m = match StopMonitor::new(StopCriteria::default(), t.at("start_objective").f()) {
            Ok(m) => m,
            Err(err) => {
                assert_eq!(want_iter, 0, "{name}");
                check(err);
                continue;
            }
        };
        let mut failed = false;
        for (k, (dt, dr, f)) in steps(t).into_iter().enumerate() {
            let k = k as u64 + 1;
            let before = (m.last_iteration(), m.best(), m.verdict());
            match m.update(k, dt, dr, f) {
                Ok(v) => assert_eq!(v, Verdict::Continue, "{name}"),
                Err(err) => {
                    assert_eq!(k, want_iter, "{name}");
                    check(err);
                    assert_eq!((m.last_iteration(), m.best(), m.verdict()), before, "{name}: state changed");
                    // The run can go on with a valid value for the same iteration.
                    assert!(m.update(k, 1.0, 1.0, 1.0).is_ok(), "{name}");
                    failed = true;
                    break;
                }
            }
        }
        assert!(failed, "{name}: no error");
    }
}

/// Iterations must run 1, 2, 3, ... with no gap or repeat, so the iteration limit cannot be
/// skipped.
#[test]
fn iteration_numbers_are_sequential() {
    let mut m = StopMonitor::new(StopCriteria::default(), 1.0).unwrap();
    assert_eq!(m.update(0, 1.0, 1.0, 1.0), Err(StopError::BadIteration { expected: 1, found: 0 }));
    assert_eq!(m.update(2, 1.0, 1.0, 1.0), Err(StopError::BadIteration { expected: 1, found: 2 }));
    assert_eq!(m.update(1, 1.0, 1.0, 0.5), Ok(Verdict::Continue));
    assert_eq!(m.update(1, 1.0, 1.0, 0.5).unwrap_err().code(), "stop_bad_iteration");
    assert_eq!(m.update(100, 1.0, 1.0, 0.5).unwrap_err().code(), "stop_bad_iteration");
    assert_eq!(m.last_iteration(), 1);
}

// ------------------------------------------------------------------ AC-4: criteria

/// AC-4 and REQ-005: criteria cases give the reference's error and field, or its criteria.
#[test]
fn ac4_criteria_cases_match_reference() {
    let fx = load("stop-traces.json");
    let cases = fx.at("criteria_cases").arr();
    let ac4 = cases.iter().find(|c| c.at("name").str() == "translation_tol_negative").unwrap();
    assert_eq!(settings(ac4), vec![("translation_tol".to_string(), -1.0)]);
    for c in cases {
        let name = c.at("name").str();
        let e = c.at("expect");
        match (criteria(c), e.get("error")) {
            (Err(err), Some(code)) => {
                assert_eq!(err.code(), code.str(), "{name}");
                assert_eq!(err.field(), e.get("field").map(J::str), "{name}");
            }
            (Ok(got), None) => {
                let w = e.at("criteria");
                assert_eq!(got.max_iterations, w.at("max_iterations").u(), "{name}");
                assert!(same(got.translation_tol, w.at("translation_tol").f()), "{name}");
                assert!(same(got.rotation_tol, w.at("rotation_tol").f()), "{name}");
                assert!(same(got.objective_rel_tol, w.at("objective_rel_tol").f()), "{name}");
                assert_eq!(got.divergence_window, w.at("divergence_window").u(), "{name}");
                assert!(got.validate().is_ok());
            }
            (got, _) => panic!("{name}: {got:?}"),
        }
    }
}

/// AC-4 on the struct itself, and the monitor refuses invalid criteria.
#[test]
fn ac4_validate_names_the_field() {
    let mut c = StopCriteria { translation_tol: -1.0, ..StopCriteria::default() };
    let err = c.validate().unwrap_err();
    assert_eq!(err, StopError::InvalidStopCriteria { field: "translation_tol" });
    assert_eq!(err.to_string(), "invalid_stop_criteria: translation_tol");
    assert_eq!(StopMonitor::new(c, 1.0).unwrap_err(), err);
    c.translation_tol = -0.0;
    assert!(c.validate().is_ok());
    for (bad, field) in [
        (StopCriteria { max_iterations: 0, ..StopCriteria::default() }, "max_iterations"),
        (StopCriteria { max_iterations: 100_001, ..StopCriteria::default() }, "max_iterations"),
        (StopCriteria { rotation_tol: f64::NAN, ..StopCriteria::default() }, "rotation_tol"),
        (StopCriteria { objective_rel_tol: f64::INFINITY, ..StopCriteria::default() }, "objective_rel_tol"),
        (StopCriteria { divergence_window: 0, ..StopCriteria::default() }, "divergence_window"),
        // Declaration order: the first bad field is named.
        (StopCriteria { max_iterations: 0, translation_tol: -1.0, ..StopCriteria::default() }, "max_iterations"),
    ] {
        assert_eq!(bad.validate(), Err(StopError::InvalidStopCriteria { field }));
    }
    assert!(StopCriteria { max_iterations: 100_000, ..StopCriteria::default() }.validate().is_ok());
}

/// REQ-001: the defaults.
#[test]
fn defaults() {
    let fx = load("stop-traces.json");
    let d = fx.at("defaults");
    let c = StopCriteria::default();
    assert_eq!(c.max_iterations, d.at("max_iterations").u());
    assert!(same(c.translation_tol, d.at("translation_tol").f()));
    assert!(same(c.rotation_tol, d.at("rotation_tol").f()));
    assert!(same(c.objective_rel_tol, d.at("objective_rel_tol").f()));
    assert_eq!(c.divergence_window, d.at("divergence_window").u());
    assert_eq!(
        (DEFAULT_MAX_ITERATIONS, DEFAULT_TRANSLATION_TOL, DEFAULT_ROTATION_TOL, DEFAULT_OBJECTIVE_REL_TOL),
        (100, 1e-9, 1e-9, 1e-12)
    );
    assert_eq!(DEFAULT_DIVERGENCE_WINDOW, 5);
    assert!(c.validate().is_ok());
}

// ------------------------------------------------------------------ AC-5: manifest

/// AC-5 and REQ-006: the manifest entry of `align.run_bestfit@1` (reference fixture, checked
/// in CI by `cargo xtask convergence-check`) lists the five criteria with units and defaults,
/// equal to this crate's declaration, whose defaults are the values `StopCriteria` uses.
#[test]
fn ac5_manifest_declares_the_five_criteria() {
    let fx = load("stop-manifest.json");
    let cmds = fx.at("commands").arr();
    let cmd = cmds.iter().find(|c| c.at("id").str() == "align.run_bestfit" && c.at("major").u() == 1).unwrap();
    assert_eq!(cmd.at("iterative"), &J::Bool(true));
    let block = cmd.at("convergence").arr();
    assert_eq!(block.len(), 5);
    assert_eq!(STOP_CRITERIA_DECL.len(), 5);
    for (got, want) in STOP_CRITERIA_DECL.iter().zip(block) {
        assert_eq!(got.name, want.at("name").str());
        assert_eq!(got.unit, want.at("unit").str());
        assert_eq!(got.default, want.at("default").str());
        assert_eq!(got.meaning, want.at("meaning").str());
        // fid-xtask convergence-check: at most 120 characters, no control character.
        assert!(got.meaning.chars().count() <= 120 && !got.meaning.chars().any(char::is_control), "{}", got.name);
    }
    // The declared defaults are the defaults in force: setting each to its declared text
    // gives the default criteria.
    let parsed: Vec<(&str, f64)> = STOP_CRITERIA_DECL.iter().map(|d| (d.name, d.default.parse().unwrap())).collect();
    assert_eq!(StopCriteria::from_settings(&parsed).unwrap(), StopCriteria::default());
    let units: Vec<(&str, &str)> = STOP_CRITERIA_DECL.iter().map(|d| (d.name, d.unit)).collect();
    assert_eq!(
        units,
        [
            ("max_iterations", "1"),
            ("translation_tol", "m"),
            ("rotation_tol", "rad"),
            ("objective_rel_tol", "1"),
            ("divergence_window", "1")
        ]
    );
}

/// REQ-010: two ways to settle, one by 0.5 and one by 0.999 per step. The fast one hides the slow one, so the
/// estimate from the steps is far too small. The full step from the pose is as long as what is left and shows it.
#[test]
fn a_slow_mode_behind_a_fast_one_is_not_an_end() {
    let left = |k: i32| 1e-3 * 0.5f64.powi(k) + 3e-8 * 0.999f64.powi(k);
    let feed = |next: &dyn Fn(i32) -> Option<Next>| {
        let mut m = StopMonitor::new(StopCriteria::default(), 1.0).unwrap();
        for k in 1..=100 {
            let step = left(k - 1) - left(k);
            let next = || next(k);
            if m.update_with(k as u64, step, 0.0, 0.5f64.powi(k), next).unwrap().is_terminal() {
                break;
            }
        }
        m.outcome().unwrap()
    };
    assert_eq!(feed(&|k| Some(Next::Whole(left(k), 0.0))).status(), FitStatus::NotConverged);
    for no in [None, Some(f64::NAN), Some(f64::INFINITY), Some(-1.0)] {
        assert_eq!(feed(&|_| no.map(|n| Next::Whole(n, 0.0))).status(), FitStatus::NotConverged, "{no:?}");
    }
    // With the next step of the run alone, which hides the slow mode as well, it would end too early.
    let blind = feed(&|k| Some(Next::Part(left(k) - left(k + 1), 0.0)));
    assert_eq!(blind.status(), FitStatus::Ok);
    assert!(left(blind.last_iteration() as i32) > 2e-8 && blind.rest().unwrap().translation < 1e-9);
}

/// REQ-010: one step that is short by chance, because a part of the motion changed its sign, is not an end.
#[test]
fn a_single_short_step_is_not_an_end() {
    let step = |k: u64| if k == 3 { 1e-12 } else { 1e-6 * 0.9f64.powi(k as i32) };
    let mut m = StopMonitor::new(StopCriteria::default(), 1.0).unwrap();
    for k in 1..=100 {
        let verdict = m.update_with(k, step(k), 0.0, 1.0 / k as f64, || Some(Next::Part(step(k + 1), 0.0))).unwrap();
        assert!(k != 3 || m.unconfirmed());
        if verdict.is_terminal() {
            break;
        }
    }
    let out = m.outcome().unwrap();
    assert_eq!(out.status(), FitStatus::Ok);
    let left = step(out.last_iteration()) * 9.0;
    assert!(left <= out.rest().unwrap().translation && left < 1e-9, "{left:e}");
}
