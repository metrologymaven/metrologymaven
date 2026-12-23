---
id: AUTO.MCP.PROJ
title: Class-based tool projection and request-only tools
level: 3
parent: AUTO.MCP
kind: task
status: leaf
phase: P0
size: M
owners: []
claimed_by:
built_in: [fid-mcp]
built_pr: 348
satisfies: [REQ-AUTO.MCP-001, REQ-AUTO.MCP-002, REQ-AUTO.MCP-003, REQ-AUTO.MCP-004, REQ-AUTO.MCP-010]
covers: []
depends_on: [AUTO.SURF.PROJ, AUTO.SURF.GEN, CORE.BUS]
side_effect: R0
determinism: D0
cli: []
mcp: []
journal: []
updated: 2026-12-22
---

# AUTO.MCP.PROJ: Class-based tool projection and request-only tools

## Purpose

The MCP emitter and the invocation rule behind every MCP tool. It turns each projectable command into a tool definition (name, description, input schema, result schema), never emits M1 or S1 commands, says truthfully what each tool does (D-072), and invokes every tool through the bus on the MCP channel so that the bus routes W2 commits to the agent branch. It also enforces D-008 at generation time: the only motion-related tools are the hold request and read-only status.

## Scope

**In:**
- MCP `SurfaceEmitter` (surface `mcp`): `mcp-tools.json` and `surface-index.json`
- Tool descriptions generated from registry help text; request-only wording from a fixed template
- Generation-time motion allowlist check (D-008)
- Invocation adapter: tool call → bus invocation on the MCP channel

**Out:**
- Which server lists which tools (`AUTO.MCP.SRV`), disclosure (`AUTO.MCP.DISC`)
- Session, transport and jobs (`AUTO.MCP.SESS`)
- Filing requests and branch routing (`CORE.BUS`, REQ-CORE.BUS-005 and -006)
- The request inbox (`VIZ.INBOX`)

## Requirements

- **REQ-AUTO.MCP.PROJ-001** The emitter shall write one tool definition per command major whose projection is `exposed`, `named` or `request_only`, named exactly as `AUTO.SURF.PROJ` derives it.
- **REQ-AUTO.MCP.PROJ-002** The emitter shall write no tool definition, description or schema for any command whose class is M1 or S1, or that declares `never`.
- **REQ-AUTO.MCP.PROJ-003** If any command that creates, approves or releases a motion run ticket would be emitted, other than the hold request and R0 status queries, then generation shall fail with `motion_tool_forbidden` naming the command.
- **REQ-AUTO.MCP.PROJ-004** The description of the tool of `request.file_request@1` shall state that calling it leaves a request and that the command does not run.
- **REQ-AUTO.MCP.PROJ-005** When a tool is called, the adapter shall invoke its command through the bus on the MCP channel with the session's agent principal, and shall return the bus envelope (including `request_filed` with a request ID for request-only tools).
- **REQ-AUTO.MCP.PROJ-006** The texts of a tool, those of its parameters too, shall be built only from the registry's texts and fixed project-authored templates.
- **REQ-AUTO.MCP.PROJ-007** The input schema of a tool shall give for each parameter, and for each member and element inside it, the description and the limits on its values that the registry declares.
- **REQ-AUTO.MCP.PROJ-008** Where the registry declares a unit for a number, the input schema shall name that unit in the number's description.
- **REQ-AUTO.MCP.PROJ-009** If a text or an allowed value of a parameter holds a character that no tool text may hold, then generation shall fail with `forbidden_character` naming the command.
- **REQ-AUTO.MCP.PROJ-010** Every tool shall carry `readOnlyHint`, `destructiveHint` and `openWorldHint` as `AUTO.SURF.PROJ` gives them, each written out also when it is the default of the protocol.

## Acceptance criteria

