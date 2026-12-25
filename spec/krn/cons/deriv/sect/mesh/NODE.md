---
id: KRN.CONS.DERIV.SECT.MESH
title: Exact plane-mesh sectioning and deterministic polyline chaining
level: 5
parent: KRN.CONS.DERIV.SECT
kind: task
status: leaf
phase: P1b
size: M
owners: []
claimed_by:
satisfies: [REQ-KRN.CONS.DERIV.SECT-001, REQ-KRN.CONS.DERIV.SECT-003, REQ-KRN.CONS.DERIV.SECT-004]
covers: [GOM.CON.10]
depends_on: [KRN.CONS.DERIV.SECT.MODEL, KRN.NUM.PRED.ORIENT, GEO.TYPES.MESH]
uses_artifacts: []
side_effect: R1
determinism: D0
cli: []
mcp: []
journal: []
updated: 2026-12-25
---

# KRN.CONS.DERIV.SECT.MESH: Exact plane-mesh sectioning and deterministic polyline chaining

## Purpose

Computes the exact piecewise-linear intersection between a cutting `SectionPlane` and an indexed triangle mesh (`&fid_geo_types::Mesh` or plain-data `&MeshView<'_>`), handling vertices and edges lying in the cutting plane by a documented symbolic perturbation rule powered by `fid_num::pred::plane_side`, chaining segments deterministically without hash maps, and returning canonicalized open and closed branches.

## Scope

**In:**
- `fid_construct::deriv_sect::cut_mesh(&fid_geo_types::Mesh, &SectionPlane, &SectionParams) -> Result<SectionResult, ConstructError>` and slice helper `cut_mesh_view(&MeshView<'_>, &SectionPlane, &SectionParams) -> Result<SectionResult, ConstructError>`
- Exact vertex-side classification via `fid_num::pred::plane_side(plane.origin(), plane.normal(), v)` with symbolic perturbation (`Sign::Pos | Sign::Zero => +1`, `Sign::Neg => -1`)
- Canonical sorted-vertex-pair edge keys `(min(i, j), max(i, j))` and farther-endpoint non-FMA edge-plane crossing interpolation so adjacent triangles produce bit-identical shared vertices
- Deterministic `BTreeMap` / coordinate-ordered segment chaining into maximal open and closed polylines (zero `HashMap`/`HashSet`), followed by `KRN.CONS.DERIV.SECT.MODEL::canonicalize_branches`
- Empty intersection returning `ConstructError::Undefined { reason: UndefinedReason::PlaneMissesSurface }`

**Out:**
- Shared plane frame, branch types and canonicalizer (`KRN.CONS.DERIV.SECT.MODEL`)
- Analytic CAD face sectioning (`KRN.CONS.DERIV.SECT.ANALYTIC`)
- NURBS CAD face sectioning (`KRN.CONS.DERIV.SECT.NURBS`)
- Command registration, journal events and spec cards (`KRN.CONS.DERIV.SECT.CMD`)
- Measured-mesh vs nominal comparison (`SCAN.SECT.CUT`, `SCAN.SECT.WHISK`)

## Requirements

