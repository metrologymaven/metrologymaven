---
id: SCAN.CMP.CPT
title: Comparison points and their ResultRecords
level: 3
parent: SCAN.CMP
kind: feature
status: leaf
phase: P1b
size: M
owners: []
claimed_by:
satisfies: [REQ-SCAN.CMP-008, REQ-SCAN.CMP-009]
covers: [PW.CMP.03]
depends_on: [SCAN.CMP.DEV, GDT.CHAR, UNC.DEC, GEO.FRAME]
side_effect: W2
determinism: D0
cli: [fid compare point-create, fid compare point-evaluate]
mcp: [compare_point_create, compare_point_evaluate]
journal: [compare.point_create@1, compare.point_evaluate@1]
updated: 2026-11-16
---

# SCAN.CMP.CPT: Comparison points and their ResultRecords

## Purpose

Comparison points (also called surface points or inspection points with tolerances) turn a deviation at a chosen nominal location into a reportable characteristic: a nominal position and direction, a deviation type, and upper and lower tolerances, evaluated against actual data into a ResultRecord. SCAN owns the comparison-point characteristic; GDT.CHAR's model and ResultRecord builder carry it, so it reports like any other characteristic. SCAN.EDGE and SCAN.THK reuse this model for their stations.

## Scope

**In:**
- Comparison-point definition: nominal position (m), nominal direction (unit), deviation type (`normal`, or along an axis `x`, `y`, `z` of a named frame), upper and lower tolerance (m), search radius and angle cutoff
- Creation from explicit coordinates or from a point on a CAD face
- Evaluation against actual data in a named alignment, using the DEV primitive
- Emission of one ResultRecord per point per run through GDT.CHAR, with `evaluation_basis` `POINTS`
- An extension hook (`ComparisonPointKind`) for edge and thickness stations

**Out** (and which node owns it instead):
- Characteristic and ResultRecord model, governing spec (owned by `GDT.CHAR`)
- Decision rules and uncertainty (owned by `UNC`)
- Labels that display a point's value (owned by `SCAN.CMP.LABEL`)
- Edge and thickness station semantics (owned by `SCAN.EDGE`, `SCAN.THK`)

## Requirements

