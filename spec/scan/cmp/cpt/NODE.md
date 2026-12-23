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
- **REQ-SCAN.CMP.CPT-005** The ResultRecord uncertainty shall be UEC-0 unless UNC supplies an evaluated uncertainty for that characteristic, and its outcome shall always be `NOT_DECIDABLE` with reason `sampled_only` (D-130). No parameter shall name a decision rule.
- **REQ-SCAN.CMP.CPT-006** If the primitive returns `NO_MATCH` for a comparison point, then no ResultRecord shall be made, because a record without a value is refused, and the result of the command shall list the point as `NOT_DECIDABLE` with reason `no_match` and no value.
- **REQ-SCAN.CMP.CPT-007** Evaluation shall be determinism class D0.
- **REQ-SCAN.CMP.CPT-008** The result of an evaluation shall name every earlier step that changed the shape of the data it reads, with the largest displacement and the numbers of removed and added points and triangles of each, and the input digests of its ResultRecords shall cover that list.
- **REQ-SCAN.CMP.CPT-009** If the value would come to lie on the other side of a limit when it is changed by up to the displacement of the surface at the place of the point, then `shape_changed` shall speak against it. The displacement at a place is the sum over the earlier steps of the largest displacement among the triangle at the foot point, its direct neighbours and the vertices near them; where it cannot be followed it is that of the whole mesh.
- **REQ-SCAN.CMP.CPT-013** The result shall state for every point the displacement that was used and whether it is that of the place or of the whole mesh. It shall say that the displacement covers the steps of the project and not the noise of the scan, which belongs to the uncertainty.
- **REQ-SCAN.CMP.CPT-014** For every place on a surface the system shall count each measured point within the search radius of the line through the place along its direction, at any height, once, also those that a later step removed. It is a point of the face only when the point of the whole nominal nearest to it lies on the face, where a line along the direction of the place first meets, from the height of the place, a surface that faces as the place does within `max_angle`; when it faces so itself; and when what is behind the part there is further from it than the face is by more than the noise of the points allows. Its deviation is the distance from that nearest point. Else it is a point of another face, one beside or behind the part, or one that cannot be attributed.
- **REQ-SCAN.CMP.CPT-020** The result shall state the size below which a defect could have been missed at the place, `could_miss`: the diameter of the largest ball around a spot of the face within the search radius, up to its edge, that holds no nearest point (REQ-014) of a point of the face within the limits, measured in space. It shall never be smaller than a defect whose middle is on the face within the search radius, and shall be null when no point of the face lies within the limits. A value within the limits shall be withheld with `no_match` where no point of the face was measured near the place: a mesh across a gap is no measurement. Any value shall be withheld where a point that is not judged (REQ-021) was measured there, because the value may come from it.
- **REQ-SCAN.CMP.CPT-025** Where the lower limit reaches through the part at the place, the result shall state the thickness of the part there, and `part_thinner_than_limits` shall speak against the value: something behind the part that is not in the nominal could have been measured in its place.
- **REQ-SCAN.CMP.CPT-021** A point of a scan that was placed by a registration shall count as within or outside the limits only if it is so wherever the stated uncertainty of the registration may have it; a scan whose registration did not settle shall not be judged. The result shall state how many points this concerns.
- **REQ-SCAN.CMP.CPT-022** The result shall state the triangles of an imported mesh that are joined wrongly; only these shall be left out, not the surface they are on.
- **REQ-SCAN.CMP.CPT-017** The result shall state how many points of the face lie within and outside the limits, their smallest, middle and largest deviation, and the worst of them by name; and apart from these how many points cannot be attributed, with the first of them by name and their largest distance. Only a point of the face shall be said to be outside the limits.
- **REQ-SCAN.CMP.CPT-018** Where points were excluded by name and with a reason, the result, the record and a label on it shall say how many of how many points at the place were left out, how many of these are outside the limits, and whether a person, an agent or a script did it.
- **REQ-SCAN.CMP.CPT-019** If a point reads an edge comparison or a thickness, then `surroundings_not_looked_at` shall speak against its value; if an earlier step removed points or triangles, `data_removed` as well, and if one displaced the surface at all, `shape_changed`.
- **REQ-SCAN.CMP.CPT-023** The system shall give no verdict about a place on a scan. The result shall state the value, the limits, whether the value lies within them, a statement of what was measured around the place as data and in words, and a list of what speaks against relying on the value, each entry a code with its sentence and, where something helps, what helps. A label and a report shall show the statement wherever they show a value of such a place. A project shall keep only the data, so that another wording changes no project.
- **REQ-SCAN.CMP.CPT-015** The result shall state in `origins` the file an imported element came from, that its earlier processing is not known, and whether anything was changed since, and shall name in `history_not_known` only elements that neither a command nor an import explains. A file that an export of the same project wrote, recognised by its digest, shall be named as no new measurement and shall have the history of the elements it was written from. A cloud that was only stored in another way shall keep its history.
- **REQ-SCAN.CMP.CPT-024** A point whose characteristic has no governing spec shall be evaluated without a ResultRecord, and the missing spec shall speak against its value. A project on the bus shall run the four commands: the event shall hold the identities that were drawn, so that the project opens again with the same points and results; the active alignment shall apply when none is given, through the same check as for every command that puts a scan on a nominal; and the statement shall name what is known against the alignment. A report of the project shall show every evaluated point in one table with its place, value, limits, the comparison, the statement and what speaks against the value, also that its alignment has changed since.
- **REQ-SCAN.CMP.CPT-016** A point outside the material that lies below the face of the place, or where that face is not, and is further from the nominal than the larger limit, as the points of a table are, shall be counted as beside or behind the part, with the largest distance.
- **REQ-SCAN.CMP.CPT-010** When `compare.point_create@1` gets a position, the system shall project it onto the nominal and report the offset, and shall refuse with `scan.cmp.off_nominal` a position further from the nominal than `max_offset` and a direction further than 5 degrees from the nominal normal.
- **REQ-SCAN.CMP.CPT-011** If the data comes from a registration with a warning, with a pose uncertainty above one tenth of the width between the limits, or with one that is not known, as after a global registration, or if the alignment has a warning, then `pose_in_doubt` shall speak against the value.
- **REQ-SCAN.CMP.CPT-012** If the nominal that a point was made on is no longer in the project with the same content, then its evaluation shall fail with `scan.cmp.stale_source`.

