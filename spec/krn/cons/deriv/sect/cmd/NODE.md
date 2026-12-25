---
id: KRN.CONS.DERIV.SECT.CMD
title: Cross-face CAD stitching, cut-section command, journal event and spec cards
level: 5
parent: KRN.CONS.DERIV.SECT
kind: feature
status: leaf
phase: P1b
size: M
owners: []
claimed_by:
satisfies: [REQ-KRN.CONS.DERIV.SECT-001, REQ-KRN.CONS.DERIV.SECT-002, REQ-KRN.CONS.DERIV.SECT-003, REQ-KRN.CONS.DERIV.SECT-004, REQ-KRN.CONS.DERIV.SECT-005]
covers: [GOM.CON.10]
depends_on: [KRN.CONS.DECL, KRN.CONS.DERIV.SECT.MODEL, KRN.CONS.DERIV.SECT.MESH, KRN.CONS.DERIV.SECT.ANALYTIC, KRN.CONS.DERIV.SECT.NURBS, GEO.CAD.TOPO.ADJ, KRN.MAN.CARD, KRN.CONS.OPS.CMD]
uses_artifacts: []
side_effect: W2
determinism: D0
cli: [fid construct cut-section]
mcp: [construct_cut_section]
journal: [construct.cut_section@1]
updated: 2026-12-25
---

# KRN.CONS.DERIV.SECT.CMD: Cross-face CAD stitching, cut-section command, journal event and spec cards

## Purpose

Assembles complete body-level CAD and mesh section constructions in `fid-construct`: stitches per-face `FaceSegment`s across shared B-rep edges via `fid_geo_cad::Adjacency`, applies body-level canonical branch ordering and CCW orientation, implements the pure recomputable `construct.cut_section.mesh@1.0.0` and `construct.cut_section.cad@1.0.0` construction entrypoints with `DependencyDecl` and `ConstructEvent` payloads, publishes the `construct.cut_section@1` `CommandRow` data row, and ships the `KRN.MAN.CARD` TOML spec cards.

## Scope

**In:**
- Cross-face CAD segment stitching (`fid_construct::deriv_sect::cut_cad_body`) joining `FaceSegment`s emitted by `ANALYTIC` and `NURBS` across shared B-rep edges using `fid_geo_cad::Adjacency::build(&body)` (matching `(EdgeIx, t)` first, then deterministic distance tie-break within `params.distance_threshold()`, zero `HashMap`/`HashSet`), followed by body-level `canonicalize_branches`
- Pure recomputable construction entrypoints for `construct.cut_section.cad@1.0.0` and `construct.cut_section.mesh@1.0.0` declaring `fid_construct::contract::DependencyDecl` (`ElementRef`s for surface and cutting plane plus `ConstructParams::digest()`), producing `SectionResult` and one `fid_construct::contract::ConstructEvent` for `construct.cut_section@1` (algorithm ID, input element IDs, parameter digest, output digest)
- Repeat and replace-then-evaluate purity and recompute-equivalence verification matching `fid_construct::contract::harness` semantics
- Registry command data row `fid_construct::deriv_sect::command_rows() -> Result<Vec<CommandRow>, RowError>` for `construct.cut_section@1` (`W2`, dry-run `R1`, `D0`, algorithms `["construct.cut_section.cad@1.0.0", "construct.cut_section.mesh@1.0.0"]` sorted ascending) validated against `schemas/construct/command-row-1.schema.json`
- Two `KRN.MAN.CARD` TOML spec cards in `crates/fid-construct/cards/`: `construct.cut_section.cad@1.0.0.toml` and `construct.cut_section.mesh@1.0.0.toml` (including `input_arity = "2"` per D-046)
- The engine handler of `construct.cut_section@1` in `fid-construct-cmd` (module `section`), as for `elem_prim` and `elem_shape`: it resolves the inputs, dry-runs, commits the section and hands the one event to the bus

