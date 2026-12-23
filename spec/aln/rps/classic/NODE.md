---
id: ALN.RPS.CLASSIC
title: Classic 3-2-1 alignment and frame from geometry
level: 3
parent: ALN.RPS
kind: feature
status: leaf
phase: P1a
size: M
owners: []
claimed_by:
satisfies: [REQ-ALN.RPS-001, REQ-ALN.RPS-002, REQ-ALN.RPS-007]
covers: [GOM.ALN.04, PW.ALN.04, SA.XFM.03]
depends_on: [ALN.MODEL.ELEM, ALN.QA.REPORT, GEO.FRAME, KRN.LSQ, KRN.CONS]
side_effect: W2
determinism: D0
cli: [fid align run-321]
mcp: [align_run_321]
journal: [align.run_321@1]
built_in: [fid-align-solve, fid-align]
updated: 2026-11-23
---

# ALN.RPS.CLASSIC: Classic 3-2-1 alignment and frame from geometry

## Purpose

The closed-form 3-2-1 alignment: a primary direction element locks three DoF (one translation, two rotations), a secondary element locks two (one rotation, one translation), and a tertiary element locks the last translation, producing a right-handed frame. It also offers the SpatialAnalyzer-style three-point frame (origin point, axis point, plane point). Inputs are already-fitted or constructed elements from KRN.

## Scope

**In:**
- `align.run_321@1` in two modes: `elements` (primary, secondary, tertiary elements) and `three_points` (origin, axis point, plane point)
- Extraction of a direction and a locating point from each supported element type
- Axis assignment (which part axis each element defines, and signs)
- Degeneracy checks and the right-handedness guarantee

**Out** (and which node owns it instead):
- Fitting the elements (`KRN.LSQ`) and constructions such as plane intersections (`KRN.CONS`)
- Iterative 3-2-1 (`ALN.RPS.ITER`); RPS (`ALN.RPS.LOCK`); vector-point methods (`ALN.RPS.VECTOR`)
- Datum-precedence alignment under a dialect (`ALN.DATUM`)

## Requirements

- **REQ-ALN.RPS.CLASSIC-001** In `elements` mode, the system shall take the primary axis from the primary element's direction (plane normal, cylinder or cone axis, or line direction), the secondary axis from the secondary direction projected onto the plane normal to the primary axis, and the third axis as their cross product, so that the rotation matrix has determinant +1 within 1e-15.
- **REQ-ALN.RPS.CLASSIC-002** In `elements` mode, every element shall fix those coordinates of the origin that its shape determines, in the order primary, secondary, tertiary, so that the origin does not depend on where an element was probed: a primary plane or circle the one along its normal, a primary axis both across it; below a primary plane a secondary plane the one along its projected normal, a secondary line, axis or circle the one across it in the primary plane; the tertiary element the one that is left.
- **REQ-ALN.RPS.CLASSIC-003** The user shall assign which part axis (+-X, +-Y, +-Z) the primary and secondary elements define (default +Z and +X), and any assignment that is not two distinct axes shall fail with `invalid_axis_assignment`.
- **REQ-ALN.RPS.CLASSIC-004** If the angle between the secondary direction and the primary axis is below a tolerance (default 0.1 degree [unverified]) or above 180 degrees minus it, then the command shall fail with `secondary_parallel_to_primary` and journal nothing.
- **REQ-ALN.RPS.CLASSIC-005** If the tertiary element is a point, a sphere or a circle whose centre lies within a tolerance (default 1e-6 m [unverified]) of the secondary locating line, then the command shall fail with `tertiary_on_secondary` and journal nothing.
- **REQ-ALN.RPS.CLASSIC-006** In `three_points` mode, the origin shall be the first point, the first axis shall point to the second point, and the plane of the first two axes shall contain the third point; if the three points are collinear within 1e-6 m [unverified], then the command shall fail with `collinear_points`.
- **REQ-ALN.RPS.CLASSIC-007** The computation shall be closed-form in the CPU kernel under KNP-1 and declare class D0.
- **REQ-ALN.RPS.CLASSIC-008** If a tertiary plane, line or axis runs within 0.1 degree [unverified] along the coordinate that is left, then the command shall fail with `tertiary_fixes_nothing` and journal nothing.
- **REQ-ALN.RPS.CLASSIC-009** When an alignment, a frame or a result is placed by a run in `elements` mode of version 1.0.0, the system shall keep that place and shall say with it that the origin can be wrong, why, and what to do.
- **REQ-ALN.RPS.CLASSIC-010** When a frame is built, the command shall state in `doubts` and in the event whether an element is less than 10 degrees [unverified] from running along what it should fix, the origin lies more than 5 times [unverified] further from the elements than they do from each other, or a tertiary line misses what the others leave open by more than 10 µm (`unsure_origin`), whether a tilt of about half a degree could turn a direction round (`unsure_direction`), and whether the origin lies beside an element whose place the method does not use (`place_ignored`).
- **REQ-ALN.RPS.CLASSIC-011** Where `primary_direction` or `secondary_direction` is given, the command shall take the direction of that element to that side, and fail with `invalid_params` when it lies more than 60 degrees from it.
- **REQ-ALN.RPS.CLASSIC-012** The answer shall say in words which element gives which part of the origin (`origin_from`).

