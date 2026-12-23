//! The doctor commands (spec node `PLAT.DOCTOR.CMD`): [`run_check`] (`doctor.run_check@1`: probe,
//! assess, redact) and [`show_report`] (`doctor.show_report@1`: render a report somebody else
//! made), and [`cli`], the `fid doctor` command line over both.
//!
//! `fid doctor` answers in its own process without opening a session: a diagnosis has to work when
//! the rest of the program does not. The bus handlers of the two commands call the same
//! functions, so an agent and a person get the same report. The definitions are in
//! `fid-registry-build` (`doctor.json`), below this crate.
//!
//! Decision D-084: `fid doctor` prints the report itself, not a result envelope, and exits with
//! the outcome of the check ([`DoctorReport::exit_code`]); 64 is a usage error or a report that
//! cannot be read, 70 an internal error. Both commands write no file and make no network request.

use crate::install_check;
use crate::lookup::{assess_installed, Assessment};
use crate::probe::{probe_all_waiting, Env, EnvSnapshot, RealEnv, DISPLAY_DEADLINE};
use crate::report::{DoctorReport, Identity, InstallSection, Redactor, ReportError, MAX_REPORT_BYTES};
use fid_platform_core::hw_profile::{self, HwProfiles};
use fid_platform_core::matrix::{self, Matrix, Phase};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// Phase of this build (a build-time constant; `PLAT.MATRIX.FILE` applies tiers from it on).
pub const PHASE: Phase = Phase::P1a;
/// Deadline of the probes, which run side by side. Only the display has longer, up to the 8 s overall
/// deadline of REQ-PLAT.DOCTOR.CMD-005 ([`DISPLAY_DEADLINE`]).
pub const PROBE_DEADLINE: Duration = Duration::from_secs(2);
/// Exit code of a usage error and of a report that cannot be read.
pub const EXIT_USAGE: u8 = 64;
/// Exit code of an internal error.
pub const EXIT_INTERNAL: u8 = 70;
/// Largest installed data file read.
const MAX_DATA_BYTES: u64 = 1 << 20;

const HELP: &str = "\
fid doctor: checks whether this computer can run Metrology Maven

USAGE:
    fid doctor [run-check] [--check-install] [--json] [--include-identifying]
    fid doctor show-report <file | -> [--json]

    run-check      look at the operating system, processor, memory, storage, display and graphics,
                   and compare them with the support matrix and hardware profiles of this version
    show-report    print a report that somebody else saved with --json

OPTIONS:
    --check-install          also compare every installed file with the list the release shipped
    --json                   print the report as one JSON document
    --include-identifying    keep the user name, computer name and folders in the report
    --help                   print this help

EXIT CODES (run-check):
    0  meets the recommended profile      3  platform not supported
    1  meets the minimum profile          4  could not be determined
    2  below the minimum profile          5  installed files are missing or changed
    64 usage error                        70 internal error

This looks at the computer and at no project. Opening a project checks how its entries are linked, and
the contents only of the entries that its present state needs. `fid journal verify-chain --project <handle>`
checks everything: run it before a report goes to a customer, and after a disk or a copy has failed.

Nothing is written and nothing is sent anywhere.
";

/// The install a check runs for.
#[derive(Debug, Clone)]
pub struct Install {
    /// The install root: the folder that holds `bin/` and `platform/`.
    pub root: PathBuf,
    /// Version of the program, stated in the report.
    pub version: String,
}

impl Install {
    /// The install the running program belongs to: the parent of the folder that holds it, links
    /// resolved.
    pub fn of_this_program(version: &str) -> Result<Install, ReportError> {
        let exe = std::env::current_exe().and_then(|p| p.canonicalize());
        let root = exe.ok().and_then(|p| p.parent().and_then(Path::parent).map(Path::to_path_buf));
        let root = root.ok_or_else(|| ReportError::InvalidInstallDir { detail: "unknown program path".to_string() })?;
        Ok(Install { root, version: version.to_string() })
    }

    fn data(&self, name: &str) -> PathBuf {
        self.root.join("platform").join(name)
    }

