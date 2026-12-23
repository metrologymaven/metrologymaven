---
id: VIZ.RENDER.SHADE.MESH
title: Mesh shading, display modes and triangle IDs
level: 4
parent: VIZ.RENDER.SHADE
kind: task
status: leaf
phase: P1a
size: M
owners: []
claimed_by:
built_in: [fid-render, fid-view-state]
built_pr: 932
satisfies: [REQ-VIZ.RENDER.SHADE-001, REQ-VIZ.RENDER.SHADE-006]
covers: []
depends_on: [VIZ.RENDER.SCENE.PROJ, VIZ.RENDER.FRAME.GRAPH, GEO.TYPES.MESH]
side_effect: R0
determinism: N
cli: []
mcp: []
journal: []
updated: 2026-11-22
---

# VIZ.RENDER.SHADE.MESH: Mesh shading, display modes and triangle IDs

## Purpose

Draw triangle meshes (scans, STL nominals, tessellations) with lit shading, feature edges and silhouettes, in shaded, shaded-with-edges, wireframe and hidden-line modes, writing render ID and primitive index for every triangle, and publishing displayed and total triangle counts.

## Scope

**In:** the opaque surface pass; four display modes; feature-edge extraction by dihedral angle (CPU, cached per mesh digest); silhouette pass; per-vertex colours from kernel-supplied bins; triangle counts.
**Out:** CAD faces, B-rep edges and assemblies (`VIZ.RENDER.SHADE.CAD`); transparency (`VIZ.RENDER.SHADE.OIT`); clipping (`VIZ.RENDER.SHADE.CLIPR`); mesh data (`GEO.TYPES.MESH`).

## Requirements

- **REQ-VIZ.RENDER.SHADE.MESH-001** The renderer shall draw meshes in shaded, shaded-with-edges, wireframe, hidden-line, studio MatCap, zebra/isophote reflection lines and screen-space curvature display modes, selectable per scene node.
- **REQ-VIZ.RENDER.SHADE.MESH-002** Every drawn triangle shall write its render ID and primitive index to the ID / Visibility Buffer in every display mode.
- **REQ-VIZ.RENDER.SHADE.MESH-003** Feature edges shall be extracted on the CPU at a dihedral threshold (default 30° [unverified]), cached by mesh digest, and rendered with analytical screen-space anti-aliasing.
- **REQ-VIZ.RENDER.SHADE.MESH-004** The renderer shall publish displayed and total triangle counts for every presented frame.
- **REQ-VIZ.RENDER.SHADE.MESH-005** While displaying a mesh of 10^7 triangles on the reference mid-range profile, the renderer shall sustain at least 30 fps through GPU-driven meshlet cluster LOD culling and indirect drawing on T0/T1 [unverified].
- **REQ-VIZ.RENDER.SHADE.MESH-006** When display-only deviation exaggeration (`1×` to `500×`) is enabled for a deviation-mapped mesh, the shader shall displace vertices along kernel-supplied normals for visual inspection only, emit an active-exaggeration HUD flag, and never alter CPU f64 pick resolution.
- **REQ-VIZ.RENDER.SHADE.MESH-007** When the back of a triangle is seen (the side from which its corners run with the clock), the renderer shall shade it like the front but duller, and shall draw none of the colours of a comparison on it but hatched grey, in both looks, also where the realistic look shows a band as metal.
- **REQ-VIZ.RENDER.SHADE.MESH-008** Where a picture of a comparison shows the back of a surface, its key shall say how a back is drawn, and where nothing of a back is seen it shall not. Where the key fits into the picture without that line and not with it, the answer of the command shall say it in place of the key. Of a flight around a large scan, where only some frames are looked at, evenly spread, it shall go by those, and also say so when a part has a border.
- **REQ-VIZ.RENDER.SHADE.MESH-009** Where an opaque mesh without a section cap is drawn in colours of a legend in the shaded or shaded-with-edges mode, the renderer shall draw a contour on its visible pixels wherever its surface ends before the background, or before a surface that lies at least 12 pixels deeper than the surfaces on both sides fall there anyway.
- **REQ-VIZ.RENDER.SHADE.MESH-010** The contour shall be 2 to 3 pixels wide at a picture height of 1080 and wider than the feature edges.
- **REQ-VIZ.RENDER.SHADE.MESH-011** Where a strip of surface, or a band of one colour along its end, is narrow, the contour shall take about a sixth of its breadth at most on each side, so that the colours stay visible; a colour with less than 0.12 in every linear channel tells no band from a dark outline.
- **REQ-VIZ.RENDER.SHADE.MESH-012** Where an opaque mesh is shown in the colours of its comparison with a nominal shape that was imported as a triangle mesh, and no part of either was selected for that comparison, the scene shall hold the lines at which a rounding of that shape, an arc of at least four steps of its triangles, begins or ends smoothly beside a flat that is at least as wide as one step, placed by the alignment of that comparison. In steps of at most 14 degrees it shall also hold those beside another arc that curves less than a fifth as much. Both hold where the last decimal of the coordinates turns a step by less than a thirtieth of its bend, which for three decimals of a millimetre and eight steps per quarter is a radius of about 2 mm.
- **REQ-VIZ.RENDER.SHADE.MESH-013** The scene shall hold no such line that is shorter than five steps of its rounding; and if more than a sixth of what is found lies in such short lines that lead nowhere, or the sharp edges of the shape meet everywhere, as in a measured one, then none at all.
- **REQ-VIZ.RENDER.SHADE.MESH-014** The renderer shall draw these lines paler and thinner than the feature edges, only where the surface of their body is seen within a distance along the view that the scene gives with them, and only where the nominal shape is turned to the viewer.

