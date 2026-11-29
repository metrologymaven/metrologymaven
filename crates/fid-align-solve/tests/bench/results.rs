//! The generated results file `fid.aln.bfit.bench.results/1` (REQ-ALN.BFIT.BENCH-006).
//!
//! Kernel canonical JSON (`fid-kci`: strings, arrays and objects only, keys sorted, every
//! number a string). Numbers are written with Rust's shortest round-trip `{:e}` form, so each
//! value has one spelling. Every field is required, including the tolerances the gate was
//! judged against, so a reader never has to assume one. The reader refuses a byte-order
//! mark, control characters, non-canonical bytes, other format versions and missing or
//! malformed required fields (top level and in every run: the algorithm, which must equal the
//! run's entry in `algorithms`, the gate with its verdict, tolerances and provisional rules,
//! the noisy statistics' exact key set, and the timing block), and everything the writer emits
//! reads back.
//!
//! The gate block is recomputed from the run's noise-free results when the document is
//! built ([`accuracy_gate`]), so a hand-built [`BenchRun`] can never publish a verdict that
//! does not follow from its `clean` results. The verdict is judged against `[unverified]`
//! limits, so the block names them under `provisional_rules` (D-045). A wall time is recorded
//! with `wall_time_basis: environment_dependent_not_a_claim`; when the timing gate was not
//! evaluated, `provisional` is `not_applicable`.

use std::fs;
use std::path::Path;

use fid_kci::kci::json::{to_canonical, Json, MAX_DEPTH};
use fid_kci::AlgorithmId;
use fid_types::Digest;

use super::corpus::BenchError;
use super::harness::{
    accuracy_gate, AccuracyGate, BenchRun, CaseOutcome, FamilyStats, TimingGate, TimingResult, MAX_DEFECT,
    ROTATION_TOL_RAD, TIMING_LIMIT, TRANSLATION_TOL_M,
};

/// The results format and version.
pub const RESULTS_FORMAT: &str = "fid.aln.bfit.bench.results/1";
/// Largest results file the reader accepts, bytes.
pub const MAX_RESULTS_BYTES: usize = 16 * 1024 * 1024;
/// The rules the accuracy verdict rests on that are not verified (D-045).
pub const PROVISIONAL_RULES: [&str; 2] = ["REQ-ALN.BFIT.BENCH-003", "max_orthonormality_defect"];
/// The basis of every recorded wall time: measured on whatever machine ran it, not a claim.
pub const WALL_TIME_BASIS: &str = "environment_dependent_not_a_claim";
/// The keys of one family's noisy statistics, sorted.
pub const NOISY_KEYS: [&str; 8] = [
    "cases",
    "family",
    "rotation_max_rad",
    "rotation_mean_rad",
    "solved",
    "solver_failures",
    "translation_max_m",
    "translation_mean_m",
];

/// The provenance a results file is generated with (REQ-006).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Provenance {
    pub corpus_digest: Digest,
    pub timing_digest: Digest,
    pub seed: u64,
    /// The workspace version of the kernel crates (`fid-align-solve`'s package version).
    pub kernel_version: String,
}

fn s(x: &str) -> Json {
    Json::Str(x.to_string())
}

fn num(x: f64) -> Json {
    // +0.0 folds -0.0 so zero has one spelling.
    Json::Str(format!("{:e}", x + 0.0))
}

fn opt(x: Option<f64>) -> Json {
    match x {
        Some(v) => num(v),
        None => s("none"),
    }
}

fn obj(members: Vec<(&str, Json)>) -> Json {
    Json::Obj(members.into_iter().map(|(k, v)| (k.to_string(), v)).collect())
}

fn outcome(o: &CaseOutcome) -> Vec<(&'static str, Json)> {
    match o {
        CaseOutcome::Solved(e) => vec![
            ("status", s("solved")),
            ("translation_m", num(e.translation_m)),
            ("translation_bound_m", num(e.translation_bound_m)),
            ("rotation_rad", num(e.rotation_rad)),
            ("rotation_bound_rad", num(e.rotation_bound_rad)),
        ],
        CaseOutcome::Failed { code } => vec![("status", s("failed")), ("code", s(code))],
    }
}

