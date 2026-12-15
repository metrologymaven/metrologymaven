//! The verification report: sections, verdict, exit code and plain-text summary (spec node
//! `TRUST.VERIFY.REPORT`).
//!
//! [`compose`] runs the checks of a [`Checks`] in a fixed order and puts their results into one
//! [`VerificationReport`]. It decides itself which check runs, so a caller cannot hand in a
//! section as "skipped" and still get `PASS`.
//!
//! # Verdict and exit code
//!
//! | Case | Verdict | Exit code |
//! |---|---|---|
//! | a member of the package could not be read | `ERROR` | 70 |
//! | a member is damaged, over a limit or not the one in the manifest | `ERROR` | 64 |
//! | a section failed | `FAIL` | sum of [`EXIT_SIGNATURES`], [`EXIT_CHAIN`], [`EXIT_DIVERGENT`], [`EXIT_NOT_REPLAYED`] |
//! | otherwise | `PASS` | 0 |
//!
//! - **Signatures** pass when there is at least one and every one is `VALID_TRUSTED`.
//! - **Chain** passes when the chain is `VALID`, every checkpoint matches, and every record is
//!   linked. A signature on a checkpoint that is not `VALID_TRUSTED` counts as a failed
//!   signature.
//! - **Replay** passes when it was not requested, when the package has no points, or when the
//!   worst result is `IDENTICAL` or `EQUIVALENT`. Requested, but not possible with this verifier
//!   (`not_available`), does not pass.
//!
//! # Text from the package
//!
//! Names and IDs come from a package nobody has vouched for yet. The summary prints them with
//! every character outside printable ASCII escaped, so that they cannot add a line that looks
//! like a verdict, or control the terminal. The JSON report holds them unchanged.

use fid_canon::{to_canonical_bytes, CValue};
use fid_chain::links::{ChainReport, ChainReportView};
use fid_chain::reslink::LinkStatus;
use fid_pkg::reader::{MemberState, PackageInventory};
use fid_registry::FidSchema;
use fid_sign_core::troot::{PackageStatus, SignatureReport, SignatureStatus};
use fid_trust_canon::Value;
use fid_types::Digest;
use fid_vreplay::compare::{aggregate, PackageOutcome, ResultOutcome};
use fid_vreplay::kart::Origin;
use std::collections::BTreeMap;
use std::fmt::Write as _;

/// Version of the report format (`schema/verify-report-1.json`).
pub const REPORT_VERSION: &str = "1.0.0";
/// `$id` of the published schema.
pub const SCHEMA_ID: &str = "https://metrologymaven.io/schema/verify-report-1.json";
/// Name of the tool in the report.
pub const TOOL_NAME: &str = "fid-verify";
/// Version of the tool in the report.
pub const TOOL_VERSION: &str = env!("CARGO_PKG_VERSION");

/// Every check passed.
pub const EXIT_PASS: u8 = 0;
/// Bit: no signature, or one that is not `VALID_TRUSTED`.
pub const EXIT_SIGNATURES: u8 = 1;
/// Bit: broken chain, checkpoint that does not match, or a record that is not linked.
pub const EXIT_CHAIN: u8 = 2;
/// Bit: the replay gave another result.
pub const EXIT_DIVERGENT: u8 = 4;
/// Bit: replay was requested and could not be done.
pub const EXIT_NOT_REPLAYED: u8 = 8;
/// Malformed input, or input over a limit.
pub const EXIT_MALFORMED: u8 = 64;
/// Wrong use of the command line.
pub const EXIT_USAGE: u8 = 65;
/// Internal error, or a file that could not be read.
pub const EXIT_INTERNAL: u8 = 70;

