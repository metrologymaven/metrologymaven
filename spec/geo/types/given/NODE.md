---
id: GEO.TYPES.GIVEN
title: Point sets given in a call
level: 3
parent: GEO.TYPES
kind: task
status: leaf
phase: P0
size: M
owners: []
claimed_by:
built_in: [fid-geo-cmd]
built_pr: 880
satisfies: [REQ-GEO.TYPES-002, REQ-GEO.TYPES-003, REQ-GEO.TYPES-004, REQ-GEO.TYPES-007]
covers: []
depends_on: [GEO.TYPES.POINTS, GEO.FRAME.UNITS, CORE.PRJ.TREE, CORE.PRJ.STAGE.SWITCH, AUTO.SURF.COMPOSE]
side_effect: W2
determinism: D0
cli: [fid geo create-point-set]
mcp: [geo_create_point_set]
journal: [PointSetCreated]
updated: 2026-12-15
---

# GEO.TYPES.GIVEN: Point sets given in a call

## Purpose

Puts measured points into a project without a file: the few contacts of a touch probe, or points that a program computed. It is the first command that makes a geometry element, so that the fit commands have something to fit.

## Scope

**In:** the command `geo.create_point_set@1`; the element type `element.point_set`; the event `PointSetCreated` with its translation to the events of the element tree; the value of the element and its digest; the value as an entity of the project state.
**Out:** points from a file (`IO`); per-point attributes, normals and point clouds (`GEO.TYPES.POINTS` has the types, no command makes them yet); frames other than the world frame (`GEO.FRAME`); a new value for an element that exists; the fits (`KRN.LSQ`).

## Requirements

- **REQ-GEO.TYPES.GIVEN-001** When `geo.create_point_set@1` runs with at least one and at most 10,000 points, the system shall create one element of type `element.point_set` with a stable ID in the given group, or in the root group when none is given.
- **REQ-GEO.TYPES.GIVEN-002** The slot of the new element in the active stage shall be `current` with the digest of its value.
- **REQ-GEO.TYPES.GIVEN-003** When coordinates are given as text, the system shall convert each decimal from the named unit to metres with one rounding.
- **REQ-GEO.TYPES.GIVEN-004** If a coordinate is not a finite number, a point does not have three of them, the unit is missing, a comma stands where it could be a decimal comma, a decimal that is not zero would become zero, or white space other than blanks, tabs and the ends of lines stands in the text, then the command shall be refused with the number of the point and nothing shall be journaled.
- **REQ-GEO.TYPES.GIVEN-005** The event shall hold the coordinates, so that the journal alone gives the element and its value back.
- **REQ-GEO.TYPES.GIVEN-006** If the value in a journaled event is not a point set or does not have the digest that the event names, then the project shall not open.

## Acceptance criteria

- **AC-1** Given a project, when two points are given as `2.1 0 -0.5; 0 25.4 4.2` in mm, then the result names the element, its digest and the count 2, and the value holds the binary64 numbers nearest to 0.0021, 0, -0.0005, 0, 0.0254 and 0.0042.
- **AC-2** Given the same points as an array in metres, then the digest is the same.
- **AC-3** (error path) Given `1,5 2 3`, `1 2`, `1 2 nan`, no unit, no points, both forms at once, 10,001 points, `1e-400` or a no-break space in a number, then the call fails with the number of the point where there is one, and the journal has no new entry.
- **AC-4** Given the project closed and opened again, for reading and for writing, then the element, its slot and its value are the same.
- **AC-5** Given an undo, then the element is gone; given a redo, it is back with the same digest.
- **AC-6** (error path) Given an event whose digest is not that of its value, then it is refused; the same for a value with another `kind`, another frame or a key more.

## Design

- **Registry command:** `geo.create_point_set@1` W2, D0, undo `head_move`; params `{name, points | (coordinates, unit), parent?, id?}`; result `{element, digest, points}`.
- **Two forms:** `points` is an array of `[x, y, z]` in metres, for programs. `coordinates` is a text, one point per line or semicolon, for the command line: `--coordinates "0 0 0.012; 50 0 0.009" --unit mm`.
- **Value:** the canonical JSON of `{"frame", "kind": "point_set", "points"}`, coordinates in metres in the order given. Its SHA-256 is the digest in the slot, as for every value (`CORE.PRJ.STAGE.SWITCH`). It is not the digest of `GEO.TYPES.DIGEST`, which is over the arrays in memory. A minus before a zero is dropped, because canonical JSON does not have it.
- **Event:** `PointSetCreated {digest, id, name, parent, stage, value}`. The element tree reads it as `ElementCreated` and `ElementSlotSet`. The stage stands in the event, because a translation does not see the state.
- **State view:** the value is an entity of kind `value.point_set` whose ID is its digest. A handler reads the slot of an element and then the value.
- **Limits:** 10,000 points keep an entry of the journal small. A larger set belongs in a file, and its value in the blob store. A text has at most 1 MiB, over 100 bytes for each point. Both are rules for calls: a replay takes a value with more points. The ways in have limits of their own: `--params` of `fid` and a message on the control channel take 1 MiB for the whole call, and Windows takes about 32,000 characters on a command line, so a long text goes in through `--params`.
- **Errors:** `validation/schema`, `validation/literal_syntax` (a decimal in the text), `validation/name`, `validation/bad_reference` (parent), `conflict/id_collision`.
- **Crate:** `fid-geo-cmd` (module `given`); `fid-compose` holds the values by digest. The module is left out of a build for wasm, because the state view and the bus bring SQLite.

## Test fixtures

None: the points stand in the tests.

## Build prompt

> In crate `fid-geo-cmd`, add module `given` with `geo.create_point_set@1` (W2, D0, undo head_move; CLI `fid geo create-point-set`, MCP `geo_create_point_set`): params `name`, either `points` (at most 10,000 `[x, y, z]` in metres) or `coordinates` with `unit`, optional `parent` and `id`. Convert text with `fid_geo_frame::units`, one rounding per decimal. Emit one `PointSetCreated` event that holds the value, and register its translation to `ElementCreated` and `ElementSlotSet` with the element type registry. In `fid-compose`, register the handler and keep the values by digest, so that a handler can read them through the state view; check the digest of every value on replay. Tests: AC-1..AC-6. Constraints: CONSTITUTION C3 (journal replay), C6 (names are untrusted), §5 (stable IDs), §8.

## Open questions

- **Maintainer waiver of AGENTS rule 1, 2026-12-15:** this page and its code are one change, because the page records what the code does and nothing else depends on it yet.
- The readers of mesh and PLY files name their types `geo.mesh` and `geo.point_set`. A parameter with `x-ref: element` takes only kinds that start with `element.` (`CORE.BUS.PIPE.VALID`), so they have to follow when their commands are connected.
- A setup measures points in a machine or part frame. Until a project has frames, every set is in the world frame, and the frame stands in the value so that a later one is told apart.
- The entry of a call with a text has the text and the result, but no ID of the algorithm that converted it. The bus records one only for the conversions that it makes itself (`CORE.BUS.UNIT`).
- Each undo reads the whole project again, and a project is opened with every value in memory. With 24 sets of 10,000 points a debug build took 10 s to open it.

## Children

_Leaf: none._
