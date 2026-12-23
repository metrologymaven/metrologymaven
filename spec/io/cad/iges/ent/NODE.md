---
id: IO.CAD.IGES.ENT
title: IGES entities to bodies curves and points
level: 4
parent: IO.CAD.IGES
kind: task
status: leaf
phase: P1b
size: M
owners: []
claimed_by:
satisfies: [REQ-IO.CAD.IGES-001, REQ-IO.CAD.IGES-002, REQ-IO.CAD.IGES-004]
covers: []
depends_on: [IO.CAD.IGES.SECT, IO.CAD.STEP.GEOM, IO.CAD.STEP.BREP, GEO.NURBS.DATA, GEO.NURBS.ANALYTIC, GEO.CAD.TOPO.MODEL]
side_effect: R1
determinism: D0
cli: []
mcp: []
journal: []
updated: 2026-12-23
---

# IO.CAD.IGES.ENT: IGES entities to bodies, curves and points

## Purpose

Interprets the entities of an IGES file and gives bodies of the same kind that the STEP reader gives (`GEO.CAD.TOPO.MODEL`, metres), so that everything behind the STEP import works on them: faces of trimmed surfaces are joined where their edges meet, solids are taken over with the side of their material, and what is not read is named.

## Scope

**In:**
- Surfaces: 108 plane, 114 parametric spline, 118 ruled, 120 of revolution, 122 tabulated cylinder, 128 B-spline, 140 offset, 190 to 198 plane, cylinder, cone, sphere and torus
- Curves: 100 arc, 102 composite, 104 conic, 106 copious data (points and polylines), 110 line, 112 parametric spline, 126 B-spline; points 116
- Faces: 143 bounded with 141, 144 trimmed with 142, and a surface that stands alone
- Solids: 186 with shells 514, faces 510, loops 508, edge lists 504 and vertex lists 502
- Transformations 124, also one behind another
- Size: unit and model space scale of the global section
- Joining of loose faces, and the direction of faces

**Out:**
- Section parsing (`IO.CAD.IGES.SECT`)
- Constructive solids (150 to 184), subfigures (308, 408) and assemblies, annotation, and healing of gaps larger than the joining tolerance. They are named, not read

## Requirements

- **REQ-IO.CAD.IGES.ENT-001** Every directory entry shall be in the result exactly once as used by a body, as a curve or a point of its own, as a companion that such an entity refers to, or as left out with its number, type and cause.
- **REQ-IO.CAD.IGES.ENT-002** The entries that were left out because their type is not read shall also be counted by type number.
- **REQ-IO.CAD.IGES.ENT-003** The transformation of an entity, with those it refers to in turn, shall be applied to its geometry, and shall be listed with the entity.
- **REQ-IO.CAD.IGES.ENT-004** If a transformation is cyclic, or its matrix is not orthonormal to 1e-6, then what uses it shall be left out with the cause `transform_invalid`.
- **REQ-IO.CAD.IGES.ENT-015** Where a transformation mirrors (determinant -1), the geometry shall be mirrored, the side of the material shall go with it, and the result shall have the warning `transform_mirrors`.
- **REQ-IO.CAD.IGES.ENT-005** If the geometry of an entity has wrong numbers or references, or GEO refuses it, then what needs it shall be left out with the entity to blame and the reason.
- **REQ-IO.CAD.IGES.ENT-006** Every length shall be the number of the file times the unit divided by the model space scale; a scale other than 1 shall be a warning with its value, and a scale that is zero, negative or no number shall be taken as 1 with a warning.
- **REQ-IO.CAD.IGES.ENT-007** If the unit name of the global section names another unit than its flag, a coordinate is more than twice the largest one that the global section states, or the result is larger than 50 m or smaller than 0.1 mm, then the result shall have the warning `unit_contradicted`, `larger_than_stated` or `size_unusual` with the numbers, and the size shall stay as the flag gives it.
- **REQ-IO.CAD.IGES.ENT-008** The loops of a face that belongs to no solid shall run so that the face lies to their left as seen against the normal of its surface, whatever direction the file gives them.
- **REQ-IO.CAD.IGES.ENT-009** Edges of loose faces whose ends and course agree within the joining tolerance shall become one edge, also if an end of one lies within another edge; the largest gap that was closed shall be told.
- **REQ-IO.CAD.IGES.ENT-010** If the joined faces are closed (every edge has two uses in opposite directions, after faces were turned) and enclose a volume, then they shall be a solid whose faces point outwards, marked as one whose side was derived; a closed shell inside another shall be a void of it, with the warning `void_from_another_group` where groups of the file hold the two apart, since a part inside another looks the same.
- **REQ-IO.CAD.IGES.ENT-011** Where joined faces are not closed, they shall be a surface model, with the number of their open edges, faces that touch turned alike, and the warning `material_side_unknown`.
- **REQ-IO.CAD.IGES.ENT-016** If edges lie off their faces and yet every one could be trimmed there, the shell is closed and the side of its material is decided, then the body shall stay a solid with the warning `edges_off_surface`, which holds the number of such edges and the largest distance; else the body shall be a surface model.
- **REQ-IO.CAD.IGES.ENT-017** If a surface is approximated and the approximation is further off than its tolerance, then the result shall have the warning `approximated` with the number of such faces of the body and the largest distance.
- **REQ-IO.CAD.IGES.ENT-012** A solid of the file shall keep its shells and directions; if its volume is negative, then it shall be turned as a whole with the warning `solid_inside_out`; if a shell is not closed as the file has it, its faces do not agree, or a void looks the wrong way, is not wholly inside or reaches into another void, then its faces shall be joined like loose ones with the warning `solid_rejoined`.
- **REQ-IO.CAD.IGES.ENT-013** Entities that are blanked in the file shall not be joined with visible ones, and shall be marked.
- **REQ-IO.CAD.IGES.ENT-014** If the work or the memory would exceed what the caller allows, then the mapper shall fail with `limit_exceeded`.

