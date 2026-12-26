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
- **REQ-KRN.CONS.DERIV.SECT.MESH-002** When adjacent triangles share a straddling edge, the cutter shall compute a single finite crossing in lexicographic coordinate order with no overshoot, bit-identical for either traversal and with plane residual `<= 1e-12 m` on meshes of scale up to `10 m`.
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
- **AC-7** Given a plane through zero with binary64 normal `(2^-540, 0, 1)` and edge from `(-2^-540, 0, 0)` to `(0, 0, 1)`, both traversal orders return the first point. The exact negative distance has magnitude `2^-1080` and the parameter rounds to zero. The midpoint would miss the plane by `0.5 m`.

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
    - Otherwise use the node key `Edge(lo, hi)` with endpoints A and B in lexicographic coordinate order. The fast non-FMA path may interpolate from the farther endpoint only if both rounded distances are finite with certified opposite signs and the denominator and result are in range. Check the resulting plane residual. For uncertain signs, zero or overflow in a rounded intermediate, or an uncertified residual, compute the exact dyadic distances and form `t = |da_exact| / (|da_exact| + |db_exact|)` with a common scale before rounding once to binary64. A straddling edge has a strictly positive exact denominator. Return A at rounded zero and B at rounded one. Otherwise use `B + (1 - t) * (A - B)` for `t <= 0.5` and `A + t * (B - A)` for larger values. Check finite component bounds and residual before emission. Return a typed numeric error if the bound cannot be met.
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
> 3. Use canonical coordinate order and the guarded farther-endpoint interpolation in Design. Preserve exact signs and ratios on the fallback path, including underflow to an endpoint. Check finiteness, segment bounds and the `1e-12 m` plane residual before caching the shared crossing.
> 4. Chain segments into maximal open and closed polylines in the lexicographic order of the node coordinates, at a junction with the sharpest turn toward the material as in Design, using `BTreeMap`/`BTreeSet` (zero `HashMap`/`HashSet`), join chains of triangles without shared vertices, canonicalize via `canonicalize_branches`, and return `Err(ConstructError::Undefined { reason: UndefinedReason::PlaneMissesSurface })` on empty intersection.
> 5. Add fixture generator + tests in `fixtures/cons/sect-mesh-v1` and `crates/fid-construct/tests/deriv_sect_mesh.rs` covering AC-1..AC-7 (oblique cube 6-gon area `1.3125e-2 m^2` & `v[0] = (0, 0.025, 0.1)`, stacked ring-on-plane mesh, degenerate `[i, i, j]` triangles, `0/0` / `nonzero/0` / same-sign `red::dot` straddling hex pairs, invariance under permuted vertex numbers and equal branches under permuted triangles, two boxes that share the vertices of a wall, miss/bad-input errors, cross-target bit identity).
> Constraints (KNP-1 & CONSTITUTION §8): zero FMA/`mul_add`, transcendentals via `fid_num::f`, zero `f64::min`/`max`, zero `HashMap`/`HashSet`, zero `unsafe`, zero I/O; deny `unwrap`/`expect`/`panic`/`todo`/`unimplemented`/`unreachable`. Verify `cargo test -p fid-construct`, `cargo clippy -p fid-construct -- -D warnings`, `cargo fmt --check`, `fid-knp1-lint`, and `python3 tools/scope.py check`. Acceptance: AC-1..AC-7 of spec node `KRN.CONS.DERIV.SECT.MESH`.

## Open questions

- AC-3 asked for equal bytes after permuting the triangles as well. The bytes hold the triangle numbers, which such a permutation changes, so the criterion now compares the branches.

## Children

_Leaf: none._
