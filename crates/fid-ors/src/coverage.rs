//! The coverage harness of ORS-UNC (`UNC.ORS.UNC.HARNESS`, aim `ors.coverage`): does a 95 %
//! interval hold the true value 95 % of the time?
//!
//! A case ([`UncCase`], `ors-unc-case/v1`) names a part whose true value is known, a generator of
//! measurements of it, and the command that states an uncertainty for them. The harness measures the
//! part `n` times, lets the command evaluate each measurement, and counts how often the reported
//! interval, or the reported coverage region of several values, holds the truth. The count has to
//! lie in the [`band`].
//!
//! The harness neither simulates nor evaluates: [`Simulate`] and [`Dispatch`] do. `Dispatch` is the
//! command bus of a suite run (`UNC.ORS.RUN`), so no evaluation is reached any other way.
//!
//! **Seeds.** Repetition `i` has the seed SHA-256(base seed, case ID, `i`) cut to 128 bits: the 16
//! bytes of the base seed, the case ID in UTF-8, and `i` as 8 bytes, most significant first. Both
//! the simulation and the evaluation get it. So a repetition does not depend on the others, and any
//! split of `0..n` ([`count`]) adds up to the same count.
//!
//! **The band** `[l, u]`: `l` is the largest integer with `P(X < l) <= 1/200` and `u` the smallest
//! with `P(X > u) <= 1/200` for `X ~ Binomial(n, 19/20)`, in integer arithmetic. A calibrated
//! interval leaves it in less than 1 % of the runs. The choice of a 99 % band is the project's
//! [unverified].

use fid_canon::{digest_bytes, parse_with_limits, CValue};
use fid_types::Digest;
use std::cmp::Ordering;
use std::collections::BTreeMap;
use std::ops::Range;

use crate::suite::case_id_ok;

/// The aim of a coverage case.
pub const AIM: &str = "ors.coverage";
/// `schema` of a case.
pub const UNC_CASE_SCHEMA: &str = "ors-unc-case/v1";
/// Fewest repetitions of a case.
pub const MIN_REPETITIONS: u64 = 1000;
/// Most repetitions of a case.
pub const MAX_REPETITIONS: u64 = 100_000;
/// Most values of one measurement.
pub const MAX_VALUES: usize = 8;
const MAX_CASE_BYTES: usize = 256 * 1024;
const MAX_CASE_DEPTH: usize = 16;

/// Seed of one repetition.
pub type Seed = [u8; 16];

// ------------------------------------------------------------------ the case

/// A coverage case. Built by [`UncCase::parse`].
#[derive(Debug, Clone, PartialEq)]
pub struct UncCase {
    id: String,
    aim: String,
    generator: String,
    params: BTreeMap<String, CValue>,
    base_seed: Seed,
    model: String,
    model_digest: Digest,
    n: u64,
    nightly: bool,
    unit: String,
    truth: Vec<f64>,
}

/// `case_incomplete` or `case_invalid`, naming the field.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CaseError {
    /// A field is missing, or `n` is below [`MIN_REPETITIONS`]. The case is not run.
    Incomplete { field: &'static str },
    /// A field is not what it has to be.
    Invalid { field: &'static str },
}

impl CaseError {
    /// Stable code.
    pub fn code(&self) -> &'static str {
        match self {
            CaseError::Incomplete { .. } => "case_incomplete",
            CaseError::Invalid { .. } => "case_invalid",
        }
    }

    /// The field.
    pub fn field(&self) -> &'static str {
        match self {
            CaseError::Incomplete { field } | CaseError::Invalid { field } => field,
        }
    }
}

type Fields = BTreeMap<String, CValue>;

fn get<'a>(o: &'a Fields, key: &str, field: &'static str) -> Result<&'a CValue, CaseError> {
    o.get(key).ok_or(CaseError::Incomplete { field })
}

fn object<'a>(o: &'a Fields, key: &str, field: &'static str) -> Result<&'a Fields, CaseError> {
    match get(o, key, field)? {
        CValue::Obj(o) => Ok(o),
        _ => Err(CaseError::Invalid { field }),
    }
}

fn text<'a>(o: &'a Fields, key: &str, field: &'static str) -> Result<&'a str, CaseError> {
    match get(o, key, field)? {
        CValue::Str(s) if !s.is_empty() => Ok(s),
        CValue::Str(_) => Err(CaseError::Incomplete { field }),
        _ => Err(CaseError::Invalid { field }),
    }
}