- **REQ-SCAN.CMP.CPT-001** When `compare.point_create@1` runs, the system shall create a comparison-point characteristic through GDT.CHAR holding nominal position, unit nominal direction, deviation type, upper and lower tolerance in metres, search radius and angle cutoff, and a governing spec as GDT.CHAR requires.
- **REQ-SCAN.CMP.CPT-002** If the upper tolerance is not greater than the lower tolerance, or the nominal direction is not unit length within 1e-12, then creation shall fail with a typed error.
- **REQ-SCAN.CMP.CPT-003** When `compare.point_evaluate@1` runs, the system shall compute the deviation of the actual data at each comparison point through the `SCAN.CMP.DEV` primitive, along the nominal direction for type `normal`, or as the component along the stated frame axis for axis types.
- **REQ-SCAN.CMP.CPT-004** Each comparison point with a deviation shall produce exactly one ResultRecord through the GDT.CHAR builder with `evaluation_basis` `POINTS`, the measured deviation as value in metres, the algorithm ID of the deviation primitive, and the row and digests of the operator chain that GDT.DMT resolves for the characteristic `deviation`.
- **REQ-SCAN.CMP.CPT-005** The ResultRecord uncertainty shall be UEC-0 unless UNC supplies an evaluated uncertainty for that characteristic, and the decision shall be the one returned by the UNC decision rule named on the characteristic, which is `NOT_DECIDABLE` with reason `u_missing` for UEC-0, or `NOT_DECIDABLE` with a reason code when none is bound.
- **REQ-SCAN.CMP.CPT-006** If the primitive returns `NO_MATCH` for a comparison point, then no ResultRecord shall be made, because a record without a value is refused, and the result of the command shall list the point as `NOT_DECIDABLE` with reason `no_match` and no value.
- **REQ-SCAN.CMP.CPT-007** Evaluation shall be determinism class D0.
- **REQ-SCAN.CMP.CPT-008** The result of an evaluation shall name every earlier step that changed the shape of the data it reads, with the largest displacement and the numbers of removed and added points and triangles of each, and the input digests of its ResultRecords shall cover that list.
- **REQ-SCAN.CMP.CPT-009** If the decision would not be the same for every value that differs from the measured one by up to the displacement of the surface at the place of the point, then the decision of the point shall be `NOT_DECIDABLE` with reason `shape_changed`. The displacement at a place is the sum over the earlier steps of the largest displacement among the triangle at the foot point, its direct neighbours and every triangle whose reach contains the foot point, divided by the least cosine between the normals of these triangles and the direction of the value; where that cosine is below 0.1 the point shall not be decided.
- **REQ-SCAN.CMP.CPT-013** The result shall state for every point the displacement that was used and whether it is that of the place or of the whole mesh, and for the evaluation the number and the share of points that are not decidable because of it. It shall say that the displacement covers the steps of the project and not the noise of the scan, which belongs to the uncertainty.
- **REQ-SCAN.CMP.CPT-014** For every place on a surface the system shall attribute each measured point within the search radius of the line through the place along its direction, at any height, counting all points from which the data was made, also those that a later step removed: to the face of the place, to another face of the nominal, or to something behind the opposite face (REQ-016). A point belongs to another face only if that is the nearest face of the nominal, its normal faces as that face does, and it is no further from it than 6 standard deviations of the noise plus 0.05 spacings of the points, both taken from the whole scan that the point is in. The tolerance and the agreement of its neighbours shall not widen that limit. Where at least 20 points of the other face cover at least 0.4 of the disc of the search radius, the distance shall be taken from where that face was measured, if that is at most 0.3 mm and a quarter of the distance of the two faces beyond the limit, else from the nominal. A face that faces as the place does and lies within the search radius of its height shall count as the place itself. A point without a normal shall have the normal of the same point in a later version; without any it can belong only to a face further away than the search radius. A point that can be attributed to nothing shall count as a deviation of the place.
- **REQ-SCAN.CMP.CPT-020** The decision of a place shall be `CONFORMS` only if the measured points of its own face lie at the place and all around it: no circle that lies on the face and within the search radius, and is as wide as 3.5 spacings of the points there or as 1 mm, whichever is less, may be without one. The search radius shall not widen it. The spacing of the points of a mesh is the middle length of its edges. A mesh across a gap is no measurement. Else the place shall be `NOT_DECIDABLE` with reason `no_match`, without a value and a record, and the result shall say what helps. A value outside the tolerance shall keep its decision. Where there is no gap the result and the label shall say in a sentence down to which width gaps are ruled out and within which distance, rounded up, and that a smaller hole would not be seen.
- **REQ-SCAN.CMP.CPT-021** If another face of the nominal crosses the lines through the disc of the search radius within the search radius, the limit of REQ-014 and the larger limit of the tolerance together, and the sides of the normals were not measured, then the decision shall not be `CONFORMS` but `NOT_DECIDABLE` with reason `side_not_measured`, and the result shall say what helps. The same holds, at any distance of the other face, where the sides were not measured and a point of another face lies where the face of the place has a hole as wide as the narrowest that one of its own points would leave; so among irregular points no place is `CONFORMS`. Measured are the normals of an imported file, the winding of an imported mesh, and normals that were turned to a position of the scanner; normals that the program estimated and propagated are guessed.
- **REQ-SCAN.CMP.CPT-022** The result shall name the points that were attributed to another face, lie where the face of the place has a hole, and have a neighbour on that other face closer than usual, as `swapped`. If there is one that is not excluded by name, the decision shall not be `CONFORMS` but `NOT_DECIDABLE` with reason `points_swapped`, and the result shall say what helps. It shall state how many of the points excluded by name deviate by more than the tolerance and the worst of them. It shall state the triangles of an imported mesh that are joined wrongly; only these shall be left out, not the surface they are on.
- **REQ-SCAN.CMP.CPT-017** The result shall state for every place how many points of its face, and of those that can be attributed to nothing, deviate from the nominal by more than the tolerance. If there is one, then the decision shall not be `CONFORMS` but `NOT_DECIDABLE` with reason `points_outside_tolerance`, unless every such point is excluded by name with a reason, which the record covers.
- **REQ-SCAN.CMP.CPT-018** Where points were excluded, the result, the record and a label on it shall say how many of how many points at the place were left out and whether a person, an agent or a script did it. If fewer than 3 points or fewer than were left out remain, then the decision shall be `NOT_DECIDABLE` with reason `too_few_points_left`; if anyone but a person excluded them, then it shall not be `CONFORMS` but `NOT_DECIDABLE` with reason `exclusion_not_accepted`.
- **REQ-SCAN.CMP.CPT-019** If a point reads an edge comparison or a thickness, and an earlier step removed points or triangles, then its decision shall be `NOT_DECIDABLE` with reason `points_not_checked`; if an earlier step displaced the surface at all, then it shall be `NOT_DECIDABLE` with reason `shape_changed`. The result shall say what can be decided instead, and where points further than the search radius block a decision, that they can be excluded by name or a nominal with two sides be used.
- **REQ-SCAN.CMP.CPT-023** Until the decisions on scans are released, the system shall decide no place of a scan: every place with a value and a bound rule shall be `NOT_DECIDABLE` with reason `decision_not_released`, whatever was measured. The result shall state the value, the limits, whether the value lies within them, named as a comparison and not as a decision, the reason that would have withheld the decision anyway, and what was measured around the place. One constant in the program shall be the only switch; no parameter, setting or environment variable shall change it. The requirements on `CONFORMS` and `NONCONFORMS` in this leaf hold for the rules behind the switch, which keep their tests.
- **REQ-SCAN.CMP.CPT-015** The result shall state in `origins` the file an imported element came from, that its earlier processing is not known, and whether anything was changed since, and shall name in `history_not_known` only elements that neither a command nor an import explains. A file that an export of the same project wrote, recognised by its digest, shall be named as no new measurement and shall have the history of the elements it was written from. A cloud that was only stored in another way shall keep its history.
- **REQ-SCAN.CMP.CPT-016** A measured point further from the place than the search radius that lies outside the nominal behind a face that faces the other way, together with at least 3 of its 6 nearest neighbours, and that is one of points spread wider than the gap of REQ-020, as the points of a table do, shall not change the decision; the result shall state the number of these points, the largest distance and a sentence that they were not judged. The field comparisons `compare.surface_*` shall state the points without a match that are further from the nominal than the search distance, in `not_judged`.
- **REQ-SCAN.CMP.CPT-010** When `compare.point_create@1` gets a position, the system shall project it onto the nominal and report the offset, and shall refuse with `scan.cmp.off_nominal` a position further from the nominal than `max_offset` and a direction further than 5 degrees from the nominal normal.
- **REQ-SCAN.CMP.CPT-011** If the data comes from a registration with a warning, with a pose uncertainty above one tenth of the tolerance width, or with one that is not known, as after a global registration, then the decision of the point shall be `NOT_DECIDABLE` with reason `doubtful_registration`.
- **REQ-SCAN.CMP.CPT-012** If the nominal that a point was made on is no longer in the project with the same content, then its evaluation shall fail with `scan.cmp.stale_source`.

