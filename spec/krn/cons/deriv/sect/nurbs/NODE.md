---
id: KRN.CONS.DERIV.SECT.NURBS
title: Exact plane sections of freeform NURBS CAD faces with marching and trimming
level: 5
parent: KRN.CONS.DERIV.SECT
kind: task
status: leaf
phase: P1b
size: M
owners: []
claimed_by:
satisfies: [REQ-KRN.CONS.DERIV.SECT-002, REQ-KRN.CONS.DERIV.SECT-004]
covers: [GOM.CON.10]
depends_on: [KRN.CONS.DERIV.SECT.MODEL, GEO.CAD.TOPO.MODEL, GEO.CAD.TOPO.PCURVE, GEO.CAD.TOPO.TRIM, GEO.NURBS.EVAL, GEO.NURBS.INVERT]
uses_artifacts: []
side_effect: R1
determinism: D0
cli: []
mcp: []
journal: []
updated: 2026-12-25
---

# KRN.CONS.DERIV.SECT.NURBS: Exact plane sections of freeform NURBS CAD faces with marching and trimming

## Purpose

Computes exact plane intersections against trimmed freeform NURBS CAD faces (`fid_geo_nurbs::NurbsSurface` via `fid_geo_cad::Face` and `SurfaceDef::as_nurbs()`), using conservative Boehm Bézier convex-hull pruning, deterministic boundary and interior-loop seed isolation, predictor-corrector `(u, v)` Newton marching on the exact surface, trim clipping via `fid_geo_cad::classify_uv`, and adaptive chordal bisection to `chord_tol_m`.

## Scope

**In:**
- `fid_construct::deriv_sect::cut_nurbs_face(body: &fid_geo_cad::Body, pcurves: &fid_geo_cad::Pcurves, face: fid_geo_cad::FaceIx, plane: &SectionPlane, params: &SectionParams) -> Result<Vec<FaceSegment>, ConstructError>`
- Pure-Rust Boehm knot-insertion Bézier decomposition built over live public `fid_geo_nurbs::NurbsSurface` accessors (`degree_u`, `degree_v`, `knots_u`, `knots_v`, `shape`, `ctrl`, `weights`, `domain`) with conservative pruning and monotonicity testing on the homogeneous signed-distance control net `h_{i,j} = w_{i,j} * dot(n, P_{i,j} - p_0)`
- Deterministic seed isolation covering both non-seam trim/domain boundary zero-crossings and closed interior intersection loops via adaptive `(u, v)` quadtree subdivision (`<= MAX_QUADTREE_DEPTH = 8`, `<= MAX_QUADTREE_CELLS = 4_096`)
- Predictor-corrector `(u, v)` marching (`<= MAX_MARCH_STEPS = 65_536`) orthogonal to `∇g = (n · S_u, n · S_v)` with damped Newton refinement (`<= MAX_NEWTON_ITERS = 32`, `|n · (S(u, v) - p_0)| <= 1e-12 m`) using live `fid_geo_nurbs::Surface::eval` and `fid_geo_nurbs::invert_surface`
- Grazing-angle rejection via live `Condition::check(Measure::Angle, ...)`, exact trim clipping via `fid_geo_cad::{TrimIndex::build, classify_uv}` using `fid_geo_cad::DEFAULT_TOL_M` (`1e-8 m`, skipping `TrimSeg::seam == true`), adaptive chordal bisection (`<= chord_tol_m`, bounded by `params.max_bisect_depth() <= 30` via live `Measure::Ratio` and `MAX_SEGMENTS_PER_FACE = 65_536` with fallible `Vec::try_reserve_exact`), and boundary `(EdgeIx, t)` tagging on emitted `FaceSegment`s

**Out:**
- Shared plane frame, branch types and canonicalizer (`KRN.CONS.DERIV.SECT.MODEL`)
- Mesh sectioning (`KRN.CONS.DERIV.SECT.MESH`)
- Analytic CAD face sectioning (`KRN.CONS.DERIV.SECT.ANALYTIC`)
- Cross-face stitching, command registration, journal events and spec cards (`KRN.CONS.DERIV.SECT.CMD`)
- CAD tessellation (`GEO.CAD.TESS`, deliberately unused so NURBS section curves remain exact values of record)

