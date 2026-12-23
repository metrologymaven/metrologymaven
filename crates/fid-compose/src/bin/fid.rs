//! `fid`: the Metrology Maven command line.
//!
//! Built only as the bin target `fid` of `fid-compose` (REQ-AUTO.SURF.COMPOSE-015): the process
//! entry that may link both the CLI library and the bus lives in the composition root, never in a
//! `[surfaces]` crate.
//!
//! A registry command runs in this process on the project that `--project` or `FID_PROJECT` names
//! (`AUTO.CLI.TARGET.HEADLESS`). What needs no project is answered without one: help, the version
//! and the two diagnostics. `fid canon` exposes the canonical-JSON crate (CORE.JRN.CANON) so
//! people, agents and CI can hash journal-style JSON exactly the way the kernel will.
//! `fid kernel-call` answers one call of the kernel (D-090), so that a release can check which kernel
//! this very file has in it; it opens no project and is no registry command.
//! `fid ctrl status` / `fid ctrl ping` are control-channel diagnostics (AUTO.CTRL.CLIENT).
//! The registry-driven command surface (AUTO.SURF) replaces this hand-written parser later.
//! Exit codes and `--json` output follow AUTO.CLI.OUT (`fid_cli::ExitCode`, `fid_cli::Output`):
//! under `--json` every result, including usage and input errors, is one envelope on stdout.

use fid_canon::CValue;
use fid_cli::args::{Args, HandleReader};
use fid_cli::dispatch::{resolve_visible, Dispatch};
use fid_cli::gate::PreSend;
use fid_cli::target::{self, PROJECT_VARIABLE};
use fid_cli::tree::CliTree;
use fid_cli::{ExitCode as Fx, Output, ResolveOutcome, CLI_COMMAND_ID};
use fid_compose::{
    port_kind_for, replay_worker, workspace_params, workspace_tree_for, HostConnector, InProcessHost, REPLAY_WORKER,
};
use fid_surface::jobs::{InstantClock, SystemKeySource};
use fid_surface::roots::PrincipalKind;
use fid_surface::{Envelope, ErrorCode};
use std::collections::BTreeMap;
use std::io::{IsTerminal, Read, Write};
use std::process::ExitCode;
use std::time::Duration;

const CANON: &str = "canon.canonicalize@1";
const KERNEL_CALL: &str = "kernel-call";
/// Below the help of the command tree: it is no command of a project.
const RELEASE_CHECKS: &str = "
RELEASE CHECKS:
    kernel-call      answer one kernel call from standard input (fid kernel-call --help)
";

