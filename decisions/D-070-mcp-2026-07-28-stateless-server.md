---
id: D-070
title: fid mcp serves MCP 2026-07-28 without a protocol session, and older clients by handshake
status: accepted
raised_by: State-of-the-art review of AUTO.MCP
blocks: []
decide_by: 2026-12-22
updated: 2026-12-22
---

# D-070: fid mcp serves MCP 2026-07-28 without a protocol session, and older clients by handshake

**Status: ACCEPTED 2026-12-22 under D-052.**

## Question

`fid-mcp` implements MCP 2025-06-18: a client shakes hands, and the server remembers the handshake and the tools enabled since. Revision 2026-07-28 removes the handshake and the session. What carries the agent principal, its branch, tool disclosure and long calls now, what happens to older clients, and does the official Rust SDK replace the hand-written runtime?

## Context

Read from the published specification of 2026-07-28 and its schema (cited, not copied):

- Each request states its protocol version and client capabilities in `_meta`. A request without them is invalid parameters (-32602); an unsupported version is -32022 with the supported ones. `server/discover` is mandatory.
- Every result has a `resultType`. `tools/list` and `server/discover` also state how long and by whom they may be cached.
- `tools/list` may not differ by connection or because of an earlier request. It may differ by server configuration.
- A server may not take a connection or a process for a conversation. State that spans requests needs an identifier that the client passes.
- Notifications about changed lists go only to a client that opened `subscriptions/listen`. `ping` and `logging/setLevel` are gone.
- A server may ask for input only by an interim result (`input_required`), and only what the client declared. What comes back is client-controlled.
- Progress for a request ends with its response. A cancelled request gets no response.
- A server may serve handshake clients too. The handshake selects the old behaviour for them only.
- Revision 2025-11-25 changed nothing that a stdio server with tools only has to do differently from 2025-06-18.

In `fid mcp` the project, the profile and the agent's name come from the command line that the operator configured. No request chooses them.

## Options

| Option | For | Against |
|---|---|---|
| A. 2026-07-28 only | One code path | Clients that still open with `initialize` stop working |
| B. **Both, chosen per request** (accepted) | Current and older clients work; the old path keeps its tests | Two ways to begin; the shared part has to be kept the same |
| C. Stay on 2025-06-18 | No work | New clients fail or fall back; the disclosure design contradicts the current rules |

For the runtime:

| Option | For | Against |
|---|---|---|
| D. `rmcp` 3.16.0 | Maintained by the protocol's authors; follows revisions | See the evaluation below |
| E. **The hand-written runtime** (accepted) | Bounded reading, canonical output and refusal rules that the tests already cover | We follow revisions ourselves |

**Evaluation of `rmcp` 3.16.0** (Apache-2.0, minimum Rust 1.88, both acceptable). With only its server and stdio parts it brings 57 packages, among them an asynchronous runtime (tokio, mio, socket2), into a crate that has no runtime today. A surface that may not open sockets would link a socket library. Its stdio reader does limit the length of a message. It parses into `serde_json` values, so the limits on nesting and element count and the canonical encoder of this project would still have to wrap it. Principal binding, override stripping, untrusted marking, the audit of request-only tools and the honest `not_run` and `no_reply` outcomes stay ours either way. What it would save is the envelope of six methods. It remains useful as an independent client to test against.

## Decision

