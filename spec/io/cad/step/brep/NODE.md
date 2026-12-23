---
id: IO.CAD.STEP.BREP
title: STEP B-rep topology to GEO CAD bodies with entity numbers and names
level: 4
parent: IO.CAD.STEP
kind: task
status: leaf
phase: P1b
size: M
owners: []
claimed_by:
satisfies: [REQ-IO.CAD.STEP-001]
covers: []
depends_on: [IO.CAD.STEP.GEOM, GEO.CAD.TOPO]
uses_artifacts: [IO.CORP.MANIF]
side_effect: R1
determinism: D0
cli: []
mcp: []
journal: []
updated: 2026-12-22
---

# IO.CAD.STEP.BREP: STEP B-rep topology to GEO CAD bodies

## Purpose

Builds GEO CAD bodies from STEP topology: one body per solid or shell, with faces, loops, coedges, edges and vertices that keep their STEP entity numbers and names so PMI, groups and reports can refer back to the file. It builds; it does not heal. Defects are found by the GEO validator and reported, never silently repaired.

## Scope

**In:**
- `manifold_solid_brep`, `brep_with_voids`, `faceted_brep`, `closed_shell`, `open_shell`, `oriented_closed_shell`, `shell_based_surface_model`, `face_based_surface_model`
- `advanced_face` and `face_surface` (surface + same-sense flag), `oriented_face`, `face_outer_bound`, `face_bound`, `edge_loop`, `poly_loop`, `vertex_loop`, `oriented_edge`, `edge_curve`, `vertex_point`
- Trimming from the 3D edge curves. The pcurves of the file are not taken over: files leave them out or disagree with their own 3D curves, and one rule for all files is easier to trust. Where GEO.CAD.TOPO.PCURVE cannot derive a trimming curve at its default tolerance because the edge lies off the surface, the builder stores one derived at the tolerance of the file and says so
- The parameter range of every edge, found from its vertices; edges that cross the seam of a closed curve
- Curves and surfaces that only appear with a range: `parabola`, `hyperbola`, a straight line swept along a direction or about an axis, offsets of analytic surfaces, `rectangular_trimmed_surface`
- Imported IDs: entity number per topology entity, and the `name` attribute as untrusted text
- Colour and layer assignments (`styled_item`, `presentation_layer_assignment`) carried as untrusted metadata per face
- Collecting GEO.CAD.TOPO validation defects into the import report

**Out:**
- Curves and surfaces (`IO.CAD.STEP.GEOM`)
- Products and placements (`IO.CAD.STEP.ASM`)
- Topology types and validation rules (GEO.CAD.TOPO)

## Requirements