/// Limitation: a time in a signature is what the signer wrote.
pub const LIMIT_SIGNING_TIME: &str = "signing time is signer-asserted";
/// Limitation: the package has no signature.
pub const LIMIT_UNSIGNED: &str = "unsigned package";
/// Limitation: the results were not computed again, because nobody asked for it.
pub const LIMIT_NOT_REQUESTED: &str = "replay was not requested: the results were not computed again";
/// Limitation: the results cannot be computed again from this package.
pub const LIMIT_NO_POINTS: &str = "the package holds no points: the results cannot be computed again";
/// Limitation: this build of the verifier has no replay.
pub const LIMIT_NO_REPLAY: &str = "this verifier cannot replay: the results were not computed again";
/// Limitation: the bounds for `EQUIVALENT` are not the released ones.
pub const LIMIT_TEST_TABLE: &str = "replay used a REP-1 table that is not the released one";

/// Most entries of a list in the summary; the JSON report holds all.
const SUMMARY_ENTRIES: usize = 10;
/// Most characters of one text from the package in the summary, before escaping.
const SUMMARY_CHARS: usize = 120;

// ------------------------------------------------------------------ what is checked, and how

/// The checks [`compose`] runs, each at most once and in this order.
pub trait Checks {
    /// Why a check could not be run at all, such as a malformed trust root. Ends the run
    /// without a report.
    type Error;
    /// Every signature of the package (`TRUST.SIGN.TROOT`).
    fn signatures(&mut self) -> Result<SignatureReport, Self::Error>;
    /// Journal chain, checkpoints and links of the records (`TRUST.CHAIN.LINKS`).
    fn chain(&mut self) -> Result<ChainReport, Self::Error>;
    /// Computes the results again (`TRUST.REPLAY.RUN`); `None` when this verifier cannot. Only
    /// called when replay is requested and the package has points.
    fn replay(&mut self) -> Result<Option<ReplayRun>, Self::Error>;
}

/// What a replay gave.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReplayRun {
    /// Outcome per result, and the REP-1 table used.
    pub package: PackageOutcome,
    /// The kernel artifact that computed the results and where it came from, if there was one.
    pub kernel: Option<(Digest, Origin)>,
}

/// Whether to go on after a failed section.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Mode {
    /// Run every section.
    #[default]
    Full,
    /// Stop after the first section that fails; the later ones are `skipped`.
    FailFast,
}

/// What to check.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Options {
    /// Whether to go on after a failed section.
    pub mode: Mode,
    /// Whether to compute the results again.
    pub replay: bool,
}

// ------------------------------------------------------------------ the report

/// The overall verdict.
#[derive(FidSchema, Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    #[fid(rename = "PASS")]
    Pass,
    #[fid(rename = "FAIL")]
    Fail,
    #[fid(rename = "ERROR")]
    Error,
}

impl Verdict {
    /// Wire string.
    pub fn as_str(self) -> &'static str {
        match self {
            Verdict::Pass => "PASS",
            Verdict::Fail => "FAIL",
            Verdict::Error => "ERROR",
        }
    }
}

/// Whether a section ran.
#[derive(FidSchema, Debug, Clone, Copy, PartialEq, Eq)]
pub enum SectionStatus {
    #[fid(rename = "checked")]
    Checked,
    #[fid(rename = "skipped")]
    Skipped,
}

impl SectionStatus {
    /// Wire string.
    pub fn as_str(self) -> &'static str {
        match self {
            SectionStatus::Checked => "checked",
            SectionStatus::Skipped => "skipped",
        }
    }
}

/// Outcome of the replay section: one of the four replay outcomes, or why it did not run.
#[derive(FidSchema, Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReplayStatus {
    /// Nobody asked for it.
    #[fid(rename = "not_requested")]
    NotRequested,
    /// The package has no points.
    #[fid(rename = "not_applicable")]
    NotApplicable,
    /// Requested, but this verifier cannot replay.
    #[fid(rename = "not_available")]
    NotAvailable,
    /// An earlier section failed in fail-fast mode.
    #[fid(rename = "skipped")]
    Skipped,
    #[fid(rename = "IDENTICAL")]
    Identical,
    #[fid(rename = "EQUIVALENT")]
    Equivalent,
    #[fid(rename = "DIVERGENT")]
    Divergent,
    #[fid(rename = "NOT_REPLAYABLE")]
    NotReplayable,
}

