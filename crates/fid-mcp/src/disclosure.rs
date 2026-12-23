//! Progressive disclosure tools and dynamic `enable_tools` (spec node `AUTO.MCP.DISC`).
//!
//! Makes every projectable command served by an MCP server profile reachable even though only at
//! most 15 front-door tools are listed at connection time (`AUTO.MCP.SRV`, `REQ-AUTO.MCP-005`):
//!
//! - [`CMD_SEARCH_TOOLS`] (`tools.search_tools@1`, R0, D0): bounded ASCII case-fold keyword and
//!   domain search over visible served commands, ordered by `(command name bytes, major)`, at most
//!   [`MAX_SEARCH_PAGE_SIZE`] (50) per page with a deterministic self-validating continuation
//!   cursor (`REQ-AUTO.MCP.DISC-001`, `-004`, `AC-1`, `AC-8`).
//! - [`CMD_DESCRIBE_TOOL`] (`tools.describe_tool@1`, R0, D0): returns the exact `AUTO.MCP.PROJ`
//!   [`crate::tools::McpTool`] definition for a served, visible command (`REQ-AUTO.MCP.DISC-002`).
//! - [`CMD_INVOKE_READONLY`] (`tools.invoke_readonly@1`, R1, inherits target determinism):
//!   dispatches strictly `R0`/`R1` served commands through the exact same adapter, session agent
//!   principal, schema-aware override sanitizer, raw-path gate, and C6 tainting as their named
//!   tools; rejects any other served class with `policy_refused` naming the MCP tool to enable
//!   (`REQ-AUTO.MCP.DISC-005`, `-006`, `AC-3`, `AC-4`, CONSTITUTION §3.1, D-007).
//! - [`CMD_ENABLE_TOOLS`] (`tools.enable_tools@1`, R0, D0): atomically adds 1..=16 served commands
//!   to the active MCP session's enabled tool set (capped at [`MAX_ENABLED_BEYOND_FRONT_DOOR`] = 64
//!   beyond the front door → `tool_cap_reached`), triggering one `notifications/tools/list_changed`
//!   when at least one new tool is enabled (`REQ-AUTO.MCP.DISC-007`, `-008`, `AC-5`, `AC-6`).
//!   Outside an MCP session, always fails with `no_mcp_session` and changes nothing
//!   (`REQ-AUTO.MCP.DISC-009`, `AC-7`).
//!
//! Commands that are not there for an assistant (`M1`, `S1`, `mcp_projection == none`, non-`mcp`
//! exposure, `is_root_config`, not wired) and unknown ones share one visibility gate
//! ([`resolve_visible_command`]) and one answer ([`unavailable_envelope`]): the reason for a command
//! that exists, and `not_found` for one that does not (`REQ-AUTO.MCP.DISC-003`, `AC-2`, D-070).
//! Which profile lists a command changes nothing about it.

#![deny(clippy::todo, clippy::unimplemented, clippy::unreachable)]

use crate::adapter::{invoke_entry_tainted, AgentSession, AuditSink, EntryInvocation, McpBus, Refusal};
use crate::profiles::{domain_of, is_valid_domain, ProfileError, ProfileIndex, ResolvedProfile};
use crate::session::{strip_override_args_for_schema, CatalogEntry, SessionCatalog};
use crate::taint::Untrusted;
use crate::tools::{decide, SURFACE};
use fid_canon::{digest as canon_digest, digest_bytes, CValue};
use fid_surface::roots::{admit, is_root_config, PrincipalKind as RootsPrincipalKind};
use fid_surface::{Envelope, ErrorCode, McpProjection};
use fid_types::{CommandId, SideEffect};
use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;

/// Registry command ID for `tools_search_tools` (R0, D0).
pub const CMD_SEARCH_TOOLS: &str = "tools.search_tools@1";
/// Registry command ID for `tools_describe_tool` (R0, D0).
pub const CMD_DESCRIBE_TOOL: &str = "tools.describe_tool@1";
/// Registry command ID for `tools_invoke_readonly` (R1, inherits target determinism).
pub const CMD_INVOKE_READONLY: &str = "tools.invoke_readonly@1";
/// Registry command ID for `tools_enable_tools` (R0, D0).
pub const CMD_ENABLE_TOOLS: &str = "tools.enable_tools@1";

/// Derived MCP tool name for [`CMD_SEARCH_TOOLS`].
pub const TOOL_SEARCH_TOOLS: &str = "tools_search_tools";
/// Derived MCP tool name for [`CMD_DESCRIBE_TOOL`].
pub const TOOL_DESCRIBE_TOOL: &str = "tools_describe_tool";
/// Derived MCP tool name for [`CMD_INVOKE_READONLY`].
pub const TOOL_INVOKE_READONLY: &str = "tools_invoke_readonly";
/// Derived MCP tool name for [`CMD_ENABLE_TOOLS`].
pub const TOOL_ENABLE_TOOLS: &str = "tools_enable_tools";

/// All four progressive disclosure command IDs (`AUTO.MCP.DISC`).
pub const DISCLOSURE_COMMANDS: [&str; 4] = [CMD_SEARCH_TOOLS, CMD_DESCRIBE_TOOL, CMD_INVOKE_READONLY, CMD_ENABLE_TOOLS];

/// Maximum number of tool summaries returned per `tools.search_tools@1` page (`REQ-AUTO.MCP.DISC-001`).
pub const MAX_SEARCH_PAGE_SIZE: usize = 50;
/// Maximum number of commands accepted in one `tools.enable_tools@1` call (`AUTO.MCP.DISC` Design).
pub const MAX_ENABLE_BATCH_SIZE: usize = 16;
/// Maximum number of tools enabled beyond the profile's front door (`REQ-AUTO.MCP.DISC-008`).
pub const MAX_ENABLED_BEYOND_FRONT_DOOR: usize = 64;
/// Maximum UTF-8 byte length accepted for a search continuation cursor.
pub const MAX_CURSOR_BYTES: usize = 128;

/// Single fixed `not_found` error message for a command that does not exist (`REQ-AUTO.MCP.DISC-003`,
/// `AC-2`). Never interpolates command IDs or tool names.
pub const NOT_FOUND_MESSAGE: &str = "command not found";