fn main() -> ExitCode {
    let mut args = Vec::new();
    for (n, arg) in std::env::args_os().skip(1).enumerate() {
        match arg.into_string() {
            Ok(arg) => args.push(arg),
            Err(arg) => {
                let message = format!("argument {} is no UTF-8 text: {}", n + 1, arg.to_string_lossy());
                if std::env::args_os().any(|a| a == "--json") {
                    return emit(true, &Envelope::failed(CLI_COMMAND_ID, ErrorCode::UsageError, &message, None));
                }
                eprintln!("error: {message}");
                return Fx::Usage.into();
            }
        }
    }
    if args.first().map(String::as_str) == Some("canon") {
        return canon(&args[1..]);
    }
    // The worker process of `journal.replay_verify@1`. No person or script calls it.
    if args == [REPLAY_WORKER] {
        return match replay_worker(std::io::stdin(), &mut std::io::stdout().lock()) {
            Ok(()) => ExitCode::SUCCESS,
            Err(_) => Fx::Failed.into(),
        };
    }
    if fid_doctor::cmd::is_cli(&args) {
        return doctor(&args);
    }
    if names_command(&args, fid_store::settings::SET_ADMIN_VALUE) {
        return by_hand(&args);
    }
    let help = args.iter().any(|a| a == "--help" || a == "-h");
    let nobody_asks = fid_compose::presence_provider(fid_compose::Platform::current()).is_none();
    if names_command(&args, fid_store::privacy::SET_TELEMETRY_CONSENT) && !help && nobody_asks {
        return own_consent(&args);
    }
    if args.first().map(String::as_str) == Some(KERNEL_CALL) {
        return kernel_call(&args[1..]);
    }
    // Its options are no commands, and an agent waits for its start, which the command tree would lengthen.
    if args.first().map(String::as_str) == Some("mcp") {
        return fid_compose::mcp::run(&args[1..]);
    }
    let full = match workspace_tree_for(&args) {
        Ok(t) => t,
        Err(e) => {
            eprintln!("error: the command tree could not be built: {e}");
            return Fx::Internal.into();
        }
    };
    let version = env!("CARGO_PKG_VERSION");
    // AUTO.CLI.DISPATCH visibility (D-035): hidden and removed majors, and root-configuration
    // commands, are absent. Nobody has confirmed anything yet, so the principal kind is `script`.
    let (outcome, tree) = resolve_visible(&full, PrincipalKind::Script, &args);
    match outcome {
        ResolveOutcome::Version => {
            println!("{}", tree.render_version(version));
            ExitCode::SUCCESS
        }
        ResolveOutcome::RootHelp { json: true } => match tree.help_json(version) {
            Ok(bytes) => {
                let mut stdout = std::io::stdout().lock();
                if stdout.write_all(&bytes).is_err() {
                    return Fx::Internal.into();
                }
                ExitCode::SUCCESS
            }
            Err(e) => {
                eprintln!("error: {e}");
                Fx::Internal.into()
            }
        },
        ResolveOutcome::RootHelp { json: false } => {
            print!("{}{RELEASE_CHECKS}", tree.render_root_help(version));
            ExitCode::SUCCESS
        }
        ResolveOutcome::DomainHelp { domain } => match tree.render_domain_help(&domain) {
            Some(text) => {
                print!("{text}");
                ExitCode::SUCCESS
            }
            None => {
                eprintln!("error: unknown domain `{domain}`");
                Fx::Usage.into()
            }
        },
        ResolveOutcome::CommandHelp { domain, verb, major } => {
            if let Some(cmd) = tree.find(&domain, &verb) {
                if let Some(maj) = cmd.major(major) {
                    let schema = workspace_params(&maj.command_id);
                    print!("{}", tree.render_command_help(cmd, maj, schema.as_ref()));
                    return ExitCode::SUCCESS;
                }
            }
            eprintln!("error: unknown command `{domain} {verb}`");
            Fx::Usage.into()
        }
        ResolveOutcome::HostSubcommand { name, rest } => match name.as_str() {
            "ctrl" => {
                let env = |k: &str| std::env::var(k).ok();
                let mut stdout = std::io::stdout().lock();
                let mut stderr = std::io::stderr().lock();
                fid_cli::ctrl::run(&rest, &env, &mut stdout, &mut stderr).into()
            }
            "mcp" => fid_compose::mcp::run(&rest),
            other => {
                eprintln!("error: unknown host subcommand `{other}`");
                Fx::Usage.into()
            }
        },
        ResolveOutcome::Invoke { .. } => invoke(&full, version, &args),
        ResolveOutcome::UsageError { message, json, .. } => {
            if json {
                emit(true, &Envelope::failed(CLI_COMMAND_ID, ErrorCode::UsageError, &message, None))
            } else {
                eprintln!("error: {message}");
                Fx::Usage.into()
            }
        }
    }
}

/// Whether the arguments begin with the path of the command `id` (`domain.some_verb@1`).
fn names_command(args: &[String], id: &str) -> bool {
    let id = id.split('@').next().unwrap_or(id).replace('_', "-");
    let verb = args.get(1).and_then(|a| a.split('@').next());
    matches!((args.first(), verb, id.split_once('.')), (Some(d), Some(v), Some((domain, name))) if d == domain && v == name)
}

