//! `rdl.run_suite@1` (W2, `UNC.ORS.RUN`): evaluates the cases of reference suites and compares the
//! results with what the cases state.
//!
//! **Who evaluates.** The runner calls no solver. It gives the input of a case to a [`SuiteHost`],
//! which calls the registry command the input names through the command bus. That has to be the command
//! the aim of the data set names: `align.run_321.exact` is a case for `align.run_321@1`.
//!
//! **What is compared.** A number passes if `|d| + U_d <= tolerance`, as in the self-test
//! (`UNC.RDL.AST`): `U_d` is the uncertainty of the reference, and the left side is rounded up. Both
//! are compared in m, rad or 1. An outcome such as `CONFORMS` passes only if it is the same word.
//!
//! **What a case comes to** ([`Verdict`]): `passed`, `failed`, `error` if there is no result to compare,
//! which fails the run, or `not_applicable` if its row of the decision table is marked unsupported. That
//! is counted on its own and is no pass.
//!
//! **Shards.** A case belongs to the shard that the SHA-256 of its ID says, so the same case is in
//! the same shard whatever else there is. [`RunRecord::merge`] puts a complete set of shards together
//! and gives the record that one run would have given, to the byte. The record holds no time. It has the
//! digest of the list of all cases of each suite, so a case that is missing from the shards is found. That
//! guards against loss and mistakes; a record is not signed.

use crate::check::check_suite;
use crate::command::SuiteStore;
use crate::suite::{parse_handle, Suite};
use fid_canon::{digest_bytes, parse_with_limits, to_canonical_bytes, CValue};
use fid_gps::dmt::row::RowStatus;
use fid_rdl::selftest::noted;
use fid_rdl::{BlobRef, HexF64, Kind, RdlDataset};
use fid_registry::{fid_command, fid_commands, FidSchema};
use fid_types::{CommandId, Digest};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

/// `rdl.run_suite@1`.
pub const RUN_SUITE: &str = "rdl.run_suite@1";
/// `schema` of a [`RunRecord`].
pub const RUN_SCHEMA: &str = "ors-run/v1";
/// `schema` of [`RunRecord::stats_document`].
pub const STATS_SCHEMA: &str = "ors-stats/v1";
/// Most shards.
pub const MAX_SHARDS: u32 = 1024;
/// Largest input of a case, in bytes.
pub const MAX_INPUT_BYTES: usize = 64 * 1024 * 1024;
/// Largest record that is read back, in bytes.
pub const MAX_RECORD_BYTES: usize = 64 * 1024 * 1024;
const MAX_DEPTH: usize = 32;

/// Why there is no run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RunError {
    /// No suite has this handle.
    SuiteNotFound(String),
    /// No suite is installed or named.
    NoSuites,
    /// The checker has findings, so the suite states nothing that can be relied on.
    SuiteNotInOrder { suite: String, findings: usize },
    /// Not shard 0 to n - 1 of 1 to [`MAX_SHARDS`].
    BadShard,
    /// The records are not the complete set of shards of one run.
    ShardsDiffer(&'static str),
    /// The run was stopped. There is no record of a part of it.
    Cancelled,
    /// The run took longer than it may.
    BudgetExceeded,
    /// The journal did not take the record.
    Journal(String),
    /// Not a record of a run.
    BadRecord(&'static str),
    /// A broken invariant (a bug).
    Internal(&'static str),
}

impl RunError {
    /// Stable code.
    pub fn code(&self) -> &'static str {
        match self {
            RunError::SuiteNotFound(_) => "suite_not_found",
            RunError::NoSuites => "no_suites",
            RunError::SuiteNotInOrder { .. } => "suite_not_in_order",
            RunError::BadShard => "bad_shard",
            RunError::ShardsDiffer(_) => "shards_differ",
            RunError::Cancelled => "cancelled",
            RunError::BudgetExceeded => "budget_exceeded",
            RunError::Journal(_) => "journal_failed",
            RunError::BadRecord(_) => "bad_record",
            RunError::Internal(_) => "internal",
        }
    }
}

impl fmt::Display for RunError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let code = self.code();
        match self {
            RunError::SuiteNotFound(s) | RunError::Journal(s) => write!(f, "{code}: {s}"),
            RunError::NoSuites => write!(f, "{code}: no reference suite is installed"),
            RunError::SuiteNotInOrder { suite, findings } => {
                write!(f, "{code}: {suite} has {findings} finding(s); rdl.check_suite@1 lists them")
            }
            RunError::BadShard => write!(f, "{code}: a shard is 0 to n - 1 of n, and n is at most {MAX_SHARDS}"),
            RunError::ShardsDiffer(s) | RunError::BadRecord(s) | RunError::Internal(s) => write!(f, "{code}: {s}"),
            RunError::Cancelled | RunError::BudgetExceeded => f.write_str(code),
        }
    }
}