/// Fixed error message returned when `tools.enable_tools@1` runs outside an MCP session
/// (`REQ-AUTO.MCP.DISC-009`, `AC-7`).
pub const NO_MCP_SESSION_MESSAGE: &str = "tools.enable_tools@1 needs an MCP session that began with `initialize`. \
     Without one nothing has to be enabled: call the command directly";

const CURSOR_VERSION: &str = "v1";
const CURSOR_DOMAIN_SEP: &[u8] = b"fid.mcp.disc.cursor.v1\0";
const CURSOR_TAG_BYTES: usize = 8;

/// One item returned by `tools.search_tools@1` (`AUTO.MCP.DISC` Design).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolSummary {
    pub tool: String,
    pub command: CommandId,
    pub title: String,
    pub side_effect: SideEffect,
    pub enabled: bool,
}

impl ToolSummary {
    /// Converts this summary into its canonical JSON object value.
    pub fn to_value(&self) -> CValue {
        let mut o = BTreeMap::new();
        o.insert("command".to_string(), CValue::Str(self.command.as_str().to_string()));
        o.insert("enabled".to_string(), CValue::Bool(self.enabled));
        o.insert("side_effect".to_string(), CValue::Str(self.side_effect.as_str().to_string()));
        o.insert("title".to_string(), CValue::Str(self.title.clone()));
        o.insert("tool".to_string(), CValue::Str(self.tool.clone()));
        CValue::Obj(o)
    }
}

/// One page returned by `tools.search_tools@1`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SearchPage {
    pub items: Vec<ToolSummary>,
    pub next: Option<String>,
}

impl SearchPage {
    /// Converts this page into `{ items, next }`.
    pub fn to_value(&self) -> CValue {
        let mut o = BTreeMap::new();
        o.insert("items".to_string(), CValue::Arr(self.items.iter().map(ToolSummary::to_value).collect()));
        o.insert(
            "next".to_string(),
            match &self.next {
                Some(c) => CValue::Str(c.clone()),
                None => CValue::Null,
            },
        );
        CValue::Obj(o)
    }
}

/// Result payload returned by `tools.enable_tools@1` inside an active MCP session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EnableResult {
    pub enabled: Vec<String>,
}

impl EnableResult {
    /// Converts this result into `{ enabled }`.
    pub fn to_value(&self) -> CValue {
        let mut o = BTreeMap::new();
        o.insert("enabled".to_string(), CValue::Arr(self.enabled.iter().map(|s| CValue::Str(s.clone())).collect()));
        CValue::Obj(o)
    }
}

/// Canonical command ordering matching `AUTO.SURF.PROJ` REQ-008: `(name bytes, numeric major)`.
pub(crate) fn cmp_command_id(a: &CommandId, b: &CommandId) -> Ordering {
    a.name().as_bytes().cmp(b.name().as_bytes()).then_with(|| a.major().cmp(&b.major()))
}

// ------------------------------------------------------------------ shared visibility gate (D-035)

/// Returns `true` iff `entry` is visible to progressive disclosure under `profile`.
///
/// Defence-in-depth gate enforcing every concealment rule (`REQ-AUTO.MCP.DISC-003`, `-004`,
/// `AUTO.SURF.ROOTS` REQ-006, D-035): excludes `M1`/`S1`, `mcp_projection == none`,
/// non-`mcp` exposure, `decide(...) == None`, `is_root_config`, and commands that no profile
/// serves ([`ResolvedProfile::reaches`]).
pub fn is_visible_entry(entry: &CatalogEntry, profile: &ResolvedProfile) -> bool {
    let sp = &entry.projection;
    if matches!(sp.side_effect, SideEffect::M1 | SideEffect::S1) {
        return false;
    }
    if sp.mcp_projection == McpProjection::None {
        return false;
    }
    let on_mcp = sp.exposure.iter().any(|s| s == SURFACE);
    if !on_mcp {
        return false;
    }
    if decide(sp.side_effect, sp.mcp_projection.declared_form(), sp.human_only, on_mcp).is_none() {
        return false;
    }
    if is_root_config(sp) {
        return false;
    }
    profile.reaches(&entry.tool.command)
}

/// Resolves `raw_command` through the single shared D-035 visibility gate.
///
/// Returns `None` for invalid `CommandId` syntax, unknown commands, `M1`/`S1`, `Never`,
/// non-`mcp`, root-configuring commands, and commands that no profile serves.
pub fn resolve_visible_command<'a>(
    catalog: &'a SessionCatalog,
    profile: &ResolvedProfile,
    raw_command: &str,
) -> Option<&'a CatalogEntry> {
    let cmd = CommandId::parse(raw_command).ok()?;
    let entry = catalog.get_by_command(&cmd)?;
    if is_visible_entry(entry, profile) {
        Some(entry)
    } else {
        None
    }
}

/// Constructs the single shared `not_found` envelope (`REQ-AUTO.MCP.DISC-003`, `AC-2`).
///
/// Uses [`NOT_FOUND_MESSAGE`] with `details: None`, and repeats nothing of what was asked for. Only for a command that
/// does not exist: see [`unavailable_envelope`].
pub fn not_found_envelope(caller_command: &str) -> Envelope {
    Envelope::failed(caller_command, ErrorCode::NotFound, NOT_FOUND_MESSAGE, None)
}

/// Why a command that the program knows is not there for an assistant (REQ-AUTO.MCP.DISC-003).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Withheld {
    /// Class M1.
    Motion,
    /// Class S1.
    Signature,
    /// It changes what an administrator decides for the computer, the approved folders among it.
    Administrator,
    /// A person gives it in their own name.
    Consent,
    /// The registry keeps it from this surface.
    NotOffered,
    /// This version knows the command and has nothing that carries it out.
    NotYet,
}

impl Withheld {
    /// The rest of a sentence that begins with the command.
    pub const fn why(self) -> &'static str {
        match self {
            Withheld::Motion => "moves a machine, which no assistant can do here",
            Withheld::Signature => "signs in the name of a person, which no assistant can do",
            Withheld::Administrator => "changes a setting that only the administrator of this computer decides",
            Withheld::Consent => "is a consent that a person gives in their own name",
            Withheld::NotOffered => "is not offered to assistants",
            Withheld::NotYet => "is not available yet: this version knows the command and cannot carry it out",
        }
    }
}