impl ReplayStatus {
    /// Wire string.
    pub fn as_str(self) -> &'static str {
        match self {
            ReplayStatus::NotRequested => "not_requested",
            ReplayStatus::NotApplicable => "not_applicable",
            ReplayStatus::NotAvailable => "not_available",
            ReplayStatus::Skipped => "skipped",
            ReplayStatus::Identical => "IDENTICAL",
            ReplayStatus::Equivalent => "EQUIVALENT",
            ReplayStatus::Divergent => "DIVERGENT",
            ReplayStatus::NotReplayable => "NOT_REPLAYABLE",
        }
    }

    fn of(outcome: fid_rep::Outcome) -> ReplayStatus {
        match outcome {
            fid_rep::Outcome::Identical => ReplayStatus::Identical,
            fid_rep::Outcome::Equivalent => ReplayStatus::Equivalent,
            fid_rep::Outcome::NotReplayable(_) => ReplayStatus::NotReplayable,
            fid_rep::Outcome::Divergent => ReplayStatus::Divergent,
        }
    }

    /// The bit this status adds to the exit code.
    fn exit_bit(self) -> u8 {
        match self {
            ReplayStatus::Divergent => EXIT_DIVERGENT,
            ReplayStatus::NotReplayable | ReplayStatus::NotAvailable => EXIT_NOT_REPLAYED,
            ReplayStatus::NotRequested
            | ReplayStatus::NotApplicable
            | ReplayStatus::Skipped
            | ReplayStatus::Identical
            | ReplayStatus::Equivalent => 0,
        }
    }
}

/// Name and version of the verifier.
#[derive(FidSchema, Debug, Clone, PartialEq, Eq)]
pub struct Tool {
    pub name: String,
    pub version: String,
}

/// The signatures section.
#[derive(FidSchema, Debug, Clone, PartialEq, Eq)]
pub struct SignaturesSection {
    pub status: SectionStatus,
    #[fid(description = "The result of verify.check_signature@1; absent when the section was skipped.")]
    pub report: Option<SignatureReport>,
}

/// The chain section.
#[derive(FidSchema, Debug, Clone, PartialEq, Eq)]
pub struct ChainSection {
    pub status: SectionStatus,
    #[fid(description = "The result of verify.check_chain@1; absent when the section was skipped.")]
    pub report: Option<ChainReportView>,
}

/// The kernel that computed the results again.
#[derive(FidSchema, Debug, Clone, PartialEq, Eq)]
pub struct ReplayKernel {
    #[fid(pattern = "^sha256:[0-9a-f]{64}$")]
    pub digest: String,
    #[fid(description = "Where the artifact came from: package, bundled or cache.")]
    pub origin: String,
}

/// The replay outcome of one result.
#[derive(FidSchema, Debug, Clone, PartialEq, Eq)]
pub struct ReplayResult {
    pub record_id: String,
    pub outcome: ReplayStatus,
    #[fid(description = "The first field that decided the outcome.")]
    pub first_diff: Option<String>,
    pub reason: Option<String>,
    #[fid(description = "The value is within its bound of the decision limit (informative).")]
    pub marginal: bool,
}

/// The replay section.
#[derive(FidSchema, Debug, Clone, PartialEq, Eq)]
pub struct ReplaySection {
    #[fid(description = "The worst outcome of the results, or why the replay did not run.")]
    pub status: ReplayStatus,
    pub kernel: Option<ReplayKernel>,
    pub rep1_version: Option<String>,
    #[fid(pattern = "^sha256:[0-9a-f]{64}$")]
    pub rep1_digest: Option<String>,
    #[fid(description = "Whether the REP-1 table is the released one.")]
    pub rep1_production: Option<bool>,
    #[fid(description = "One entry per result; absent when the replay did not run.")]
    pub results: Option<Vec<ReplayResult>>,
}

