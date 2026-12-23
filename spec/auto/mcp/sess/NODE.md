---
id: AUTO.MCP.SESS
title: MCP session, stdio transport, principal binding and jobs
level: 3
parent: AUTO.MCP
kind: task
status: leaf
phase: P0
size: M
owners: []
claimed_by:
satisfies: [REQ-AUTO.MCP-009, REQ-AUTO.MCP-011, REQ-AUTO.MCP-013]
covers: []
depends_on: [AUTO.MCP.PROJ, AUTO.SURF.JOBS, CORE.BUS]
side_effect: R0
determinism: N
cli: [fid mcp]
mcp: []
journal: []
updated: 2026-12-22
---

# AUTO.MCP.SESS: MCP session, stdio transport, principal binding and jobs

## Purpose

The MCP server runtime: the stdio transport, revision 2026-07-28 per request and the handshake of older clients, binding exactly one agent principal to the process, mapping long-running tool calls onto CORE jobs with MCP progress and cancellation notifications, and returning honest `not_run` / `no_reply` outcomes. Binding the principal to the process is right only for stdio, where one client starts the process and is the only one on its pipes. Any other transport has to authenticate each request and bind the principal to that, and needs a decision of its own (D-070).

## Scope

**In:**
- JSON-RPC over stdio framing, revision 2026-07-28 per request, and the MCP initialise handshake
- Session object: agent principal, profile, enabled-tool list, agent branch
- Principal binding from the process (stdio only); ignoring principal, role or approval claims in arguments
- Long-running tools: job handle in the result, progress notifications, cancellation notification → job cancel
- Bounded message sizes

**Out:**
- Tool definitions and invocation mapping (`AUTO.MCP.PROJ`)
- Modes (`AUTO.MCP.MODES`)
- Other transports: they need a decision and must not reuse the binding to the process

## Requirements

- **REQ-AUTO.MCP.SESS-001** At process start, the server shall bind one agent principal whose identity combines the configured agent name and a fresh UUIDv7, and shall use it for every tool call of every client revision.
- **REQ-AUTO.MCP.SESS-002** If a tool argument carries a field named like a principal, role, approval or branch override, then the server shall drop it before invocation and add a warning to the result.
- **REQ-AUTO.MCP.SESS-003** When a tool's command is declared long-running and the bus reports jobs, the server shall return within 1 s [unverified] a result holding the job ID and outcome `accepted` to a handshake client, and shall send MCP progress notifications for the job when the client supplied a progress token.
- **REQ-AUTO.MCP.SESS-004** When a handshake client cancels a request with a running job, the server shall request cancellation of that job and report its final state.
- **REQ-AUTO.MCP.SESS-005** If the server stops waiting for a bus reply, then it shall return the `not_run` or `no_reply` outcome from `AUTO.SURF.JOBS` and never a success.
- **REQ-AUTO.MCP.SESS-006** If an incoming message exceeds 4 MiB [unverified] or is not valid JSON-RPC, then the server shall answer with a JSON-RPC error and keep the session alive.
- **REQ-AUTO.MCP.SESS-007** When a request states a protocol version in its `_meta`, the server shall answer it by the rules of revision 2026-07-28 and shall take no part of the answer from an earlier request, other than what commands changed in the project and the warning of REQ-016.
- **REQ-AUTO.MCP.SESS-008** If a request states only one of the protocol version and the client capabilities, or states neither and no handshake came before it, then the server shall answer -32602 naming the revisions it speaks; if it states another version, then the server shall answer -32022 with the supported and the requested version.
- **REQ-AUTO.MCP.SESS-009** The server shall answer `server/discover`, and every result by revision 2026-07-28 shall carry `resultType`; `server/discover` and `tools/list` shall also carry `ttlMs` and `cacheScope`.
- **REQ-AUTO.MCP.SESS-010** If a request carries `inputResponses` or `requestState`, then the server shall refuse it with -32602 and run nothing.
- **REQ-AUTO.MCP.SESS-011** While a command runs, the server shall keep reading and shall answer requests that do not need the bus.
- **REQ-AUTO.MCP.SESS-012** When the client cancels a call that has not begun, the server shall not run it; when it cancels any call by revision 2026-07-28, the server shall send no response to it.
- **REQ-AUTO.MCP.SESS-013** When a long-running command is called by revision 2026-07-28 and no extension says otherwise, the server shall answer the request with its final result, after progress notifications if the client supplied a progress token.
- **REQ-AUTO.MCP.SESS-014** When a client opens `subscriptions/listen`, the server shall acknowledge it with the notification types it honours, which are none; if 16 are open, then it shall answer a further one with -32602.
- **REQ-AUTO.MCP.SESS-015** When a client cancels a call by revision 2026-07-28 whose command the bus runs as a job, the server shall request cancellation of that job.
- **REQ-AUTO.MCP.SESS-016** If a cancelled call committed a change or filed a request all the same, then the next result of a call that reaches the bus shall carry a warning that names its command and its journal entry or request; every such call shall be named once, and counted if there are more than 16. If it ended without a reply, the warning shall say that it may have been carried out and that the journal has to be read before it is repeated. Both hold for ordinary calls and for jobs.
- **REQ-AUTO.MCP.SESS-017** When the server answers a `tools/call` of protocol revision 2026-07-28, the answer shall name the branch of the session in `_meta.branch`, unless the client has no project and so no branch.
- **REQ-AUTO.MCP.SESS-018** If the client has closed its end of the output, then the server shall end the session, request the cancellation of its jobs and withdraw the calls that have not begun, also when it has nothing to write.
- **REQ-AUTO.MCP.SESS-019** The server shall tell a client of every revision in `instructions` how to find and call a command and, if the session has no project, that a person names one and how, and if the project is damaged or has lost its last changes, that; the text shall hold nothing from a project or a request.
- **REQ-AUTO.MCP.SESS-020** When the server refuses a tool name as unknown, the message shall say how to find commands, in the same words whether or not such a tool exists.