/// The answer for a command that [`resolve_visible_command`] does not give: [`not_found_envelope`] for one that does
/// not exist, and otherwise a refusal that says why it is not there. Only names that the registry knows are repeated.
pub fn unavailable_envelope(caller_command: &str, catalog: &SessionCatalog, raw_command: &str) -> Envelope {
    let known = CommandId::parse(raw_command).ok().and_then(|id| catalog.withheld(&id).map(|why| (id, why)));
    let Some((id, why)) = known else { return not_found_envelope(caller_command) };
    let code = if why == Withheld::NotYet { ErrorCode::PreconditionFailed } else { ErrorCode::PolicyRefused };
    Envelope::failed(caller_command, code, &format!("`{}` {}", id.as_str(), why.why()), None)
}

/// Constructs the `no_mcp_session` failure envelope for `tools.enable_tools@1` outside MCP
/// (`REQ-AUTO.MCP.DISC-009`, `AC-7`).
pub fn no_mcp_session_envelope() -> Envelope {
    Envelope::failed(CMD_ENABLE_TOOLS, ErrorCode::NoMcpSession, NO_MCP_SESSION_MESSAGE, None)
}

/// Constructs the `tool_cap_reached` failure envelope (`REQ-AUTO.MCP.DISC-008`, `AC-6`).
pub fn tool_cap_reached_envelope(cap: usize, current: usize, requested_new: usize) -> Envelope {
    let mut details = BTreeMap::new();
    details.insert("cap".to_string(), CValue::Num(cap as f64));
    details.insert("current".to_string(), CValue::Num(current as f64));
    details.insert("requested_new".to_string(), CValue::Num(requested_new as f64));
    Envelope::failed(
        CMD_ENABLE_TOOLS,
        ErrorCode::ToolCapReached,
        &format!("session tool cap reached: at most {cap} enabled tools allowed beyond the front door"),
        Some(CValue::Obj(details)),
    )
}

fn validation_err(caller_command: &str, message: &str) -> Envelope {
    Envelope::failed(caller_command, ErrorCode::ValidationError, message, None)
}

// ------------------------------------------------------------------ search_tools (REQ-001, -004)

/// Fixed ASCII case-fold substring search against an already-lowercased ASCII needle.
///
/// UTF-8 safe (ASCII bytes `0x00..=0x7F` never appear inside multi-byte UTF-8 sequences),
/// locale-independent (D0), and zero-allocation.
fn contains_ascii_lower_needle(haystack: &str, needle_lower: &[u8]) -> bool {
    let Some((&first, rest)) = needle_lower.split_first() else {
        return true;
    };
    let h = haystack.as_bytes();
    if needle_lower.len() > h.len() {
        return false;
    }
    h.windows(needle_lower.len()).any(|w| {
        w.split_first().is_some_and(|(&b0, tail)| {
            b0.to_ascii_lowercase() == first && tail.iter().zip(rest.iter()).all(|(&a, &b)| a.to_ascii_lowercase() == b)
        })
    })
}

fn entry_matches_needle(entry: &CatalogEntry, needle_lower: &[u8]) -> bool {
    if needle_lower.is_empty() {
        return true;
    }
    contains_ascii_lower_needle(entry.projection.command_id.as_str(), needle_lower)
        || contains_ascii_lower_needle(&entry.projection.help.title, needle_lower)
        || contains_ascii_lower_needle(&entry.projection.help.description, needle_lower)
}

fn fold_matched_indices(matched: &[(usize, &CatalogEntry)]) -> (u64, u64) {
    let mut h1: u64 = 0xcbf2_9ce4_8422_2325;
    let mut h2: u64 = 0x8422_2325_cbf2_9ce4;
    for &(idx, _) in matched {
        let v = idx as u64;
        h1 ^= v;
        h1 = h1.wrapping_mul(0x0000_0100_0000_01b3);
        h2 = h2.rotate_left(13) ^ v.wrapping_mul(0x9e37_79b9_7f4a_7c15);
    }
    (h1, h2)
}

fn format_cursor(
    catalog: &SessionCatalog,
    profile: &ResolvedProfile,
    domain: Option<&str>,
    needle_lower: &[u8],
    matched: &[(usize, &CatalogEntry)],
    offset: usize,
) -> String {
    let (fold_a, fold_b) = fold_matched_indices(matched);
    let mut buf = Vec::with_capacity(96 + profile.name.len() + domain.map_or(0, str::len) + needle_lower.len());
    buf.extend_from_slice(CURSOR_DOMAIN_SEP);
    buf.extend_from_slice(catalog.commands_digest());
    buf.extend_from_slice(&(profile.name.len() as u64).to_le_bytes());
    buf.extend_from_slice(profile.name.as_bytes());
    match domain {
        None => buf.push(0),
        Some(d) => {
            buf.push(1);
            buf.extend_from_slice(&(d.len() as u64).to_le_bytes());
            buf.extend_from_slice(d.as_bytes());
        }
    }
    if needle_lower.is_empty() {
        buf.push(0);
    } else {
        buf.push(1);
        buf.extend_from_slice(&(needle_lower.len() as u64).to_le_bytes());
        buf.extend_from_slice(needle_lower);
    }
    buf.extend_from_slice(&(matched.len() as u64).to_le_bytes());
    buf.extend_from_slice(&fold_a.to_le_bytes());
    buf.extend_from_slice(&fold_b.to_le_bytes());
    buf.extend_from_slice(&(offset as u64).to_le_bytes());

    let digest = digest_bytes(&buf);
    let mut out = String::with_capacity(32);
    let _ = write!(&mut out, "{CURSOR_VERSION}:{offset}:");
    for byte in &digest.0[..CURSOR_TAG_BYTES] {
        let _ = write!(&mut out, "{byte:02x}");
    }
    out
}