- **REQ-IO.CAD.STEP.BREP-001** When a STEP file is read, the builder shall create one GEO CAD body per `manifold_solid_brep`, `brep_with_voids` or shell-based surface model, and one per free `open_shell`.
- **REQ-IO.CAD.STEP.BREP-002** Every created face, edge, vertex, loop and shell shall carry its STEP entity number as its imported ID and its `name` attribute (if non-empty) as untrusted text.
- **REQ-IO.CAD.STEP.BREP-003** If a face, edge or loop references geometry that `IO.CAD.STEP.GEOM` skipped, then the builder shall omit that face, list it with entity number and cause, and mark the body `incomplete`.
- **REQ-IO.CAD.STEP.BREP-004** The builder shall run GEO.CAD.TOPO validation on every body and list each defect by entity number, and shall not alter the body to remove a defect, other than by turning a whole shell round (REQ-IO.CAD.STEP.BREP-010) or the bounds of a face (REQ-IO.CAD.STEP.BREP-014).
- **REQ-IO.CAD.STEP.BREP-005** Face colours and layer names shall be attached to faces as untrusted metadata and never used as identifiers.
- **REQ-IO.CAD.STEP.BREP-006** If GEO.CAD.TOPO.MODEL cannot hold what the file says (an edge used by more than two loops, an open edge in a closed shell, one point with several vertices, an edge without length), then the builder shall record how the body differs from the file as an adjustment with its code and entity number.
- **REQ-IO.CAD.STEP.BREP-007** If a loop is not closed by its vertices within the tolerance of the file, then the builder shall omit the face with cause `loop_open`, since a body cannot hold such a loop.
- **REQ-IO.CAD.STEP.BREP-008** The builder shall count, by type, the shape entities of the file that belong to no body (free curves and points, faceted display data and others), so that nothing is left out in silence.
- **REQ-IO.CAD.STEP.BREP-009** When the caller cancels or a limit of the budget is reached, the builder shall return `cancelled` or `limit_exceeded` and no body.
- **REQ-IO.CAD.STEP.BREP-010** If a closed shell shows its inside to the outside at every face (or the shell of a void its outside), and nothing else in the file contradicts that, then the builder shall turn all its faces round and record the adjustment `shell_turned`.
- **REQ-IO.CAD.STEP.BREP-011** If the sense of a face contradicts the direction of its bounds, or two faces of a closed shell run along a common edge in the same direction, then the builder shall name the faces as `turned`, so that nobody measures against the body, unless REQ-IO.CAD.STEP.BREP-014 settles it.
- **REQ-IO.CAD.STEP.BREP-012** The builder shall project a point onto every face with the projection that comparisons use, and name each face that takes none, or whose boundary is not decided, with the reason.
- **REQ-IO.CAD.STEP.BREP-013** If a face whose boundary is not known, or a place of a face of which it cannot be told whether it belongs to the face, could reach further than all that is known of the body, then the body shall have no extent, and the box around what is known shall be given as what the body reaches at least, under a name of its own.
- **REQ-IO.CAD.STEP.BREP-014** If the bounds of faces on spheres and tori in a closed shell run against those of all their neighbours, and running them the other way round makes a body that meets every rule about sides and has no orientation defect, and each of these faces by itself, by its own seam or by the end of its tube, cannot be the part of its surface that the file names, then the builder shall run the bounds the other way round and record the adjustment `bounds_turned` for each face.
- **REQ-IO.CAD.STEP.BREP-015** If two faces of a body on the same sphere or the same torus have a part of it in common that is wider than an edge may lie aside (2.5e-4 m to each side), then the builder shall name both as `turned`, since no solid has such faces: a ball that is cut into two faces whose senses are both wrong names twice what is not there.
- **REQ-IO.CAD.STEP.BREP-016** If the surface of a face could only be replaced by one that is more than 2e-6 m off [unverified: a choice of this program], then the builder shall name the face as one that nothing can be compared with, with the reason `approximated_too_far`.
- **REQ-IO.CAD.STEP.BREP-017** If the bounds of a face cross and one of its edges lies more than 1e-6 m off a face, then the builder shall name the face as one that nothing can be compared with, with the reason `bounds_cross`: with a slot that is about as narrow as its edges lie aside, another face is left between the bounds.

## Acceptance criteria