/// `settings.set_admin_value@1` is hidden from everybody who has not confirmed, and changes nothing: an
/// administrator writes the file (D-112 rule 9). Whoever looks for it is told so and not "unknown command".
fn by_hand(args: &[String]) -> ExitCode {
    let after = args.iter().skip_while(|a| *a != "--key").nth(1).map(String::as_str);
    let key = after.or_else(|| args.iter().find_map(|a| a.strip_prefix("--key=")));
    let path = fid_store::settings::machine_config_dir().unwrap_or_default();
    let default = key.map_or(Some(true), |k| {
        fid_store::settings::is_valid_key(k).then(|| fid_compose::has_a_default_of_the_computer(k))?
    });
    let said = match default {
        Some(default) => fid_store::settings::by_hand(&path, key.unwrap_or("<setting>"), Some("<value>"), default),
        // A name that is none stops every command once it is in the file.
        None => format!("there is no setting {}; see fid settings list-values", key.unwrap_or_default().escape_debug()),
    };
    if args.iter().any(|a| a == "--help" || a == "-h") {
        println!("{said}");
        return ExitCode::SUCCESS;
    }
    let json = args.iter().any(|a| a == "--json");
    emit(json, &Envelope::failed(fid_store::settings::SET_ADMIN_VALUE, ErrorCode::PolicyRefused, &said, None))
}

/// `settings.set_telemetry_consent@1` is hidden from everybody who has not confirmed, like the one above. Whoever types it
/// is told why it does not run and not "unknown command".
fn own_consent(args: &[String]) -> ExitCode {
    let said = "a person gives this consent in their own name, and this version of fid cannot ask a person at the \
                command line yet; nothing was run and nothing is sent (fid settings show-privacy)";
    let json = args.iter().any(|a| a == "--json");
    emit(json, &Envelope::failed(fid_store::privacy::SET_TELEMETRY_CONSENT, ErrorCode::PolicyRefused, said, None))
}

/// `fid doctor` (PLAT.DOCTOR.CMD, D-084): answered here, before the command tree and the session,
/// so that it works when they do not.
fn doctor(args: &[String]) -> ExitCode {
    let mut stderr = std::io::stderr().lock();
    match fid_doctor::cmd::Install::of_this_program(env!("CARGO_PKG_VERSION")) {
        Ok(install) => {
            // Beside the report, which is about the computer and is passed on, and only with a check.
            if fid_doctor::cmd::is_check(args) {
                for finding in fid_compose::machine_settings_findings() {
                    let _ = writeln!(stderr, "warning: {finding}");
                }
            }
            let (mut stdin, mut stdout) = (std::io::stdin().lock(), std::io::stdout().lock());
            // The report is about the computer. The folders are no part of it, but keep a user from working too.
            if fid_doctor::cmd::is_check(args) {
                for trouble in fid_compose::folders::troubles() {
                    let _ = writeln!(stderr, "warning: {trouble}");
                }
            }
            fid_doctor::cmd::cli(args, &install, &mut stdin, &mut stdout, &mut stderr).into()
        }
        Err(e) => {
            let _ = writeln!(stderr, "error: {e}");
            fid_doctor::cmd::EXIT_INTERNAL.into()
        }
    }
}

/// The kernel of this program, as `fid-kernel-wasm` is the kernel alone: the same call, answer and exit
/// codes.
fn kernel_call(args: &[String]) -> ExitCode {
    match args {
        [] => {
            // A person who only typed the name is not left with a program that waits.
            if std::io::stdin().is_terminal() {
                eprintln!("error: a kernel call is read from standard input; see `fid kernel-call --help`");
                return Fx::Usage.into();
            }
            ExitCode::from(fid_kernel_wasm::shim::serve(std::io::stdin().lock(), std::io::stdout().lock()))
        }
        [a] if a == "--help" || a == "-h" => {
            let kernel = fid_kernel::identity().map_or_else(|e| e.to_string(), |i| i.to_string());
            println!(
                "\
fid kernel-call: answer one kernel call (a tool for release checks)

USAGE:
    fid kernel-call < call.json

Reads one canonical kernel call from standard input and writes the canonical result to
standard output. It opens no project and changes nothing.

KERNEL:
    {kernel}

EXIT CODES:
    0  the kernel gave a result
    1  the kernel refused the call; the reason is on standard output
    2  the input is no call, or is too long
    3  standard output could not be written"
            );
            ExitCode::SUCCESS
        }
        [a, ..] => {
            let msg = format!("unknown kernel-call option `{a}`");
            if args.iter().any(|a| a == "--json") {
                return emit(true, &Envelope::failed(CLI_COMMAND_ID, ErrorCode::UsageError, &msg, None));
            }
            eprintln!("error: {msg}");
            Fx::Usage.into()
        }
    }
}