fn gate_json(g: &AccuracyGate) -> Json {
    obj(vec![
        ("verdict", s(if g.passed() { "pass" } else { "fail" })),
        ("cases", s(&g.cases.to_string())),
        ("checks", s(&g.checks.to_string())),
        ("translation_tol_m", num(TRANSLATION_TOL_M)),
        ("rotation_tol_rad", num(ROTATION_TOL_RAD)),
        ("max_orthonormality_defect", num(MAX_DEFECT)),
        ("provisional_rules", Json::Arr(PROVISIONAL_RULES.iter().copied().map(s).collect())),
        (
            "failures",
            Json::Arr(
                g.failures
                    .iter()
                    .map(|f| {
                        obj(vec![
                            ("id", s(&f.id)),
                            ("reasons", Json::Arr(f.reasons.iter().map(String::as_str).map(s).collect())),
                        ])
                    })
                    .collect(),
            ),
        ),
    ])
}

fn stats_json(f: &FamilyStats) -> Json {
    obj(vec![
        ("family", s(f.family.name())),
        ("cases", s(&f.cases.to_string())),
        ("solved", s(&f.solved.to_string())),
        (
            "solver_failures",
            Json::Arr(f.solver_failures.iter().map(|(id, code)| obj(vec![("id", s(id)), ("code", s(code))])).collect()),
        ),
        ("translation_mean_m", opt(f.translation_mean_m)),
        ("translation_max_m", opt(f.translation_max_m)),
        ("rotation_mean_rad", opt(f.rotation_mean_rad)),
        ("rotation_max_rad", opt(f.rotation_max_rad)),
    ])
}

fn timing_json(t: Option<&TimingResult>) -> Json {
    let Some(t) = t else { return obj(vec![("status", s("not_run")), ("reason", s("no_timing_case"))]) };
    let (gate, hardware) = match &t.gate {
        TimingGate::NotRun { reason } => (format!("not_run:{reason}"), "none".to_string()),
        TimingGate::Pass { hardware } => ("pass".to_string(), hardware.clone()),
        TimingGate::Fail { hardware } => ("fail".to_string(), hardware.clone()),
    };
    obj(vec![
        ("status", s("run")),
        ("points", s(&t.points.to_string())),
        ("triangles", s(&t.triangles.to_string())),
        ("wall_time_ns", s(&t.wall.as_nanos().to_string())),
        ("limit_ns", s(&TIMING_LIMIT.as_nanos().to_string())),
        ("gate", s(&gate)),
        ("hardware_claim", s(&hardware)),
        ("provisional", s(if t.gate.is_provisional() { "true" } else { "not_applicable" })),
        ("wall_time_basis", s(WALL_TIME_BASIS)),
        ("timed_scope", s(&t.scope)),
        ("solve", obj(outcome(&t.outcome))),
    ])
}

/// The results document of `runs` under `prov`. Each run's gate block is recomputed from its
/// `clean` results; the run's own `gate` field is not trusted.
pub fn results_json(prov: &Provenance, runs: &[BenchRun]) -> Json {
    obj(vec![
        ("format", s(RESULTS_FORMAT)),
        ("corpus_digest", s(prov.corpus_digest.as_str())),
        ("timing_digest", s(prov.timing_digest.as_str())),
        ("seed", s(&prov.seed.to_string())),
        ("kernel_version", s(&prov.kernel_version)),
        ("algorithms", Json::Arr(runs.iter().map(|r| s(&r.algorithm)).collect())),
        (
            "runs",
            Json::Arr(
                runs.iter()
                    .map(|r| {
                        obj(vec![
                            ("algorithm", s(&r.algorithm)),
                            (
                                "clean",
                                Json::Arr(
                                    r.clean
                                        .iter()
                                        .map(|c| {
                                            let mut m = vec![("id", s(&c.id)), ("family", s(c.family.name()))];
                                            m.extend(outcome(&c.outcome));
                                            obj(m)
                                        })
                                        .collect(),
                                ),
                            ),
                            ("gate", gate_json(&accuracy_gate(&r.clean))),
                            ("noisy", Json::Arr(r.noisy.iter().map(stats_json).collect())),
                            ("timing", timing_json(r.timing.as_ref())),
                        ])
                    })
                    .collect(),
            ),
        ),
    ])
}

