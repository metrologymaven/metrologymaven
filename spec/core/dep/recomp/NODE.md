---
id: CORE.DEP.RECOMP
title: Deterministic recompute with failure isolation and single-entry commit
level: 3
parent: CORE.DEP
kind: feature
status: leaf
phase: P0
size: M
owners: []
claimed_by:
satisfies: [REQ-CORE.DEP-004, REQ-CORE.DEP-005, REQ-CORE.DEP-006, REQ-CORE.DEP-009, REQ-CORE.DEP-010]
covers: [GOM.PRJ.05]
depends_on: [CORE.DEP.EDGE, CORE.DEP.PROP, CORE.JOB.SCHED, CORE.JOB.PROG, CORE.BUS.PIPE.STAGE, CORE.PRJ.TREE]
side_effect: W2
determinism: D0
cli: [fid project recompute-dependents]
mcp: [project_recompute_dependents]
journal: [project.recompute_dependents@1]
updated: 2026-12-22
---

# CORE.DEP.RECOMP: Deterministic recompute

## Purpose

The parametric engine's core loop. A user sees what a recompute would do, and starts it from that list. It takes outdated elements in a deterministic order, runs each element's own recorded command on the current values of its inputs, puts the new value under the element's old ID, isolates failures, and commits the whole as one journal entry. Cancellation discards everything. [D-111](../../../../decisions/D-111-recompute-what-is-outdated.md) decides the behaviour and who builds which part.

## Scope

**In:** `project.recompute_dependents@1` (W2), its preview and its scopes (everything outdated, or named elements); topological order with ascending-ID tie-break; the view with the new values laid over the head; the event that puts a new value under an old ID; failure isolation; one entry; cancellation between elements. Elements are recomputed one after the other.
**Out:** marking and the mode (`CORE.DEP.PROP`); edges and cycle checks (`CORE.DEP.EDGE`); input replacement (`CORE.DEP.REPL`); element computations (`KRN`, `ALN`, `GDT`, `SCAN`); running a handler inside a command, and the recorded call of an entry (`CORE.BUS.PIPE.STAGE`); elements of the scan commands and alignments, which D-111 leaves out at first; a run as a job, which needs a program that stays open.

## Requirements

- **REQ-CORE.DEP.RECOMP-001** When a recompute runs, the dependency graph shall process the elements in scope in a topological order whose ties are broken by ascending stable entity ID.
- **REQ-CORE.DEP.RECOMP-002** When a recompute completes, the system shall append exactly one `project.recompute_dependents@1` entry that lists, in processing order, each element with its outcome: the old and the new value digest, or the code of its failure.
- **REQ-CORE.DEP.RECOMP-003** If an element fails to recompute, then the dependency graph shall mark it `failed`, leave its transitive dependents `outdated` without running them, and continue with elements that do not depend on it.
- **REQ-CORE.DEP.RECOMP-004** If a recompute is cancelled, then the dependency graph shall discard all partial results, leave every element in its pre-recompute state, and append nothing to the Record Journal.
- **REQ-CORE.DEP.RECOMP-005** Recomputing the same graph with the same inputs and kernel shall produce value digests identical to the original computation for D0 and D1 elements.
- **REQ-CORE.DEP.RECOMP-006** Each element shall be computed by its recorded command of the same major with its recorded parameters and its recorded seed; the system shall not draw a new seed and shall not use another command.
- **REQ-CORE.DEP.RECOMP-007** A recomputed element shall keep its ID, name and parent, and its slot in the active stage shall hold the new value.
- **REQ-CORE.DEP.RECOMP-008** When called as a dry run, the command shall run the same computations, commit nothing, and return the list that the run would commit, the head it was made at and the digest of the list.
- **REQ-CORE.DEP.RECOMP-009** When a run is called, it shall name the head and the list digest of a preview; if either differs from that of the run, then the command shall fail with `conflict` and commit nothing.
- **REQ-CORE.DEP.RECOMP-010** If a named element has an outdated input that is not named, then the command shall be refused, and the refusal shall list the missing inputs.
- **REQ-CORE.DEP.RECOMP-011** If a named element is not `outdated` or `failed`, or its value was given or imported and not computed, then the command shall be refused with that reason.
- **REQ-CORE.DEP.RECOMP-012** The list shall say for each element whether its original entry was made with another kernel or registry than the one in use.
- **REQ-CORE.DEP.RECOMP-013** If the recorded call of an element is not whole, or its command is not one that can run inside a recompute, then the element shall be `failed` with that reason.
- **REQ-CORE.DEP.RECOMP-014** An approval that names the digest of the old value shall not hold for the new one, and the list shall name each such approval.

## Acceptance criteria

With the real program:

- **AC-1** Given points moved into a frame, a plane fitted to them and the intersection of that plane with another, when the frame moves, then the preview lists the outdated elements in order; and when the run is started from it, then all are `current` under their old IDs, with one new entry in the journal. One undo makes them outdated again.
- **AC-2** Given AC-1 after the run, when the frame is moved back and a second recompute runs, then each value digest equals the first one.
- **AC-3** (error path) Given two independent chains of which one fails, when recomputed, then the failed element is `failed` with its code and named first, what depends on it stays `outdated`, and the other chain is `current`.
- **AC-4** (error path) Given a preview, when another entry is committed before the run, or the run names another list digest, then it fails with `conflict` and commits nothing.
- **AC-5** (error path) Given a named element whose outdated input is not named, then the call is refused and lists that input.
- **AC-6** Given a fit with a random start, when recomputed on the same inputs, then its value digest is the same.
- **AC-7** (replay) Given the entry of AC-1, when replayed in exact mode, then the outcome is `IDENTICAL`, unless a command in it has not been audited for replay; then the gap is named.

In the library `fid-dep`:

- **AC-8** Given fixture `fixtures/core/dep/recomp/diamond` (a → b, a → c, b → d, c → d; IDs ordered c < b; all `outdated` after a change of a), when recomputed, then the processing order is c, b, d and all three are `current`.
- **AC-9** (error path) Given fixture `fixtures/core/dep/recomp/chain1000` and cancellation after 100 elements, then every element keeps its pre-recompute state and output.

## Design

- **Registry command(s):** `project.recompute_dependents@1`, W2, D0, undo `head_move`, dry run supported; params `{ elements?: [id], head?: digest, list?: digest }`, where a call without `elements` means everything outdated, and `head` and `list` are required except in a dry run; result `{ head, list, done, failed, not_run, elements: [row] }` with counts and one row for each element, those that failed first; a row has the name, the command, the old and new digest, the outcome and `other_program`. A pass has at most 2,000 elements, so that its answer can be read.
- **Event:** `project.recompute_dependents@1` with the rows and the values. For the element tree each row is a slot of the active stage: `current` with the new digest, or `failed`.
- **Data structures:** `fid_dep::recompute`: `RecomputePlan`, `ElementOutcome`; an overlay `StateView` over the head that gives the recomputed values and slots.
- **Algorithm:** collect the scope; Kahn's algorithm with a `BTreeSet` ready-queue keyed by entity ID; for each element, if an input failed or is blocked leave it `outdated`, else read its recorded call (`RecordedCall`), run it through `SubRuns` on the overlay, take the value from its event and lay it over; at the end compare the list with the one named and return one event.
- **Errors:** `conflict`, `cancelled`, `validation` (empty scope, unknown element, missing inputs), `precondition`.
- **Determinism:** D0 for the order and the entry; the values keep the class of their command.
- **Performance budget:** ordering 100,000 elements in < 100 ms, excluding element computation [unverified until measured].
- **Crate:** `fid-dep` (module `recompute`: order, outcomes), `fid-compose` (handler, view, event).

## Test fixtures

`fixtures/core/dep/recomp/` (`diamond`, `fail_b`, `chain1000`, `kernel_d0`): synthetic projects built by a committed generator with fixed seeds, using test element types whose handlers are pure functions; CC-BY-4.0.

## Build prompt

> Build `project.recompute_dependents@1` as D-111 and the requirements above say. In `fid-dep`, module `recompute`, keep the order (Kahn with a `BTreeSet`, ascending entity ID) and the isolation of failures; the scope is everything outdated or named elements, and a named element with an outdated input that is not named is refused. In `fid-compose`, write the handler: read each element's recorded call, run it through `SubRuns` of `ExecCaps` on a view that lays the new values over the head, take only the value from its event, and put it under the old ID with one event of the command's own. A dry run returns the list with the head and the digest of the list; a run has to name both. No crate of a fit or construction changes. Tests: AC-1 to AC-7 with the real program, AC-8 and AC-9 in the library. Constraints: CONSTITUTION C1 (values of record only from the kernel), §4 (fixed order, no std HashMap or HashSet in order-relevant code), §8 (no panic, no unsafe).

## Open questions

- `SubRuns` and `RecordedCall` are built with the replay runner; D-111 has the agreed interface. Until then the command is tested with a stand-in and is not in the shipped program.
- The library was built for a command with other parameters (`scope`) that ran as a job. That part goes when the command above is built.
- The list has the digests of the values and not yet the values, nor the approvals of REQ-014. Both come with the command, which knows the project.
- Before alignments come into scope, `alignment_state` and "made by a person" have to be bound to a digest (D-111).

## Children

_Leaf: none._