- **AC-1** Given `fixtures/io/cad/step/brep/cube_ap242.stp` (one closed shell, 6 named faces), when built, then one body with 6 faces, 12 edges, 8 vertices exists, each face's imported ID equals its entity number and names match.
- **AC-2** Given `fixtures/io/cad/step/brep/block_with_hole.stp`, then the cylindrical face has two loops and the body validates without defects.
- **AC-3** Given `fixtures/io/cad/step/brep/open_loop.stp` (a loop whose vertices join and whose edge curve lies 0.5 mm beside them), then the body is created, the report lists defect `OpenLoop` with the loop's entity number and the gap, and the loop is unchanged. Given `hand/loop_apart.stp` (two neighbours in a loop with vertices 1 mm apart), then the face is omitted with cause `loop_open` and the body is `incomplete`.
- **AC-4** Given `fixtures/io/cad/step/brep/skipped_surface.stp`, then the affected face is omitted, listed with cause `geometry_skipped`, and the body is marked `incomplete`.
- **AC-5** Given the `accept` entries of `corpus/step.toml` tagged `brep`, then face counts match each entry's expected counts.
- **AC-6** Given the parts of `fixtures/io/cad/step/brep/occt/` (written by an independent kernel, see its README: boxes, cylinders, cones, spheres, tori, fillets, drilled plates, revolved, lofted and rational B-spline faces, in mm, inch and metre, as AP203, AP214 and AP242), then the number of bodies, faces and edges is that of the reference, and area, volume and extent agree with it within 1e-6 relative; a part that does not is listed in Open questions with its value.
- **AC-7** Given `hand/non_manifold.stp` (an edge with three faces) and `hand/unsewn.stp` (six faces of a cube, each with its own edges, in a `closed_shell`), then all faces are in the body and the adjustments `edge_shared_by_many` and `shell_not_closed` name the entities.
- **AC-9** Given a block with a hole, a solid with a void and a plate with fillets, when the sense and the bounds of every face are exchanged, then the body has the volume and the extent of the original and the adjustment `shell_turned`; when only the senses or only the bounds are, or one face is turned in any of the three ways, then the faces are named as `turned`; and in no part of AC-6 is a face `turned`.
- **AC-10** Given a hole whose surface has a radius 5e-8 m larger than its edges, then every face takes a projection, and the adjustment `trimmed_at_tolerance` has the distance.
- **AC-11** Given `turned/boss_rounded.stp`, `turned/torus_part_mirrored.stp` and the seven parts of `tools/real-parts/rounded`, whose torus faces an independent program writes against their neighbours, then every shell is closed, `bounds_turned` names those faces and no others, and area and volume are those of that program within 1e-6 relative; and given any other face with its sense, its bounds or both turned, then the body is refused, right (in volume, extent and the sign of the distance), or named `side_unknown`. The same holds for each face of the parts in `cut/` (cut balls, a cavity, a knob, a weld bead, and a knob beside a round that the program writes against its neighbours) with its bounds or with sense and bounds turned.
- **AC-12** Given the parts of `fixtures/io/cad/iges/off/` (a drilled plate, a spline sheet with a hole and a twisted blade of splines, whose edges an independent program moved off their faces by 1e-6 to 0.1 mm), then each is one solid without omitted or blind faces, every trimming curve lies within 2.5e-4 m of its edge, and the size is that of the program within the displacement.
- **AC-13** Given `cut/patches_overlap.stp` (loose halves of a ball that overlap by 0.01 mm), then no face is `turned`. Given the cut balls and the cavity of `cut/` with the sense of all their ball faces wrong, then the body is refused; and no face of the parts of AC-6, AC-11 and `tools/real-parts` is `turned` for this reason.
- **AC-14** Given the parts of `fixtures/io/cad/iges/off/review/`, then the boss with edges 1e-6 m off is a solid with nothing against it, the slot is named `bounds_cross`, every face of the wall with an edge that has no trimming curve is named `boundary_undecided`, and the shim reaches to 20.0199 mm.
- **AC-8** Given arbitrary bytes and mutated parts (fuzz targets `step_brep`), then the builder returns without a panic; the node says how long this ran.

## Design

