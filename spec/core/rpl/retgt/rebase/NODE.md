---
id: CORE.RPL.RETGT.REBASE
title: Rebase re-execution for non-fast-forward promotion
level: 4
parent: CORE.RPL.RETGT
kind: task
status: leaf
phase: P0
size: S
owners: []
claimed_by:
satisfies: [REQ-CORE.RPL.RETGT-005]
covers: []
depends_on: [CORE.RPL.EXEC.LOOP, CORE.JRN.CHAIN, CORE.RPL.CLASS]
side_effect: R1
determinism: D0
cli: []
mcp: []
journal: []
updated: 2026-12-22
---

# CORE.RPL.RETGT.REBASE: Rebase re-execution for non-fast-forward promotion

## Purpose

When a human promotes a branch whose target has moved on, `CORE.JRN.BR` needs the source branch's commands re-executed on top of the new target head. REBASE finds the common ancestor, re-executes the source commands after it on a scratch copy of the target head, and returns the drafts and per-step outcomes. It moves no head and appends nothing; BR records the result with `promoted_from`.

## Scope

**In:** common-ancestor search on the logical DAG, re-execution of the source suffix on the target head into a scratch sink, conflict detection, the `RebaseResult` returned to BR.
**Out:** recording entries and moving heads (`CORE.JRN.BR`); deciding who may promote (`CORE.JRN.BR`, `CORE.BUS.POL`).

## Requirements

- **REQ-CORE.RPL.RETGT.REBASE-001** When asked to rebase source head S onto target head T, the engine shall find the nearest common ancestor A of S and T in the undo tree of the journal (D-126, 2). The empty state is an ancestor of every entry.
- **REQ-CORE.RPL.RETGT.REBASE-002** The engine shall re-execute, in order, every W-class entry on the path from A (exclusive) to S, on a scratch state reconstructed at T, with commits sent to a scratch sink.
- **REQ-CORE.RPL.RETGT.REBASE-003** The result shall hold, per re-executed step, the source entry hash, the draft entry for the target, a comparison outcome of the new result against that of the source entry, and the digests of both results. A result is what the entry says of what the command did (D-126, 10), without the event with which the bus made the branch of an agent.
- **REQ-CORE.RPL.RETGT.REBASE-004** If a step fails its precondition, returns a bus error on the target state, reads other inputs than recorded or makes an ID that is on the target already, then the engine shall stop and return `conflict` naming that step and the reason, with the drafts of the steps before it.
- **REQ-CORE.RPL.RETGT.REBASE-005** The engine shall move no head and append no entry to any journal.
- **REQ-CORE.RPL.RETGT.REBASE-006** If the path holds an entry that D-126 (3) excludes, then the engine shall run nothing and return `refused` naming the first such entry and the reason.
- **REQ-CORE.RPL.RETGT.REBASE-007** When a step gives another result on the target than on the source, the engine shall report that step as `DIVERGENT` and go on.
- **REQ-CORE.RPL.RETGT.REBASE-008** When cancelled, the engine shall stop before the next entry it reads or runs, and within 1,024 entries of the target, and return `cancelled` without a result.
- **REQ-CORE.RPL.RETGT.REBASE-009** If the path holds more than 10,000 entries, then the engine shall return `limit` and run nothing.
- **REQ-CORE.RPL.RETGT.REBASE-010** The result shall list the new branches and requests for a promotion on the path, none of which the engine runs.
- **REQ-CORE.RPL.RETGT.REBASE-011** If the target has taken over a command of the path since the ancestor, by `promoted_entry` and also through further copies (D-126, 11), then the engine shall not run it and shall list it with the entry on the target.
- **REQ-CORE.RPL.RETGT.REBASE-012** If a command of the path was undone on the target branch, itself or as a copy, then the engine shall mark its step `undone_on_target`.
- **REQ-CORE.RPL.RETGT.REBASE-013** If a command that the target has was undone on the source branch, itself or as a copy, then the result shall list it as `kept`.
- **REQ-CORE.RPL.RETGT.REBASE-014** If the drafts take more than 256 MiB in canonical form, then the engine shall stop and return `limit` without a result.
- **REQ-CORE.RPL.RETGT.REBASE-015** If an entry of the path says that its command used a reading (`r1_result`), then the engine shall mark its step `used_a_reading`, and the draft shall keep the digests of the readings.

## Acceptance criteria

