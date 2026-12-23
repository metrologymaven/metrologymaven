---
id: CORE.JRN.BR.NAME
title: Branch create, list, protection and co-editing opt-in
level: 4
parent: CORE.JRN.BR
kind: feature
status: leaf
phase: P0
size: M
owners: []
claimed_by:
built_in: [fid-journal, fid-journal-cmd]
built_pr: 356
satisfies: [REQ-CORE.JRN.BR-001, REQ-CORE.JRN.BR-008]
covers: []
depends_on: [CORE.JRN.CHAIN.APPEND, CORE.JRN.CHAIN.CKPT, CORE.REG.DEF]
side_effect: [W2, R0, W3, W2]
determinism: D0
cli: [fid journal create-branch, fid journal list-branches, fid journal protect-branch, fid journal set-branch-coediting]
mcp: [journal_create_branch, journal_list_branches, journal_protect_branch]
journal: [journal.create_branch@1, journal.list_branches@1, journal.protect_branch@1, journal.set_branch_coediting@1]
updated: 2026-12-22
---

# CORE.JRN.BR.NAME: Branch create, list, protection and co-editing opt-in

## Purpose

Named branches over the logical state DAG: create a branch at a head, list branches, mark a branch protected (a controlled-record change, never reversible), and record a human's opt-in that lets a named agent session commit directly to a non-agent branch. Agent branches `agent/<client>/<n>` are created through the same API by `CORE.BUS.ROUTE`.

## Scope

**In:** branch records (name, head, created-from, protected flag, co-editing opt-ins); name rules; `journal.create_branch@1`, `journal.list_branches@1`, `journal.protect_branch@1`, `journal.set_branch_coediting@1`; the `Branches::create/list/head/is_protected/coediting` API.
**Out:** diff (`CORE.JRN.BR.DIFF`); promotion (`CORE.JRN.BR.PROMO`); choosing a branch for a commit (`CORE.BUS.ROUTE`); undo head moves (`CORE.JRN.UNDO.MOVE`).

## Requirements

- **REQ-CORE.JRN.BR.NAME-001** When `journal.create_branch@1` runs with a name and a source head, the journal shall create the branch with that head and record `created_from`.
- **REQ-CORE.JRN.BR.NAME-002** If the name already exists, or does not match `[a-z0-9][a-z0-9/_.-]{0,99}`, or starts with `agent/` and the caller is not the bus's routing module, then the journal shall return `validation` with reason `bad_branch_name` and commit nothing.
- **REQ-CORE.JRN.BR.NAME-003** When `journal.list_branches@1` runs, the journal shall return every branch with name, head, created-from, protected flag and agent-or-human ownership, sorted by name.
- **REQ-CORE.JRN.BR.NAME-004** `journal.protect_branch@1` shall be side-effect class W3, shall refuse a service, a device and the system, and shall set the protected flag permanently.
- **REQ-CORE.JRN.BR.NAME-005** The journal shall offer no command or API that clears a branch's protected flag.
- **REQ-CORE.JRN.BR.NAME-006** When the first release (W3) record is committed on `main`, the journal shall mark `main` protected in the same commit.
- **REQ-CORE.JRN.BR.NAME-007** `journal.set_branch_coediting@1` shall be side-effect class W2, shall refuse a service, a device and the system, and shall record or revoke an opt-in naming one branch and one agent session.

## Acceptance criteria

- **AC-1** Given fixture `fixtures/core/jrn/br/name/project` (branch `main` with 5 entries), when `fid journal create-branch --name trial/a --from <head> --json` runs, then `fid journal list-branches --json` lists `trial/a` with `<head>` as its head and as `created_from`, and `main` with the entry of the creation as its head (the entry is committed on `main`).
- **AC-2** (error path) Given an existing name, `Trial A`, or `agent/x/1` from a CLI caller, then `validation` / `bad_branch_name` and nothing is journaled.
- **AC-3** Given a person, a script or an agent, when it calls `journal.protect_branch@1` for `main`, then `main` is protected; (error path) a service gets `policy` / `class_forbidden`.
- **AC-4** Given a first W3 release test command on `main`, then `main` is protected in the same entry.
- **AC-5** Given a person, a script or an agent recording a co-editing opt-in for `main` and agent session S, then `Branches::coediting(main)` returns S; (error path) a service gets `policy` / `human_only`.
- **AC-6** (replay) Given the journal of AC-1..AC-5, when replayed in exact mode, then the outcome is `IDENTICAL` and the branch list is equal.

## Design

- **Registry command(s):**
  - `journal.create_branch@1` W2, D0; params `{ name, from: EntryHash }`; result `{ branch }`.
  - `journal.list_branches@1` R0; params `{}`; result `{ branches: [BranchInfo] }`.
  - `journal.protect_branch@1` W3, D0, `not_undoable`; params `{ branch }`.
  - `journal.set_branch_coediting@1` W2, D0; params `{ branch, agent_session: SessionId, allow: bool }`.
- **Data structures:** `Branch { name, head, created_from, protected, coediting: BTreeSet<SessionId> }`, rebuilt from entries; events `BranchCreated`, `BranchProtected`, `CoeditingSet`.
- **Algorithm:** validate the name; emit the event; the branch table is a projection of events.
- **Errors:** `validation` (`bad_branch_name`), `not_found`, `policy` (from the bus).
- **Determinism:** D0.
- **Performance budget:** list 10,000 branches in < 20 ms [unverified until measured].
- **Crate:** `fid-journal` (module `branch`).

## Test fixtures

`fixtures/core/jrn/br/name/project`, a synthetic 5-entry project from a committed generator; CC-BY-4.0.