impl std::error::Error for RunError {}

// ------------------------------------------------------------------ what the host gives

/// What a command answered to a case.
#[derive(Debug, Clone, PartialEq)]
pub enum Answer {
    /// Numbers by name, each in m, rad or 1.
    Values(BTreeMap<String, f64>),
    /// An outcome such as `CONFORMS`.
    Outcome(String),
}

/// The host: the inputs of the cases, and the commands behind them.
pub trait SuiteHost {
    /// Evaluates the input of a case with the registry command it names, through the command bus and
    /// without changing any project. `Err` is a stable code.
    fn evaluate(&self, input: &CValue) -> Result<Answer, String>;
    /// Digest of the release manifest of the running kernel. `None` for a build that is no release.
    fn kernel_manifest_digest(&self) -> Option<Digest>;
    /// Why the run shall stop, if it shall. It is asked before each case.
    fn stopped(&self) -> Option<RunError> {
        None
    }
}

// ------------------------------------------------------------------ the record

/// What a case came to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Verdict {
    Passed,
    Failed,
    /// Its row of the decision table is marked unsupported.
    NotApplicable,
    /// There is no result to compare: the code of the command, or what is wrong with the answer.
    Error(String),
}

/// One case.
#[derive(Debug, Clone, PartialEq)]
pub struct CaseOutcome {
    pub suite: String,
    pub case: String,
    /// The command that was called. `None` if none was, for a case that is not applicable or an input
    /// that names none.
    pub command: Option<String>,
    pub verdict: Verdict,
    /// The largest `(|d| + U_d) / tolerance` of its numbers.
    pub worst: Option<f64>,
}

/// A suite that was run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SuiteRef {
    pub handle: String,
    pub digest: Digest,
    pub dmt_digest: Digest,
    /// Digest of the IDs of all its cases, whatever the shard ([`case_list_digest`]).
    pub cases_digest: Digest,
}

/// Digest of the canonical list of case IDs, which are ascending.
pub fn case_list_digest<'a>(ids: impl IntoIterator<Item = &'a str>) -> Result<Digest, RunError> {
    let list = CValue::Arr(ids.into_iter().map(text).collect());
    let bytes = to_canonical_bytes(&list).map_err(|_| RunError::Internal("no canonical form"))?;
    Ok(Digest::from_bytes(digest_bytes(&bytes).0))
}

/// The record of a run.
#[derive(Debug, Clone, PartialEq)]
pub struct RunRecord {
    /// Ascending by handle.
    pub suites: Vec<SuiteRef>,
    pub kernel_manifest_digest: Option<Digest>,
    /// Which shard, and of how many. `None` for all cases.
    pub shard: Option<(u32, u32)>,
    /// Ascending by suite and case.
    pub cases: Vec<CaseOutcome>,
}

/// The numbers of one suite.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SuiteStats {
    pub cases: u64,
    pub passed: u64,
    pub failed: u64,
    pub errors: u64,
    pub not_applicable: u64,
    /// The largest [`CaseOutcome::worst`].
    pub worst: Option<f64>,
}

fn text(s: &str) -> CValue {
    CValue::Str(s.to_owned())
}

fn obj<const N: usize>(pairs: [(&str, CValue); N]) -> CValue {
    CValue::Obj(pairs.into_iter().map(|(k, v)| (k.to_owned(), v)).collect())
}

fn number(x: Option<f64>) -> CValue {
    x.and_then(HexF64::from_f64).map_or(CValue::Null, |h| CValue::Str(h.to_wire()))
}

fn larger(a: Option<f64>, b: Option<f64>) -> Option<f64> {
    match (a, b) {
        (Some(a), Some(b)) => Some(if b > a { b } else { a }),
        (a, b) => a.or(b),
    }
}

