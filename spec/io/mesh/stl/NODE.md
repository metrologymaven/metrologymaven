---
id: IO.MESH.STL
title: STL reader and writer (ASCII and binary)
level: 3
parent: IO.MESH
kind: feature
status: leaf
phase: P1b
size: M
owners: []
claimed_by:
satisfies: [REQ-IO.MESH-001, REQ-IO.MESH-002, REQ-IO.MESH-007, REQ-IO.MESH-010]
covers: [GOM.IMP.01, GOM.EXP.01, PW.IMP.02, PW.EXP.01]
depends_on: [IO.MESH.MBLD, IO.REG.ENV, IO.REG.WRITE]
side_effect: W2
determinism: D0
cli: [fid import mesh-stl, fid export mesh-stl]
mcp: [import_mesh_stl, export_mesh_stl]
journal: [import.mesh_stl@1, export.mesh_stl@1]
built_in: [fid-io-mesh]
updated: 2026-11-22
---

# IO.MESH.STL: STL reader and writer

## Purpose

Imports ASCII and binary STL into GEO triangle meshes and exports meshes back to both encodings. STL is the most common scan-data hand-off, so the reader must be fast and must not be fooled by binary files whose header begins with `solid`.

## Scope

**In:**
- Encoding detection by size consistency (84 + 50·n bytes) before the `solid` keyword
- Binary STL (little-endian f32, attribute byte count kept but ignored) and ASCII STL (`facet normal`, `outer loop`, `vertex`, case-insensitive keywords)
- Header text and solid names as untrusted metadata
- Export to binary and ASCII STL with a precision report
- `import.mesh_stl@1` (W2) and `export.mesh_stl@1` (W1, `fs_effect: write_root`)

**Out:**
- Vertex welding with a tolerance (SCAN). STL has no shared vertices; the importer makes one vertex of corners with equal coordinates and moves nothing
- Units: STL declares none, so `unit` is required (`IO.REG.PROV`)

## Requirements

- **REQ-IO.MESH.STL-001** When an STL file is imported, the reader shall treat it as binary if its byte length equals 84 + 50·n for the triangle count n in bytes 80..84, and as ASCII otherwise, regardless of the leading `solid` keyword.
- **REQ-IO.MESH.STL-002** If a file is not size-consistent binary and does not parse as ASCII STL, then the import shall fail with `truncated_file` when its length is below 84 + 50·n for a plausible n, and `malformed` with a line number otherwise.
- **REQ-IO.MESH.STL-003** The reader shall store f32 coordinates widened exactly to f64 before unit conversion and shall record source precision `f32`.
- **REQ-IO.MESH.STL-004** When a mesh is exported, the writer shall produce binary STL by default and ASCII when `encoding=ascii`, and the export report shall include the f32 precision report.
- **REQ-IO.MESH.STL-005** The importer shall read a 10-million-triangle binary STL in under 5 s on the reference hardware [unverified until measured].
- **REQ-IO.MESH.STL-006** When every shell of an imported mesh is closed and the mesh as a whole encloses a negative volume, the reader shall turn all its triangles round, keep its vertices and their numbers, and warn `mesh_turned`; it shall turn nothing in any other case unless the caller sets `flip`.
- **REQ-IO.MESH.STL-007** If a shell that is closed, or whose gaps are at most 5 % of its area, faces inwards and does not lie as a whole in the material of another, then the import shall fail with `mesh_inside_out`, naming the shell, its place and its gaps, unless the role is `actual` or the caller sets `flip`, when it shall warn instead.
- **REQ-IO.MESH.STL-008** If it cannot be told which way a shell faces, then the reader shall warn `facing_not_checked`, unless the role is `actual` or the caller sets `flip`.
- **REQ-IO.MESH.STL-009** When the caller sets `flip`, the reader shall turn the whole mesh round if it is true and leave it as it is in the file if it is false, and the record shall keep the choice.
- **REQ-IO.MESH.STL-010** If a shell cannot be judged and the normals of more than 1 % of the triangles that have one point against the order of their corners, then the import shall fail with `normals_contradict`, unless the role is `actual` or the caller sets `flip`, when it shall warn instead.

## Acceptance criteria

- **AC-1** Given `fixtures/io/mesh/stl/cube_bin.stl` (12 triangles, binary) and `--unit mm`, when `fid import mesh-stl --json` runs, then the report shows 12 faces, 8 vertices, source precision `f32`, unit `mm`.
- **AC-2** Given `fixtures/io/mesh/stl/cube_bin_solid_header.stl` (binary with header `solid cube`), then the result equals AC-1.
- **AC-3** Given `fixtures/io/mesh/stl/cube_ascii.stl`, then 12 faces are imported with coordinates equal to AC-1's.
- **AC-4** (error path) Given `fixtures/io/mesh/stl/cube_bin_truncated.stl` (last 20 bytes removed), then the import fails `truncated_file` and journals nothing.
- **AC-5** (error path) Given `fixtures/io/mesh/stl/bad_vertex.stl` (ASCII with `vertex 1 2`), then it fails `malformed{line: 4}`.
- **AC-6** Given the mesh from AC-1, when exported to binary STL and re-imported, then all coordinates are bit-identical.
- **AC-7** Given a seeded 10^7-triangle binary STL generated at test time, when imported on reference hardware, then wall time < 5 s (benchmark, not a unit test gate until hardware is fixed).
- **AC-8** (replay) Given the journal of AC-1 and the same source file, when replayed exactly, then the outcome is `IDENTICAL`.
- **AC-9** Given a closed block written inside out and a scan whose top is 0.05 mm high, when the scan is compared with the imported block, then the top is at +0.05 mm, as with the block written the right way round, and the import warns `mesh_turned`. A point 0.05 mm inside the material over the edge between two triangles is at -0.05 mm with both.
- **AC-10** (error path) Given one open triangle whose normal points against the order of its corners, or a block inside out with one triangle missing, when it is imported without a role or as the nominal, then the import fails `normals_contradict` or `mesh_inside_out`; with the role `actual`, or with `flip` true or false, it succeeds.