## Acceptance criteria

- **AC-1** Given fixture `fixtures/viz/golden-cube` and `fixtures/viz/mesh-bunny-like` (a 10^5-triangle synthetic mesh, seed 41), when rendered in each mode on the software adapter, then each image matches its golden within the tolerance mask.
- **AC-2** Given the ID buffer of the shaded cube, then pixels on each face hold one of that face's two primitive indices.
- **AC-3** Given the cube, then 12 feature edges are extracted at 30°.
- **AC-4** Given a 10^7-triangle synthetic mesh on reference hardware, then meshlet culling stats and frame time are reported against REQ-005 [unverified until measured].
- **AC-5** Given deviation exaggeration set to `100×`, then the HUD state reports `exaggerated = 100` and picking resolves to the undisplaced f64 surface.
- **AC-6** Given an open sheet, a ball with its triangles turned inwards and a ball cut open, in as many triangles as are drawn in clusters, when seen from behind or into, then each covers the pixels that its shape covers.
- **AC-7** Given a ball with its triangles turned inwards in each kind of paint, then its near side has no colour but grey where the paint is of a comparison, is duller than the front where it is of a material, and a second renderer draws the same; what is drawn to face the viewer (panels, lines, marks of machines) shows its front.
- **AC-8** Given a comparison of a scan of one side, when it is seen from below, then the picture has no colour of the key right of the key and the key names the back, in both looks; seen from above, it has the colours and the key does not name it. Given a back behind another surface or under the key, then it counts as seen only when that surface is cut away or seen through; given a front that reaches behind the eye, then no back is named; given a whole part that the near end of the view cuts open, or a small body turned inwards beside a large one, then it is.
- **AC-9** Given two bodies of one legend colour, one before the other, strips one and five pixels wide, and plates 9 and 15 pixels before another one, when rendered on the software adapter, then a contour separates the bodies and surrounds the plate at 15 pixels only, the strips and a rim of another colour two pixels wide keep their colour, and the images match their goldens, with perspective and without.
- **AC-10** Given a plane at a steep slope, a crease and a rough surface seen at a grazing angle, then the reference has a contour at their ends and none inside.
- **AC-11** Given a nominal flange with a rounding of 4 mm between two known rings, a scan of it and their comparison after a turn and a shift, then the scene holds lines on these two rings only, in the frame of the scan, and says that they are nominal; seen through, it holds none.
- **AC-12** Given cylinders, cones and balls in uneven steps, chamfers of two and three facets, surfaces that break off, a parabola and an ellipse, curves that swing to one side and the other, free forms on a grid, stretched balls, smooth curves with two to four decimals, and a flange and a wavy surface with noise from 3 micrometres up to the distance of their points, then no line is found.
- **AC-13** Given a flat or a wall between two roundings, then each of its ends has a line; given a line with a gap, then the rest of it and every other line stays; given a box with rounded edges and corners, alone or beside another shape, then each of its edges has its two lines.