/// The deadline of one command. A call in this process has answered when it returns, so this only
/// bounds a fault.
const TIMEOUT: Duration = Duration::from_secs(3600);

/// Parameter documents and array inputs in files must pass the bus import-root, extension and
/// safe-open checks.
struct CliInputs;

impl HandleReader for CliInputs {
    fn open_array(&mut self, handle: &str) -> Result<Box<dyn Read + '_>, String> {
        Ok(Box::new(fid_compose::open_json_input(handle)?))
    }
    fn open(&mut self, handle: &str) -> Result<Box<dyn Read + '_>, String> {
        if handle == "root:builtins/cmap-5bin.json" {
            return Ok(Box::new(&include_bytes!("../../../../fixtures/viz/devfield-10k/cmap-5bin.json")[..]));
        }
        Ok(Box::new(fid_compose::open_params(handle)?))
    }
}

/// Runs a registry command (`fid_cli::target::run`) over the in-process host.
fn invoke(tree: &CliTree, version: &str, args: &[String]) -> ExitCode {
    fid_compose::leftover::check();
    let host = InProcessHost::for_process(port_kind_for(args)).and_then(|host| {
        // Without the path of this program its verifier is refused; everything else works.
        let host = match std::env::current_exe() {
            Ok(program) => host.with_verifier(program),
            Err(_) => host,
        };
        for what in host.machine_ignored() {
            eprintln!("warning: {what}");
        }
        if host.machine_file_not_read() {
            eprintln!(
                "warning: there is a machine settings file, but this version reads none on this system; it locks NOTHING"
            );
        }
        let (units, unused) = host.display_units();
        // SI has no choice of units.
        if !args.iter().any(|a| a == "--json" || a == "--si") {
            for why in unused {
                eprintln!("warning: {why}");
            }
        }
        Ok((units, HostConnector::new(host)?))
    });
    let (units, connector) = match host {
        Ok((units, connector)) => (units, Box::new(connector)),
        Err(e) => {
            let msg = format!("the session could not be opened ({e}); nothing was run");
            let json = args.iter().any(|a| a == "--json");
            return emit(json, &Envelope::failed(CLI_COMMAND_ID, ErrorCode::InternalError, &msg, None));
        }
    };
    let project = std::env::var(PROJECT_VARIABLE).ok();
    let mut stdin = std::io::stdin().lock();
    let mut parser = Args { stdin: &mut stdin, handles: &mut CliInputs };
    let tree = tree.clone().with_units(units).with_terminal(columns());
    let dispatch = Dispatch { tree: &tree, version, args: &mut parser, gate: &PreSend, timeout: TIMEOUT };
    let (clock, keys) = (InstantClock::new(), SystemKeySource::new());
    let mut stdout = std::io::stdout().lock();
    let mut stderr = std::io::stderr().lock();
    target::run(dispatch, args, project.as_deref(), connector, clock, keys, &mut (), &mut stdout, &mut stderr).into()
}