**Out:**
- Shared plane frame, branch types and canonicalizer (`KRN.CONS.DERIV.SECT.MODEL`)
- Mesh plane-triangle cutting (`KRN.CONS.DERIV.SECT.MESH`)
- Single-face analytic cutting (`KRN.CONS.DERIV.SECT.ANALYTIC`)
- Single-face NURBS cutting (`KRN.CONS.DERIV.SECT.NURBS`)
- Actual-vs-nominal section comparison and whiskers (`SCAN.SECT.CUT`, `SCAN.SECT.WHISK`)
- The project store and the bus themselves; `fid-construct` stays pure and declares only the `CommandRow` data row

## Requirements

- **REQ-KRN.CONS.DERIV.SECT.CMD-001** `cut_cad_body(body, face_filter, plane, params)` shall derive pcurves once via `fid_geo_cad::derive_pcurves(body, fid_geo_cad::DEFAULT_TOL_M)` (`1e-8 m`, never `params.distance_threshold()`), validate `face_filter` (returning `PlaneMissesSurface` for `Some(&[])`, `InvalidParams { field: "face_filter" }` for any out-of-range `FaceIx`, and deduplicating duplicates in ascending order via `BTreeSet`), evaluate every selected face in ascending `TopologyId` order (resolving `Adjacency::faces_of_body() -> Vec<TopologyId>` via `body.lookup(&topo_id)`), stitch adjacent `FaceSegment`s across shared edges via `Adjacency::faces_of_edge(body.edge(edge_ix)?.id())` (matching `(EdgeIx, t)` first, then deterministic distance tie-break within `params.distance_threshold()`), and run `canonicalize_branches` to produce ordered closed and open branches.
- **REQ-KRN.CONS.DERIV.SECT.CMD-002** If no face in the CAD body or no triangle in the mesh intersects the cutting plane, then both `construct.cut_section.cad@1.0.0` and `construct.cut_section.mesh@1.0.0` shall return `Err(ConstructError::Undefined { reason: UndefinedReason::PlaneMissesSurface })` with no partial output and no journal event.
- **REQ-KRN.CONS.DERIV.SECT.CMD-003** Both cut-section constructions shall declare their surface and plane `ElementRef` inputs and `ConstructParams::digest()` in a canonical `fid_construct::contract::DependencyDecl`, producing bit-identical `SectionResult::canonical_bytes()` and output digests on repeated evaluation and matching a fresh evaluation bit for bit after replacing either the surface or the plane input.
- **REQ-KRN.CONS.DERIV.SECT.CMD-004** When a cut-section evaluation succeeds for `construct.cut_section@1`, it shall build one `ConstructEvent` carrying `event_type = "construct.cut_section@1"`, the exact `ConstructAlgorithmId` (`construct.cut_section.cad@1.0.0` or `construct.cut_section.mesh@1.0.0`), the declared input `ElementRef`s, `params_digest` and `SectionResult::digest()`.
- **REQ-KRN.CONS.DERIV.SECT.CMD-005** `fid_construct::deriv_sect::command_rows()` shall publish the `construct.cut_section@1` `CommandRow` (`side_effect: W2`, `dry_run: R1`, `determinism: D0`, algorithms sorted strictly ascending as `["construct.cut_section.cad@1.0.0", "construct.cut_section.mesh@1.0.0"]`, live `COMMON_PARAMS` prepended without duplicating `inputs` or thresholds, branch-delimited result fields, every numeric field declaring a `QuantityKind`), accompanied by two valid `KRN.MAN.CARD` TOML spec cards (`crates/fid-construct/cards/construct.cut_section.{cad,mesh}@1.0.0.toml`, each declaring `input_arity = "2"` per D-046).
- **REQ-KRN.CONS.DERIV.SECT.CMD-006** When `construct.cut_section@1` is committed on the command bus, the handler in `fid-construct-cmd` shall journal exactly one event with the payload of REQ-KRN.CONS.DERIV.SECT.CMD-004.

## Acceptance criteria

