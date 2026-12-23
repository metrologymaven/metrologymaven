//! `verify.replay@1`: computes the results of a Result Package again and compares them (spec node `TRUST.REPLAY.RUN`).
//! All of the work is in `fid_vreplay::run`; here are the command, its report and `fid-verify replay`.

use crate::cli::Output;
use crate::command::{error_bytes, VerifyError};
use crate::report::{count, list, object, safe, text, ReplayKernel, ReplayStatus, TOOL_NAME, TOOL_VERSION};
use fid_canon::{to_canonical_bytes, CValue};
use fid_pkg::reader::{PackageOpener, PackageReader, PackageSource, ReadError};
use fid_registry::{fid_command, fid_commands, FidSchema};
use fid_types::Digest;
use fid_vreplay::compare::{Rep1, MAX_TABLE_BYTES};
use fid_vreplay::kart::{default_cache_dir, OfflineArtifactSource, Origin, DEFAULT_MAX_ARTIFACT_BYTES};
use fid_vreplay::run::{has_values, run as run_package, run_values, value_outcome, Options, Replayed};
use fid_vreplay::sandbox::Limits;
use fid_vreplay::select::{MemberInfo, PackageError, PackageView, SelectError};
use fid_vreplay::value::{Answer, Judged, Judgement};
use std::fmt::Write as _;
use std::io::Read;
use std::time::Duration;

/// Command ID.
pub const COMMAND_ID: &str = "verify.replay@1";
/// MCP tool name.
pub const MCP_TOOL: &str = "verify_replay";
/// The first word of the command line.
pub const SUBCOMMAND: &str = "replay";
/// The folder with kernels beside the program.
const KERNELS: &str = "kernels";

/// Parameters of `verify.replay@1`.
#[derive(FidSchema, Debug, Clone, Default, PartialEq, Eq)]
pub struct ReplayParams {
    #[fid(
        description = "Handle of the Result Package (a file path on the CLI, a host-issued handle on MCP).",
        min_length = 1,
        max_length = 4096
    )]
    pub package: String,
    #[fid(
        description = "Handle of a REP-1 table (the bounds for EQUIVALENT) to use instead of the released one, which is in the program. No effect yet: every algorithm counts as exact, so nothing is EQUIVALENT.",
        min_length = 1,
        max_length = 4096
    )]
    pub rep1_table: Option<String>,
    #[fid(
        pattern = "^[1-9][0-9]{0,6}(KiB|MiB|GiB)$",
        description = "Most memory for the kernel. Default 1GiB; on the CLI up to 4GiB, on MCP only less."
    )]
    pub memory_limit: Option<String>,
    #[fid(
        pattern = "^(0|[1-9][0-9]{0,6})(ms|s)$",
        description = "Most time for all calculations together. What is not compared by then is NOT_REPLAYABLE with BUDGET. Default 120s; on MCP only less."
    )]
    pub time_budget: Option<String>,
}

/// Something that a replay does not show.
#[derive(FidSchema, Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReplayLimit {
    #[fid(rename = "other_fields_not_compared")]
    OtherFieldsNotCompared,
    #[fid(rename = "signatures_not_checked")]
    SignaturesNotChecked,
    #[fid(rename = "kernel_from_package")]
    KernelFromPackage,
    #[fid(rename = "kernel_from_cache")]
    KernelFromCache,
    #[fid(rename = "rep1_table_not_released")]
    Rep1TableNotReleased,
    #[fid(rename = "kernel_not_named_by_project")]
    KernelNotNamedByProject,
    #[fid(rename = "uncertainty_and_decision_not_calculated")]
    UncertaintyAndDecisionNotCalculated,
    #[fid(rename = "names_not_checked")]
    NamesNotChecked,
    #[fid(rename = "undo_not_followed")]
    UndoNotFollowed,
    #[fid(rename = "steps_not_read")]
    StepsNotRead,
}

