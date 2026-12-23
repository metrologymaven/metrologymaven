---
id: CORE.BUS.POL.PROJ
title: MCP projection, pending requests and approval
level: 4
parent: CORE.BUS.POL
kind: feature
status: leaf
phase: P0
size: M
owners: []
claimed_by:
built_in: [fid-bus]
built_pr: 328
satisfies: [REQ-CORE.BUS.POL-002, REQ-CORE.BUS.POL-003, REQ-CORE.BUS.POL-004]
covers: []
depends_on: [CORE.REG.DEF, CORE.BUS.PRIN, CORE.BUS.PIPE.ERR, CORE.BUS.PIPE.HANDLER, CORE.JRN.ENTRY]
side_effect: [R0, W1, W1]
determinism: D0
cli: [fid request list-requests, fid request withdraw-request, fid request reject-request]
mcp: [request_list_requests, request_withdraw_request]
journal: [request.file_request@1, request.withdraw_request@1, request.reject_request@1]
updated: 2026-12-23
---

# CORE.BUS.POL.PROJ: MCP projection, pending requests and approval

## Purpose

Enforces each command's MCP projection at the bus, behind the generated MCP surface: `exposed` runs and `never` does not exist. Nothing waits for a person (D-072). Whoever wants to leave a decision to somebody else files a request: a W1 Record Journal entry holding the command, its parameters digest and the requester. Whoever may run the command may approve it, by invoking the command with `approval_of` set, or reject or withdraw the request; the record names who asked and who answered. The VIZ Proposal Inbox renders these records.

## Scope

**In:** projection check on MCP channels (local and server); the pending-request record and its states; approval checks; `request.list_requests@1`, `request.withdraw_request@1`, `request.reject_request@1`; `request.file_request@1`.
**Out:** rendering requests (`VIZ.INBOX`); motion run requests and the approval station (`CMM`); executing the approved command (`CORE.BUS.PIPE.STAGE`); X1-specific approval content (`CORE.BUS.POL.EGRESS`).

## Requirements

- **REQ-CORE.BUS.POL.PROJ-001** When `request.file_request@1` is invoked with the ID and the parameters of a command, and the class check lets the caller run that command, the pipeline shall append one W1 `request.file_request@1` entry holding the command ID and major, the parameters commitment, the requester principal and the branch head at filing, return the request ID, and not run the command. No other call shall become a request, whatever its class, `human_only` or a `request_only` declaration say (D-072).
- **REQ-CORE.BUS.POL.PROJ-002** If a command whose projection is `never` is invoked through an MCP channel, then the bus shall refuse it exactly as a command it does not hold: `not_found` with reason `unknown_command` and the same detail (`"<id>"@<major>: unknown command`), byte for byte, so the caller cannot tell that the command exists (D-035), and commit nothing. This refusal comes before every other check of the call, `approval_of` included. Identical means identical in content (the same code, reason and detail bytes); the refusals are not claimed to take the same time.
- **REQ-CORE.BUS.POL.PROJ-003** When a principal that may run a command invokes it with `approval_of` naming a pending request whose command and parameters digest match the invocation, the bus shall allow it, mark the request `approved` in the same commit, and record the requester, the request ID and who approved.
- **REQ-CORE.BUS.POL.PROJ-004** If `approval_of` names a request that is not pending, that is for another command, or whose parameters digest differs, then the bus shall return `policy` with reason `bad_approval` and commit nothing.
- **REQ-CORE.BUS.POL.PROJ-005** When `request.withdraw_request@1` is invoked for a pending request, the bus shall mark it `withdrawn` and record who withdrew it, whoever filed it.
- **REQ-CORE.BUS.POL.PROJ-006** When `request.reject_request@1` is invoked with a reason, the bus shall mark the pending request `rejected`, record who rejected it, and store the reason as an untrusted text commitment.
- **REQ-CORE.BUS.POL.PROJ-007** When `request.list_requests@1` runs, the bus shall return every request, or for a `service`, `device` or `system` caller its own, sorted by filing sequence, filterable by state, each with its parameters marked as untrusted text.
- **REQ-CORE.BUS.POL.PROJ-008** If approval executes the command and any later pipeline stage fails, then the request shall stay `pending` and nothing shall be committed.
- **REQ-CORE.BUS.POL.PROJ-009** For an MCP or `agent` caller, the bus shall apply the projection rule before validating the parameters or results of a command against its schemas: resolution (REQ-CORE.BUS.PIPE.VALID-009) treats a `never` command as absent, so parameter validation, preconditions and the handler (and with it result validation) never run for, and no refusal ever reveals, a hidden command (D-035). `CORE.BUS.PIPE.STAGE` shall keep this order: resolve, then validate, then `authorise`.
- **REQ-CORE.BUS.POL.PROJ-010** Where the program names a command for it, the bus shall make a dry run of the command, for the principal that asks, before it files a request, and shall refuse the request with the error of the dry run if that is `not_found`, `validation` or `conflict` both on the state of the call and on the state of the working branch.
- **REQ-CORE.BUS.POL.PROJ-011** If the program has no handler for the command that a request is for, then the bus shall refuse the request as for a command that does not exist, before it looks at the parameters, and shall file nothing.
- **REQ-CORE.BUS.POL.PROJ-012** The projection of a command for an MCP or `agent` caller shall be `never` when it is declared so, when `mcp` is not among its surfaces, for the classes M1 and S1, and for a command that changes what only the administrator of the computer decides; otherwise it shall be `exposed` (D-072).
- **REQ-CORE.BUS.POL.PROJ-013** When `request.approve_request@1` is invoked with the ID of a pending request, the bus shall run the command that the request holds, with the parameters as they were filed, as an invocation with `approval_of` naming that request, and shall return the ID of the command with its result.
- **REQ-CORE.BUS.POL.PROJ-014** If the request of an approval is unknown or not pending, or its command cannot be approved in one step in this program, then the bus shall run nothing, commit nothing and name the reason.