- **AC-1** Given fixture `fixtures/cons/sect-cmd-v1` (a multi-face B-rep solid — capped cylinder with planar end faces, cylindrical wall and a NURBS blend face — plus a triangle mesh of the same cylinder), when `construct.cut_section.cad@1.0.0` runs across an oblique cutting plane crossing planar, cylindrical and NURBS faces (including with `distance_threshold == 0.0`, which succeeds because `derive_pcurves` uses `fid_geo_cad::DEFAULT_TOL_M`), then per-face segments stitch seamlessly across shared B-rep edges into one closed CCW branch with zero gaps above `params.distance_threshold()`, every vertex within `1e-9 m` of its source face (`max(1e-9 m, edge-to-surface gap)` at shared edges) and chordal deviation `<= chord_tol_m = 1e-6 m`.
- **AC-2** Given the mesh variant `construct.cut_section.mesh@1.0.0` on the fixture mesh, when evaluated, then it delegates to `KRN.CONS.DERIV.SECT.MESH`, returns the exact ordered polylines, and produces one `ConstructEvent` for `construct.cut_section@1` carrying `algorithm = "construct.cut_section.mesh@1.0.0"`, both declared `ElementRef`s, `params_digest` and `output_digest`.
- **AC-3** (recompute & replay) Given both `cad` and `mesh` constructions on `fixtures/cons/sect-cmd-v1`, when evaluated twice and when recomputed after replacing the cutting plane or the surface, then repeat and replace-then-evaluate outputs and `ConstructEvent` payload bytes are bit-identical to fresh evaluation, and output digests match bit for bit on x86-64, ARM64 and `wasm32-wasip1`.
- **AC-4** (error path) Given a plane missing the multi-face B-rep or mesh (or `face_filter = Some(&[])`), when either variant runs, then it fails with `ConstructError::Undefined { reason: UndefinedReason::PlaneMissesSurface }` and emits no journal event; given an out-of-range `FaceIx` in `face_filter`, it fails with `ConstructError::InvalidParams { field: "face_filter" }`; given duplicate `FaceIx` entries in `face_filter`, it deduplicates them deterministically without duplicating branches; given a plane grazing a cylindrical face below `graze_angle_rad`, it fails with `ConstructError::IllConditioned(c)` (`c.measure() == Measure::Angle`) and emits no journal event.
- **AC-5** Given `fid_construct::deriv_sect::command_rows()` and `crates/fid-construct/cards/construct.cut_section.{cad,mesh}@1.0.0.toml`, when validated against live `fid_construct::contract::validate_fields`, `schemas/construct/command-row-1.schema.json`, and loaded through `fid_kci::SpecCard` / `CardRegistry`, then the command row passes validation with live `COMMON_PARAMS` (`inputs`, `thresholds.angular`, `thresholds.distance`) + command-specific params (`variant`, `chord_tol_m`, `max_bisect_depth`), live `JOURNAL_FIELDS` + branch-delimited result fields (`section.plane_origin`, `section.plane_normal`, `section.branch_count`, `section.branch_sizes`, `section.branch_closed`, `section.vertices`, `section.digest`), algorithms sorted `["construct.cut_section.cad@1.0.0", "construct.cut_section.mesh@1.0.0"]`, both cards parse with `determinism = "D0"` and `input_arity = "2"`, and `fid-knp1-lint` reports zero findings.
- **AC-6** Given a project with a mesh and a plane, when `construct.cut_section@1` runs through the bus, then a dry run leaves document and journal unchanged, a commit adds exactly one `construct.cut_section@1` event whose digests equal those of `run_cut_mesh`, and a plane that misses the mesh adds none.

## Design

