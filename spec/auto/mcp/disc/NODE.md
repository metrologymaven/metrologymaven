---
id: AUTO.MCP.DISC
title: Progressive disclosure tools
level: 3
parent: AUTO.MCP
kind: feature
status: leaf
phase: P0
size: M
owners: []
claimed_by:
satisfies: [REQ-AUTO.MCP-005]
covers: []
depends_on: [AUTO.MCP.PROJ, AUTO.MCP.SESS, AUTO.MCP.SRV, CORE.REG]
side_effect: [R0, R0, R1, R0]
determinism: D0
cli: [fid tools search-tools, fid tools describe-tool, fid tools invoke-readonly, fid tools enable-tools]
mcp: [tools_search_tools, tools_describe_tool, tools_invoke_readonly, tools_enable_tools]
journal: [tools.search_tools@1, tools.describe_tool@1, tools.invoke_readonly@1, tools.enable_tools@1]
updated: 2026-12-23
---

# AUTO.MCP.DISC: Progressive disclosure tools

## Purpose

Makes every projectable command of the program reachable even though at most 15 tools are listed up front and a profile lists only its own (D-070 point 4). Four generated registry commands in the `tools` domain let an agent search and describe the commands, call R0 and R1 commands through a "describe, then invoke by command ID" dispatcher (allowed for R0/R1 only, CONSTITUTION §3.1), and enable the named tools of W1, W2 and request-only commands in its session, which the server announces with the MCP list-changed notification. These four commands are always on every profile's front door (`AUTO.MCP.SRV`).

## Scope

**In:**
- `tools.search_tools@1`, `tools.describe_tool@1`, `tools.invoke_readonly@1`, `tools.enable_tools@1`: definitions, handlers and their filtering by profile and class
- The session's enabled-tool set and its cap
- Sending `notifications/tools/list_changed` after enabling
- Behaviour of the four commands outside an MCP session (CLI, Python)

**Out:**
- Tool definitions and the call adapter (`AUTO.MCP.PROJ`)
- Profiles and front-door lists (`AUTO.MCP.SRV`)
- Session state, transport and principal (`AUTO.MCP.SESS`)
- Untrusted marking of returned strings (`AUTO.MCP.TAINT`)

## Requirements

- **REQ-AUTO.MCP.DISC-001** When `tools.search_tools@1` runs with a keyword, a domain or both, it shall return the matching commands that any profile of the program serves, each with tool name, title, side-effect class and whether it is enabled in the session, ordered by command ID, at most 50 per page with a continuation cursor.
- **REQ-AUTO.MCP.DISC-002** When `tools.describe_tool@1` names a command that any profile serves, it shall return that command's full MCP tool definition as `AUTO.MCP.PROJ` emits it.
- **REQ-AUTO.MCP.DISC-003** If a command that does not exist is named to `tools.describe_tool@1`, `tools.enable_tools@1` or `tools.invoke_readonly@1`, then the call shall fail with `not_found` and a fixed message that repeats nothing of the request; if the command exists and is not there for an assistant (class M1 or S1, kept back by the registry, changes the approved folders, or not carried out by this version), then the call shall fail with a message that says which of these it is. A call by tool name shall be refused in the same way, and if only `tools.enable_tools@1` is missing, the message shall say so.
- **REQ-AUTO.MCP.DISC-004** `tools.search_tools@1` shall never return a command of class M1 or S1, one that the registry keeps back, or one that this version cannot carry out.
- **REQ-AUTO.MCP.DISC-005** When `tools.invoke_readonly@1` names a served command of class R0 or R1, it shall invoke that command through the same adapter, principal and argument checks as its named tool and return that command's envelope.
- **REQ-AUTO.MCP.DISC-006** If `tools.invoke_readonly@1` names a served command of any class other than R0 or R1, then it shall fail with `policy_refused`, invoke nothing, and name the tool to enable instead.
- **REQ-AUTO.MCP.DISC-007** When a handshake client's `tools.enable_tools@1` names served commands, the server shall add their tools to the session's enabled set and send one `notifications/tools/list_changed`, and the next `tools/list` shall contain them.
- **REQ-AUTO.MCP.DISC-008** If enabling would take the session above 64 [unverified] enabled tools beyond the front door, then `tools.enable_tools@1` shall fail with `tool_cap_reached`, enable none of the requested tools, and name the cap.
- **REQ-AUTO.MCP.DISC-009** When `tools.enable_tools@1` is invoked outside an MCP session (CLI, Python, or MCP revision 2026-07-28, which has none), it shall fail with `no_mcp_session` and change nothing; the other three commands shall work there against the profile given by `--server` or the `core` profile.