/// Writes the results file (canonical bytes). The bytes are read back with [`read_results`]
/// before anything is written, so the writer never emits a file its reader refuses (for
/// example an algorithm ID that is not `module.feature.method@x.y.z`, or a control character
/// in a solver's failure code); such a document is `write_failed` and nothing is written.
pub fn write_results(target: &Path, prov: &Provenance, runs: &[BenchRun]) -> Result<Vec<u8>, BenchError> {
    let fail = |reason: String| BenchError::WriteFailed { target: target.display().to_string(), reason };
    let bytes = to_canonical(&results_json(prov, runs)).map_err(|e| fail(e.code().to_string()))?;
    read_results(&bytes).map_err(|e| fail(format!("would_not_read_back:{e:?}")))?;
    fs::write(target, &bytes).map_err(|e| fail(e.kind().to_string()))?;
    Ok(bytes)
}

// ------------------------------------------------------------------ reader

/// Why a results file was refused.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReadError {
    TooLarge {
        bytes: usize,
    },
    ByteOrderMark,
    ControlCharacter {
        offset: usize,
    },
    Syntax {
        offset: usize,
        what: &'static str,
    },
    TooDeep,
    NotCanonical,
    UnsupportedFormat {
        found: String,
    },
    Missing {
        field: &'static str,
    },
    Malformed {
        field: &'static str,
    },
    /// A required field of run `run` (0-based) is missing.
    RunMissing {
        run: usize,
        field: &'static str,
    },
    /// A field of run `run` is malformed or inconsistent with the rest of the document.
    RunMalformed {
        run: usize,
        field: &'static str,
    },
}

/// The fields REQ-006 requires, as read back.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResultsSummary {
    pub corpus_digest: Digest,
    pub algorithms: Vec<AlgorithmId>,
    pub kernel_version: String,
    pub seed: u64,
    pub document: Json,
}

struct Reader<'a> {
    b: &'a [u8],
    i: usize,
}

