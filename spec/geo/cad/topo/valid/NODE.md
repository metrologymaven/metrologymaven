---
id: GEO.CAD.TOPO.VALID
title: B-rep defect detection without repair
level: 4
parent: GEO.CAD.TOPO
kind: task
status: leaf
phase: P1b
size: M
owners: []
claimed_by:
satisfies: [REQ-GEO.CAD.TOPO-004, REQ-GEO.CAD.TOPO-005]
covers: []
depends_on: [GEO.CAD.TOPO.MODEL, GEO.CAD.TOPO.ADJ, GEO.CAD.TOPO.PCURVE, GEO.NURBS.INVERT, GEO.NURBS.EVAL]
side_effect: R1
determinism: D0
cli: []
mcp: []
journal: []
updated: 2026-11-26
---

# GEO.CAD.TOPO.VALID: B-rep defect detection without repair

## Purpose

Checks a built body against the topological and geometric conditions the rest of GEO relies on and lists every defect by kind and entity ID, so users and importers see exactly what is wrong. It never changes the body.

## Scope

**In:**
- Defect kinds: `OpenLoop`, `SelfIntersectingLoop`, `DanglingEdge`, `NonManifoldEdge`, `InconsistentOrientation`, `EdgeOffSurface`, `PcurveMismatch`, `PcurveFailed`, `SeamWinding`, `InsideOut`
- One tolerance in metres for gaps and deviations (default 1e-7 m [unverified])
- Report sorted by (defect kind order, entity ID), with measured values
- An optional cap on reported defects with a `truncated` count

**Out** (and which node owns it instead):
- Repair or healing (not offered; a future repair command would be a separate node; D-024 places healing in an optional import plugin)
- The command wrapper (owned by `GEO.CAD.TOPO.CMD`)

## Requirements

- **REQ-GEO.CAD.TOPO.VALID-001** If consecutive coedges of a loop leave a 3D gap above tolerance, then validation shall report `OpenLoop { loop, gap_m }`.
- **REQ-GEO.CAD.TOPO.VALID-002** If a loop's trimming polyline intersects itself or another loop of the same face, then validation shall report `SelfIntersectingLoop { loop }`.
- **REQ-GEO.CAD.TOPO.VALID-011** If two loops of a face meet and neither of them has points farther than the tolerance from the other on both of its sides, and they do not run along each other, then validation shall not report the two for each other.
- **REQ-GEO.CAD.TOPO.VALID-003** If an edge is used by no coedge or by only one coedge in a body declared solid, then validation shall report `DanglingEdge { edge, uses }`, and if used by more than two faces in a solid, `NonManifoldEdge { edge, uses }`.
- **REQ-GEO.CAD.TOPO.VALID-004** If the two coedges of a manifold edge in a shell, closed or open, traverse it in the same direction relative to their face senses, then validation shall report `InconsistentOrientation { edge }`.
- **REQ-GEO.CAD.TOPO.VALID-005** If an edge curve deviates from an adjacent face surface by more than tolerance at any of 33 sample parameters, then validation shall report `EdgeOffSurface { edge, face, deviation_m }`; if an imported pcurve disagrees with its edge curve by more than tolerance, `PcurveMismatch { coedge, deviation_m }`.
- **REQ-GEO.CAD.TOPO.VALID-006** Validation shall take the body by shared reference and return a report only; it shall never modify, heal or rebuild the body.
- **REQ-GEO.CAD.TOPO.VALID-007** The report shall list defects in a fixed order (kind order, then ascending entity ID), so the same body gives the same report bytes on every platform.
- **REQ-GEO.CAD.TOPO.VALID-008** If the closed shell of a body that encloses the most encloses a negative volume, then validation shall report `InsideOut { shell, volume_m3 }`.
- **REQ-GEO.CAD.TOPO.VALID-009** If a face of a surface that is closed in itself (sphere, torus, a spline surface closed in both directions), or a group of them joined by smooth edges, is folded back at every edge to another face of its shell, then validation shall report `InconsistentOrientation { edge }` for those edges.
- **REQ-GEO.CAD.TOPO.VALID-010** If such a face or group is folded back at some edge, smooth at none and sharp at others, then validation shall list its edges to other faces as unchecked with the reason `FoldedBack`.