impl RunRecord {
    /// The numbers of each suite, by handle. A suite without a case in this shard has zeros.
    pub fn stats(&self) -> BTreeMap<&str, SuiteStats> {
        let mut out: BTreeMap<&str, SuiteStats> =
            self.suites.iter().map(|s| (s.handle.as_str(), SuiteStats::default())).collect();
        for c in &self.cases {
            let s = out.entry(c.suite.as_str()).or_default();
            s.cases += 1;
            match c.verdict {
                Verdict::Passed => s.passed += 1,
                Verdict::Failed => s.failed += 1,
                Verdict::NotApplicable => s.not_applicable += 1,
                Verdict::Error(_) => s.errors += 1,
            }
            s.worst = larger(s.worst, c.worst);
        }
        out
    }

    /// Whether no case failed or gave an error, and at least one passed.
    pub fn passed(&self) -> bool {
        let bad = |c: &CaseOutcome| matches!(c.verdict, Verdict::Failed | Verdict::Error(_));
        !self.cases.iter().any(bad) && self.cases.iter().any(|c| c.verdict == Verdict::Passed)
    }

    /// The statistics as a document, `ors-stats/v1`, made from the record and nothing else. It names the
    /// record by its digest.
    pub fn stats_document(&self) -> Result<CValue, RunError> {
        let record = Digest::from_bytes(digest_bytes(&self.to_canonical_bytes()?).0);
        let stats = obj([
            ("kernel_manifest_digest", self.kernel_manifest_digest.map_or(CValue::Null, |d| text(d.as_str()))),
            ("passed", CValue::Bool(self.passed())),
            ("record_digest", text(record.as_str())),
            ("schema", text(STATS_SCHEMA)),
            ("suites", self.stats_value()),
        ]);
        Ok(noted(stats, self.kernel_manifest_digest.as_ref()))
    }