- **REQ-AUTO.MCP.DISC-011** When `tools.list_domains@1` runs, it shall return every domain that has a tool this version can carry out, with one line on what it is for and the number of those tools, whatever the profile.
- **REQ-AUTO.MCP.DISC-010** By revision 2026-07-28, `tools/list` shall hold every served tool except `tools_enable_tools`, or only the front door if the operator asked for that, and a served tool shall be callable by name whether listed or not.

## Acceptance criteria

- **AC-1** Given fixture manifest `fixtures/manifest/min-classes.json` and profile `fixtures/mcp/profiles/core.toml` on the fake bus, when an MCP test client calls `tools_search_tools { keyword: "offset" }`, then it receives `demo.set_offset@1` and `demo.show_offset@1` with classes W2 and R0, and nothing of class M1, S1 or A0.
- **AC-2** (error path) Given `tools_describe_tool`, `tools_enable_tools` and `tools_invoke_readonly` for commands of class M1 and S1, one kept back, one that changes the approved folders and one that does not exist, then all calls fail, the one that does not exist with `not_found` and the others with `policy_refused` and their reason, and the bus receives nothing; given a command that only another profile serves, then it can be described, enabled and called; given one that this version cannot carry out, then the calls fail with `precondition_failed` and say so.
- **AC-3** Given `tools_invoke_readonly { command: "demo.show_offset@1", args: {..} }`, then the fake bus receives `demo.show_offset@1` with the session's agent principal and the result equals calling the named tool directly.
- **AC-4** (error path) Given `tools_invoke_readonly` for `demo.set_offset@1` (W2), then it fails with `policy_refused` naming `demo_set_offset`, and the fake bus receives nothing.
- **AC-5** Given `tools_enable_tools { commands: ["demo.set_offset@1"] }`, then the client receives one `notifications/tools/list_changed` and the next `tools/list` contains `demo_set_offset`.
- **AC-6** (error path) Given a session with 64 enabled tools, when one more is requested, then `tool_cap_reached`, the enabled set is unchanged and no notification is sent.
- **AC-7** Given `fid tools enable-tools --commands demo.set_offset@1 --json` on the CLI, then outcome `failed` with `no_mcp_session` and exit 4; `fid tools search-tools --keyword offset --json` succeeds.
- **AC-9** Given a request by revision 2026-07-28, then `tools_enable_tools` fails with `no_mcp_session`, `demo_set_offset` can be called without it, an M1 name and an unknown one give -32602 with the reason, and every tool that is not listed can be called too.
- **AC-10** Given a client that starts `fid mcp` with no `--server` and reads nothing but the answers of the server, then it gets from two files in an approved folder to a report as PDF; given calls outside the approved folders, then they are refused with the same code and words with `--server inspect` and without it, and nothing is written; the same way to the report holds for a client of revision 2026-07-28 that calls only what is listed.
- **AC-8** (determinism) Given the same manifest, profile and query, two searches return byte-identical results.

## Design

- **Registry command(s):**
  - `tools.search_tools@1` (R0): `keyword: Option<Untrusted<String>>`, `domain: Option<DomainName>`, `cursor: Option<Cursor>` → `{ items: Vec<ToolSummary>, next: Option<Cursor> }`.
  - `tools.describe_tool@1` (R0): `command: CommandRef` → `McpTool`.
  - `tools.invoke_readonly@1` (R1): `command: CommandRef`, `args: Json` → the invoked command's envelope.
  - `tools.enable_tools@1` (R0; changes only ephemeral session state, never document, record or configuration state): `commands: Vec<CommandRef>` (1..16) → `{ enabled: Vec<ToolName> }`.
  - Reads (R0/R1) go to the Activity Log only, per D-031.
- **Data structures:** `ToolSummary { tool, command, title, side_effect, enabled }`; the session's `enabled_tools: BTreeSet<ToolName>` lives in `AUTO.MCP.SESS`'s `Session`.
- **Algorithm:** every handler first filters the projection by "served by any profile" and `projection != none`; search matches keyword case-insensitively against command ID, title and help summary with a fixed ASCII case fold; one function gives the answer for every command that is not there (`unavailable_envelope`), and the bus alone decides what a command may do.
- **Errors:** `not_found`, `policy_refused`, `tool_cap_reached`, `no_mcp_session`, `bad_cursor`.
- **Determinism:** D0 for search and describe; dispatcher results inherit the invoked command's class.
- **Performance budget:** search over 5,000 commands < 20 ms, not measured on reference hardware. The test counts the work instead (commands looked at, bytes searched, bytes copied for a page) and only prints the time: on a loaded machine a debug build took 38 ms.
- **Crate:** `fid-mcp` (module `disclosure`); commands registered from this crate.

## Test fixtures

`fixtures/manifest/min-classes.json` extended with `demo.show_offset@1` (R0) and the four `tools.*` commands; `fixtures/mcp/profiles/core.toml` and `inspect.toml` from `AUTO.MCP.SRV`; fake bus; MCP test client from `AUTO.MCP.SESS` tests.

