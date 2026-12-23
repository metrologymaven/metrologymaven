//! `verify.package@1`: every check of a Result Package in one run (spec node `TRUST.VERIFY.CLI`).
//!
//! The package is opened once and its manifest parsed once. Every member a check reads is
//! compared with the digest in that manifest, so a file that changes meanwhile cannot show
//! different contents to different checks.

use crate::report::{
    compose, Checks, Mode, Options, Replay, ReplayRun, VerificationReport, EXIT_INTERNAL, EXIT_MALFORMED, EXIT_USAGE,
};
use fid_canon::{to_canonical_bytes, CValue};
use fid_chain::links::{self, ChainReport, CheckChainError};
use fid_pkg::reader::{inspect_reader, PackageOpener, PackageReader, PackageSource, ReadError};
use fid_registry::{fid_command, fid_commands, FidSchema};
use fid_sign_core::troot::{self, CheckError, SignatureReport, TrustFiles};
use fid_vreplay::compare::Rep1;
use fid_vreplay::select::SelectError;
use std::collections::BTreeMap;
use std::fmt;

/// Command ID.
pub const COMMAND_ID: &str = "verify.package@1";
/// MCP tool name.
pub const MCP_TOOL: &str = "verify_package";
/// Longest handle, in bytes.
const MAX_HANDLE_BYTES: usize = 4096;
/// Largest MCP parameter payload, in bytes.
const MAX_PARAMS_BYTES: usize = 32 * 1024;
/// Most characters of an error message, before escaping.
const MAX_MESSAGE_CHARS: usize = 500;
/// Deepest MCP parameter nesting.
const MAX_PARAMS_DEPTH: usize = 4;

/// Parameters of `verify.package@1`.
#[derive(FidSchema, Debug, Clone, Default, PartialEq, Eq)]
pub struct VerifyParams {
    #[fid(
        description = "Handle of the Result Package (a file path on the CLI, a host-issued handle on MCP).",
        min_length = 1,
        max_length = 4096
    )]
    pub package: String,
    #[fid(
        description = "Handle of the trust-root file (trusted keys). Without it no signature is trusted, so the verdict cannot be PASS.",
        min_length = 1,
        max_length = 4096
    )]
    pub trust_root: Option<String>,
    #[fid(description = "Handle of the revocation file, if any.", min_length = 1, max_length = 4096)]
    pub revoked: Option<String>,
    #[fid(
        description = "Handle of a keyring of known but untrusted keys, so their valid signatures report VALID_UNTRUSTED.",
        min_length = 1,
        max_length = 4096
    )]
    pub keys: Option<String>,
    #[fid(
        description = "Reference time supplied by the caller (RFC 3339 UTC; the command never reads a clock). A key whose not_after is before it gets the note key_validity_ended_as_of.",
        min_length = 20,
        max_length = 30
    )]
    pub as_of: Option<String>,
    #[fid(description = "Whether to compute the results again from the points. Default false.")]
    pub replay: Option<bool>,
    #[fid(description = "Whether to skip the sections after the first one that fails. Default false.")]
    pub fail_fast: Option<bool>,
}

/// Why there is no report.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VerifyError {
    /// `params.invalid`: the request itself is wrong.
    Params(String),
    /// A file named in the request cannot be opened, or a trust file not read; which, and why.
    Open(String),
    /// The package cannot be read.
    Package(ReadError),
    /// The signature check, or reading the trust files, failed.
    Signatures(CheckError),
    /// The chain check failed.
    Chain(CheckChainError),
    /// The replay needs a file of the package that is damaged or malformed.
    Replay(SelectError),
    /// `rep1.malformed`: the REP-1 table cannot be used.
    Table(String),
    /// There is a report, but it cannot be written.
    Write(String),
}

impl VerifyError {
    /// Stable machine-readable code.
    pub fn code(&self) -> &str {
        match self {
            VerifyError::Params(_) => "params.invalid",
            VerifyError::Open(_) => "pkg.io",
            VerifyError::Package(e) => e.code(),
            VerifyError::Signatures(e) => e.code(),
            VerifyError::Chain(e) => e.code(),
            VerifyError::Replay(e) => e.code(),
            VerifyError::Table(_) => "rep1.malformed",
            VerifyError::Write(_) => "report.io",
        }
    }

    /// Stable reason, where the code has one.
    pub fn reason(&self) -> Option<&str> {
        match self {
            VerifyError::Params(_) => None,
            VerifyError::Open(_) => Some("open"),
            VerifyError::Package(e) => Some(e.reason()),
            VerifyError::Signatures(e) => e.reason(),
            VerifyError::Chain(e) => e.reason(),
            VerifyError::Replay(e) if e.code() == "pkg.io" => Some("io"),
            VerifyError::Replay(e) => e.reason(),
            VerifyError::Table(_) => None,
            VerifyError::Write(_) => Some("io"),
        }
    }