/// A finite binary64 written as `0x` and 16 hex digits.
pub fn number(v: &CValue) -> Option<f64> {
    let CValue::Str(s) = v else { return None };
    let hex = s.strip_prefix("0x").filter(|h| h.len() == 16 && h.bytes().all(|b| b.is_ascii_hexdigit()))?;
    let x = f64::from_bits(u64::from_str_radix(hex, 16).ok()?);
    x.is_finite().then_some(x)
}

fn seed(s: &str) -> Option<Seed> {
    if s.len() != 32 || !s.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)) {
        return None;
    }
    Some(u128::from_str_radix(s, 16).ok()?.to_be_bytes())
}

impl UncCase {
    /// Reads a case. Every field is needed.
    pub fn parse(bytes: &[u8]) -> Result<UncCase, CaseError> {
        let v = parse_with_limits(bytes, MAX_CASE_BYTES, MAX_CASE_DEPTH)
            .map_err(|_| CaseError::Invalid { field: "case" })?;
        let CValue::Obj(o) = v else { return Err(CaseError::Invalid { field: "case" }) };
        const KEYS: [&str; 9] =
            ["aim", "base_seed", "case", "generator", "model", "n", "nightly", "schema", "true_value"];
        if o.keys().any(|k| !KEYS.contains(&k.as_str())) {
            return Err(CaseError::Invalid { field: "case" });
        }
        if text(&o, "schema", "schema")? != UNC_CASE_SCHEMA {
            return Err(CaseError::Invalid { field: "schema" });
        }
        let id = text(&o, "case", "case")?;
        if !case_id_ok(id) {
            return Err(CaseError::Invalid { field: "case" });
        }
        let aim = text(&o, "aim", "aim")?.to_owned();
        let generator = object(&o, "generator", "generator")?;
        let truth = object(&o, "true_value", "true_value")?;
        let CValue::Arr(values) = get(truth, "values", "true_value.values")? else {
            return Err(CaseError::Invalid { field: "true_value.values" });
        };
        if values.is_empty() {
            return Err(CaseError::Incomplete { field: "true_value.values" });
        }
        let values: Option<Vec<f64>> = values.iter().map(number).collect();
        let values =
            values.filter(|v| v.len() <= MAX_VALUES).ok_or(CaseError::Invalid { field: "true_value.values" })?;
        let model = object(&o, "model", "model")?;
        let digest = Digest::parse(text(model, "digest", "model.digest")?)
            .map_err(|_| CaseError::Invalid { field: "model.digest" })?;
        let n = match get(&o, "n", "n")? {
            CValue::Num(x) if x.fract() == 0.0 && (0.0..=MAX_REPETITIONS as f64).contains(x) => *x as u64,
            _ => return Err(CaseError::Invalid { field: "n" }),
        };
        if n < MIN_REPETITIONS {
            return Err(CaseError::Incomplete { field: "n" });
        }
        Ok(UncCase {
            id: id.to_owned(),
            aim,
            generator: text(generator, "id", "generator.id")?.to_owned(),
            params: object(generator, "params", "generator.params")?.clone(),
            base_seed: seed(text(&o, "base_seed", "base_seed")?).ok_or(CaseError::Invalid { field: "base_seed" })?,
            model: text(model, "id", "model.id")?.to_owned(),
            model_digest: digest,
            n,
            nightly: match get(&o, "nightly", "nightly")? {
                CValue::Bool(b) => *b,
                _ => return Err(CaseError::Invalid { field: "nightly" }),
            },
            unit: text(truth, "unit", "true_value.unit")?.to_owned(),
            truth: values,
        })
    }

    /// The case with another base seed, for repeated runs of one case.
    pub fn with_base_seed(&self, base_seed: Seed) -> UncCase {
        UncCase { base_seed, ..self.clone() }
    }

    /// The case ID.
    pub fn id(&self) -> &str {
        &self.id
    }

    /// The command that states the uncertainty, `name@major`.
    pub fn aim(&self) -> &str {
        &self.aim
    }

    /// The generator ID.
    pub fn generator(&self) -> &str {
        &self.generator
    }