## Acceptance criteria

- **AC-1** Given fixture `fixtures/scan/cpt_box_offset` (CAD box 100 mm and a scan of it with the +x face offset +0.20 mm, seed 37) and a comparison point on the +x face with tolerance ±0.10 mm, when `fid compare point-evaluate --points p1 --actual scan --alignment a1 --json` runs, then the ResultRecord value is 0.200 mm ± 1 µm, `evaluation_basis` is `POINTS`, uncertainty is UEC-0 and decision is `NOT_DECIDABLE` with reason `u_missing`; given the same with a declared expanded uncertainty of 10 µm, then the decision is `NONCONFORMS`.
- **AC-2** Given a point on the unchanged −x face, value 0 ± 1 µm within the limits.
- **AC-3** Given an axis-type point with axis `x` of the box frame on the +x face, the value equals the x-component of the deviation vector.
- **AC-4** Given a point placed 10 mm away from any data with search radius 2 mm, the result lists it as `NOT_DECIDABLE` with reason `no_match` and no value, and no ResultRecord is made for it.
- **AC-5** (error path) Given upper 0.1 mm and lower 0.2 mm, creation fails with `scan.cmp.bad_tolerance` and journals nothing; given `--max-angle 61deg` or `--decision-rule`, it is refused; given no governing spec, the point is described and has no record.
- **AC-6** (replay) Exact replay of AC-1 yields `IDENTICAL`, with the same ResultRecord digest.
- **AC-7** Given a plane scan with a 0.3 mm high peak, a point on the peak with tolerance ±0.10 mm is outside the limits; after `mesh.smooth` with a bound of 1 mm and 100 iterations, and after a further step that keeps the shape, its value is within them and `shape_changed` speaks against it, and the result names the smoothing and its displacement.
- **AC-8** Given a surface 0.20 mm outside the nominal and a position typed 0.15 mm outside it, creation is refused with the default `max_offset` of 0.1 mm, and with 0.2 mm the result reports the offset of 0.15 mm ± 1 nm and the value is 0.200 mm ± 1 µm.
- **AC-9** Given a registered pair of scans of a part that is flat within 20 µm, so that the pose is hardly fixed, `pose_in_doubt` speaks against a point on the merged cloud.
- **AC-10** Given a face 0.20 mm outside the nominal and a tolerance of ±0.10 mm, none of these gives a value within the limits against which nothing speaks: a point without data, a scan with flipped normals, a thinned scan, a scan in the frame of another part, a nominal that was replaced, and a surface tilted against the nominal, whose value is the distance along the nominal direction.
- **AC-11** Given a cloud with a 0.3 mm peak on a plane that is meshed with cells of 2 mm, so that the peak is lost, `shape_changed` and `points_outside_limits` speak against a point beside its place on the mesh, and the result names the meshing with the distance of the peak from the mesh.
- **AC-12** Given an edge comparison of a smoothed mesh, `shape_changed` speaks against a point at one of its stations.
- **AC-13** Given the mesh of AC-11, nothing speaks against a point 5 mm from the lost peak; given a lost peak at the seam of two merged regions, `shape_changed` speaks against a point there from both sides.
- **AC-14** Given a scan with 0.02 mm noise, meshed, and limits of ±0.1 mm, nothing speaks against at least 80 of 100 points; given 0.01 mm noise or less, against none.
- **AC-15** Given parts of 29 kinds with random holes, cracks, pits, nicks, burrs, short edges and shifted steps of 0.7 to 2.4 spacings and more, scanned by rays from several sides over a table, in eight forms from clouds with and without normals to smoothed meshes, `could_miss` is at no bad place smaller than the defect that the formula of the part has there (`crates/fid-scan-cpt/tests/hunt.rs`; the long run by hand). Pairs of passes that do not fit, a pose wrong by more than declared and a part laid the wrong way round are not in the claim (D-130).
- **AC-16** Given a wave with slopes of 36 degrees that is thinned within 0.01 mm, smoothed, or both, no value at 4000 random places changes by more than the stated displacement.
- **AC-17** Given a scan of a plane in which one point stands 0.3 mm high, the statement of a point there with a tolerance of ±0.1 mm says that one point of the face is outside the limits and names it, on the scan itself, after the outliers were removed, and after that was meshed; excluded by name and with a reason, it is counted as left out; without a reason or with an unknown point the evaluation is refused.
- **AC-18** Given a mesh that no command made, the result names it in `history_not_known`; given one imported from a file, it names the file name in `origins` instead.
- **AC-19** Given a plate with two sides above a table, the statement counts the points of the table in line with the place as beside or behind the part with their distance; given a nominal that is one open sheet, as points that cannot be attributed.
- **AC-20** Given a wall of 0.6 mm with a one-point dent of 0.4 mm, scanned without normals, the dent shows in `could_miss` on the cloud with estimated normals, after the outliers were removed before or after that, and after meshing. Nothing speaks against the same wall without a dent, with measured and with guessed normals, and less than 0.4 mm could be missed with 0.2 mm between the points.
- **AC-21** Given one point 0.4 mm or 4 mm high, or 0.4 mm or 0.9 mm deep in a plate of 1 mm, and a search radius of 0.15 mm, it shows in a count or in `could_miss`, on the scan, after the outliers were removed and after that was meshed.
- **AC-22** Given a plate of 1 mm of which one spot was measured at 0.6 mm, with the outliers removed and meshed, and given an overhang of 0.5 mm that was cut off, `data_removed` speaks against a thickness point and an edge point.
- **AC-23** Given a noisy wedge of 20 degrees that was smoothed, `shape_changed` speaks against every thickness point.
- **AC-24** Given all points excluded, the statement says that no point of the face was measured and that nothing is known of a missed defect; given one point excluded, the result, the record and the label say "after 1 of N points were left out by a person", or by an agent.
- **AC-26** Given a hole of 0.6 to 1.4 mm in the scan of a plate, at the place or 1.2 mm beside it, meshed with cells of 1 mm, and a search radius of 2 mm, `could_miss` is at least as large as the hole, on the cloud and on the mesh; with a radius of 0.3 mm in the hole of 1.4 mm there is no value.
- **AC-27** Given a tolerance of +1.0/-0.05 mm and a one-point dent of 0.6 mm in a wall of 1 mm, the dent shows.
- **AC-28** Given dents of 1 to 49 points in walls of 0.6 and 1 mm that end 0 to 0.12 mm before the opposite face, with guessed normals, the dent shows with its size, on the cloud and meshed.
- **AC-29** Given dents of 4 points and more in a wall of 3 mm whose normals were turned round, that end in the wall, at its opposite face or behind it, the dent shows.
- **AC-30** Given a wall whose opposite face is 0.2 mm or 0.3 mm off its nominal, nothing speaks against a point on the good face.
- **AC-32** Given good parts of the kinds of AC-15 with 0.005 mm noise, limits of ±0.1 mm and a search radius of 1 mm, points of the face are said to be outside the limits at no more than one in 200 places (`hunt.rs`, by hand).
- **AC-33** Given an imported mesh with one turned triangle, that triangle is named as not used, and nothing speaks against the places elsewhere.
- **AC-34** Given a good place, one that is out and one beside a hole, on a surface and on a thickness, evaluated for a person and for an agent, no result, record, event or label has a word for good, and the label has the words of the result.
- **AC-35** Given a flat face with value 0 within ±0.1 mm and a hole of 0.5 mm radius in its scan 0.9 mm beside the place, with a search radius of 1.5 mm, `could_miss` is at least 1 mm.
- **AC-36** Given a CAD body and a mesh 0.02 mm above it in a project on the bus, two points with limits of +0.05 mm and +0.01 mm read 0.02 mm within 1e-12 m and state `inside` true and false, both without a record; without an active alignment the evaluation is refused with `no_active_alignment`; a label can be put on a point; and the project opens again and gives the same results (`crates/fid-compose/tests/scan_cad.rs`).
- **AC-38** Given a scan of a box with a bump of 0.3 mm, `fid` alone creates and evaluates a point on the flat top and one on the bump with limits of ±0.1 mm, and the exported report names the bump as outside its limits and shows both with their statements and what speaks against them (`crates/fid-compose/tests/first_scan.rs`).
- **AC-39** Given a nominal of a sheet of 0.5 mm or 0.3 mm on a table with limits as wide as the sheet is thick, and a hole of 6 mm through the sheet, `could_miss` is at least 6 mm or null, never smaller; given a lap joint whose upper sheet ends 3 mm early, it is at least 3 mm (`crates/fid-scan-cpt/tests/statement.rs`).
- **AC-40** Given a step that stands 0.9 mm too far and points from 0.02 mm to 0.001 mm beside its nominal riser, none of them counts as within the limits; given the 31 parts that broke the claim in its first form (sheets on a table, shafts with shoulders, crowns, ridges, fillets, chamfers), no defect is larger than `could_miss` (`crates/fid-scan-cpt/tests/hunt.rs`).
- **AC-41** Given a sheet scanned from both sides without normals, whose underside gets normals of the wrong side when they are guessed, a place on the underside reads its value of 0.02 mm within 1e-9 m, with and without the vote of the nominal; given measured normals of the wrong side it has no value (`crates/fid-scan-cpt/tests/statement.rs`).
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