- **Registry command(s):** `construct.cut_section@1` (`W2`, dry-run `R1`, `D0`; CLI `fid construct cut-section`; MCP `construct_cut_section`; journal `construct.cut_section@1`), declared as a canonical `fid_construct::contract::CommandRow` in `fid_construct::deriv_sect::command_rows()` matching `elem_prim::command_rows()` and `elem_shape::command_rows()`.
  - Params: live `COMMON_PARAMS` prepended automatically by `CommandRow::new` (`inputs` [`ElementRefArray`, required: ordered `[surface, plane]` matching `input_arity = "2"`], `thresholds.angular` [`Number`, `QuantityKind::Angle`, required: `graze_angle_rad`], `thresholds.distance` [`Number`, `QuantityKind::Length`, required: stitching tie-break distance] — note: `COMMON_PARAMS` has NO `name` field), plus command-specific params `variant` (`String`, required: `"cad"` or `"mesh"`), `chord_tol_m` (`Number`, `QuantityKind::Length`, required), and `max_bisect_depth` (`Integer`, `QuantityKind::Count`, required; CLI/builder populates explicit defaults `1e-6 m`, `1e-3 rad`, `1e-6 m`, `30` into `ConstructParams` before hashing so `from_construct_params` has zero hidden fallback defaults per `REQ-KRN.CONS.DECL-004`). Duplicate `surface`/`plane`/`graze_angle_rad` params are NOT declared alongside `COMMON_PARAMS`.
  - Result fields: live `JOURNAL_FIELDS` prepended automatically (`algorithm`, `inputs`, `params_digest`, `output_digest`), plus `section.plane_origin` (`NumberArray`, `QuantityKind::Length`, required), `section.plane_normal` (`NumberArray`, `QuantityKind::Dimensionless`, required), `section.branch_count` (`Integer`, `QuantityKind::Count`, required), `section.branch_sizes` (`NumberArray`, `QuantityKind::Count`, required: vertex count per branch in canonical branch order), `section.branch_closed` (`NumberArray`, `QuantityKind::Dimensionless`, required: `1.0` for closed, `0.0` for open, parallel to `section.branch_sizes`), `section.vertices` (`Points`, `QuantityKind::Length`, required: flat concatenated xyz triples across all branches matching live `ValueType::Points`, delimited by `section.branch_sizes`), and `section.digest` (`String`, `None`, required: canonical `SectionResult::digest()`).
- **Data structures:**
  - `pub const CMD_CUT_SECTION: &str = "construct.cut_section@1";`
  - `pub const ALG_CUT_SECTION_CAD: &str = "construct.cut_section.cad@1.0.0";`
  - `pub const ALG_CUT_SECTION_MESH: &str = "construct.cut_section.mesh@1.0.0";`
  - `pub struct CutSectionEval { decl: DependencyDecl, result: SectionResult, output_digest: Digest }` exposing `decl()`, `result()`, `output_digest()` and `event(&CommandId) -> Result<ConstructEvent, ConstructError>` (note: live `fid_construct::contract::ElementGeom` holds only `Feature | Points | Scalar` and `ConstructedElement` holds one feature or scalar, so `CutSectionEval` mirrors `Evaluation` while supporting multi-branch `SectionResult` plus `&Mesh`/`&Body` inputs, matching the precedent of `fid_construct::auto_pair` and `KRN.CONS.DERIV.{SPT,SYS}`).
  - `pub fn run_cut_mesh(surface_ref: ElementRef, plane_ref: ElementRef, mesh: &fid_geo_types::Mesh, plane: &SectionPlane, params: &ConstructParams) -> Result<CutSectionEval, ConstructError>`
  - `pub fn run_cut_cad(surface_ref: ElementRef, plane_ref: ElementRef, body: &fid_geo_cad::Body, face_filter: Option<&[fid_geo_cad::FaceIx]>, plane: &SectionPlane, params: &ConstructParams) -> Result<CutSectionEval, ConstructError>` (where `face_filter`: `None` selects all faces of `body`, `Some(&[])` returns `UndefinedReason::PlaneMissesSurface`, duplicate `FaceIx` values are deduplicated in ascending order via `BTreeSet`, and any out-of-range `FaceIx` with `body.face(fx).is_none()` returns `ConstructError::InvalidParams { field: "face_filter" }`).
  - `pub fn command_rows() -> Result<Vec<CommandRow>, RowError>`
