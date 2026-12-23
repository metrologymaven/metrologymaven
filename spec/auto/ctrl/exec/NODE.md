---
id: AUTO.CTRL.EXEC
title: Command listing, execution and jobs over the channel
level: 3
parent: AUTO.CTRL
kind: task
status: leaf
phase: P1a
size: M
owners: []
claimed_by:
satisfies: [REQ-AUTO.CTRL-005, REQ-AUTO.CTRL-006, REQ-AUTO.CTRL-007, REQ-AUTO.CTRL-010]
covers: [SA.MP.02]
depends_on: [AUTO.CTRL.AUTH, AUTO.SURF.ROOTS, AUTO.SURF.JOBS, CORE.BUS, CORE.JOB]
side_effect: R0
determinism: N
cli: []
mcp: []
journal: []
built_in: [fid-ctrl, fid-compose]
updated: 2026-12-23
---

# AUTO.CTRL.EXEC: Command listing, execution and jobs over the channel

## Purpose

The command operations of the control channel: list commands with an enabled flag and a reason when disabled, execute a command by ID, and list or cancel jobs. Every execution runs under an automation principal of kind `agent`, so the bus applies exactly the limits an MCP agent has, and raw paths are refused before anything reaches the bus. This is the external-control surface used by MCP bridge mode, the CLI app target and third-party SDK clients.

## Scope

**In:**
- Ops `commands.list`, `command.execute`, `command.dry_run`, `jobs.list`, `job.cancel`
- Enabled flag and disabled reason from the bus's precondition evaluation, without executing
- Principal binding: kind `agent`, identity from the authenticated connection and the client's declared label
- Raw-path refusal through `AUTO.SURF.ROOTS`
- Acceptance messages and per-request outcomes so clients can classify `not_run` and `no_reply`

**Out:**
- UI inspection, input and screenshots (`AUTO.CTRL.UIOPS`)
- Action traces (`AUTO.CTRL.TRACE`)
- Class enforcement itself (`CORE.BUS`)

## Requirements

- **REQ-AUTO.CTRL.EXEC-001** `commands.list` shall return every command the session may invoke with its enabled flag, and for each disabled one the failed precondition or class rule as a typed reason.
- **REQ-AUTO.CTRL.EXEC-002** `command.execute` shall invoke the command through the bus with principal kind `agent`, so M1, S1 and the reserved commands are refused, and every other class runs, exactly as for an MCP agent (D-072).
- **REQ-AUTO.CTRL.EXEC-003** If an `execute` request carries a raw value for a `path_like` parameter, then the server shall reply `raw_path_refused` before contacting the bus.
- **REQ-AUTO.CTRL.EXEC-004** For every `execute`, the server shall send an acceptance event with the job ID as soon as the bus accepts the command, and then exactly one final envelope.
- **REQ-AUTO.CTRL.EXEC-005** `jobs.list` shall list jobs of the session's principal, and `job.cancel` shall cancel only those, replying `policy_refused` for any other job.
- **REQ-AUTO.CTRL.EXEC-006** If the client declares a principal kind, role or approval in a request, then the server shall ignore it.
- **REQ-AUTO.CTRL.EXEC-007** `command.dry_run` shall do as `command.execute` does, with the bus in dry-run mode.
- **REQ-AUTO.CTRL.EXEC-008** If the key of a `command.execute` or `job.cancel` belongs to an earlier `command.dry_run` of the session, then the server shall treat it as a wait for, or a cancel of, that dry run and shall never run the command.
- **REQ-AUTO.CTRL.EXEC-009** When the connection of a client ends, the server shall request the cancellation of every call of its session that has not ended.
- **REQ-AUTO.CTRL.EXEC-010** While a call of a session has not ended, the server shall not close the connection for being idle.
- **REQ-AUTO.CTRL.EXEC-011** The server shall not end a call before the bus does, however long that takes, so that REQ-005 and REQ-009 reach it as long as it runs. How long a client waits is the client's own matter.
- **REQ-AUTO.CTRL.EXEC-012** When the server stops, it shall begin no call that still waits and shall end every connection, also while the client keeps its side open and says nothing.

## Acceptance criteria

- **AC-1** Given the test app with fixture manifest `fixtures/manifest/min-classes.json` and an authenticated client, when `commands.list` runs, then every command appears, the M1 command is disabled with reason `class_not_allowed`, and a W2 command whose precondition fails is disabled with that precondition's name.
- **AC-2** Given `command.execute` of the M1 fixture command, then the reply is `failed` with `policy_refused` and the journal is unchanged.
- **AC-3** Given the X1 fixture command, then the reply is `request_filed` with a request ID.
- **AC-4** (error path) Given a raw path `C:\x.stl` for a `path_like` parameter, then `raw_path_refused` and the bus fake records no call.
- **AC-5** Given a long command, then the client receives an acceptance event with job ID before the final envelope.
- **AC-6** Given another principal's job ID, when `job.cancel` runs, then `policy_refused`.
- **AC-7** Given `command.dry_run` of the W2 fixture command, then the reply is `dry_run` and the journal is unchanged.
- **AC-8** (error path) Given a `command.dry_run` with key K, when `command.execute` follows with key K and `{job, timeout}` or with the command's own parameters, then the journal is unchanged.
- **AC-9** Given a running job, when its client's connection ends, with or without a `job.cancel` as its last request, then the bus receives one `job.cancel_job@1`.
- **AC-10** Given a running job and a client that says nothing for longer than the idle timeout, then the connection stays open and the job runs on.
- **AC-11** Given a job that runs for longer than the tracker's wait, then its client can still cancel it, and the end of the connection still does.
- **AC-12** Given a client that stays connected with calls that wait, when the server stops, then at most the call that is being begun runs and the connection ends within seconds, without help from the shutdown of a socket.