impl ReplayLimit {
    /// Wire string; stable.
    pub fn as_str(self) -> &'static str {
        match self {
            ReplayLimit::OtherFieldsNotCompared => "other_fields_not_compared",
            ReplayLimit::SignaturesNotChecked => "signatures_not_checked",
            ReplayLimit::KernelFromPackage => "kernel_from_package",
            ReplayLimit::KernelFromCache => "kernel_from_cache",
            ReplayLimit::Rep1TableNotReleased => "rep1_table_not_released",
            ReplayLimit::KernelNotNamedByProject => "kernel_not_named_by_project",
            ReplayLimit::UncertaintyAndDecisionNotCalculated => "uncertainty_and_decision_not_calculated",
            ReplayLimit::NamesNotChecked => "names_not_checked",
            ReplayLimit::UndoNotFollowed => "undo_not_followed",
            ReplayLimit::StepsNotRead => "steps_not_read",
        }
    }

    /// Text for people; may be reworded.
    pub fn text(self) -> &'static str {
        match self {
            ReplayLimit::OtherFieldsNotCompared => {
                "of each result only value, uncertainty, decision and status were compared: not what was measured, from which inputs or by which standard; the points were taken as they are"
            }
            ReplayLimit::SignaturesNotChecked => "neither signatures nor the journal chain were checked",
            ReplayLimit::KernelFromPackage => {
                "the kernel came with the package: a result that agrees, agrees with that program only, and nothing here says who made it"
            }
            ReplayLimit::KernelFromCache => {
                "the kernel came from the store of this computer, by the digest that the package names, and not with this verifier"
            }
            ReplayLimit::Rep1TableNotReleased => "the REP-1 table is not the released one",
            ReplayLimit::KernelNotNamedByProject => {
                "the project did not name this kernel: it was given for a trial, and shows neither that the project is right nor that it is wrong"
            }
            ReplayLimit::UncertaintyAndDecisionNotCalculated => {
                "only fitted features were calculated again, from the points in the journal: no uncertainty, no decision and nothing else that the results say"
            }
            ReplayLimit::NamesNotChecked => {
                "the names come from the project: nothing here checks that a value was measured on the feature that its name says"
            }
            ReplayLimit::UndoNotFollowed => {
                "a later value was looked for in the order of the journal; a value that was undone, or that is on another branch, is not told apart"
            }
            ReplayLimit::StepsNotRead => {
                "steps of the journal are without their record or were changed: a later value can be in one of them"
            }
        }
    }
}

/// A limit as the report holds it.
#[derive(FidSchema, Debug, Clone, PartialEq, Eq)]
pub struct ReplayLimitEntry {
    #[fid(description = "For programs; stable.")]
    pub code: ReplayLimit,
    #[fid(description = "For people; may be reworded.")]
    pub text: String,
}

/// The outcome of one result.
#[derive(FidSchema, Debug, Clone, PartialEq, Eq)]
pub struct ReplayedResult {
    pub record_id: String,
    pub outcome: ReplayStatus,
    #[fid(description = "The first field that decided the outcome.")]
    pub first_diff: Option<String>,
    pub reason: Option<String>,
    #[fid(description = "What is behind the reason, if there is more to say.")]
    pub detail: Option<String>,
    #[fid(description = "The value is within its bound of the decision limit (informative).")]
    pub marginal: bool,
}

/// What was found of one value of the project.
#[derive(FidSchema, Debug, Clone, PartialEq, Eq)]
pub struct ReplayedValue {
    #[fid(description = "The element of the project that has the value.")]
    pub element: String,
    pub stage: String,
    #[fid(description = "The entry of the journal that made it.")]
    pub entry: String,
    #[fid(description = "What the project calls the element. Not checked.")]
    pub name: Option<String>,
    pub outcome: ReplayStatus,
    #[fid(description = "The first member of the value that is not what the kernel calculates, or does not fit.")]
    pub first_diff: Option<String>,
    #[fid(description = "Why it cannot be calculated again, or LATER_VALUE.")]
    pub reason: Option<String>,
    #[fid(description = "For people; may be reworded.")]
    pub detail: Option<String>,
    #[fid(description = "Members of the value that the kernel does not calculate.")]
    pub unchecked: Vec<String>,
    #[fid(description = "The entry that gives the element another value later.")]
    pub later: Option<String>,
}

/// What `verify.replay@1` found of the values of a project.
#[derive(FidSchema, Debug, Clone, PartialEq, Eq)]
pub struct ReplayedValues {
    #[fid(description = "One entry per value, in the order of the package.")]
    pub values: Vec<ReplayedValue>,
    #[fid(description = "The last entry of the journal in which a later value was looked for.")]
    pub until: Option<String>,
    #[fid(description = "Steps of the journal whose record could not be read.")]
    pub unread: u32,
}