/// The report of one verifier run. Only [`compose`] makes one. It holds no time, so the same
/// input gives the same bytes.
#[derive(FidSchema, Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
#[fid(description = "What fid-verify found in one Result Package.")]
pub struct VerificationReport {
    #[fid(pattern = r"^(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)$")]
    pub report_version: String,
    pub tool: Tool,
    pub package: PackageInventory,
    pub signatures: SignaturesSection,
    pub chain: ChainSection,
    pub replay: ReplaySection,
    pub verdict: Verdict,
    #[fid(
        description = "0 for PASS; for FAIL the sum of 1 (signatures), 2 (chain or links), 4 (replay DIVERGENT) and 8 (replay requested but not done); 64 for a malformed package, 70 when it could not be read."
    )]
    pub exit_code: u8,
    #[fid(description = "What this run does not show, as fixed sentences.")]
    pub limitations: Vec<String>,
}

// ------------------------------------------------------------------ composing

/// Exit code of a damaged package, 0 when every member is intact. A read error comes first: the
/// package itself may be sound.
fn inventory_exit(package: &PackageInventory) -> u8 {
    let has = |f: fn(MemberState) -> bool| package.members.iter().any(|m| f(m.status));
    if has(|s| s == MemberState::Io) {
        EXIT_INTERNAL
    } else if has(|s| s != MemberState::Ok) {
        EXIT_MALFORMED
    } else {
        EXIT_PASS
    }
}

fn chain_exit(report: &ChainReport) -> u8 {
    let mut exit = 0;
    if !report.chain_and_links_ok() || report.links.iter().any(|l| l.status != LinkStatus::Linked) {
        exit |= EXIT_CHAIN;
    }
    let signed = report.checkpoints.iter().flat_map(|c| c.signature.iter().chain(&c.signatures));
    if signed.into_iter().any(|s| s.status != SignatureStatus::ValidTrusted) {
        exit |= EXIT_SIGNATURES;
    }
    exit
}

fn replay_result(r: &ResultOutcome) -> ReplayResult {
    ReplayResult {
        record_id: r.record_id.clone(),
        outcome: ReplayStatus::of(r.outcome),
        first_diff: r.first_diff.map(|f| f.as_str().to_string()),
        reason: r.reason.as_ref().map(|r| r.to_wire()),
        marginal: r.marginal,
    }
}

impl ReplaySection {
    fn not_run(status: ReplayStatus) -> ReplaySection {
        ReplaySection {
            status,
            kernel: None,
            rep1_version: None,
            rep1_digest: None,
            rep1_production: None,
            results: None,
        }
    }

    fn ran(run: &ReplayRun) -> ReplaySection {
        let outcomes: Vec<fid_rep::Outcome> = run.package.results.iter().map(|r| r.outcome).collect();
        ReplaySection {
            // From the results themselves, and "not replayable" for none.
            status: ReplayStatus::of(aggregate(&outcomes)),
            kernel: run
                .kernel
                .as_ref()
                .map(|(d, o)| ReplayKernel { digest: d.to_string(), origin: o.as_str().to_string() }),
            rep1_version: Some(run.package.rep1_version.clone()),
            rep1_digest: Some(run.package.rep1_digest.to_string()),
            rep1_production: Some(run.package.rep1_production),
            results: Some(run.package.results.iter().map(replay_result).collect()),
        }
    }
}