- **AC-1** Given fixture `fixtures/core/rpl/retgt/rebase/diverged` (branch `agent/1` with 6 entries after A, `main` with 3 entries after A that touch other elements), when rebased, then the result has 6 drafts, each outcome `IDENTICAL`, and both heads are unchanged.
- **AC-2** (error path) Given `fixtures/core/rpl/retgt/rebase/conflict` where `main` deleted an element that `agent/1` step 3 edits, then the result is `conflict` at step 3 with 2 drafts.
- **AC-3** Given S already a descendant of T, then the result has the same drafts as a plain re-execution of S's suffix (BR would fast-forward instead; this checks the function is total).
- **AC-4** (REQ-006) Given a path with an entry of each kind that D-126 (3) excludes, one at a time, then the result is `refused` with that entry and no command runs. (REQ-010) Given a path with an undone command, its undo, a new branch and a request for a promotion, then all other commands run, the undone one does not, and the result lists the request and the new branch.
- **AC-5** (REQ-007) Given `fixtures/core/rpl/retgt/rebase/changed`, where `main` changed a value that step 2 of `agent/1` reads, then step 2 is `DIVERGENT` with two different digests, the other steps are `IDENTICAL`, and there is no conflict.
- **AC-6** (REQ-008, REQ-009) Given a cancel at any step or during the search, then the result is `cancelled`; given one command more than allowed, it is `limit` and no command runs; given drafts that are too large, it is `limit`.
- **AC-7** Through the composed program: given a project with a branch whose target has moved on, when rebased, then every table and file of the project is unchanged, new elements keep their IDs, and an ID that is on the target already is a `conflict`.
- **AC-8** (REQ-011) Given a branch whose first steps the target has as copies, directly or as copies of copies, then only the other steps run and the result lists the copies; given a copy that was undone on the target, its step runs again; given a copy with other arguments than its source, the result is `damaged` and no command runs.
- **AC-9** Given session headers and confirmations of a person as the bus writes them, without a logical parent, before, between and after the commands of both branches, then ancestor and steps are the same as without them.
- **AC-10** (REQ-012, REQ-013) Given a command that was undone on the target, as the shared one and as a copy, then its step is marked; given one that was undone on the branch, then it is listed as `kept`; given an undo that was redone, then neither.
- **AC-11** (REQ-004) Given a draft whose replay record holds more, fewer or other inputs or another context than recorded, then the step is a `conflict`, also with the same result; given a draft of another command, principal or arguments, then the result is `failed`.
- **AC-12** (REQ-003, REQ-015) Given a draft with another determinism, algorithm, named input, output value or origin of an event, then its step is `DIVERGENT`; given an entry whose command used a reading, then its step is marked, and a draft without that digest is `failed`.

## Design

- **Registry command(s):** none; library called by `CORE.JRN.BR` through an injected `Rebaser` trait.
- **Data structures:** `RebaseResult { source, target, ancestor, steps: Vec<RebaseStep { source_entry, command, draft: EntryDraft, outcome, before, after, undone_on_target, used_a_reading }>, left_out: Vec<LeftOut { source_entry, command }>, taken: Vec<Taken { source_entry, on_target, command }>, kept: Vec<Kept { on_target, command }>, conflict: Option<Conflict { step, source_entry, command, code, why }> }`. `RebaseResult::digest` covers all of it but the drafts (D-126, 6).
- **Algorithm:** `History` folds the verified headers into the undo tree, what was undone on each branch and the origins of copies; the ancestor is the end of the common start of both paths; check the whole path (REQ-006); then give each entry to an injected `Target`, which holds the scratch state at T, runs the command there and moves on. Results are compared by digest: equal is `IDENTICAL`, anything else `DIVERGENT` (D-126, 5).
- **Errors:** `damaged` (an entry on the way is missing, or the headers do not fit together), `refused`, `limit`, `cancelled`, `failed` (the program or the disk, which says nothing about the branch). A `conflict` is a result and no error.
- **Determinism:** D0.
- **Performance budget:** ancestor search over 100,000 entries in < 100 ms [unverified until measured].
- **Crate:** `fid-replay` (module `rebase`).

## Test fixtures

`fixtures/core/rpl/retgt/rebase/` synthetic diverged branches from the seeded generator; CC-BY-4.0.

## Build prompt

> In crate `fid-replay`, add module `rebase` with `rebase(history, entries, source, target, on_target, limits, cancel) -> RebaseResult`: find the nearest common ancestor in the undo tree, check the path (D-126, 3), run its entries through an injected `Target`, and return per-step drafts with outcomes. Stop with `conflict` at the first step that fails on the target. Move no head, append nothing. Expose it to `CORE.JRN.BR` through a `Rebaser` trait so BR has no crate dependency on `fid-replay`. Tests AC-1..AC-12. Constraints: CONSTITUTION §3 (humans promote), §4, §8.

## Open questions

- Which steps BR accepts is BR's policy; this leaf only reports. D-126 (6) says what has to come first.
- Built: the engine (`fid_replay::rebase`), the scratch state of the composed program (`fid-compose`, `compose/replay/rebase.rs`, with drafts from `RecordedRun::draft`) and AC-1 to AC-12. Not reachable from any program yet: `CORE.JRN.BR.PROMO` REQ-002 needs a `Rebaser` that carries the whole result, and the commit stage that writes the drafts.
- If the confirmation of a person's session is the first entry of a branch, without a logical parent, and the next command names it as its own, the undo tree does not know the fork, and the ancestor is the empty state. No program writes that today: upgrades go to `main` only, and a session header leaves the parent of the next command at the fork. It has to be settled in `CORE.JRN.UNDO` before upgrades are written on other branches.

- A trial keeps the outputs of every command of the journal in memory, although only those on the two paths are used. About 100 bytes for each; not bounded.

## Children

_Leaf: none._