## Acceptance criteria

- **AC-1** Given fixture `fixtures/scan/cpt_box_offset` (CAD box 100 mm and a scan of it with the +x face offset +0.20 mm, seed 37) and a comparison point on the +x face with tolerance ±0.10 mm and a decision rule `simple_acceptance` bound, when `fid compare point-evaluate --points p1 --actual scan --alignment a1 --json` runs, then the ResultRecord value is 0.200 mm ± 1 µm, `evaluation_basis` is `POINTS`, uncertainty is UEC-0 and decision is `NOT_DECIDABLE` with reason `u_missing`; given the same with a declared expanded uncertainty of 10 µm, then the decision is `NONCONFORMS`.
- **AC-2** Given a point on the unchanged −x face, value 0 ± 1 µm, and decision `NOT_DECIDABLE` with reason `u_missing` without an uncertainty and `CONFORMS` with the declared one.
- **AC-3** Given an axis-type point with axis `x` of the box frame on the +x face, the value equals the x-component of the deviation vector.
- **AC-4** Given a point placed 10 mm away from any data with search radius 2 mm, the result lists it as `NOT_DECIDABLE` with reason `no_match` and no value, and no ResultRecord is made for it.
- **AC-5** (error path) Given upper 0.1 mm and lower 0.2 mm, creation fails with `scan.cmp.bad_tolerance` and journals nothing; given no governing spec, evaluation fails with GDT.CHAR's missing-governing-spec error.
- **AC-6** (replay) Exact replay of AC-1 yields `IDENTICAL`, with the same ResultRecord digest.
- **AC-7** Given a plane scan with a 0.3 mm high peak, a point on the peak with tolerance ±0.10 mm and a declared expanded uncertainty of 10 µm is `NONCONFORMS`; after `mesh.smooth` with a bound of 1 mm and 100 iterations, and after a further step that keeps the shape, it is `NOT_DECIDABLE` with reason `shape_changed`, and the result names the smoothing and its displacement.
- **AC-8** Given a surface 0.20 mm outside the nominal and a position typed 0.15 mm outside it, creation is refused with the default `max_offset` of 0.1 mm, and with 0.2 mm the result reports the offset of 0.15 mm ± 1 nm and the value is 0.200 mm ± 1 µm.
- **AC-9** Given a registered pair of scans of a part that is flat within 20 µm, so that the pose is hardly fixed, a point on the merged cloud is `NOT_DECIDABLE` with reason `doubtful_registration`.
- **AC-10** Given a face 0.20 mm outside the nominal and a tolerance of ±0.10 mm, none of these gives `CONFORMS`: a point without data, a point 1.9 mm beside the data, a point beside the rim of the scan where the nominal goes on, a scan with flipped normals, a thinned scan, a scan in the frame of another part, a nominal that was replaced, and a surface tilted against the nominal, whose value is the distance along the nominal direction.
- **AC-11** Given a cloud with a 0.3 mm peak on a plane that is meshed with cells of 2 mm, so that the peak is lost, a point beside the peak's place on the mesh is `NOT_DECIDABLE` with reason `shape_changed`, and the result names the meshing with the distance of the peak from the mesh.
- **AC-12** Given an edge comparison of a smoothed mesh, a point at one of its stations is `NOT_DECIDABLE` with reason `shape_changed`.
- **AC-13** Given the mesh of AC-11, a point 5 mm from the lost peak keeps its decision; given a lost peak at the seam of two merged regions, a point there is `NOT_DECIDABLE` from both sides.
- **AC-14** Given a scan with 0.02 mm noise, meshed, and a tolerance width of 0.2 mm, the number of 100 points that are decided is stated in the test; given 0.002 mm noise all 100 are decided.
- **AC-15** Given seeded random waves, roofs, thin walls, wedges, edges between two faces and plates with noise up to 0.02 mm and with peaks and dents of one point and of many, scanned with or without normals, with or without outliers removed, read as a cloud or meshed with random cells and then smoothed, thinned, cut and merged again in chains of up to four steps, and with search radii smaller and larger than the walls and defects, with tolerances up to 20 times as wide on one side, lone points on the opposite face, holes, patches of turned normals and an opposite face that is off as a whole, no place that the scan measured outside the tolerance, and none in a hole, is `CONFORMS`; at least 10 000 such places. The one exception is stated below: a lone point on the opposite face of a wall thicker than the reach of REQ-021, with guessed normals, among points that lie irregularly.
- **AC-16** Given a wave with slopes of 36 degrees that is thinned within 0.01 mm, smoothed, or both, no value at 4000 random places changes by more than the stated displacement.
- **AC-17** Given a scan of a plane in which one point stands 0.3 mm high, a point there with a tolerance of ±0.1 mm is `NOT_DECIDABLE` with reason `points_outside_tolerance` on the scan itself, after the outliers were removed, and after that was meshed; the result names the point, and with that point excluded by name and with a reason it is `CONFORMS`; without a reason or with an unknown point the evaluation is refused.
- **AC-18** Given a mesh that no command made, the result names it in `history_not_known`; given one imported from a file, it names the file name in `origins` instead.
- **AC-19** Given a plate with two sides above a table, a point on the plate names the points of the table in line with it and their distance, and keeps its decision; given a lone point in the place of the table, or a nominal that is one open sheet, it is `NOT_DECIDABLE` with reason `points_outside_tolerance`.
- **AC-20** Given a wall of 0.6 mm with a one-point dent of 0.4 mm, scanned without normals, a point there with a tolerance of ±0.1 mm and a radius of 2 mm is never `CONFORMS`: on the cloud with estimated normals, after the outliers were removed before or after that, and after meshing. The same wall without a dent is `CONFORMS` when the scan has its normals and `NOT_DECIDABLE` with reason `side_not_measured` where the program guessed them; a wall of 3 mm is `CONFORMS` also with those.
- **AC-21** Given one point 0.4 mm or 4 mm high, or 0.4 mm or 0.9 mm deep in a plate of 1 mm, and a search radius of 0.15 mm, a point there is never `CONFORMS`, on the scan, after the outliers were removed and after that was meshed.
- **AC-22** Given a plate of 1 mm of which one spot was measured at 0.6 mm, with the outliers removed and meshed, and given an overhang of 0.5 mm that was cut off, a thickness point and an edge point are `NOT_DECIDABLE` with reason `points_not_checked`.
- **AC-23** Given a noisy wedge of 20 degrees that was smoothed, no thickness point is `CONFORMS`.
- **AC-24** Given all points excluded, the point is `NOT_DECIDABLE` with reason `too_few_points_left`; given one of the points at the place excluded by a person, it is `CONFORMS` and the result, the record and the label say "after 1 of N points were left out by a person"; given the same by an agent, it is `NOT_DECIDABLE` with reason `exclusion_not_accepted`.
- **AC-26** Given a hole of 0.6 to 1.4 mm in the scan of a plate, at the place or 1.2 mm beside it, meshed with cells of 1 mm, and a search radius of 0.3 or 2 mm, and given a hole of 1.2 or 1.6 mm and a radius up to 7.5 mm, the point is `NOT_DECIDABLE` with reason `no_match`, on the cloud and on the mesh.
- **AC-27** Given a tolerance of +1.0/-0.05 mm and a one-point dent of 0.6 mm in a wall of 1 mm, the point is never `CONFORMS`.
- **AC-28** Given dents of 1 to 49 points in walls of 0.6 and 1 mm that end 0 to 0.12 mm before the opposite face, with guessed normals, the point is never `CONFORMS`, on the cloud and meshed.
- **AC-29** Given dents of 4 points and more in a wall of 3 mm whose normals were turned round, that end in the wall, at its opposite face or behind it, the point is never `CONFORMS`.
- **AC-30** Given a wall whose opposite face is 0.2 mm or 0.3 mm off its nominal, a point on the good face is `CONFORMS`; when only one in 50 points of the opposite face was measured and it lies within the nominal, it is not.
- **AC-31** Given a dent of one point that ends on the opposite face of a wall of 3 mm, with guessed normals, the point is `NOT_DECIDABLE` with reason `points_swapped` and the result names it; excluded by a person, the point is `CONFORMS` and says so.
- **AC-32** Given good plates of 2 mm and more with noise up to 0.01 mm, a tolerance of ±0.1 mm, a search radius of 1 mm and 0.15 mm between the points, at least 40 of 60 random places are `CONFORMS`, with measured normals, on the cloud and meshed.
- **AC-35** Given every second or third point of a face in a layer 1.7 to 2.6 mm below it, in a wall of 3 mm whose other side was not scanned, with normals as measured or turned round, the point is never `CONFORMS`.
- **AC-36** Given dents of 1 to 25 points in walls of 2 to 3 mm that end on the opposite face, and normals in the file that face as that face does, the point is never `CONFORMS`, where the points lie on a grid.
- **AC-37** Given an exclusion of a range that holds a second dent, the result says that 2 points outside the tolerance were excluded and the worst of them.
- **AC-38** Given a good plate of 3 mm, at least 45 of 60 places are `CONFORMS` for a mesh from a file, a cloud with normals and two clouds of one side each with the position of the scanner, up to a scatter of 0.4 of the grid; for a cloud without normals at least 40 up to a scatter of 0.2 and none from 0.4 on.
- **AC-39** Given two clouds without normals, one of each side of a wall of 1 mm, merged and with guessed normals, the help of `side_not_measured` has the commands for both clouds with their IDs; run with the positions of the scanner, and the results merged, the point is `CONFORMS`.
- **AC-40** Given points 0.2 mm apart, a good place says "no gap wider than" a width from 0.28 to 0.38 mm; with one point missing beside it, from 0.40 to 0.54 mm; the label says the same.
- **AC-33** Given an imported mesh with one turned triangle, a place on it has no value and the places elsewhere are decided.
- **AC-34** Given good and bad places on a surface, a thickness and an edge, read by every command of this leaf for a person and for an agent, neither `CONFORMS` nor `NONCONFORMS` is in any result, record, event or label, while the rules behind the switch give both for the same places (`crates/fid-scan-cpt/tests/released.rs`).
- **AC-25** Given an evaluation that is cancelled at any time, it fails and leaves neither an event nor a record.