impl Reader<'_> {
    fn err(&self, what: &'static str) -> ReadError {
        ReadError::Syntax { offset: self.i, what }
    }

    fn byte(&mut self) -> Result<u8, ReadError> {
        let c = *self.b.get(self.i).ok_or_else(|| self.err("unexpected_end"))?;
        self.i += 1;
        Ok(c)
    }

    fn expect(&mut self, c: u8, what: &'static str) -> Result<(), ReadError> {
        if self.byte()? == c {
            Ok(())
        } else {
            self.i -= 1;
            Err(self.err(what))
        }
    }

    fn string(&mut self) -> Result<String, ReadError> {
        self.expect(b'"', "expected_string")?;
        let mut out: Vec<u8> = Vec::new();
        loop {
            let at = self.i;
            let c = self.byte()?;
            match c {
                b'"' => break,
                b'\\' => {
                    let e = self.byte()?;
                    match e {
                        b'"' => out.push(b'"'),
                        b'\\' => out.push(b'\\'),
                        b'b' => out.push(8),
                        b'f' => out.push(12),
                        b'n' => out.push(b'\n'),
                        b'r' => out.push(b'\r'),
                        b't' => out.push(b'\t'),
                        b'u' => {
                            let mut v: u32 = 0;
                            for _ in 0..4 {
                                let h = self.byte()?;
                                let d = (h as char).to_digit(16).ok_or_else(|| self.err("bad_escape"))?;
                                v = v * 16 + d;
                            }
                            // The canonical writer escapes only control characters this way.
                            if v >= 0x20 {
                                return Err(self.err("bad_escape"));
                            }
                            out.push(v as u8);
                        }
                        _ => return Err(self.err("bad_escape")),
                    }
                }
                c if c < 0x20 || c == 0x7f => return Err(ReadError::ControlCharacter { offset: at }),
                c => out.push(c),
            }
        }
        let text = String::from_utf8(out).map_err(|_| self.err("invalid_utf8"))?;
        if text.chars().any(|ch| ch.is_control()) {
            return Err(ReadError::ControlCharacter { offset: self.i });
        }
        Ok(text)
    }

    fn value(&mut self, depth: usize) -> Result<Json, ReadError> {
        if depth > MAX_DEPTH {
            return Err(ReadError::TooDeep);
        }
        match self.b.get(self.i) {
            Some(b'"') => Ok(Json::Str(self.string()?)),
            Some(b'[') => {
                self.i += 1;
                let mut out = Vec::new();
                if self.b.get(self.i) == Some(&b']') {
                    self.i += 1;
                    return Ok(Json::Arr(out));
                }
                loop {
                    out.push(self.value(depth + 1)?);
                    match self.byte()? {
                        b',' => continue,
                        b']' => return Ok(Json::Arr(out)),
                        _ => {
                            self.i -= 1;
                            return Err(self.err("bad_array"));
                        }
                    }
                }
            }
            Some(b'{') => {
                self.i += 1;
                let mut out = Vec::new();
                if self.b.get(self.i) == Some(&b'}') {
                    self.i += 1;
                    return Ok(Json::Obj(out));
                }
                loop {
                    let k = self.string()?;
                    self.expect(b':', "expected_colon")?;
                    let v = self.value(depth + 1)?;
                    out.push((k, v));
                    match self.byte()? {
                        b',' => continue,
                        b'}' => return Ok(Json::Obj(out)),
                        _ => {
                            self.i -= 1;
                            return Err(self.err("bad_object"));
                        }
                    }
                }
            }
            Some(_) => Err(self.err("unexpected_byte")),
            None => Err(self.err("unexpected_end")),
        }
    }
}

fn field<'a>(doc: &'a Json, key: &'static str) -> Result<&'a Json, ReadError> {
    match doc {
        Json::Obj(m) => m.iter().find(|(k, _)| k == key).map(|(_, v)| v).ok_or(ReadError::Missing { field: key }),
        _ => Err(ReadError::Malformed { field: key }),
    }
}

fn text<'a>(doc: &'a Json, key: &'static str) -> Result<&'a str, ReadError> {
    match field(doc, key)? {
        Json::Str(v) => Ok(v),
        _ => Err(ReadError::Malformed { field: key }),
    }
}

fn is_semver(v: &str) -> bool {
    let parts: Vec<&str> = v.split('.').collect();
    parts.len() == 3
        && parts
            .iter()
            .all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()) && (p.len() == 1 || !p.starts_with('0')))
}