## Requirements

- **REQ-KRN.CONS.DERIV.SECT.NURBS-001** The Bézier pruning and interior-loop isolation stage shall decompose the `fid_geo_nurbs::NurbsSurface` into rational/polynomial Bézier patches using only public `NurbsSurface` accessors (zero reliance on private `fid-geo-nurbs` submodules) and perform both convex-hull pruning and partial-derivative monotonicity tests on the **homogeneous** signed-distance control net `h_{i,j} = w_{i,j} * dot(n, P_{i,j} - p_0)` (pruning only when all `h_{i,j} > m` or all `h_{i,j} < -m`, and calling a cell monotone only when all control-net differences of one direction are `> m` or all `< -m`, with the rounding margin `m = 1e-12 m` times the greatest weight of the cell), guaranteeing zero false-negative pruning of any open or closed intersection branch on polynomial and weighted rational patches.
- **REQ-KRN.CONS.DERIV.SECT.NURBS-002** The marching stage shall isolate both boundary-crossing seeds (along non-seam trim coedges and patch boundaries) and interior closed-loop seeds (via deterministic adaptive `(u, v)` quadtree subdivision bounded by `MAX_QUADTREE_DEPTH = 8` and `MAX_QUADTREE_CELLS = 4_096`), tracing every active branch by predictor-corrector marching (`<= MAX_MARCH_STEPS = 65_536`) orthogonal to `∇g = (n · S_u, n · S_v)` with damped Newton refinement (`<= MAX_NEWTON_ITERS = 32`) to `|n · (S(u, v) - p_0)| <= 1e-12 m`.
- **REQ-KRN.CONS.DERIV.SECT.NURBS-003** If the surface-plane dihedral graze angle `atan2(||N_S × n||, |N_S · n|)` along an active trimmed intersection branch falls strictly below `params.graze_angle_rad()`, then the solver shall return `Err(ConstructError::IllConditioned(c))` via live `Condition::check(Measure::Angle, graze_angle_rad, params.graze_angle_rad())`.
- **REQ-KRN.CONS.DERIV.SECT.NURBS-004** Every emitted `FaceSegment` shall be clipped to the face's trimmed region (`TrimClass::Inside` or `TrimClass::OnBoundary` via `fid_geo_cad::classify_uv(..., fid_geo_cad::DEFAULT_TOL_M)` while skipping `TrimSeg::seam == true` segments as trim cuts), tagged at real trim-boundary endpoints with `(EdgeIx, t)` obtained via `body.coedge(seg.coedge_ix)?.edge()`, and adaptively bisected until chordal deviation is at most `params.chord_tol_m()` (bounded by `params.max_bisect_depth()` `<= 30` failing via live `Condition::check(Measure::Ratio, chord_tol_m / achieved_err_m, 1.0)` and `MAX_SEGMENTS_PER_FACE = 65_536` with fallible `Vec::try_reserve_exact`), with all vertices including boundary points within `1e-9 m` of the exact surface and cutting plane.
- **REQ-KRN.CONS.DERIV.SECT.NURBS-005** If no active trimmed intersection exists, then the single-face wrapper shall return `Err(ConstructError::Undefined { reason: UndefinedReason::PlaneMissesSurface })`, mapping all L0 `EvalError`/`InvertError`/`TrimError`/`PcurveError` via `KRN.CONS.DERIV.SECT.MODEL` with all outputs KNP-1 D0 bit-identical across x86-64, ARM64 and `wasm32-wasip1`.
- **REQ-KRN.CONS.DERIV.SECT.NURBS-006** If a quadtree cell that is not wholly outside the trimmed region is still undecided (neither pruned nor monotone) at `MAX_QUADTREE_DEPTH` or when `MAX_QUADTREE_CELLS` is reached, then the solver shall return no `FaceSegment` but `ConstructError::IllConditioned` with `Measure::Angle` if the plane touches the surface in that cell below the graze threshold, and `NumError::NoConvergence` otherwise.

## Acceptance criteria