- **Algorithm:**
  - **Cross-face CAD stitching:** build `adj = fid_geo_cad::Adjacency::build(body)` and `pcurves = fid_geo_cad::derive_pcurves(body, fid_geo_cad::DEFAULT_TOL_M)` (`1e-8 m`, NEVER `params.distance_threshold()`, which may validly be `0.0` or coarse) once per body cut. Resolve selected faces in deterministic ascending `TopologyId` order by mapping `adj.faces_of_body() -> Vec<TopologyId>` through `body.lookup(&topo_id)` to `EntityIx::Face(face_ix)` (filtering against the validated `BTreeSet<FaceIx>` when `face_filter` is `Some`). Collect closed face-local `FaceSegment`s directly as closed branches and open `FaceSegment`s into a `BTreeMap` keyed by shared `EdgeIx` (querying adjacent faces via `adj.faces_of_edge(body.edge(edge_ix)?.id())` and resolving returned `TopologyId`s through `body.lookup`). Pair open endpoints sharing an `EdgeIx` by minimizing `|t_a - t_b|` (within edge parameter tolerance), falling back to 3D Euclidean distance `<= params.distance_threshold()` for vertex-junction transitions; merge paired endpoints without duplicating the shared seam vertex, detect closed stitched loops when a chain returns to its start endpoint, allocate scratch buffers with fallible `Vec::try_reserve_exact`, and finally invoke `canonicalize_branches` over all stitched branches.
  - **Journal event:** validate `CommandId == "construct.cut_section@1"` via `fid_construct::contract::is_construct_command` and construct `ConstructEvent` carrying `algorithm`, `decl.inputs()`, `params.digest()`, and `result.digest()` with canonical JSON payload bytes matching `KRN.CONS.DECL`.
- **Errors:** `ConstructError::Undefined { reason: UndefinedReason::PlaneMissesSurface }`, `ConstructError::IllConditioned` (`Measure::Angle` / `Measure::Ratio`), `ConstructError::InvalidDecl`, `ConstructError::InvalidParams`, `ConstructError::MissingParam`, `ConstructError::InvalidFeature`, `ConstructError::Num`, `RowError`, applying `KRN.CONS.DERIV.SECT.MODEL`'s pinned L0-error mapping table for `AdjError` and `PcurveError`.
- **Determinism:** D0; deterministic `TopologyId` face traversal, `BTreeMap`/`BTreeSet`-only edge stitching, canonical branch order and RFC 8785 JSON hashing.
- **Performance budget:** 50-face B-rep solid cut and stitch at `chord_tol_m = 1e-6 m` in < 50 ms on reference hardware [unverified until measured].
- **Crates:** `fid-construct` (module `deriv_sect::cmd` + `deriv_sect::stitch`, plus `crates/fid-construct/cards/construct.cut_section.{cad,mesh}@1.0.0.toml`) for the mathematics, `fid-construct-cmd` (module `section`) for the command.

## Test fixtures

`fixtures/cons/sect-cmd-v1`: synthetic multi-face B-rep solid (planar caps + cylinder wall + NURBS blend face) and companion triangle mesh with 70-digit `Decimal` expected branch coordinates, `CommandRow` JSON snapshot and golden SHA-256 digests, CC-BY-4.0.

## Build prompt