fn parse_and_verify_cursor(
    raw: &str,
    catalog: &SessionCatalog,
    profile: &ResolvedProfile,
    domain: Option<&str>,
    needle_lower: &[u8],
    matched: &[(usize, &CatalogEntry)],
) -> Option<usize> {
    if raw.is_empty() || raw.len() > MAX_CURSOR_BYTES || !raw.is_ascii() {
        return None;
    }
    let mut parts = raw.split(':');
    let version = parts.next()?;
    let offset_str = parts.next()?;
    let tag_hex = parts.next()?;
    if parts.next().is_some() {
        return None;
    }
    if version != CURSOR_VERSION {
        return None;
    }
    if offset_str.is_empty() || offset_str.starts_with('0') || !offset_str.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let offset: usize = offset_str.parse().ok()?;
    if offset == 0 || offset % MAX_SEARCH_PAGE_SIZE != 0 || offset >= matched.len() {
        return None;
    }
    if tag_hex.len() != CURSOR_TAG_BYTES * 2 || !tag_hex.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')) {
        return None;
    }
    let expected = format_cursor(catalog, profile, domain, needle_lower, matched, offset);
    if raw == expected {
        Some(offset)
    } else {
        None
    }
}

/// Executes `tools.search_tools@1` against `catalog` and `profile` (`REQ-AUTO.MCP.DISC-001`, `-004`).
///
/// Pass `Some(session.enabled_tools())` inside an MCP session or `None` outside an MCP session
/// (CLI/Python, where every summary reports `enabled: false`).
pub fn search_tools(
    catalog: &SessionCatalog,
    profile: &ResolvedProfile,
    enabled_tools: Option<&BTreeSet<String>>,
    args: &CValue,
) -> Envelope {
    search_tools_counted(catalog, profile, enabled_tools, args, &mut SearchWork::default())
}

/// What a search did, for tests: time depends on the machine, this does not.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SearchWork {
    /// Commands looked at.
    pub commands: usize,
    /// Bytes of ID, title and description that the keyword was looked for in.
    pub searched_bytes: usize,
    /// Matches folded into the tags of cursors.
    pub folded: usize,
    /// Commands put on the page.
    pub listed: usize,
    /// Bytes of names, IDs and titles copied for the page.
    pub copied_bytes: usize,
}

/// [`search_tools`], and what it took.
pub fn search_tools_counted(
    catalog: &SessionCatalog,
    profile: &ResolvedProfile,
    enabled_tools: Option<&BTreeSet<String>>,
    args: &CValue,
    work: &mut SearchWork,
) -> Envelope {
    let CValue::Obj(map) = args else {
        return validation_err(CMD_SEARCH_TOOLS, "arguments must be a JSON object");
    };
    for key in map.keys() {
        if !matches!(key.as_str(), "keyword" | "domain" | "cursor") {
            return validation_err(
                CMD_SEARCH_TOOLS,
                "unknown parameter in tools.search_tools@1, which takes `keyword`, `domain` and `cursor`",
            );
        }
    }

    let keyword: Option<Untrusted> = match map.get("keyword") {
        None | Some(CValue::Null) => None,
        Some(CValue::Str(s)) => Some(Untrusted::new(s.clone())),
        Some(_) => return validation_err(CMD_SEARCH_TOOLS, "`keyword` must be a string or null"),
    };

    let domain: Option<&str> = match map.get("domain") {
        None | Some(CValue::Null) => None,
        Some(CValue::Str(s)) => {
            if !is_valid_domain(s) {
                return validation_err(CMD_SEARCH_TOOLS, "`domain` is not a valid domain name");
            }
            Some(s.as_str())
        }
        Some(_) => return validation_err(CMD_SEARCH_TOOLS, "`domain` must be a string or null"),
    };

    let cursor: Option<&str> = match map.get("cursor") {
        None | Some(CValue::Null) => None,
        Some(CValue::Str(s)) => Some(s.as_str()),
        Some(_) => return validation_err(CMD_SEARCH_TOOLS, "`cursor` must be a string or null"),
    };

    let entries = catalog.entries_by_command();
    let haystacks = catalog.search_haystacks();

    // Fast-path huge keywords without allocating a multi-megabyte lowercased copy when the needle
    // exceeds every searchable field length in the catalog.
    let raw_kw = keyword.as_ref().map_or("", |u| u.text.as_str());
    let max_field_len = catalog.max_search_field_len();
    let keyword_too_long = !raw_kw.is_empty() && raw_kw.len() > max_field_len;

    let needle_str = if raw_kw.is_empty() || keyword_too_long { String::new() } else { raw_kw.to_ascii_lowercase() };
    let needle_lower = needle_str.as_bytes();
    let needle_has_nul = needle_str.as_bytes().contains(&0);

    let matched: Vec<(usize, &CatalogEntry)> = if keyword_too_long {
        Vec::new()
    } else {
        entries
            .iter()
            .zip(haystacks.iter())
            .enumerate()
            .filter_map(|(idx, (entry, haystack))| {
                work.commands = work.commands.saturating_add(1);
                if let Some(d) = domain {
                    if domain_of(&entry.tool.command) != d {
                        return None;
                    }
                }
                if !needle_str.is_empty() {
                    work.searched_bytes = work.searched_bytes.saturating_add(haystack.len());
                    let hit = if !needle_has_nul {
                        haystack.contains(needle_str.as_str())
                    } else {
                        entry_matches_needle(entry, needle_lower)
                    };
                    if !hit {
                        return None;
                    }
                }
                if is_visible_entry(entry, profile) {
                    Some((idx, entry))
                } else {
                    None
                }
            })
            .collect()
    };

    let offset = match cursor {
        None => 0usize,
        Some(raw) => {
            work.folded = work.folded.saturating_add(matched.len());
            match parse_and_verify_cursor(raw, catalog, profile, domain, needle_lower, &matched) {
                Some(off) => off,
                None => {
                    return Envelope::failed(
                        CMD_SEARCH_TOOLS,
                        ErrorCode::BadCursor,
                        "invalid or expired search cursor",
                        None,
                    );
                }
            }
        }
    };

    let end = offset.saturating_add(MAX_SEARCH_PAGE_SIZE).min(matched.len());
    let slice = matched.get(offset..end).unwrap_or(&[]);
    let items: Vec<ToolSummary> = slice
        .iter()
        .map(|(_, entry)| {
            let texts = [entry.tool.name.as_str(), entry.tool.command.as_str(), entry.projection.help.title.as_str()];
            work.copied_bytes = texts.iter().fold(work.copied_bytes, |n, t| n.saturating_add(t.len()));
            ToolSummary {
                tool: entry.tool.name.clone(),
                command: entry.tool.command.clone(),
                title: entry.projection.help.title.clone(),
                side_effect: entry.projection.side_effect,
                enabled: enabled_tools.is_some_and(|set| set.contains(&entry.tool.name)),
            }
        })
        .collect();

    work.listed = items.len();

    let next = if end < matched.len() {
        work.folded = work.folded.saturating_add(matched.len());
        Some(format_cursor(catalog, profile, domain, needle_lower, &matched, end))
    } else {
        None
    };

    Envelope::computed(CMD_SEARCH_TOOLS, SearchPage { items, next }.to_value())
}