- **AC-1** Given fixture `fixtures/cons/sect-nurbs-v1` exact polynomial NURBS hyperbolic paraboloid `S(u, v) = (u, v, 2*(u^2 - v^2))` on trimmed domain `[0, 0.1]^2 m` cut by plane `z = 0.005 m` at `chord_tol_m = 1e-6 m`, when `cut_nurbs_face` runs, then it produces 1 open branch running from `(0.05, 0.0, 0.005)` to `(0.1, 8.6602540378443865e-2, 0.005) m` within `1e-12 m` at both boundary endpoints, with `<= 1e-6 m` maximum chordal deviation at 10x dense sampling (70-digit reference verified `127` segments with max deviation `9.892352e-7 m`) and maximum vertex-on-surface and vertex-on-plane residual `<= 1e-9 m` (70-digit `f64` reference verified `4.337e-18 m`).
- **AC-2** Given a bicubic dome NURBS face (`z = 0.02 * (1 - ((u-0.05)^2 + (v-0.05)^2) / 0.0025)`) cut by `z = 0.01 m` (an entirely interior closed loop touching zero face boundaries), plus a strongly weighted rational bilinear patch with plane-distance control values `d = [[-1.0, 0.9], [-0.9, 1.0]]` and weights `w = [[1.0, 100.0], [100.0, 1.0]]` (where unweighted `d_{1,j} - d_{0,j} = +0.1 > 0` falsely signals `g_u > 0` even though `g(0, 0.5) = +0.881188` and `g(1, 0.5) = -0.881188`, whereas homogeneous `h_{i,j} = w_{i,j} * d_{i,j}` correctly detects sign reversal), when `cut_nurbs_face` runs at `chord_tol_m = 1e-6 m`, then the adaptive quadtree isolator discovers every branch with zero false pruning, closes the interior dome loop cleanly without duplicate vertices, and satisfies `<= 1e-6 m` chordal deviation and `<= 1e-9 m` surface/plane residual. Given a plane that runs along a knot line of a surface, then that line is one branch, once.
- **AC-3** Given a rational NURBS face (weighted cylindrical or toroidal patch) with an interior rectangular trim hole intersecting the plane, when `cut_nurbs_face` runs, then every vertex classifies `Inside` or `OnBoundary` under `fid_geo_cad::classify_uv(..., fid_geo_cad::DEFAULT_TOL_M)`, seam connectors (`TrimSeg::seam == true`) do not falsely cut closed loops, and the two segments flanking the hole carry exact boundary `(EdgeIx, t)` tags.
- **AC-4** (error path) Given a plane tangent to the dome apex (`z = 0.02 m`, `graze = 0`) or grazing at `1e-5 rad` with threshold `1e-3 rad`, `cut_nurbs_face` returns `Err(ConstructError::IllConditioned(c))` with `c.measure() == Measure::Angle`; given a plane `1 mm` above the dome (`z = 0.021 m`), the single-face wrapper returns `Err(ConstructError::Undefined { reason: UndefinedReason::PlaneMissesSurface })`; given a deliberately tiny depth limit, it returns `Err(ConstructError::IllConditioned(c))` with `c.measure() == Measure::Ratio`.
- **AC-5** Given the full `fixtures/cons/sect-nurbs-v1` suite run on x86-64, ARM64 and `wasm32-wasip1`, then all `FaceSegment` coordinate bit patterns are identical and `fid-knp1-lint` reports zero findings.
- **AC-6** (error path) Given the dome of AC-2 cut so close below its apex that the closed loop is smaller than a cell at `MAX_QUADTREE_DEPTH`, with a graze threshold of `1e-4 rad` that the loop satisfies, when `cut_nurbs_face` runs, then it returns either the closed loop within `chord_tol_m` or `Err(ConstructError::Num(NumError::NoConvergence { .. }))`, and never an empty or partial result.
- **AC-7** For a unit-weight bilinear patch `S(u,v)=(u,v,v+2^-41)` on the unit square, cutting at `z=0` returns a miss. The same patch with zero offset returns its bottom edge once.
- **AC-8** For the polynomial patch `S(u,v)=(u,u*(u-0.5)*(u-1),v)` on `[0,1] × [-1,1]` cut at `z=0` and `chord_tol_m=1e-3`, the endpoint chord passes through the midpoint but misses the quarter point by `0.046875 m`. Verify the returned segments against the polynomial extrema and require subdivision of the initial span.