/// What `verify.replay@1` found.
#[derive(FidSchema, Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
#[fid(description = "The results of a Result Package, computed again.")]
pub struct ReplayReport {
    #[fid(description = "The worst outcome of the results; NOT_REPLAYABLE if there is none.")]
    pub package_outcome: ReplayStatus,
    #[fid(description = "One entry per result, in the order of the package.")]
    pub results: Vec<ReplayedResult>,
    #[fid(description = "The kernel that computed. Absent if none was found.")]
    pub kernel: Option<ReplayKernel>,
    #[fid(description = "How many kernel calls the results need.")]
    pub calls: u32,
    #[fid(description = "How many of them gave the output that the journal has.")]
    pub calls_same: u32,
    pub rep1_version: String,
    #[fid(pattern = "^sha256:[0-9a-f]{64}$")]
    pub rep1_sha256: String,
    #[fid(
        description = "0 for IDENTICAL or EQUIVALENT, 4 for DIVERGENT, 8 for NOT_REPLAYABLE: as in the report of verify.package@1."
    )]
    pub exit_code: u8,
    #[fid(description = "What this replay does not show, each at most once.")]
    pub limitations: Vec<ReplayLimitEntry>,
    #[fid(description = "The values of the project, if the package names some.")]
    pub values: Option<ReplayedValues>,
}

// ------------------------------------------------------------------ running

/// The package as the replay reads it.
struct View<'a>(&'a mut PackageReader<Box<dyn PackageSource>>);

impl PackageView for View<'_> {
    fn evidence_tier(&self) -> String {
        self.0.manifest().evidence_tier.as_str().to_string()
    }

    fn kernel_manifest_digest(&self) -> Digest {
        self.0.manifest().kernel_manifest_digest
    }

    fn members(&self) -> Vec<MemberInfo> {
        let info = |m: &fid_pkg::Member| MemberInfo { path: m.path.as_str().to_string(), sha256: m.sha256 };
        self.0.manifest().members.iter().map(info).collect()
    }

    fn read_member(&mut self, path: &str, max_bytes: u64) -> Result<Option<Vec<u8>>, PackageError> {
        let error = |e: ReadError| PackageError { code: e.code().to_string(), detail: e.to_string() };
        self.0.read_member(path, max_bytes).map_err(error)
    }
}

/// This program with all links resolved: a link to it can lie in a folder where others put files.
pub(crate) fn program() -> std::io::Result<std::path::PathBuf> {
    std::env::current_exe().and_then(std::fs::canonicalize)
}

/// Kernels beside the program, and those the user has stored. Nothing is fetched.
fn kernels() -> OfflineArtifactSource {
    let beside = program().ok().and_then(|p| Some(p.parent()?.join(KERNELS)));
    OfflineArtifactSource::with_dirs(beside, default_cache_dir())
}

/// Replays an opened package.
pub(crate) fn replay_reader(
    reader: &mut PackageReader<Box<dyn PackageSource>>,
    rep1: &Rep1,
    options: &Options,
) -> Result<Replayed, SelectError> {
    run_package(&mut View(reader), &kernels(), rep1, options)
}

/// Whether the package names values of a project, which only this command judges.
pub(crate) fn names_values(reader: &mut PackageReader<Box<dyn PackageSource>>) -> bool {
    has_values(&View(reader))
}

/// A kernel that the person gives.
fn given_kernel(ctx: &dyn PackageOpener, handle: &str) -> Result<Vec<u8>, VerifyError> {
    let open = |e: String| VerifyError::Open(format!("kernel: {e}"));
    let mut bytes = Vec::new();
    let source = ctx.open_package(handle).map_err(|e| open(e.to_string()))?;
    source.take(DEFAULT_MAX_ARTIFACT_BYTES + 1).read_to_end(&mut bytes).map_err(|e| open(e.to_string()))?;
    if bytes.len() as u64 > DEFAULT_MAX_ARTIFACT_BYTES {
        return Err(open("larger than 128 MiB".to_string()));
    }
    Ok(bytes)
}