// ------------------------------------------------------------------ describe_tool (REQ-002, -003)

/// Executes `tools.describe_tool@1` against `catalog` and `profile` (`REQ-AUTO.MCP.DISC-002`, `-003`).
///
/// Returns the exact `AUTO.MCP.PROJ` [`crate::tools::McpTool::to_value`] representation on hit, or
/// [`unavailable_envelope`] otherwise.
pub fn describe_tool(catalog: &SessionCatalog, profile: &ResolvedProfile, args: &CValue) -> Envelope {
    let CValue::Obj(map) = args else {
        return validation_err(CMD_DESCRIBE_TOOL, "arguments must be a JSON object");
    };
    for key in map.keys() {
        if key != "command" {
            return validation_err(CMD_DESCRIBE_TOOL, "unknown parameter in tools.describe_tool@1, which takes `command`, for example `project.list_features@1`");
        }
    }
    let Some(CValue::Str(raw_command)) = map.get("command") else {
        return validation_err(CMD_DESCRIBE_TOOL, "`command` must be a string");
    };
    let Some(entry) = resolve_visible_command(catalog, profile, raw_command) else {
        return unavailable_envelope(CMD_DESCRIBE_TOOL, catalog, raw_command);
    };
    Envelope::computed(CMD_DESCRIBE_TOOL, entry.tool.to_value())
}

// ------------------------------------------------------------------ invoke_readonly resolution (REQ-005, -006)

/// Resolved outcome of validating and authorizing a `tools.invoke_readonly@1` call before dispatch.
pub(crate) enum ReadonlyTarget<'a> {
    /// Target is visible, served, R0/R1, and non-recursive; ready for target-schema sanitization,
    /// raw-path `admit` gating, and dispatch.
    Allowed { entry: &'a CatalogEntry, inner_args: CValue },
    /// Refused before dispatch (`validation_error`, `not_found`, or `policy_refused`).
    Rejected(Box<Envelope>),
}

/// Validates `{ command, args? }`, applies the D-035 visibility gate, enforces the R0/R1 policy
/// ceiling (CONSTITUTION §3.1, D-007), and blocks recursive `tools.invoke_readonly@1` calls.
pub(crate) fn resolve_invoke_readonly<'a>(
    catalog: &'a SessionCatalog,
    profile: &ResolvedProfile,
    args: &CValue,
) -> ReadonlyTarget<'a> {
    let CValue::Obj(map) = args else {
        return ReadonlyTarget::Rejected(Box::new(validation_err(
            CMD_INVOKE_READONLY,
            "arguments must be a JSON object",
        )));
    };
    for key in map.keys() {
        if !matches!(key.as_str(), "command" | "args") {
            return ReadonlyTarget::Rejected(Box::new(validation_err(
                CMD_INVOKE_READONLY,
                "unknown parameter in tools.invoke_readonly@1, which takes `command` and `args`",
            )));
        }
    }
    let Some(CValue::Str(raw_command)) = map.get("command") else {
        return ReadonlyTarget::Rejected(Box::new(validation_err(CMD_INVOKE_READONLY, "`command` must be a string")));
    };
    let inner_args = match map.get("args") {
        None | Some(CValue::Null) => CValue::Obj(BTreeMap::new()),
        Some(v @ CValue::Obj(_)) => v.clone(),
        Some(_) => {
            return ReadonlyTarget::Rejected(Box::new(validation_err(
                CMD_INVOKE_READONLY,
                "`args` must be a JSON object or null",
            )));
        }
    };

    // Step 1: a command that is not there for an assistant (M1, S1, never, not on mcp, changes the roots, not wired)
    // is refused before its class is looked at.
    let Some(entry) = resolve_visible_command(catalog, profile, raw_command) else {
        return ReadonlyTarget::Rejected(Box::new(unavailable_envelope(CMD_INVOKE_READONLY, catalog, raw_command)));
    };

    // Step 2 (REQ-AUTO.MCP.DISC-006, AC-4, CONSTITUTION §3.1): strictly R0/R1 only.
    if !matches!(entry.projection.side_effect, SideEffect::R0 | SideEffect::R1) {
        let mut details = BTreeMap::new();
        details.insert("command".to_string(), CValue::Str(entry.tool.command.as_str().to_string()));
        details.insert("side_effect".to_string(), CValue::Str(entry.projection.side_effect.as_str().to_string()));
        details.insert("tool".to_string(), CValue::Str(entry.tool.name.clone()));
        return ReadonlyTarget::Rejected(Box::new(Envelope::failed(
            CMD_INVOKE_READONLY,
            ErrorCode::PolicyRefused,
            &format!(
                "command `{}` has side-effect class {}; call the tool `{}` instead (a client that began with initialize enables it first with tools.enable_tools@1)",
                entry.tool.command.as_str(),
                entry.projection.side_effect.as_str(),
                entry.tool.name
            ),
            Some(CValue::Obj(details)),
        )));
    }

    // Step 3: block recursive self-dispatch (tools.invoke_readonly@1 is itself R1).
    if entry.tool.command.as_str() == CMD_INVOKE_READONLY {
        return ReadonlyTarget::Rejected(Box::new(Envelope::failed(
            CMD_INVOKE_READONLY,
            ErrorCode::PolicyRefused,
            "recursive invocation of tools.invoke_readonly@1 is not permitted",
            None,
        )));
    }

    ReadonlyTarget::Allowed { entry, inner_args }
}

// ------------------------------------------------------------------ enable_tools arg parser