## Design

- **Registry command(s):** none; library module `fid_construct::deriv_sect::nurbs` (called by `KRN.CONS.DERIV.SECT.CMD` for `construct.cut_section.cad@1.0.0`).
- **Data structures:** consumes `&fid_geo_cad::Body`, `&fid_geo_cad::Pcurves`, `fid_geo_cad::FaceIx`, `&fid_geo_nurbs::NurbsSurface` (`Surface::eval`, `Surface::normal`, `invert_surface`), emitting `Vec<FaceSegment>` from `KRN.CONS.DERIV.SECT.MODEL`.
- **Algorithm:**
  - **Boehm Bézier decomposition & homogeneous pruning:** extract knot spans from `knots_u()`/`knots_v()` and insert knots in homogeneous coordinates `(w*x, w*y, w*z, w)` (weights all `1.0` when `!is_rational()`) to form exact per-span Bézier control nets (using only public `NurbsSurface` methods, never private submodules of `fid-geo-nurbs`). Compute the **homogeneous** signed-distance control net `h_{i,j} = w_{i,j} * dot(n, P_{i,j} - p_0)` (so `g(u, v) = H(u, v) / W(u, v)` with `W(u, v) > 0` has the exact same zero set and sign as polynomial `H(u, v)`); prune only on a certified strict common sign. Use outward-rounded enclosures through decomposition and subdivision. The margin `m = 1e-12 m * max(w_{i,j})` flags coefficients for closer evaluation. For small or ambiguous values refine the bounds or evaluate the homogeneous signs exactly.
  - **Seed isolation:**
    1. Boundary seeds: sample and bracket sign changes of `g(u, v) = dot(n, S(u, v) - p_0)` along every non-seam trim loop segment in `TrimIndex::segments()` (`seg.seam == false`) and active Bézier patch boundaries; refine each 1D root by safeguarded Brent/bisection + Newton (`<= MAX_NEWTON_ITERS = 32`) to `|g| <= 1e-12 m` and record `(EdgeIx, t)` for real trim coedges via `body.coedge(seg.coedge_ix)?.edge()`.
    2. Interior loop seeds: recursively subdivide unpruned Bézier sub-patches via a deterministic quadtree (`(u_min, v_min)` order, capped at `MAX_QUADTREE_DEPTH = 8` and `MAX_QUADTREE_CELLS = 4_096`) until either pruned, or monotone in `H_u` or `H_v`: all differences of that direction `> m` or all `< -m`, so that a zero difference is not monotone (tested on the **homogeneous** control-net differences `h_{i+1,j} - h_{i,j}` or `h_{i,j+1} - h_{i,j}`, NOT unweighted `d_{i,j}`!). A monotone cell holds no closed loop, so every branch in it meets its border: isolate all roots of `H` on each of its four edges by Bernstein subdivision of the control values of that edge (not only by the signs at its corners, since a branch can cross one edge twice) and take them as seeds. A loop that touches no patch border is found this way. A shared edge contributes a coincident branch once only when its homogeneous restriction is certified identically zero. For a Bézier edge prove all restricted coefficients are zero. Otherwise isolate the roots, discard intervals with certified strict signs and report typed `NoConvergence` at the subdivision cap if unresolved. Apply the same distinction to borders and trim curves in step 1.
    3. Undecided cells: a cell that is neither pruned nor monotone at `MAX_QUADTREE_DEPTH`, or when `MAX_QUADTREE_CELLS` is reached, may hide a small closed loop or a tangent point, so it is never dropped. Unless the cell lies wholly outside the trimmed region, take its point of least `|g|` (damped Newton, `<= MAX_NEWTON_ITERS`). If `|g| <= 1e-12 m` there, run `check_graze_angle` and return its error (a tangent plane, AC-4). In every other case return `ConstructError::Num(NumError::NoConvergence { op: "deriv_sect.quadtree", sweeps })`.
  - **Predictor-corrector marching:** from each unvisited seed sorted deterministically by `(u, v)`, compute surface derivatives `(S, S_u, S_v)` via `Surface::eval(u, v, 1)` and unit surface normal `N_S` via `Surface::normal(u, v)`. Check `check_graze_angle(atan2(||N_S × n||, |N_S · n|), params.graze_angle_rad())`. Advance along unit `(u, v)` tangent `(-g_v, g_u) / ||∇g||` with curvature-adaptive step size (capped at `MAX_MARCH_STEPS = 65_536`), then project back onto `g(u, v) = 0` via damped Newton steps (`<= MAX_NEWTON_ITERS = 32`, `Δ(u, v) = -g * ∇g / ||∇g||^2`) until `|g| <= 1e-12 m` (using `fid_geo_nurbs::invert_surface` when snapping boundary re-seeds). Stop when hitting a real trim boundary (`classify_uv(..., fid_geo_cad::DEFAULT_TOL_M)` transitions to `Outside`, refining the exact boundary crossing by bisection) or returning within tolerance to the starting seed (closed loop).
  - **Adaptive chordal bisection.** Project trial samples back to the section by damped Newton within `MAX_NEWTON_ITERS`. To accept a chord, bound the distance to its finite segment over the entire associated branch interval. For example, enclose the branch with subdivided positive-weight Bézier control hulls over covering parameter cells and take an outward-rounded maximum of the control point distances, accounting for enclosure and endpoint error. Refine cells and split the arc in deterministic order until the bound is at most `chord_tol_m`. A midpoint test alone cannot certify an interval. Respect the cell and segment limits, fallible allocation and `params.max_bisect_depth()`. On exhaustion return `check_chord_ratio` for a finite excess bound or typed `NoConvergence` for an unresolved enclosure.
