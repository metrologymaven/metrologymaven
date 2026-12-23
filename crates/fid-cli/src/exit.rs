//! The exit-code table (spec node AUTO.CLI.OUT, REQ-AUTO.CLI.OUT-002 and -003).
//!
//! [`ExitCode`] is the single definition: [`ExitCode::from_envelope`] maps outcomes to
//! codes, `fid --help` prints it, and `docs/cli/exit-codes.md` is generated from it by
//! [`exit_codes_markdown`] (a test fails when the checked-in page drifts).

use fid_canon::CValue;
use fid_surface::{Envelope, ErrorCode, Outcome};

/// One documented process exit code per outcome class.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[repr(u8)]
pub enum ExitCode {
    /// `committed`, `computed` or `dry_run`.
    Success = 0,
    /// Internal error.
    Internal = 1,
    /// Usage error.
    Usage = 2,
    /// Refused by side-effect policy.
    PolicyRefused = 3,
    /// The command failed.
    Failed = 4,
    /// The command was cancelled.
    Cancelled = 5,
    /// `not_run` timeout.
    NotRun = 6,
    /// `no_reply` timeout.
    NoReply = 7,
    /// A request was filed for a human.
    RequestFiled = 8,
    /// A replay found a difference.
    ReplayDiffers = 9,
    /// A replay could not check everything.
    ReplayIncomplete = 10,
}

impl ExitCode {
    /// Every exit code, in numeric order.
    pub const ALL: [ExitCode; 11] = [
        ExitCode::Success,
        ExitCode::Internal,
        ExitCode::Usage,
        ExitCode::PolicyRefused,
        ExitCode::Failed,
        ExitCode::Cancelled,
        ExitCode::NotRun,
        ExitCode::NoReply,
        ExitCode::RequestFiled,
        ExitCode::ReplayDiffers,
        ExitCode::ReplayIncomplete,
    ];

    /// The numeric process exit status.
    pub fn code(self) -> u8 {
        self as u8
    }

    /// Stable short name.
    pub fn name(self) -> &'static str {
        match self {
            ExitCode::Success => "success",
            ExitCode::Internal => "internal_error",
            ExitCode::Usage => "usage_error",
            ExitCode::PolicyRefused => "policy_refused",
            ExitCode::Failed => "failed",
            ExitCode::Cancelled => "cancelled",
            ExitCode::NotRun => "not_run",
            ExitCode::NoReply => "no_reply",
            ExitCode::RequestFiled => "request_filed",
            ExitCode::ReplayDiffers => "replay_differs",
            ExitCode::ReplayIncomplete => "replay_incomplete",
        }
    }

    /// One-line meaning, used by `--help` and the generated reference page.
    pub fn meaning(self) -> &'static str {
        match self {
            ExitCode::Success => "The command committed, computed or completed a dry run (outcome `committed`, `computed` or `dry_run`); a program run or batch also succeeded.",
            ExitCode::Internal => "Internal error: outcome `failed` with `internal_error`, an envelope that could not be encoded or written, or an outcome the CLI cannot end on (`accepted` or unknown).",
            ExitCode::Usage => "Usage error: the invocation was malformed (`usage_error`, `dry_run_unsupported`). Nothing ran.",
            ExitCode::PolicyRefused => "Refused by side-effect policy (`policy_refused`, `raw_path_refused`), including motion, signing and the settings of the administrator, which the CLI refuses. Nothing ran.",
            ExitCode::Failed => "The command failed with any other error code, or a program run or an entry of a batch did not succeed.",
            ExitCode::Cancelled => "The command, or the program run it started, was cancelled (outcome `cancelled`, or `failed` with `cancelled`).",
            ExitCode::NotRun => "Timeout with outcome `not_run`: the command did not start.",
            ExitCode::NoReply => "Timeout with outcome `no_reply`: the command may or may not have run; check the journal.",
            ExitCode::RequestFiled => "A request was filed for somebody to decide (outcome `request_filed`); the command has not run yet.",
            ExitCode::ReplayDiffers => "`journal.replay_exact` or `journal.replay_verify` found an entry that comes out different, or a journal that does not end with the trusted head.",
            ExitCode::ReplayIncomplete => "`journal.replay_exact` or `journal.replay_verify` found no difference, but could not check every entry. This is not a success.",
        }
    }

    /// Maps a final envelope to its exit code (REQ-AUTO.CLI.OUT-002).
    pub fn from_envelope(env: &Envelope) -> ExitCode {
        match &env.outcome {
            Outcome::Computed if REPLAYS.contains(&env.command_id.as_str()) => {
                ExitCode::from_replay(env.result.as_ref())
            }
            Outcome::Committed => ran(env),
            Outcome::Computed | Outcome::DryRun => ExitCode::Success,
            Outcome::RequestFiled => ExitCode::RequestFiled,
            Outcome::Cancelled => ExitCode::Cancelled,
            Outcome::NotRun => ExitCode::NotRun,
            Outcome::NoReply => ExitCode::NoReply,
            Outcome::Failed => match env.error.as_ref().map(|e| &e.code) {
                Some(ErrorCode::PolicyRefused | ErrorCode::RawPathRefused) => ExitCode::PolicyRefused,
                Some(ErrorCode::UsageError | ErrorCode::DryRunUnsupported) => ExitCode::Usage,
                Some(ErrorCode::Cancelled) => ExitCode::Cancelled,
                // FLOW.DEADEND.CHECK-005 assigns status 1 to a failed catalogue check.
                Some(ErrorCode::ValidationError) if env.command_id == "accept.check_fixes@1" => ExitCode::Internal,
                Some(ErrorCode::InternalError) | None => ExitCode::Internal,
                Some(_) => ExitCode::Failed,
            },
            Outcome::Accepted | Outcome::Unknown(_) => ExitCode::Internal,
        }
    }
}