    /// A parameter of the generator.
    pub fn param(&self, name: &str) -> Option<&CValue> {
        self.params.get(name)
    }

    /// The bound model.
    pub fn model(&self) -> (&str, Digest) {
        (&self.model, self.model_digest)
    }

    /// The number of repetitions.
    pub fn n(&self) -> u64 {
        self.n
    }

    /// Whether only the nightly run runs it.
    pub fn is_nightly(&self) -> bool {
        self.nightly
    }

    /// The unit of the true values.
    pub fn unit(&self) -> &str {
        &self.unit
    }

    /// The true values.
    pub fn truth(&self) -> &[f64] {
        &self.truth
    }

    /// The seed of repetition `i` (see the module docs).
    pub fn seed(&self, i: u64) -> Seed {
        let mut bytes = Vec::with_capacity(24 + self.id.len());
        bytes.extend_from_slice(&self.base_seed);
        bytes.extend_from_slice(self.id.as_bytes());
        bytes.extend_from_slice(&i.to_be_bytes());
        let digest = digest_bytes(&bytes).0;
        let mut out = [0; 16];
        for (o, b) in out.iter_mut().zip(digest) {
            *o = b;
        }
        out
    }
}

// ------------------------------------------------------------------ what a run is given

/// Simulates one measurement of the known part.
pub trait Simulate {
    /// The measurement of `case` drawn from `seed`, in the form the aim of the case takes.
    fn simulate(&self, case: &UncCase, seed: &Seed) -> Result<CValue, String>;
}

/// What an evaluation reports.
#[derive(Debug, Clone, PartialEq)]
pub enum Reported {
    /// A 95 % coverage interval of one value.
    Interval { low: f64, high: f64 },
    /// The 95 % coverage ellipsoid of several values: centre, covariance rows, coverage factor.
    Region { center: Vec<f64>, covariance: Vec<Vec<f64>>, k: f64 },
}

/// Runs the aim of a case on one measurement: the command bus of the suite run, as a scratch
/// evaluation.
pub trait Dispatch {
    /// The uncertainty `case.aim()` states for `measurement`.
    fn evaluate(&self, case: &UncCase, measurement: &CValue, seed: &Seed) -> Result<Reported, String>;
}

/// Whether what was reported holds the true values. `Err`: it is no interval or region of them.
pub fn contains(reported: &Reported, truth: &[f64]) -> Result<bool, &'static str> {
    match reported {
        Reported::Interval { low, high } => match truth {
            [t] if low.is_finite() && high.is_finite() && low <= high => Ok(low <= t && t <= high),
            [_] => Err("interval_invalid"),
            _ => Err("interval_of_several_values"),
        },
        Reported::Region { center, covariance, k } => {
            let n = truth.len();
            let square = covariance.len() == n && covariance.iter().all(|r| r.len() == n);
            if center.len() != n || !square || !k.is_finite() || *k <= 0.0 {
                return Err("region_invalid");
            }
            let d = truth.iter().zip(center).map(|(t, c)| t - c).collect();
            let m2 = mahalanobis2(covariance, d).ok_or("region_invalid")?;
            Ok(m2 <= k * k)
        }
    }
}

/// `d^T S^-1 d` through the factorisation `S = L L^T`: the squared length of the solution of
/// `L z = d`. `None` if `S` is not symmetric and positive definite.
fn mahalanobis2(s: &[Vec<f64>], d: Vec<f64>) -> Option<f64> {
    let at = |i: usize, j: usize| s.get(i).and_then(|r| r.get(j)).copied();
    let mut l: Vec<Vec<f64>> = Vec::with_capacity(d.len());
    let mut z: Vec<f64> = Vec::with_capacity(d.len());
    let mut sum = 0.0;
    for (i, di) in d.iter().enumerate() {
        let mut row: Vec<f64> = Vec::with_capacity(i + 1);
        for (j, lj) in l.iter().enumerate() {
            let a = at(i, j)?;
            if a.to_bits() != at(j, i)?.to_bits() {
                return None;
            }
            let dot: f64 = row.iter().zip(lj).map(|(x, y)| x * y).sum();
            row.push((a - dot) / lj.last()?);
        }
        let pivot = at(i, i)? - row.iter().map(|x| x * x).sum::<f64>();
        if !pivot.is_finite() || pivot <= 0.0 {
            return None;
        }
        let diag = pivot.sqrt();
        let zi = (di - row.iter().zip(&z).map(|(x, y)| x * y).sum::<f64>()) / diag;
        sum += zi * zi;
        row.push(diag);
        z.push(zi);
        l.push(row);
    }
    sum.is_finite().then_some(sum)
}

