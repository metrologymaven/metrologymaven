---
id: KRN.CONS.DERIV.SECT.ANALYTIC
title: Exact plane sections of analytic CAD faces with trimming and refinement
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
depends_on: [KRN.CONS.DERIV.SECT.MODEL, GEO.CAD.TOPO.MODEL, GEO.CAD.TOPO.PCURVE, GEO.CAD.TOPO.TRIM, GEO.NURBS.ANALYTIC, GEO.NURBS.EVAL]
uses_artifacts: []
side_effect: R1
determinism: D0
cli: []
mcp: []
journal: []
updated: 2026-12-15
---

# KRN.CONS.DERIV.SECT.ANALYTIC: Exact plane sections of analytic CAD faces with trimming and refinement

## Purpose

Computes exact plane intersections against trimmed analytic CAD faces (`fid_geo_nurbs::AnalyticSurface::{Plane, Sphere, Cylinder, Cone, Torus}` via `fid_geo_cad::Face` and `SurfaceDef::as_analytic()`), refines every curved branch adaptively to the requested `chord_tol_m`, clips against exact face trim loops via `fid_geo_cad::{derive_pcurves, TrimIndex, classify_uv}`, rejects grazing tangencies via live `Measure::Angle`, and emits boundary-tagged `FaceSegment`s ready for cross-face stitching.

## Scope

