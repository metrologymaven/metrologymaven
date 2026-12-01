---
id: CORE.BUS.ROUTE
title: Branch routing, optimistic concurrency and idempotency
level: 3
parent: CORE.BUS
kind: task
status: leaf
phase: P0
size: M
owners: []
claimed_by:
satisfies: [REQ-CORE.BUS-006, REQ-CORE.BUS-009, REQ-CORE.BUS-010]
covers: []
depends_on: [CORE.JRN.CHAIN, CORE.JRN.BR, CORE.BUS.PRIN, CORE.BUS.PIPE.ERR, CORE.STO.SQL]
side_effect: R0
determinism: D0
cli: []
mcp: []
journal: []
updated: 2026-12-01
---

# CORE.BUS.ROUTE: Branch routing, optimistic concurrency and idempotency

## Purpose

The route stage of the pipeline. ROUTE decides which branch a commit lands on (agent work goes to the agent's own branch), checks the caller's `expected_head` against that branch's head, serialises writers so each branch has one writer at a time, and deduplicates retries by idempotency key. Branch storage and promotion stay in the journal; ROUTE only chooses and guards.

## Scope

**In:** branch selection (session working branch, agent branch `agent/<client>/<n>`, recorded co-editing opt-in); `expected_head` check; one writer per branch; the idempotency table (store, lookup, mismatch, retention).
**Out:** creating, diffing and promoting branches (`CORE.JRN.BR.NAME`, `CORE.JRN.BR.PROMO`); principal derivation and session upgrade (`CORE.BUS.PRIN`); the MCP session that names the agent (`AUTO.MCP.SESS`); the database tables (`CORE.STO.SQL`).

## Requirements

- **REQ-CORE.BUS.ROUTE-001** When an `agent` principal commits a W1 or W2 command, the bus shall route it to the agent branch `agent/<client>/<n>` of that agent session, where `<client>` is the session's configured agent name reduced to `[a-z0-9-]{1,32}` and `<n>` the next unused positive integer for that client, creating the branch from the session's working head on first use.
- **REQ-CORE.BUS.ROUTE-002** The bus shall not route an agent commit to a non-agent branch unless a `human` has recorded an opt-in for that branch and agent session, and each such entry shall carry the flag `agent_coedited`.
- **REQ-CORE.BUS.ROUTE-003** When a non-agent principal commits, the bus shall route the commit to the branch the session has open.
- **REQ-CORE.BUS.ROUTE-004** If a command's `expected_head` differs from the target branch head, then the bus shall return `conflict` carrying the current head and commit nothing.
- **REQ-CORE.BUS.ROUTE-005** While a commit to a branch is in progress, the bus shall not start another commit to the same branch, and waiting writers shall be served in arrival order.
- **REQ-CORE.BUS.ROUTE-006** When a command carries an idempotency key already committed on the same branch with the same arguments digest, the bus shall return the original result and entry hash without committing again.
- **REQ-CORE.BUS.ROUTE-007** If an idempotency key is reused on the same branch with a different arguments digest, then the bus shall return `idempotency_mismatch` and commit nothing.
- **REQ-CORE.BUS.ROUTE-008** The bus shall keep idempotency records for as long as their branch exists, and the record shall be written in the same transaction as the entry it refers to.

## Acceptance criteria

- **AC-1** Given fixture `fixtures/core/bus/route/project` (working branch `main` with 3 entries) and an MCP agent session named `Claude Code`, when the agent commits a W2 test command, then branch `agent/claude-code/1` exists, forked from `main`'s head, and holds the entry; `main` is unchanged. A second session of the same agent gets `agent/claude-code/2`.
- **AC-2** Given a human opt-in recorded for `main` and that agent session, when the agent commits, then the entry is on `main` with `agent_coedited: true`.
- **AC-3** Given a CLI session upgraded to human (D-012), when it commits, then the entry lands on the branch the session has open.
- **AC-4** (error path) Given `expected_head` set to an older hash, then `conflict` with the current head, and nothing is journaled.
- **AC-5** Given 8 threads committing 1,000 W2 test commands each to one branch, then the branch holds exactly 8,000 new entries with gap-free sequence numbers and no interleaving error.
- **AC-6** Given a command with key `k1` committed once, when it is retried with the same arguments, then the original entry hash is returned and the entry count is unchanged; (error path) with different arguments, then `idempotency_mismatch`.
- **AC-7** (error path) Given a crash injected after the entry append but before return, when the project reopens and the retry arrives, then the original result is returned (record and entry were atomic).

## Design

- **Registry command(s):** none. The co-editing opt-in is recorded by `journal.set_branch_coediting@1` (W2, `human_only`), owned by `CORE.JRN.BR.NAME`; ROUTE only reads it.
- **Data structures:** `BranchRef`; `RouteTarget { branch, coedited: bool }`; table `idempotency(branch, key, args_digest, entry_hash, result_digest)` with primary key `(branch, key)`; per-branch `Mutex` with a FIFO wait queue.
- **Algorithm:** `target(principal, session)`: agent → look up the session's agent branch or allocate `<client>/<n>` (max existing n + 1) and create it through the branch API; otherwise the session's branch; check opt-in for agent-to-non-agent. `guard(branch, expected_head)`: lock, compare head, look up idempotency. Insert the idempotency row in the append transaction.
- **Errors:** `conflict`, `idempotency_mismatch`.
- **Determinism:** D0; branch numbering derives from journal state only.
- **Performance budget:** lock plus lookup < 20 µs uncontended [unverified until measured].
- **Crate:** `fid-bus` (module `route`).

## Test fixtures

`fixtures/core/bus/route/project`: a synthetic project with a 3-entry `main` branch, built by a committed generator script; CC-BY-4.0.

## Build prompt

> In crate `fid-bus`, add module `route` with `target(principal, session) -> RouteTarget` and `guard(target, expected_head, idem_key, args_digest) -> Result<Guard, BusError>`. Agent W1/W2 commits go to `agent/<client>/<n>`: `<client>` is the session's configured agent name lower-cased and reduced to `[a-z0-9-]{1,32}`, `<n>` is the next unused integer for that client; create the branch from the session's working head through the journal branch API on first use. Agents reach a non-agent branch only with a recorded human opt-in, and such entries carry `agent_coedited`. Other principals commit to the session's open branch. Hold one FIFO-fair writer lock per branch for the whole commit; compare `expected_head` (`conflict` with the current head); look up `(branch, key)` in the idempotency table: same args digest returns the original result, different gives `idempotency_mismatch`. Write the idempotency row in the same database transaction as the entry. Tests: AC-1..AC-7 with `fixtures/core/bus/route/project`, including a crash-injection test. Constraints: CONSTITUTION §3 (agents write to an agent branch), C5, §8 (no panic, no unsafe, deny unwrap/expect).

## Open questions

- **Resolved here:** `<client>` comes from the agent name bound by `AUTO.MCP.SESS` (REQ-AUTO.MCP.SESS-001), not from self-asserted client data, and `<n>` is per client. Confirm with `AUTO.MCP.SESS`.
- **Part 2 unblocked (2026-11-21, `CORE.JRN.ENTRY` REQ-013/REQ-014, maintainer decision).** The entry header now records `agent_coedited` (REQ-002, AC-2) and the stage that added each event (`command.event_sources`, so a `BranchCreated` the route stage adds is recorded `bus_route` and folds through `Branches::apply`). The pipeline passes the real source of every event (`handler`, and `bus_approval` for an approval's `RequestApproved`) through `CommandDraft.event_sources`; the route stage sets `EntryDraft.agent_coedited` and appends `bus_route` for the events it adds. Both are written only as schema version 2, so ordinary entries stay version 1.
- Whether an agent's undo on its own branch should be W1 rather than W2 (raised by `CORE.JRN.UNDO`) does not change routing: both classes go to the agent branch.
- **Review of part 2 (2026-12-01, independent agent reviewer, commit `3dbeabb0`): not accepted as built, so `built_in` is withheld.** The requested checks were green and AC-1 to AC-7 pass in the form the tests give them. Open findings, each reproduced by the reviewer unless marked:
  1. **(blocker, REQ-002)** The opt-in is checked under the branch ticket, not at the commit. A revocation committed from a session that has another branch open, while the agent's handler runs, is not seen: the agent's entry lands on the non-agent branch with `agent_coedited: true` after the revocation. The re-check under the ticket has no test.
  2. **(major, REQ-006)** A keyed retry is recognised only at the route stage and only on the branch the session is routed to now. A retry whose own commit changed what validation, authorisation or the precondition see is refused, not replayed; a keyed approval can never be answered again (code reading, not run). The same agent session's retry commits a second time after an opt-in is recorded or revoked, and after a reconnect, because a new session gets a new branch. AC-7 is shown only for a non-agent principal.
  3. **(major, REQ-008 against `CORE.JRN.ENTRY` REQ-010 and `CORE.STO.SQL.SCHEMA` REQ-003)** The record blob repeats the event bodies in clear and holds an unsalted arguments digest, under role `ref`. Removing it makes `journal.verify_chain@1` fail; keeping it defeats payload detach. No code rebuilds the `idempotency` table from entries, and the key is in no entry.
  4. **(major, REQ-001)** Two concurrent first calls of one agent session can create two agent branches: the table gets the branch inside the commit and the router is told afterwards.
  5. **(major, REQ-001)** `<n>` comes from the branch table while the collision check reads the journal. Once a branch `agent/<client>/<n>` holds entries without being in the table (a person can commit to a branch that was never created), every later call of that client fails with `internal/invariant_violated`, for good.
  6. **(minor)** A reply crosses principals and kinds of call: a person's keyed call and an agent's keyed call with the same key and arguments answer each other, also between a direct run and a filed request.
  7. **(minor)** The bus trusts the router for the agent session and for which session owns an agent branch; nothing in the journal records the owner.
  8. **(minor)** `Journal::idempotent` does not check that the entry references the record blob.
  9. **(minor)** The obligations on `fid-compose` below are understated: its views are built at the working head, so an agent's second commit would be `conflict/head_moved`; its container hook folds events of every branch into working-branch state; nothing calls `close_session`. The default `RecordJournal::idempotent` refusal would mask `precondition/project_locked`. The registry's `idempotency` field is not consulted.
  10. **(minor)** Missing tests: the re-check under the ticket, a detached record through the bus, a keyed approval, a non-null result replayed, AC-7 for an agent.

  Findings 2 and 3 need a recorded decision (the stage at which a retry is recognised; where the reply lives). The others are code fixes in this leaf's crates.
- **As built so far (part 1 on 2026-11-21, part 2 on 2026-12-01).** `fid-bus` modules `route` and `pipeline` (`crates/fid-bus/src/route.rs`, `crates/fid-bus/src/pipeline/mod.rs`) and `fid-journal` module `append::idem` (`crates/fid-journal/src/append/idem.rs`). AC-1 to AC-7 are tested in `crates/fid-bus/tests/route.rs`; the journal half of AC-6 and AC-7 (record and entry in one transaction, under every fault point) in `crates/fid-journal/tests/idempotency.rs`. Reference: `fixtures/core/bus/route/make_project.py` (stdlib Python, never runs Rust) writes `project.json`, which stands for the `project` folder this leaf names: a SQLite project with salted entries cannot be committed byte for byte, so the file holds the three calls that build `main` and every expected value (the `<client>` of 24 agent names, the next `<n>` of 12 branch tables, the AC-1 branch names, the arguments digests, the stored replies and one record with its canonical bytes and digest). Commands are those of the `CORE.BUS.PIPE.STAGE` probe registry plus the real definition of `journal.set_branch_coediting@1`.
  - **AC-1 (REQ-001):** `SessionRouter::bind_agent` takes the agent session the MCP session layer binds at session start (`AgentSession::new(agent_name, session_id)`); an agent's W1/W2 commit goes to `agent/<client>/<n>`, created by that commit: the route stage adds `BranchCreated{name, from}` after the handler's events and the entry records it as `bus_route` (so the entry is schema version 2), with the head of the session's open branch as `from` and as the entry's logical parent. The name and the event come from `fid_journal::branch::plan_agent_branch` (now public; the bus is its only caller), never from the router. A second session of the same agent gets the next number.
  - **AC-2 (REQ-002):** `BranchTable` is the bus's own fold of `BranchCreated`, `BranchProtected` and `CoeditingSet` (a commit hook whose precommit is `Branches::apply` with the origin the header records). An agent whose session has a non-agent branch open is routed there only while the table holds a human's opt-in for that branch and that agent session, and the entry then carries `agent_coedited: true`. The bus checks this itself, under the branch ticket, whatever the router returned.
  - **AC-3, AC-4, AC-5 (REQ-003 to REQ-005):** as in part 1: `SessionRouter` routes every non-agent principal to the branch its session has open; `check_expected_head` returns a `HeadConflict` carrying the current head (`conflict/expected_head_mismatch`); one FIFO ticket lock per branch (`BranchLocks`), held from the route stage through the handler and the commit (8 threads x 1,000 W2 commits give 8,000 entries with a verifying, gap-free chain).
  - **AC-6, AC-7 (REQ-006 to REQ-008):** a keyed commit's record (branch, key, arguments digest, reply) is written by `Journal::append_keyed` in the entry's own `fid_store::Txn`: the record blob, its blob reference and two `idempotency` rows. The route stage looks the key up under the branch ticket (`Journal::idempotent`); the same arguments digest answers the call with the original reply and entry hash and nothing runs, another one is `idempotency_mismatch/args_digest_differs`. AC-7 injects a fault at the journal's COMMIT (`CrashPoint::Committed`: written, then reported as failed), drops the bus and the journal, reopens the project and retries; a fault before the COMMIT leaves neither entry nor record, and the retry commits once.
  - **Lock order (as built):** at most one branch ticket at a time, then the bus-wide commit lock (kept bus-wide around the compare-and-swap and the hook install, because hooks are bus-wide), then hook and journal locks. No ticket is taken under the commit lock; the internal mutexes of `BranchLocks`, `SessionRouter` and `BranchTable` are leaf locks. Tested: a held branch does not block another branch's commit, a second writer of the held branch does not reach its handler, and writers on several branches never deadlock.
- **Choices made at build time (confirm in review).**
  1. **`<client>` (REQ-001).** ASCII letters lower-cased, ASCII letters and digits kept, every run of other characters replaced by one `-`, leading and trailing `-` dropped, cut to 32 bytes and a trailing `-` dropped again. A name with no ASCII letter or digit reduces to nothing: `AgentSession::new` refuses it (`validation/bad_branch_name`) at session start, so such an agent cannot be bound at all. Different names can reduce to the same client (`Claude Code`, `claude_code`); they then share one number sequence, which is harmless.
  2. **`<n>` (REQ-001).** The highest existing number of the client in the branch table plus 1 (only names of exactly the form `agent/<client>/<decimal without a leading zero>` count), so it derives from journal state. Two sessions that commit for the first time at once are given the same number; they queue on that branch's ticket, the first creates the branch, and the second, finding it taken once it holds the ticket, is routed again (at most 16 times, then `conflict/writer_locked`). A session is bound to its branch only when the creating commit has landed, so a first commit that fails leaves no branch and uses up no number.
  3. **Fork point.** The agent's first call must be decided against the head of the branch its session has open (its view at that head, else `conflict/head_moved`; `expected_head`, if given, is compared with it). The new branch has no entry before the commit, so the commit stage takes that head as the branch's head for its compare-and-swap, and hooks see it as `decided_at`.
  4. **Which session an opt-in names.** `journal.set_branch_coediting@1` takes a journal `SessionId`. The bus's `SessionKey::journal_id()` (`<label>#<number>`) is not one (`#`) and its number restarts with the process, so the MCP session layer hands the router the session ID together with the agent name (`AUTO.MCP.SESS` REQ-001: "the configured agent name and a fresh session UUIDv7"), and that ID is what a human names. An opt-in therefore ends with the session.
  5. **Pending requests.** A filing is an entry like any other: an agent's is committed on its own branch (created by the filing if it is the session's first commit) or, under an opt-in, on the open branch with `agent_coedited`.
  6. **An agent's open branch** only says where its own branch is forked from and which branch an opt-in applies to. An agent is never routed to an `agent/` branch other than the one its session created.
  7. **Who may retry.** A key is not bound to the principal that used it: any caller that passes validation, authorisation and preconditions for the same command and arguments on the same branch is answered with the original reply.
- **Deviations from the Design (stated openly).**
  1. **The table.** The Design names `idempotency(branch, key, args_digest, entry_hash, result_digest)`, but the tables are `CORE.STO.SQL`'s (this leaf's Scope: Out) and schema v1 has `idempotency(key, entry_hash)`. It is used as it is, with two rows per record, both naming the entry: the key row's `key` is the branch name, one space and the idempotency key (neither grammar allows a space, so the primary key enforces one entry per branch and key); the record row's `key` is the same text, one more space and the digest of the record blob, found by a range scan from the key alone. The arguments digest and the reply are in the record blob (`fid-idempotency/1`), which the entry references with role `ref`, so `journal.verify_chain@1` checks it like any referenced blob and a project copy carries it. That blob digest is the Design's `result_digest`. The entry is the same with or without a key: nothing of the record is in its header or payload, because the header's inputs and outputs are read by others (the project lifecycle verifier wants exactly one output on an identity entry, the supersession fold takes every output of a W3 entry for a released record, and replay verification maps inputs and outputs to kernel results). The table is one of the store's mutable tables and outside the hash chain, so a lookup checks that the key row, the record row, the entry and the record belong together (`chain_invalid` otherwise) and never answers from a row alone. A typed five-column table would be a schema version 2 of `CORE.STO.SQL.SCHEMA`; no requirement here needs it.
  2. **Guard order.** The Design says "lock, compare head, look up idempotency". The key is looked up first: a retry is sent with the view and the `expected_head` of the first attempt, which its own commit made stale, so comparing heads first would answer every such retry with `conflict`.
  3. **Arguments digest.** SHA-256 of the RFC 8785 bytes of `{"approval_of", "command", "params"}`: the command `name@major` and the request an approval call approves are part of it, so a key reused for another command, or to approve the request it filed, is a mismatch.
  4. **Signatures.** `SessionRouter::target(principal, session, class) -> RouteTarget { branch, coedited, agent, create }`; `Router::route` and `Router::request_route` return it (their defaults wrap `branch` and `request_branch`, so other routers keep working). The guard is inside the pipeline (`Bus::route`, `Bus::guard`), not a free `guard(...)`.
  5. **Dry run.** A dry run with a key the branch already holds reports no events (a real call would commit none); with other arguments it reports the same `idempotency_mismatch`.
  6. **Key grammar.** `^[A-Za-z0-9][A-Za-z0-9._:-]{0,127}$` (`fid_journal::IDEMPOTENCY_KEY_PATTERN`; a hyphenated UUID is one), else `validation/schema`. A reply over 8 MiB cannot be recorded: `validation/input_limit`, nothing committed.
  7. **A detached record.** If the record blob is no longer in the blob store, the key is still known to be used (the row names the entry), but the arguments cannot be compared: `idempotency_mismatch/args_digest_differs`, with a detail that says so. The catalogue has no reason of its own for this.
  8. **Journals without records.** `RecordJournal::idempotent` and `append_keyed` have defaults that refuse (`validation/schema`, and nothing appended), so a `RecordJournal` that only implements the three older methods never runs a keyed call unguarded.