- **Registry commands:** none (library, runs inside the CAD worker).
- **Data structures:** `BrepBuild { bodies: Vec<StepBody>, unused: BTreeMap<String, u64> }`; `StepBody { entity, kind, name, body, tolerance_m, omitted, adjustments, approximations, validation, faces: BTreeMap<u64, FaceMeta> }`; `FaceMeta { name, colour: Option<[f64; 3]>, layer: Option<Untrusted> }`. A body without a single face is not built and is listed under `empty`.
- **Algorithm:** walk from solids/shells down; memoise edges and vertices by entity number so shared edges are built once; orientation from `same_sense` and `orientation` flags; then `validate(body, tol)`.
- **Tolerance:** the uncertainty of the representation context, at least 1e-7 m and at most 1e-5 m; 1e-7 m without one [unverified: the upper bound is a choice]. The report has the value of the file and the one used.
- **Why 2e-6 m (REQ-016).** The error of a replaced surface goes into every deviation measured on it, and no answer adds it to its uncertainty yet, so it must be too small to matter there: 2 um is about what a good coordinate measuring machine adds by itself [unverified], and far below what a scanner does. The report names every replaced surface with its error, also below the limit. Where a use needs less than 2 um, that error has to be read; GDT.PROF.DEV takes it as the declared approximation error of the face, which nobody hands over yet.
- **Direction of an edge.** An edge of the body runs along its curve, from the smaller to the larger parameter. An `edge_curve` with `same_sense = .F.` gets its vertices exchanged, and every use of it the opposite sense. A straight edge takes its direction from its vertices, whatever the flag says.
- **Range of an edge.** On an analytic curve by the closed inversion of the two vertices; a full turn when both are one vertex. On a B-spline the ends of the domain when the vertices lie there, else by GEO.NURBS.INVERT. A range that crosses the seam of a closed B-spline is continued over it by joining the curve to itself, which is exact.
- **Closed surfaces.** A B-spline surface whose first and last row of control points agree within 1e-9 m is marked periodic in that direction, so that its seam is treated like that of a cylinder.
- **Whole surfaces.** A `vertex_loop` bounds nothing that a body can hold: on a sphere, a cone or a B-spline pole it names the pole. It is left out and counted; a face that has only that has no loops, which is the whole surface.
- **A shell with reversed orientation** (the voids of a solid): the sense of each face is exchanged and each loop runs backwards.
- **Adjustments** (closed list): `vertices_joined` (with the distance), `edge_without_length`, `edge_shared_by_many`, `edge_shared_by_shells`, `shell_not_closed` (with the number of open edges), `vertex_loop_left_out`, `several_outer_bounds`, `trimmed_at_tolerance` (with the distance), `entity_used_twice`, `shell_turned` (with the number of faces), `bounds_turned`, `side_unknown`.
- **Trimming.** Every edge of a face is trimmed within the tolerance of a comparison (1e-8 m). One that lies further off its surface is trimmed where it lies, up to 2.5e-4 m, and is recorded as `trimmed_at_tolerance` with the distance. The edge in space counts; the trimming curve of the file is not used. Where an edge passes the middle of a narrow rounding, its nearest place on the face jumps from one side of the rounding to the other, and no curve near all of these places can be cut with. Then the trimming curve may lie further off than the nearest place, in steps by up to 1e-5, 3e-5, 1e-4 and 2e-4 m, the first that gives a curve which `GEO.CAD.TOPO.TRIM` can turn into chords.
- **Offsets.** An offset surface that is approximated is made for the part of the parameters that the boundary of its face goes through, with a tenth of it as a margin: programs carry the surface on beyond the face, where it can fold and has no offset. Where the surface is bent more than the offset, so that the foot of the boundary is not certain, the whole surface is approximated. `approximations` has the largest error of each face, over all of the part that was made.
- **Which side the material is on.** Three rules, each true of every solid. The area that the bounds of a face enclose in its parameters has the sign of its sense, and a face of a cylinder or a cone does not go on without an end (for a sphere, a torus and a closed spline surface see the next point). Two faces of a closed shell run along a common edge in opposite directions; of two groups that disagree the smaller one is named. From points outside of the box around the body one sees the outside of an outer shell and the inside of the shell of a void.
- **Which part of an endless surface is meant.** A bound divides a sphere, a torus or a closed spline surface into two finite parts, and with a wrong sense the face is the other one. A seam lies inside its face; a face goes up to the end of a closed spline surface only when a bound runs along that end or the end is a point; two faces that go on smoothly at their edge do not fold. A face against one of these counts as turned. A face with none of them is taken as the file has it when it is the smaller part, is named `side_unknown` when it is about half, and otherwise nothing can be compared with the body (`faces_unsure` in the import report). The same holds for a shell that is inside out and has such a face: it is not turned round.
- **Bounds written against the neighbours (2026-12-23).** Open CASCADE 7.8 and 7.9 write the round at the foot of a boss, the rounded edge of a hole and every torus of a mirrored part with the bounds of the torus face the wrong way round; in its memory the body is sound, and it corrects the file when it reads it. Such a face is a fault of every day. The spheres and tori that hang together follow from the faces on other surfaces beside them, edge by edge; where two neighbours ask for different things nothing is turned. Such a face has wrong bounds, or a wrong sense and wrong bounds, or its neighbours have. Only in the first case does the file name the wrong part of its surface, and that is asked of each face alone: its own seam has to lie inside it, and it goes up to the end of a tube only along a bound. That does not depend on the flags of other faces. It does depend on the flag of the seam's own edge: where that is wrong too, the seam is the other arc of its circle and speaks for the wrong part. Two faults in one file are needed for that (111 made files of a reviewer), and no program was seen to write such a flag. Where it is not proven, also where only a fold speaks for it, which a knife edge is too, the body is refused. With the bounds turned the body is held against all rules above.
- **Errors:** `limit_exceeded`, `cancelled`. A topology entity with wrong references makes its face omitted with cause `malformed`; omissions and defects are report entries, not errors.
- **Determinism:** D0 (walk order by ascending entity number).
- **Performance budget:** 10^5 faces in < 10 s, memory < 2 GiB [unverified until measured on the CAx-IF corpus].
- **Crate:** `fid-io-step`.