1. **Per request.** A request whose `_meta` states a protocol version is served by 2026-07-28 rules, without looking at anything a client sent before. `initialize` selects the handshake behaviour, for 2025-11-25 and 2025-06-18, for the requests that carry no such `_meta`. Without either, a request is -32602 and the message names the supported versions. `server/discover` lists only 2026-07-28, because the older revisions cannot be spoken per request.
2. **Principal.** It is bound when the process starts, from the operator's configuration, and is always `agent` on channel `mcp`. The stdio process is the boundary of authority, not of a conversation. This holds for stdio only, where one client starts the process and owns its pipes. A transport that several clients can reach has to authenticate every request and bind the principal to that; it needs a decision of its own and may not reuse this binding. In bridge mode the app binds the principal: the agent session it opens for the control connection. `clientInfo`, capabilities, arguments and `_meta` never influence it (REQ-AUTO.MCP-009 is unchanged).
3. **Project and branch.** They are server configuration for the life of the process, like the profile. Two conversations that share a process share the agent's branch; an operator who wants them apart configures two servers. In bridge mode they are the app's: its open project, and the branch `agent/ctrl/<n>` of the connection, which stay the same for the life of the connection. An app that closes or changes its project has to end the connection first, which ends the bridge; a client never goes on in another project unnoticed. No request changes them, so there is no handle. If one is added later, it is random (at least 128 bits), bound to the principal, checked on every use, and names a place to work, never a permission.
4. **Disclosure.** In 2026-07-28 `tools/list` returns every tool the profile serves, always the same list in the same order, and the client decides what to show its model. `--tools front-door` lists only the front door for clients that cannot do that. A served tool can be called by name whether listed or not. `tools.enable_tools@1` is not listed there and fails with `no_mcp_session`, as outside a session. Handshake clients keep the short list and `enable_tools`. **Amended 2026-12-23:** a profile decides what is listed, and hides nothing. Every session finds, enables and calls the commands of every profile, `tools.list_domains@1` names every domain with what it is for, and `--server inspect` is a shortcut that lists them all to clients of 2026-07-28. Before, an assistant with the profile `core` was told "command not found" for the import of a scan, so to a person the program could not do it. The rights are not touched: the bus decides them (approved folders, the administrator's limits, side-effect classes), and it does not know the profile. A command that exists and is not there for an assistant is refused with the reason instead of "not found"; the names of the commands are public, so nothing was gained by hiding them. In this the MCP server departs from point 2 of D-035, which stays as it is for the registry queries (`registry.list_commands@1`, `registry.describe_command@1`). A client of 2026-07-28 has nothing to enable, and some let their model call only what is listed; so `core` lists `import`, `compare` and `report` too, and the instructions name `--server inspect` for the rest. The server also names the approved folders by their IDs, without their paths: an assistant had no way to learn them.
5. **Subscriptions.** `subscriptions/listen` is answered, and honours no notification type, because no list changes while the process lives. `listChanged` is not declared.
6. **Input from the client.** The server never answers `input_required`, so it refuses a request that carries `inputResponses` or `requestState` (-32602). A person decides a filed request in the application, on a human channel. A client's answer to an elicitation is the agent's word and is never an approval, whatever the client shows its user.
7. **Long calls.** The bus runs on a thread of its own, so the server reads and answers while a command runs. A cancelled call that has not begun does not run. One that is running is asked to stop (since 2026-12-23) and ends where it can; if it had begun to commit, it ends, its commit (if any) is on the agent's branch, and the client gets no response, as the protocol requires. In 2026-07-28 a job is one request that ends with its result, with progress if the client supplied a token; a cancellation is passed on to a job that the bus can cancel. **In a headless process a command inside the bus is no job**, so a handshake client gets the final result there too, however long that takes, and never `accepted`; only a bus that reports jobs, such as an app's, leads to `accepted` with a job ID. That is why REQ-AUTO.MCP-011, which asked for a job handle in every case, now asks for it from handshake clients only: that revision has no later message a handle could be used with. **Cancel and retry.** A client that times out, cancels and sends the call again gets it twice: the first one goes on and commits, and the second is a new call, because the protocol gives a call no identity that survives a retry. The server cannot tell a retry from a second wish, so it does not merge them. It says what happened: the next result of a call that reaches the bus carries a warning that names each cancelled command and its journal entry. This is the one exception to the rule that no answer depends on an earlier request; it adds a warning and changes nothing else. D-093 proposes to stop the first one. Tasks (if built) may replace that for clients that declare them.
8. **Runtime.** `fid-mcp` keeps its own runtime. `rmcp` is not a dependency.

## Consequences

- The specs of `AUTO.MCP`, `.SESS`, `.DISC`, `.SRV` and `.MODES` change in one commit of their own.
- Requests that are under way at the same time may be answered in another order than they were sent, as JSON-RPC allows.
- The handshake path can be removed when the clients in use have moved. That needs a decision with evidence.
- `resultType`, caching fields and the error codes are tested against the published JSON Schema.