## Design

- **Registry commands:** `import.mesh_stl@1` (W2; params: `source` handle, `unit`, `stage?`, `dry_run?`; result `ImportReport`), `export.mesh_stl@1` (W1, `fs_effect: write_root`; params: `mesh` ref, `target` handle, `encoding: binary|ascii`, `overwrite?`; result `ExportReport`). The leaf's `side_effect` names its strongest class (W2).
- **Data structures:** none new beyond `MeshBuilder` inputs.
- **Algorithm:** binary path reads 50-byte records in 64 KiB chunks; ASCII path is a line tokenizer with bounded line length (4 KiB). ASCII writer uses shortest round-trip f32 formatting.
- **Errors:** `truncated_file`, `malformed`, `unit_required`, `limit_exceeded`.
- **Determinism:** D0.
- **Performance budget:** REQ-005.
- **Crate:** `fid-io-mesh`.

## Test fixtures

Synthetic cubes and broken variants under `fixtures/io/mesh/stl/` (CC-BY-4.0, generated by script); a seeded large-STL generator for AC-7; public STL samples via the `IO.CORP` manifest.

## Build prompt

> In crate `fid-io-mesh`, implement STL import and export as two registry commands: `import.mesh_stl@1` (W2; CLI `fid import mesh-stl`, MCP `import_mesh_stl`) and `export.mesh_stl@1` (W1 with `fs_effect: write_root`; CLI `fid export mesh-stl`, MCP `export_mesh_stl`), built on the `fid-io-reg` command skeleton, limits, provenance (STL has no unit, so `unit` is required) and atomic writer. Detection: binary iff length == 84 + 50·n (n from bytes 80..84), else ASCII; never trust the `solid` keyword. Errors: `truncated_file`, `malformed{line}`. Feed `MeshBuilder` (no repair); widen f32 to f64 exactly and record source precision. Export binary by default or ASCII, with the f32 precision report. Performance target: 10^7 triangles < 5 s. CONSTITUTION §8: no panics, no unwrap, bounded parsing. Tests AC-1..AC-8 with fixtures under `fixtures/io/mesh/stl/`.

## Open questions

- Build: an STL cannot say its unit, and other programs take its numbers as millimetres. So an export without `unit` is written in millimetres, whatever unit the project is displayed in; the recorded options name the unit, and the report says it in one sentence (`notes`), for a chosen unit too. An entry from before this rule has no `unit` in its options: its file is in metres, and a replay writes metres again.
- Build: corners with equal coordinates (0 and -0 are equal, no tolerance, nothing moves) become one vertex, numbered by its first use, while the file is read. Holes, connected parts and edge normals need shared vertices, and the stored mesh is a third of the size. The effective options of the import say so (`equal_corners`: `joined`). The reader is version 1.1.0 since then. Version 1.0.0 had no such option and stored three vertices per face: a replay reads them so (`Reader::recorded_options`), and `staged::decode`, through which every command reads imported geometry, joins their corners in the same way. One number for corners at one place does not say that their triangles are neighbours: two bodies that touch along an edge or with a side have such corners too, and a comparison that takes them for one surface finds no value on either (as before this change; the repair is not part of this leaf). So the payload has its own magic (`FIDSTL02`), and `staged::decode_as_in_file` gives three vertices of its own to each triangle, as in the file.
- Build: an edge at which more than two triangles meet by place does not say which of them are neighbours. Then `staged::decode` takes the corners as they are in the file and makes surfaces of them (`fid_geo_dist::surface`): vertices at one place become one where that joins two loose edges, so bodies that touch along an edge or at a corner stay apart. Where they touch with a whole side it cannot be told; those edges stay loose, a comparison finds no value over them, and the import warns `bodies_touch`. A mesh of any format whose triangles share vertices keeps the numbers of its file, also where a seam splits its surface: comparisons join the pieces for the question of the side only (`GEO.DIST.SIGN`).
- Build: whether an imported mesh is inside out is looked at in every import, because the reader does not know the role. For 10 million triangles that share no corner by number this took 4.4 s in a release build on a shared cloud machine, on top of the reading that REQ-005 is about. The normals of PLY and OBJ files are not compared with the order of the corners.

## Children

_Leaf: none._