## Acceptance criteria

- **AC-1** Given fixture `fixtures/aln/rps/block-321` (a block whose LSQ top plane, front-edge line and end point are exact, with a known part pose), when `fid align run-321 --primary top --secondary front --tertiary end --json` runs, then the alignment reproduces the known pose within 1e-12 m on the block corners and the rotation determinant is +1 within 1e-15.
- **AC-2** Given the same fixture with axis assignment primary +Y, secondary -X, then the frame matches the fixture's second expected pose within 1e-12 m.
- **AC-3** (error path) Given a secondary line parallel to the primary normal, then the command fails with `secondary_parallel_to_primary` and journals nothing.
- **AC-4** (error path) Given a tertiary point on the secondary line, then the command fails with `tertiary_on_secondary`.
- **AC-5** Given `three_points` mode with the fixture's three corner points, then the frame equals the expected frame within 1e-12 m; with collinear points, it fails with `collinear_points`.
- **AC-6** (replay) Given the journal from AC-1, when replayed in exact mode on another platform, then the outcome is `IDENTICAL`.
- **AC-7** Given the faces z = 6, y = 0 and x = 80 mm of a block as planes, when the front is probed over its whole length or from 5 to 35 mm only, then the origin is the corner (80, 0, 6) both times.
- **AC-8** Given every mix of plane, line, cylinder, cone, circle, sphere and point in the three roles that fixes a frame, each probed anywhere on its shape, then the planted frame is recovered within 1e-14 m.
- **AC-9** Given the recorded project `fixtures/aln/model/recorded/runs-366946e56.jsonl`, then its 3-2-1 of three elements, what is placed by it and a frame taken from it carry `old_321_origin`, also after it is deleted, and the one of three points does not.
- **AC-10** Given the recorded project `fixtures/aln/model/recorded/project-98f8ef799`, whose comparison was made in a 3-2-1 of version 1.0.0, then reading that comparison and a new report of it say that the origin can be wrong, also after the alignment is deleted.
- **AC-11** Given the three planes of AC-7, then `doubts` is empty; given the back at 0.2 degrees to the front as the tertiary element, a cylinder as the primary element with a plane beside its axis, a circle as the primary element beside the origin, a line that passes at 0.5 mm, or a plane at 45 degrees, then `doubts` names it; and with `secondary_direction` that plane gives the same frame for a tilt of a millionth to either side.

## Design