- **REQ-KRN.CONS.DERIV.SECT.MESH-001** Every mesh vertex shall be classified against the cutting plane using exact `fid_num::pred::plane_side` under the symbolic rule mapping `Sign::Pos` and `Sign::Zero` to the positive side (`+1`) and `Sign::Neg` to the negative side (`-1`), dropping any self-loop segment with `k_a == k_b` (including `(-, -, 0)` triangles and degenerate `[i, i, j]` triangles) and emitting `(-, 0, 0)` in-plane edges once without duplicating or breaking any branch across coplanar faces.
- **REQ-KRN.CONS.DERIV.SECT.MESH-002** Every crossing point on a straddling mesh edge `(i, j)` shall be computed once from its two end points in the lexicographic order of their coordinates (never of their vertex numbers) using the farther-endpoint non-FMA interpolation rule (returning the exact endpoint when its signed distance is zero, and falling back to exact signed-distance ratio `|da_exact| / (|da_exact| + |db_exact|)` clamped into `[0.0, 1.0]` with `0.5` fallback if underflowed whenever rounded `da * db >= 0.0`), so shared edges produce bit-identical finite on-edge vertices with zero `NaN`/`±Inf`/overshoot and plane residual `<= 1e-12 m` for meshes up to `10 m` scale.
- **REQ-KRN.CONS.DERIV.SECT.MESH-003** Extracted edge segments shall be chained into maximal open and closed polylines started in the lexicographic order of the coordinates of their nodes and continued at a junction by the sharpest turn toward the material, with `BTreeMap` adjacency (zero `HashMap`/`HashSet`) and no influence of the vertex numbers, then oriented and ordered via `KRN.CONS.DERIV.SECT.MODEL::canonicalize_branches`.
- **REQ-KRN.CONS.DERIV.SECT.MESH-004** If the mesh has zero triangles or no triangle produces a non-degenerate intersection segment, then `cut_mesh` and `cut_mesh_view` shall return `Err(ConstructError::Undefined { reason: UndefinedReason::PlaneMissesSurface })`.
- **REQ-KRN.CONS.DERIV.SECT.MESH-005** If any mesh vertex is non-finite or any `u64` triangle index fails checked `usize::try_from` conversion or exceeds `vertices.len()` (including on 32-bit `wasm32`), then the function shall return a typed `ConstructError::Num` or `ConstructError::InvalidParams` error without panicking.

## Acceptance criteria

- **AC-1** Given fixture `fixtures/cons/sect-mesh-v1` oblique cube `[0, 0.1]^3 m` cut by plane through `(0.05, 0.05, 0.05)` with normal `(1/3, 2/3, 2/3)`, when `cut_mesh` runs, then it returns 1 closed branch with 6 vertices, exact CCW 2D area `1.3125e-2 m^2` within `1e-14 m^2`, canonical first vertex `(0.0, 0.025, 0.1)` within `1e-15 m`, and maximum vertex-on-plane residual `<= 1e-12 m` (70-digit reference verified `6.939e-18 m`).
- **AC-2** Given fixture `fixtures/cons/sect-mesh-v1` stacked cylinder/box mesh containing an entire horizontal ring of vertices lying exactly on the cutting plane (`d == 0`), degenerate `[i, i, j]` triangles, and near-plane straddling edges under `n = (0x3fd11acee560242a, 0x3fe11acee560242a, 0x3fe9a8365810363f)`, `o = (1.0, 1.0, 1.0)` where `fid_num::red::dot` rounds straddling exact-`plane_side` vertices to `0/0` (`v_lo = (0x4000000000000003, 0x4008000000000000, 0xbfe5555555555557)`, `v_hi = (0x4000000000000003, 0x4008000000000000, 0xbfe555555555555a)`), `nonzero/0` (`v_lo = (0x4000000000000002, 0x4008000000000000, 0xbfe5555555555557)`, `v_hi = (0x4000000000000002, 0x4008000000000000, 0xbfe5555555555559)`), or same-sign (`v_hi = (0x4000000000000002, 0x4008000000000000, 0xbfe555555555555b)`), when `cut_mesh` runs, then every output is a finite watertight polyline with zero `NaN`/`±Inf`, zero out-of-edge vertices, zero self-loops, zero duplicate vertices and zero gaps, matching the symbolic `Zero -> Pos` rule of `SCAN.SECT.CUT`.
- **AC-3** Given an open cylinder mesh (missing end caps) cut longitudinally into two open branches and a multi-component mesh (two concentric boxes) cut into two closed branches, when `cut_mesh` runs, then closed branches appear before open branches, closed loops are CCW about `plane.normal()`, and permuting the vertex numbering yields bit-identical `SectionResult::canonical_bytes()` and SHA-256 digest; permuting the triangle order yields the same branches bit for bit, whose `source_ids` name the moved triangles; two boxes that share the vertices of a common wall give two closed branches, each with the area of one box, for every one of 100 seeded renumberings of the vertices and in every one of 100 seeded orientations of plane and boxes together; and the cube of AC-1 with one flipped triangle still gives one closed branch.
- **AC-4** (error path) Given a plane `1 mm` outside the cube bounding box or tangent to a top face whose triangles all classify as `>= 0` (no negative vertices), when `cut_mesh` runs, then it returns `Err(ConstructError::Undefined { reason: UndefinedReason::PlaneMissesSurface })`; given a `MeshView` with NaN vertex or out-of-range index, it returns `Err(ConstructError::Num(..))` or `Err(ConstructError::InvalidParams { .. })`.
- **AC-5** Given the full `fixtures/cons/sect-mesh-v1` suite run on x86-64, ARM64 and `wasm32-wasip1`, then output digests are bit-identical and `fid-knp1-lint` reports zero findings.
- **AC-6** Given the cube of AC-1 as triangles that share no vertex (as an STL file gives them), when `cut_mesh` runs, then it returns 1 closed branch with the vertices of AC-1.