## Acceptance criteria

- **AC-1** Given `fixtures/io/cad/iges/ent/curves.igs` (110, 100, 126, 102, in inches), then four curves with their numbers and labels, and centre and radius of the arc in metres.
- **AC-2** Given `fixtures/io/cad/iges/ent/trimmed_patch.igs` (144 over 128 with a 142 boundary and a hole), then one face with two loops, the outer one marked, and the area worked out by hand; the same if each loop runs the other way.
- **AC-3** Given `fixtures/io/cad/iges/ent/transformed_point.igs`, then the point is at the transformed place and the 124 is listed with it.
- **AC-4** Given `fixtures/io/cad/iges/ent/mixed_unsupported.igs` (two 184, one 212 and one 308), then the counts and each entry with its number.
- **AC-5** (error path) Given `fixtures/io/cad/iges/ent/cyclic_124.igs`, or one that shears, then its cause. Given a solid under a matrix that mirrors, then the mirrored solid with its material inside.
- **AC-6** Given the parts of `fixtures/io/cad/iges/occt/`, which an independent program wrote as loose faces and as solids, then each is one solid with the volume, area and extent of the same part in STEP, to 1e-6 of its size or as far as the digits of the file go. `torus_part` and `torus_cut`, whose faces `GEO.CAD.TOPO.TRIM` cannot decide, are held to 1 % by the integral of the mapper; `cylinder_oblique`, whose file is wrong, gives no solid and a word.
- **AC-7** Given a cube of six loose faces of which one is missing, then a surface model with four open edges and no solid; given a gap of 0.1 mm at one face, then a surface model with eight; given one of 5 micrometres, then a solid and the gap.
- **AC-8** Given a cube whose one side is split into two faces where its neighbour has one edge, then a solid.
- **AC-9** Given a cube of 10 mm of real size, written with a scale of 0.5 (as 5) or of 2 (as 20), then 10 mm and the warning; given the flag of inches beside the name `MM`, a coordinate of 30 beside a stated largest one of 1, or a cube of 10 micrometres, then the warning of each.
- **AC-10** Given a solid with a void as loose faces, then one solid with two shells and the difference of the volumes.
- **AC-11** Given each surface and curve type of the Scope in a hand-made file, then points of the result lie on the geometry worked out by hand.
- **AC-12** Given changed fixtures and arbitrary bytes, then no panic, and REQ-001 holds.
- **AC-13** Given the parts of `fixtures/io/cad/iges/off/`, as loose faces and as solids, whose edges an independent program moved off their faces by 1e-6 to 0.1 mm, then each is one solid, `edges_off_surface` tells the displacement where the validator counts one, and points 0.1 mm outside have the distance that the program gives. A point near such an edge may have no answer with a name, never one with the wrong sign.

## Design

