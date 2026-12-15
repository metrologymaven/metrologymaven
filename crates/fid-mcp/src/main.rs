//! CLI entry point and live stdio MCP session server for `fid-mcp`
//! (spec nodes `AUTO.MCP.SRV`, `AUTO.MCP.SESS`).
//!
//! Validates `--server <profile>` (default: `core`) and optional `--agent-name <name>` before any
//! MCP handshake. On an unknown profile or invalid argument, writes the error to stderr, writes
//! nothing to stdout, and exits with code 2 (REQ-AUTO.MCP.SRV-007, -008). Otherwise runs the live
//! bounded JSON-RPC 2.0 stdio session loop (`Session::serve_stdio_live`) over a fail-closed
//! [`NoBusTransport`] until stdin EOF.

#![deny(clippy::todo, clippy::unimplemented, clippy::unreachable)]

use fid_mcp::profiles::{parse_server_args, ProfileIndex, ServerSelectionArgs, EXIT_USAGE, MAX_INDEX_BYTES};
use fid_mcp::session::{
    validate_agent_name, NoBusTransport, Session, SessionCatalog, SessionConfig, DEFAULT_AGENT_NAME,
};
use fid_surface::jobs::{InstantClock, SystemKeySource};
use fid_surface::project;
use std::fs::File;
use std::io::{self, Read as _, Write as _};
use std::process::ExitCode;
use std::time::Duration;

/// Minimal canonical manifest embedded for standalone `fid-mcp` execution (`tools.*` R0 commands).
const DEFAULT_EMBEDDED_MANIFEST: &str = r#"{"commands":[{"algorithms":[],"definition_digest":"sha256:f375634bc361e5d42f1f032e941c330d9a5e0937c9d01cf76638361860dd90dd","description":"Describe one MCP tool definition.","determinism":"D0","effects":[],"exposure":["cli","mcp","python"],"fs_effect":"none","human_only":false,"id":"tools.describe_tool","idempotency":"natural","lifecycle":{"state":"active"},"major":1,"mcp_projection":"exposed","params_schema":{"properties":{},"type":"object"},"preconditions":[],"result_schema":{"type":"object"},"side_effect":"R0","title":"Describe MCP tool","undo":"not_undoable","web":"available"},{"algorithms":[],"definition_digest":"sha256:d1863a6511be1dbcd648d935bea786f89d619d3a2902dcaec9453159161fc9bf","description":"Fetch a named metrology workflow guide.","determinism":"D0","effects":[],"exposure":["cli","mcp","python"],"fs_effect":"none","human_only":false,"id":"tools.get_workflow","idempotency":"natural","lifecycle":{"state":"active"},"major":1,"mcp_projection":"exposed","params_schema":{"properties":{},"type":"object"},"preconditions":[],"result_schema":{"type":"object"},"side_effect":"R0","title":"Get workflow","undo":"not_undoable","web":"available"},{"algorithms":[],"definition_digest":"sha256:3462a29140fe42b5fc701861685a4aac41554039a84b00f14cbf7d43b564bd90","description":"List command domains served by this profile.","determinism":"D0","effects":[],"exposure":["cli","mcp","python"],"fs_effect":"none","human_only":false,"id":"tools.list_domains","idempotency":"natural","lifecycle":{"state":"active"},"major":1,"mcp_projection":"exposed","params_schema":{"properties":{},"type":"object"},"preconditions":[],"result_schema":{"type":"object"},"side_effect":"R0","title":"List domains","undo":"not_undoable","web":"available"},{"algorithms":[],"definition_digest":"sha256:004a5fb82d7a376ed9f331a13880af8f0d6188a2ebc61212dfa15b7bcb188374","description":"Search served MCP tools by keyword or domain.","determinism":"D0","effects":[],"exposure":["cli","mcp","python"],"fs_effect":"none","human_only":false,"id":"tools.search_tools","idempotency":"natural","lifecycle":{"state":"active"},"major":1,"mcp_projection":"exposed","params_schema":{"properties":{},"type":"object"},"preconditions":[],"result_schema":{"type":"object"},"side_effect":"R0","title":"Search tools","undo":"not_undoable","web":"available"}],"format":1,"quantity_catalogue_digest":"sha256:abababababababababababababababababababababababababababababababab"}"#;

/// Minimal default index embedded when no `--profiles-index` path is provided.
const DEFAULT_EMBEDDED_INDEX: &str = r#"{"format":1,"manifest_digest":"sha256:5f52c7557c61152f680cdc04c5b159526563d37a020511f8bdf1cf2a8a734f80","profiles":[{"front_door":["tools.search_tools@1","tools.describe_tool@1","tools.list_domains@1","tools.get_workflow@1"],"name":"core","served":["tools.describe_tool@1","tools.get_workflow@1","tools.list_domains@1","tools.search_tools@1"],"title":"Metrology Maven Core"}],"surface":"mcp"}"#;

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

fn load_index(path: Option<&str>) -> Result<ProfileIndex, String> {
    let bytes = match path {
        Some(p) => {
            let file = File::open(p).map_err(|e| format!("profile_parse: {p}: {e}"))?;
            let mut buf = Vec::new();
            let limit = (MAX_INDEX_BYTES as u64).saturating_add(1);
            file.take(limit).read_to_end(&mut buf).map_err(|e| format!("profile_parse: {p}: {e}"))?;
            if buf.len() > MAX_INDEX_BYTES {
                return Err(format!("profile_parse: {p}: exceeds maximum index size of {MAX_INDEX_BYTES} bytes"));
            }
            buf
        }
        None => DEFAULT_EMBEDDED_INDEX.as_bytes().to_vec(),
    };
    ProfileIndex::from_canonical_bytes(&bytes).map_err(|e| e.to_string())
}

fn build_embedded_catalog() -> Result<SessionCatalog, String> {
    let bytes = DEFAULT_EMBEDDED_MANIFEST.as_bytes();
    let proj = project(bytes).map_err(|e| format!("embedded_manifest: {e}"))?;
    let manifest_val =
        fid_canon::parse(bytes).map_err(|e| format!("embedded_manifest: invalid JSON ({})", e.code()))?;
    SessionCatalog::from_projection_and_manifest(&proj, &manifest_val).map_err(|e| format!("embedded_catalog: {e}"))
}

fn run(args: &[String]) -> ExitCode {
    let opts = match parse_cli(args) {
        Ok(o) => o,
        Err(msg) => {
            let _ = writeln!(io::stderr(), "{msg}");
            return ExitCode::from(EXIT_USAGE);
        }
    };

    let index = match load_index(opts.selection.profiles_index.as_deref()) {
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

    let catalog = match build_embedded_catalog() {
        Ok(c) => c,
        Err(msg) => {
            let _ = writeln!(io::stderr(), "{msg}");
            return ExitCode::FAILURE;
        }
    };

    let config = SessionConfig { agent_name: opts.agent_name, ..SessionConfig::default() };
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