- **AC-1** Given fixture `fixtures/manifest/min-classes.json`, when surfaces are generated, then `mcp-tools.json` lists tools for R0, R1, I1, W1, W2, W3, X1 and D1 commands and none for M1, S1 or A0, and equals the golden file.
- **AC-2** (error path) Given fixture `fixtures/manifest/motion-request.json` declaring `cmm.request_run@1` as a request-only command with a run-ticket effect, when generation runs, then it fails with `motion_tool_forbidden` naming it; `cmm.request_hold@1` alone passes.
- **AC-3** Given the fake bus and the fixture command `request.file_request@1`, when its tool is called, then the bus receives channel `mcp`, principal kind `agent`, and the tool result is an envelope with outcome `request_filed` and a request ID; the tool of the W3 command `demo.release_plan@1` is a direct one.
- **AC-4** Given the W2 fixture command `demo.set_offset@1`, when called on the in-process bus test harness, then the commit lands on the session's agent branch and the main branch head is unchanged.
- **AC-5** Given the request-only tool definition, then its description contains the fixed request-only sentence.
- **AC-6** Given `fixtures/manifest/params-described.json`, then the emitted tools equal those that the reference generator makes from the same bytes: descriptions, `enum`, `pattern`, lengths and counts, members and elements at every depth, and no keyword that only the program reads (`x-ref`, `x-untrusted`, `x-ui`, `x-extensions`, `path_like`).
- **AC-7** Given a quantity parameter with a unit and bounds, then its description has the registry's text, how to write the literal, and the bounds with their unit. Given a list of numbers with a unit, then the description of the element names the unit in which a plain number counts.
- **AC-8** (error path) Given a bidi character in a parameter's description, in an allowed value, and in the name of a member two levels down, then each fails with `forbidden_character`.
- **AC-9** Given the workspace registry, then every allowed value and every bound of a listed tool's input schema is one that the registry declares at the same place, and no unit is named that the registry does not declare.

## Design

- **Registry command(s):** none of its own.
- **Data structures:** `McpTool { name, title, description, input_schema, output_schema, annotations: { read_only_hint, destructive_hint, open_world_hint, request_only }, command: CommandRef }`. Annotations: `read_only_hint` true for R0 and R1.
- **Algorithm:** filter projection by class; JSON Schema from parameter specs (quantities as `{value: string, unit: string}`; the descriptions and limits of the declared schema, copied by an allow-list of keywords); motion check by declared effects (`run_ticket.create|approve|release`) against the allowlist `{cmm.request_hold@1}` plus R0 commands.
- **Errors:** `motion_tool_forbidden`, `schema_unrepresentable`; the build adds `forbidden_character` (a tool text holds a `REASON_FORBIDDEN_RANGES` code point) and `serialise_failed` (the tool list has no canonical JSON form).
- **Determinism:** D0 for emitted files.
- **Performance budget:** generation for 5,000 commands < 2 s [unverified until measured].
- **Crate:** `fid-mcp`

## Test fixtures

`fixtures/manifest/min-classes.json` (with `demo.release_plan@1` W3 and `demo.set_offset@1` W2), `fixtures/manifest/motion-request.json`; `fixtures/manifest/params-described.json`; golden `fixtures/mcp/min-classes.tools.json` and `fixtures/mcp/params-described.tools.json`; in-process bus harness from `CORE.BUS` tests.

## Build prompt

> In crate `fid-mcp`, implement the MCP surface emitter and tool-call adapter. From the `fid-surface` projection, emit a tool for every command whose MCP projection is `exposed`, `named` or `request_only` (name as derived, description from registry help text, JSON Schema input and output; quantities as `{value: string, unit: string}`), and nothing for M1, S1 or A0. Request-only tools get a fixed sentence saying the call files a request for a human. Fail generation with `motion_tool_forbidden` if any command declaring a run-ticket create, approve or release effect would be emitted, except `cmm.request_hold@1` and R0 status queries (D-008: agents may not file run requests over MCP). Write `mcp-tools.json` and `surface-index.json`. At run time, map each tool call to a bus invocation on channel `mcp` with the session's agent principal and return the bus envelope. Acceptance: golden tool list for `fixtures/manifest/min-classes.json`; motion check; `request_filed` for W3; W2 commit on the agent branch. Constraints: no panic, no `unsafe`, deny `unwrap`/`expect`/`panic`/`todo`/`unimplemented`/`unreachable`; no hand-written tool names or aliases; no standards text in descriptions.