/// The number before one of `units`, times its factor.
fn measure(s: &str, units: &[(&str, u64)]) -> Option<u64> {
    // A longer unit is before one that it ends with.
    let (number, factor) = units.iter().find_map(|(u, f)| Some((s.strip_suffix(u)?, *f)))?;
    let plain = (1..=7).contains(&number.len()) && number.bytes().all(|b| b.is_ascii_digit());
    let plain = plain && (number == "0" || !number.starts_with('0'));
    number.parse::<u64>().ok().filter(|_| plain)?.checked_mul(factor)
}

fn options(p: &ReplayParams) -> Result<Options, VerifyError> {
    let wrong = |m: &str| VerifyError::Params(m.to_string());
    let memory = |s: &String| {
        measure(s, &[("KiB", 1 << 10), ("MiB", 1 << 20), ("GiB", 1 << 30)])
            .filter(|b| (1..=4 << 30).contains(b))
            .ok_or_else(|| wrong("memory_limit is a whole number with KiB, MiB or GiB, up to 4GiB"))
    };
    let time = |s: &String| {
        measure(s, &[("ms", 1), ("s", 1000)])
            .map(Duration::from_millis)
            .ok_or_else(|| wrong("time_budget is a whole number with ms or s, like 90s"))
    };
    Ok(Options {
        memory_limit: p.memory_limit.as_ref().map(memory).transpose()?,
        time_budget: p.time_budget.as_ref().map(time).transpose()?,
        ..Options::default()
    })
}

fn table(ctx: &dyn PackageOpener, handle: Option<&str>) -> Result<Rep1, VerifyError> {
    let malformed = |e: fid_vreplay::compare::CompareError| VerifyError::Table(e.to_string());
    let Some(handle) = handle else { return Rep1::embedded().map_err(malformed) };
    let open = |e: String| VerifyError::Open(format!("REP-1 table: {e}"));
    let mut bytes = Vec::new();
    let source = ctx.open_package(handle).map_err(|e| open(e.to_string()))?;
    // One byte more than allowed, so that a longer table is refused and not cut.
    source.take(MAX_TABLE_BYTES as u64 + 1).read_to_end(&mut bytes).map_err(|e| open(e.to_string()))?;
    Rep1::load(&bytes).map_err(malformed)
}

#[fid_command(
    id = "verify.replay",
    major = 1,
    title = "Replay package",
    description = "Computes the results of a Result Package again from its points and compares value, uncertainty, decision and status with the package. The kernel runs without files, network, clock or environment, with limits on memory and time. Each result is IDENTICAL, EQUIVALENT, DIVERGENT or NOT_REPLAYABLE with a reason. Does not check signatures or the journal chain; verify.package does. Works offline.",
    side_effect = R1,
    mcp_projection = Exposed,
    determinism = D0,
    idempotency = Natural,
    fs_effect = ReadRoot,
    undo = NotUndoable,
    preconditions = [],
    effects = [],
    algorithms = [],
    exposure = [Cli, Mcp],
    lifecycle(state = "active", since = "2026-12-22"),
    web = Unavailable,
    web_note = "Packages and kernels are opened from the local file system, which the web build cannot reach.",
)]
pub fn replay_package(ctx: &dyn PackageOpener, params: ReplayParams) -> Result<ReplayReport, VerifyError> {
    replay_with(ctx, &params, None)
}

/// `kernel` is a file that the person names on the command line. It is no parameter of the command, so that no client of
/// the MCP server can choose what calculates.
fn replay_with(
    ctx: &dyn PackageOpener,
    params: &ReplayParams,
    kernel: Option<&str>,
) -> Result<ReplayReport, VerifyError> {
    let options = options(params)?;
    let rep1 = table(ctx, params.rep1_table.as_deref())?;
    let kernel = kernel.map(|k| given_kernel(ctx, k)).transpose()?;
    let mut reader = crate::command::open_package(ctx, &params.package)?;
    let replayed = match kernel {
        None => replay_reader(&mut reader, &rep1, &options),
        Some(_) if !names_values(&mut reader) => {
            let why = "--kernel is for a package that names values of a project; this one has only results";
            return Err(VerifyError::Params(why.to_string()));
        }
        Some(k) => run_values(&mut View(&mut reader), &kernels(), &rep1, &options, Some(&k)),
    };
    Ok(report(&replayed.map_err(VerifyError::Replay)?))
}

fid_commands![replay_package];

