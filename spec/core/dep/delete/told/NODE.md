---
id: CORE.DEP.DELETE.TOLD
title: Reports and statistics say what was deleted
level: 4
parent: CORE.DEP.DELETE
kind: task
status: leaf
phase: P0
size: S
owners: []
claimed_by:
satisfies: [REQ-CORE.DEP.DELETE-006]
covers: []
depends_on: [CORE.DEP.DELETE.STATE]
side_effect: R0
determinism: D0
cli: []
mcp: []
journal: []
updated: 2026-12-22
---

# CORE.DEP.DELETE.TOLD: Reports and statistics say what was deleted

## Purpose

Deleting a bad result must not make a part or a process look good. So whatever shows results of a data set also says how many of it were deleted.

## Scope

**In:**
- The number of deleted results of a plan and a stage, with their reasons
- The sentence in the report and in the answers of statistics

**Out** (and which node owns it instead):
- The layout of reports (`RPT.DESIGN`) and the statistics themselves (`RPT.STATS`)

## Requirements

- **REQ-CORE.DEP.DELETE.TOLD-001** The state shall give, for a plan and a stage, the number of deleted results with their characteristics and reasons.
- **REQ-CORE.DEP.DELETE.TOLD-002** When a report shows results of a plan from which results were deleted, it shall say "N results were deleted".
- **REQ-CORE.DEP.DELETE.TOLD-003** When a statistic of such results is computed, its answer shall have the number of the deleted ones and shall give the reasons on request.
- **REQ-CORE.DEP.DELETE.TOLD-004** When a deletion is undone, or the result was imported again, the number shall no longer count it.

## Acceptance criteria

- **AC-1** Given fifty imported results of which one was deleted with a reason, then the summary, the capability and the report say that 1 result was deleted.
- **AC-2** Given the undo of that deletion, then none of them says it.
- **AC-3** (error path) Given a reason with markup or control characters, then the report shows it as text.

## Design

- **Algorithm:** the set of deleted IDs of `CORE.DEP.DELETE.STATE` with the values that the state keeps.
- **Errors:** none of its own.
- **Determinism:** D0.
- **Performance budget:** one pass over the deleted IDs.
- **Crate:** `fid-compose` (module `delete`), used by its reports and statistics

## Test fixtures

None; the tests import a table of results.

## Build prompt

> In `fid-compose`, add to module `delete` a function that gives the deleted results of a plan and a stage with their reasons, from the set of deleted IDs and the kept values. Use it in the report and in the statistics: "N results were deleted", and the reasons on request. Tests: AC-1..AC-3. Constraints: the reason is untrusted text; D0.

## Open questions

- None.

## Children

_Leaf: none._