## Open questions

- **D-072 (2026-12-22).** No class makes a tool request-only any more; the only such tool is that of `request.file_request@1`. Notes below that say otherwise tell how it was before.
- **Revise for D-036/D-037 (accepted 2026-11-17):** project `cmm.request_run@1` to agents as a named tool that the bus accepts only for H1-approved programs within envelope (D-008 as amended by D-037).
- The run-ticket effect names depend on `CMM.EXEC` declarations; the allowlist is keyed on declared effects so it follows whatever CMM declares.
- **Built in `fid-mcp`; what is left.** AC-1, AC-2, AC-3 and AC-5 are built and tested; the emitter is registered in `fid-surface-gen` and writes `mcp/mcp-tools.json` (header as its `_header` member) and `mcp/surface-index.json`. AC-4 (the W2 commit lands on the agent branch, main unchanged) needs `CORE.BUS.PIPE.STAGE` and `CORE.BUS.ROUTE`, not built: the adapter side is built (the call reaches the real authorise stage on channel `mcp` as the session's agent and is let through). The fixture commands `demo.release_plan@1` and `demo.set_offset@1` live in `fixtures/mcp/calls.json`, not in `min-classes.json`, whose bytes `AUTO.SURF.PROJ` and `AUTO.SURF.GEN` goldens pin.
- **Agreement with the bus.** Which tool is listed is the bus's own rule (`CORE.BUS.POL.PROJ` `mcp_projection`): the stricter of the declared projection and the class ceiling, and none without `mcp` in `exposure`. `fid-surface` now carries `exposure` for this. Tests compare the two for every command of the workspace registry and for every class, declared projection, `human_only` and exposure.
- **Stricter declarations (resolved).** `AUTO.SURF.PROJ` used to refuse a declaration stricter than the class table (`request.reject_request@1`, W1, `human_only`, `never`) with `projection_mismatch`, so `gen-surfaces` on the workspace manifest emitted no MCP tools. #353 fixed that in `AUTO.SURF.PROJ`; the projection now takes the stricter one, as the bus does.
- **Registry text is trusted today.** Tool titles and descriptions come from registry help text, which is project-authored now. Before plugin-declared commands arrive, registry descriptions need `Untrusted` handling (C6) on their way into tool definitions.
- **Variation selectors.** The shared `REASON_FORBIDDEN_RANGES` table (#328) does not cover variation selectors (general category Mn, U+FE00..U+FE0F, U+E0100..U+E01EF); joint follow-up with `CORE.BUS.POL.PROJ`, so the two tables stay one.
- **The bus is the only gate.** The adapter's post-call check for request-only tools detects a bus that ran one; it cannot prevent it. It reports a `Violation` at error severity to an `AuditSink` (for `AUTO.MCP.SESS` to log and keep) and answers `internal/invariant_violated`.
- **Parameter texts.** The surface projection keeps each property as declared (`ParamSpec::schema`); the emitter copies the keywords that a client can use and leaves the rest out. The bus checks every call against the registry's own schema, which may ask for more. It asks for less in one point: it takes a `{value, unit}` literal for a number inside a list too, which the tool's schema does not show. A parameter that refers to a definition elsewhere (`$ref`) shows its text and nothing of its shape.
- **What the registry does not say.** Many parameters have no description in the registry. That is for the owner of each command to add; no text is made up here.
- Tool texts holding a control, bidi or other `REASON_FORBIDDEN_RANGES` character fail generation (`forbidden_character`); nothing is stripped.

## Children

_Leaf: none._
