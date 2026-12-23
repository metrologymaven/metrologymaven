---
id: IO.MESH.PLY
title: PLY reader and writer (ASCII and binary, meshes and point sets)
level: 3
parent: IO.MESH
kind: feature
status: leaf
phase: P1b
size: M
owners: []
claimed_by:
satisfies: [REQ-IO.MESH-003, REQ-IO.MESH-007, REQ-IO.MESH-008]
covers: [GOM.IMP.02, GOM.EXP.01, PW.IMP.02, PW.EXP.01]
depends_on: [IO.MESH.MBLD, IO.REG.ENV, IO.REG.WRITE]
side_effect: W2
determinism: D0
cli: [fid import mesh-ply, fid export mesh-ply]
mcp: [import_mesh_ply, export_mesh_ply]
journal: [import.mesh_ply@1, export.mesh_ply@1]
built_in: [fid-io-mesh]
updated: 2026-12-12
---

# IO.MESH.PLY: PLY reader and writer

## Purpose

Imports PLY files in all three encodings (ASCII, binary little-endian, binary big-endian) into GEO meshes, or into point sets when the file has no faces, keeping every vertex property with its declared type. Exports meshes and point sets to PLY, with double precision preserved bit for bit.

## Scope

**In:**
- Header parsing: `format`, `element`, `property` (scalar and `list`), `comment`, `obj_info`
- All PLY scalar types (`char`…`double` and their `int8`…`float64` aliases)
- Vertex properties: x, y, z, normals (as directions, see the open questions), colour, custom scalars; face lists triangulated by fan when n > 3 (counted in the report)
- Vertex-only files as point sets
- Export of meshes and point sets, ASCII or binary little-endian, with chosen property set and precision
- `import.mesh_ply@1` (W2), `export.mesh_ply@1` (W1 write_root)

**Out:**
- PLY elements other than `vertex` and `face` (reported as dropped with counts)
- Units: PLY declares none, so `unit` is required

## Requirements

- **REQ-IO.MESH.PLY-001** The reader shall accept ASCII, binary little-endian and binary big-endian PLY and shall keep every vertex property with its declared type.
- **REQ-IO.MESH.PLY-002** Double-precision coordinates shall be imported without loss, and float coordinates shall be widened exactly with source precision `f32` recorded.
- **REQ-IO.MESH.PLY-003** When a PLY file has no `face` element or zero faces, the reader shall create a point set instead of a mesh.
- **REQ-IO.MESH.PLY-004** If the header declares more elements than the body holds, then the import shall fail with `truncated_file`.
- **REQ-IO.MESH.PLY-005** When a mesh or point set with f64 coordinates is exported to binary PLY with `precision=double` and re-imported, the coordinates shall be bit-identical.
- **REQ-IO.MESH.PLY-006** Elements other than `vertex` and `face` shall be skipped and listed in the import report with their counts.
- **REQ-IO.MESH.PLY-007** When every shell of an imported mesh is closed and the mesh as a whole encloses a negative volume, the reader shall turn all its triangles round, keep its vertices and their numbers, and warn `mesh_turned`; it shall turn nothing in any other case unless the caller sets `flip`.
- **REQ-IO.MESH.PLY-008** If a shell that is closed, or whose gaps are at most 5 % of its area, faces inwards and does not lie as a whole in the material of another, then the import shall fail with `mesh_inside_out`, naming the shell, its place and its gaps, unless the role is `actual` or the caller sets `flip`, when it shall warn instead.
- **REQ-IO.MESH.PLY-009** If it cannot be told which way a shell faces, then the reader shall warn `facing_not_checked`, unless the role is `actual` or the caller sets `flip`.
- **REQ-IO.MESH.PLY-010** When the caller sets `flip`, the reader shall turn the whole mesh round if it is true and leave it as it is in the file if it is false, and the record shall keep the choice.

## Acceptance criteria

