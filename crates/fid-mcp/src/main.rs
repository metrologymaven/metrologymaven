//! CLI entry point and live stdio MCP session server for `fid-mcp`
//! (spec nodes `AUTO.MCP.SRV`, `AUTO.MCP.SESS`).
//!
//! Validates `--server <profile>` (default: `core`) and optional `--agent-name <name>` before any
//! MCP handshake. On an unknown profile or invalid argument, writes the error to stderr, writes
//! nothing to stdout, and exits with code 2 (REQ-AUTO.MCP.SRV-007, -008). Otherwise runs the live
//! bounded JSON-RPC 2.0 stdio session loop (`Session::serve_stdio_live`) over a fail-closed
//! [`NoBusTransport`] until stdin EOF.

#![deny(clippy::todo, clippy::unimplemented, clippy::unreachable)]

use fid_canon::{to_canonical_bytes, CValue};
use fid_mcp::disclosure::manifest_command_values;
use fid_mcp::profiles::{
    parse_profile_bytes, parse_server_args, resolve_profiles, ProfileIndex, ServerSelectionArgs, CORE_PROFILE_TOML,
    EXIT_USAGE, MAX_INDEX_BYTES,
};
use fid_mcp::session::{
    validate_agent_name, NoBusTransport, Session, SessionCatalog, SessionConfig, DEFAULT_AGENT_NAME,
};
use fid_mcp::watch::ClientWatch;
use fid_surface::jobs::{InstantClock, SystemKeySource};
use fid_surface::{project, Projection};
use std::collections::BTreeMap;
use std::fs::File;
use std::io::{self, Read as _, Write as _};
use std::process::ExitCode;
use std::time::Duration;

/// Extra front-door placeholder commands retained alongside the 4 real `AUTO.MCP.DISC` definitions.
const EXTRA_EMBEDDED_COMMANDS: &str = r#"[{"algorithms":[],"definition_digest":"sha256:d1863a6511be1dbcd648d935bea786f89d619d3a2902dcaec9453159161fc9bf","description":"Fetch a named metrology workflow guide.","determinism":"D0","effects":[],"exposure":["cli","mcp","python"],"fs_effect":"none","human_only":false,"id":"tools.get_workflow","idempotency":"natural","lifecycle":{"state":"active"},"major":1,"mcp_projection":"exposed","params_schema":{"properties":{},"type":"object"},"preconditions":[],"result_schema":{"type":"object"},"side_effect":"R0","title":"Get workflow","undo":"not_undoable","web":"available"},{"algorithms":[],"definition_digest":"sha256:3462a29140fe42b5fc701861685a4aac41554039a84b00f14cbf7d43b564bd90","description":"List command domains served by this profile.","determinism":"D0","effects":[],"exposure":["cli","mcp","python"],"fs_effect":"none","human_only":false,"id":"tools.list_domains","idempotency":"natural","lifecycle":{"state":"active"},"major":1,"mcp_projection":"exposed","params_schema":{"properties":{},"type":"object"},"preconditions":[],"result_schema":{"type":"object"},"side_effect":"R0","title":"List domains","undo":"not_undoable","web":"available"}]"#;

/// Live poll interval for pumping active job updates while stdin is idle.
const LIVE_POLL_INTERVAL: Duration = Duration::from_millis(5);

struct CliOptions {
    selection: ServerSelectionArgs,
    agent_name: String,
}

fn parse_cli(args: &[String]) -> Result<CliOptions, String> {
    let mut forwarded = Vec::with_capacity(args.len());
    let mut agent_name: Option<String> = None;

    let mut i = 0usize;
    while i < args.len() {
        let arg = args[i].as_str();
        if arg == "--agent-name" {
            let Some(val) = args.get(i + 1) else {
                return Err("cli: --agent-name requires a value".to_string());
            };
            agent_name = Some(val.clone());
            i += 2;
        } else if let Some(val) = arg.strip_prefix("--agent-name=") {
            if val.is_empty() {
                return Err("cli: --agent-name requires a non-empty value".to_string());
            }
            agent_name = Some(val.to_string());
            i += 1;
        } else {
            forwarded.push(args[i].clone());
            i += 1;
        }
    }

    let selection = parse_server_args(&forwarded).map_err(|e| e.to_string())?;
    let agent_name = agent_name.unwrap_or_else(|| DEFAULT_AGENT_NAME.to_string());
    validate_agent_name(&agent_name).map_err(|e| e.to_string())?;

    Ok(CliOptions { selection, agent_name })
}

