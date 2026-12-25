---
id: KRN.CONS.OPS.TABLE
title: Support table, dispatch and the six operation commands
level: 4
parent: KRN.CONS.OPS
kind: feature
status: leaf
phase: P1a
size: M
owners: []
claimed_by:
satisfies: [REQ-KRN.CONS.OPS-001, REQ-KRN.CONS.OPS-002, REQ-KRN.CONS.OPS-005]
covers: [PCD.CON.01, PW.CON.04]
depends_on: [KRN.CONS.DECL, KRN.CONS.OPS.INTLIN, KRN.CONS.OPS.INTQUAD, KRN.CONS.OPS.PROJ, KRN.CONS.OPS.OFFS, KRN.CONS.OPS.MID, KRN.MAN.CARD]
side_effect: W2
determinism: D0
cli: [fid construct intersect-elements, fid construct project-element, fid construct offset-element, fid construct midpoint-elements, fid construct symmetry-elements, fid construct bisect-elements]
mcp: [construct_intersect_elements, construct_project_element, construct_offset_element, construct_midpoint_elements, construct_symmetry_elements, construct_bisect_elements]
journal: [construct.intersect_elements@1, construct.project_element@1, construct.offset_element@1, construct.midpoint_elements@1, construct.symmetry_elements@1, construct.bisect_elements@1]
updated: 2026-12-15
built_in: [fid-construct]
built_pr: 825
---

# KRN.CONS.OPS.TABLE: Support table, dispatch and the six operation commands

## Purpose

The user-facing side of the construction operations. A single support table, served as data, says which combinations of an operation and its one to three input kinds are defined and which algorithm implements each; the six registry commands look up the table, dispatch to the variant in the sibling leaves, and return `Undefined{reason: unsupported_pair}` for anything not listed. `AUTO` docs and `VIZ` menus read the same table.

## Scope

**In:** the support table (operation, ordered input kinds, algorithm ID, required parameters) as a sorted static array and as canonical JSON for consumers; kind normalisation (for example a point-like centre); dispatch; the six command data rows; spec cards for the commands' dispatch.
**Out:** the geometric variants (`KRN.CONS.OPS.INTLIN`, `KRN.CONS.OPS.INTQUAD`, `KRN.CONS.OPS.PROJ`, `KRN.CONS.OPS.OFFS`, `KRN.CONS.OPS.MID`); menus and docs that render the table (`VIZ`, `AUTO`).

## Requirements

- **REQ-KRN.CONS.OPS.TABLE-001** The module shall publish one support table listing every defined (operation, input kinds) triple with its algorithm ID and required parameters, sorted by a total order, as data and as canonical JSON with a digest.
- **REQ-KRN.CONS.OPS.TABLE-002** When an operation command runs, the system shall dispatch to the algorithm the table names for the inputs' kinds in the given order, trying the swapped order only where the table marks the operation symmetric.
- **REQ-KRN.CONS.OPS.TABLE-003** If no table row matches, then the command shall return `Undefined{reason: unsupported_pair, op, kinds}` and journal nothing.
- **REQ-KRN.CONS.OPS.TABLE-004** CI shall fail if any table row names an algorithm without a spec card or without an implementation, or if any implemented variant is missing from the table.
- **REQ-KRN.CONS.OPS.TABLE-005** When a command is committed, the system shall journal one `construct.<verb_object>@1` event with the dispatched algorithm ID, input element IDs, parameter digest and output digest; a dry run shall return the R1 result and journal nothing.
- **REQ-KRN.CONS.OPS.TABLE-006** If the input kinds leave more than one algorithm (an axial and a radial offset of a 3D circle), then the command shall require the parameter `variant`, which names the last segment of the algorithm ID.
- **REQ-KRN.CONS.OPS.TABLE-007** If a call gives a named parameter that the dispatched algorithm never reads, or a value that is not one of its choices, then the command shall fail with `InvalidParams` naming the parameter.
- **REQ-KRN.CONS.OPS.TABLE-008** When a call names a side with `toward`, the module shall take the sign of `distance`, the order of the branches, the sign of the signed distance and the choice between two bisectors from that direction instead of the stored one.

## Acceptance criteria

- **AC-1** Given fixture `fixtures/cons/ops-table-v1` (one case per table row), when each of the six commands runs with `--json`, then the dispatched algorithm ID equals the row's and the result equals a direct call of the variant bit for bit.
- **AC-2** Given `fid construct intersect-elements` with a sphere then a line (symmetric operation), then it dispatches to `line_sphere` with inputs swapped and records that order in the journal.
- **AC-3** (error path) Given `fid construct bisect-elements` on a point and a sphere, then it returns `Undefined{reason: unsupported_pair}` and journals nothing.
- **AC-4** Given the table, when the CI table check runs, then every row has a card and an implementation and every implemented variant has a row.
- **AC-5** Given a committed AC-1 case, when replayed in exact mode, then the outcome is `IDENTICAL`.
- **AC-6** Given each AC-1 case in which a stored direction decides, when `toward` points along that direction, then the result is that of the plain call, and when it points the other way, then it is that of the opposite distance or branch. Given a projection without `toward`, then the distance has no sign.