## Acceptance criteria

- **AC-1** Given fixture `fixtures/core/bus/pol/proj/registry.json` (commands with projections exposed, request_only and never, and one `human_only` W2 command), when an MCP agent invokes the `request_only` and the `human_only` command, then each runs; when it files a request for each, then each returns a request ID, the Record Journal gains one `request.file_request@1` entry each, and no handler runs.
- **AC-2** (error path) Given the `never` command over MCP, then `not_found` / `unknown_command`, byte for byte equal (RFC 8785 JSON of code, reason and detail) to what the command table returns for the same `id@major` when it does not hold it, and nothing is journaled.
- **AC-3** Given a pending request R, when a GUI human invokes the same command and parameters with `approval_of: R`, then one entry is appended with principal `human`, `requested_by` = the agent and `request_id` = R, and `fid request list-requests --json` shows R as `approved`. An agent and a script may do the same, and are recorded.
- **AC-4** (error path) Given R and an approval whose parameters differ by one field, then `policy` / `bad_approval`; given an approval event that names another principal than its entry, then the fold refuses it.
- **AC-5** Given R, when the agent, another agent, a script or a person withdraws it, then R is `withdrawn` and the record names who did it; a second withdrawal is `precondition` / `invalid_transition`.
- **AC-6** Given R, when a human runs `fid request reject-request R --reason "wrong datum" --json`, or an agent or a script calls the same command, then R is `rejected`, the record names who did it, and the reason is stored as untrusted text.
- **AC-7** (replay) Given the journal from AC-1 and AC-3, when replayed in exact mode, then the outcome is `IDENTICAL`.
- **AC-8** (error path, D-035) Given an agent and a `never` command, when it is invoked with parameters that are valid, that fail its schema, or that are not an object, then each call is refused byte for byte as the same call to a command the bus does not hold, and its schema is never evaluated against those parameters. The same holds with `approval_of` set: the refusal is the unknown-command one, not `bad_approval`.
- **AC-9** (REQ-013) Given a request of an agent, when a script, a person or an agent approves it by its ID, then one entry is appended that holds the command as filed and `RequestApproved`, the request is `approved` and names both, a second approval is `precondition` / `invalid_transition`, and an exact replay of the branch is `IDENTICAL`.
- **AC-10** (REQ-014, error path) Given a request whose command is refused when it runs, then nothing is committed and the request stays pending; given a request to approve a request, then it is not filed.

## Design