## Build prompt

> In crate `fid-journal`, add module `branch` and register: `journal.create_branch@1` (W2; name `[a-z0-9][a-z0-9/_.-]{0,99}`, unique, `agent/` prefix reserved for the bus routing module; records `created_from`), `journal.list_branches@1` (R0; sorted by name), `journal.protect_branch@1` (W3, not for a service, a device or the system, not undoable, permanent) and `journal.set_branch_coediting@1` (W2, not for them either; record or revoke an opt-in for one branch and one agent session). Expose `Branches::create/list/head/is_protected/coediting` for `CORE.BUS.ROUTE`. Protect `main` automatically in the same commit as its first W3 release record. No API clears protection. Handlers return events (`BranchCreated`, `BranchProtected`, `CoeditingSet`); the branch table is rebuilt from them. CLI `fid journal create-branch | list-branches | protect-branch | set-branch-coediting`; MCP `journal_create_branch`, `journal_list_branches`. Tests: AC-1..AC-6 with `fixtures/core/jrn/br/name/project`. Constraints: CONSTITUTION §3 (W3 human only, human-only commands D-031), C5, §8.

## Open questions

- Which commands count as "release" for REQ-006 is read from the W3 class of the committed command; confirm with `TRUST` that every release command is W3.
- Built: the branch table, name rules, events, planners and definitions in `fid_journal::branch`; the bus handlers in the new crate `fid-journal-cmd` (engine), because `fid-journal` (model) may not depend on `fid-bus`. Independent oracle: `fixtures/core/jrn/br/name/make_cases.py` writes `cases.json`, which holds the synthetic 5-entry project in place of a `project/` folder.
- Name rules are stricter than the REQ-002 pattern alone: also no empty, `.` or `..` path segment, no trailing `/`, and no name that starts with `agent` outside the `agent/` namespace (`agent`, `agents/x`, `agent.x`, `agent-x`), so nothing human-owned reads as an agent branch. `journal.create_branch@1` makes no branch in that namespace, whoever calls it; agent branches come only from `plan_agent_branch`, called by `CORE.BUS.ROUTE`. There is no rename or delete, so names are never reused.
- All four commands are on MCP and on the command line. **D-072 (2026-12-22)** opened them to agents and scripts; an agent that opens `main` for its own session is recorded as the one who did.
- The fold (`Branches::apply`, `Branches::replay`) never trusts event bodies for their origin: it takes each entry's `EntryOrigin` (real principal kind, command `id@major`, class, branch, and the stage that added the event: handler, bus route, bus release). `BranchCreated` of a human name only from `journal.create_branch@1`'s handler; of an `agent/` name only from the bus route origin (reserved to the bus for `CORE.BUS.ROUTE`); `BranchProtected{manual}` only from `journal.protect_branch@1`'s handler and a person, an agent or a script; `BranchProtected{release}` only bus-added on a W3 entry on `main` that is not `journal.protect_branch@1`; `CoeditingSet` only from `journal.set_branch_coediting@1`'s handler and the same three. Anything else is `internal/invariant_violated`. The three event types are reserved to their commands in `fid_registry::RESERVED_EFFECTS`.
- The branch table covers every committed entry in append order, whatever later head moves or undo do: a branch, once created or protected, stays (the `BranchSource` contract in `fid-journal-cmd` says the same).
- `release_protection` never fires for `journal.protect_branch@1` itself, so `protect-branch main` gives exactly one event. The route planner `plan_agent_branch` is crate-private until `CORE.BUS.ROUTE` lands, and checks that `from` is a known head.
- **Entry-level stage record available (2026-11-21, `CORE.JRN.ENTRY` REQ-013, maintainer decision).** Entries of schema version 2 record the stage that added each event in the hashed header (`command.event_sources`: `handler`, `bus_route`, `bus_release`, `bus_approval`); version 1 entries read as `handler`. Build each event's `EntryOrigin` with `EntryOrigin::of_event(header, i)` from a header read by `EntryHeader::from_value`, so a `BranchCreated` of an `agent/` name or a `BranchProtected{release}` folds only when the header records `bus_route` or `bus_release` for it, never because the handler emitted it. The commit stage calls `release_protection` and passes `bus_release` for the event it adds.
- **Through `fid` since 2026-12-15** (`AUTO.SURF.COMPOSE` AC-11, `crates/fid-compose/tests/branches.rs` and `tests/cli.rs`): AC-1 and the "nothing is journaled" half of AC-2. AC-1 said until then that `main` and the new branch have the same head; they cannot, because the entry that creates the branch is the newest one of `main` (maintainer decision).
- **What a head may be (2026-12-15).** `from` may name any entry of the Record Journal, also an old one, and also a `principal_upgrade` or `session_header`; `CORE.JRN.BR.DIFF` resolves those to the last state before them. The result of protecting `main`, or of a co-editing opt-in on it, names the head that `main` had when the call was planned, one before the call's own entry. Protecting a protected branch, or repeating an opt-in, commits an entry without an event: the record that a person asked again.
- **Cost.** A list needs the table, which is replayed from the whole journal when that has changed since the last call (`AUTO.SURF.COMPOSE`). That grows with the journal, not with the number of branches, so the budget above holds for the list itself and not for the first one after a commit: in a debug build 400 entries took 350 ms. A table kept in the store (`CORE.STO`) would cure it.
- Deferred: the commit stage calls `release_protection`, but no release command has a handler yet, so AC-4 is not tested end to end; AC-6's exact-mode replay needs `CORE.RPL.EXEC.LOOP`. The table-level halves of each are built and tested.

## Children

_Leaf: none._
