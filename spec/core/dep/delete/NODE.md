---
id: CORE.DEP.DELETE
title: Delete elements
level: 3
parent: CORE.DEP
kind: module
status: split
phase: P0
size: L
owners: []
claimed_by:
satisfies: [REQ-CORE.DEP-012]
covers: []
depends_on: [CORE.BUS.PIPE, CORE.PRJ.TREE, CORE.DEP.EDGE]
cli: [fid project delete-element]
mcp: [project_delete_element]
journal: [project.delete_element@1]
updated: 2026-12-22
---

# CORE.DEP.DELETE: Delete elements

## Purpose

A user can take a wrong or superfluous element out of the current state of a project. The history keeps it, one undo brings it back, and nothing current loses what it rests on. [D-114](../../../../decisions/D-114-delete-an-element.md) has the rules; its numbers are cited here.

## Scope

**In:**
- Elements of the tree, empty groups, selections and results of scan commands
- What else needs them, and the refusal that names it
- What reports and statistics say about deleted results

**Out** (and which node owns it instead):
- Frames, CAD groups and layers, alignments, views and stages, which have commands of their own (`GEO.FRAME`, `GEO.CAD.GROUP`, `ALN`, `VIZ.VIEW`, `CORE.PRJ.STAGE`)
- Freeing space and erasing personal data (retention, a command of its own)

## Requirements

- **REQ-CORE.DEP.DELETE-001** When elements are deleted, the project shall have them in no list, picture or new calculation of any stage, and shall keep their values and entries in the journal and in older states.
- **REQ-CORE.DEP.DELETE-002** When a deletion is undone, each element shall be back with its ID, name, place, values and dependencies.
- **REQ-CORE.DEP.DELETE-003** While something current needs an element, the project shall refuse to delete it and shall name what needs it.
- **REQ-CORE.DEP.DELETE-004** The project shall delete exactly the elements that were named.
- **REQ-CORE.DEP.DELETE-005** If a measured or imported result is to be deleted without a reason, then the project shall refuse.
- **REQ-CORE.DEP.DELETE-006** Reports and statistics of a data set from which results were deleted shall say how many.

## Interfaces

- **Offers:** the event `ElementsDeleted`; the list of what needs an element.
- **Commands:** `project.delete_element@1` (W2).
- **Consumes:** the dependency edges (`CORE.DEP.EDGE`), the operations of scans and alignments.

## Open questions

- Rule 12 of D-114 (data sets and dashboards): the program has neither yet. The leaf that stores them adds itself to the list of `USES`.
- Rule 6 (signed and released results): the program has no signed or released record yet. An exported report does not change, because it is stored whole.
- Rule 8: an import that makes a deleted ID anew works; that its answer says so needs a member in the results of `import.*`. An import is whole or not at all, so a file of which only some results were deleted is refused with `id_collision`; the way back is an undo.
- A characteristic with a rule, a model or a declared uncertainty keeps its last result, and no command takes such a binding back. A result under a wrong characteristic that has a rule can only be undone.
- A group of alignments keeps at least one member and has no command that deletes it, so its last member cannot be deleted.
- A branch that is no fast-forward is not promoted at all, so work on something that was deleted meanwhile is refused too, without the list of rule 3. Whoever adds a rebase has to check it.

## Children

| ID | Title | Satisfies | Covers |
|---|---|---|---|
| CORE.DEP.DELETE.STATE | The event and what it takes out of the state (leaf) | 001 002 | none |
| CORE.DEP.DELETE.USES | What needs an element (leaf) | 003 | none |
| CORE.DEP.DELETE.CMD | The command, its refusals and its dry run (leaf) | 003 004 005 | none |
| CORE.DEP.DELETE.TOLD | Reports and statistics say what was deleted (leaf) | 006 | none |