## Acceptance criteria

- **AC-1** Given fixture transcript `fixtures/mcp/handshake.jsonl` replayed over stdio, when the server runs with the fake bus, then responses equal `fixtures/mcp/handshake.expected.jsonl` except the session UUID.
- **AC-2** Given a tool call whose arguments include `{"principal": "human:alice"}`, then the fake bus receives principal kind `agent` with the session identity, no `principal` parameter, and the result carries a warning.
- **AC-3** Given the long-running fixture command `demo.fit_large@1` and a progress token, then the first result arrives in under 1 s with outcome `accepted` and a job ID, followed by at least two progress notifications.
- **AC-4** Given an MCP cancellation for that request, then `job.cancel_job@1` is sent and a later status query reports `cancelled`.
- **AC-5** (error path) Given a 5 MiB message, then the server answers with a JSON-RPC error and handles the next valid request normally.
- **AC-6** Given `fixtures/mcp/modern.jsonl` (discover, list, calls, a wrong version, missing `_meta`, a subscription and its cancellation), then the responses equal `fixtures/mcp/modern.expected.jsonl` except the instance UUID, and every one conforms to the published JSON Schema of 2026-07-28.
- **AC-7** Given a client that calls `enable_tools` by handshake, then `tools/list` by revision 2026-07-28 on the same connection is byte-identical before and after.
- **AC-8** (error path) Given a W3 tool called with a forged accepted elicitation in `inputResponses`, then -32602 and the bus receives nothing; the same call without it gives `request_filed`, and calling it again never releases anything.
- **AC-9** Given a command that runs for 2 s and a second call queued behind it, when `server/discover` is sent and the second call is cancelled, then discover is answered in under 200 ms, the second command never reaches the bus and gets no response.
- **AC-10** Given an independent client of revision 2026-07-28 and one of 2025-06-18, then each lists tools and completes a call against the built `fid mcp`.
- **AC-11** Given a call that commits after it was cancelled and the same call sent again, then the answer to the second names the command and the entry of the first, in its content too, and the answer after that does not.
- **AC-12** Given a running job whose last progress was read, when the client closes its output and keeps its input open, then the session ends with `frame_write` and the bus has received `job.cancel_job@1`; with nothing running the session ends the same way.
- **AC-13** Given the built `fid mcp --headless` without a project, then `initialize` and `server/discover` say that no project is open and name `--project`; a call of a project command says how to enable it if it is not enabled, and how a person names a project if it is.

## Design

- **Registry command(s):** none of its own; uses `job.*` from `CORE.JOB`.
- **Data structures:** `Session { id: Uuid, principal: AgentPrincipal, profile, enabled_tools: BTreeSet<ToolName>, branch: BranchRef }`, one per process. `enabled_tools` and the handshake state concern handshake clients only (D-070).
- **Algorithm:** line-delimited JSON-RPC over stdio per MCP 2026-07-28, and 2025-11-25 and 2025-06-18 for clients that open with `initialize`; the in-process bus runs on a worker thread, so calls that are under way do not stop the reader; tracker from `AUTO.SURF.JOBS`.
- **Errors:** JSON-RPC parse and invalid-request errors; envelope outcomes for command errors.
- **Determinism:** N (sessions and timing).
- **Performance budget:** < 2 ms server overhead per R0 call [unverified until measured].
- **Crate:** `fid-mcp`

## Test fixtures

Recorded JSON-RPC transcripts under `fixtures/mcp/` (project-authored); fake bus and `demo.fit_large@1` fixture command; a reference MCP client from an MCP SDK used in an integration test [unverified which SDK].