// ------------------------------------------------------------------ the band

/// A natural number, least significant limb first, no zero limb at the top.
#[derive(Clone, PartialEq, Eq)]
struct Nat(Vec<u64>);

impl Nat {
    fn one() -> Nat {
        Nat(vec![1])
    }

    fn mul(&mut self, by: u64) {
        let mut carry = 0_u128;
        for limb in &mut self.0 {
            let x = u128::from(*limb) * u128::from(by) + carry;
            *limb = x as u64;
            carry = x >> 64;
        }
        if carry > 0 {
            self.0.push(carry as u64);
        }
    }

    /// Divides by `by`, which divides the number.
    fn div(&mut self, by: u64) {
        let mut rest = 0_u128;
        for limb in self.0.iter_mut().rev() {
            let x = (rest << 64) | u128::from(*limb);
            *limb = (x / u128::from(by)) as u64;
            rest = x % u128::from(by);
        }
        while self.0.last() == Some(&0) {
            self.0.pop();
        }
    }

    fn add(&mut self, other: &Nat) {
        if self.0.len() < other.0.len() {
            self.0.resize(other.0.len(), 0);
        }
        let mut carry = false;
        for (i, limb) in self.0.iter_mut().enumerate() {
            let (a, c1) = limb.overflowing_add(other.0.get(i).copied().unwrap_or(0));
            let (b, c2) = a.overflowing_add(u64::from(carry));
            *limb = b;
            carry = c1 || c2;
        }
        if carry {
            self.0.push(1);
        }
    }

    fn cmp(&self, other: &Nat) -> Ordering {
        self.0.len().cmp(&other.0.len()).then_with(|| self.0.iter().rev().cmp(other.0.iter().rev()))
    }
}

/// How often `Binomial(n, 19/20)` may miss at one end, in terms of `20^n / 200`: the largest `m`
/// for which the first `m` weights sum up to at most that. The weights are `C(n, k) a^k b^(n-k)`
/// for `k` misses or hits, so `a` and `b` are 1 and 19 for the upper end and 19 and 1 for the lower.
fn tail(n: u64, a: u64, b: u64) -> u64 {
    let mut total = Nat::one();
    let mut weight = Nat::one();
    for _ in 0..n {
        total.mul(20);
        weight.mul(b);
    }
    let mut sum = Nat(Vec::new());
    for k in 0..=n {
        sum.add(&weight);
        let mut scaled = sum.clone();
        scaled.mul(200);
        if scaled.cmp(&total) == Ordering::Greater {
            return k;
        }
        // C(n, k+1) = C(n, k) (n-k) / (k+1), and b divides the weight as long as k < n.
        weight.mul((n - k) * a);
        weight.div((k + 1) * b);
    }
    n
}

/// The acceptance band `[l, u]` for `n` repetitions (see the module docs).
pub fn band(n: u64) -> (u64, u64) {
    (tail(n, 19, 1), n - tail(n, 1, 19))
}

// ------------------------------------------------------------------ the run

/// Which way a count leaves the band.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Direction {
    /// The intervals are too short.
    Undercover,
    /// The intervals are too long.
    Overcover,
}

impl Direction {
    /// Wire name.
    pub fn as_str(self) -> &'static str {
        match self {
            Direction::Undercover => "undercover",
            Direction::Overcover => "overcover",
        }
    }
}

/// How often the truth was held.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Coverage {
    /// The coverage count.
    pub count: u64,
    /// The number of repetitions.
    pub n: u64,
    /// The acceptance band, both ends included.
    pub band: (u64, u64),
    /// Digest of the bound model.
    pub model: Digest,
}

/// The outcome of a case.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CoverageOutcome {
    /// The count lies in the band.
    Passed(Coverage),
    /// The count lies outside.
    Failed(Coverage, Direction),
    /// `not_run`: a nightly case in another run. It does not count as passed.
    NotRun,
    /// A repetition could not be simulated or evaluated. The first one is named.
    Error { repetition: u64, detail: String },
}

