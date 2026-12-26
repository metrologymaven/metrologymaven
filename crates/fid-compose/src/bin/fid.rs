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
use fid_compose::{port_kind_for, workspace_tree, HostConnector, InProcessHost};
use fid_surface::jobs::{InstantClock, SystemKeySource};
use fid_surface::roots::PrincipalKind;
use fid_surface::{Envelope, ErrorCode};
use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::process::ExitCode;
use std::time::Duration;

const CANON: &str = "canon.canonicalize@1";
const MCP_HELP: &str = "\
fid mcp: Model Context Protocol host subcommand (AUTO.MCP)

USAGE:
    fid mcp [--server PROFILE] [--print-profile]    Serve the workspace over stdio (default core)
    fid mcp --help    Print this help
";

fn main() -> ExitCode {
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().map(String::as_str) == Some("canon") {
        return canon(&args[1..]);
    }
    let full = match workspace_tree() {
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
            print!("{}", tree.render_root_help(version));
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
                    print!("{}", tree.render_command_help(cmd, maj));
                    if maj.command_id.as_str() == "stats.save_dataset@1" {
                        println!("    --name NAME (--runs all|IDS [--stages IDS] | --query ID) --order ORDER [--chars IDS] [--id ID] (replaces --def)");
                    }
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
            "mcp" => {
                if matches!(rest.first().map(String::as_str), Some("--help" | "-h")) {
                    print!("{MCP_HELP}");
                    ExitCode::SUCCESS
                } else {
                    mcp(&rest)
                }
            }
            other => {
                eprintln!("error: unknown host subcommand `{other}`");
                Fx::Usage.into()
            }
        },
        ResolveOutcome::Invoke { command_id, json, .. } => {
            if let Err(error) = fid_stats_cmd::dispatch::prepare_dataset_args(command_id.as_str(), &mut args) {
                return emit(json, &Envelope::failed(CLI_COMMAND_ID, ErrorCode::UsageError, &error.detail, None));
            }
            invoke(&full, version, &args)
        }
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

/// The workspace profile is resolved against the registry used by the authenticated MCP
/// port. External index files belong to the standalone server, never this attached host.
fn mcp(args: &[String]) -> ExitCode {
    let usage = |message: &str| {
        if args.iter().any(|a| a == "--json") {
            emit(true, &Envelope::failed(CLI_COMMAND_ID, ErrorCode::UsageError, message, None))
        } else {
            eprintln!("error: {message}");
            Fx::Usage.into()
        }
    };
    let options = match fid_mcp::profiles::parse_server_args(args) {
        Ok(options) if options.profiles_index.is_none() => options,
        Ok(_) => return usage("this host requires its workspace profile index"),
        Err(e) => return usage(&e.to_string()),
    };
    let host = match InProcessHost::for_process(fid_bus_api::PortKind::Mcp) {
        Ok(host) => host,
        Err(e) => {
            eprintln!("error: {e}");
            return Fx::Internal.into();
        }
    };
    let mut session = match host.into_mcp(options.server.as_deref()) {
        Ok(session) => session,
        Err(e) => return usage(&e.to_string()),
    };
    if options.print_profile {
        let profile = session.profile();
        println!("profile={} served={} front_door={}", profile.name, profile.served.len(), profile.front_door.len());
        return ExitCode::SUCCESS;
    }
    if let Err(e) = session.serve_stdio_live(std::io::stdin(), std::io::stdout().lock(), Duration::from_millis(5)) {
        eprintln!("error: {e}");
        return Fx::Internal.into();
    }
    ExitCode::SUCCESS
}

/// The deadline of one command. A call in this process has answered when it returns, so this only
/// bounds a fault.
const TIMEOUT: Duration = Duration::from_secs(3600);

/// Parameter documents remain stdin-only. Explicit array file inputs
/// must pass the bus import-root, extension and safe-open checks.
struct CliInputs;

impl HandleReader for CliInputs {
    fn open_array(&mut self, handle: &str) -> Result<Box<dyn Read + '_>, String> {
        let file = fid_bus::policy::fs::open_json_input(&fid_compose::roots_from_settings(), handle)
            .map_err(|_| "the approved JSON input could not be opened".to_owned())?;
        Ok(Box::new(file))
    }
    fn open(&mut self, handle: &str) -> Result<Box<dyn Read + '_>, String> {
        if handle == "root:builtins/cmap-5bin.json" {
            return Ok(Box::new(&include_bytes!("../../../../fixtures/viz/devfield-10k/cmap-5bin.json")[..]));
        }
        Err("this build reads parameters only from standard input (`--params -`)".to_owned())
    }
}

/// Runs a registry command (`fid_cli::target::run`) over the in-process host.
fn invoke(tree: &CliTree, version: &str, args: &[String]) -> ExitCode {
    let host = InProcessHost::for_process(port_kind_for(args)).and_then(HostConnector::new);
    let connector = match host {
        Ok(connector) => Box::new(connector),
        Err(e) => {
            let msg = format!("the session could not be opened ({e}); nothing was run");
            let json = args.iter().any(|a| a == "--json");
            return emit(json, &Envelope::failed(CLI_COMMAND_ID, ErrorCode::InternalError, &msg, None));
        }
    };
    let project = std::env::var(PROJECT_VARIABLE).ok();
    let mut stdin = std::io::stdin().lock();
    let mut parser = Args { stdin: &mut stdin, handles: &mut CliInputs };
    let dispatch = Dispatch { tree, version, args: &mut parser, gate: &PreSend, timeout: TIMEOUT };
    let (clock, keys) = (InstantClock::new(), SystemKeySource::new());
    let mut stdout = std::io::stdout().lock();
    let mut stderr = std::io::stderr().lock();
    target::run(dispatch, args, project.as_deref(), connector, clock, keys, &mut (), &mut stdout, &mut stderr).into()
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