    /// Whether this is a record that a run can write.
    fn check(&self) -> Result<(), &'static str> {
        if self.shard.is_some_and(|(index, count)| index >= count || count > MAX_SHARDS) {
            return Err("no such shard");
        }
        if self.suites.is_empty() || !self.suites.windows(2).all(|w| matches!(w, [a, b] if a.handle < b.handle)) {
            return Err("the suites are not in order");
        }
        if self.suites.iter().any(|s| parse_handle(&s.handle).is_none()) {
            return Err("not the handle of a suite");
        }
        let key = |c: &CaseOutcome| (c.suite.clone(), c.case.clone());
        if !self.cases.windows(2).all(|w| matches!(w, [a, b] if key(a) < key(b))) {
            return Err("the cases are not in order");
        }
        for c in &self.cases {
            if !self.suites.iter().any(|s| s.handle == c.suite) {
                return Err("a case of a suite that is not listed");
            }
            if self.shard.is_some_and(|(index, count)| shard_of(&c.case, count) != index) {
                return Err("a case is in the wrong shard");
            }
            let fits = match (&c.verdict, c.worst) {
                (Verdict::Passed, Some(x)) => (0.0..=1.0).contains(&x),
                (Verdict::Failed, Some(x)) => x >= 1.0 && x.is_finite(),
                (_, None) => true,
                (Verdict::NotApplicable | Verdict::Error(_), Some(_)) => false,
            };
            let called = match c.verdict {
                Verdict::Passed | Verdict::Failed => c.command.as_deref().is_some_and(|c| CommandId::parse(c).is_ok()),
                Verdict::NotApplicable => c.command.is_none(),
                Verdict::Error(_) => true,
            };
            if !fits || !called {
                return Err("a verdict that its numbers do not give");
            }
            if c.verdict == Verdict::Error(String::new()) {
                return Err("an error without a code");
            }
        }
        // A suite has at least one case.
        let none = case_list_digest([]).ok();
        if self.suites.iter().any(|s| Some(s.cases_digest) == none) {
            return Err("a suite without cases");
        }
        if self.shard.is_none() {
            for s in &self.suites {
                let ids = self.cases.iter().filter(|c| c.suite == s.handle).map(|c| c.case.as_str());
                if case_list_digest(ids).ok() != Some(s.cases_digest) {
                    return Err("not all cases of a suite");
                }
            }
        }
        Ok(())
    }

    /// The rows of the statistics.
    fn stats_value(&self) -> CValue {
        let count = |n: u64| CValue::Num(n as f64);
        let rows = self.stats().into_iter().map(|(suite, s)| {
            obj([
                ("cases", count(s.cases)),
                ("errors", count(s.errors)),
                ("failed", count(s.failed)),
                ("not_applicable", count(s.not_applicable)),
                ("passed", count(s.passed)),
                ("suite", text(suite)),
                ("worst_hex", number(s.worst)),
            ])
        });
        CValue::Arr(rows.collect())
    }

    /// The JSON value.
    pub fn to_value(&self) -> CValue {
        let suites = self.suites.iter().map(|s| {
            obj([
                ("cases_digest", text(s.cases_digest.as_str())),
                ("digest", text(s.digest.as_str())),
                ("dmt_digest", text(s.dmt_digest.as_str())),
                ("suite", text(&s.handle)),
            ])
        });
        let cases = self.cases.iter().map(|c| {
            let (verdict, detail) = match &c.verdict {
                Verdict::Passed => ("passed", CValue::Null),
                Verdict::Failed => ("failed", CValue::Null),
                Verdict::NotApplicable => ("not_applicable", CValue::Null),
                Verdict::Error(e) => ("error", text(e)),
            };
            obj([
                ("case", text(&c.case)),
                ("command", c.command.as_deref().map_or(CValue::Null, text)),
                ("detail", detail),
                ("suite", text(&c.suite)),
                ("verdict", text(verdict)),
                ("worst_hex", number(c.worst)),
            ])
        });
        let shard = self.shard.map_or(CValue::Null, |(index, count)| {
            obj([("count", CValue::Num(f64::from(count))), ("index", CValue::Num(f64::from(index)))])
        });
        let record = obj([
            ("cases", CValue::Arr(cases.collect())),
            ("kernel_manifest_digest", self.kernel_manifest_digest.map_or(CValue::Null, |d| text(d.as_str()))),
            ("passed", CValue::Bool(self.passed())),
            ("schema", text(RUN_SCHEMA)),
            ("shard", shard),
            ("stats", self.stats_value()),
            ("suites", CValue::Arr(suites.collect())),
        ]);
        noted(record, self.kernel_manifest_digest.as_ref())
    }

    /// Canonical JSON bytes: what the journal holds.
    pub fn to_canonical_bytes(&self) -> Result<Vec<u8>, RunError> {
        to_canonical_bytes(&self.to_value()).map_err(|_| RunError::Internal("no canonical form"))
    }

    /// Reads a record. Its bytes have to be canonical, its numbers those of its cases, and its cases such
    /// as a run can give.
    pub fn from_canonical_bytes(bytes: &[u8]) -> Result<RunRecord, RunError> {
        let value =
            parse_with_limits(bytes, MAX_RECORD_BYTES, MAX_DEPTH).map_err(|_| RunError::BadRecord("not JSON"))?;
        let record = read_record(&value).ok_or(RunError::BadRecord("not ors-run/v1"))?;
        if record.to_canonical_bytes()? != bytes {
            return Err(RunError::BadRecord("not the form that a run writes"));
        }
        record.check().map_err(RunError::BadRecord)?;
        Ok(record)
    }

    /// Puts the shards of one run together. All have to be there, once each, of the same suites and the
    /// same kernel, which each has to name.
    pub fn merge(shards: &[RunRecord]) -> Result<RunRecord, RunError> {
        if shards.iter().any(|s| s.kernel_manifest_digest.is_none()) {
            return Err(RunError::ShardsDiffer("a shard names no kernel, so it could be of another build"));
        }
        RunRecord::merge_of_one_build(shards)
    }

    /// [`Self::merge`] of shards that name no kernel. The caller answers for them being of one build.
    pub fn merge_of_one_build(shards: &[RunRecord]) -> Result<RunRecord, RunError> {
        let differ = RunError::ShardsDiffer;
        let first = shards.first().ok_or(differ("no record"))?;
        let mut seen = BTreeSet::new();
        for s in shards {
            let (index, count) = s.shard.ok_or(differ("a record is not of a shard"))?;
            if usize::try_from(count).ok() != Some(shards.len()) || index >= count || !seen.insert(index) {
                return Err(differ("a shard is missing or there twice"));
            }
            if s.suites != first.suites || s.kernel_manifest_digest != first.kernel_manifest_digest {
                return Err(differ("of other suites or another kernel"));
            }
            s.check().map_err(differ)?;
        }
        let mut cases: Vec<CaseOutcome> = shards.iter().flat_map(|s| s.cases.iter().cloned()).collect();
        cases.sort_by(|a, b| (&a.suite, &a.case).cmp(&(&b.suite, &b.case)));
        let whole = RunRecord { shard: None, cases, ..first.clone() };
        whole.check().map_err(differ)?;
        Ok(whole)
    }
}