- Decided 2026-12-22 ([D-130](../../../../decisions/D-130-a-place-on-a-scan-is-described.md)): no place on a scan is decided. The rules that gave `CONFORMS` are in the history up to 67739009d.
- As built: `fid` runs the four commands (REQ-024) and a report shows the points. The leaf is not flagged built: a ResultRecord needs a governing spec and an operator table, which the composed project does not hold (GDT.CHAR.SPEC and GDT.CHAR.MODEL.CMDS are not composed, and the only row for `deviation` is a synthetic test row; a real one needs the row workflow of GDT.RES). In a project `--frame` is refused with `not_available`, because the axes of an alignment that changes later would have to be kept with the point. A point belongs to the plan `inspection` or to a plan of the project that `--plan` names. The window of the program does not list points yet.
- As built: where a cloud gives no value and the program guessed the sides of its normals, the value is taken from the point of the face (REQ-014) nearest to the line, at most 1.5 spacings beside it [unverified], with the normal as a line without a side. A measured normal keeps its side.
- As built: what `could_miss` rests on (REQ-020). The real surface is no further from the nearest nominal point of a measured point than the measured point is, up to the noise, so where that distance is within the limits the part is within them there. A spot that is out of the limits is therefore the nearest point of none of these, whatever the form of the defect. It needs the right pose, normals of a file that face out of the material, and noise that is small against the limits and the thickness: a speck of noise within the limits in the middle of a hole makes the hole look smaller. Parts of the face in a strip narrower than 1/24 of the search radius can be passed over. The noise is estimated from neighbouring points. The numbers 6 (how many times the noise what is behind the part must be further away), 2.5 spacings (how near a point must be to the place) and 60 degrees (the widest `max_angle`) are provisional choices [unverified].
- As built: the naming of every step is tested in `crates/fid-scan-cmd/tests/changed.rs`. `compare.*` reports carry `changed_inputs` and `registration_warnings` as well. Not covered: a change made before the import.
- Meshing a cloud is a step that changes the shape. Each scan point gives its distance from the mesh to the nearest triangle, with a reach of one to two of that triangle's longest edges; each vertex gives its distance from the nearest scan point to its triangles. A point beside the rim, up to the longest edge of the mesh, gives only its height above the last triangle; one further beside is counted in `points_far_from_mesh`. Signed noise and a lost peak are not told apart.
- As built: the displacement of an edge station or a thickness is that of the whole mesh, because their place on the mesh is not kept.
- Decided 2026-12-22 (coordination): there is no other limit on the displacement, since it bounds the change of the value. A limit of one tenth of the tolerance width left 0 of 100 points decided with noise of 0.02 mm and a tolerance of ±0.1 mm; without it 92 are. AC-15 in `crates/fid-scan-cmd/tests/search.rs`: 51 270 bad places in 960 parts, none called good; the value alone would have passed 5 236 of them. The uncertainty of a pose keeps the limit of one tenth.
- Measured: the pass from the points to the mesh takes 2.1 s of 4.7 s for 1 million points and 12 s of 38 s for 5 million (cells of 0.5 mm, one thread, a cloud machine). Checking the original points for 100 places takes 4.7 s for 10 million points and 21 s for 50 million, as long as reading the values does (4.3 s and 21 s), and 0.3 GB beyond the cloud where reading takes 3.7 GB. So it is half of `point-evaluate` on a large cloud, and 6 % of the 78 s that comparing all 10 million points takes. 18 of the 21 s went into building the search index over all original points. Reading and checking now share one that the project keeps with the cloud: both together take 5.0 s for 10 million points and 25 s for 50 million, 4.2 GB in all, and 1.4 s and 5 s when evaluated again. A cloud with partial normals still builds two.
- The boundary agreed at review is that SCAN owns comparison points and reports through GDT.CHAR; GDT.CHAR must accept a SCAN-owned definition payload through the QIF `Attributes` hook. Confirm when GDT.CHAR is expanded.
- Corrected 2026-12-22: AC-1 and AC-2 asked for a conformance decision with UEC-0, which the maintainer note of 2026-11-21 in [UNC.DEC.EVAL](../../../unc/dec/eval/NODE.md) rules out; REQ-006 and AC-4 asked for a record without a value, which GDT.CHAR.RECORD refuses. The operator chain is that of the characteristic `deviation` (GDT.DIM.PTDEV).
- As built: the crate `fid-scan-cpt` (services, because it needs `fid-gdt`) has `compare.point_create@1` and `compare.point_evaluate@1`; the geometry is in `fid-scan-cmp` (`deviation_vector`) and `fid-scan-cmd` (`point.rs`). AC-1 to AC-15 pass in `crates/fid-scan-cpt/tests/points.rs`, on the box as drawn and on a turned one, with the scan in a frame of its own.
- As built: the result schemas of the commands of the crate `fid-scan-cmd` and of these say which numbers are lengths, with `x-quantity` and `x-unit` (`fid-scan-cmd` `quantities.rs`). Every command test checks that each number in a result is declared or known to have no unit.
- As built: over a nominal that is one open sheet a table cannot be told from a dent, so its points must be excluded by name.
- As built: no bound is known for the change of a thickness or an edge station. A turned normal, or the angle between two faces, changes them by more than the displacement: a smoothed wedge of 20 degrees moved by 0.018 mm and its thickness by up to 0.055 mm. Every mesh that the program makes from a cloud has a displacement above zero, so its thickness is not decided; that of an imported mesh is.
- For later (review 2026-12-22): take a thickness from the points of the original cloud even when a mesh was made from it, so that meshing does not cost the decision.
- As built: the distance of a point from a mesh made of it, and of an input surface from a thinned one, goes to the nearest triangle that faces as the place does. Until 2026-12-22 a dent of 0.7 mm in a wall of 0.8 mm was stated as a displacement of 0.1 mm, because the other side was nearer.
- As built: `compare.point_create@1` also takes `plan` (whose governing spec the point inherits), `nominal` (whose frame the coordinates are in). `frame` is an alignment that places the axes in the frame of the nominal. A place `uv` of a CAD face that is trimmed away is refused with `off_nominal`.
- As built: the deviation is a vector along the nominal direction, from the point to the tangent plane of the actual surface at its closest point; the value is its length with its sign, or its component along the axis. (Until 2026-12-22 it was taken along the actual normal, which made a 0.300 mm peak read 0.293 mm.) `run` defaults to a name made from the digests of what was read, of what had happened to it, of the points and of their uncertainty statements, so the same evaluation gives one record per point and a changed tolerance or uncertainty a new run. The angle cutoff defaults to 45 degrees [unverified].
- As built: a point without data right at it is `no_match`, although there may be data within the search radius: over a hole, filled or not, and beside the rim of a mesh; in a cloud, when it lies further beside its nearest neighbour than that one is from its own fourth [unverified on real scans].
- As built: the latest result of a point is kept in the scan project under the ID of the characteristic, for labels; results on the agent branch are not.

- Decided 2026-12-22 (coordination): the reports of `compare.*` and of the mesh and cloud commands gained members under an unchanged major, so a result that an earlier development version recorded is left out with `scan.earlier_version`, which says that the project is not damaged. A recorded scan result that is not the same when it is computed again takes nothing else with it: it and what was made from it are left out and named, a command that needs it is refused with its name, a report names it, and running its command again replaces it. From the first release on a new member needs a new major of the command or a stated default.

## Children

_Leaf: none._