- **Registry commands:** none (library).
- **API:** `build(&IgesFile, &EntOptions, body_id, &mut Budget, cancel) -> Result<IgesBuild, EntError>`. `IgesBuild { bodies: Vec<IgesBody>, curves, points, left_out: Vec<LeftOut { entity, type_number, form, cause, detail, because }>, counts, companions, warnings, scale }`. `IgesBody { kind, entities, body, tolerance_m, largest_gap_m, open_edges, omitted, adjustments, approximations, validation, extent_m, faces }` with the body, the notes and the validation of `IO.CAD.STEP.BREP`.
- **Way:** the entities are written into the instance graph that the STEP parser gives, in memory and without text, and `IO.CAD.STEP.BREP` builds the bodies from it. So there is one place for ranges of edges, seams, poles, trimming curves and checks. The number of an instance is the number of the directory entry, or a number above all of these for what has no entry of its own.
- **Curves:** a parabola or a hyperbola becomes one rational piece of degree two, and a parametric spline (112, 114) its cubic pieces as B-spline; both exact. An unclamped B-spline, or one of which the entity uses a part, is cut to its range, exactly but for rounding.
- **Direction of loops:** each loop is followed on its surface, with angles carried on over a full turn, and its area there gives its direction. Loops round a cylinder or a cone get theirs from each other or from the apex; where neither decides (a full sphere cut once), the direction of the file is kept with the warning `direction_from_file`.
- **Boundary:** the curve in space (`CPTR` of 142) is used. If there is only the one in the parameter plane, it is mapped into space to a tenth of the tolerance where the surface has the parameters of the entity (see Parameters); on another surface the face is left out with `no_curve_in_space`.
- **Side and inside:** the volume of a shell, the area of a loop and the solid angle in which a point sees a shell are integrals over the edges in the parameter plane of each face (Green), with Gauss points on the edges themselves. For the solid angle the panels are halved until each is smaller than its distance from the point. A finished solid is checked: outer shell positive, voids negative, inside and clear of each other. A void whose box meets no box of a face of the other shell is on one side as a whole, so one point says which; else the corners and three points between on every edge are asked, so a shell that reaches through a face between those points is not seen. A solid of the file whose loop, cut open by a seam or about a pole, runs against its face is joined like loose faces. A face with a ring that has neither a second one nor a pole goes round nothing and has no volume, so its body is no solid. Of two rings of a band on a torus, the upper follows the lower within one period, by their directions. After 24 points, a face that is more than three half sizes away stands with the first two moments of its normal, and only a clear answer counts.
- **Offset (140):** the side of the vector is taken in the middle of the parameters; where the edges of the face lie on the other side, that one is taken.
- **Joining tolerance:** the resolution of the global section between 1e-6 m and 1e-5 m; if faces stay open with it, 1e-5 m is tried and kept where it closes more.
- **Conventions** (`interpretation: provisional`): the meaning of parameters and flags was written from knowledge of IGES 5.3 and compared with files of an independent program [unverified: against the text of the standard].
- **Causes** in `left_out`: `unsupported`, `malformed`, `dangling`, `transform_invalid`, `geometry_refused`, `no_boundary`, `no_curve_in_space`, `loop_open`, `not_built`, `owner_left_out`, `in_subfigure`, `in_assembly`, `parameter_curve`, `construction_geometry` (entity use 06), `not_reached`.
- **Edges of a solid whose two vertices lie together** (less than 1e-6 m): where the curve goes round, the two are one vertex. An arc whose own ends lie together may be short or go round; it goes round where it is the only edge of a loop or stands between the two uses of a seam, and also between two edges that lie together where no other loop has it among edges that do not. Any other edge is a point of its loops when its vertices are less than 1.5e-9 m apart, since the builder of bodies takes such ends as one point, or, for an arc, closer than half the way between its ends. A loop named twice by a face, a face by a shell or a shell by a solid is `malformed` (`repeated`), and a face with nothing but a seam on a surface that is not closed by itself has `no_boundary` (`only_a_seam`). A row of a B-spline of less than 1e-6 m, or a point as near to the axis of a surface of revolution, is a pole.
- **Parameters:** a loop that is given in the parameter plane only is used on a B-spline (114, 128) and a ruled surface (118) between lines, or between B-splines when its form says that the parameters of the curves go together. The parameter of a ruled surface between arcs is the angle or the length, not that of the B-spline that it becomes, so such a face is left out as `no_curve_in_space`.
- **Warnings:** `model_space_scale`, `scale_invalid`, `unit_contradicted`, `larger_than_stated`, `size_unusual`, `transform_mirrors`, `direction_from_file`, `material_side_unknown`, `edge_shared_by_many`, `solid_inside_out`, `solid_rejoined`, `side_undecided`, `void_undecided`, `void_from_another_group`, `arc_closed` (the ends of an arc are less than 1e-6 m apart, and it is taken as a circle; it stays as short as it says where its neighbours in a composite lie apart by its length, or where it is an edge of a solid and does not go round, see above), `loop_vanished` (all edges of a loop are shorter than the joining tolerance, so its face belongs to no solid), `dangling` (a shell names a face that the file does not have), `approximated` (offset surfaces are further off than 1e-7 m, with their number and the largest distance in metres), `edges_off_surface` (edges lie off their faces, with their number and the largest distance in metres; the body is a solid only by REQ-016).
- **Groups** (402) of faces are joined first, each by itself, then what is left open; faces of parts that touch cannot be told apart without them (`edge_shared_by_many`).
- **Seams:** the zero of the angle of a cylinder, a cone or a sphere is put at the seam that the file has, as STEP wants it. A sphere that the file gives with holes and no outer edge gets a seam that keeps away from them.
- **Errors:** `limit_exceeded`, `cancelled`. Everything else is an entry of `left_out`.
- **Determinism:** D0.
- **Performance budget:** 10^5 entities in < 5 s [unverified until measured].
- **Scale:** a real length is the number of the file divided by the model space scale (`interpretation: provisional`; the usual example is 0.125 for one unit of the model to eight of the real thing, which two sources outside the standard repeat).
- **What describes others** (colours, properties, groups, views, line fonts, transformations) is a companion and listed with its type.
- **Crate:** `fid-io-iges`, module `ent`.