/// What no replay shows, and what this one does not because of its kernel.
pub(crate) fn limits(kernel: Option<Origin>) -> impl Iterator<Item = ReplayLimit> {
    let origin = match kernel {
        Some(Origin::Package) => Some(ReplayLimit::KernelFromPackage),
        Some(Origin::Cache) => Some(ReplayLimit::KernelFromCache),
        Some(Origin::Given) => Some(ReplayLimit::KernelNotNamedByProject),
        Some(Origin::Bundled) | None => None,
    };
    std::iter::once(ReplayLimit::OtherFieldsNotCompared).chain(origin)
}

impl ReplayLimitEntry {
    pub(crate) fn new(code: ReplayLimit) -> ReplayLimitEntry {
        ReplayLimitEntry { code, text: code.text().to_string() }
    }

    pub(crate) fn to_value(&self) -> CValue {
        object([("code", Some(text(self.code.as_str()))), ("text", Some(text(&self.text)))])
    }
}

fn value_report(v: &Judged, trial: bool) -> ReplayedValue {
    let cause = if trial {
        "the kernel that was given calculates something else"
    } else {
        "the kernel calculates something else. Another processor or build of the kernel can be the cause too"
    };
    let (first_diff, reason, detail) = match (&v.answer, v.later) {
        (Answer::Other { what }, _) => (Some(what.clone()), None, Some(cause.to_string())),
        (Answer::Contradiction { what }, _) => (
            Some(what.clone()),
            Some("CONTRADICTION".to_string()),
            Some("The package contradicts itself, so nothing was calculated.".to_string()),
        ),
        (Answer::Cannot(why), _) => (None, Some(why.code().to_string()), Some(why.sentence())),
        (Answer::Same { .. }, Some(_)) => (
            None,
            Some("LATER_VALUE".to_string()),
            Some("The kernel calculates this value, but the project has another one since.".to_string()),
        ),
        (Answer::Same { .. }, None) => (None, None, None),
    };
    ReplayedValue {
        element: v.row.element.clone(),
        stage: v.row.stage.clone(),
        entry: v.row.entry.to_string(),
        name: v.name.clone(),
        outcome: ReplayStatus::of(value_outcome(v)),
        first_diff,
        reason,
        detail,
        unchecked: match &v.answer {
            Answer::Same { unchecked } => unchecked.clone(),
            _ => Vec::new(),
        },
        later: v.later.map(|h| h.to_string()),
    }
}

/// What a replay of the values of a project does not show.
fn value_limits(j: &Judgement) -> impl Iterator<Item = ReplayLimit> {
    [ReplayLimit::UncertaintyAndDecisionNotCalculated, ReplayLimit::NamesNotChecked, ReplayLimit::UndoNotFollowed]
        .into_iter()
        .chain((j.unread > 0).then_some(ReplayLimit::StepsNotRead))
}

fn report(r: &Replayed) -> ReplayReport {
    let whole = |n: usize| u32::try_from(n).unwrap_or(u32::MAX);
    let result = |(r, detail): (&fid_vreplay::compare::ResultOutcome, &Option<String>)| ReplayedResult {
        record_id: r.record_id.clone(),
        outcome: ReplayStatus::of(r.outcome),
        first_diff: r.first_diff.map(|f| f.as_str().to_string()),
        reason: r.reason.as_ref().map(|r| r.to_wire()),
        detail: detail.clone(),
        marginal: r.marginal,
    };
    let table = (!r.package.rep1_production).then_some(ReplayLimit::Rep1TableNotReleased);
    let package_outcome = ReplayStatus::of(r.package.outcome);
    ReplayReport {
        package_outcome,
        results: r.package.results.iter().zip(&r.details).map(result).collect(),
        kernel: r.kernel.map(|(d, o)| ReplayKernel { digest: d.to_string(), origin: o.as_str().to_string() }),
        calls: whole(r.calls),
        calls_same: whole(r.calls_same),
        rep1_version: r.package.rep1_version.clone(),
        rep1_sha256: r.package.rep1_digest.to_string(),
        exit_code: package_outcome.exit_bit(),
        limitations: limits(r.kernel.map(|k| k.1))
            .filter(|l| r.values.is_none() || *l != ReplayLimit::OtherFieldsNotCompared)
            .chain(r.values.iter().flat_map(value_limits))
            .chain([ReplayLimit::SignaturesNotChecked])
            .chain(table)
            .map(ReplayLimitEntry::new)
            .collect(),
        values: r.values.as_ref().map(|j| ReplayedValues {
            values: j.values.iter().map(|v| value_report(v, trial(r.kernel.map(|k| k.1)))).collect(),
            until: j.until.map(|h| h.to_string()),
            unread: whole(j.unread),
        }),
    }
}