fn build_embedded_bundle() -> Result<(Projection, SessionCatalog), String> {
    let mut cmds = manifest_command_values();
    let extras = fid_canon::parse(EXTRA_EMBEDDED_COMMANDS.as_bytes())
        .map_err(|e| format!("embedded_manifest: invalid extras JSON ({})", e.code()))?;
    if let CValue::Arr(extra_items) = extras {
        cmds.extend(extra_items);
    }
    fn command_id_str(v: &CValue) -> &str {
        match v {
            CValue::Obj(o) => match o.get("id") {
                Some(CValue::Str(s)) => s.as_str(),
                _ => "",
            },
            _ => "",
        }
    }
    cmds.sort_by(|a, b| command_id_str(a).as_bytes().cmp(command_id_str(b).as_bytes()));

    let mut manifest = BTreeMap::new();
    manifest.insert("commands".to_string(), CValue::Arr(cmds));
    manifest.insert("format".to_string(), CValue::Num(1.0));
    manifest.insert(
        "quantity_catalogue_digest".to_string(),
        CValue::Str("sha256:abababababababababababababababababababababababababababababababab".to_string()),
    );
    let manifest_val = CValue::Obj(manifest);
    let bytes = to_canonical_bytes(&manifest_val)
        .map_err(|e| format!("embedded_manifest: canonical encode failed ({})", e.code()))?;
    let proj = project(&bytes).map_err(|e| format!("embedded_manifest: {e}"))?;
    let catalog = SessionCatalog::from_projection_and_manifest(&proj, &manifest_val)
        .map_err(|e| format!("embedded_catalog: {e}"))?;
    Ok((proj, catalog))
}

fn load_index(path: Option<&str>, embedded_proj: &Projection) -> Result<ProfileIndex, String> {
    match path {
        Some(p) => {
            let file = File::open(p).map_err(|e| format!("profile_parse: {p}: {e}"))?;
            let mut buf = Vec::new();
            let limit = (MAX_INDEX_BYTES as u64).saturating_add(1);
            file.take(limit).read_to_end(&mut buf).map_err(|e| format!("profile_parse: {p}: {e}"))?;
            if buf.len() > MAX_INDEX_BYTES {
                return Err(format!("profile_parse: {p}: exceeds maximum index size of {MAX_INDEX_BYTES} bytes"));
            }
            ProfileIndex::from_canonical_bytes(&buf).map_err(|e| e.to_string())
        }
        None => {
            let spec = parse_profile_bytes("core.toml", CORE_PROFILE_TOML.as_bytes()).map_err(|e| e.to_string())?;
            resolve_profiles(embedded_proj, &[spec]).map_err(|e| e.to_string())
        }
    }
}

fn run(args: &[String]) -> ExitCode {
    let opts = match parse_cli(args) {
        Ok(o) => o,
        Err(msg) => {
            let _ = writeln!(io::stderr(), "{msg}");
            return ExitCode::from(EXIT_USAGE);
        }
    };

    let (embedded_proj, catalog) = match build_embedded_bundle() {
        Ok(b) => b,
        Err(msg) => {
            let _ = writeln!(io::stderr(), "{msg}");
            return ExitCode::FAILURE;
        }
    };

    let index = match load_index(opts.selection.profiles_index.as_deref(), &embedded_proj) {
        Ok(idx) => idx,
        Err(msg) => {
            let _ = writeln!(io::stderr(), "{msg}");
            return ExitCode::from(EXIT_USAGE);
        }
    };

    let profile = match index.select(opts.selection.server.as_deref()) {
        Ok(p) => p.clone(),
        Err(e) => {
            let _ = writeln!(io::stderr(), "{e}");
            return ExitCode::from(EXIT_USAGE);
        }
    };

    if opts.selection.print_profile {
        let _ = writeln!(
            io::stdout(),
            "profile={} served={} front_door={}",
            profile.name,
            profile.served.len(),
            profile.front_door.len()
        );
        return ExitCode::SUCCESS;
    }

    let config =
        SessionConfig { agent_name: opts.agent_name, watch: ClientWatch::stdout(), ..SessionConfig::default() };
    let mut session = match Session::new(
        profile,
        catalog,
        NoBusTransport::new(),
        InstantClock::new(),
        SystemKeySource::new(),
        config,
    ) {
        Ok(s) => s,
        Err(e) => {
            let _ = writeln!(io::stderr(), "{e}");
            return ExitCode::from(EXIT_USAGE);
        }
    };

    let stdout = io::stdout();
    let mut writer = stdout.lock();
    if let Err(e) = session.serve_stdio_live(io::stdin(), &mut writer, LIVE_POLL_INTERVAL) {
        let _ = writeln!(io::stderr(), "{e}");
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    run(&args)
}