## Test fixtures

Hand-written STEP files under `fixtures/io/cad/step/brep/` and `fixtures/io/cad/step/brep/hand/`, each folder with its `make_cases.py` (CC-BY-4.0); parts generated by this project with OCCT as an independent program under `fixtures/io/cad/step/brep/occt/`, with the script, the version and the reference values (CC-BY-4.0; the program is a test tool and is never linked); STEP corpus entries tagged `brep` from `corpus/step.toml` (`IO.CORP.MANIF`).

## Build prompt

> In crate `fid-io-step`, build GEO CAD bodies (`fid-geo-cad` topology types) from STEP topology in a `P21File` plus the geometry map: solids, voids, closed/open shells, shell-based surface models, advanced faces, bounds, edge loops, oriented edges, edge curves, vertices. Each topology entity keeps its STEP entity number as imported ID and its name as untrusted text; colours and layers are untrusted face metadata. Faces whose geometry was skipped are omitted, listed, and the body is marked `incomplete`. Run `validate(body, tol)` and list defects by entity number; never repair. Where the body model cannot hold what the file says, record an adjustment (Design). Memoise shared edges/vertices; walk in ascending entity number. CONSTITUTION §8: no panic, no unwrap; BTreeMap only. Tests AC-1..AC-8.

## Open questions

- Large assemblies (10^5 faces) memory targets need tuning on the CAx-IF corpus [unverified; carried from IO.CAD.STEP].
- **Built, not finished (no `built_in`).** AC-1 to AC-4, AC-6 and AC-7 pass (`crates/fid-io-step/tests/brep.rs`, `tests/brep_parts.rs`). AC-5 needs `corpus/step.toml`, which does not exist yet. The fuzz target of AC-8 is there and has not run in this branch.
- AC-6 holds for 58 of the 60 parts. `torus_cut` and `torus_part` have a torus face with a seam, whose inside GEO.CAD.TOPO.TRIM does not decide: area and volume cannot be compared, and they have no extent.
- Seven of the parts have a face without a projection (`surface_unsupported`): surfaces of revolution of a spline and an extruded ellipse, whose B-spline form has an interior knot as high as its degree (GEO.DIST.FACE.ONE).
- On parts with B-spline faces the limit for area and volume is 3e-3, because the reference integrates them that inexactly.
- GEO.CAD.TOPO.VALID reports `SelfIntersectingLoop` on 30 of the 60 sound parts, at the joints of trimming curves (D-075, O5). The import shows it as a warning.
- A face on a sphere without a seam that is truly the larger part of it (a knob on a sharp neck), and has a wrong sense in the file too, is read as the smaller part without a warning: the result is another sound solid (a hollow), and nothing in the file tells the two apart. An undamaged file of any program can hold either solid, so this cannot be refused without refusing sound parts: two balls in one another, a knob on a neck and a weld bead with one wrong sense are the cases found (12 files of 15,476 damaged ones).
- With a wrong sense, wrong bounds or both on any single face, each of the closed parts under `fixtures/io/cad/step/brep/` is refused, right, or named `side_unknown`. The test (`crates/fid-io-step/tests/side.rs`) turns up to 16 faces of each part, the sense, the bounds and both.
- `bounds_turned` needs the repair of GEO.CAD.TOPO.TRIM of 2026-12-23: without it some mirrored tori whose own seam is cut away in part are taken with the wrong side; with it they are right (8 files of a reviewer). Where no seam says which part of its surface a face is, as with a ball that is cut by one plane, the body stays refused.
- Most of the time goes into trimming curves on B-spline faces.

- **Known limit (2026-12-23).** A ring of a weld bead with a knife edge and one wrong sense is accepted with the wrong side, with exact edges and with edges moved aside (three files of a review, `weld_ring_120`).

## Children

_Leaf: none._
