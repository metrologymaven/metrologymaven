---
id: CORE.DEP.DELETE.USES
title: What needs an element
level: 4
parent: CORE.DEP.DELETE
kind: task
status: leaf
phase: P0
size: M
owners: []
claimed_by:
satisfies: [REQ-CORE.DEP.DELETE-003]
covers: []
depends_on: [CORE.DEP.EDGE, CORE.PRJ.TREE]
side_effect: R0
determinism: D0
cli: [fid project show-uses]
mcp: [project_show_uses]
journal: []
updated: 2026-12-22
---

# CORE.DEP.DELETE.USES: What needs an element

## Purpose

One function answers what in the current state needs an element, so that the command can refuse and say why, and so that the list of holders stands in one place.

## Scope

**In:**
- Everything in the state of the branch that names an element, in every live stage

**Out** (and which node owns it instead):
- The edges themselves (`CORE.DEP.EDGE`)
- What is done with the answer (`CORE.DEP.DELETE.CMD`)

## Requirements

- **REQ-CORE.DEP.DELETE.USES-001** The answer shall name, for a set of IDs, each thing outside the set that needs one of them, with its kind, its ID, its name if it has one, and the element that it needs.
- **REQ-CORE.DEP.DELETE.USES-002** The answer shall cover elements made from the element, scan results, selections and stored queries, colour maps, alignments, alignment groups, CAD groups and layers, saved views, program versions and drafts that share the element, results whose record of the import it is, and bindings that exist only through an imported result.
- **REQ-CORE.DEP.DELETE.USES-003** The answer shall say apart what is only outdated, failed or not computed.
- **REQ-CORE.DEP.DELETE.USES-004** Where something needs the element in another stage than the active one only, the answer shall name that stage.
- **REQ-CORE.DEP.DELETE.USES-005** The answer shall give the smallest larger set that could be deleted whole, if there is one: the set with everything that was made from it, unless something in the way cannot be deleted by the same command.
- **REQ-CORE.DEP.DELETE.USES-007** When somebody asks, the project shall show the answer of these requirements without deleting anything.
- **REQ-CORE.DEP.DELETE.USES-006** If a kind of thing that can name an element is in the program and not in this answer, then a test shall fail.

## Acceptance criteria

- **AC-1** For each holder of REQ-002: given an element and that holder, then the answer names it; without it, the answer is empty.
- **AC-2** Given a cloud, a mesh made from it and a comparison on the mesh, then the answer for the cloud names the mesh, and the larger set has all three.
- **AC-3** Given a plane that is current in the second stage only, then the answer for its points names that stage.
- **AC-4** Given two imported results of one characteristic in one plan, then neither is needed by the binding of a rule to it; given one, it is.
- **AC-5** (error path) Given an alignment in the way, then there is no larger set, and the answer names the command that deletes the alignment.
- **AC-7** Given a point set with a fitted plane, then `project.show_uses@1` for the points names the plane and gives both as the list that can be deleted.
- **AC-6** Given the list of the events that change the project, then each is known to the answer or is listed as one that names no element, with the reason.

## Design

- **Data structures:** `Use { holder, id, name, needs, state, stage }`.
- **Registry command(s):** `project.show_uses@1` (R0, D0). Params `ids` (1 to 10,000). Result `{uses, outdated, total, would_work, note}`, at most 100 of each list. CLI `fid project show-uses --ids Top`, MCP `project_show_uses`. A dry run on the bus answers with events only, so a list that cannot be deleted is explained here.
- **Algorithm:** the edges of the geometry and of the scans (`fid-compose::depend`), walked to a fixed point; one small function for each other holder.
- **Errors:** those of reading the state.
- **Determinism:** D0; sorted by holder and ID.
- **Performance budget:** a project with 10,000 elements in under 1 s [unverified].
- **Crate:** `fid-compose` (module `uses`)

## Test fixtures

None; the tests make projects.

## Build prompt

> In crate `fid-compose`, add module `uses` with `uses(view, ids) -> Uses { blocking, outdated, larger }`. Walk the edges that `depend` knows; add alignments and their groups, colour maps, CAD groups and layers, saved views, programs that share the element, and bindings of rules and uncertainties whose characteristic has no other result in the plan. Tests: AC-1..AC-6, one failing test for each holder first. Constraints: read only; D0; no panic.

## Open questions

- None.

## Children

_Leaf: none._