/// Reads a results file and checks the fields REQ-006 requires.
pub fn read_results(bytes: &[u8]) -> Result<ResultsSummary, ReadError> {
    if bytes.len() > MAX_RESULTS_BYTES {
        return Err(ReadError::TooLarge { bytes: bytes.len() });
    }
    if bytes.starts_with(&[0xEF, 0xBB, 0xBF]) {
        return Err(ReadError::ByteOrderMark);
    }
    let mut r = Reader { b: bytes, i: 0 };
    let doc = r.value(0)?;
    if r.i != bytes.len() {
        return Err(ReadError::Syntax { offset: r.i, what: "trailing_bytes" });
    }
    // Canonical bytes only: one spelling per document (sorted keys, no duplicates, no
    // whitespace, canonical escapes).
    match to_canonical(&doc) {
        Ok(canon) if canon == bytes => {}
        _ => return Err(ReadError::NotCanonical),
    }
    let format = text(&doc, "format")?;
    if format != RESULTS_FORMAT {
        return Err(ReadError::UnsupportedFormat { found: format.to_string() });
    }
    let corpus_digest =
        Digest::parse(text(&doc, "corpus_digest")?).map_err(|_| ReadError::Malformed { field: "corpus_digest" })?;
    Digest::parse(text(&doc, "timing_digest")?).map_err(|_| ReadError::Malformed { field: "timing_digest" })?;
    let kernel_version = text(&doc, "kernel_version")?.to_string();
    if !is_semver(&kernel_version) {
        return Err(ReadError::Malformed { field: "kernel_version" });
    }
    let seed_text = text(&doc, "seed")?;
    let seed = super::corpus::parse_seed(seed_text).map_err(|_| ReadError::Malformed { field: "seed" })?;
    let Json::Arr(algs) = field(&doc, "algorithms")? else { return Err(ReadError::Malformed { field: "algorithms" }) };
    if algs.is_empty() {
        return Err(ReadError::Malformed { field: "algorithms" });
    }
    let mut algorithms = Vec::with_capacity(algs.len());
    for a in algs {
        let Json::Str(a) = a else { return Err(ReadError::Malformed { field: "algorithms" }) };
        algorithms.push(AlgorithmId::parse(a).map_err(|_| ReadError::Malformed { field: "algorithms" })?);
    }
    let Json::Arr(runs) = field(&doc, "runs")? else { return Err(ReadError::Malformed { field: "runs" }) };
    if runs.len() != algorithms.len() {
        return Err(ReadError::Malformed { field: "runs" });
    }
    for (i, (run, alg)) in runs.iter().zip(algs).enumerate() {
        check_run(i, run, alg)?;
    }
    Ok(ResultsSummary { corpus_digest, algorithms, kernel_version, seed, document: doc })
}

// ------------------------------------------------------------------ per-run checks

/// `key` of object `o` inside run `run`; `at` names it in errors.
fn run_field<'a>(run: usize, o: &'a Json, key: &str, at: &'static str) -> Result<&'a Json, ReadError> {
    match o {
        Json::Obj(m) => {
            m.iter().find(|(k, _)| k == key).map(|(_, v)| v).ok_or(ReadError::RunMissing { run, field: at })
        }
        _ => Err(ReadError::RunMalformed { run, field: at }),
    }
}

fn run_text<'a>(run: usize, o: &'a Json, key: &str, at: &'static str) -> Result<&'a str, ReadError> {
    match run_field(run, o, key, at)? {
        Json::Str(v) => Ok(v),
        _ => Err(ReadError::RunMalformed { run, field: at }),
    }
}

fn run_arr<'a>(run: usize, o: &'a Json, key: &str, at: &'static str) -> Result<&'a [Json], ReadError> {
    match run_field(run, o, key, at)? {
        Json::Arr(v) => Ok(v),
        _ => Err(ReadError::RunMalformed { run, field: at }),
    }
}

fn run_count(run: usize, o: &Json, key: &str, at: &'static str) -> Result<u64, ReadError> {
    super::corpus::parse_seed(run_text(run, o, key, at)?).map_err(|_| ReadError::RunMalformed { run, field: at })
}

/// `value` must be exactly `want` (fixed design values of format version 1).
fn run_fixed(run: usize, o: &Json, key: &str, at: &'static str, want: &str) -> Result<(), ReadError> {
    if run_text(run, o, key, at)? == want {
        Ok(())
    } else {
        Err(ReadError::RunMalformed { run, field: at })
    }
}

fn spelled(x: f64) -> String {
    format!("{:e}", x + 0.0)
}

