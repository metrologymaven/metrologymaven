//! The MCP surface of Metrology Maven. Spec node `AUTO.MCP.PROJ`.
//!
//! Three parts, all pure except the call into the bus:
//!
//! - [`tools`]: the MCP emitter. It turns each command of the `fid-surface` projection into
//!   at most one [`McpTool`] (name as `AUTO.SURF.PROJ` derives it, description from the
//!   registry help text, JSON Schema input and output), lists no tool for an M1 or S1
//!   command, for one that declares `never` or for one not exposed on `mcp`, says truthfully
//!   what each tool does (D-072), and fails generation with `motion_tool_forbidden` when a tool
//!   would create, approve or release a motion run ticket (D-008). [`tools::emit`] gives the
//!   bytes of `mcp-tools.json`; `fid-surface-gen` writes them and `surface-index.json`.
//! - [`text`]: the code points no tool text may hold, the same Unicode 16.0 table the bus
//!   uses for rejection reasons (`CORE.BUS.POL.PROJ`); generation refuses, never strips.
//! - [`adapter`]: a tool call becomes one bus invocation on channel `mcp` for the session's
//!   agent. The adapter never names a principal or an approval; the bus derives the
//!   principal from the channel. The bus is the only gate: when it reports that a request-only
//!   command ran, the adapter cannot undo that; it reports a violation for audit and refuses
//!   the result.
//!
//! Which tool is listed is [`tools::decide`], a pure function of the class, the declared
//! projection and the exposure, written to give the same answer as the bus's
//! `authorise_projection` for every command; the tests check that against the bus for every
//! command of the workspace registry and every class.

pub mod adapter;
pub mod disclosure;
pub mod domains;
pub mod framing;
pub mod modes;
pub mod param;
pub mod profiles;
pub mod session;
pub mod skills;
pub mod taint;
pub mod text;
pub mod tools;

pub use param::QUANTITY_TEMPLATE;
pub mod watch;

pub use adapter::{
    call_tool, call_tool_tainted, AgentSession, AuditSink, BusCall, McpBus, Refusal, Severity, ToolTable, Violation,
    CHANNEL,
};
pub use disclosure::{
    command_def_values, describe_tool, is_disclosure_command, is_visible_entry, manifest_command_values,
    no_mcp_session_envelope, not_found_envelope, resolve_visible_command, search_tools, tool_cap_reached_envelope,
    EnableResult, SearchPage, StandaloneDisclosure, ToolSummary, Withheld, CMD_DESCRIBE_TOOL, CMD_ENABLE_TOOLS,
    CMD_INVOKE_READONLY, CMD_SEARCH_TOOLS, DISCLOSURE_COMMANDS, MAX_CURSOR_BYTES, MAX_ENABLED_BEYOND_FRONT_DOOR,
    MAX_ENABLE_BATCH_SIZE, MAX_SEARCH_PAGE_SIZE, NOT_FOUND_MESSAGE, NO_MCP_SESSION_MESSAGE, TOOL_DESCRIBE_TOOL,
    TOOL_ENABLE_TOOLS, TOOL_INVOKE_READONLY, TOOL_SEARCH_TOOLS,
};
pub use framing::{
    write_canonical_line, FrameLine, FrameWriteError, LineReader, DISCARD_BUDGET_BYTES, MAX_MESSAGE_BYTES,
};
pub use profiles::{
    check_all_served, emit_profiles, parse_profile_bytes, parse_server_args, read_profile_file, resolve_profiles,
    EmittedProfiles, ProfileError, ProfileIndex, ProfileSpec, ResolvedProfile, ServerSelectionArgs, CORE_PROFILE_TOML,
    DEFAULT_PROFILE, DISCLOSURE_DOMAIN, EXIT_USAGE, MAX_FRONT_DOOR, MAX_PROFILE_BYTES, PROFILES_FILE, PROFILE_FORMAT,
    PROFILE_VERSION,
};
pub use session::{
    strip_override_args, strip_override_args_for_schema, validate_agent_name, AgentPrincipal, BranchRef, CatalogEntry,
    CompletedJob, HandshakeState, McpTransport, NoBusTransport, ProgressToken, RequestId, Session, SessionCatalog,
    SessionConfig, SessionError, Uuid, DEFAULT_ACCEPT_TIMEOUT, DEFAULT_AGENT_NAME, DEFAULT_CALL_TIMEOUT,
    DEFAULT_LONG_RUNNING_TIMEOUT, DEFAULT_SERVER_NAME, DEFAULT_SERVER_VERSION, ERR_INTERNAL, ERR_INVALID_PARAMS,
    ERR_INVALID_REQUEST, ERR_METHOD_NOT_FOUND, ERR_NOT_INITIALIZED, ERR_PARSE, MAX_AGENT_NAME_BYTES, MAX_MESSAGE_DEPTH,
    MAX_RETAINED_REPORTS, MCP_PROTOCOL_VERSION,
};
pub use taint::{
    delimiters_balanced, escape_delimiters, render_text, render_text_with_schema, render_untrusted_text,
    taint_and_render, taint_envelope, taint_value, unescape_delimiters, TaintedEnvelope, TaintedResult, Untrusted,
    DELIM_CLOSE, DELIM_OPEN, MAX_WALK_DEPTH,
};
pub use tools::{
    decide, emit, tools, Annotations, Emitted, McpError, McpTool, ToolKind, MOTION_ALLOWLIST, MOTION_EFFECTS,
    REQUEST_ONLY_SENTENCE, SURFACE, TOOLS_FILE,
};
