---
id: CORE.DEP.DELETE.STATE
title: The event and what it takes out of the state
level: 4
parent: CORE.DEP.DELETE
kind: task
status: leaf
phase: P0
size: M
owners: []
claimed_by:
satisfies: [REQ-CORE.DEP.DELETE-001, REQ-CORE.DEP.DELETE-002]
covers: []
depends_on: [CORE.PRJ.TREE, CORE.DEP.EDGE]
side_effect: R0
determinism: D0
cli: []
mcp: []
journal: []
built_in: [fid-project, fid-geo-cmd, fid-compose]
updated: 2026-12-23
---

# CORE.DEP.DELETE.STATE: The event and what it takes out of the state

## Purpose

One event takes elements out of everything that is folded from the journal, and whatever is computed again from older entries still finds the values.

## Scope

**In:**
- The event `ElementsDeleted` and its fold in the element tree, the geometry, the selections and the scan results
- Older entries that name a deleted element, when they are read again

**Out** (and which node owns it instead):
- Who may delete what, and when (`CORE.DEP.DELETE.USES`, `CORE.DEP.DELETE.CMD`)

## Requirements

- **REQ-CORE.DEP.DELETE.STATE-001** When `ElementsDeleted` is folded, the state shall no longer have the elements, their place among the children of their group, their edges, their frame and their part in the implicit default stage.
- **REQ-CORE.DEP.DELETE.STATE-002** The state shall keep the values of deleted elements, found by their digest.
- **REQ-CORE.DEP.DELETE.STATE-003** If the event names an ID that the state does not have, or one twice, then the fold shall refuse it and change nothing.
- **REQ-CORE.DEP.DELETE.STATE-004** When an entry before the deletion is computed again, it shall use the deleted input as it was then.
- **REQ-CORE.DEP.DELETE.STATE-005** When a deleted ID is made anew by a later entry, the state shall have the new element.
- **REQ-CORE.DEP.DELETE.STATE-006** The state shall say which IDs were deleted on the branch and have not come back.

## Acceptance criteria

- **AC-1** Given a point set and a plane fitted to it, when both are deleted and that is undone, then list, values, dependencies and the digest of the tree are what they were.
- **AC-2** Given an alignment that ran on a feature that is deleted later, then `align.list_alignments@1` and every other command of alignments still answer.
- **AC-3** Given a scan result that is deleted and then made again by the same command, then it is there; given one that was made from a deleted cloud before, then the project opens and an older state shows both.
- **AC-4** Given an element that was moved into a frame, when it is deleted, then the frame can be deleted; after two undos both are back.
- **AC-5** (error path) Given an event with an unknown ID, then the project does not open, and the refusal names the ID.
- **AC-6** Given a deleted import, when the same file is imported again into the same stage, then the elements are there with the same IDs.

## Design

- **Data structures:** `ElementsDeleted { "elements", "scans", "selections": lists of IDs, "reason": text or null }`, one list for each layer that folds it; `Tree::deleted()` has each deleted element, as it was, with the reason.
- **Algorithm:** the tree takes the elements out, with a rollback like every other event, and lowers the count of data in the default stage; creation takes an ID out of the set of deleted ones. The geometry drops placement, edges, states, selections and queries. Scan results are folded in the order of the entries: what is deleted is marked and dropped at the end unless it was made again. An alignment looks its recorded input up by digest when the tree has no such element.
- **Errors:** `not_found`, `schema`; a broken entry stops the opening.
- **Determinism:** D0.
- **Performance budget:** 10,000 IDs in one event in under 1 s [unverified].
- **Crate:** `fid-project` (tree), `fid-geo-cmd`, `fid-compose`

## Test fixtures

None; the tests make projects.

## Build prompt

> In `fid-project`, add the core event `ElementsDeleted` with the lists `elements`, `scans` and `selections` (no ID twice, at most 10,000 each) and `reason`, with rollback, and the deleted elements. In `fid-geo-cmd`, take the same IDs out of placement, edges, states, selections, queries and entities. In `fid-compose`, add the event to the lists of events of the tree and the geometry, fold deletions of scan results in the order of the entries, and let `inspection::elements` load a recorded input by its digest when the element is gone. Tests: AC-1..AC-6. Constraints: CONSTITUTION §8 (no panic), D0.

## Open questions

- None.

## Children

_Leaf: none._