## Design

- **Registry commands:** `compare.point_create@1` (W2; `position` [x,y,z] m or `face` + `uv`, `direction`, `type` `normal`|`axis_x`|`axis_y`|`axis_z`, `frame?`, `upper` m, `lower` m, `search_radius` m, `max_angle` rad, `name?`), `compare.point_evaluate@1` (W2; `points` [handles] or group, `actual`, `alignment`). Results: characteristic handles; ResultRecord handles.
- **Data:** `ComparisonPoint` stored as a GDT.CHAR characteristic with a SCAN-owned definition payload through the QIF `Attributes` hook; `ComparisonPointKind` enum (`Surface`, extensible by EDGE and THK).
- **Algorithm:** evaluation queries actual points within `search_radius` of the nominal position (GEO.INDEX), selects the actual foot along the nominal direction by the DEV primitive applied in reverse (nominal point against actual surface; sign flipped so that positive is material outside), per DEV's documented rule.
- **Errors:** `scan.cmp.bad_tolerance`, `scan.cmp.bad_direction`, GDT.CHAR governing-spec errors, `geo.frame.mismatch`.
- **Determinism:** D0.
- **Crate:** `fid-scan-cmp`.

## Test fixtures

- `fixtures/scan/cpt_box_offset`: synthetic CAD box (STEP generated by the fixture tool) and a seeded scan (seed 37), CC-BY-4.0.