fn trial(kernel: Option<Origin>) -> bool {
    kernel == Some(Origin::Given)
}

// ------------------------------------------------------------------ writing

impl ReplayReport {
    /// The JSON value.
    pub fn to_value(&self) -> CValue {
        let result = |r: &ReplayedResult| {
            object([
                ("record_id", Some(text(&r.record_id))),
                ("outcome", Some(text(r.outcome.as_str()))),
                ("first_diff", r.first_diff.as_deref().map(text)),
                ("reason", r.reason.as_deref().map(text)),
                ("detail", r.detail.as_deref().map(text)),
                ("marginal", Some(CValue::Bool(r.marginal))),
            ])
        };
        object([
            ("package_outcome", Some(text(self.package_outcome.as_str()))),
            ("results", Some(CValue::Arr(self.results.iter().map(result).collect()))),
            ("kernel", self.kernel.as_ref().map(ReplayKernel::to_value)),
            ("calls", Some(CValue::Num(f64::from(self.calls)))),
            ("calls_same", Some(CValue::Num(f64::from(self.calls_same)))),
            ("rep1_version", Some(text(&self.rep1_version))),
            ("rep1_sha256", Some(text(&self.rep1_sha256))),
            ("exit_code", Some(CValue::Num(f64::from(self.exit_code)))),
            ("limitations", Some(CValue::Arr(self.limitations.iter().map(ReplayLimitEntry::to_value).collect()))),
            ("values", self.values.as_ref().map(ReplayedValues::to_value)),
        ])
    }

    /// Canonical JSON (RFC 8785), without a final newline.
    ///
    /// # Errors
    /// When the value has no canonical form, which a report always has.
    pub fn to_canonical_bytes(&self) -> Result<Vec<u8>, fid_canon::CanonError> {
        to_canonical_bytes(&self.to_value())
    }

    /// A summary for people, in plain ASCII.
    pub fn summary(&self) -> String {
        let mut out = String::new();
        let o = &mut out;
        let _ = writeln!(o, "{TOOL_NAME} {TOOL_VERSION}, replay");
        let trial = self.limitations.iter().any(|l| l.code == ReplayLimit::KernelNotNamedByProject);
        let mark = if trial { ": a trial with a kernel that the project did not name" } else { "" };
        let _ = writeln!(o, "{} (exit code {}){mark}", self.package_outcome.as_str(), self.exit_code);
        if let Some(v) = &self.values {
            v.summary(o);
        }
        let _ = match &self.kernel {
            Some(k) => writeln!(o, "kernel      {}, origin: {}", k.digest, k.origin),
            None => writeln!(o, "kernel      none"),
        };
        let calls = count(self.calls as usize, "call", "calls");
        if self.values.is_none() {
            let _ = writeln!(o, "journal     {} of {calls} gave the output that it has", self.calls_same);
        }
        let _ = writeln!(o, "results     {}, REP-1 {}", self.results.len(), safe(&self.rep1_version));
        // What is wrong first, so that a long list cannot hide it.
        let mut all: Vec<_> = self.results.iter().collect();
        all.sort_by_key(|r| match r.outcome {
            ReplayStatus::Divergent => 0,
            ReplayStatus::Identical | ReplayStatus::Equivalent => 2,
            _ => 1,
        });
        list(
            o,
            all.iter().map(|r| {
                let field = r.first_diff.as_deref().map(|f| format!(", {f}")).unwrap_or_default();
                let why = r.reason.as_deref().map(|r| format!(" ({})", safe(r))).unwrap_or_default();
                let detail = r.detail.as_deref().map(|d| format!(": {}", safe(d))).unwrap_or_default();
                format!("{}: {}{field}{why}{detail}", r.outcome.as_str(), safe(&r.record_id))
            }),
        );
        let _ = writeln!(o, "limitations");
        for l in &self.limitations {
            let _ = writeln!(o, "  - {}", l.text);
        }
        out
    }
}