/// Runs the checks on a package whose inventory was taken, and composes the report.
///
/// Order: inventory, signatures, chain, replay. In [`Mode::FailFast`] the sections after the
/// first failure are `skipped` and their checks are not called.
///
/// # Errors
/// The first error of a check; there is no report then.
pub fn compose<C: Checks>(
    package: PackageInventory,
    options: Options,
    checks: &mut C,
) -> Result<VerificationReport, C::Error> {
    let damaged = inventory_exit(&package);
    let mut exit = 0_u8;
    let mut limitations = Vec::new();
    let mut limit = |l: &str| {
        if !limitations.iter().any(|x| x == l) {
            limitations.push(l.to_string());
        }
    };
    let stop = |exit: u8| options.mode == Mode::FailFast && (damaged != 0 || exit != 0);

    let mut signatures = SignaturesSection { status: SectionStatus::Skipped, report: None };
    if !stop(exit) {
        let report = checks.signatures()?;
        if !report.all_trusted() || report.package_status != PackageStatus::Signed {
            exit |= EXIT_SIGNATURES;
        }
        if report.signatures.is_empty() {
            limit(LIMIT_UNSIGNED);
        } else {
            limit(LIMIT_SIGNING_TIME);
        }
        signatures = SignaturesSection { status: SectionStatus::Checked, report: Some(report) };
    }

    let mut chain = ChainSection { status: SectionStatus::Skipped, report: None };
    if !stop(exit) {
        let report = checks.chain()?;
        exit |= chain_exit(&report);
        if report.checkpoints.iter().any(|c| c.signature.is_some() || !c.signatures.is_empty()) {
            limit(LIMIT_SIGNING_TIME);
        }
        chain = ChainSection { status: SectionStatus::Checked, report: Some(ChainReportView::from_report(&report)) };
    }

    let replay = if stop(exit) {
        ReplaySection::not_run(ReplayStatus::Skipped)
    } else if !options.replay {
        limit(LIMIT_NOT_REQUESTED);
        ReplaySection::not_run(ReplayStatus::NotRequested)
    } else if package.evidence_tier.as_str() != "points" {
        limit(LIMIT_NO_POINTS);
        ReplaySection::not_run(ReplayStatus::NotApplicable)
    } else if let Some(run) = checks.replay()? {
        if !run.package.rep1_production {
            limit(LIMIT_TEST_TABLE);
        }
        ReplaySection::ran(&run)
    } else {
        limit(LIMIT_NO_REPLAY);
        ReplaySection::not_run(ReplayStatus::NotAvailable)
    };
    exit |= replay.status.exit_bit();

    let (verdict, exit_code) = match (damaged, exit) {
        (0, 0) => (Verdict::Pass, EXIT_PASS),
        (0, bits) => (Verdict::Fail, bits),
        (code, _) => (Verdict::Error, code),
    };
    Ok(VerificationReport {
        report_version: REPORT_VERSION.to_string(),
        tool: Tool { name: TOOL_NAME.to_string(), version: TOOL_VERSION.to_string() },
        package,
        signatures,
        chain,
        replay,
        verdict,
        exit_code,
        limitations,
    })
}

// ------------------------------------------------------------------ JSON

fn text(s: &str) -> CValue {
    CValue::Str(s.to_string())
}

/// An object of the fields that are present.
fn object<const N: usize>(fields: [(&str, Option<CValue>); N]) -> CValue {
    CValue::Obj(fields.into_iter().filter_map(|(k, v)| v.map(|v| (k.to_string(), v))).collect::<BTreeMap<_, _>>())
}

/// The same JSON value in the other canonical-JSON crate's type.
fn from_trust(v: &Value) -> CValue {
    match v {
        Value::Null => CValue::Null,
        Value::Bool(b) => CValue::Bool(*b),
        Value::Number(n) => CValue::Num(*n),
        Value::String(s) => text(s),
        Value::Array(a) => CValue::Arr(a.iter().map(from_trust).collect()),
        Value::Object(o) => CValue::Obj(o.iter().map(|(k, v)| (k.clone(), from_trust(v))).collect()),
    }
}

impl ReplaySection {
    fn to_value(&self) -> CValue {
        let result = |r: &ReplayResult| {
            object([
                ("record_id", Some(text(&r.record_id))),
                ("outcome", Some(text(r.outcome.as_str()))),
                ("first_diff", r.first_diff.as_deref().map(text)),
                ("reason", r.reason.as_deref().map(text)),
                ("marginal", Some(CValue::Bool(r.marginal))),
            ])
        };
        let kernel = |k: &ReplayKernel| object([("digest", Some(text(&k.digest))), ("origin", Some(text(&k.origin)))]);
        object([
            ("status", Some(text(self.status.as_str()))),
            ("kernel", self.kernel.as_ref().map(kernel)),
            ("rep1_version", self.rep1_version.as_deref().map(text)),
            ("rep1_digest", self.rep1_digest.as_deref().map(text)),
            ("rep1_production", self.rep1_production.map(CValue::Bool)),
            ("results", self.results.as_ref().map(|r| CValue::Arr(r.iter().map(result).collect()))),
        ])
    }
}