## Build prompt

> In the Rust crate `fid-scan-cmp`, implement two W2, D0 registry commands. `compare.point_create@1` (CLI `fid compare point-create`, MCP `compare_point_create`): creates a comparison-point characteristic via the GDT.CHAR API with nominal position (metres) or CAD face + uv, unit direction, type `normal` or `axis_x|axis_y|axis_z` of a named frame, upper > lower tolerances in metres, search radius and angle cutoff; reject bad tolerances (`scan.cmp.bad_tolerance`) and non-unit directions (`scan.cmp.bad_direction`). `compare.point_evaluate@1` (CLI `fid compare point-evaluate`, MCP `compare_point_evaluate`): for each point, compute the deviation of the actual data with the existing deviation primitive (`dev` module), signed positive toward material outside; type `normal` uses the nominal direction, axis types report the component along the frame axis; emit exactly one ResultRecord per point through the GDT.CHAR builder with `evaluation_basis: POINTS`, value in metres, the primitive's algorithm ID, uncertainty UEC-0 unless UNC provides one, and the decision from the bound UNC decision rule (`NOT_DECIDABLE` with `u_missing` for UEC-0, or with a reason when none is bound; a NO_MATCH point is listed as `NOT_DECIDABLE` with `no_match` and gets no record). SCAN never computes a conformance outcome itself.
>
> Constraints: CONSTITUTION §5 ResultRecord fields, CPU only, KNP-1, no panic/unwrap/unsafe. Tests: offset box fixture (seed 37) for nonconforming and conforming points, axis-type component, NO_MATCH handling, tolerance and governing-spec errors, exact replay with identical ResultRecord digest.