    /// The exit code: 65 when the request is wrong or names a file that cannot be opened or (a
    /// trust file) read, 70 when reading the opened package or writing the report fails, 64 for every fault of the contents.
    pub fn exit_code(&self) -> u8 {
        match self {
            VerifyError::Params(_)
            | VerifyError::Open(_)
            | VerifyError::Signatures(CheckError::Params(_))
            | VerifyError::Chain(CheckChainError::Params(_)) => EXIT_USAGE,
            _ if self.reason() == Some("io") => EXIT_INTERNAL,
            _ => EXIT_MALFORMED,
        }
    }

    /// The message as printable ASCII: it can hold names from the package or the arguments.
    pub fn message(&self) -> String {
        let all = self.to_string();
        let mut out = String::new();
        for c in all.chars().take(MAX_MESSAGE_CHARS) {
            if matches!(c, ' '..='~') {
                out.push(c);
            } else {
                out.extend(c.escape_default());
            }
        }
        if all.chars().nth(MAX_MESSAGE_CHARS).is_some() {
            out.push_str("...");
        }
        out
    }

    /// Canonical `{"error": {...}}`.
    pub fn to_canonical_bytes(&self) -> Vec<u8> {
        error_bytes(self.code(), self.reason(), &self.message())
    }
}

impl fmt::Display for VerifyError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            VerifyError::Params(m) => write!(f, "params.invalid: {m}"),
            VerifyError::Open(m) => write!(f, "pkg.io (open): {m}"),
            VerifyError::Package(e) => write!(f, "{e}"),
            VerifyError::Signatures(e) => write!(f, "{e}"),
            VerifyError::Chain(e) => write!(f, "{e}"),
            VerifyError::Replay(e) => write!(f, "{e}"),
            VerifyError::Table(m) => write!(f, "{m}"),
            VerifyError::Write(m) => write!(f, "report.io (io): cannot write the report: {m}"),
        }
    }
}

impl std::error::Error for VerifyError {}

pub(crate) fn error_bytes(code: &str, reason: Option<&str>, message: &str) -> Vec<u8> {
    let text = |s: &str| CValue::Str(s.to_string());
    let mut e = BTreeMap::from([("code".to_string(), text(code)), ("message".to_string(), text(message))]);
    if let Some(r) = reason {
        e.insert("reason".to_string(), text(r));
    }
    // Only strings: canonicalisation cannot fail.
    to_canonical_bytes(&CValue::Obj(BTreeMap::from([("error".to_string(), CValue::Obj(e))]))).unwrap_or_default()
}

/// The checks of one opened package.
struct PackageChecks<'a> {
    reader: PackageReader<Box<dyn PackageSource>>,
    trust: &'a TrustFiles,
}

impl Checks for PackageChecks<'_> {
    type Error = VerifyError;

    fn signatures(&mut self) -> Result<SignatureReport, VerifyError> {
        troot::check_reader(&mut self.reader, &self.trust.inputs()).map_err(VerifyError::Signatures)
    }

    fn chain(&mut self) -> Result<ChainReport, VerifyError> {
        links::check_reader(&mut self.reader, Some(&self.trust.inputs())).map_err(VerifyError::Chain)
    }

    /// With the released REP-1 table and the limits of `verify.replay@1`.
    fn replay(&mut self) -> Result<Replay, VerifyError> {
        if crate::replay::names_values(&mut self.reader) {
            let why =
                "values_apart (the package names values of a project: `fid-verify replay` says what is found of each)";
            return Ok(Replay::Failed(why.to_string()));
        }
        let rep1 = Rep1::embedded().map_err(|e| VerifyError::Table(e.to_string()))?;
        match crate::replay::replay_reader(&mut self.reader, &rep1, &fid_vreplay::run::Options::default()) {
            Ok(r) => Ok(Replay::Done(ReplayRun { package: r.package, kernel: r.kernel })),
            Err(e) if e.code() == "pkg.io" => Err(VerifyError::Replay(e)),
            // One malformed record must not hide what the signatures and the chain are like.
            Err(e) => Ok(Replay::Failed(match e.reason() {
                Some(reason) => format!("{} ({reason})", e.code()),
                None => e.code().to_string(),
            })),
        }
    }
}

fn check_handle(handle: &str) -> Result<(), VerifyError> {
    match handle.len() {
        1..=MAX_HANDLE_BYTES => Ok(()),
        _ => Err(VerifyError::Params("the package handle must be 1 to 4096 bytes".to_string())),
    }
}