fn read_record(v: &CValue) -> Option<RunRecord> {
    fn get<'a>(v: &'a CValue, k: &str) -> Option<&'a CValue> {
        match v {
            CValue::Obj(o) => o.get(k),
            _ => None,
        }
    }
    let string = |v: &CValue, k: &str| match get(v, k)? {
        CValue::Str(s) => Some(s.clone()),
        _ => None,
    };
    let list = |k: &str| match get(v, k)? {
        CValue::Arr(a) => Some(a.as_slice()),
        _ => None,
    };
    let digest = |v: &CValue, k: &str| Digest::parse(&string(v, k)?).ok();
    let whole = |v: &CValue, k: &str| match get(v, k)? {
        CValue::Num(n) if *n >= 0.0 && *n <= f64::from(MAX_SHARDS) && n.fract() == 0.0 => Some(*n as u32),
        _ => None,
    };
    let suites = list("suites")?.iter().map(|s| {
        Some(SuiteRef {
            handle: string(s, "suite")?,
            digest: digest(s, "digest")?,
            dmt_digest: digest(s, "dmt_digest")?,
            cases_digest: digest(s, "cases_digest")?,
        })
    });
    let cases = list("cases")?.iter().map(|c| {
        let verdict = match string(c, "verdict")?.as_str() {
            "passed" => Verdict::Passed,
            "failed" => Verdict::Failed,
            "not_applicable" => Verdict::NotApplicable,
            "error" => Verdict::Error(string(c, "detail")?),
            _ => return None,
        };
        let worst = match get(c, "worst_hex")? {
            CValue::Null => None,
            CValue::Str(s) => Some(crate::coverage::number(&text(s))?),
            _ => return None,
        };
        let command = match get(c, "command")? {
            CValue::Null => None,
            _ => Some(string(c, "command")?),
        };
        Some(CaseOutcome { suite: string(c, "suite")?, case: string(c, "case")?, command, verdict, worst })
    });
    Some(RunRecord {
        suites: suites.collect::<Option<_>>()?,
        kernel_manifest_digest: match get(v, "kernel_manifest_digest")? {
            CValue::Null => None,
            _ => Some(digest(v, "kernel_manifest_digest")?),
        },
        shard: match get(v, "shard")? {
            CValue::Null => None,
            s => Some((whole(s, "index")?, whole(s, "count")?)),
        },
        cases: cases.collect::<Option<_>>()?,
    })
}

// ------------------------------------------------------------------ running

/// A host with a limit on the time of the run, for CI (REQ-003). It is looked at before each case and
/// at the end, so a command that hangs is for the CI job to stop.
pub struct WithBudget<'a> {
    pub host: &'a dyn SuiteHost,
    /// The time since the start of the run.
    pub elapsed: &'a dyn Fn() -> std::time::Duration,
    pub budget: std::time::Duration,
}

impl SuiteHost for WithBudget<'_> {
    fn evaluate(&self, input: &CValue) -> Result<Answer, String> {
        self.host.evaluate(input)
    }

    fn kernel_manifest_digest(&self) -> Option<Digest> {
        self.host.kernel_manifest_digest()
    }

    fn stopped(&self) -> Option<RunError> {
        if (self.elapsed)() > self.budget {
            return Some(RunError::BudgetExceeded);
        }
        self.host.stopped()
    }
}

/// The shard of a case among `count`: the first eight bytes of the SHA-256 of its ID.
pub fn shard_of(case: &str, count: u32) -> u32 {
    let hash = digest_bytes(case.as_bytes()).0;
    let head = hash.iter().take(8).fold(0_u64, |n, b| (n << 8) | u64::from(*b));
    u32::try_from(head % u64::from(count.max(1))).unwrap_or(0)
}

/// The value of `x` in the coherent SI unit of `unit`, and that unit.
pub fn si(x: f64, unit: &str) -> Option<(f64, &'static str)> {
    Some(match unit {
        "m" => (x, "m"),
        "mm" => (x / 1e3, "m"),
        "\u{00b5}m" => (x / 1e6, "m"),
        "rad" => (x, "rad"),
        "deg" => (x / 180.0 * std::f64::consts::PI, "rad"),
        "1" => (x, "1"),
        _ => return None,
    })
}