## Design

- **Registry command(s):** `construct.intersect_elements@1`, `construct.project_element@1`, `construct.offset_element@1`, `construct.midpoint_elements@1`, `construct.symmetry_elements@1`, `construct.bisect_elements@1`; all W2 (dry-run R1). Params: ordered input element handles, `variant` (offset only), the named parameters (`rule`, `branch`, `distance` with unit, `allow_intersecting`), thresholds. Result: the constructed element and diagnostics (angle between the inputs of an intersection, angle to the normal for a projection, skew distance, tangency margin, signed distance before projection, or one without a sign when the call names no side; the angle between the inputs of a bisector or a symmetry, the distance between two lines that are halved, the distance between the axes of two circles; the gap with an error).
- **Data structures:** `SupportRow { op, kinds: &'static [TableKind], symmetric: bool, algorithm: &'static str, params: &'static [ParamSpec] }` with 30 rows for 27 algorithms; table sorted by (op, kinds, algorithm) for binary search. One to three kinds: three planes meet in a point, and a plane or circle is offset without a second input. `ParamSpec` has the name, quantity kind, allowed choices and whether the algorithm always needs it.
- **Algorithm:** normalise kinds (`located` for a midpoint: anything with a centre or an apex; `direction` for an offset: a line or a plane), binary-search the table, swap if symmetric, check the named parameters, call the variant's `Construction`.
- **Symmetric** means that two inputs of two kinds may come in either order. Two inputs of one kind are never swapped, because their order can choose the result (the branches of two circles).
- **Side** (`construct_toward`): `SupportRow::direction_input` names the input whose stored direction decides. Added with `KRN.CONS.OPS.CMD`, because the sign of a stored direction can be noise. The algorithms are unchanged: they get the opposite distance or branch. For a bisector `toward` is a direction along which it runs, and takes the place of `branch`; within 0.01 rad of square it is required. A line and a cone, and a plane and a cylinder, have no `toward` yet, as their branches are not always two sides of one direction.
- **Branch of a plane and a cylinder:** not required by the table, as only a plane parallel to the axis gives two lines; the algorithm then asks for it (`MissingParam`). For any other plane a valid `branch` is accepted and has no effect but in the parameter digest, since a caller cannot always know beforehand how the plane lies.
- **Errors:** `Undefined{reason: unsupported_pair}`, `InputCount`, `MissingParam`, `InvalidParams`, errors from the variant. An error that names an input counts in the order of the caller, also after a swap.
- **Determinism:** D0.
- **Performance budget:** dispatch < 1 microsecond (about 0.3 microseconds in the given order and 0.4 swapped, measured once in a release build on a Windows laptop).
- **Crate:** `fid-construct` (module `ops_table`) plus the six command data rows (`command_rows`).
- **State:** the rows are data, as for the element builders. `KRN.CONS.OPS.CMD` makes commands of them: there are the CLI and MCP forms, the project elements behind the handles and the journal append of AC-1 to AC-4, for the kinds of feature that a project can hold. The tests of this leaf check all cases on the library call and on the event it makes.

## Test fixtures

`fixtures/cons/ops-table-v1`: the table as canonical JSON, written by hand in the generator from the specs of the operations, the six command rows as canonical JSON, and one generated case per table row plus one in the other order for each symmetric row, CC-BY-4.0.

## Build prompt

> In crate `fid-construct` (pure Rust, no I/O, no `unsafe`; depends on `fid-num` and `fid-fit` only), add module `ops_table`: a sorted static support table of `SupportRow { op, kinds, symmetric, algorithm, params }` (each parameter with its choices and whether it is required) covering every variant in `ops_intlin`, `ops_intquad`, `ops_proj`, `ops_offs` and `ops_mid`, also emitted as canonical JSON with a digest; dispatch by binary search, swapping inputs only for symmetric rows; `variant` where the kinds leave two algorithms; `InvalidParams` for a parameter the algorithm never reads or a value outside its choices; `Undefined{reason: unsupported_pair, op, kinds}` otherwise. Add registry data rows for `construct.intersect_elements@1`, `construct.project_element@1`, `construct.offset_element@1`, `construct.midpoint_elements@1`, `construct.symmetry_elements@1`, `construct.bisect_elements@1` (W2, dry-run R1, D0; CLI `fid construct <verb-object>`; MCP `construct_<verb_object>`; one journal event each with dispatched algorithm ID, input element IDs, parameter digest, output digest). Add a CI test that every row has a spec card and an implementation and every variant has a row. Tests: `fixtures/cons/ops-table-v1` dispatch equality, symmetric swap, unsupported pair, table completeness, exact replay IDENTICAL. Deny `unwrap`/`expect`/`panic`; no HashMap/HashSet. Acceptance: AC-1..AC-5 of spec node KRN.CONS.OPS.TABLE.

## Open questions

- None.

## Children

_Leaf: none._