- **Registry command:** `align.run_321@1` (W2). Params: `mode: elements | three_points`; `primary`, `secondary`, `tertiary` (element IDs) or `points: [3]` (coordinates or point elements); `primary_axis`, `secondary_axis` (signed axis); `parent`. The tolerances are fixed at their defaults; as parameters they would also have to be in the journal event, or a run accepted only because of a looser one could not be replayed. Result: alignment ID.
- **Data structures:** `DirectionSource { direction: UnitVec3, locus: Locus (Plane | Line | Point) }` extracted per element type: plane (normal, plane), line (direction, line), cylinder or cone (axis, axis line), circle (normal, centre), point (none, point), sphere (none, centre). Directions oriented by the element's nominal when present, else by the user sign.
- **Algorithm:** Gram-Schmidt in fixed order (primary, secondary projected and normalised, third by cross product); origin coordinate by coordinate along the new axes, each from the element that fixes it (table in `rps321.rs`). Residual report: distances of each locus condition, all zero by construction, plus input fit residual references.
- **Errors:** `invalid_axis_assignment`, `secondary_parallel_to_primary`, `tertiary_on_secondary`, `collinear_points`, `unsupported_element_type`, `no_direction` (element type gives no direction where one is needed).
- **Determinism:** D0 (closed form, KNP-1).
- **Performance budget:** under 50 µs per call [unverified until measured].
- **Crate:** solver in `fid-align-solve`, command in `fid-align` (provisional names).

## Test fixtures

`fixtures/aln/rps/block-321`: seeded generator (seed 8), a 200 x 100 x 50 mm block with exact LSQ plane, line and point elements, two known poses and the expected frames for two axis assignments. Project-generated, CC-BY-4.0.

## Build prompt

> Implement classic 3-2-1 alignment: the solver in kernel crate `fid-align-solve`, the command `align.run_321@1` in `fid-align` (class W2; CLI `fid align run-321 --primary <id> --secondary <id> --tertiary <id> [--primary-axis +Z] [--secondary-axis +X] [--mode three_points --points ...] --json`; MCP `align_run_321`; journal `align.run_321@1`).
> Requirements: elements mode takes the primary axis from the primary element's direction (plane normal, cylinder or cone axis, line direction), the secondary axis from the secondary direction projected perpendicular to the primary axis, the third by cross product (determinant +1 within 1e-15); each element gives the coordinates of the origin that its shape fixes and only those, by the table in `rps321.rs`: a plane the one along its normal, an axis the two across it, a point or a centre all that are left; never the middle of what was probed. Axis assignment defaults +Z and +X and must name two distinct axes (`invalid_axis_assignment`). Errors journal nothing: `secondary_parallel_to_primary` (within 0.1 degree), `tertiary_on_secondary` (within 1e-6 m), `collinear_points` in three-points mode (origin, axis point, plane point), `unsupported_element_type`, `no_direction`. Create the alignment through the element wrapper with a residual report.
> Acceptance: fixture `fixtures/aln/rps/block-321` (seed 8); tests for known-pose recovery within 1e-12 m, alternative axis assignment, both degeneracy errors, three-points mode and its collinear error, cross-platform exact replay IDENTICAL.
> Constraints: KNP-1 (no FMA, fid-num for sqrt and trig, fixed-order arithmetic, NaN is an error); no panic, no unwrap/expect, no unsafe; determinism D0.

## Open questions

- **2026-12-22, version 1.1.0 (outside review):** version 1.0.0 took the coordinate along the secondary axis always from a point of the tertiary element, and that across it from a point of the secondary. For a plane, whose direction is its normal, this is the wrong way round, so the centroids of the probed points went into the origin: up to centimetres, with status `ok` and residual 0. It also took the height on a primary cylinder from where that was probed and passed over the place of its axis. A plane, a line and a point give the same bits in both versions. Below a primary axis the secondary element gives its direction only [unverified: other programs may let it locate as well].
- **2026-12-23, version 1.2.0:** a tertiary line counts where it is nearest to the direction left open. Version 1.1.0 took one of two crossings with the known planes, and could change from one to the other with the noise. For planes and points nothing changes.
- Old runs keep their place. The event does not say of which kind the elements were, so that every one of three elements is marked, also one that was right.
- REQ-005 follows the parent (REQ-ALN.RPS-002). Geometrically, a tertiary point on the secondary line still fixes the last translation; the check guards against a point taken on the wrong face. A domain expert should confirm whether it should be a warning instead.

## Children

_Leaf: none._