## Acceptance criteria

- **AC-1** Given fixture `fixtures/geo/cad/topo/cube_labelled.json`, when validated with 1e-7 m, then the report is empty.
- **AC-2** Given fixture set `fixtures/geo/cad/topo/defects/` (one body per defect kind, each with exactly one seeded defect), when validated, then each report contains exactly the expected defect with the expected entity ID and measured value within 1e-12 m.
- **AC-3** Given any body from AC-2, when validated, then its `body_digest` is unchanged afterwards.
- **AC-4** Given a body with 50 defects and a cap of 20, then 20 defects are listed in fixed order and `truncated = 30`.
- **AC-5** Given AC-2 on three OSes, then the reports are byte-identical in canonical JSON.
- **AC-6** Given balls, tori, cylinders and cones cut by planes, boxes and cylinders, with 0 to 3 holes, turned and mirrored, with the seam and the poles inside, on the edge and outside of the face, when validated, then no defect of orientation is reported; and given the same bodies with every sense and every loop turned round, then `InsideOut` is.
- **AC-7** Given rings and slices of balls down to a wall of 0.05 mm at 33 mm radius, when validated, then no defect of orientation is reported, and turned round `InsideOut` is, with the volume within 2 %.
- **AC-8** Given a box with rounded edges and corners, and a boss with a rounded foot, with the sense of one ball or torus patch turned round, when validated, then the edges of that patch are reported.
- **AC-9** Given a plate with a round hole that touches its edge, with two square holes that have a corner in common, with a hole that crosses the edge by 1 um and with a hole that shares a part of the edge, when validated with 1e-7 m, then nothing is reported for the first two and `SelfIntersectingLoop` for both loops of the last two.

## Design

- **Registry command(s):** none; library leaf.
- **Data structures:** `Defect` enum as in Scope with measured values; `ValidationReport { tolerance_m, defects: Vec<Defect>, truncated: u64 }`.
- **Algorithm:** edge-use counts from GEO.CAD.TOPO.ADJ; loop gaps from evaluated coedge endpoints; self-intersection by a sweep over trimming polyline segments sorted by (min u, segment index) with exact orientation predicates; edge-to-surface distance by GEO.NURBS.INVERT of 33 edge samples onto each adjacent surface; pcurve disagreement from GEO.CAD.TOPO.PCURVE.
- **Amendment (2026-12-23), REQ-004 on a surface with a period.** There the area of a loop in the chart says nothing about its sense: more than half of a ball, or a face that a pole is on the edge of, has its loops the other way round in the chart than a small patch, and a loop that winds has no area. So the loops of such a face are followed along lines of the chart: the boundary must enter and leave the material by turns (material on the left, on the right for a `Reversed` face). If it does, the face agrees with its sense, unless the material then runs up to an end of the surface that is no pole and no apex; loops round nothing that do that run the wrong way round, and the face disagrees. If it does not, the reason is `LoopsDisagree`; `AreaUndecided` where the crossings lie too close together to tell. On a sphere or a torus both sides of a loop are a face, so its loops never disagree with its sense; REQ-008 and REQ-009 are there for those.
- **REQ-009.** A corner patch of a fillet with the wrong sense is the rest of its ball. The body it bounds still encloses a positive volume and need not cross itself, so only the edges tell: the patch runs back on itself against the tangent faces beside it instead of going on smoothly. An edge is smooth, folded or sharp by the outward normals of its two faces at 1/4, 1/2 and 3/4 of the edge: equal, opposite, or neither, within 1/1024 rad [unverified: files whose tangent faces meet less exactly are not seen]. Faces of closed surfaces that go on smoothly into each other are looked at as one. A knife edge of no angle all the way round (a ball in a cone that touches it, the space between the two as the part) looks the same and is reported as well.
- **REQ-008.** The volume is a third of the flux of the position through the faces, integrated over the trimmed chart of each face with every chord of its boundary (a few of them do not give even the sign for a slim face); its error is an estimate, not a proof [unverified]. It is judged for the closed shell with the largest value; smaller closed shells are voids or separate pieces and are not judged. A volume within its error, or a face whose side is not known, leaves the shell unchecked (`VolumeUndecided`, or the reason of the face). Where faces of a shell already look different ways, the edges say so and no volume is taken.
- **Area and volume.** `measures(&Body)` gives the area, the volume and its error by the same integral as REQ-008, and names each face it could not measure with the reason, so that importers can be compared with other programs without an integral of their own. A face named there is not in the sums. A face whose loops lie in other copies of a chart periodic both ways than its material is not measured (`NoVolume`).
- **REQ-011.** A bore that just reaches the edge of a face, or two pockets with a corner in common, are drawn and made. The side of a point against a loop is counted along a line of the chart. A loop that winds on a surface with two periods has no sides; its contacts stay defects. Two loops run along each other when a stretch longer than 1/32 of the shorter loop [unverified: a choice] lies within the tolerance of the other. A loop that comes back to a point of its own is reported as before.
- **Errors:** `BadTolerance`; defects are data, not errors.
- **Determinism:** D0.
- **Performance budget:** validation of a 10⁴-face body under 2 s single-threaded [unverified].
- **Crate:** `fid-geo-cad` (L0, KNP-1 applies).