## Open questions

- Added 2026-12-22 (REQ-008 to REQ-012): a review found points that said `CONFORMS` for a bad part after smoothing and with a mistyped position. The limits (one tenth of the tolerance width for a pose, 0.1 mm, 5 degrees, the cosine of 0.1) are provisional choices [unverified] and need a reviewed rule of UNC.
- As built: the naming of every step is tested in `crates/fid-scan-cmd/tests/changed.rs`. `compare.*` reports carry `changed_inputs` and `registration_warnings` as well. Not covered: a change made before the import.
- Meshing a cloud is a step that changes the shape. Each scan point gives its distance from the mesh to the nearest triangle, with a reach of one to two of that triangle's longest edges; each vertex gives its distance from the nearest scan point to its triangles. A point beside the rim, up to the longest edge of the mesh, gives only its height above the last triangle; one further beside is counted in `points_far_from_mesh`. Signed noise and a lost peak are not told apart.
- As built: the displacement of an edge station or a thickness is that of the whole mesh, because their place on the mesh is not kept.
- Decided 2026-12-22 (coordination): there is no other limit on the displacement, since it bounds the change of the value. A limit of one tenth of the tolerance width left 0 of 100 points decided with noise of 0.02 mm and a tolerance of ±0.1 mm; without it 92 are. AC-15 in `crates/fid-scan-cmd/tests/search.rs`: 51 270 bad places in 960 parts, none called good; the value alone would have passed 5 236 of them. The uncertainty of a pose keeps the limit of one tenth.
- Measured: the pass from the points to the mesh takes 2.1 s of 4.7 s for 1 million points and 12 s of 38 s for 5 million (cells of 0.5 mm, one thread, a cloud machine). Checking the original points for 100 places takes 4.7 s for 10 million points and 21 s for 50 million, as long as reading the values does (4.3 s and 21 s), and 0.3 GB beyond the cloud where reading takes 3.7 GB. So it is half of `point-evaluate` on a large cloud, and 6 % of the 78 s that comparing all 10 million points takes. 18 of the 21 s went into building the search index over all original points. Reading and checking now share one that the project keeps with the cloud: both together take 5.0 s for 10 million points and 25 s for 50 million, 4.2 GB in all, and 1.4 s and 5 s when evaluated again. A cloud with partial normals still builds two.
- The boundary agreed at review is that SCAN owns comparison points and reports through GDT.CHAR; GDT.CHAR must accept a SCAN-owned definition payload through the QIF `Attributes` hook. Confirm when GDT.CHAR is expanded.
- Corrected 2026-12-22: AC-1 and AC-2 asked for a conformance decision with UEC-0, which the maintainer note of 2026-11-21 in [UNC.DEC.EVAL](../../../unc/dec/eval/NODE.md) rules out; REQ-006 and AC-4 asked for a record without a value, which GDT.CHAR.RECORD refuses. The operator chain is that of the characteristic `deviation` (GDT.DIM.PTDEV).
- As built: the crate `fid-scan-cpt` (services, because it needs `fid-gdt`) has `compare.point_create@1` and `compare.point_evaluate@1`; the geometry is in `fid-scan-cmp` (`deviation_vector`) and `fid-scan-cmd` (`point.rs`). AC-1 to AC-15 pass in `crates/fid-scan-cpt/tests/points.rs`, on the box as drawn and on a turned one, with the scan in a frame of its own.
- As built: the leaf is not flagged built because `fid` cannot run the commands yet. The composed project holds no governing specs or characteristics (GDT.CHAR.SPEC and GDT.CHAR.MODEL.CMDS are not composed), and there is no operator table to load: the only row for `deviation` is a synthetic test row, and a real one needs the row workflow of GDT.RES. Without a row every evaluation is refused with `chain_not_resolved`.
- As built: the result schemas of the commands of the crate `fid-scan-cmd` and of these say which numbers are lengths, with `x-quantity` and `x-unit` (`fid-scan-cmd` `quantities.rs`). Every command test checks that each number in a result is declared or known to have no unit.
- Decided 2026-12-22 (review): `CONFORMS` needs a complete proof. Whatever the check cannot look at, or looks at without what it needs, counts against it. Before that a dent past the middle of a thin wall, a defect higher than the search radius, thickness and edge points after a removal, and an exclusion of the whole cloud could end as `CONFORMS`.
- Measured after the third review: AC-15 has 45 855 bad places and 863 holes in 960 parts, now also with layers of pores, sides that were not scanned and turned normals in the file; none is called good, and the value alone would have passed 5 171 of them. These parts are full of defects, so few of their good places are decided (2 748 of 19 200); AC-32, AC-38 and the tables below are about good parts. Before the third review: checking 100 places in 9.7 million points took 0.8 s with a search radius of 1 mm (1 259 points in line with each) and 6.6 s with 3 mm (11 300 points), beside 4.9 s for building the index and reading the values.
- Decided 2026-12-22 (coordination): the decisions stay off (REQ-023). Three reviews in a row found new ways in which a bad part was called good. The five faults of the third review are mended (AC-26 and AC-35 to AC-38); a search by somebody who has not written the rules has to come before a release.
- Decided 2026-12-22 (second review): the program called bad places good where nothing was measured, where a tolerance is wide on one side, where a dent ended near the opposite face with guessed normals, and where wrong neighbours vouched for each other. REQ-020 to REQ-022 and the new REQ-014 replace the rules that allowed it.
- As built: what remains undetected. A lone point on the opposite face whose normal in a file of a cloud faces as that face does, among points that lie irregularly: `swapped` shows it on a grid only (AC-36). The vertices of a mesh and normals turned to a position of the scanner cannot be wrong in this way.
- Decided 2026-12-22 (coordination): with guessed normals, points that lie too irregularly to show a missing one decide nothing, at any thickness of the wall. Before, 43 of 60 lone points on the opposite face of a wall of 3 mm were called good; now none at any scatter (`good.rs`). What ordinary scans of a good plate of 3 mm decide, of 60 places (tolerance ±0.1 mm, search radius 1 mm, 0.15 mm between the points, noise 5 µm; the scatter is a part of the step of the grid):

  | Scatter | Mesh from a file | Cloud with normals | Two clouds with scanner positions | Cloud without normals |
  |---|---|---|---|---|
  | 0 | 56 | 59 | 58 | 50 |
  | 0.1 | 58 | 59 | 59 | 49 |
  | 0.2 | 58 | 57 | 57 | 51 |
  | 0.4 | 56 | 56 | 58 | 0 |
  | 1 | 53 | 20 | 21 | 0 |