## Build prompt

> In crate `fid-mcp`, add module `disclosure` and register four commands in domain `tools`: `tools.search_tools@1` (R0; keyword/domain search over the projectable commands of every profile; 50 per page with cursor; returns tool, command, title, class, enabled flag), `tools.describe_tool@1` (R0; returns the `McpTool` that `AUTO.MCP.PROJ` emits), `tools.invoke_readonly@1` (R1; dispatches only R0/R1 served commands through the same adapter, principal and raw-path gate as the named tool; any other class → `policy_refused` naming the tool to enable, nothing invoked), `tools.enable_tools@1` (R0; adds up to 16 served tools per call to the session's enabled set, cap 64 beyond the front door → `tool_cap_reached` and nothing enabled; sends one `notifications/tools/list_changed`; for handshake clients only). A client of revision 2026-07-28 gets every served tool from `tools/list`, or the front door with `--tools front-door`, and `enable_tools` fails there with `no_mcp_session` (D-070 point 4). A command that does not exist fails with `not_found`; M1, S1 and other commands that are kept back fail with the reason; none of them appears in search. Outside an MCP session `enable_tools` fails with `no_mcp_session`; the others use the `--server` profile or `core`. CLI and Python surfaces are generated as for every command. Acceptance: AC-1..AC-8 with the fixtures above. Constraints: no panic, no `unsafe`, deny `unwrap`/`expect`/`panic`/`todo`/`unimplemented`/`unreachable`; the dispatcher is R0/R1 only (CONSTITUTION §3.1); keyword input is untrusted text (C6); reads are journaled only to the Activity Log (D-031).

## Open questions

- **Decided on 2026-12-23 and withdrawn for lack of time; not built:** a starting list of about 30 tools and 60 kB for every client, with the straight way from a file to a report in it. Today a handshake client sees 6 tools, and one of 2026-07-28 sees 159 with `core` and 342 with `inspect` (925 kB, of which more than half are output schemas; without them the 30 or so tools of such a list take about 43 kB). `MAX_FRONT_DOOR` is 15.
- **A dispatcher for writing** (`tools.invoke_write@1`) belongs to that list. CONSTITUTION §3.1 allows a dispatcher for R0 and R1 only, so it needs an amendment of D-007 first. Proposal: only for commands of W1 and W2 that take nothing away and stay on the computer, so that its own marks are true; every other command by its own tool.
- **What 2026-07-28 says of a tool that is not listed:** nothing (specification, `server/tools`, read on 2026-12-23): an unknown tool is -32602, and whether a client may call one that `tools/list` did not return is not stated. That some clients let their model call only what is listed is an assumption.
- **`destructiveHint`:** the last commit of this branch takes it off commands that the journal can undo. It is unfinished: its own tests pass over all commands, the fixtures of the MCP server and `AUTO.SURF.PROJ` REQ-010 were not looked at, and nobody has reviewed it.
- **From the review, open:** bridge mode does not name the approved folders; a setting of folders that cannot be read is told as "no folder is approved" (`Roots::refusal`); the report exports take the folder and the name apart, which the sentence on file names does not say; no test in `fid-compose` for bridge mode, a read-only project, W3 and X1 under the default profile.
- **Trial with a fresh assistant (2026-12-23, build 9585a7e66):** it got from two files to the PDF in about 105 calls, 27 of them failed. Aim for the next one: at most 30 calls and 3 failures, and the PDF says where the deviation is. In the way were: a dry run of an import that commits an entry, an import that does not say the ID of what it made, `report.add_block` that names neither its schema nor its kinds, and descriptions in the words of the command line.
- **AC-7 is not met:** `fid tools ...` does not exist. The four commands are only in the surface that `fid mcp` builds for itself; the command line needs them in the workspace registry, which changes the manifest digest. `StandaloneDisclosure` has the behaviour. All other criteria have passing tests, so `built_in` waits for this one.
- Domain name `tools` is chosen here (the `mcp` name would collide with the `fid mcp` host subcommand, and `agent` is the AGENT domain's namespace). `CORE.REG` should confirm no other node claims `tools`.
- Cross-domain: `registry.list_commands@1` and `registry.describe_command@1` (`CORE.REG.QRY`, R0) are themselves exposed on MCP and return M1, S1 and A0 commands, which conflicts with REQ-AUTO.MCP-002 ("no server shall list or describe" them). Either `CORE.REG.QRY` filters by principal kind or `AUTO.MCP.SRV` profiles must exclude the `registry` domain; this node does not reuse them.
- Client support for list-changed notifications varies [unverified]; for clients without it, the agent must reconnect to see enabled tools. A W1/W2 dispatcher fallback is not offered (CONSTITUTION §3.1).

## Children

_Leaf: none._