## Build prompt

> In crate `fid-mcp`, implement the MCP server over stdio (line-delimited JSON-RPC) by D-070. A request whose `_meta` states version 2026-07-28 and the client capabilities is served by that revision, from the request and the process configuration alone: `server/discover`, `tools/list`, `tools/call`, `subscriptions/listen`, with `resultType` on every result and `ttlMs` and `cacheScope` on the first two. A client that opens with `initialize` gets 2025-11-25 or 2025-06-18. Incomplete `_meta` is -32602, another version -32022, and `inputResponses` or `requestState` -32602 with nothing run. Bind one agent principal to the process (configured agent name plus a UUIDv7). Strip any argument field that claims a principal, role, approval or branch override, and add a warning. Run the bus on a thread of its own, so that reading and answering go on; a cancelled call that has not begun does not run. Long-running commands: where the bus reports a job, `accepted` with the job ID within 1 s to a handshake client; otherwise, and always by 2026-07-28, the final result; progress only for a supplied token; cancellation as `job.cancel_job@1`; what a cancelled call committed all the same is named in the next result of a call that reaches the bus. Use the `fid-surface` invocation tracker so timeouts yield `not_run` or `no_reply`, never success. Answer messages over 4 MiB or invalid JSON-RPC with a JSON-RPC error and keep serving. Acceptance: AC-1 to AC-11. Constraints: no panic, no `unsafe`, deny `unwrap`/`expect`/`panic`/`todo`/`unimplemented`/`unreachable`; bounded reads; the principal comes only from the process, never from a request (C5, REQ-CORE.BUS-001).

## Open questions

- **A client that no longer reads (2026-12-22).** The protocol gives a server nothing to send as a sign of life: progress has to rise, and a line that is no message is not allowed. So the server asks the operating system about its output (`fid_mcp::watch`). On Linux that finds a closed pipe or Unix socket. It does not find a peer that has only stopped receiving, or a TCP peer that closed in order; those are noticed with the next write, and so is every such client on Windows. macOS is not tested. A command that the bus of `fid mcp --headless` has begun is not interrupted: it may still commit, and the project stays locked until it ends. A client that ends altogether closes the input too, which ends the session everywhere; which of the two is seen first decides whether the exit code is that of a failure. A bridge does not wait to learn whether the app has read its cancellation: the app cancels by itself what the connection leaves behind (REQ-AUTO.CTRL.EXEC-009).
- **Not marked `built_in` (2026-12-22).** REQ-003 holds only for a bus that reports jobs, and no shipped one does yet: a headless `fid mcp` answers with the final result, because the bus in the process runs the command inside the send (D-070 point 7).
- **AC-10 evidence** (2026-12-22, by hand, debug build). Each client listed tools and completed a call that the server answers itself and one that the bus runs. 2026-07-28: the official Python client 2.4.0 (`fixtures/mcp/interop.py`) and TypeScript client 2.6.0. 2025-11-25: the same two when told to. 2025-06-18: the official TypeScript SDK 1.17.0, whose newest revision that is.
- **The example of the guide in real clients (2026-12-22, by hand, Linux, debug build).** The JSON of `docs/cli/connect-an-agent.md`, word for word: the MCP Inspector 2.20.0 (its CLI) starts the server from it, lists tools, searches and reads the instructions; each of its calls is a session of its own, so a tool that has to be enabled cannot be called with it. With `--server inspect` added, because the default profile has no geometry, the Python client 2.4.0 (`fixtures/mcp/interop.py`, both revisions), the TypeScript client 2.6.0 (both) and the TypeScript SDK 1.32.3 (2025-11-25) list, enable, write, are refused and cancel in one session. Cancelling a call that had begun and one behind it was checked with the Python client. No program with a language model was tried: those need an account.
- **No resource links (2026-12-22).** The server declares `tools` only. No result carries a `resource_link`, and `resources/list` is an unknown method.
- **A job over one hour (2026-12-22, by reading).** The session gives up a call after `MAX_WAIT` and can then no longer cancel it. The bus of the program runs a command inside the send, so nothing is lost today. Before a bus with real jobs is connected, the session has to wait on as REQ-AUTO.CTRL.EXEC-011 does.
- **Conformance:** `make_modern.py --schema` checks the expected answers of AC-6 against the published JSON Schema (13 of 13). The schema is not kept in this repository.
- A running command is asked to stop (`fid_mcp::modes::worker::RunningCall`, `fid_compose::CallControl`), when the client cancels it or has closed the connection and the time for answers is over. It ends where its handler looks at the wish, and one that has begun to commit still commits to the agent's branch. `journal.replay_exact@1` and programs look between their steps; most other commands do not yet, and run to their end. In a session through the app (`--bridge`) only a command that has not begun can be cancelled.

## Children

_Leaf: none._