/// Validates `tools.enable_tools@1` arguments `{ commands: [string; 1..=16] }`.
pub(crate) fn parse_enable_commands(args: &CValue) -> Result<Vec<&str>, Box<Envelope>> {
    let CValue::Obj(map) = args else {
        return Err(Box::new(validation_err(CMD_ENABLE_TOOLS, "arguments must be a JSON object")));
    };
    for key in map.keys() {
        if key != "commands" {
            return Err(Box::new(validation_err(
                CMD_ENABLE_TOOLS,
                "unknown parameter in tools.enable_tools@1, which takes `commands`, an array of command IDs",
            )));
        }
    }
    let Some(CValue::Arr(items)) = map.get("commands") else {
        return Err(Box::new(validation_err(CMD_ENABLE_TOOLS, "`commands` must be an array of command IDs")));
    };
    if items.is_empty() || items.len() > MAX_ENABLE_BATCH_SIZE {
        return Err(Box::new(validation_err(
            CMD_ENABLE_TOOLS,
            &format!("`commands` must contain between 1 and {MAX_ENABLE_BATCH_SIZE} command IDs"),
        )));
    }
    let mut out = Vec::with_capacity(items.len());
    for item in items {
        let CValue::Str(s) = item else {
            return Err(Box::new(validation_err(CMD_ENABLE_TOOLS, "every entry in `commands` must be a string")));
        };
        out.push(s.as_str());
    }
    Ok(out)
}

// ------------------------------------------------------------------ standalone non-MCP runner (REQ-009, AC-7)

/// Non-MCP runner for the four `tools.*@1` commands (CLI and Python surfaces, `REQ-AUTO.MCP.DISC-009`).
///
/// Selects the profile named by `--server` (defaulting to [`crate::profiles::DEFAULT_PROFILE`] =
/// `"core"`). Runs `search_tools`, `describe_tool`, and `invoke_readonly` against that profile,
/// and refuses `enable_tools` with [`ErrorCode::NoMcpSession`] (`exit 4` on `fid` CLI, `AC-7`).
#[derive(Debug, Clone, Copy)]
pub struct StandaloneDisclosure<'a> {
    profile: &'a ResolvedProfile,
    catalog: &'a SessionCatalog,
}

impl<'a> StandaloneDisclosure<'a> {
    /// Selects `server` (or `"core"` when `None`) from `index` and binds it to `catalog`.
    pub fn select(
        index: &'a ProfileIndex,
        server: Option<&str>,
        catalog: &'a SessionCatalog,
    ) -> Result<Self, ProfileError> {
        let profile = index.select(server)?;
        Ok(Self { profile, catalog })
    }

    /// Creates a standalone runner bound directly to an already-selected profile and catalog.
    pub fn from_profile(profile: &'a ResolvedProfile, catalog: &'a SessionCatalog) -> Self {
        Self { profile, catalog }
    }

    /// Active server profile.
    pub fn profile(&self) -> &'a ResolvedProfile {
        self.profile
    }

    /// Projected tool catalog.
    pub fn catalog(&self) -> &'a SessionCatalog {
        self.catalog
    }

    /// Runs `tools.search_tools@1` outside an MCP session (`enabled` is `false` for all items).
    pub fn search_tools(&self, args: &CValue) -> Envelope {
        search_tools(self.catalog, self.profile, None, args)
    }

    /// Runs `tools.describe_tool@1` outside an MCP session.
    pub fn describe_tool(&self, args: &CValue) -> Envelope {
        describe_tool(self.catalog, self.profile, args)
    }

    /// Runs `tools.enable_tools@1` outside an MCP session: always fails with `no_mcp_session` and
    /// changes nothing (`REQ-AUTO.MCP.DISC-009`, `AC-7`).
    pub fn enable_tools(&self, _args: &CValue) -> Envelope {
        no_mcp_session_envelope()
    }

    /// Runs `tools.invoke_readonly@1` outside an MCP session through the same visibility gate,
    /// R0/R1 check, schema-aware override sanitizer, raw-path `admit` gate, bus adapter, post-call
    /// invariant audit check, and C6 tainting as MCP (`REQ-AUTO.MCP.DISC-005`, `-006`, `-009`).
    pub fn invoke_readonly(
        &self,
        args: &CValue,
        session: &AgentSession,
        bus: &mut dyn McpBus,
        audit: &mut dyn AuditSink,
    ) -> Envelope {
        let (target, inner_args) = match resolve_invoke_readonly(self.catalog, self.profile, args) {
            ReadonlyTarget::Allowed { entry, inner_args } => (entry, inner_args),
            ReadonlyTarget::Rejected(env) => return *env,
        };

        let (cleaned_args, _warnings) =
            strip_override_args_for_schema(&inner_args, Some(target.effective_params_schema()));

        if let Err(root_err) = admit(RootsPrincipalKind::Agent, &target.projection, &cleaned_args) {
            return root_err.to_envelope(target.tool.command.as_str());
        }

        match target.tool.command.as_str() {
            CMD_SEARCH_TOOLS => return self.search_tools(&cleaned_args),
            CMD_DESCRIBE_TOOL => return self.describe_tool(&cleaned_args),
            CMD_ENABLE_TOOLS => return self.enable_tools(&cleaned_args),
            _ => {}
        }

        let inv = EntryInvocation {
            name: &target.tool.name,
            command: &target.tool.command,
            kind: target.tool.kind,
            result_schema: target.result_schema.as_ref(),
        };
        match invoke_entry_tainted(&inv, session, bus, audit, &cleaned_args) {
            Ok(tainted) => tainted.envelope,
            Err(Refusal::InvariantViolated { detail }) => {
                let mut details = BTreeMap::new();
                details.insert("bus_code".to_string(), CValue::Str("internal".to_string()));
                details.insert("bus_reason".to_string(), CValue::Str("invariant_violated".to_string()));
                Envelope::failed(
                    target.tool.command.as_str(),
                    ErrorCode::InternalError,
                    &format!("internal/invariant_violated: {detail}"),
                    Some(CValue::Obj(details)),
                )
            }
            Err(refusal) => Envelope::failed(
                target.tool.command.as_str(),
                refusal.envelope_code(),
                refusal.detail(),
                Some(refusal.to_value()),
            ),
        }
    }

    /// Dispatches any of the four `tools.*@1` commands by canonical command ID; returns `None` if
    /// `command_id` is not one of the four progressive disclosure commands.
    pub fn dispatch(
        &self,
        command_id: &str,
        args: &CValue,
        session: &AgentSession,
        bus: &mut dyn McpBus,
        audit: &mut dyn AuditSink,
    ) -> Option<Envelope> {
        match command_id {
            CMD_SEARCH_TOOLS => Some(self.search_tools(args)),
            CMD_DESCRIBE_TOOL => Some(self.describe_tool(args)),
            CMD_INVOKE_READONLY => Some(self.invoke_readonly(args, session, bus, audit)),
            CMD_ENABLE_TOOLS => Some(self.enable_tools(args)),
            _ => None,
        }
    }
}