- **Registry command(s):**
  - `request.list_requests@1` R0; params `{ state?: RequestState }`; result `{ requests: [RequestSummary] }`.
  - `request.withdraw_request@1` W1; params `{ request: RequestId }`; projection `exposed`.
  - `request.reject_request@1` W1; params `{ request: RequestId, reason: Untrusted<String> (≤2,000) }`; projection `exposed`.
  - `request.file_request@1` W1; params `{ command: CommandId, params: object }`; projection `exposed`. The pipeline takes the command that it names through its stages and files it instead of running it.
- **Data structures:** `PendingRequest { id: RequestId (UUIDv7), command: CommandRef, params_commitment, requester: Principal, filed_at_head: EntryHash, state: pending|approved|rejected|withdrawn }`; `fn authorise_projection(channel, def) -> Decision`.
- **Algorithm:** on MCP channels: `never` → refuse as unknown (`fid_bus::validate::unknown_command`, the function the command table's resolve also uses); else Run. A call of `request.file_request@1` → File. For `approval_of`: load the request, check state, principal and parameters digest, then let the pipeline continue with the principal that approves and add a `RequestApproved` event to the same commit.
- **Errors:** `policy` (reason `bad_approval`), `not_found` (`unknown_command` for a `never` command over MCP, `unknown_request`). The catalogue keeps the reason `policy/not_on_mcp` (reasons are never removed from the bus error catalogue), but this check no longer returns it.
- **Determinism:** D0; request IDs are UUIDv7 recorded as observed inputs.
- **Performance budget:** listing 10,000 requests in < 50 ms [unverified until measured].
- **Crate:** `fid-bus` (module `policy::projection`).

## Test fixtures

`fixtures/core/bus/pol/proj/registry.json`, a synthetic test registry; CC-BY-4.0.

## Build prompt

> In crate `fid-bus`, module `policy::projection`: build REQ-001 to REQ-012 with the tests AC-1 to AC-8. `authorise` is the one entry point: the projection check, then for `Ask::File` a filing, for `Ask::Approve` the checks of the approval, and for both the class check of `CORE.BUS.POL.CLASS`. The fold takes the principal of an entry from the entry and never from an event. Constraints: CONSTITUTION §3 (D-072), C5, C6, §8.

## Open questions

- **D-072 (2026-12-22).** The requirements changed with the decision of the owner: requests are optional, and anybody may answer one. Notes below that speak of a human approver, of a `human_only` command that becomes a request, or of `policy/not_requester` tell how it was before. Egress (`CORE.BUS.POL.EGRESS`) still files the calls of agents and scripts itself; that is the next step. The request commands have no handler in the program yet, so an agent has no tool to file one there.
- **Approving in one step (2026-12-23).** Before, whoever wanted to grant a request ran its command by hand and withdrew the request, so the record did not say that one belonged to the other. The class of `request.approve_request@1` is W3, the strongest that the held command can be; the command itself is judged by its own class. A program run or a batch cannot be approved in one step yet, because a run is many entries on a branch of its own. A replay does not work out again that somebody approved: it checks that `RequestApproved` names the command, the parameters and the principal of its entry, and takes it over.
- **Parameters as they were typed (2026-12-23).** A request holds its parameters with the units that were typed, and its digest is over that form. Before, 25.4 mm beside `unit: mm` was kept as 0.0254, and whoever ran the command with what the list shows got a length a thousand times too small. An approval names the same form. A request that was filed before keeps its numbers and nothing marks it.
- **Requests whose parameters rule them out (REQ-010, 2026-12-22, corrected after a review).** The app names every W3 command; for no other command a handler runs before the filing. The principal stays the one who asks. A handler that allows only a person learns from `HandlerCtx::before_request` that it is asked for a person: `rdl.freeze_release` and release and deprecation of programs and scripts do. The other W3 commands (adopting an alignment, protecting or promoting a branch, supersession) refuse the agent before they look, so their requests are filed as before. Supersession has no adapter yet and is refused by REQ-011. A `precondition` is no reason: the first version refused an agent the release of its own program until a person had adopted the steps, although the adoption does not change the request. An error that says who may not is no reason either.

- Pending requests do not expire; an expiry setting may be added later. A request filed against an old head is still re-validated (preconditions, conflicts) when approved.
- The surface for approving on the CLI is an upgraded human session (D-012) passing `--approve-request <id>`; the flag name belongs to `AUTO.CLI`.
- **Built in `fid-bus` (`policy::projection`); what is left for other leaves.** AC-1, AC-2, AC-4 and AC-5 are built and tested. AC-3 is built up to the decision: the approval check, the `RequestApproved` event (requester, request ID and record digest) and the `approved` state in `request.list_requests@1`; appending the approved command's entry is `CORE.BUS.PIPE.STAGE` and `fid request list-requests --json` is `AUTO.CLI.TREE`. AC-6 is built as the `request.reject_request@1` handler; its CLI form is `AUTO.CLI.TREE`. AC-7 (exact-mode replay) needs `CORE.RPL.EXEC.LOOP`; a determinism test covers the parts here. REQ-008's "a later stage fails" is the pipeline's: this module changes no request until the approving entry is committed and folded.
- **Check order (maintainer decision on #328).** For MCP channels and `agent` principals the projection check and filing come before the class check (`CORE.BUS.POL.CLASS`), so an agent's call to a `human_only` or W3 command becomes a pending request, not `human_only` or `class_forbidden`; calls the projection lets run then pass the class check; an approval runs the class check on the approving human. `policy::projection::authorise` is the one entry point and applies them in this order.
- **Races.** `Approval` and `Filing` carry the head they were decided at (`decided_at_head`). Two approvals of one request decided at the same head can both be produced; `CORE.BUS.PIPE.STAGE` must re-check at append time, by compare-and-swap on the branch head or under the append lock, so only one commits. The fold already refuses the second.
- **The fold trusts no event body for who and what.** It takes each entry's principal and command: `RequestFiled` only in `request.file_request@1` entries of the requester, `RequestWithdrawn` only in `request.withdraw_request@1` entries of the requester, `RequestRejected` only in `request.reject_request@1` entries of the human rejecter, `RequestApproved` only in the approved command's entry of the human approver, with matching record digest and parameters commitment, and the approving entry's own parameters commitment must equal the record's. Registry validation reserves these effect names (`reserved_effect`), so no other command can declare them.
- A rejection reason may not hold Unicode 16.0 Cc, Cf, Zl or Zp code points, noncharacters (U+FDD0..U+FDEF and every U+xFFFE/U+xFFFF) or tag characters (U+E0000..U+E007F); the table is `REASON_FORBIDDEN_RANGES`.
- Parameters reach `authorise` as `ValidParams` from the validation stage (`CORE.BUS.PIPE.VALID`); filing re-checks them against the structural keywords of the target's `params_schema` and a 64 KiB bound as defence in depth.
- Pending-request records reach handlers as entities of kind `request.pending_request` through the handler `StateView`; the project's state view must include them when `CORE.BUS.PIPE.STAGE` wires the pipeline. Filing an X1 command by a `script` outside MCP is `CORE.BUS.POL.EGRESS`.
- **Other ways a hidden command could show (D-035): closed.** Resolution is audience-aware (REQ-CORE.BUS.PIPE.VALID-009), so neither `unknown_major` for a hidden name nor a validation error against a hidden schema reaches an agent (REQ-009). Free text of visible commands naming a hidden one is `CORE.REG.MAN`'s concern.

## Change log

- 2026-11-21 (security fix for D-035, maintainer decision): a `never`-projected command over MCP was refused as `policy/not_on_mcp` with detail "`<id>@<major>` is not available over MCP", which told an agent that the hidden command exists. It is now refused exactly as an unknown command (`not_found/unknown_command`, same detail shape, built by the same function as the command table's refusal). REQ-002, AC-2, Algorithm and Errors are revised; the remaining paths are listed under Open questions. No REQ ID was renumbered.

- 2026-11-21 (security fix for D-035, maintainer decision): new REQ-009 and AC-8 pin the order for MCP and `agent` callers: the projection rule, applied at resolution (CORE.BUS.PIPE.VALID REQ-009), comes before any parameter or result schema validation, so a hidden command's schema is never used and its refusals equal those of an unknown command. The open question on the remaining leak paths is closed. No REQ ID was renumbered.

- 2026-11-21 (review of #404, D-035 security fix; maintainer waiver: cross-leaf D-035 fix, this PR also edits CORE.BUS.PIPE.VALID): `authorise` refuses a `never` command to an MCP or agent caller as unknown before the approval check (an `approval_of` used to answer `policy/bad_approval`); REQ-002 and AC-8 say so, and that the refusals are identical in content, not in timing.

## Children

_Leaf: none._