## Test fixtures

Hand-written files under `fixtures/io/cad/iges/ent/` (CC-BY-4.0) from `make_cases.py`; files of an independent exporter under `fixtures/io/cad/iges/occt/`, made from the parts of `fixtures/io/cad/step/brep/occt/`.

## Build prompt

> In crate `fid-io-iges`, module `ent`, implement `build` as the Design says: read the entities of the Scope with their transformations; make the instance graph for `fid-io-step::brep`; for loose faces find the direction of each loop on its surface, join vertices and edges within the tolerance, split edges at vertices of others, turn faces alike, and make a solid only where the shell is closed and its volume positive after turning. Name everything else with number, type and cause. CONSTITUTION section 8: no panic, no unwrap; BTreeMap only. Tests AC-1 to AC-12, and a fuzz target.

## Open questions

- 2026-12-23: this replaces the first form of the leaf, which made single GEO elements, kept transformations as frames and only counted solids. A body has one frame, so the matrix has to be applied (D-132); solids are the only IGES entities that say on which side the material is.
- Subfigures (308, 408) place copies of what they hold. Their content is left out rather than shown at the wrong place. If shops send such files, they are the next thing to read.
- Whether 13, the model space scale, is applied by the programs that write a value other than 1 is not known. The result says it.

- Faces that this leaf builds and that `GEO.CAD.TESS` cannot mesh, seen 2026-12-23, the same as from STEP files with such faces: a whole sphere or torus (`NoLoops`), a torus with a ring or a seam (`DoublyPeriodicSeam`), a single circle round a cone or a sphere without a seam (`WindingLoop`), a cone to its apex (`OrientationMismatch`), a face whose edges lie more than 1e-6 m off it after a gap was closed (`PcurveFailed`; `cube_gap_small.igs`). A view has to say that such a face is missing.
- `GEO.CAD.TOPO.VALID`, seen 2026-12-23 after 98f8ef799: a right ball with more than half of its surface left, cut through a pole, is reported as `InconsistentOrientation`, from STEP too. A solid with a defect of the validator is given as a surface model, so such parts are one until the validator is right. `GEO.CAD.TOPO.TRIM` has the right side of these faces, and of a band on a torus between two circles that goes half way round the tube or more (`ring_slim_of_circles.igs`), when asked point by point; the integral `tests/common/measure.rs` of `fid-io-step`, which only tests use, has the other side of them, so no test may rest on it there.
- A torus with seams and a hole drilled across, as loose faces, is a surface model (`edge_shared_by_many`); as a solid of the file it is right. An arc of its own in a boundary (141) that ends less than 1e-6 m from its start is taken as a circle without a look at its neighbours. Both are said by a warning.
- `GEO.CAD.TOPO.VALID` takes up to seconds for one face that crosses its own axis (a line askew to the axis of a 120, as in a damaged file), and the token to stop is not looked at meanwhile.

## Children

_Leaf: none._