## Design

- **Registry command(s):** none of its own; dispatches registry commands; uses `job.list_jobs@1`, `job.cancel_job@1`.
- **Data structures:** `CommandListing { command: CommandRef, enabled: bool, reason: Option<DisabledReason> }`.
- **Algorithm:** precondition evaluation through a bus dry check (no commit); execution via the `AUTO.SURF.JOBS` tracker on the server side; acceptance event emitted on bus acceptance.
- **Errors:** `policy_refused`, `raw_path_refused`, `not_found`, envelope outcomes from the bus.
- **Determinism:** N.
- **Performance budget:** `commands.list` for 5,000 commands < 50 ms [unverified until measured].
- **Crate:** `fid-ctrl`

## Test fixtures

In-process test app with `fixtures/manifest/min-classes.json`, fake bus, fake jobs.

## Build prompt

> In crate `fid-ctrl`, implement the operations `commands.list`, `command.execute`, `command.dry_run` (the same, with the bus in dry-run mode), `jobs.list` and `job.cancel` for authenticated connections. Bind every execution to principal kind `agent` (identity from the connection and client label), ignore any principal, role or approval fields the client sends, refuse raw values for `path_like` parameters with `raw_path_refused` before calling the bus, and let the bus enforce classes (M1, S1, W3, A0 refused; X1, D1 filed as requests). `commands.list` reports enabled flags and typed disabled reasons without committing. Send an acceptance event with the job ID as soon as the bus accepts, then one final envelope. Jobs: list and cancel only the session principal's jobs. Acceptance: the seven cases in the spec. Constraints: no panic, no `unsafe`, deny `unwrap`/`expect`/`panic`/`todo`/`unimplemented`/`unreachable`; envelope from `fid-surface`.

## Open questions

- **Client refusal contract (from AUTO.CTRL.CLIENT, PR #419).** The client counts an `error` event sent before the acceptance event as an explicit pre-dispatch refusal (`not_run`, safe to resend) only for the codes `auth_failed`, `malformed_message`, `version_unsupported` and `unknown_op`. Every other error before acceptance (for example `raw_path_refused`, `policy_refused`, `message_too_large`) is treated as possibly run (`no_reply`), per REQ-AUTO.SURF-007. EXEC should send refusals it can guarantee are pre-dispatch with an allow-listed code (or extend the list in both nodes), and use `unknown_op` for an operation it does not know. The request and reply shapes the client uses are in AUTO.CTRL.CLIENT, Open questions.
- **Revise for D-035 (accepted 2026-11-17):** commands triggered through the control channel (including injected UI input) carry the channel's principal; see CONSTITUTION §3 injected-input rule.
- Binding control-channel clients as `agent` means their W2 commits go to an agent branch (REQ-CORE.BUS-006). That is the parent's intent (same limits as MCP agents) but may surprise SDK users scripting a running app; humans who want working-branch commits use the CLI or Python (see D-012).

- **On the real bus (2026-12-22).** The bus runs a command inside the send, so each session of the app has a thread for that (`fid_mcp::modes::worker`). Every call is accepted at once, and one that waits can be cancelled (`outcome: cancelled`). One that has begun cannot: the bus has no way to interrupt a command (CORE.BUS), so a cancel of it changes nothing and its result is reported. When a client goes or the server stops, no waiting call is begun, and the one that runs is waited for.
- **How a connection learns that it is over (2026-12-23).** A client that goes closes its side, which ends the read on every system. When the server stops, the shutdown of its own socket wakes the waiting read on Linux. A Windows run took 121 s here and began all 20 calls, which fits the two minutes after which Windows gives up a half-closed connection. So the worker and the reader look at a flag, and the shutdown is only quicker.
- **What REQ-009 does not reach (2026-12-22).** A call that the bus has not accepted when the connection ends has no job ID yet, so no cancellation can name it. The shipped sessions accept every call at once. A host that accepts later has to end its calls itself when its session is dropped.
- **Built 2026-12-22** (`fid-ctrl`, module `exec`; the sessions over a project bus are `fid-compose`, module `app`). A session is an agent over an `mcp` port, so W3 becomes a request like X1 and D1, as for an MCP agent, although REQ-002 lists it with the refused classes. A refusal that the server makes itself comes after an acceptance event with an ID of its own, because the client takes a final envelope only after one. An authenticated client is told the digest of the app's manifest in the reply to its next `hello` (`manifest_digest`), for `AUTO.MCP.MODES.BRIDGE`. `commands.list` reports the preconditions that the host evaluates (`ExecSession::blocked`); the host in `fid-compose` evaluates none yet, so there it reports the class rules only. No shipped app starts the server yet.

## Children

_Leaf: none._