## Test fixtures

- `fixtures/geo/cad/topo/defects/`: nine hand-edited JSON body descriptions derived from the cube and plate fixtures, one defect each, with expected reports. CC-BY-4.0.

## Build prompt

> In crate `fid-geo-cad` (L0, KNP-1, no I/O), add module `topo::valid` with `validate(&Body, tol_m, cap: Option<u64>) -> Result<ValidationReport, ValidError>`. Detect `OpenLoop`, `SelfIntersectingLoop`, `DanglingEdge`, `NonManifoldEdge`, `InconsistentOrientation`, `EdgeOffSurface` (33 samples, surface inversion), `PcurveMismatch`, and pass through `PcurveFailed` and `SeamWinding` from `topo::pcurve`; each defect carries its entity IDs and measured value. Sort by kind order then ascending ID; apply the cap with a `truncated` count. Take `&Body` only and never modify it. Acceptance: AC-1 clean cube; AC-2 one fixture per defect kind; AC-3 digest unchanged; AC-4 cap; AC-5 byte-identical reports on three OSes. Constraints: CONSTITUTION §8 (no panic, no `unsafe`), KNP-1 (exact orientation predicates, no FMA, no HashMap). Files: `crates/fid-geo-cad/src/topo/valid.rs`, `tests/topo_valid.rs`, `fixtures/geo/cad/topo/defects/`.

## Open questions