impl CoverageOutcome {
    /// Whether the case passed.
    pub fn passed(&self) -> bool {
        matches!(self, CoverageOutcome::Passed(_))
    }

    /// The JSON value, for the record of a suite run.
    pub fn to_value(&self) -> CValue {
        let text = |s: &str| CValue::Str(s.to_owned());
        let num = |n: u64| CValue::Num(n as f64);
        let mut o = BTreeMap::new();
        let name = match self {
            CoverageOutcome::Passed(_) => "passed",
            CoverageOutcome::Failed(..) => "failed",
            CoverageOutcome::NotRun => "not_run",
            CoverageOutcome::Error { .. } => "error",
        };
        o.insert("outcome".to_owned(), text(name));
        match self {
            CoverageOutcome::Passed(c) | CoverageOutcome::Failed(c, _) => {
                o.insert("band".to_owned(), CValue::Arr(vec![num(c.band.0), num(c.band.1)]));
                o.insert("count".to_owned(), num(c.count));
                o.insert("model_digest".to_owned(), text(c.model.as_str()));
                o.insert("n".to_owned(), num(c.n));
            }
            CoverageOutcome::NotRun => {}
            CoverageOutcome::Error { repetition, detail } => {
                o.insert("detail".to_owned(), text(detail));
                o.insert("repetition".to_owned(), num(*repetition));
            }
        }
        if let CoverageOutcome::Failed(_, d) = self {
            o.insert("direction".to_owned(), text(d.as_str()));
        }
        CValue::Obj(o)
    }
}

/// The repetition that failed first, and why.
pub type Broken = (u64, String);

/// How often the truth is held in the repetitions `part` of `0..n`. The counts of any partition of
/// `0..n` add up to that of the case.
pub fn count(
    case: &UncCase,
    simulate: &dyn Simulate,
    dispatch: &dyn Dispatch,
    part: Range<u64>,
) -> Result<u64, Broken> {
    let mut hits = 0;
    for i in part.start..part.end.min(case.n) {
        let seed = case.seed(i);
        let one = || -> Result<bool, String> {
            let measurement = simulate.simulate(case, &seed)?;
            let reported = dispatch.evaluate(case, &measurement, &seed)?;
            contains(&reported, &case.truth).map_err(str::to_owned)
        };
        hits += u64::from(one().map_err(|e| (i, e))?);
    }
    Ok(hits)
}

/// The part of `0..n` that shard `index` of `of` runs.
pub fn shard(n: u64, index: u64, of: u64) -> Range<u64> {
    let of = of.max(1);
    let edge = |i: u64| n / of * i + (n % of).min(i);
    edge(index.min(of))..edge((index + 1).min(of))
}

/// Judges the counts of all parts of a case.
pub fn judge(case: &UncCase, parts: &[Result<u64, Broken>]) -> CoverageOutcome {
    let mut count = 0;
    let mut broken: Option<&Broken> = None;
    for p in parts {
        match p {
            Ok(c) => count += c,
            Err(e) if broken.is_none_or(|b| e.0 < b.0) => broken = Some(e),
            Err(_) => {}
        }
    }
    if let Some((repetition, detail)) = broken {
        return CoverageOutcome::Error { repetition: *repetition, detail: detail.clone() };
    }
    let band = band(case.n);
    let coverage = Coverage { count, n: case.n, band, model: case.model_digest };
    if count < band.0 {
        CoverageOutcome::Failed(coverage, Direction::Undercover)
    } else if count > band.1 {
        CoverageOutcome::Failed(coverage, Direction::Overcover)
    } else {
        CoverageOutcome::Passed(coverage)
    }
}

/// Runs a case in `shards` parts. A nightly case is `not_run` unless `nightly`.
pub fn run_case(
    case: &UncCase,
    simulate: &dyn Simulate,
    dispatch: &dyn Dispatch,
    nightly: bool,
    shards: u64,
) -> CoverageOutcome {
    if case.nightly && !nightly {
        return CoverageOutcome::NotRun;
    }
    let shards = shards.clamp(1, case.n);
    let parts: Vec<_> = (0..shards).map(|s| count(case, simulate, dispatch, shard(case.n, s, shards))).collect();
    judge(case, &parts)
}