- **Errors:** `ConstructError::Undefined { reason: UndefinedReason::PlaneMissesSurface }`, `ConstructError::IllConditioned` (`Measure::Angle` for grazing, `Measure::Ratio` for depth exhaustion), `ConstructError::InvalidParams`, `ConstructError::InvalidFeature`, `ConstructError::Num`, using the pinned L0-error mapping table (`EvalError`, `InvertError`, `TrimError`, `PcurveError`) and DoS/OOM caps (`MAX_NEWTON_ITERS`, `MAX_QUADTREE_DEPTH`, `MAX_QUADTREE_CELLS`, `MAX_MARCH_STEPS`, `MAX_SEGMENTS_PER_FACE`) from `KRN.CONS.DERIV.SECT.MODEL`.
- **Determinism:** D0; fixed patch/quadtree traversal order, non-FMA arithmetic, `fid_num::f` transcendentals, `BTreeMap`/`BTreeSet` only.
- **Performance budget:** 10 bicubic trimmed NURBS faces at `chord_tol_m = 1e-6 m` in < 40 ms on reference hardware [unverified until measured].
- **Crate:** `fid-construct` (module `deriv_sect::nurbs`, using L0 `fid-geo-nurbs` and `fid-geo-cad`).

## Test fixtures

`fixtures/cons/sect-nurbs-v1`: committed Python script generating 70-digit `Decimal` reference points and chordal bounds for the hyperbolic paraboloid `S(u, v) = (u, v, 2(u^2 - v^2))` (`127` segs at `1 µm`, max dev `9.892352e-7 m`), interior-loop bicubic dome, rational-weight homogeneous monotonicity test (`w = [[1, 100], [100, 1]]`), trimmed rational patch with hole, grazing apex and disjoint miss cases, CC-BY-4.0.

## Build prompt

