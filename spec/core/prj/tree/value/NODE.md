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
satisfies: [REQ-CORE.PRJ.TREE-008]
covers: []
depends_on: [CORE.PRJ.TREE.QUERY, CORE.PRJ.STAGE.SWITCH]
side_effect: R0
determinism: D0
cli: [fid project show-value]
mcp: [project_show_value]
journal: []
updated: 2026-12-22
---

# CORE.PRJ.TREE.VALUE: Show the value of an element

## Purpose

`project.describe_element@1` gives the digest of what an element is in each stage, but not the value behind it. This command gives the value: the points of a point set, a fitted feature with its residuals and the parameters of the fit, or an imported result with its value, its unit and the file it came from.

## Scope

**In:** the command `project.show_value@1` for the values that the project state holds.
**Out:** values in the blob store, such as meshes and point clouds (`CORE.STO`); parts of a value; export to a file (`IO`); tables and reports (`RPT`).

## Requirements

- **REQ-CORE.PRJ.TREE.VALUE-001** When `project.show_value@1` runs for an element and a stage, the system shall return the value whose digest stands in the slot of the element for that stage, unchanged.
- **REQ-CORE.PRJ.TREE.VALUE-002** When no stage is given, the command shall use the active stage, which the result names like a given one.
- **REQ-CORE.PRJ.TREE.VALUE-003** The result shall have the state of the slot, so that an outdated value is not taken for a current one.
- **REQ-CORE.PRJ.TREE.VALUE-004** If the ID is not that of an element or the stage is not a live stage of the project, then the command shall return `not_found`.
- **REQ-CORE.PRJ.TREE.VALUE-005** If the element has no value in the stage, then the command shall be refused with a message that says so.
- **REQ-CORE.PRJ.TREE.VALUE-006** When the element was imported, the result shall have the name, the format and the digest of the file, and the row or the line of the value in the file if the import kept it.
- **REQ-CORE.PRJ.TREE.VALUE-007** When the value is in a frame with a scale, the result shall say how many metres one unit of its coordinates is, or, for a value that is not current, that this is not known.

## Acceptance criteria

- **AC-1** Given a point set, when its value is shown, then the result has the points in metres with every bit, and the SHA-256 of the canonical JSON of the value is the digest.
- **AC-2** Given two stages and a point set that was made in the first, then its value is shown for the first stage, and refused for the second. When the first is removed, then its value is `not_found`, although the element still has the slot.
- **AC-3** (error path) Given the ID of a group, an unknown ID or an unknown stage, then `not_found`.
- **AC-4** Given the largest set that `geo.create_point_set@1` takes, with coordinates as long as canonical JSON writes them (25 characters), then its value is shown whole in a reply under 1 MiB.
- **AC-5** Given a project that is open for reading only, then the command works, and the journal has no new entry.
- **AC-6** Given an outdated slot, then the result says `outdated`; and given a digest whose value the state does not hold, or holds as something else than a value, then the command is refused with the digest.
- **AC-7** Given a table of results of which one row was left out, when a later result is shown, then the answer has its value and unit as written, the name and digest of the file, and its true row or line or the number of the reading, never a wrong row.
- **AC-8** (error path) Given an imported mesh, then the command is refused with a message that says that a mesh cannot be shown. The same holds for a mesh that was placed in a frame.
- **AC-9** Given a point set in a frame with a scale, when the frame gets another scale, then the outdated value is shown without a factor and without mm, not with the new scale.
- **AC-10** Given the result schemas of the commands that make values, then every length and angle that they declare is declared in the schema of the shown value too.

## Design

- **Registry command:** `project.show_value@1` R0, D0; params `{id, stage?}`; result `{id, type, stage, state, digest, value, source?, metres_per_unit?}`, where `source` is `{file, format, sha256, row?, line? or reading?}`: the row of a sheet, the line of a text file, or, if the import kept neither, which reading it was.
- **Algorithm:** check the stage against the stage list, where removed stages are marked; read the slots of the element from the state view, then the entity whose ID is the digest and whose kind starts with `value.` (`GEO.TYPES.GIVEN`, "State view").
- **Size:** the largest point set makes a result of about 800 KB (AC-4). The CLI and the control channel take 1 MiB. Over MCP the same reply also has a text of about 1.1 MB, and no limit stands in the way there; an agent's program may cut it, so the command is not the way to give an agent thousands of points.
- **Beside the value:** what a crate of a higher layer knows (`source`, `metres_per_unit`) comes from the composition through the trait `Beside`. An imported value of more than 900 KiB is refused with its size.
- **Errors:** `not_found/unknown_entity`, `precondition/false` (no value, or one that the state does not hold).
- **Crate:** `fid-project-cmd` (module `value`).

## Test fixtures

None: the points stand in the tests.

## Build prompt

> In crate `fid-project-cmd`, add module `value` with `project.show_value@1` (R0, D0; CLI `fid project show-value`, MCP `project_show_value`): params `id` and optional `stage`, which is the active stage when it is left out. Read the slot of the element, then the entity of the state view whose ID is the digest in the slot, and return the value unchanged with type, stage, state and digest. `not_found` for an unknown element and for a stage that is unknown or removed, `precondition/false` without a value. Tests: AC-1..AC-5 in `fid-compose`, AC-6 in `fid-project-cmd`. Constraints: CONSTITUTION §3 Reads (D-031), §8.

## Open questions

- `GEO.TYPES.GIVEN` made the first value that this command can show. It is not in `depends_on`, because it depends on `CORE.PRJ.TREE` itself.
- The composition (`AUTO.SURF.COMPOSE`) puts the values into the state view. It is of a higher layer, so it is not in `depends_on` either; this node only asks that the state view holds a value under its digest.
- A part of a value, for an agent that cannot take the whole: a page of points would need a parameter and a new version of the result.
- The result schema says only that a value is an object, because the kinds of values belong to higher layers (`GEO`, `KRN`); branches for the values this program makes give the units of their numbers. Over MCP, texts in a value are therefore marked as untrusted; numbers are not touched.
- **Maintainer waiver of AGENTS rule 1, 2026-12-15:** this page and its code are one change, because the page records what the code does and nothing else depends on it yet. The same holds for the page of the parent, which gets REQ-CORE.PRJ.TREE-008, the row of this leaf and the names of the command.
- A value that holds text from outside, such as a name in an imported file, has to carry the untrusted marker in it. An imported result holds such texts without a marker: they are part of the stored value, which is shown unchanged; over MCP every text in a value is marked.
- **Warnings (2026-12-23).** The result has a member `warnings` where there is something that must not be missed of the value. This crate knows no kind of value, so the composition brings the function that says it (`value::Remarks`). It is how a value that an older version made is marked: nothing is calculated again, and the stored value stays as it is.

## Children

_Leaf: none._