- Why the place of the other face is taken from its points (REQ-014): with the nominal alone a good face would fail wherever the other side of the part is off by more than 0.03 mm with a noise of 5 µm. A dent cannot pass for that face: if it leaves no gap (REQ-020) it is narrower than 0.3 times the radius and covers at most a tenth of the disc, and the middle distance of a set that covers 0.4 of it is that of the face. If it is wider, the place fails by its gap. AC-28 to AC-30 test both sides of this.
- As built: the 0.3, the 0.4, the 6 standard deviations, the 0.05 spacings, the numbers of neighbours and the 3 points that must remain are provisional choices [unverified].
- Measured: the share of places on good plates that are decided, in percent, before the second review and now, for points with a scatter of 0.4 of their grid (20 x 15 mm, tolerance ±0.1 mm, search radius 1 mm, 0.15 mm between the points, cells of 0.4 mm; 120 random places in each number, half of them on plates whose lower side is 0.05 mm off). `crates/fid-scan-cmd/tests/good.rs` makes it. Meshes of clouds with guessed normals were mostly not decided at all before, because one edge that was wound wrongly left the whole surface without a side.

  | Wall mm | Noise µm | Cloud, measured normals | Mesh of it | Cloud, guessed normals | Mesh of it |
  |---|---|---|---|---|---|
  | 1 | 2 | 100 → 92 | 85 → 86 | 96 → 0 | 0 → 0 |
  | 1 | 5 | 100 → 93 | 86 → 85 | 93 → 0 | 46 → 0 |
  | 1 | 10 | 100 → 94 | 88 → 84 | 93 → 0 | 0 → 0 |
  | 1 | 20 | 88 → 79 | 62 → 66 | 78 → 0 | 36 → 0 |
  | 2 | 2 | 100 → 97 | 80 → 85 | 92 → 0 | 0 → 0 |
  | 2 | 5 | 100 → 98 | 84 → 89 | 94 → 0 | 44 → 0 |
  | 2 | 10 | 100 → 98 | 77 → 82 | 91 → 0 | 0 → 0 |
  | 2 | 20 | 85 → 81 | 59 → 58 | 74 → 0 | 0 → 0 |
  | 3 | 2 | 100 → 98 | 89 → 92 | 91 → 0 | 43 → 0 |
  | 3 | 5 | 100 → 92 | 86 → 83 | 87 → 0 | 0 → 0 |
  | 3 | 10 | 100 → 92 | 89 → 87 | 91 → 0 | 0 → 0 |
  | 3 | 20 | 84 → 82 | 62 → 62 | 79 → 0 | 0 → 0 |
  | 6 | 2 | 100 → 92 | 85 → 84 | 88 → 0 | 0 → 0 |
  | 6 | 5 | 100 → 92 | 85 → 88 | 89 → 0 | 0 → 0 |
  | 6 | 10 | 100 → 92 | 86 → 88 | 92 → 0 | 46 → 0 |
  | 6 | 20 | 85 → 81 | 65 → 63 | 76 → 0 | 0 → 0 |