fn get<'a>(v: &'a CValue, k: &str) -> Option<&'a CValue> {
    match v {
        CValue::Obj(o) => o.get(k),
        _ => None,
    }
}

fn str_of<'a>(v: &'a CValue, k: &str) -> Option<&'a str> {
    match get(v, k) {
        Some(CValue::Str(s)) => Some(s),
        _ => None,
    }
}

/// A number the case states, with its tolerance and the uncertainty of the reference, in SI.
struct Stated {
    name: String,
    value: f64,
    tolerance: f64,
    uncertainty: f64,
}

/// The coherent SI unit of a kind.
fn unit_of(kind: Kind) -> &'static str {
    match kind {
        Kind::Length => "m",
        Kind::Angle => "rad",
        Kind::Dimensionless => "1",
    }
}

/// The name a single number has in the answer.
pub const SINGLE: &str = "value";

fn stated(case: &CValue, record: &RdlDataset) -> Option<Vec<Stated>> {
    let of = |v: &CValue| si(crate::coverage::number(get(v, "value_hex")?)?, str_of(v, "unit")?);
    let one = |name: &str, expected: &CValue, tolerance: &CValue| {
        let ((value, unit), (tolerance, other)) = (of(expected)?, of(tolerance)?);
        let outputs = &record.reference().outputs;
        // A single number is the output of the data set, if that has only one.
        let output = match outputs.as_slice() {
            [only] if name == SINGLE => Some(only),
            all => all.iter().find(|o| o.name == name),
        }?;
        let uncertainty = output.test_uncertainty_hex.value();
        // The uncertainty is of the kind of the output, so it has to be that of the number.
        (unit == other && unit == unit_of(output.kind)).then(|| Stated {
            name: name.to_owned(),
            value,
            tolerance,
            uncertainty,
        })
    };
    match (get(case, "expected")?, get(case, "acceptance_tolerance")?) {
        (CValue::Arr(e), CValue::Arr(t)) if e.len() == t.len() => {
            e.iter().zip(t).map(|(e, t)| one(str_of(e, "name")?, e, t)).collect()
        }
        (e @ CValue::Obj(_), t @ CValue::Obj(_)) => Some(vec![one(SINGLE, e, t)?]),
        _ => None,
    }
}

/// Compares an answer with what the case states.
fn compare(case: &CValue, record: &RdlDataset, answer: &Answer) -> (Verdict, Option<f64>) {
    let error = |e: &str| (Verdict::Error(e.to_owned()), None);
    if let Some(outcome) = get(case, "expected").and_then(|e| str_of(e, "outcome")) {
        return match answer {
            Answer::Outcome(o) if o == outcome => (Verdict::Passed, None),
            Answer::Outcome(_) => (Verdict::Failed, None),
            Answer::Values(_) => error("answered_with_numbers"),
        };
    }
    let Answer::Values(values) = answer else { return error("answered_with_an_outcome") };
    let Some(stated) = stated(case, record) else { return error("case_not_comparable") };
    let (mut pass, mut worst) = (true, None);
    for s in &stated {
        let Some(found) = values.get(&s.name) else { return error("output_missing") };
        if !found.is_finite() {
            return error("output_not_finite");
        }
        let d = (found - s.value).abs();
        let total = if d == 0.0 && s.uncertainty == 0.0 { 0.0 } else { (d + s.uncertainty).next_up() };
        pass &= total <= s.tolerance;
        let ratio = if total == 0.0 { 0.0 } else { total / s.tolerance };
        worst = larger(worst, Some(if ratio.is_finite() { ratio } else { f64::MAX }));
    }
    (if pass { Verdict::Passed } else { Verdict::Failed }, worst)
}

/// Whether the aim of a data set names the command `id@major`: it is the ID, or the ID and more parts. The
/// major is not compared, because an aim has none; the input names it and is pinned by its digest.
fn is_for(aim: &str, command: &str) -> bool {
    let Some((id, _)) = command.split_once('@') else { return false };
    aim.strip_prefix(id).is_some_and(|rest| rest.is_empty() || rest.starts_with('.'))
}