    /// The probes of this machine, for this install.
    pub fn real_env(&self) -> RealEnv {
        RealEnv {
            install_dir: Some(self.root.clone()),
            data_dir: std::env::home_dir().filter(|d| d.is_dir()),
            gpu_policy_path: Some(self.data("gpu-policy.toml")),
            gpu_known_bad_path: Some(self.data("gpu-known-bad.toml")),
        }
    }

    fn matrix(&self) -> Result<Matrix, String> {
        read_data(&self.data("support-matrix.toml"), "support-matrix.toml")
            .and_then(|b| matrix::parse(&b).map_err(|e| format!("support-matrix.toml: {e}")))
    }

    fn profiles(&self) -> Option<HwProfiles> {
        read_data(&self.data("hw-profiles.toml"), "hw-profiles.toml").ok().and_then(|b| hw_profile::parse(&b).ok())
    }

    /// Assesses a snapshot against the installed files. A missing or invalid file makes the
    /// verdicts it feeds indeterminate, with the reason (REQ-PLAT.DOCTOR.CMD-008).
    pub fn assess(&self, snapshot: &EnvSnapshot) -> Assessment {
        let matrix = self.matrix();
        assess_installed(snapshot, matrix.as_ref().map_err(String::as_str), self.profiles().as_ref(), PHASE)
    }
}

fn read_data(path: &Path, name: &str) -> Result<Vec<u8>, String> {
    let io = |e: std::io::Error| format!("{name}: {}", e.kind());
    let mut out = Vec::new();
    std::fs::File::open(path).map_err(io)?.take(MAX_DATA_BYTES + 1).read_to_end(&mut out).map_err(io)?;
    if out.len() as u64 > MAX_DATA_BYTES {
        return Err(format!("{name}: larger than {MAX_DATA_BYTES} bytes"));
    }
    Ok(out)
}

/// The identity to redact ([`Identity::from_os`]); without one the redaction fails closed.
pub fn identity() -> Result<Identity, ReportError> {
    Identity::from_os()
}

/// What [`run_check`] is asked to do.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Options {
    /// Leave the report unredacted (command line only).
    pub include_identifying: bool,
    /// Compare the installed files with the install manifest, after the probes and outside their
    /// deadline.
    pub check_install: bool,
}

/// `doctor.run_check@1`: probes `env`, assesses it for `install` and returns the report, redacted
/// unless `include_identifying` is set. `identity` is asked for only when it redacts.
pub fn run_check<E: Env>(
    env: E,
    install: &Install,
    options: Options,
    identity: impl FnOnce() -> Result<Identity, ReportError>,
) -> Result<DoctorReport, ReportError> {
    run_check_waiting(env, install, options, identity, &mut || {})
}

/// [`run_check`]; `waiting` is called once if only the display is still missing after
/// [`PROBE_DEADLINE`].
pub fn run_check_waiting<E: Env>(
    env: E,
    install: &Install,
    options: Options,
    identity: impl FnOnce() -> Result<Identity, ReportError>,
    waiting: &mut dyn FnMut(),
) -> Result<DoctorReport, ReportError> {
    let snapshot = probe_all_waiting(env, PROBE_DEADLINE, DISPLAY_DEADLINE, waiting);
    let assessment = install.assess(&snapshot);
    let mut report = DoctorReport::new(&install.version, PHASE, snapshot, assessment)?;
    if options.check_install {
        report = report.with_install(install_check::check(&install.root));
    }
    if options.include_identifying {
        return Ok(report);
    }
    report.redact(&Redactor::new(&identity()?, &install.root.to_string_lossy())?)
}

/// `doctor.show_report@1`: reads a report document.
pub fn show_report(bytes: &[u8]) -> Result<DoctorReport, ReportError> {
    DoctorReport::parse(bytes)
}

/// Whether `args` (without the program name) is a command line [`cli`] answers. The other verbs of
/// the domain belong to the registry's own command line.
pub fn is_cli(args: &[String]) -> bool {
    let verb = args.get(1).map(String::as_str);
    args.first().is_some_and(|a| a == "doctor")
        && verb.is_none_or(|v| v.starts_with('-') || v == "run-check" || v == "show-report")
}

/// Whether a command line that [`cli`] answers checks this computer, and does not print help or a report
/// that somebody else made.
pub fn is_check(args: &[String]) -> bool {
    !args.iter().any(|a| ["--help", "-h", "show-report"].contains(&a.as_str()))
}