> In crate `fid-construct` (`crates/fid-construct/src/deriv_sect/nurbs.rs`, re-exported from `src/deriv_sect/mod.rs`; pure Rust, `edition = "2021"`, `rust-version = "1.89"`, layer `"kernel"`, `#![forbid(unsafe_code)]`, `[lints] workspace = true`), implement exact plane intersection on trimmed NURBS CAD faces (`KRN.CONS.DERIV.SECT.NURBS`):
> 1. Expose `pub fn cut_nurbs_face(body: &fid_geo_cad::Body, pcurves: &fid_geo_cad::Pcurves, face: fid_geo_cad::FaceIx, plane: &SectionPlane, params: &SectionParams) -> Result<Vec<FaceSegment>, ConstructError>` (plus single-face convenience wrapper returning `UndefinedReason::PlaneMissesSurface` when empty).
> 2. Implement pure-Rust Boehm Bézier decomposition using ONLY live public `fid_geo_nurbs::NurbsSurface` methods (`degree_u`, `degree_v`, `knots_u`, `knots_v`, `shape`, `ctrl`, `weights`, `domain`) — never importing private submodules of `fid-geo-nurbs` — and run BOTH convex-hull pruning AND interior-loop monotonicity tests on the **homogeneous** signed-distance control net `h_{i,j} = w_{i,j} * dot(n, P_{i,j} - p_0)` (never unweighted `d_{i,j}`), both with the rounding margin `m` of Design.
> 3. Isolate both boundary seeds (non-seam trim loops & patch boundaries) and interior closed-loop seeds (deterministic adaptive quadtree capped at `MAX_QUADTREE_DEPTH = 8`, `MAX_QUADTREE_CELLS = 4_096`; an undecided cell at a cap is an error by REQ-006, never dropped; seeds are all roots on the four edges of every monotone cell, and a certified identically zero edge is itself a piece of the branch, taken once), march orthogonal to `∇g = (n·S_u, n·S_v)` (`<= MAX_MARCH_STEPS = 65_536`) with damped Newton refinement (`<= MAX_NEWTON_ITERS = 32`, `|n·(S(u,v)-p_0)| <= 1e-12 m` via `Surface::eval` and `invert_surface`), check grazing via live `Condition::check(Measure::Angle, ...)`, trim with `fid_geo_cad::{TrimIndex::build, classify_uv}` using `fid_geo_cad::DEFAULT_TOL_M` (`1e-8 m`) while skipping `TrimSeg::seam == true`, tag real boundary endpoints with `(EdgeIx, t)` via `body.coedge(seg.coedge_ix)?.edge()`, enforce `MAX_SEGMENTS_PER_FACE = 65_536` + fallible `Vec::try_reserve_exact` + `MODEL`'s L0 error mappings, and certify whole-arc chord error by adaptive bisection to `<= chord_tol_m` (depth `params.max_bisect_depth() <= 30` -> live `Measure::Ratio`), keeping all vertices within `1e-9 m` of both surface and plane.
> 4. Add fixture generator + tests in `fixtures/cons/sect-nurbs-v1` and `crates/fid-construct/tests/deriv_sect_nurbs.rs` covering AC-1..AC-8 (hyperbolic paraboloid `S(u,v)=(u,v,2(u^2-v^2))` at `z=0.005 m`, interior-loop bicubic dome, strongly weighted rational bilinear patch `w=[[1,100],[100,1]]`, trimmed rational patch with hole, grazing/miss/depth errors, cross-target bit identity).
> Constraints (KNP-1 & CONSTITUTION §8): zero FMA/`mul_add`, transcendentals via `fid_num::f`, zero `f64::min`/`max`, zero `HashMap`/`HashSet`, zero `unsafe`, zero I/O; deny `unwrap`/`expect`/`panic`/`todo`/`unimplemented`/`unreachable`. Verify `cargo test -p fid-construct`, `cargo clippy -p fid-construct -- -D warnings`, `cargo fmt --check`, `fid-knp1-lint`, and `python3 tools/scope.py check`. Acceptance: AC-1..AC-8 of spec node `KRN.CONS.DERIV.SECT.NURBS`.

## Open questions

- A plane less than about 1e-7 m above an apex that lies on no cell corner is expected to give `NoConvergence` and not `PlaneMissesSurface` (a model in Python, not Rust) [unverified]. It fails closed.
- For the builder: a branch that only touches a cell edge gives a double root, and two cells find the same root on their common edge; both count once.

## Children

_Leaf: none._