fn run_case(host: &dyn SuiteHost, store: &SuiteStore, suite: &Suite, id: &str) -> Result<CaseOutcome, RunError> {
    let case = suite.case(id).ok_or(RunError::Internal("a case is missing"))?;
    let outcome = |command: Option<&str>, (verdict, worst)| CaseOutcome {
        suite: suite.handle(),
        case: id.to_owned(),
        command: command.map(str::to_owned),
        verdict,
        worst,
    };
    let done = |found| Ok(outcome(None, found));
    let error = |e: &str| (Verdict::Error(e.to_owned()), None);
    if let Some(row) = str_of(case, "dmt_row") {
        // The checker has found the row in the table.
        let table = store.dmt(&suite.manifest().dmt_digest).ok_or(RunError::Internal("no decision table"))?;
        if table.get(row).is_some_and(|r| r.status() == RowStatus::Unsupported) {
            return done((Verdict::NotApplicable, None));
        }
    }
    let record = get(case, "dataset").and_then(|d| RdlDataset::from_value(d).ok());
    let record = record.ok_or(RunError::Internal("the data set of a checked case"))?;
    let [BlobRef { digest, .. }] = record.inputs() else { return done(error("not_one_input")) };
    let Some(bytes) = store.input(digest) else { return done(error("input_missing")) };
    let Ok(input) = parse_with_limits(bytes, MAX_INPUT_BYTES, MAX_DEPTH) else { return done(error("input_invalid")) };
    let Some(command) = str_of(&input, "command") else { return done(error("input_invalid")) };
    if !is_for(record.aim(), command) {
        return Ok(outcome(Some(command), error("command_is_not_the_aim")));
    }
    let found = match host.evaluate(&input) {
        Ok(answer) => compare(case, &record, &answer),
        Err(code) => error(&code),
    };
    Ok(outcome(Some(command), found))
}

/// Runs the installed suites `handles`, or all, or one shard of them. Suites with findings are not run.
pub fn run(
    host: &dyn SuiteHost,
    store: &SuiteStore,
    handles: Option<&[String]>,
    shard: Option<(u32, u32)>,
) -> Result<RunRecord, RunError> {
    if shard.is_some_and(|(index, count)| index >= count || count > MAX_SHARDS) {
        return Err(RunError::BadShard);
    }
    let suites: Vec<&Suite> = match handles {
        None => store.installed().collect(),
        Some(handles) => {
            let unique: BTreeSet<&String> = handles.iter().collect();
            let find = |h: &&String| {
                let found = store.installed().find(|s| s.handle() == **h);
                found.ok_or_else(|| RunError::SuiteNotFound((*h).clone()))
            };
            unique.iter().map(find).collect::<Result<_, _>>()?
        }
    };
    if suites.is_empty() {
        return Err(RunError::NoSuites);
    }
    for suite in &suites {
        let report = check_suite(suite, store.dmt(&suite.manifest().dmt_digest), store.previous_of(suite))
            .map_err(|_| RunError::Internal("the check of a suite"))?;
        if !report.passed() {
            return Err(RunError::SuiteNotInOrder { suite: suite.handle(), findings: report.findings.len() });
        }
    }
    let mut record = RunRecord {
        suites: Vec::new(),
        kernel_manifest_digest: host.kernel_manifest_digest(),
        shard,
        cases: Vec::new(),
    };
    for suite in suites {
        let m = suite.manifest();
        let cases_digest = case_list_digest(m.cases.iter().map(String::as_str))?;
        record.suites.push(SuiteRef {
            handle: suite.handle(),
            digest: suite.digest(),
            dmt_digest: m.dmt_digest,
            cases_digest,
        });
        for id in &m.cases {
            if shard.is_some_and(|(index, count)| shard_of(id, count) != index) {
                continue;
            }
            if let Some(why) = host.stopped() {
                return Err(why);
            }
            record.cases.push(run_case(host, store, suite, id)?);
        }
    }
    // A run that ends too late is too late as well.
    match host.stopped() {
        Some(why) => Err(why),
        None => Ok(record),
    }
}

/// Exact replay of a recorded run: the same cases again, and the same bytes.
pub fn replay(recorded: &[u8], host: &dyn SuiteHost, store: &SuiteStore) -> fid_replay::ReplayOutcome {
    use fid_replay::ReplayOutcome::{Divergent, Identical, NotReplayable};
    let Ok(record) = RunRecord::from_canonical_bytes(recorded) else { return NotReplayable };
    let handles: Vec<String> = record.suites.iter().map(|s| s.handle.clone()).collect();
    match run(host, store, Some(&handles), record.shard).and_then(|r| r.to_canonical_bytes()) {
        Ok(bytes) if bytes == recorded => Identical,
        Ok(_) => Divergent,
        Err(_) => NotReplayable,
    }
}