- As built: over a nominal that is one open sheet a table cannot be told from a dent, so its points must be excluded by name.
- As built: no bound is known for the change of a thickness or an edge station. A turned normal, or the angle between two faces, changes them by more than the displacement: a smoothed wedge of 20 degrees moved by 0.018 mm and its thickness by up to 0.055 mm. Every mesh that the program makes from a cloud has a displacement above zero, so its thickness is not decided; that of an imported mesh is.
- For later (review 2026-12-22): take a thickness from the points of the original cloud even when a mesh was made from it, so that meshing does not cost the decision.
- As built: until a person can accept what an agent left out (D-072 is open) it never leads to `CONFORMS`.
- As built: the distance of a point from a mesh made of it, and of an input surface from a thinned one, goes to the nearest triangle that faces as the place does. Until 2026-12-22 a dent of 0.7 mm in a wall of 0.8 mm was stated as a displacement of 0.1 mm, because the other side was nearer.
- As built: AC-15 has 960 parts in the `#[ignore]`d run of `crates/fid-scan-cmd/tests/search.rs` and 96 by default. The code before this rule fails it.
- As built: `compare.point_create@1` also takes `plan` (whose governing spec the point inherits), `nominal` (whose frame the coordinates are in) and `decision_rule`. `frame` is an alignment that places the axes in the frame of the nominal. A place `uv` of a CAD face that is trimmed away is refused with `off_nominal`.
- As built: the deviation is a vector along the nominal direction, from the point to the tangent plane of the actual surface at its closest point; the value is its length with its sign, or its component along the axis. (Until 2026-12-22 it was taken along the actual normal, which made a 0.300 mm peak read 0.293 mm.) `run` defaults to a name made from the digests of what was read, of what had happened to it, of the points and of their uncertainty statements, so the same evaluation gives one record per point and a changed tolerance or uncertainty a new run. The angle cutoff defaults to 45 degrees [unverified].
- As built: a point without data right at it is `no_match`, although there may be data within the search radius: over a hole, filled or not, and beside the rim of a mesh; in a cloud, when it lies further beside its nearest neighbour than that one is from its own fourth [unverified on real scans].
- As built: the latest result of a point is kept in the scan project under the ID of the characteristic, for labels; results on the agent branch are not.

- Decided 2026-12-22 (coordination): the reports of `compare.*` and of the mesh and cloud commands gained members under an unchanged major, so a project of an earlier development version is refused with `scan.earlier_version`, which says that it is not damaged. From the first release on a new member needs a new major of the command or a stated default.

## Children

_Leaf: none._