// ------------------------------------------------------------------ pure-CValue registry definitions

fn s(v: &str) -> CValue {
    CValue::Str(v.to_string())
}

fn obj<const N: usize>(pairs: [(&str, CValue); N]) -> CValue {
    CValue::Obj(pairs.into_iter().map(|(k, v)| (k.to_string(), v)).collect())
}

fn strs(items: &[&str]) -> CValue {
    CValue::Arr(items.iter().map(|x| s(x)).collect())
}

/// What a command ID is, for a client that has not seen one.
const COMMAND_TEXT: &str = "A command ID as tools_search_tools gives it, such as fit.ls_plane@1.";

/// The schema of a parameter with what it means.
fn told(description: &str, ty: CValue) -> CValue {
    obj([("description", s(description)), ("type", ty)])
}

fn def_value(
    id: &str,
    title: &str,
    description: &str,
    side_effect: &str,
    params_schema: CValue,
    result_schema: CValue,
) -> CValue {
    obj([
        ("algorithms", CValue::Arr(Vec::new())),
        ("cli_bare", CValue::Bool(false)),
        ("description", s(description)),
        ("determinism", s("D0")),
        ("effects", CValue::Arr(Vec::new())),
        ("exposure", strs(&["cli", "mcp", "python"])),
        ("fs_effect", s("none")),
        ("human_only", CValue::Bool(false)),
        ("id", s(id)),
        ("idempotency", s("natural")),
        ("lifecycle", obj([("since", s("2026-12-14")), ("state", s("active"))])),
        ("major", CValue::Num(1.0)),
        ("mcp_projection", s("exposed")),
        ("network", s("none")),
        ("params_schema", params_schema),
        ("preconditions", CValue::Arr(Vec::new())),
        ("result_schema", result_schema),
        ("side_effect", s(side_effect)),
        ("title", s(title)),
        ("undo", s("not_undoable")),
        ("web", s("available")),
    ])
}

fn search_tools_def() -> CValue {
    let params_schema = obj([
        ("additionalProperties", CValue::Bool(false)),
        (
            "properties",
            obj([
                ("cursor", told("The `next` of the page before, for the same search.", strs(&["string", "null"]))),
                ("domain", told("The first part of a command ID, such as fit in fit.ls_plane@1.", strs(&["string", "null"]))),
                (
                    "keyword",
                    obj([
                        (
                            "description",
                            s("One word, or a part of one, in the ID, title or description of a tool, such as cylinder."),
                        ),
                        ("type", strs(&["string", "null"])),
                        ("x-untrusted", CValue::Bool(true)),
                    ]),
                ),
            ]),
        ),
        ("type", s("object")),
    ]);
    let summary_schema = obj([
        ("additionalProperties", CValue::Bool(false)),
        (
            "properties",
            obj([
                ("command", obj([("type", s("string")), ("x-untrusted", CValue::Bool(false))])),
                ("enabled", obj([("type", s("boolean"))])),
                (
                    "side_effect",
                    obj([("enum", strs(&["R0", "R1", "I1", "W1", "W2", "W3", "X1", "D1"])), ("type", s("string"))]),
                ),
                ("title", obj([("type", s("string")), ("x-untrusted", CValue::Bool(false))])),
                ("tool", obj([("type", s("string")), ("x-untrusted", CValue::Bool(false))])),
            ]),
        ),
        ("required", strs(&["command", "enabled", "side_effect", "title", "tool"])),
        ("type", s("object")),
    ]);
    let result_schema = obj([
        ("additionalProperties", CValue::Bool(false)),
        (
            "properties",
            obj([
                ("items", obj([("items", summary_schema), ("type", s("array"))])),
                ("next", obj([("type", strs(&["string", "null"])), ("x-untrusted", CValue::Bool(false))])),
            ]),
        ),
        ("required", strs(&["items", "next"])),
        ("type", s("object")),
    ]);
    def_value(
        "tools.search_tools",
        "Search MCP tools",
        "Search every tool of this program by keyword or domain.",
        "R0",
        params_schema,
        result_schema,
    )
}

fn describe_tool_def() -> CValue {
    let params_schema = obj([
        ("additionalProperties", CValue::Bool(false)),
        ("properties", obj([("command", told(COMMAND_TEXT, s("string")))])),
        ("required", strs(&["command"])),
        ("type", s("object")),
    ]);
    let trusted_json = obj([(
        "oneOf",
        CValue::Arr(vec![
            obj([("type", s("null"))]),
            obj([("type", s("boolean"))]),
            obj([("type", s("integer"))]),
            obj([("type", s("string")), ("x-untrusted", CValue::Bool(false))]),
            obj([("items", obj([("$ref", s("#/$defs/trusted_json"))])), ("type", s("array"))]),
            obj([("additionalProperties", obj([("$ref", s("#/$defs/trusted_json"))])), ("type", s("object"))]),
        ]),
    )]);
    let annotations_schema = obj([
        ("additionalProperties", CValue::Bool(false)),
        (
            "properties",
            obj([
                ("destructive_hint", obj([("type", s("boolean"))])),
                ("open_world_hint", obj([("type", s("boolean"))])),
                ("read_only_hint", obj([("type", s("boolean"))])),
                ("request_only", obj([("type", s("boolean"))])),
            ]),
        ),
        ("required", strs(&["destructive_hint", "open_world_hint", "read_only_hint", "request_only"])),
        ("type", s("object")),
    ]);
    let command_schema = obj([
        ("additionalProperties", CValue::Bool(false)),
        (
            "properties",
            obj([
                ("command_id", obj([("type", s("string")), ("x-untrusted", CValue::Bool(false))])),
                ("major", obj([("type", s("integer"))])),
            ]),
        ),
        ("required", strs(&["command_id", "major"])),
        ("type", s("object")),
    ]);
    let trusted_obj =
        obj([("additionalProperties", obj([("$ref", s("#/$defs/trusted_json"))])), ("type", s("object"))]);
    let result_schema = obj([
        ("$defs", obj([("trusted_json", trusted_json)])),
        ("additionalProperties", CValue::Bool(false)),
        (
            "properties",
            obj([
                ("annotations", annotations_schema),
                ("command", command_schema),
                ("description", obj([("type", s("string")), ("x-untrusted", CValue::Bool(false))])),
                ("input_schema", trusted_obj.clone()),
                ("name", obj([("type", s("string")), ("x-untrusted", CValue::Bool(false))])),
                ("output_schema", trusted_obj),
                ("title", obj([("type", s("string")), ("x-untrusted", CValue::Bool(false))])),
            ]),
        ),
        (
            "required",
            strs(&["annotations", "command", "description", "input_schema", "name", "output_schema", "title"]),
        ),
        ("type", s("object")),
    ]);
    def_value(
        "tools.describe_tool",
        "Describe MCP tool",
        "Describe one MCP tool: its parameters, result and side effects.",
        "R0",
        params_schema,
        result_schema,
    )
}

