---
id: GEO.DIST.FACE.INCID
title: Incident normals and angles for CAD signed distance
level: 4
parent: GEO.DIST.FACE
kind: task
status: leaf
phase: P1b
size: S
owners: []
claimed_by:
built_in: [fid-geo-dist]
built_pr: 599
satisfies: [REQ-GEO.DIST.FACE-001, REQ-GEO.DIST.FACE-006]
covers: []
depends_on: [GEO.CAD.TOPO.MODEL, GEO.CAD.TOPO.ADJ, GEO.CAD.TOPO.PCURVE, GEO.NURBS.EVAL, GEO.DIST.SIGN]
side_effect: R1
determinism: D0
cli: []
mcp: []
journal: []
updated: 2026-12-23
---

# GEO.DIST.FACE.INCID: Incident normals and angles for CAD signed distance

## Purpose

GEO.DIST.SIGN defines one pseudo-normal rule for meshes and CAD; for CAD the caller supplies the outward normals of the faces incident at the foot point and their incident angles. This leaf computes those inputs from B-rep topology: one normal for an interior foot, the two face normals (each weighted π) at an edge foot, and the face normals weighted by the face's interior angle at a vertex foot, with face sense applied, then calls `cad_sign`.

## Scope

**In:**
- Interior foot: the face's outward normal at (u, v) (surface normal times face sense)
- Edge foot: the parameter of the foot on the edge, mapped to each incident face through its coedge's trim curve, then each face's outward normal there, angle π each
- Vertex foot: every face around the vertex, its outward normal at the vertex, and its interior angle between the two coedge tangents at the vertex (in the tangent plane)
- Degenerate normals (surface poles, such as a sphere's apex): fall back to the normal at a parameter offset of 1e-9 of the domain into the face, in fixed direction order
- `SignUndefined` passthrough for non-manifold or open edges

**Out** (and which node owns it instead):
- The weighting rule and zero-distance convention (owned by `GEO.DIST.SIGN`)
- Finding the foot (owned by `GEO.DIST.FACE.ONE`)

## Requirements

- **REQ-GEO.DIST.FACE.INCID-001** When the foot is interior to a face, the system shall use that face's outward normal at the foot parameters, with face sense applied.
- **REQ-GEO.DIST.FACE.INCID-002** When the foot is on an edge shared by two faces, the system shall pass both faces' outward normals at the foot with incident angle π each to GEO.DIST.SIGN's CAD rule.
- **REQ-GEO.DIST.FACE.INCID-003** When the foot is on a vertex, the system shall pass every incident face's outward normal at the vertex weighted by that face's interior angle at the vertex, in ascending face ID order.
- **REQ-GEO.DIST.FACE.INCID-004** If the edge has fewer or more than two faces, then the system shall return the sign as undefined (`sign_defined = false`) rather than guess.
- **REQ-GEO.DIST.FACE.INCID-005** The computation shall be deterministic class D0.

## Acceptance criteria

- **AC-1** Given the cube from fixture `fixtures/geo/cad/topo/cube_labelled.json`, when query points outside and inside near every edge and corner are signed (seed 29, 10 000 points), then all outside points are positive and all inside points negative. (The fixture gives each line's direction in `axis`, while a GEO.NURBS.ANALYTIC line runs along `ref_dir`; the test reads the cube's lines with the two vectors swapped, see Open questions.)
- **AC-2** Given the cylinder-with-hole `fixtures/geo/dist/face/incid/tube.json` (invented, written by `make_incid_cases.py`; to be re-pointed to the cylinder-with-hole of `fixtures/geo/cad/tess/analytic_set` when GEO.CAD.TESS lands), then points inside the hole (outside the material) are positive at the hole's edge rim.
- **AC-3** Given fixture `fixtures/geo/dist/face/open_sheet.json` (a single face with free edges), then a foot on a free edge gives `sign_defined = false`.
- **AC-4** Given a sphere apex foot, then the fallback normal is used and the sign is correct.

## Design

- **Registry command(s):** none; library leaf.
- **Data structures:** `Incident { normal: [f64; 3], angle: f64 }`; `fn incident_at(&Body, &Adjacency, foot: &FaceHit) -> Result<Vec<Incident>, Undefined>`.
- **Algorithm:** map the foot feature to faces via GEO.CAD.TOPO.ADJ; evaluate normals with GEO.NURBS.EVAL; vertex interior angles from coedge tangents via `fid-num::atan2`; call `dist::sign::cad_sign`.
- **Errors:** none; undefined sign is a flag.
- **Determinism:** D0.
- **Performance budget:** under 2 µs per edge or vertex foot [unverified].
- **Crate:** `fid-geo-dist` (L0, kernel graph, KNP-1 applies).

## Test fixtures

- `cube_labelled.json` (GEO.CAD.TOPO.MODEL), `analytic_set` (GEO.CAD.TESS), `open_sheet.json` (hand-written). CC-BY-4.0.

## Build prompt

> In crate `fid-geo-dist` (L0, no I/O, KNP-1), add module `face::incid` with `incident_at(&Body, &Adjacency, &FaceHit) -> Result<Vec<Incident>, Undefined>` and `signed(&Body, &Adjacency, p, &FaceHit) -> Signed`. Interior: face outward normal (surface normal × face sense). Edge: map the foot to each incident face via its coedge trim curve (`fid-geo-cad::topo::pcurve`), normals weighted π each. Vertex: each incident face's outward normal weighted by its interior angle between coedge tangents (`fid-num::atan2`), ascending face ID. Edges without exactly two faces give `sign_defined = false`. Degenerate normals use a fixed small inward parameter offset. Pass to `dist::sign::cad_sign`. Acceptance: AC-1 cube edges and corners; AC-2 hole rim; AC-3 free edge undefined; AC-4 sphere apex. Constraints: CONSTITUTION §8, KNP-1. Files: `crates/fid-geo-dist/src/face/incid.rs`, `tests/face_incid.rs`, `fixtures/geo/dist/face/open_sheet.json`.

## Open questions

- **Open: sound normals called degenerate (2026-12-23).** The scale of a spline surface's derivative grows with 1 / its shortest knot span, so an offset face with some very short spans gets no side at any point (`c1`, `cross1_0.5`, `rat3_0.5`, `b4m3_2.0` and `re3` of the importer's `repro-rev4`). It is silence, not a wrong side. The importer's proposal, `incid-scale.patch` there, bounds the derivative by its own control points; its author reports all signs back on seven files. The bound itself was checked by hand and holds. Nobody has yet looked for a surface that it wrongly calls regular. First candidates: a pole whose control points agree only to about 1e-8 m, as a file may have it; cusps; nearly folded offsets; very uneven parameters.
- **Open: a wrong side near an edge that lies off its faces (2026-12-23).** On the plate of the importer's fixture `plate__0.1__stp.stp` the point (26.6032, 0.0057, 8.0555) mm is 0.0555 mm outside and gets -0.0057 mm. Proposal: a foot inside a face that is nearer to such an edge than its gap, at a distance below the gap, has no side.
- **Open: ends apart at a sharp corner (2026-12-23).** Where the two ends of a spline wall do not meet and the corner is about 0.3 degree, the walls cross. Of 180 points on three shapes the signed distance is wrong for 6, 6, 8 and 7 at 0.5, 0.9, 2 and 10 um between the ends. It was wrong before the repair of the corners as well (6, 6, 11 and 8). The second reader (2026-12-23) found it at wider corners and farther out too: with 2 to 50 um between the ends the side can be wrong at a corner of 52 degrees and up to 5.65 mm from the corner.
- **Built in `fid-geo-dist` `face::incid`.** The prepared form is `Incid::new(&Body)` (or `Incid::from_parts(Adjacency, Pcurves)`, to share GEO.CAD.TOPO.PCURVE's pcurves with GEO.DIST.FACE.ONE) with `incident_at(&FaceHit) -> Result<Vec<Incident>, Undefined>` and `signed(p, &FaceHit) -> Result<Signed, IncidError>`: the Design's free functions need the pcurves as well as the body and adjacency (the trim curves of the edge rule), and computation failures (an uncertified inversion, an evaluation error) are errors, never a guessed sign. `Undefined` is either the sign flag of REQ-004 (`Sign { reason, entity }`) or such an error. `Incident` also records whether the degenerate-normal fallback was used.
- Judgement calls, stated in the module documentation: an interior foot has weight 2 pi; an edge "with exactly two faces" is read as an edge with exactly two coedges, so a seam (one face used twice) is a smooth edge, not a free one; a vertex is also undefined when an edge at it has one or more than two coedges (`Boundary`, `NonManifold`) or when its corners do not link its edges into one fan (`NonManifoldVertex`, as in GEO.DIST.SIGN); pole coedges (no 3-D curve, both ends one vertex, image within 1e-8 m of it) are passed over. A `uv` is used only when its surface point is within `MAP_TOL_M` = 1e-6 m [unverified] of the foot; otherwise the foot is inverted onto the face (certified only) and refused if still off. A corner angle within 2^-30 rad of 0 or 2 pi is `Degenerate`.
- Degenerate normals (review of #599): a point is near-degenerate when `|Su x Sv| <= 1e-6 Lu Lv` (face derivative scales). There the normal is sampled on a ring of 17 parameters of the collapsing direction, 1e-9 of the domain off the singular point, on the face's own sheet only (the side where its trim curves lie). Agreeing ring normals (a sphere or NURBS pole) give their mean; disagreeing ones (a cone apex) give `SignUndefined::Degenerate`. A foot at a cone apex is therefore unsigned by rule, never guessed (tests `cone_apex_r0_0_half_angle_30`, `cone_apex_r0_3_half_angle_20_beyond_the_tip`, oracle sections `cone C30` and `cone C20`). The Design's "fixed small inward parameter offset" with one normal is replaced by this rule.
- NURBS seams: an interior foot of a NURBS face on a seam edge (within 1e-8 m) is signed by the two-coedge edge rule, because the surface may be only C0 there. A seam that cannot be tested exactly gives `Degenerate`. Concave edges and corners are covered by the oracle's `lblock` section (`lblock.json`).
- AC-2 uses `fixtures/geo/dist/face/incid/tube.json` (an invented solid cylinder with a coaxial through hole, written by `make_incid_cases.py` with the oracle) because the GEO.CAD.TESS `analytic_set` fixtures do not exist yet; re-point the test when they land.
- `fixtures/geo/cad/topo/cube_labelled.json` gives each line's direction in `axis` (its `ref_dir` is a perpendicular), while a GEO.NURBS.ANALYTIC line runs along the reference direction, so read literally its edge curves miss their far vertices. The AC-1 test reads them with the two vectors swapped; read literally, a corner foot is refused (`Mapping`), not signed with a guessed angle (test `inconsistent_edge_curves_fail_closed`). Raised for GEO.CAD.TOPO.MODEL.

- **Edges off their faces.** Edges of imported bodies lie some micrometres off their faces, up to `GAP_REL` = 1e-4 [unverified] of the diagonal of the body's vertices. The angle-weighted normal of REQ-002 and REQ-003 tells the side only when the foot is the nearest point of the surface. An edge that stands `g` out of its face is also the nearest place of points over that face, `d` high and up to `sqrt(2 d g)` beside the edge (0.06 mm for 2 mm and 1 micrometre), and at a sharp edge their sign turned round. `incident_from(p, hit)` and `signed(p, hit)` therefore read the side off the faces themselves, each by the tangent plane at its own place: outside is beyond any face of a convex edge or vertex, beyond all of a concave one, and by the tangent cone where both kinds meet. Near a sharp edge or vertex off its faces the walls can cross, and the nearest place can be on the part that the far wall cuts off: a foot within `16 g / sin a`, `a` the least angle between two faces there, is held against the surfaces of the other faces there, also of those that meet it in the vertex only. `incident_at(hit)` does not know the point and keeps REQ-002 and REQ-003 as written.
- **Uncertainty there.** Beside such an edge a value is uncertain by the gap. Nearer than the gap no side is sure: `signed` gives `Undecidable`, and `incident_from` tells twice the gap (`Incident::gap_m`).
- **Limit.** Where convex and concave edges meet in a vertex and a far wall can cross, points near it have no sign (`edge_off_face`), never a guessed one. The gap of an edge is measured at 33 places; a larger one between them is not seen.
- **Knife edges.** Where the normals of the two faces of an edge are opposite (sine up to 1e-3) their sum is rounding noise. The edge is a tip of material or a slit, told by a step off the edge between the faces. The step comes from the part: 64 x (1e-8 m + twice the gaps of the edge), four times longer each try, at most the reach of the narrower face. If no step tells it there is no side. Normals that add up to less than 1e-12 of their sizes tell no side at any edge or corner. Over one of the two faces its own normal is the outward direction, as anywhere. A point ahead of the knife has a side but no direction, and `incident_from` says so by its type (`FootSide::Known`), so that nobody can measure along a stand-in. Limit: a corner in the cap of a knife edge stays `Degenerate`.
- **A corner on the seam.** A wall drawn as one closed spline, like the section of a wing, can have a corner where its ends meet. Each coedge that runs along such an end has the normal of its own end of the surface. The trimming curves name it when they differ, also when they lie beside their place along the seam; otherwise it is the end from which the face goes on beside the coedge, told by the loop's direction. That holds for the two uses of a seam and for a wall that is cut into several faces on the one surface. Ends that do not meet count too: their distance is a gap like that of an edge off its face, and beyond the gap limit there is no side. At a vertex on such a seam the face counts once for each end, with that corner's angle, also when the rim is one closed edge and the closest point is therefore reported as on the edge. Limit: where the ends are apart a foot near the corner can have the wrong side: at 0.3 degree and 0.5 um up to 0.1 mm from the corner, and with a gap of 2 to 50 um also at 52 degrees and up to 5.65 mm from it (see the open questions).
- **Known, not solved.** Two faces of a solid that touch along a line where the file has no edge: near that line a few points have the wrong side (8 of 720 on a test part that the import reports as invalid).

## Children

_Leaf: none._