## Design

- **Registry command(s):** none; library module `fid_construct::deriv_sect::mesh` (called by `KRN.CONS.DERIV.SECT.CMD` for `construct.cut_section.mesh@1.0.0`).
- **Data structures:**
  - Consumes `&fid_geo_types::Mesh` (via live `vertex_count()`, `vertex(i)`, `triangle_count()`, `triangles()` accessors from `GEO.TYPES.MESH`) and `&MeshView<'_>` from `KRN.CONS.DERIV.SECT.MODEL`.
  - Internal `EdgeKey(u64, u64)` with `EdgeKey::new(a, b) = if a <= b { (a, b) } else { (b, a) }` (for on-plane vertices `v`, key `(v, v)` represents the exact vertex node so adjacent triangles sharing an on-plane vertex connect identically).
- **Algorithm:**
  - Validate finite vertices and index bounds using checked `usize::try_from` (never `as usize`, ensuring safe `wasm32` indexing; out-of-range indices return `ConstructError::InvalidParams { field: "triangles" }`). Allocate scratch vectors via fallible `Vec::try_reserve_exact`. Compute per-vertex exact side via `fid_num::pred::plane_side(plane.origin(), plane.normal(), v)` and store the raw `Sign` so exact `Sign::Zero` vertices classify as non-negative (`Pos | Zero`) while returning the exact vertex coordinate without interpolation.
  - For each triangle `[i0, i1, i2]` in index order: classify its three vertices into `Neg` vs `NonNeg` (`Pos | Zero`). Skip triangles with all `Neg` or all `NonNeg`.
  - For a straddling triangle (1 `Neg` + 2 `NonNeg`, or 2 `Neg` + 1 `NonNeg`): identify the two edges connecting `Neg` to `NonNeg`. For each crossing edge `(a, b)`, named `(lo, hi)` by its vertex numbers and computed from `v_lo`, `v_hi` in the lexicographic order of the coordinates (so that a tie `|da| == |db|` does not depend on the numbering):
    - If one endpoint has exact `Sign::Zero`, its node key is `Vertex(v_zero)` and crossing point is exact `verts[idx_zero]` (indexed via checked `usize::try_from`).
    - Otherwise its node key is `Edge(lo, hi)` and crossing point uses the guarded non-FMA farther-endpoint rule: compute `da = dot(n, v_lo - origin)` and `db = dot(n, v_hi - origin)` (via `fid_num::red::dot`). When `da.is_finite() && db.is_finite() && da * db < 0.0`, interpolate from the farther endpoint (`if da.abs() >= db.abs() { v_lo + (da / (da - db)) * (v_hi - v_lo) } else { v_hi + (db / (db - da)) * (v_lo - v_hi) }`). Otherwise (`!(da * db < 0.0)`, which occurs when `red::dot` rounds straddling exact-`plane_side` vertices to `0/0`, `nonzero/0`, or same sign), compute exact signed distances (`da_exact`, `db_exact` via exact expansion / sign-magnitude dyadic dot product) and evaluate `t = |da_exact| / (|da_exact| + |db_exact|)` clamped into `[0.0, 1.0]` (`0.5` if underflowed), interpolating from the farther endpoint (`t <= 0.5` -> `v_hi + (1.0 - t) * (v_lo - v_hi)` else `v_lo + t * (v_hi - v_lo)`) so every crossing vertex is guaranteed finite and strictly on the edge segment.
    - If `k_a == k_b` (dropping ANY self-loop segment, covering both `(-, -, 0)` `(Vertex, Vertex)` and degenerate `[i, i, j]` triangles emitting `(Edge(i, j), Edge(i, j))`), drop the zero-length segment.
  - Keep one segment per pair of on-plane vertices, and otherwise one per ordered pair of nodes, directed by the winding of the triangle (`BTreeMap`; the lowest triangle wins). Triangles stored twice then count once, while the two opposite walls of touching bodies that share vertices both stay, so each body keeps a closed outline. Limit: if such a wall has all its cut vertices exactly in the plane, the two sides are one pair of on-plane vertices and stay one segment.
  - Join open chains that end at edges with identical coordinates, so that triangles without shared vertices (STL) give connected branches.
  - Chain open branches first from degree-1 (or odd-degree / branch-junction) nodes, then the closed loops, always from the first unused node in the lexicographic order of the node coordinates (equal ones by `NodeKey`). Follow a segment along its direction as a preference only: if no unused segment leaves a node along its direction, take one against it, so that a flipped triangle does not break an outline. Where more than two segments meet, take the unused one that turns most sharply toward the material side (to the left about `plane.normal()` if the segments run with the material on their left), with the way straight back last and equal turns by the order of the nodes (so also the first step of a chain that starts at a junction); the turn is compared by exact signs of products of the segment directions, without an angle function. An order by coordinates alone does not separate touching bodies in every orientation. Whenever a chain returns to one of its nodes, split the loop off as a branch of its own, so that no branch passes a node twice. Record per-segment triangle index provenance (`source_ids`) and project each vertex into `(u, v)` via `plane.project_to_2d`.
  - If no branches remain, return `plane_misses_surface()`; otherwise run `canonicalize_branches` and return `SectionResult`.