- **AC-1** Given `fixtures/io/mesh/ply/cube_ascii.ply`, `cube_bin_le.ply`, `cube_bin_be.ply` (same cube, 8 vertices, 6 quads, float), when each is imported with `--unit mm`, then each yields 8 vertices, 12 triangles, report `triangulated_faces: 6`, identical coordinates.
- **AC-2** Given `fixtures/io/mesh/ply/points_double_custom.ply` (1,000 vertices, double xyz, `float quality`, `uchar red/green/blue`, no faces), then a point set is created with attributes `quality` (f32) and colour (u8×3), and coordinates equal the file's doubles bit for bit.
- **AC-3** Given AC-2's point set exported with `precision=double` and re-imported, then coordinates and attributes are bit-identical.
- **AC-4** (error path) Given `fixtures/io/mesh/ply/truncated.ply` (header says 8 vertices, body has 5), then the import fails `truncated_file`.
- **AC-5** Given `fixtures/io/mesh/ply/with_edges.ply` (extra `edge` element), then import succeeds and the report lists `dropped: edge × 12`.
- **AC-6** (error path) Given a header with `element vertex 99999999999`, then the import fails `limit_exceeded` before allocating.
- **AC-7** (replay) Given the journal of AC-2, when replayed exactly, then `IDENTICAL`.
- **AC-8** Given a closed block written inside out and a scan whose top is 0.05 mm high, when the scan is compared with the imported block, then the top is at +0.05 mm, as with the block written the right way round, and the import warns `mesh_turned`. A point 0.05 mm inside the material over the edge between two triangles is at -0.05 mm with both.

## Design

- **Registry commands:** `import.mesh_ply@1` (W2; `source`, `unit`, `stage?`, `dry_run?`), `export.mesh_ply@1` (W1 write_root; `entity` ref, `target`, `encoding: ascii|binary_le`, `precision: float|double`, `properties[]`, `overwrite?`). Strongest class W2 named in frontmatter.
- **Data structures:** `PlyHeader { format, elements: Vec<ElementDecl> }`.
- **Algorithm:** header bounded to 64 KiB and 256 properties; element counts charged to the budget before allocation; fan triangulation `(0,i,i+1)`.
- **Errors:** `truncated_file`, `malformed`, `limit_exceeded`, `unit_required`.
- **Determinism:** D0.
- **Performance budget:** 10^7 binary vertices in < 2 s [unverified until measured].
- **Crate:** `fid-io-mesh`.
- **As built (#768):** REQ-IO.MESH.PLY-001 (keep every vertex property with its declared type) and AC-2 hold for the `read_ply_bytes` API only, and for scalar vertex properties (a `list` property on `vertex` is read and skipped). The staged import `import.mesh_ply@1` carries coordinates and faces only; every other vertex property, and every face property besides the index list, is listed as a dropped item in the import report (kind `ply.vertex_property` or `ply.face_property`, reason `property_not_staged`, detail `name:type`). Carrying attributes through staging is follow-up work [not built].
- **As built (#768), validation:** a repeated property name within one element, extra tokens on an ASCII element line, and anything after the last element (other than whitespace in ASCII) fail `malformed`. Before memory is reserved for the declared counts, the body must be able to hold them at their smallest encoding (binary: scalars at their width, lists empty; ASCII: two bytes per element), else `truncated_file`. Source precision is `f32` only when x, y and z are all `float`; otherwise `f64`.

## Test fixtures

Script-generated PLY files under `fixtures/io/mesh/ply/` (CC-BY-4.0); public samples (e.g. Stanford scan repository [unverified: licence]) via the `IO.CORP` manifest.

## Build prompt

> In crate `fid-io-mesh`, implement PLY import/export: `import.mesh_ply@1` (W2; CLI `fid import mesh-ply`; MCP `import_mesh_ply`) and `export.mesh_ply@1` (W1, `fs_effect: write_root`; CLI `fid export mesh-ply`; MCP `export_mesh_ply`) on the `fid-io-reg` skeleton. Read ASCII, binary LE and BE; all scalar types and aliases; keep every vertex property with its type; doubles lossless, floats widened exactly with source precision recorded; no faces → point set; fan-triangulate polygons and count them; skip other elements and report counts; header element counts are charged to the budget before allocation (`limit_exceeded`); short body → `truncated_file`. Export ASCII or binary LE with `precision` float or double; double round-trip is bit-identical. Feed `MeshBuilder`; unit is required. CONSTITUTION §8: no panics, no unwrap. Tests AC-1..AC-7.

## Open questions

- Build: a PLY cannot say its unit, and other programs take its numbers as millimetres. So an export without `unit` is written in millimetres, whatever unit the project is displayed in; the recorded options name the unit, and the report says it in one sentence (`notes`), for a chosen unit too. An entry from before this rule has no `unit` in its options: its file is in metres, and a replay writes metres again.
- Build: a normal is a direction. The file may have it with six digits, as 32-bit numbers or with any length; one that has not length one within 1e-9 is divided by its length, one that has is kept to the bit. A normal of length zero, or with a NaN or an infinity, has no direction, and then the whole mesh or cloud has no normals, because GEO.TYPES allows none that is missing. The coordinates are read all the same. This is what `read_ply_bytes` returns; the import stores coordinates and faces only and lists the normals as dropped, whatever their length.

## Children

_Leaf: none._