- **Known limit: a retry is answered at the route stage.** REQ-CORE.BUS.PIPE-001 fixes the order resolve, validate, authorise, precondition, route. A retry whose own commit made its validation or precondition fail (for example "create X" with the precondition "X does not exist") gets that refusal, not the original reply. Looking the key up before the precondition stage is a stage-order change for `CORE.BUS.PIPE.STAGE`.
- **Obligations on other leaves (not built here; until then agents stay refused in the shipped composition, as before).**
  - **Composition root (`fid-compose`).** Build the `BranchTable` of an opened project from the journal's branch events (`Branches::replay`, each event with the origin its verified header records), attach it with `Bus::attach_branches` and hand it to `SessionRouter::with_branches`. `fid-compose` still builds `SessionRouter::new`, which routes no agent.
  - **`AUTO.MCP.SESS`.** Call `SessionRouter::bind_agent` with the configured agent name and the session's ID at session start and `close_session` at its end, and show the session ID where a person can name it in the opt-in.
  - **`CORE.BUS.PORT` and the surfaces.** `LocalBus` does not pass an idempotency key yet: the port's call type has no key field, so the resend keys of `AUTO.SURF.JOBS` do not reach `Invocation.idempotency_key`.
  - **Payload detach (`CORE.JRN.ENTRY` REQ-010).** The record blob holds the reply (event bodies, the result) and an unsalted digest of the arguments. Whoever detaches an entry's payload must remove the record blob with it (deviation 7 says what a retry gets then).
  - **`CORE.BUS.PIPE.STAGE` / `CORE.JRN.BR.NAME`.** A branch created by `journal.create_branch@1` and still empty has no head in the journal, so the guard still treats its head as the zero digest (a view at genesis, no logical parent). The fork point is used only for the agent branch a commit creates. `Branches::head` is not maintained by `BranchTable`: heads are read from the journal.
- **Untested paths, with the reason.** `conflict/writer_locked` after 16 lost races for a number (needs 16 consecutive losses; the race test shows a lost race is routed again); number exhaustion end to end (`next_agent_number` returns `None` for a table at `u64::MAX`, tested on the table); poisoned locks of `SessionRouter` and `BranchTable`; an idempotency record over 8 MiB through the bus (tested on the journal); `BranchTable` refusing a forged branch event through the bus (the fold's origin rules are tested in `fid-journal`).
- **Performance.** The budget (lock plus lookup under 20 µs uncontended) stays [unverified]: it was not measured. A keyed call adds one indexed lookup under the ticket and, on a hit, one header parse and one blob read; an agent session's first commit copies the branch table twice.
- **Deviation (part 1, kept):** the bus error envelope is `{code, reason, detail}` only, so at the `Bus::execute` boundary the current head travels in the detail text (`... current head sha256:...`), which surfaces must not parse. A structured `current_head` field on the conflict error is a catalogue change for `CORE.BUS.PIPE.ERR`.

## Children

_Leaf: none._