- **Errors:** `ConstructError::Undefined { reason: UndefinedReason::PlaneMissesSurface }`, `ConstructError::InvalidParams`, `ConstructError::Num`.
- **Determinism:** D0; exact `fid_num::pred::plane_side`, guarded non-FMA interpolation, sorted `BTreeMap`/`BTreeSet` chaining, canonical branch order.
- **Performance budget:** 200 000-triangle mesh section in < 40 ms on reference hardware [unverified until measured].
- **Crate:** `fid-construct` (adds L0 kernel-layer dependency `fid-geo-types` in `crates/fid-construct/Cargo.toml`, module `deriv_sect::mesh`).

## Test fixtures

`fixtures/cons/sect-mesh-v1`: committed Python-generated reference TSV/JSON with 70-digit `Decimal` expectations for the oblique `[0, 0.1]^3 m` cube (6-gon area `1.3125e-2 m^2`, `v[0] = (0, 0.025, 0.1)`), stacked ring-on-plane mesh, degenerate `[i, i, j]` triangles, near-plane `red::dot` `0/0` / `nonzero/0` / same-sign straddling hex pairs, open/multi-branch meshes and disjoint/tangent miss cases, CC-BY-4.0.

## Build prompt

> In crate `fid-construct` (`crates/fid-construct/Cargo.toml` adding L0 `fid-geo-types`, `src/deriv_sect/mesh.rs`, re-exported from `src/deriv_sect/mod.rs`; pure Rust, `edition = "2021"`, `rust-version = "1.89"`, layer `"kernel"`, `#![forbid(unsafe_code)]`, `[lints] workspace = true`), implement exact plane-mesh sectioning on top of `KRN.CONS.DERIV.SECT.MODEL`, `KRN.NUM.PRED.ORIENT` and `GEO.TYPES.MESH`:
> 1. Expose `pub fn cut_mesh(mesh: &fid_geo_types::Mesh, plane: &SectionPlane, params: &SectionParams) -> Result<SectionResult, ConstructError>` and `pub fn cut_mesh_view(view: &MeshView<'_>, plane: &SectionPlane, params: &SectionParams) -> Result<SectionResult, ConstructError>` using checked `usize::try_from` (never `as usize`) for `u64` triangle indices on `wasm32` and fallible `Vec::try_reserve_exact`.
> 2. Classify vertices with `fid_num::pred::plane_side` under the symbolic rule `Sign::Pos | Sign::Zero => +1`, `Sign::Neg => -1`; keep exact `Sign::Zero` vertices without interpolation, drop ANY `k_a == k_b` self-loop (covering `(-, -, 0)` and degenerate `[i, i, j]` triangles), and emit `(-, 0, 0)` in-plane edges once without duplication or gaps.
> 3. Compute crossing points on the end points in the lexicographic order of their coordinates with the guarded non-FMA farther-endpoint rule: when `da.is_finite() && db.is_finite() && da * db < 0.0`, interpolate from the farther endpoint; otherwise (`!(da * db < 0.0)`), evaluate exact signed distances and clamp `t = |da_exact| / (|da_exact| + |db_exact|)` into `[0.0, 1.0]` (`0.5` if underflowed) so shared edges are bit-identical, finite, on-edge, and within `<= 1e-12 m` of the cutting plane.
> 4. Chain segments into maximal open and closed polylines in the lexicographic order of the node coordinates, at a junction with the sharpest turn toward the material as in Design, using `BTreeMap`/`BTreeSet` (zero `HashMap`/`HashSet`), join chains of triangles without shared vertices, canonicalize via `canonicalize_branches`, and return `Err(ConstructError::Undefined { reason: UndefinedReason::PlaneMissesSurface })` on empty intersection.
> 5. Add fixture generator + tests in `fixtures/cons/sect-mesh-v1` and `crates/fid-construct/tests/deriv_sect_mesh.rs` covering AC-1..AC-6 (oblique cube 6-gon area `1.3125e-2 m^2` & `v[0] = (0, 0.025, 0.1)`, stacked ring-on-plane mesh, degenerate `[i, i, j]` triangles, `0/0` / `nonzero/0` / same-sign `red::dot` straddling hex pairs, invariance under permuted vertex numbers and equal branches under permuted triangles, two boxes that share the vertices of a wall, miss/bad-input errors, cross-target bit identity).
> Constraints (KNP-1 & CONSTITUTION §8): zero FMA/`mul_add`, transcendentals via `fid_num::f`, zero `f64::min`/`max`, zero `HashMap`/`HashSet`, zero `unsafe`, zero I/O; deny `unwrap`/`expect`/`panic`/`todo`/`unimplemented`/`unreachable`. Verify `cargo test -p fid-construct`, `cargo clippy -p fid-construct -- -D warnings`, `cargo fmt --check`, `fid-knp1-lint`, and `python3 tools/scope.py check`. Acceptance: AC-1..AC-6 of spec node `KRN.CONS.DERIV.SECT.MESH`.

## Open questions

- AC-3 asked for equal bytes after permuting the triangles as well. The bytes hold the triangle numbers, which such a permutation changes, so the criterion now compares the branches.

## Children

_Leaf: none._