fn invoke_readonly_def() -> CValue {
    let params_schema = obj([
        ("additionalProperties", CValue::Bool(false)),
        (
            "properties",
            obj([
                (
                    "args",
                    told("The command's own parameters, as tools_describe_tool shows them.", strs(&["object", "null"])),
                ),
                ("command", told(COMMAND_TEXT, s("string"))),
            ]),
        ),
        ("required", strs(&["command"])),
        ("type", s("object")),
    ]);
    let result_schema = obj([("type", s("object"))]);
    def_value(
        "tools.invoke_readonly",
        "Invoke read-only command",
        "Invoke a served R0 or R1 command by command ID through the session adapter.",
        "R1",
        params_schema,
        result_schema,
    )
}

fn enable_tools_def() -> CValue {
    let params_schema = obj([
        ("additionalProperties", CValue::Bool(false)),
        (
            "properties",
            obj([(
                "commands",
                obj([
                    ("items", told(COMMAND_TEXT, s("string"))),
                    ("maxItems", CValue::Num(MAX_ENABLE_BATCH_SIZE as f64)),
                    ("minItems", CValue::Num(1.0)),
                    ("type", s("array")),
                ]),
            )]),
        ),
        ("required", strs(&["commands"])),
        ("type", s("object")),
    ]);
    let result_schema = obj([
        ("additionalProperties", CValue::Bool(false)),
        (
            "properties",
            obj([(
                "enabled",
                obj([
                    ("items", obj([("type", s("string")), ("x-untrusted", CValue::Bool(false))])),
                    ("type", s("array")),
                ]),
            )]),
        ),
        ("required", strs(&["enabled"])),
        ("type", s("object")),
    ]);
    def_value(
        "tools.enable_tools",
        "Enable MCP tools",
        "Enable commands as named MCP tools for the current session.",
        "R0",
        params_schema,
        result_schema,
    )
}

/// Pure-`CValue` registry definitions (`CORE.REG.DEF.FIELD`) for all four progressive disclosure
/// commands in canonical `(id, major)` order: `tools.describe_tool@1`, `tools.enable_tools@1`,
/// `tools.invoke_readonly@1`, and `tools.search_tools@1`.
///
/// Expressed without linking `fid-registry` so `fid-mcp` preserves `[surfaces]` isolation
/// (`lint-allowlist.toml`). Each returned value round-trips cleanly through
/// `fid_registry::CommandDef::from_value`.
pub fn command_def_values() -> Vec<CValue> {
    vec![describe_tool_def(), enable_tools_def(), invoke_readonly_def(), search_tools_def()]
}

/// Same four definitions as [`command_def_values`], each stamped with its canonical SHA-256
/// `definition_digest` ready for inclusion in a `fid_surface::project`-compatible manifest.
pub fn manifest_command_values() -> Vec<CValue> {
    command_def_values()
        .into_iter()
        .filter_map(|def| {
            let dig = canon_digest(&def).ok()?;
            let CValue::Obj(mut map) = def else {
                return None;
            };
            map.insert("definition_digest".to_string(), CValue::Str(dig.to_string()));
            Some(CValue::Obj(map))
        })
        .collect()
}

/// Returns `true` if `command_id` is one of the four `AUTO.MCP.DISC` disclosure commands.
pub fn is_disclosure_command(command_id: &str) -> bool {
    matches!(command_id, CMD_SEARCH_TOOLS | CMD_DESCRIBE_TOOL | CMD_INVOKE_READONLY | CMD_ENABLE_TOOLS)
}

/// Authoritative `result_schema` for the local disclosure commands (`tools.search_tools@1`,
/// `tools.describe_tool@1`, `tools.enable_tools@1`) used as fallback when a catalog entry was
/// built without full manifest schemas.
pub(crate) fn default_result_schema(command_id: &str) -> Option<CValue> {
    let def = match command_id {
        CMD_SEARCH_TOOLS => search_tools_def(),
        CMD_DESCRIBE_TOOL => describe_tool_def(),
        CMD_ENABLE_TOOLS => enable_tools_def(),
        _ => return None,
    };
    let CValue::Obj(mut map) = def else {
        return None;
    };
    map.remove("result_schema")
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;

    #[test]
    fn ascii_case_fold_search_is_utf8_safe_and_exact() {
        assert!(contains_ascii_lower_needle("demo.set_offset@1", b"offset"));
        assert!(contains_ascii_lower_needle("Set Probe OFFSET", b"offset"));
        assert!(!contains_ascii_lower_needle("short", b"longer_needle"));
        assert!(contains_ascii_lower_needle("anything", b""));
        assert!(contains_ascii_lower_needle("caf\u{00e9} OFFSET", b"offset"));
        // Non-ASCII stays exact (no locale-dependent Unicode folding).
        assert!(!contains_ascii_lower_needle("\u{00c9}", "\u{00e9}".as_bytes()));
    }

    #[test]
    fn command_defs_have_valid_digests() {
        let raw = command_def_values();
        let stamped = manifest_command_values();
        assert_eq!(raw.len(), 4);
        assert_eq!(stamped.len(), 4);
        for item in &stamped {
            assert!(matches!(
                item,
                CValue::Obj(o) if matches!(o.get("definition_digest"), Some(CValue::Str(d)) if d.starts_with("sha256:"))
            ));
        }
    }
}
