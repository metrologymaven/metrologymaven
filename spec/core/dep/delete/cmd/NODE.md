---
id: CORE.DEP.DELETE.CMD
title: The command, its refusals and its dry run
level: 4
parent: CORE.DEP.DELETE
kind: feature
status: leaf
phase: P0
size: M
owners: []
claimed_by:
satisfies: [REQ-CORE.DEP.DELETE-003, REQ-CORE.DEP.DELETE-004, REQ-CORE.DEP.DELETE-005]
covers: []
depends_on: [CORE.DEP.DELETE.STATE, CORE.DEP.DELETE.USES]
side_effect: W2
determinism: D0
cli: [fid project delete-element]
mcp: [project_delete_element]
journal: [project.delete_element@1]
built_in: [fid-project-cmd, fid-compose]
updated: 2026-12-23
---

# CORE.DEP.DELETE.CMD: The command, its refusals and its dry run

## Purpose

`project.delete_element@1` deletes what is named, or says what stands in the way and what to do.

## Scope

**In:**
- The command for one or several elements, groups, selections and scan results
- Its refusals, its dry run and the reason for results

**Out** (and which node owns it instead):
- What needs an element (`CORE.DEP.DELETE.USES`)
- What the event means (`CORE.DEP.DELETE.STATE`)

## Requirements

- **REQ-CORE.DEP.DELETE.CMD-001** When every use of the named elements is among them, the command shall delete them in one entry.
- **REQ-CORE.DEP.DELETE.CMD-002** If something else needs one of them, then the command shall refuse with `precondition/false` and shall name at most 6 of these things and their total number, with what is outdated only listed apart as "delete with it".
- **REQ-CORE.DEP.DELETE.CMD-003** The refusal shall give the list that would work, or name the command that shows it when that list has more than 20 IDs, or say that there is none and why.
- **REQ-CORE.DEP.DELETE.CMD-004** The command shall never delete an element that was not named.
- **REQ-CORE.DEP.DELETE.CMD-005** If a named element is a measured or imported result and no reason is given, then the command shall refuse and say that a reason is needed.
- **REQ-CORE.DEP.DELETE.CMD-006** If a named group is not empty, then the command shall refuse and say how many elements it has.
- **REQ-CORE.DEP.DELETE.CMD-007** The answer shall say how many elements were deleted, that the history keeps them, and that `journal.undo@1` brings them back.
- **REQ-CORE.DEP.DELETE.CMD-008** The root of the tree shall not be deletable.

## Acceptance criteria

- **AC-1** Given a point set with a fitted plane, then deleting the points is refused and names the plane; deleting both works in one entry, and one undo brings both back with their digests.
- **AC-2** Given a frame that only an outdated element uses, then after deleting the element the frame can be deleted.
- **AC-3** Given a dry run of the points alone, then it is refused like the call itself, with the points and the plane as the list that would work, and nothing is written.
- **AC-4** (error path) Given an imported result without a reason, then it is refused; with one, the entry has the reason.
- **AC-5** (error path) Given a list with one unknown ID, then nothing is deleted and the refusal names it.
- **AC-6** Given an agent, then it deletes on its own branch, and the working branch still has the element until the branch is promoted.
- **AC-7** (error path) Given an agent's branch with a fit on points that were deleted on the working branch meanwhile, then it is not promoted.
- **AC-8** Given names in place of IDs at the command line, then they are looked up (`AUTO.CLI.NAMES`).

## Design

- **Registry command(s):** `project.delete_element@1` (W2, D0, undo by a move of the head). Params `ids` (1 to 10,000 IDs, `x-ref: entity`), `reason` (text of 1 to 500 characters, untrusted). Result `{deleted, ids, note, reason}`.
- **CLI:** `fid project delete-element --ids Top --ids P [--reason "wrong probe"]`. **MCP:** `project_delete_element`.
- **Errors:** `not_found`, `precondition/false`, `validation/schema`.
- **Determinism:** D0.
- **Crate:** `fid-compose` (module `delete`), definition in `fid-project-cmd`

## Test fixtures

None; the tests make a project with the real program.

## Build prompt

> Define `project.delete_element@1` in `fid-project-cmd` and handle it in `fid-compose`, because only there everything that can name an element is known. Look at `uses` for the named IDs; refuse with the names of what is in the way, or write one event `ElementsDeleted`. The refusal has the list that would work. A result (`results.*`, `qif.*`) needs `reason`. Tell `fid_program::stage` that no program holds the command. Tests: AC-1..AC-8 with the real program. Constraints: never delete what was not named; no panic; the reason is untrusted text.

## Open questions

- None.

## Children

_Leaf: none._