/// The commands whose answer is a replay report.
const REPLAYS: [&str; 2] = ["journal.replay_exact@1", "journal.replay_verify@1"];

impl ExitCode {
    /// The code for a replay report. Success needs every word of it: a report that this program does
    /// not understand is no success.
    fn from_replay(report: Option<&CValue>) -> ExitCode {
        let field = |key: &str| match report {
            Some(CValue::Obj(o)) => o.get(key),
            _ => None,
        };
        let is = |key: &str, value: &str| matches!(field(key), Some(CValue::Str(s)) if s == value);
        if is("aggregate", "DIVERGENT") || is("trusted_head", "other") || is("signature", "invalid") {
            ExitCode::ReplayDiffers
        } else if field("cancelled") == Some(&CValue::Bool(true)) {
            ExitCode::Cancelled
        } else if is("aggregate", "IDENTICAL") {
            ExitCode::Success
        } else {
            ExitCode::ReplayIncomplete
        }
    }
}

/// The code of a committed call. A program run commits whatever its outcome is (decision D-081), so
/// the run's or the batch's own outcome decides: only `succeeded` everywhere is a success.
fn ran(env: &Envelope) -> ExitCode {
    let field = |v: &CValue, k: &str| match v {
        CValue::Obj(o) => o.get(k).cloned(),
        _ => None,
    };
    let result = env.result.as_ref();
    let states: Vec<Option<CValue>> = match env.command_id.as_str() {
        "program.run@1" => vec![result.and_then(|r| field(r, "outcome"))],
        "program.run_batch@1" | "program.resume_batch@1" => match result.and_then(|r| field(r, "runs")) {
            Some(CValue::Arr(runs)) => runs.iter().map(|r| field(r, "state")).collect(),
            _ => vec![None],
        },
        _ => return ExitCode::Success,
    };
    let is = |s: &Option<CValue>, name: &str| matches!(s, Some(CValue::Str(t)) if t == name);
    if states.iter().all(|s| is(s, "succeeded")) {
        ExitCode::Success
    } else if states.iter().any(|s| is(s, "cancelled")) && !states.iter().any(|s| is(s, "failed")) {
        ExitCode::Cancelled
    } else {
        ExitCode::Failed
    }
}

impl From<ExitCode> for std::process::ExitCode {
    fn from(c: ExitCode) -> Self {
        std::process::ExitCode::from(c.code())
    }
}

/// Path of the generated reference page, relative to the repository root.
pub const EXIT_CODES_DOC: &str = "docs/cli/exit-codes.md";

/// The content of `docs/cli/exit-codes.md`, generated from [`ExitCode::ALL`].
pub fn exit_codes_markdown() -> String {
    let mut s = String::new();
    s.push_str("<!-- Generated from crates/fid-cli/src/exit.rs (spec node AUTO.CLI.OUT). Do not edit by hand. -->\n");
    s.push_str("<!-- Regenerate: FID_BLESS=1 cargo test -p fid-cli --test out -->\n\n");
    s.push_str("# `fid` exit codes\n\n");
    s.push_str("Every `fid` command exits with exactly one of these codes, so scripts and CI can branch on the\n");
    s.push_str("outcome without parsing text. With `--json`, stdout holds exactly one result envelope\n");
    s.push_str("(`schema/envelope-v1.json`) and everything else goes to stderr.\n\n");
    s.push_str(
        "`fid doctor` is the exception (decision D-084): it prints its report instead of an envelope and exits\n",
    );
    s.push_str("with the outcome of the check. `fid doctor --help` lists its codes.\n\n");
    s.push_str("| Code | Name | Meaning |\n|---:|---|---|\n");
    for c in ExitCode::ALL {
        s.push_str(&format!("| {} | `{}` | {} |\n", c.code(), c.name(), c.meaning()));
    }
    s
}
