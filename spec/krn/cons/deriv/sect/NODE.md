---
id: KRN.CONS.DERIV.SECT
title: Section curves of nominal surfaces
level: 4
parent: KRN.CONS.DERIV
kind: feature
status: split
phase: P1b
size: L
owners: []
claimed_by:
satisfies: [REQ-KRN.CONS.DERIV-001, REQ-KRN.CONS.DERIV-004, REQ-KRN.CONS.DERIV-005]
covers: [GOM.CON.10]
depends_on: [KRN.CONS.DECL, GEO.CAD.TOPO, GEO.NURBS.EVAL, GEO.NURBS.INVERT]
cli: [fid construct cut-section]
mcp: [construct_cut_section]
journal: [construct.cut_section@1]
updated: 2026-12-15
---

# KRN.CONS.DERIV.SECT: Section curves of nominal surfaces

## Purpose

Cuts a nominal surface (a triangle mesh or exact CAD faces) with a plane and returns the section as ordered polylines, one per connected branch, with a stated chordal tolerance against the exact section. Sections are the basis of 2D section inspection in scan software and of profile-of-a-line checks, and they recompute when the nominal or the plane changes.

## Scope

**In:**
- Mesh sections: exact plane-triangle intersection, segment chaining into open and closed polylines, handling of vertices and edges lying in the plane
- CAD sections: plane-face intersection on exact surfaces, refined to the requested chordal tolerance and clipped to each face's trimmed region, then joined across shared edges
- Branch ordering and orientation rules, the `Undefined{reason: plane_misses_surface}` case
- The registry command `construct.cut_section@1` and spec cards per variant

**Out** (and which node owns it instead):
- Comparing measured sections to these curves (`SCAN`)
- Tessellation of CAD (`GEO.CAD.TESS`) and surface evaluation (`GEO.NURBS.EVAL`)
- Edge and trim curves (`KRN.CONS.DERIV.EDGE`)

## Requirements

- **REQ-KRN.CONS.DERIV.SECT-001** When a mesh is cut, the module shall return the exact piecewise-linear intersection as ordered polylines, with vertices in the cutting plane handled by a documented symbolic rule so no branch is duplicated or broken.
- **REQ-KRN.CONS.DERIV.SECT-002** When CAD faces are cut, the module shall return polylines whose maximum chordal deviation from the exact section is at most the recorded `chord_tol_m`, with every vertex on the exact surface within 1e-9 m [unverified] and inside the face's trimmed region.
- **REQ-KRN.CONS.DERIV.SECT-003** Branches shall be ordered by a documented total order (closed before open, then by the lexicographic order of their first vertex in plane coordinates), and closed branches shall be oriented counter-clockwise about the plane normal.
- **REQ-KRN.CONS.DERIV.SECT-004** If the plane does not intersect the surface, then the construction shall return `Undefined{reason: plane_misses_surface}`.
- **REQ-KRN.CONS.DERIV.SECT-005** When the command is committed, the system shall journal one `construct.cut_section@1` event with algorithm ID, input element IDs, parameter digest and output digest.

## Interfaces

- **Offers:** `construct.cut_section@1` (W2, dry-run R1); section polylines (`FittedFeature::Polyline` in the plane frame) for `SCAN` and `GDT`.
- **Consumes:** `KRN.CONS.DECL`; plain-data mesh views; `GEO.CAD.TOPO` (faces, loops, `classify_uv`), `GEO.NURBS.EVAL` and `GEO.NURBS.INVERT` (exact refinement).

## Decomposition hints

MESH (plane-mesh section and chaining; can be a leaf on its own), CAD (exact plane-face section with refinement and trimming), CMD (command, branch ordering and spec cards; may fold into MESH).

## Open questions

- Resolved at split (D-052): near-tangency (grazing plane-surface intersection) is controlled by `ConstructParams::angular_threshold()` (CLI/builder default `1e-3 rad`, validated floor `1e-4 rad`, no hidden fallback defaults per `REQ-KRN.CONS.DECL-004`), checked through live `fid_construct::contract::Condition::check(fid_construct::contract::Measure::Angle, graze_angle_rad, threshold)` returning `ConstructError::IllConditioned` (using live `Measure::Angle` rather than adding a new `Measure` variant). A shifted orthogonalized plane-plane solver keeps on-plane residuals `<= 2.1e-15 m` for intersections on a `10 m` face and `<= 5e-11 m` across arbitrary `10 m`-separated plane origins at `1e-4 rad` (well inside `1e-9 m`, whereas an unshifted closest-to-origin `2x2` normal system degrades past `1e-9 m` at `10 m, 1e-4 rad` and `1e-5 rad`), and the `1e-4 rad` validated floor (default `1e-3 rad`) preserves conditioning across plane-plane and curved analytic/NURBS sections.
- Resolved at split (D-034, D-052): CAD sections intersect directly against exact `fid_geo_nurbs::AnalyticSurface` (closed-form conics plus algebraic/parametric torus) and `fid_geo_nurbs::NurbsSurface` (Boehm Bézier pruning plus predictor-corrector Newton marching) using built L0 `GEO.CAD.TOPO.{MODEL,ADJ,PCURVE,TRIM}` and `GEO.NURBS.{ANALYTIC,EVAL,INVERT}`, avoiding `GEO.CAD.TESS` (whose `mesh_face` is partial and never guarantees chordal bounds or values of record).

## Children

| ID | Title | Satisfies | Covers |
|---|---|---|---|
| `KRN.CONS.DERIV.SECT.MODEL` | Section plane frame, branch types, canonical ordering and error helpers | REQ-KRN.CONS.DERIV.SECT-003, REQ-KRN.CONS.DERIV.SECT-004 | — |
| `KRN.CONS.DERIV.SECT.MESH` | Exact plane-mesh sectioning and deterministic polyline chaining | REQ-KRN.CONS.DERIV.SECT-001, REQ-KRN.CONS.DERIV.SECT-003, REQ-KRN.CONS.DERIV.SECT-004 | GOM.CON.10 |
| `KRN.CONS.DERIV.SECT.ANALYTIC` | Exact plane sections of analytic CAD faces with trimming and refinement | REQ-KRN.CONS.DERIV.SECT-002, REQ-KRN.CONS.DERIV.SECT-004 | GOM.CON.10 |
| `KRN.CONS.DERIV.SECT.NURBS` | Exact plane sections of freeform NURBS CAD faces with marching and trimming | REQ-KRN.CONS.DERIV.SECT-002, REQ-KRN.CONS.DERIV.SECT-004 | GOM.CON.10 |
| `KRN.CONS.DERIV.SECT.CMD` | Cross-face CAD stitching, cut-section command row, event payload and spec cards | REQ-KRN.CONS.DERIV.SECT-001, REQ-KRN.CONS.DERIV.SECT-002, REQ-KRN.CONS.DERIV.SECT-003, REQ-KRN.CONS.DERIV.SECT-004, REQ-KRN.CONS.DERIV.SECT-005 | GOM.CON.10 |
| `KRN.CONS.DERIV.SECT.BUS` | The section as a command of the project | REQ-KRN.CONS.DERIV.SECT-005 | — |