**In:**
- `fid_construct::deriv_sect::cut_analytic_face(body: &fid_geo_cad::Body, pcurves: &fid_geo_cad::Pcurves, face: fid_geo_cad::FaceIx, plane: &SectionPlane, params: &SectionParams) -> Result<Vec<FaceSegment>, ConstructError>`
- Exact closed-form plane intersections for `AnalyticSurface::Plane` (shifted orthogonalized line solver), `Sphere` (circle), `Cylinder` (circle, ellipse, or two parallel generator lines), `Cone` (both nappes matching `fid_geo_nurbs::Cone`'s `(PERIOD, ALL)` domain: circle, ellipse, parabola, two-nappe hyperbola, or two-nappe apex-crossing lines) and algebraic/parametric solver for `Torus` (concentric circles, meridian circles, spiric quartics and trimmed Villarceau circular arcs)
- Grazing-angle check via live `Condition::check(Measure::Angle, graze_angle_rad, params.graze_angle_rad())`
- Exact trim clipping against face loops via `fid_geo_cad::{TrimIndex::build, classify_uv}` using `fid_geo_cad::DEFAULT_TOL_M` (`1e-8 m`), ignoring `TrimSeg::seam == true` segments as trim cuts and tagging real boundary crossings with `(EdgeIx, t)` via `body.coedge(seg.coedge_ix)?.edge()`
- Adaptive chordal bisection (`<= chord_tol_m`, bounded by `params.max_bisect_depth()` `<= 30` and `MAX_SEGMENTS_PER_FACE = 65_536`, using fallible `Vec::try_reserve_exact` and returning `Condition::check(Measure::Ratio, chord_tol_m / achieved_err_m, 1.0)` on depth exhaustion) with interior vertices on exact surface and cutting plane within `1e-9 m` up to `10 m` scale at `graze_angle_rad >= 1e-4 rad` (`max(1e-9 m, 1e-11 * feature_scale_m)` at larger scales; at B-rep boundary edges `max(1e-9 m, 1e-11 * feature_scale_m, edge-to-surface gap)`)

**Out:**
- Shared plane frame, branch types and canonicalizer (`KRN.CONS.DERIV.SECT.MODEL`)
- Mesh sectioning (`KRN.CONS.DERIV.SECT.MESH`)
- Freeform NURBS face sectioning (`KRN.CONS.DERIV.SECT.NURBS`)
- Cross-face stitching, command registration, journal events and spec cards (`KRN.CONS.DERIV.SECT.CMD`)
- CAD tessellation (`GEO.CAD.TESS`, deliberately not used so values of record remain exact)

## Requirements

- **REQ-KRN.CONS.DERIV.SECT.ANALYTIC-001** When given a trimmed `fid_geo_cad::Face` backed by any of the five `fid_geo_nurbs::AnalyticSurface` variants (`Plane`, `Sphere`, `Cylinder`, `Cone` across both nappes, `Torus`), the solver shall construct the exact analytic intersection curves without tessellating the surface and return an empty `Vec<FaceSegment>` (or `UndefinedReason::PlaneMissesSurface` at the single-face wrapper) whenever the plane misses the surface or every intersection lies strictly outside the trimmed face.
- **REQ-KRN.CONS.DERIV.SECT.ANALYTIC-002** If the minimum dihedral graze angle `atan2(||N_S × n||, |N_S · n|)` along an active trimmed intersection branch falls strictly below `params.graze_angle_rad()` (including exact tangencies such as a plane tangent to a sphere/cylinder, a cone tangent generator, a torus Booth lemniscate pinch, or an untrimmed Villarceau bitangent plane hitting graze `0.0 rad` at its bitangent crossings), then the solver shall return `Err(ConstructError::IllConditioned(c))` produced by live `Condition::check(Measure::Angle, graze_angle_rad, params.graze_angle_rad())`.
- **REQ-KRN.CONS.DERIV.SECT.ANALYTIC-003** Every emitted `FaceSegment` shall be clipped to the face's trimmed region (`TrimClass::Inside` or `TrimClass::OnBoundary` via `fid_geo_cad::classify_uv(..., fid_geo_cad::DEFAULT_TOL_M)` while skipping `TrimSeg::seam == true` segments as trim cuts), with real boundary endpoints snapped to the intersected trim coedge and tagged with `(EdgeIx, t)` obtained via `body.coedge(seg.coedge_ix)?.edge()` for downstream cross-face stitching.
- **REQ-KRN.CONS.DERIV.SECT.ANALYTIC-004** Every curved `FaceSegment` shall be adaptively subdivided until its chordal deviation from the exact intersection curve is at most `params.chord_tol_m()` (bounded by `params.max_bisect_depth()` `<= 30` failing via live `Condition::check(Measure::Ratio, chord_tol_m / achieved_err_m, 1.0)` and `MAX_SEGMENTS_PER_FACE = 65_536` with fallible `Vec::try_reserve_exact`), placing every interior vertex on both the exact surface and cutting plane within `1e-9 m` up to `10 m` scale at `graze_angle_rad >= 1e-4 rad` (`max(1e-9 m, 1e-11 * feature_scale_m)` at larger scales) and every B-rep boundary vertex within `max(1e-9 m, 1e-11 * feature_scale_m, edge-to-surface gap)`.
- **REQ-KRN.CONS.DERIV.SECT.ANALYTIC-005** All analytic intersection arithmetic shall obey KNP-1 (`fid_num::f` transcendentals, `fid_num::red` fixed-order sums, no FMA, no `f64::min`/`max`, no `HashMap`/`HashSet`), map L0 `AnalyticError`/`EvalError`/`TrimError`/`PcurveError` via `KRN.CONS.DERIV.SECT.MODEL`, and produce bit-identical `FaceSegment` coordinates across x86-64, ARM64 and `wasm32-wasip1`.

## Acceptance criteria

- **AC-1** Given fixture `fixtures/cons/sect-analytic-v1` (70-digit `Decimal` reference oracle across all 5 `AnalyticSurface` variants), when `cut_analytic_face` runs at `chord_tol_m = 1e-6 m` and `graze_angle_rad = 1e-3 rad`, then every vertex lies on the exact surface and cutting plane within `1e-9 m` (and plane-plane at `10 m` scale, `graze_angle_rad = 1e-4 rad` keeps on-plane residuals strictly `<= 1e-9 m`, verified `<= 2.1e-15 m` for intersections on a `10 m` face and `<= 5e-11 m` across `10 m`-separated plane origins with the shifted orthogonalized solver), every dense 10x midpoint chordal check is `<= 1e-6 m`, and analytic geometry matches 70-digit references within `1e-11 m` for well-conditioned cuts (`graze >= 1e-2 rad`):
  - **Plane ∩ Plane:** `P_s=(0.01,-0.02,0.03)`, `n_s=unit(1,2,3)` cut by `P_c=(0.05,0.04,-0.01)`, `n_c=unit(-2,1,2)` (dihedral `1.006853685434267777 rad`) -> line through `(4.0666666666666667e-2, 3.4666666666666667e-2, -1.6666666666666667e-2)` with direction `(1.0540925533894598e-1, -8.4327404271156782e-1, 5.2704627669472989e-1)`;
  - **Plane ∩ Sphere:** `C=(0.1,-0.05,0.2)`, `R=0.05 m`, `n=(1/3,2/3,2/3)` -> equatorial (`d=0`, `r=0.05 m`, `>= 497` segments), general (`d=0.6R`, `r=0.04 m`, `center=(0.11,-0.03,0.22)`, `>= 445` segments), near-tangent (`d=(1-1e-6)R`, `r=7.071066044098301e-5 m`, `graze=1.414213680224252e-3 rad`, `>= 19` segments);
  - **Plane ∩ Cylinder:** `O=(0,0,0)`, `Z=(0,0,1)`, `R=0.02 m`, plane through `(0,0,0.05)` with normal `(sin(phi), 0, cos(phi))` -> `phi=0 deg` (`r=0.02 m`), `phi=30 deg` (`a=2.309401076758503e-2 m`, `b=0.02 m`), `phi=60 deg` (`a=0.04 m`, `b=0.02 m`), near-graze `phi=89.9 deg` (`graze=1.745329251994330e-3 rad`, `a=1.1459161720382705e1 m`, `b=0.02 m`), and parallel plane `x=0.012 m` -> two lines `y = ±0.016 m`;
  - **Plane ∩ Cone (both nappes):** `O=(0,0,0)`, `Z=(0,0,1)`, `r0=0.01 m`, `half_angle=30 deg` (`z_apex=-1.7320508075688773e-2 m`), plane normal `(sin(beta), 0, cos(beta))` at apex distance `H=0.04 m` -> circle (`beta=0 deg`, `r=2.309401076758503e-2 m`), ellipse (`beta=35 deg`, `a=4.114036513967269e-2 m`, `b=3.082362787729538e-2 m`), near-parabola ellipse (`beta=59.9 deg`, `a=1.1447643757010803e1 m`, `b=5.141711856841893e-1 m`), exact parabola (`beta=60 deg`, vertex `(2.309401076758503e-2, 0, 2.267949192431123e-2)`, semi-latus rectum `p=2.309401076758503e-2 m` for `y^2 = 2 p x`, focal distance `f = p/2 = 1.154700538379252e-2 m`), hyperbola (`beta=75 deg`, `a=9.464101615137755e-2 m`, `b=4.675083577921471e-2 m`, testing both upper-nappe `v > z_apex` and lower-nappe `v < z_apex` trimmed faces), vertical hyperbola (`beta=90 deg`, `a=6.928203230275509e-2 m`, `b=0.04 m`), and apex-crossing pair (`H=0, beta=75 deg`, two lines with half-angle `26.288483 deg`);
  - **Plane ∩ Torus:** `O=(0,0,0)`, `Z=(0,0,1)`, `R=0.05 m`, `r=0.02 m` -> horizontal `z=0.012 m` (2 concentric circles `r_in=0.034 m`, `r_out=0.066 m`), meridian `y=0` (2 circles of radius `0.02 m` at `(±0.05, 0, 0)`), and a **trimmed** contractible Villarceau torus patch (`u ∈ [0.2, 1.0] rad, v ∈ [0.1, 3.2] rad`, `wind == [0, 0]`, zero seams — decidable by live `fid_geo_cad::TrimIndex` / `classify_uv` while excluding both bitangent singularities at `u = pi/2, 3*pi/2`, with exact minimum dihedral graze `pi/2 - 1.0 = 0.5707963267948966 rad >> 1e-3 rad`) cut by `n=(0, -0.4, 0.9165151389911680)` -> 2 exact circular arcs of radius `0.05 m` centered at `(±0.02, 0, 0)` in the cutting-plane frame (exact minor-angle spans `v ∈ [0.304161, 1.390842]` and `v ∈ [2.454665, 3.010412] ⊂ [0.1, 3.2] rad`, with 70-digit endpoints at `u = 0.2, 1.0` matching within `1e-11 m`).
- **AC-2** Given a trimmed face containing a circular inner cutout loop (hole) intersecting the cutting plane (plus a seamed full cylinder verifying `TrimSeg::seam == true` does not split a closed horizontal circle into an open branch), when `cut_analytic_face` runs, then the curve splits cleanly at the hole boundary with every kept vertex classifying `Inside` or `OnBoundary` under `fid_geo_cad::classify_uv(..., fid_geo_cad::DEFAULT_TOL_M)` and both real boundary endpoints tagged with the hole's `EdgeIx` and edge parameter `t`.
- **AC-3** (error path: grazing tangency) Given the 3D rotated plane-plane pair at `graze = 1e-5 rad`, sphere at `d=(1-1e-12)R` (`graze = 1.414e-6 rad`), cone tangent generator (`H=0, beta=60 deg`), torus inner tangency (`y = 0.03 m`, Booth lemniscate pinch), or full **untrimmed** Villarceau bitangent torus plane (`n=(0, -0.4, 0.9165151389911680)`, exact dihedral graze `0.0 rad` at both bitangent crossings `(0, ±0.042, ±0.0183303028)`) with `graze_angle_rad = 1e-3 rad`, when `cut_analytic_face` runs, then each returns `Err(ConstructError::IllConditioned(c))` with `c.measure() == Measure::Angle`.
- **AC-4** (error path: miss & depth exhaustion) Given disjoint sphere (`d=1.02R`) or disjoint parallel cylinder (`x=0.022 m`), the single-face wrapper returns `Err(ConstructError::Undefined { reason: UndefinedReason::PlaneMissesSurface })`; given a deliberately tiny `max_bisect_depth` cap that cannot meet `chord_tol_m`, it returns `Err(ConstructError::IllConditioned(c))` with `c.measure() == Measure::Ratio`.
- **AC-5** Given the full `fixtures/cons/sect-analytic-v1` suite run on x86-64, ARM64 and `wasm32-wasip1`, then all `FaceSegment` coordinate bit patterns are identical and `fid-knp1-lint` reports zero findings.

## Design

- **Registry command(s):** none; library module `fid_construct::deriv_sect::analytic` (called by `KRN.CONS.DERIV.SECT.CMD` for `construct.cut_section.cad@1.0.0`).
- **Data structures:** consumes `&fid_geo_cad::Body`, `&fid_geo_cad::Pcurves`, `fid_geo_cad::FaceIx`, `fid_geo_nurbs::AnalyticSurface::{Plane, Sphere, Cylinder, Cone, Torus}` (`Placement::{origin, axis, ref_dir, y_dir, to_local}`, `Surface::eval`, `Surface::normal`, `AnalyticSurface::invert`), emitting `Vec<FaceSegment>` from `KRN.CONS.DERIV.SECT.MODEL`.
- **Algorithm:**
  - Transform the cutting plane into the surface's local ISO 10303-42 `Placement` frame (`to_local`).
  - **Plane:** dihedral check `sin(alpha) = ||n_s × n_c||`; reject `< graze_angle_rad` via `check_graze_angle`; compute line point using a **shifted orthogonalized solver** anchored at the face origin (`u_dir = unit(n_c - (n_c · n_s) n_s)`, step from `P_s` onto the cutting plane along `u_dir`, followed by 1 orthogonal projection refinement step in `(n_s, u_dir)`, avoiding closest-to-origin `2x2` `O(eps * L / alpha^2)` cancellation and keeping on-plane residuals strictly `<= 1e-9 m` — verified `<= 2.1e-15 m` for intersections on a `10 m` face and `<= 5e-11 m` across `10 m`-separated plane origins at `1e-4 rad`); clip infinite line against face pcurve trim loops.
  - **Sphere:** signed distance `d = (C - p_0) · n`; miss if `|d| > R`; exact factored radius `r = fid_num::f::sqrt((R - |d|) * (R + |d|))` (avoids catastrophic cancellation near tangency); graze angle `atan2(r, |d|)`; reject `< graze_angle_rad`.
  - **Cylinder:** resolve plane tilt angle `cos(phi) = |n · axis|`; if `cos(phi) == 0` solve parallel line separation `sqrt((R - |d|)*(R + |d|))` and graze angle `atan2(half_sep, |d|)`; else ellipse with `b = R`, `a = R / cos(phi)` and minimum graze angle `atan2(cos(phi), sin(phi))`; handle `phi` near `pi/2` via `check_graze_angle`.
  - **Cone (both nappes):** live `fid_geo_nurbs::Cone` spans **both nappes** (`domain() == (PERIOD, ALL)`, `v ∈ (-∞, +∞)`, apex at `v = -r0 / tan(alpha)`). Transform to apex-centered local coordinates; classify exact conic regime (`e = sin(beta) / cos(alpha)`) covering circle (`e == 0`), ellipse (`0 < e < 1`), parabola (`e == 1`, including near-parabola ellipse switching cleanly to vertex-centered rational/polynomial parametrization so `a` never blows up), **both** hyperbola branches (`e > 1`, covering both `v > v_apex` and `v < v_apex` nappes), negative-nappe conics when `H < 0`, and `H == 0` apex degeneracies (isolated apex point -> miss; tangent generator -> `IllConditioned(Measure::Angle)`; two full lines spanning both nappes). Delegate active region selection to `TrimIndex` / `classify_uv`, applying `u + pi` azimuth mirroring on the negative nappe consistent with live `Cone::invert`.
  - **Torus:** handle horizontal (`n || axis` -> up to 2 concentric circles) and meridian (`n ⊥ axis` through center -> 2 circles) closed forms directly; for general planes parametrize `theta` (major angle) and solve the exact trigonometric equation in minor angle `phi` (`(R + r cos phi)(a cos theta + b sin theta) + c r sin phi = d_plane`) via bracketed quadratic/Newton refinement (`<= MAX_NEWTON_ITERS = 32`) with `fid_num::f::{sin, cos, atan2, sqrt}`, detecting exact tangency/pinch (`||N_S × n|| -> 0`, including untrimmed Villarceau bitangent crossings) along active trimmed portions via `check_graze_angle` and emitting exact Villarceau circular arcs when bitangent singularities lie outside the trimmed face.
  - **Trimming & adaptive sampling:** compute parameter-domain intersections of each exact analytic branch with all non-seam `TrimIndex::segments()` (ignoring segments with `seg.seam == true` so periodic seams never split closed loops; converting `(x, y, z)` to `(u, v)` via `AnalyticSurface::invert`), retain sub-intervals whose midpoint classifies `TrimClass::Inside` or `TrimClass::OnBoundary` via `fid_geo_cad::classify_uv(index, u, v, fid_geo_cad::DEFAULT_TOL_M)`, map real boundary crossings to `EdgeIx` via `body.coedge(seg.coedge_ix)?.edge()` (obtaining `edge_t` via `TrimCurve::Derived` interpolation or edge-curve inversion), and adaptively bisect each parameter interval `[s_0, s_1]` up to `params.max_bisect_depth()` (`<= 30`) and `MAX_SEGMENTS_PER_FACE = 65_536` (allocating with fallible `Vec::try_reserve_exact`) until the midpoint distance to the chord `[P(s_0), P(s_1)]` (evaluated on the exact surface via `Surface::eval`) is `<= chord_tol_m`; if depth limit is reached with deviation `> chord_tol_m`, fail via `check_chord_ratio`.
- **Errors:** `ConstructError::Undefined { reason: UndefinedReason::PlaneMissesSurface }`, `ConstructError::IllConditioned` (`Measure::Angle` for grazing, `Measure::Ratio` for depth limit), `ConstructError::InvalidParams`, `ConstructError::InvalidFeature`, `ConstructError::Num`, using the pinned L0-error mapping table (`AnalyticError`, `EvalError`, `TrimError`, `PcurveError`) and DoS/OOM caps (`MAX_SEGMENTS_PER_FACE`, `MAX_NEWTON_ITERS`) from `KRN.CONS.DERIV.SECT.MODEL`.
- **Determinism:** D0; pure non-FMA `f64`, `fid_num::f` transcendentals, `BTreeMap`/sorted `Vec` only.
- **Performance budget:** 50 trimmed analytic faces at `chord_tol_m = 1e-6 m` in < 15 ms on reference hardware [unverified until measured].
- **Crate:** `fid-construct` (adds L0 kernel-layer deps `fid-geo-nurbs` and `fid-geo-cad` in `crates/fid-construct/Cargo.toml`, module `deriv_sect::analytic`).

## Test fixtures

`fixtures/cons/sect-analytic-v1`: committed Python script generating 70-digit `Decimal` reference outputs for all 5 `AnalyticSurface` variants (every regime in AC-1..AC-4, including both-nappes cone hyperbolas, trimmed contractible Villarceau torus arcs on `u ∈ [0.2, 1.0] rad, v ∈ [0.1, 3.2] rad` with `wind == [0, 0]` and zero seams, untrimmed Villarceau grazing rejection, `10 m / 1e-4 rad` shifted plane-plane, seamed cylinder, and trimmed hole face cases) and golden digests, CC-BY-4.0.

## Build prompt

> In crate `fid-construct` (`crates/fid-construct/Cargo.toml` adding L0 `fid-geo-nurbs` and `fid-geo-cad`, `src/deriv_sect/analytic.rs`, re-exported from `src/deriv_sect/mod.rs`; pure Rust, `edition = "2021"`, `rust-version = "1.89"`, layer `"kernel"`, `#![forbid(unsafe_code)]`, `[lints] workspace = true`), implement exact plane intersection on trimmed analytic CAD faces (`KRN.CONS.DERIV.SECT.ANALYTIC`):
> 1. Expose `pub fn cut_analytic_face(body: &fid_geo_cad::Body, pcurves: &fid_geo_cad::Pcurves, face: fid_geo_cad::FaceIx, plane: &SectionPlane, params: &SectionParams) -> Result<Vec<FaceSegment>, ConstructError>` (plus single-face convenience wrapper returning `UndefinedReason::PlaneMissesSurface` when empty).
> 2. Handle all five live `fid_geo_nurbs::AnalyticSurface` variants (`Plane`, `Sphere`, `Cylinder`, `Cone`, `Torus`) directly without `GEO.CAD.TESS`: use the shifted orthogonalized plane-plane solver anchored at face origin (`u_dir = unit(n_c - (n_c·n_s)n_s)` + 1 refinement step), factored `sqrt((R-d)*(R+d))` for spheres/parallel cylinders, exact conics across **both nappes** of `fid_geo_nurbs::Cone` (`v` unbounded, with negative-nappe `u + pi` azimuth mirroring matching `Cone::invert`), and closed-form horizontal/meridian + parametric/quartic torus solvers (emitting trimmed Villarceau circular arcs when bitangent singularities lie outside the face trim and rejecting untrimmed bitangent planes via `Measure::Angle`).
> 3. Enforce grazing-angle conditioning via live `check_graze_angle` (`Condition::check(Measure::Angle, ...)`), trim against face loops using live `fid_geo_cad::{TrimIndex::build, classify_uv}` with `fid_geo_cad::DEFAULT_TOL_M` (`1e-8 m`), skip `TrimSeg::seam == true` segments as trim cuts, map real trim crossings to `EdgeIx` via `body.coedge(seg.coedge_ix)?.edge()`, enforce `MAX_SEGMENTS_PER_FACE = 65_536` / `MAX_NEWTON_ITERS = 32` / fallible `Vec::try_reserve_exact` and `MODEL`'s L0 error mappings, and adaptively bisect to `<= chord_tol_m` (depth `params.max_bisect_depth() <= 30`, else `check_chord_ratio` via live `Measure::Ratio`) with vertices evaluated directly via `fid_geo_nurbs::Surface::eval` (`<= 1e-9 m` on-surface/on-plane up to `10 m` at `graze >= 1e-4 rad`, `<= max(1e-9 m, 1e-11 * feature_scale_m)` at larger scales).
> 4. Add fixture generator + tests in `fixtures/cons/sect-analytic-v1` and `crates/fid-construct/tests/deriv_sect_analytic.rs` covering AC-1..AC-5 across all 5 surface types, both-nappes cones, trimmed vs untrimmed Villarceau tori, `10 m / 1e-4 rad` plane-plane, seamed cylinder, hole trimming, grazing rejections, miss/depth errors and cross-target bit identity.
> Constraints (KNP-1 & CONSTITUTION §8): zero FMA/`mul_add`, transcendentals via `fid_num::f`, zero `f64::min`/`max`, zero `HashMap`/`HashSet`, zero `unsafe`, zero I/O; deny `unwrap`/`expect`/`panic`/`todo`/`unimplemented`/`unreachable`. Verify `cargo test -p fid-construct`, `cargo clippy -p fid-construct -- -D warnings`, `cargo fmt --check`, `fid-knp1-lint`, and `python3 tools/scope.py check`. Acceptance: AC-1..AC-5 of spec node `KRN.CONS.DERIV.SECT.ANALYTIC`.

## Open questions

- None.

## Children

_Leaf: none._