impl ReplayedValues {
    fn to_value(&self) -> CValue {
        let value = |v: &ReplayedValue| {
            object([
                ("element", Some(text(&v.element))),
                ("stage", Some(text(&v.stage))),
                ("entry", Some(text(&v.entry))),
                ("name", v.name.as_deref().map(text)),
                ("outcome", Some(text(v.outcome.as_str()))),
                ("first_diff", v.first_diff.as_deref().map(text)),
                ("reason", v.reason.as_deref().map(text)),
                ("detail", v.detail.as_deref().map(text)),
                ("unchecked", Some(CValue::Arr(v.unchecked.iter().map(|k| text(k)).collect()))),
                ("later", v.later.as_deref().map(text)),
            ])
        };
        object([
            ("values", Some(CValue::Arr(self.values.iter().map(value).collect()))),
            ("until", self.until.as_deref().map(text)),
            ("unread", Some(CValue::Num(f64::from(self.unread)))),
        ])
    }

    /// The lines for people, right after the outcome.
    fn summary(&self, o: &mut String) {
        let of = |outcome: ReplayStatus| self.values.iter().filter(|v| v.outcome == outcome).count();
        let all = count(self.values.len(), "value", "values");
        let same = of(ReplayStatus::Identical);
        let _ = writeln!(
            o,
            "values      {same} of {all} calculated again from the points in the journal, with the same result"
        );
        let _ = writeln!(
            o,
            "            {} differ, {} not calculated again",
            of(ReplayStatus::Divergent),
            of(ReplayStatus::NotReplayable)
        );
        let _ = writeln!(o, "not checked names, uncertainty, decisions");
        let until = self.until.as_deref().unwrap_or("none");
        let _ = writeln!(
            o,
            "looked up to entry {until}, {} without a readable record",
            count(self.unread as usize, "step", "steps")
        );
        let mut all: Vec<_> = self.values.iter().collect();
        all.sort_by_key(|v| match v.outcome {
            ReplayStatus::Divergent => 0,
            ReplayStatus::Identical => 2,
            _ => 1,
        });
        list(
            o,
            all.iter().map(|v| {
                let name = v.name.as_deref().map(|n| format!(" named {:?}", safe(n))).unwrap_or_default();
                let field = v.first_diff.as_deref().map(|f| format!(", {}", safe(f))).unwrap_or_default();
                let why = v.reason.as_deref().map(|r| format!(" ({})", safe(r))).unwrap_or_default();
                let detail = v.detail.as_deref().map(|d| format!(": {}", safe(d))).unwrap_or_default();
                format!("{}: {}{name}{field}{why}{detail}", v.outcome.as_str(), safe(&v.element))
            }),
        );
    }
}

/// The MCP tool: `Ok` holds the canonical report, `Err` a canonical `{"error": {...}}` object.
pub fn invoke_mcp(opener: &dyn PackageOpener, tool: &str, params: &[u8]) -> Result<Vec<u8>, Vec<u8>> {
    if tool != MCP_TOOL {
        return Err(error_bytes("mcp.unknown_tool", None, "unknown tool"));
    }
    let mut p = ReplayParams::default();
    for (k, v) in crate::command::read_params(params)? {
        let CValue::Str(v) = v else {
            return Err(VerifyError::Params("every parameter is a string".to_string()).to_canonical_bytes());
        };
        match k.as_str() {
            "package" => p.package = v,
            "rep1_table" => p.rep1_table = Some(v),
            "memory_limit" => p.memory_limit = Some(v),
            "time_budget" => p.time_budget = Some(v),
            _ => return Err(VerifyError::Params("unknown parameter".to_string()).to_canonical_bytes()),
        }
    }
    // A server answers one call after the other, and what a package says can lead a client.
    let asked = options(&p).map_err(|e| e.to_canonical_bytes())?;
    let usual = Limits::default();
    if asked.memory_limit.is_some_and(|m| m > usual.memory_bytes)
        || asked.time_budget.zip(usual.wall_clock).is_some_and(|(asked, usual)| asked > usual)
    {
        let why = "a client can only lower the limits (1GiB and 120s); the person can raise them on the command line";
        return Err(VerifyError::Params(why.to_string()).to_canonical_bytes());
    }
    let report = replay_package(opener, p).map_err(|e| e.to_canonical_bytes())?;
    report.to_canonical_bytes().map_err(|e| VerifyError::Write(e.to_string()).to_canonical_bytes())
}