> In crate `fid-construct` (`crates/fid-construct/src/deriv_sect/stitch.rs`, `src/deriv_sect/cmd.rs`, `src/deriv_sect/mod.rs`, `cards/construct.cut_section.cad@1.0.0.toml`, `cards/construct.cut_section.mesh@1.0.0.toml`; pure Rust, `edition = "2021"`, `rust-version = "1.89"`, layer `"kernel"`, `#![forbid(unsafe_code)]`, `[lints] workspace = true`), implement cross-face CAD stitching, cut-section entrypoints, registry `CommandRow` and `KRN.MAN.CARD` spec cards (`KRN.CONS.DERIV.SECT.CMD`):
> 1. Implement `cut_cad_body` calling `fid_geo_cad::derive_pcurves(body, fid_geo_cad::DEFAULT_TOL_M)` (`1e-8 m`, NEVER `params.distance_threshold()`), validating `face_filter` (`Some(&[]) -> PlaneMissesSurface`, out-of-range -> `InvalidParams { field: "face_filter" }`, duplicates deduplicated via `BTreeSet`), iterating selected faces in ascending `TopologyId` order by mapping `Adjacency::faces_of_body() -> Vec<TopologyId>` through `body.lookup(&topo_id)`, dispatching `cut_analytic_face` / `cut_nurbs_face`, stitching open `FaceSegment`s across shared edges via `Adjacency::faces_of_edge(body.edge(edge_ix)?.id())` (`(EdgeIx, t)` match then deterministic 3D distance tie-break within `params.distance_threshold()` using `BTreeMap`/`BTreeSet` and fallible `Vec::try_reserve_exact`), mapping `AdjError`/`PcurveError` via `MODEL`, and running body-level `canonicalize_branches`.
> 2. Implement pure recomputable `run_cut_cad` (`construct.cut_section.cad@1.0.0`) and `run_cut_mesh` (`construct.cut_section.mesh@1.0.0`) returning `CutSectionEval` with canonical `DependencyDecl`, `SectionResult`, `output_digest` and `event(&CommandId) -> Result<ConstructEvent, ConstructError>` for `construct.cut_section@1`, failing with `UndefinedReason::PlaneMissesSurface` on empty intersection and emitting no event on any error.
> 3. Implement `pub fn command_rows() -> Result<Vec<CommandRow>, RowError>` emitting `construct.cut_section@1` (`W2`, dry-run `R1`, `D0`, algorithms `["construct.cut_section.cad@1.0.0", "construct.cut_section.mesh@1.0.0"]` sorted strictly ascending; live `COMMON_PARAMS` [`inputs`, `thresholds.angular`, `thresholds.distance`] + command-specific params [`variant`, `chord_tol_m`, `max_bisect_depth`] with NO duplicate `surface`/`plane`/`graze_angle_rad` or phantom `name`; live `JOURNAL_FIELDS` + result fields [`section.plane_origin`, `section.plane_normal`, `section.branch_count`, `section.branch_sizes`, `section.branch_closed`, `section.vertices` (`ValueType::Points`), `section.digest`], every numeric field declaring a `QuantityKind`, validated against `validate_fields` and `schemas/construct/command-row-1.schema.json`).
> 4. Add both TOML spec cards `crates/fid-construct/cards/construct.cut_section.cad@1.0.0.toml` and `crates/fid-construct/cards/construct.cut_section.mesh@1.0.0.toml` (`determinism = "D0"`, `input_arity = "2"` per D-046, clean-room references only).
> 5. Add tests in `crates/fid-construct/tests/deriv_sect_cmd.rs` and `fixtures/cons/sect-cmd-v1` covering AC-1..AC-6 (multi-face stitching including `distance_threshold == 0.0`, `face_filter` empty/duplicate/out-of-range cases, mesh variant, repeat and replace-then-evaluate bit-identity, miss & graze error paths, JSON schema validation of `CommandRow`, `fid_kci::SpecCard` parsing, and cross-target bit identity on x86-64/ARM64/wasm32-wasip1).
> 6. In crate `fid-construct-cmd` (layer `"engine"`), add module `section` with the handler and definition of `construct.cut_section@1`, after the pattern of its other construction commands: read IDs and classes from `command_rows()`, resolve the inputs, call `run_cut_cad` or `run_cut_mesh`, and let the bus journal the one event. Test AC-6 there.
> Constraints (KNP-1 & CONSTITUTION §8): zero FMA/`mul_add`, transcendentals via `fid_num::f`, zero `f64::min`/`max`, zero `HashMap`/`HashSet`, zero `unsafe`, zero I/O; deny `unwrap`/`expect`/`panic`/`todo`/`unimplemented`/`unreachable`. Verify `cargo test -p fid-construct -p fid-construct-cmd`, `cargo clippy -p fid-construct -p fid-construct-cmd -- -D warnings`, `cargo fmt --check`, `fid-knp1-lint`, and `python3 tools/scope.py check`. Acceptance: AC-1..AC-6 of spec node `KRN.CONS.DERIV.SECT.CMD`.

## Open questions

- How the handler finds the mesh or the CAD body of an `ElementRef` in the project is settled when this leaf is built. If the project cannot hold a CAD body by then, the handler refuses the `cad` variant with a named error, and the leaf is not marked built.
- Live `fid_construct::contract::ElementGeom` (`Feature | Points | Scalar`) and `ConstructedElement` (single feature or scalar) do not yet have mesh, CAD-body or multi-branch set variants; until `KRN.CONS.DECL` is extended, `CutSectionEval` carries `DependencyDecl`, `SectionResult` and `ConstructEvent` directly (matching `fid_construct::auto_pair` and `KRN.CONS.DERIV.{SPT,SYS}`).

## Children

_Leaf: none._