pub(crate) fn open_package(
    ctx: &dyn PackageOpener,
    handle: &str,
) -> Result<PackageReader<Box<dyn PackageSource>>, VerifyError> {
    check_handle(handle)?;
    // Some systems open a folder like a file and fail at the first read.
    ctx.open_package(handle).and_then(PackageReader::open).map_err(|e| match e {
        ReadError::Io(m) => VerifyError::Open(format!("package: {m}")),
        e => VerifyError::Package(e),
    })
}

/// An error of reading the trust files; one that cannot be opened is a fault of the request.
fn trust_error(e: CheckError) -> VerifyError {
    match e {
        CheckError::Trust(t) if t.reason == "io" => VerifyError::Open(t.detail),
        e => VerifyError::Signatures(e),
    }
}

#[fid_command(
    id = "verify.package",
    major = 1,
    title = "Verify package",
    description = "Runs every check of a Result Package (files against the manifest, signatures against offline trust files, journal chain with checkpoints and result links, and on request the replay of the results) and returns one report with a verdict (PASS, FAIL or ERROR), an exit code and the known limitations of the run. Works offline and never reads a clock.",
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
    lifecycle(state = "active", since = "2026-12-14"),
    web = Unavailable,
    web_note = "Packages and trust files are opened from the local file system, which the web build cannot reach.",
)]
pub fn verify_package(ctx: &dyn PackageOpener, params: VerifyParams) -> Result<VerificationReport, VerifyError> {
    check_handle(&params.package)?;
    let trust = TrustFiles::load(
        ctx,
        params.trust_root.as_deref(),
        params.revoked.as_deref(),
        params.keys.as_deref(),
        params.as_of.as_deref(),
    )
    .map_err(trust_error)?;
    let mut reader = open_package(ctx, &params.package)?;
    let package = inspect_reader(&mut reader);
    let intact = package.all_ok();
    let mode = if params.fail_fast == Some(true) { Mode::FailFast } else { Mode::Full };
    let options = Options { mode, replay: params.replay == Some(true) };
    let mut checks = PackageChecks { reader, trust: &trust };
    match compose(package.clone(), options, &mut checks) {
        // A check that needs a damaged file fails as a whole. The inventory says which file it
        // is, so report that; this mode runs no check on a damaged package.
        Err(_) if !intact => compose(package, Options { mode: Mode::FailFast, ..options }, &mut checks),
        done => done,
    }
}

fid_commands![verify_package];

/// The parameters of a tool, or the error.
pub(crate) fn read_params(params: &[u8]) -> Result<BTreeMap<String, CValue>, Vec<u8>> {
    let bad = |m: &str| VerifyError::Params(m.to_string()).to_canonical_bytes();
    if params.len() > MAX_PARAMS_BYTES {
        return Err(bad("parameters too large"));
    }
    match fid_canon::parse_with_limits(params, MAX_PARAMS_BYTES, MAX_PARAMS_DEPTH) {
        Ok(CValue::Obj(o)) => Ok(o),
        Ok(_) => Err(bad("parameters must be an object")),
        Err(e) => Err(bad(&format!("parameters are not JSON: {}", e.code()))),
    }
}

/// The MCP tool: `Ok` holds the canonical report (equal to the `--json` output of the program
/// without its newline), `Err` a canonical `{"error": {...}}` object.
pub fn invoke_mcp(opener: &dyn PackageOpener, tool: &str, params: &[u8]) -> Result<Vec<u8>, Vec<u8>> {
    if tool != MCP_TOOL {
        return Err(error_bytes("mcp.unknown_tool", None, "unknown tool"));
    }
    let bad = |m: &str| VerifyError::Params(m.to_string()).to_canonical_bytes();
    let mut p = VerifyParams::default();
    for (k, v) in read_params(params)? {
        let slot = match (k.as_str(), v) {
            ("replay", CValue::Bool(b)) => {
                p.replay = Some(b);
                continue;
            }
            ("fail_fast", CValue::Bool(b)) => {
                p.fail_fast = Some(b);
                continue;
            }
            ("package", CValue::Str(s)) => {
                p.package = s;
                continue;
            }
            ("trust_root", CValue::Str(s)) => (&mut p.trust_root, s),
            ("revoked", CValue::Str(s)) => (&mut p.revoked, s),
            ("keys", CValue::Str(s)) => (&mut p.keys, s),
            ("as_of", CValue::Str(s)) => (&mut p.as_of, s),
            _ => return Err(bad("unknown parameter, or one of the wrong type")),
        };
        *slot.0 = Some(slot.1);
    }
    let report = verify_package(opener, p).map_err(|e| e.to_canonical_bytes())?;
    report.to_canonical_bytes().map_err(|e| VerifyError::Write(e.to_string()).to_canonical_bytes())
}