fn check_run(run: usize, r: &Json, alg: &Json) -> Result<(), ReadError> {
    let bad = |field| ReadError::RunMalformed { run, field };
    // The run's algorithm is the top-level entry at the same index.
    let algorithm = run_text(run, r, "algorithm", "algorithm")?;
    if !matches!(alg, Json::Str(a) if a == algorithm) {
        return Err(bad("algorithm"));
    }
    run_arr(run, r, "clean", "clean")?;

    // The gate: verdict, the tolerances it was judged against, the provisional rules, and a
    // verdict consistent with its own failures and case count.
    let gate = run_field(run, r, "gate", "gate")?;
    let verdict = run_text(run, gate, "verdict", "gate.verdict")?;
    run_fixed(run, gate, "translation_tol_m", "gate.translation_tol_m", &spelled(TRANSLATION_TOL_M))?;
    run_fixed(run, gate, "rotation_tol_rad", "gate.rotation_tol_rad", &spelled(ROTATION_TOL_RAD))?;
    run_fixed(run, gate, "max_orthonormality_defect", "gate.max_orthonormality_defect", &spelled(MAX_DEFECT))?;
    let rules = run_arr(run, gate, "provisional_rules", "gate.provisional_rules")?;
    let want_rules: Vec<Json> = PROVISIONAL_RULES.iter().copied().map(s).collect();
    if rules != want_rules.as_slice() {
        return Err(bad("gate.provisional_rules"));
    }
    let cases = run_count(run, gate, "cases", "gate.cases")?;
    run_count(run, gate, "checks", "gate.checks")?;
    let failures = run_arr(run, gate, "failures", "gate.failures")?;
    let passed = cases > 0 && failures.is_empty();
    match verdict {
        "pass" if passed => {}
        "fail" if !passed => {}
        _ => return Err(bad("gate.verdict")),
    }

    // Noisy statistics: one object per family, in family order, with exactly these keys.
    let noisy = run_arr(run, r, "noisy", "noisy")?;
    let families = ["prismatic", "freeform", "cylinder"];
    if noisy.len() != families.len() {
        return Err(bad("noisy"));
    }
    for (f, want) in noisy.iter().zip(families) {
        let Json::Obj(m) = f else { return Err(bad("noisy")) };
        let mut keys: Vec<&str> = m.iter().map(|(k, _)| k.as_str()).collect();
        keys.sort_unstable();
        if keys != NOISY_KEYS {
            return Err(bad("noisy.keys"));
        }
        run_fixed(run, f, "family", "noisy.family", want)?;
    }

    // Timing: not run (with its reason) or run with every field, and `provisional` agreeing
    // with whether the gate was evaluated.
    let timing = run_field(run, r, "timing", "timing")?;
    match run_text(run, timing, "status", "timing.status")? {
        "not_run" => {
            run_text(run, timing, "reason", "timing.reason")?;
        }
        "run" => {
            run_count(run, timing, "points", "timing.points")?;
            run_count(run, timing, "triangles", "timing.triangles")?;
            run_count(run, timing, "wall_time_ns", "timing.wall_time_ns")?;
            run_count(run, timing, "limit_ns", "timing.limit_ns")?;
            run_text(run, timing, "hardware_claim", "timing.hardware_claim")?;
            run_text(run, timing, "timed_scope", "timing.timed_scope")?;
            run_field(run, timing, "solve", "timing.solve")?;
            run_fixed(run, timing, "wall_time_basis", "timing.wall_time_basis", WALL_TIME_BASIS)?;
            let gate = run_text(run, timing, "gate", "timing.gate")?;
            let provisional = run_text(run, timing, "provisional", "timing.provisional")?;
            let evaluated = match gate {
                "pass" | "fail" => true,
                g if g.starts_with("not_run:") => false,
                _ => return Err(bad("timing.gate")),
            };
            match (evaluated, provisional) {
                (true, "true") | (false, "not_applicable") => {}
                _ => return Err(bad("timing.provisional")),
            }
        }
        _ => return Err(bad("timing.status")),
    }
    Ok(())
}