impl VerificationReport {
    /// The JSON value.
    pub fn to_value(&self) -> CValue {
        let section = |status: SectionStatus, report: Option<CValue>| {
            object([("status", Some(text(status.as_str()))), ("report", report)])
        };
        let signatures = self.signatures.report.as_ref().map(SignatureReport::to_value);
        let chain = self.chain.report.as_ref().map(|r| from_trust(&r.to_value()));
        object([
            ("report_version", Some(text(&self.report_version))),
            (
                "tool",
                Some(object([("name", Some(text(&self.tool.name))), ("version", Some(text(&self.tool.version)))])),
            ),
            ("package", Some(self.package.to_value())),
            ("signatures", Some(section(self.signatures.status, signatures))),
            ("chain", Some(section(self.chain.status, chain))),
            ("replay", Some(self.replay.to_value())),
            ("verdict", Some(text(self.verdict.as_str()))),
            ("exit_code", Some(CValue::Num(f64::from(self.exit_code)))),
            ("limitations", Some(CValue::Arr(self.limitations.iter().map(|l| text(l)).collect()))),
        ])
    }

    /// Canonical JSON (RFC 8785), without a final newline.
    ///
    /// # Errors
    /// When the value has no canonical form, for example nested too deeply. The report never
    /// is; an error is passed on, because an empty report would look like a finding.
    pub fn to_canonical_bytes(&self) -> Result<Vec<u8>, fid_canon::CanonError> {
        to_canonical_bytes(&self.to_value())
    }
}

/// The published schema of the report, `schema/verify-report-1.json`.
pub fn schema() -> CValue {
    let mut s = VerificationReport::schema();
    if let CValue::Obj(o) = &mut s {
        o.insert("$schema".to_string(), text("https://json-schema.org/draft/2020-12/schema"));
        o.insert("$id".to_string(), text(SCHEMA_ID));
        o.insert("title".to_string(), text("Metrology Maven verification report, version 1"));
    }
    s
}

// ------------------------------------------------------------------ summary

/// A text from the package as printable ASCII, at most [`SUMMARY_CHARS`] characters of it.
fn safe(s: &str) -> String {
    let mut out: String = s.chars().take(SUMMARY_CHARS).flat_map(char::escape_default).collect();
    if s.chars().nth(SUMMARY_CHARS).is_some() {
        out.push_str("...");
    }
    out
}

