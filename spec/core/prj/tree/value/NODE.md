---
id: CORE.PRJ.TREE.VALUE
title: Show the value of an element
level: 4
parent: CORE.PRJ.TREE
kind: task
status: leaf
phase: P0
size: S
owners: []
claimed_by:
built_in: [fid-project-cmd]
built_pr: 881
satisfies: [REQ-CORE.PRJ.TREE-006]
covers: []
depends_on: [CORE.PRJ.TREE.QUERY, CORE.PRJ.STAGE.SWITCH, AUTO.SURF.COMPOSE]
side_effect: R0
determinism: D0
cli: [fid project show-value]
mcp: [project_show_value]
journal: []
updated: 2026-12-15
---

# CORE.PRJ.TREE.VALUE: Show the value of an element

## Purpose

`project.describe_element@1` gives the digest of what an element is in each stage, but not the value behind it. This command gives the value: the points of a point set, or a fitted feature with its residuals and the parameters of the fit.

## Scope

**In:** the command `project.show_value@1` for the values that the project state holds.
**Out:** values in the blob store, such as meshes and point clouds (`CORE.STO`); parts of a value; export to a file (`IO`); tables and reports (`RPT`).

## Requirements

- **REQ-CORE.PRJ.TREE.VALUE-001** When `project.show_value@1` runs for an element and a stage, the system shall return the value whose digest stands in the slot of the element for that stage, unchanged.
- **REQ-CORE.PRJ.TREE.VALUE-002** When no stage is given, the command shall use the active stage, which the result names like a given one.
- **REQ-CORE.PRJ.TREE.VALUE-003** The result shall have the state of the slot, so that an outdated value is not taken for a current one.
- **REQ-CORE.PRJ.TREE.VALUE-004** If the ID is not that of an element or the stage does not exist, then the command shall return `not_found`.
- **REQ-CORE.PRJ.TREE.VALUE-005** If the element has no value in the stage, then the command shall be refused with a message that says so.

## Acceptance criteria

- **AC-1** Given a point set, when its value is shown, then the result has the points in metres with every bit, and the SHA-256 of the canonical JSON of the value is the digest.
- **AC-2** Given two stages and a point set that was made in the first, then its value is shown for the first stage, and refused for the second.
- **AC-3** (error path) Given the ID of a group, an unknown ID or an unknown stage, then `not_found`.
- **AC-4** Given the largest set that `geo.create_point_set@1` takes, with coordinates of 17 digits, then its value is shown whole.
- **AC-5** Given a project that is open for reading only, then the command works, and the journal has no new entry.

## Design

- **Registry command:** `project.show_value@1` R0, D0; params `{id, stage?}`; result `{id, type, stage, state, digest, value}`.
- **Algorithm:** read the slots of the element from the state view, then the entity whose ID is the digest (`GEO.TYPES.GIVEN`, "State view").
- **Size:** a reply may have 1 MiB. The values that an event can bring are smaller than that (AC-4).
- **Errors:** `not_found/unknown_entity`, `precondition/false` (no value, or one that the state does not hold).
- **Crate:** `fid-project-cmd` (module `value`).

## Test fixtures

None: the points stand in the tests.

## Build prompt

> In crate `fid-project-cmd`, add module `value` with `project.show_value@1` (R0, D0; CLI `fid project show-value`, MCP `project_show_value`): params `id` and optional `stage`, which is the active stage when it is left out. Read the slot of the element, then the entity of the state view whose ID is the digest in the slot, and return the value unchanged with type, stage, state and digest. `not_found` for an unknown element or stage, `precondition/false` without a value. Tests: AC-1..AC-5 in `fid-compose`. Constraints: CONSTITUTION §3 Reads (D-031), §8.

## Open questions

- `GEO.TYPES.GIVEN` made the first value that this command can show. It is not in `depends_on`, because it depends on `CORE.PRJ.TREE` itself.
- **Maintainer waiver of AGENTS rule 1, 2026-12-15:** this page and its code are one change, because the page records what the code does and nothing else depends on it yet.
- A value that holds text from outside, such as a name in an imported file, has to carry the untrusted marker in it. The two kinds of values that exist hold none.

## Children

_Leaf: none._