/// `fid doctor ...`: `args` without the program name. Returns the exit code.
pub fn cli(
    args: &[String],
    install: &Install,
    stdin: &mut dyn Read,
    stdout: &mut dyn Write,
    stderr: &mut dyn Write,
) -> u8 {
    cli_with(args, install, install.real_env(), identity, stdin, stdout, stderr)
}

/// [`cli`] over a given environment and identity.
pub fn cli_with<E: Env>(
    args: &[String],
    install: &Install,
    env: E,
    identity: impl FnOnce() -> Result<Identity, ReportError>,
    stdin: &mut dyn Read,
    stdout: &mut dyn Write,
    stderr: &mut dyn Write,
) -> u8 {
    let (mut json, mut options, mut names) = (false, Options::default(), Vec::new());
    for a in args.iter().skip(1) {
        match a.as_str() {
            "--json" => json = true,
            "--include-identifying" => options.include_identifying = true,
            "--check-install" => options.check_install = true,
            "--help" | "-h" => return print(stdout, HELP.as_bytes(), 0),
            s if s.starts_with('-') && s != "-" => return usage(stderr, &format!("unknown option {s:?}")),
            s => names.push(s),
        }
    }
    let internal = |e: ReportError| match e {
        // Common in containers and services, so say what helps.
        ReportError::IdentityUnavailable { item } => (
            format!(
                "{e}: the report leaves out names and folders of this computer, and could not find out the {item} to \
                 leave out; set USER and HOME (on Windows USERNAME and USERPROFILE), or keep everything in with \
                 --include-identifying"
            ),
            EXIT_INTERNAL,
        ),
        e => (e.to_string(), EXIT_INTERNAL),
    };
    let (report, checked) = match names.as_slice() {
        [] | ["run-check"] => {
            let mut waiting = || {
                if !json {
                    let _ = writeln!(stderr, "still looking for the screen; this can take a few seconds");
                }
            };
            (run_check_waiting(env, install, options, identity, &mut waiting).map_err(internal), true)
        }
        ["show-report", source] if options == Options::default() => {
            let read = read_report(source, stdin).and_then(|b| show_report(&b).map_err(|e| e.to_string()));
            (read.map_err(|e| (e, EXIT_USAGE)), false)
        }
        ["show-report"] => return usage(stderr, "show-report needs a file, or - for standard input"),
        _ => return usage(stderr, "too many or unknown arguments"),
    };
    let text = |r: &DoctorReport| if json { r.to_json() } else { r.to_text().map(String::into_bytes) };
    match report.and_then(|r| text(&r).map(|t| (r, t)).map_err(internal)) {
        Ok((r, text)) => {
            // The exit code stays that of the computer (HOSTCHK.INSTALL AC-3), so say it here: a
            // check that could not be made must not look like one that passed.
            if let Some(InstallSection::Unknown { reason, detail }) = &r.install {
                if checked {
                    let _ = writeln!(stderr, "warning: the install was not checked ({}): {detail}", reason.as_str());
                }
            }
            let outcome = u8::try_from(r.exit_code()).unwrap_or(EXIT_INTERNAL);
            print(stdout, &text, if checked { outcome } else { 0 })
        }
        Err((why, code)) => {
            let _ = writeln!(stderr, "error: {why}");
            code
        }
    }
}

fn print(stdout: &mut dyn Write, text: &[u8], code: u8) -> u8 {
    match stdout.write_all(text).and_then(|()| stdout.flush()) {
        Ok(()) => code,
        Err(_) => EXIT_INTERNAL,
    }
}

fn usage(stderr: &mut dyn Write, why: &str) -> u8 {
    let _ = writeln!(stderr, "error: {why}; see `fid doctor --help`");
    EXIT_USAGE
}

fn read_report(source: &str, stdin: &mut dyn Read) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    let cap = MAX_REPORT_BYTES as u64 + 1;
    let read = if source == "-" {
        stdin.take(cap).read_to_end(&mut out)
    } else {
        std::fs::File::open(source).and_then(|f| f.take(cap).read_to_end(&mut out))
    };
    read.map(|_| out).map_err(|e| format!("the report could not be read: {}", e.kind()))
}