// ------------------------------------------------------------------ the command

/// Commits the record of a run. `Err` means that nothing was committed.
pub trait RunJournal {
    /// Commits one event.
    fn commit(&mut self, record: &RunRecord) -> Result<(), String>;
}

/// What the command gets.
pub struct RunCtx<'a> {
    pub host: &'a dyn SuiteHost,
    pub store: &'a SuiteStore,
    pub journal: &'a mut dyn RunJournal,
}

/// Parameters of `rdl.run_suite@1`.
#[derive(FidSchema, Debug, Clone, Default, PartialEq, Eq)]
pub struct RunParams {
    #[fid(description = "The suites to run, for example ors-aln@1.0.0. Without them, all that are installed.")]
    pub suites: Option<Vec<String>>,
    #[fid(description = "Which part of the cases to run, from 0. It needs shard_count.")]
    pub shard_index: Option<u32>,
    #[fid(description = "Into how many parts the cases are divided, 1 to 1024.")]
    pub shard_count: Option<u32>,
}

impl RunParams {
    /// Reads the parameter object; unknown keys and malformed values are refused.
    pub fn from_value(v: &CValue) -> Result<RunParams, String> {
        let CValue::Obj(o) = v else { return Err("params is not an object".into()) };
        if let Some(k) = o.keys().find(|k| !["shard_count", "shard_index", "suites"].contains(&k.as_str())) {
            return Err(format!("unknown parameter {k}"));
        }
        let whole = |k: &str| match o.get(k) {
            None => Ok(None),
            Some(CValue::Num(n)) if n.fract() == 0.0 && *n >= 0.0 && *n <= f64::from(u32::MAX) => Ok(Some(*n as u32)),
            Some(_) => Err(format!("{k} is not a whole number")),
        };
        let suites = match o.get("suites") {
            None => None,
            Some(CValue::Arr(a)) => {
                let one = |v: &CValue| match v {
                    CValue::Str(s) if parse_handle(s).is_some() => Ok(s.clone()),
                    _ => Err("suites: not ors-<suite>@<x.y.z>".to_owned()),
                };
                Some(a.iter().map(one).collect::<Result<Vec<_>, _>>()?)
            }
            Some(_) => return Err("suites is not a list".into()),
        };
        Ok(RunParams { suites, shard_index: whole("shard_index")?, shard_count: whole("shard_count")? })
    }
}

/// Result of `rdl.run_suite@1`: the run record.
#[derive(Debug, Clone, PartialEq)]
pub struct RunResult(pub RunRecord);

impl FidSchema for RunResult {
    fn schema() -> CValue {
        obj([
            ("description", text("The run record, ors-run/v1: the suites, the kernel, the shard, per case the verdict and the largest ratio of deviation to tolerance, and the numbers of each suite. passed is true only if no case failed or gave an error and at least one passed.")),
            ("type", text("object")),
        ])
    }
}

#[fid_command(
    id = "rdl.run_suite",
    major = 1,
    title = "Run reference suites",
    description = "Evaluates every case of the installed reference suites with the command it is for, and compares the result with what the case states. A case passes if the deviation plus the uncertainty of the reference is within its tolerance. A case without a result fails the run. The journal keeps the record with the digests of the suites and of the kernel.",
    side_effect = W2,
    mcp_projection = Exposed,
    determinism = D1,
    idempotency = None,
    fs_effect = None,
    undo = NotUndoable,
    preconditions = [],
    effects = [RUN_SUITE],
    algorithms = [],
    exposure = [Cli, Gui, Mcp],
    lifecycle(state = "active", since = "2026-12-22"),
    web = Available,
)]
pub fn run_suite(ctx: &mut RunCtx<'_>, params: RunParams) -> Result<RunResult, RunError> {
    let shard = match (params.shard_index, params.shard_count) {
        (None, None) => None,
        (Some(index), Some(count)) => Some((index, count)),
        _ => return Err(RunError::BadShard),
    };
    let record = run(ctx.host, ctx.store, params.suites.as_deref(), shard)?;
    ctx.journal.commit(&record).map_err(RunError::Journal)?;
    Ok(RunResult(record))
}

fid_commands![run_suite];