const USAGE: &str =
    "usage: fid-verify replay <package> [--rep1-table <file>] [--memory-limit <size>] [--time-budget <time>] [--kernel <file>] [--json]\n";
const HELP: &str = "\
Computes the results of a Result Package again from its points and compares them. Works offline. Does not check
signatures or the journal chain: `fid-verify <package> --replay` does all of it.

  --rep1-table <file>    other bounds for EQUIVALENT than the released ones. No effect yet: every algorithm counts
                         as exact, so a result is the same to the last bit or DIVERGENT
  --memory-limit <size>  most memory for the kernel, like 512MiB; default 1GiB, at most 4GiB
  --time-budget <time>   most time, like 90s or 500ms; default 120s. One large fit can take more than 10s. Opening
                         the package and planning count, but are not cut short
  --kernel <file>        a trial with this kernel, for a package that names values of a project. The project did not
                         name it, so the outcome is never IDENTICAL and never DIVERGENT, but NOT_REPLAYABLE
  --json                 print the whole report as JSON, or the error
  --                     what follows is the package, even if it begins with a hyphen

The kernel is a WebAssembly module that has the digest the package names. It is looked for in the package, in the
folder `kernels` beside this program and in the store of the user. On every system it runs in an interpreter inside
this program, which gives it no file, network, clock, random number or environment variable; the operating system
adds no protection. With a kernel from the package, agreement shows that the package agrees with itself,
not who made the kernel.

Beside the kernel this program needs memory for the records. A small file can hold very many: in the worst case
found, a package of 37 kB took 3.7 GB.

A package that is itself named `replay` is checked with: fid-verify ./replay

Exit code: 0 the same results; 4 other results; 8 not all could be computed again. 64 damaged or malformed file, 65
wrong arguments or a file that cannot be opened, 70 other error.
";

/// `fid-verify replay` with `args`, the words after it.
pub fn run(opener: &dyn PackageOpener, args: &[&str]) -> Output {
    let json = args.split(|a| *a == "--").next().unwrap_or_default().contains(&"--json");
    let failed = |e: &VerifyError| crate::cli::failure(e, json);
    if let ["--help" | "-h"] = args {
        return Output { code: 0, stdout: format!("{USAGE}\n{HELP}").into_bytes(), stderr: Vec::new() };
    }
    let (p, kernel) = match read_args(args) {
        Ok(p) => p,
        Err(why) => {
            let mut out = failed(&VerifyError::Params(why));
            if !json {
                out.stderr.extend_from_slice(USAGE.as_bytes());
            }
            return out;
        }
    };
    let report = match replay_with(opener, &p, kernel.as_deref()) {
        Ok(r) => r,
        Err(e) => return failed(&e),
    };
    let stdout = match json {
        false => report.summary().into_bytes(),
        true => match report.to_canonical_bytes() {
            Ok(b) => [&b[..], b"\n"].concat(),
            Err(e) => return failed(&VerifyError::Write(e.to_string())),
        },
    };
    Output { code: report.exit_code, stdout, stderr: Vec::new() }
}

/// The parameters, and the file of `--kernel`.
fn read_args(args: &[&str]) -> Result<(ReplayParams, Option<String>), String> {
    let mut p = ReplayParams::default();
    let mut package = None;
    let mut kernel = None;
    let (mut json, mut only_names) = (false, false);
    let mut it = args.iter().copied();
    while let Some(a) = it.next() {
        let slot = match a {
            _ if only_names || !a.starts_with('-') => {
                if package.replace(a).is_some() {
                    return Err("more than one package".to_string());
                }
                continue;
            }
            "--" => {
                only_names = true;
                continue;
            }
            "--json" if !std::mem::replace(&mut json, true) => continue,
            "--json" => return Err("--json is there twice".to_string()),
            "--rep1-table" => &mut p.rep1_table,
            "--memory-limit" => &mut p.memory_limit,
            "--time-budget" => &mut p.time_budget,
            "--kernel" => &mut kernel,
            _ => return Err(format!("unknown option {a}")),
        };
        match it.next() {
            Some(v) if !v.starts_with('-') => {
                if slot.replace(v.to_string()).is_some() {
                    return Err(format!("{a} is there twice"));
                }
            }
            _ => return Err(format!("{a} needs a value")),
        }
    }
    p.package = package.ok_or("no package given")?.to_string();
    Ok((p, kernel))
}