/// How wide the terminal is that the answer goes to; `None` if it goes to a pipe or a file.
fn columns() -> Option<usize> {
    let stdout = std::io::stdout();
    if !stdout.is_terminal() {
        return None;
    }
    #[cfg(unix)]
    let width = rustix::termios::tcgetwinsize(&stdout).ok().map(|size| usize::from(size.ws_col));
    #[cfg(not(unix))]
    let width = None;
    let said = || std::env::var("COLUMNS").ok()?.parse().ok();
    Some(width.filter(|w| *w > 0).or_else(said).unwrap_or(100).clamp(40, 1000))
}

/// Writes the final envelope through the single output sink.
fn emit(json: bool, env: &Envelope) -> ExitCode {
    let mut stdout = std::io::stdout().lock();
    let mut stderr = std::io::stderr().lock();
    Output::new(json, &mut stdout, &mut stderr).finish(env).into()
}

/// A `fid canon` error: a failed envelope under `--json`, a plain stderr line otherwise.
fn canon_error(json: bool, code: ErrorCode, msg: &str) -> ExitCode {
    let env = Envelope::failed(CANON, code, msg, None);
    if json {
        return emit(true, &env);
    }
    eprintln!("error: {msg}");
    Fx::from_envelope(&env).into()
}

fn read_error(json: bool, what: &str, e: &std::io::Error) -> ExitCode {
    let code =
        if e.kind() == std::io::ErrorKind::NotFound { ErrorCode::NotFound } else { ErrorCode::PreconditionFailed };
    canon_error(json, code, &format!("reading {what}: {e}"))
}

fn canon(args: &[String]) -> ExitCode {
    let want_json = args.iter().any(|a| a == "--json");
    let mut file = None;
    let mut want_digest = false;
    for a in args {
        match a.as_str() {
            "--digest" => want_digest = true,
            "--json" => {}
            s if s.starts_with('-') && s != "-" => {
                return canon_error(want_json, ErrorCode::UsageError, &format!("unknown option `{s}`"));
            }
            s if file.is_none() => file = Some(s.to_string()),
            _ => return canon_error(want_json, ErrorCode::UsageError, "more than one input file"),
        }
    }
    let input = match file.as_deref() {
        None | Some("-") => {
            let mut buf = Vec::new();
            match std::io::stdin().take(fid_canon::MAX_INPUT_BYTES as u64 + 1).read_to_end(&mut buf) {
                Ok(_) => buf,
                Err(e) => return read_error(want_json, "stdin", &e),
            }
        }
        Some(path) => match std::fs::read(path) {
            Ok(b) => b,
            Err(e) => return read_error(want_json, path, &e),
        },
    };
    if want_json {
        return canon_json(&input);
    }
    match fid_canon::canonicalize(&input) {
        Ok(bytes) => {
            let mut out = std::io::stdout().lock();
            let res = if want_digest {
                writeln!(out, "{}", fid_canon::digest_bytes(&bytes))
            } else {
                out.write_all(&bytes).and_then(|()| writeln!(out))
            };
            match res {
                Ok(()) => ExitCode::SUCCESS,
                Err(e) => {
                    eprintln!("error: writing output: {e}");
                    Fx::Internal.into()
                }
            }
        }
        Err(e) => {
            eprintln!("error[{}]: {e}", e.code());
            Fx::Failed.into()
        }
    }
}

/// `fid canon --json`: the same work, reported as a result envelope (AUTO.SURF.ENV)
/// through the single output sink (AUTO.CLI.OUT).
fn canon_json(input: &[u8]) -> ExitCode {
    let env = match fid_canon::parse(input).and_then(|v| fid_canon::digest(&v).map(|d| (v, d))) {
        Ok((value, digest)) => {
            let mut result = BTreeMap::new();
            result.insert("canonical".to_string(), value);
            result.insert("digest".to_string(), CValue::Str(digest.to_string()));
            Envelope::computed(CANON, CValue::Obj(result))
        }
        Err(e) => {
            let details = CValue::Obj(BTreeMap::from([("canon_error".to_string(), CValue::Str(e.code().into()))]));
            Envelope::failed(CANON, ErrorCode::ValidationError, &e.to_string(), Some(details))
        }
    };
    emit(true, &env)
}