fn count(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

/// The first lines of a list, and how many more there are.
fn list(out: &mut String, lines: impl ExactSizeIterator<Item = String>) {
    let n = lines.len();
    for l in lines.take(SUMMARY_ENTRIES) {
        let _ = writeln!(out, "  {l}");
    }
    if n > SUMMARY_ENTRIES {
        let _ = writeln!(out, "  ... and {} more", n - SUMMARY_ENTRIES);
    }
}

impl VerificationReport {
    /// A summary for people: plain ASCII without colour codes, one line per section, then what
    /// is wrong in it. The JSON report holds every detail.
    pub fn summary(&self) -> String {
        let mut out = String::new();
        let o = &mut out;
        let _ = writeln!(o, "{} {}, report {}", self.tool.name, self.tool.version, self.report_version);
        let _ = writeln!(o, "{} (exit code {})", self.verdict.as_str(), self.exit_code);
        self.package_lines(o);
        self.signature_lines(o);
        self.chain_lines(o);
        self.replay_lines(o);
        if !self.limitations.is_empty() {
            let _ = writeln!(o, "limitations");
            for l in &self.limitations {
                let _ = writeln!(o, "  - {l}");
            }
        }
        out
    }

    fn package_lines(&self, o: &mut String) {
        let p = &self.package;
        let bad: Vec<_> = p.members.iter().filter(|m| m.status != MemberState::Ok).collect();
        let state = if bad.is_empty() { "intact".to_string() } else { format!("{} not intact", bad.len()) };
        let _ = writeln!(
            o,
            "package     format {}, tier {}, {}, {state}",
            safe(&p.format_version),
            p.evidence_tier.as_str(),
            count(p.members.len(), "file", "files"),
        );
        list(o, bad.iter().map(|m| format!("{}: {}", m.status.as_str(), safe(&m.path))));
    }

    fn signature_lines(&self, o: &mut String) {
        let Some(r) = &self.signatures.report else {
            let _ = writeln!(o, "signatures  {}", self.signatures.status.as_str());
            return;
        };
        if r.signatures.is_empty() {
            let _ = writeln!(o, "signatures  none");
            return;
        }
        let trusted = r.signatures.iter().filter(|s| s.status == SignatureStatus::ValidTrusted).count();
        let _ = writeln!(o, "signatures  {trusted} of {} valid and trusted", r.signatures.len());
        // Failures first, so that a long list of good ones cannot hide them.
        let mut all: Vec<_> = r.signatures.iter().collect();
        all.sort_by_key(|s| s.status == SignatureStatus::ValidTrusted);
        list(
            o,
            all.iter().map(|s| {
                let key = s
                    .key_label
                    .as_deref()
                    .map_or_else(|| "unknown key".to_string(), |l| format!("key \"{}\"", safe(l)));
                format!("{}: {key}, {}", s.status.as_str(), safe(&s.envelope))
            }),
        );
    }

    fn chain_lines(&self, o: &mut String) {
        let Some(r) = &self.chain.report else {
            let _ = writeln!(o, "chain       {}", self.chain.status.as_str());
            return;
        };
        let linked = r.links.iter().filter(|l| l.status.as_str() == "LINKED").count();
        let _ = writeln!(
            o,
            "chain       {}, {} verified, {linked} of {} linked, {}",
            r.verdict.as_str(),
            count(usize::try_from(r.entries_verified).unwrap_or(usize::MAX), "entry", "entries"),
            count(r.links.len(), "result", "results"),
            count(r.checkpoints.len(), "checkpoint", "checkpoints"),
        );
        list(o, r.findings.iter().map(|f| format!("{} at entry {}", f.kind.as_str(), f.index)));
        let ckpts: Vec<String> = r
            .checkpoints
            .iter()
            .flat_map(|c| {
                let state = (c.status.as_str() != "MATCH").then(|| c.status.as_str());
                let sigs = c.signatures.iter().filter(|s| s.status != SignatureStatus::ValidTrusted);
                state.into_iter().chain(sigs.map(|s| s.status.as_str())).map(|s| format!("{s}: {}", safe(&c.path)))
            })
            .collect();
        list(o, ckpts.into_iter());
        let links: Vec<_> = r.links.iter().filter(|l| l.status.as_str() != "LINKED").collect();
        list(o, links.iter().map(|l| format!("{}: {}", l.status.as_str(), safe(&l.record_id))));
    }

    fn replay_lines(&self, o: &mut String) {
        let Some(results) = &self.replay.results else {
            let _ = writeln!(o, "replay      {}", self.replay.status.as_str().replace('_', " "));
            return;
        };
        let _ = writeln!(
            o,
            "replay      {}, {}, REP-1 {}",
            self.replay.status.as_str(),
            count(results.len(), "result", "results"),
            safe(self.replay.rep1_version.as_deref().unwrap_or("-")),
        );
        let bad: Vec<_> = results.iter().filter(|r| r.outcome.exit_bit() != 0).collect();
        list(
            o,
            bad.iter().map(|r| {
                let why = r.reason.as_deref().map(|r| format!(" ({})", safe(r))).unwrap_or_default();
                format!("{}: {}{why}", r.outcome.as_str(), safe(&r.record_id))
            }),
        );
    }
}