## Design

- **Registry command(s):** none; display mode and exaggeration factor are display styles on the node.
- **Data structures:** `MeshDisplayMode { Shaded, ShadedEdges, Wireframe, HiddenLine, MatCap, Zebra, Curvature }`; `MeshletChunk` (64–128 tri clusters with bounding sphere, SSE); `EdgeCache` keyed by mesh digest (BTreeMap); `ShadeStats { tri_displayed, tri_total, meshlets_culled }`.
- **Algorithm:** partition large meshes into 64–128 tri meshlets; on T0/T1 run GPU compute frustum + Hi-Z occlusion culling (never by the side that a cluster faces: a scan of one side, triangles that are turned inwards and a part cut open are seen from behind) into `DrawIndexedIndirectArgs` (plus `compute64` software raster for sub-pixel meshlets on T0), writing into the Unified Visibility Buffer; evaluate PBR/MatCap/Zebra/Curvature shading once per visible pixel in linear `Rgba16Float`; draw feature edges as analytical SDF anti-aliased quad strips (`fwidth`-normalised); fall back to chunked indexed draw on T2 (`research/viz-ux-sota/GPU-ARCHITECTURE.md`).
- **Errors:** `MeshTooLarge` when exceeding chunked device limits.
- **Determinism:** N (GPU).
- **Performance budget:** REQ-005.
- **Crate:** `fid-render` (module `shade::mesh`).

## Test fixtures

`fixtures/viz/golden-cube`; `fixtures/viz/mesh-bunny-like` generated from seed 41 (no third-party scan data), CC0.

## Build prompt

> In crate `fid-render`, add module `shade::mesh`: an opaque surface pass feeding the Unified Visibility Buffer with shaded, shaded-with-edges, wireframe, hidden-line, MatCap, zebra/isophote and curvature display modes, plus display-only normal-displacement deviation exaggeration (`1×`–`500×`, flagging the HUD and never affecting CPU picking); every triangle writes render ID and primitive index to the `Rg32Uint` ID / Visibility target; partition large meshes into 64–128 tri meshlets with GPU frustum + Hi-Z culling, never by the side they face, and indirect draws on T0/T1 (chunked indexed fallback on T2); extract feature edges on CPU at a 30° dihedral threshold cached by mesh digest and render them with analytical SDF anti-aliasing; publish displayed/total triangle and culled meshlet counts per frame. Positions are f32 offsets from f64 chunk origins. Tests AC-1..AC-11 with `fixtures/viz/golden-cube` and generated `mesh-bunny-like` (seed 41). Rules: CONSTITUTION §8; C2; D-051.

## Open questions

- **Nominal lines.** A flat that is one piece beside an edge of many pieces (a T-junction) gets no line there: the neighbours do not share an edge. Lofts, variable roundings and meshes with fewer triangles than their CAD system gave were tried in a second implementation only, and no real export of a CAD system was.
- Meshlet DAG LOD and GPU-driven indirect culling are governed by D-051 (`research/viz-ux-sota/GPU-ARCHITECTURE.md`); P1a minimum may land chunked indexed draws first and add the meshlet cull pass behind the same `Pass` interface.

## Children

_Leaf: none._