- **Corners and slits (REQ-002, 2026-12-22).** A derived trimming curve is known only to the tolerance, so at a shared vertex two sound curves can cross or stop short by rounding, and turning the body changes it. A common point of two segments of one loop is therefore not a defect when the piece of boundary it cuts off lies within `tol_m` of the vertex in space, or when the two belong to coedge ends that a slit (an edge used twice) joins there. A crossing that cuts off more, a retraced side, and a second visit of a loop to a vertex are still reported; for two loops see REQ-011. Contacts in a single point are seen by exact predicates only where rounding leaves the point in place. REQ-002 should say so.
- **SeamWinding (2026-12-22).** On a surface periodic in both directions a winding loop is a defect only when the windings of its face do not add up to zero: a piece of tube between two circles is sound. With one periodic direction the winding is TRIM's, because a half turn at a pole can go either way in the trimming curves.
- The default tolerance (1e-7 m) needs evidence from IO.CORP STEP corpora [unverified].
- **Build status (PR 648, partial; `built_in` not set).** Built in `fid-geo-cad` `topo::valid` (`validate`, `ValidationReport`, `Defect`, `DefectKind`, `Unchecked`), with fixtures and the independent oracle `fixtures/geo/cad/topo/make_valid_fixtures.py`. Covered: AC-1, AC-3, AC-4, AC-5, and AC-2 for eight of the nine kinds. **Open: AC-2 for `NonManifoldEdge`.** No `Body` can carry it: GEO.CAD.TOPO.MODEL's builder refuses an edge with more than two coedges (`BadPairing` `TooMany`), so no edge has more than two faces. The builder also refuses an unused edge (`Orphan`) and an edge used once in a closed shell. The fixture `defects/non_manifold_edge.json` records the refusal. Proposed erratum (owned by this node): say that MODEL enforces REQ-003's non-manifold rule, keep the kind for bodies from a future non-manifold source, and drop it from AC-2.
- **Erratum needed: the report shape (fail closed, maintainer decision on the #648 review).** A validator never reports a body clean when it could not check it. `ValidationReport` gains `unchecked: Vec<Unchecked { check: DefectKind, entity: TopologyId, reason }>`, sorted as in REQ-007 (check, entity ID, reason) and never capped. A body is valid only when `defects` and `unchecked` are both empty (`is_valid`). The Design's data structures and REQ-007 should say so. In the build:
  - an orientation that cannot be told is unchecked (on the edge), never "agrees";
  - a face TRIM cannot assemble is unchecked for SelfIntersectingLoop (on the face, reason the TRIM code), unless TRIM's reason is a failed pcurve or a doubly periodic winding, which are reported as defects;
  - a broken curve or pcurve gives an infinite gap or deviation (OpenLoop, EdgeOffSurface, PcurveMismatch);
  - an inversion fault, a missing edge curve or an unknown surface makes the check unchecked.
- **Accepted interpretations (to record in the erratum).**
  - REQ-003: a body is *declared solid* when at least one shell is declared closed. A DanglingEdge is then an edge used once in an open shell of that body.
  - REQ-004: the builder already gives the two coedges of a closed-shell edge opposite senses, so the check compares each face's loops with its sense by winding. On a surface without a period, relative to the face sense, the outer loop (the one marked outer, else the only loop, else the strictly largest by area) must turn counter-clockwise and every inner loop clockwise (TRIM's material-on-the-left rule). All of them the other way round means the face disagrees. Anything else leaves the face undetermined. An edge of a closed or an open shell is reported when exactly one of its two faces disagrees, and is unchecked when either face is undetermined. A body that is inside out everywhere is consistent edge by edge; REQ-008 reports it.
  - SeamWinding is passed through on surfaces periodic in both directions, and for a loop that winds more than one period on any surface. A loop winding once on a cylinder, cone or sphere is a valid band or cap (PCURVE REQ-004).
  - AC-2: "exactly one seeded defect" means one seeded cause, with the defects derived from it listed too. An edge curve off its surface always also gives a PcurveFailed (derived pcurve) or a PcurveMismatch (imported pcurve), so `defects/edge_off_surface.json` expects both.
- **MODEL erratum needed (owned by GEO.CAD.TOPO.MODEL): the line convention of `cube_labelled.json`.** The MODEL scripts give a line's direction in `axis` with a perpendicular `ref_dir`, but GEO.NURBS.ANALYTIC's line is `O + t X` along `ref_dir`. Read literally, the cube's edges do not meet, so AC-1 reads its lines with the two swapped, as the GEO.DIST.FACE tests already do. MODEL should either regenerate the cube with lines along `ref_dir` (updating its expected encodings and the GEO.DIST.FACE readers) or state the convention.

## Children

_Leaf: none._
