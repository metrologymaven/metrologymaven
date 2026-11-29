---
id: UNC.RDL.GEN.GEOM
title: Partial-coverage and extreme-aspect-ratio families
level: 4
parent: UNC.RDL.GEN
kind: task
status: leaf
phase: P0
size: S
owners: []
claimed_by:
built_in: [fid-rdl-gen]
built_pr: 707
satisfies: [REQ-UNC.RDL.GEN-004]
covers: []
depends_on: [UNC.RDL.GEN.LSNULL]
side_effect: R1
determinism: D0
cli: []
mcp: []
journal: []
updated: 2026-11-17
---

# UNC.RDL.GEN.GEOM: Partial-coverage and extreme-aspect-ratio families

## Purpose

Least-squares null-space cases whose sampling geometry stresses the fits: partial arcs and caps (small angular coverage), and extreme aspect ratios (long thin cylinders, short wide cylinders, cones with very small or very large half-angles). They reuse the LSNULL construction with different sampling parameters, so the references remain exact by construction.

## Scope

**In:**
- Families `ls.circle.partial`, `ls.sphere.cap`, `ls.cylinder.partial` (coverage 5 to 180 degrees), `ls.cylinder.aspect` (length/diameter 0.05 to 50), `ls.cone.angle` (half-angle 1 to 80 degrees)
- Recording coverage and aspect in each record's case metadata

**Out:**
- The null-space construction (owned by `UNC.RDL.GEN.LSNULL`)

## Requirements

- **REQ-UNC.RDL.GEN.GEOM-001** Each family shall generate cases over its declared parameter grid using the LSNULL construction, and record the coverage angle or aspect ratio in the case metadata.
- **REQ-UNC.RDL.GEN.GEOM-002** If the high-precision refinement for a grid point is ill-conditioned (condition above 1e40), then the family shall skip it and list it as `skipped_ill_posed` in the generation report.

## Acceptance criteria

- **AC-1** Given seed 2, when `ls.circle.partial` is generated, then cases exist at coverages 5, 10, 30, 90 and 180 degrees, each with the coverage in its metadata, and pass format validation.
- **AC-2** Given the mpmath oracle file `fixtures/rdl/gen/geom/oracle_seed2.json`, then references agree to 1e-40 relative.
- **AC-3** Given seed 2 twice, then byte-identical records.

## Design

- **Registry command(s):** none; families registered for `UNC.RDL.GEN.CMD`.
- **Data structures:** `GridSpec` per family.
- **Algorithm:** call the LSNULL builder with restricted sampling domains.
- **Errors:** as LSNULL; skips reported.
- **Determinism:** D0.
- **Performance budget:** each family in under 60 s [unverified until measured].
- **Crate:** `fid-rdl-gen` (module `geom`).

## Test fixtures

`fixtures/rdl/gen/geom/` oracle file for seed 2 (CC-BY-4.0).

## Build prompt

> In crate `fid-rdl-gen`, module `geom`, add families `ls.circle.partial`, `ls.sphere.cap`, `ls.cylinder.partial` (coverage 5 to 180 degrees), `ls.cylinder.aspect` (L/D 0.05 to 50) and `ls.cone.angle` (half-angle 1 to 80 degrees) on top of the LSNULL builder with restricted sampling domains; record coverage or aspect in case metadata; skip grid points whose refinement condition exceeds 1e40 and list them as `skipped_ill_posed`. Tests AC-1..AC-3. CONSTITUTION 8.

## Open questions

- **Gap from research hypotheses (2026-11-17):** add a construction family (intersections, projections, offsets with known exact results) for Jacobian tests in UNC.PROP.LPU.TCONS.
- Grid values are initial choices for review [unverified].
- **Built in `fid-rdl-gen` module `geom`** (`generate`, `generate_point`, `check_family`, `GeomFamily`, `GridSpec`, `GeomCase`, `GeomReport`, `SkippedIllPosed`, `IllPosedReason`, `frobenius_condition_sq`, `exceeds_condition_limit`), tests `crates/fid-rdl-gen/tests/geom.rs` plus unit tests in `src/geom.rs`, oracle `fixtures/rdl/gen/geom/make_fixtures.py` writing `oracle_seed2.json`. AC-1, AC-2 and AC-3 are met with the base families' default parameters (RMS 1 um, extent 0.1 m; 16, 20, 24, 24 and 30 points) and 2 cases per grid point: 50 seed-2 cases, every one of the 800 reference outputs within 1e-40 relative of the oracle (worst observed 2.30e-47, a `radius_shift` of an L/D 0.05 case).
- **Grids (fixed design values, not caller parameters):** `coverage_deg` 5, 10, 30, 90, 180 for `ls.circle.partial`, `ls.sphere.cap` and `ls.cylinder.partial`; `aspect_ld` 0.05, 0.2, 1, 5, 50 for `ls.cylinder.aspect`; `half_angle_deg` 1, 5, 20, 45, 80 for `ls.cone.angle`. The caller chooses the parameters (checked as the base family's), the seed and the cases per grid point (1 to 9999, at most 1 000 000 points per call; an out-of-range count is refused with field `n_cases`, LSNULL's check).
- **Sampling (Design detail chosen here):** the LSNULL draws are kept and only the point placement or one drawn value changes. Arc coverage `theta`: angles `(theta / 2)(2j / (n - 1) - 1)` from `e1`, endpoints included, so the points span exactly `theta`; the partial cylinder's axial position is LSNULL's centred position of index `(j p) mod n`, `p` the smallest integer `>= max(1, floor(0.382 n))` coprime to `n`. Cap coverage is the cap's apex angle: a cap axis is drawn after the LSNULL draws and the points sit on equal-area rings `1 - (1 - cos(theta/2))(2j + 1)/(2n)` with the golden-angle azimuth (so they span 98 to 100 % of the apex angle). Aspect: of the drawn radius `s`, `L/D >= 1` gives half-length `s` and radius `s / (L/D)`, otherwise radius `s` and half-length `s (L/D)`. Cone: the grid half-angle replaces the drawn one, and the length stays LSNULL's `7r / (8 tan alpha)`, so the 1 degree cone is about 50 r long: 2.5 to 5.0 m at the default 0.1 m extent (r is drawn in [0.05, 0.1) m), 4.2 m and 3.1 m for the two seed-2 cases. The oracle measures each grid value on its own nominal points (`realised`), on the points themselves (arc end-point angles, the cap's largest polar angle, the axial span over twice the mean radial distance, and atan of the least-squares slope of radial distance against axial coordinate for the cone), and a test checks it.
- **Case metadata (REQ-001):** `rdl-dataset/v1` has no metadata field, so the grid value is written twice: in the record ID's case segment (`rdl:G/fit.circle3.ls/seed2-cov5/0001`, `ld0p05` for L/D 0.05, `ha80` for 80 degrees), which also keeps IDs unique across grid points and apart from LSNULL's `seedN`, and at the end of the provenance method (`... case=0 coverage_deg=5`). Proposed for `UNC.RDL.FORMAT` (recorded in its Open questions): an optional case-metadata object.
- **Ill-posed grid points (REQ-002):** the condition of the refinement is the Frobenius condition number `kappa_F = |J S|_F |(J S)^+|_F` (an upper bound on the 2-norm condition) of the Jacobian of the rounded points at the chosen solution, column-scaled by the parameter scales, measured before `hp_refine`. With `k <= 6` parameters `kappa_2 <= kappa_F <= k kappa_2`, so the rule over-skips: a point whose 2-norm condition is as low as `1e40 / k` (1.7e39 for k = 6) can be skipped. A grid point is skipped when, for any of its cases, the computed `kappa_F^2` exceeds `1e80 (1 - 2^-64)` (the margin is meant to cover rounding near the limit, first-order estimate below 1e-33 relative [unverified]; inside it a point just below 1e40 is skipped, fail closed), when the Jacobian is rank deficient at the QR floor at the construction or at the rounded points, or when a QR inside `hp_refine` or a polish step refuses rank (an ill-conditioned refinement; a 1e-15 rad arc measures `kappa_F` about 7e31, because rounding to 16 digits and the residuals cap it, and then fails there). The whole grid point is dropped at its first ill-posed case and listed with its grid value, case index and reason; `GeomReport::grid_points_checked` counts every grid point. On the declared grids with default parameters nothing is skipped (largest observed `kappa_F` 1.46e4, at 5 degrees). The skip is tested end to end with samplings outside the grid, through `build_case`, the point outcome and the grid loop: a cone at half-angle pi/2 - 1e-45 (`kappa_F` about 7.33e45, condition branch), a zero-coverage arc (construction rank) and a 1e-15 rad arc (refinement rank). The verdicts are also tested directly (condition boundaries at 1e40 and the margin).
- **Oracle arithmetic (AC-2 wording):** as in `UNC.RDL.GEN.LSNULL`, the oracle is stdlib Python `decimal` at 130 digits, not mpmath. It loads the independent LSNULL oracle as a module for the shared arithmetic and construction (Philox, finite-difference Jacobians, normal-equations projection, re-centred Gauss-Newton) and adds only the GEOM sampling; it shares no code or values with the generator. Records are also cross-checked through `UNC.RDL.GEN.XCHECK` (all agree). Proposed AC-2 text: "the independent oracle file ... (stdlib decimal or mpmath)".
- **RNG streams:** stream `16 + 16 * family ordinal + grid index` (16 to 95), case `k` at index `k << 32`, so a case depends neither on the case count nor on other grid points. `UNC.RDL.GEN.STRESS` should take streams from 96 up.
- **Cross-leaf code change (LSNULL, additive):** `ls::build_case` takes a sampling/naming variant (stream, ID case segment, provenance text, sampling, the REQ-002 check; only for a skipping variant a rank refusal in the refinement or polish becomes a skip) and `ls::qr::Qr` gains `inverse_frobenius_sq`; LSNULL records are byte-identical (its tests and oracle file are unchanged). Unreachable and untested: the `IllPosed` arm in `ls::generate_case` (the LSNULL variant never checks) and the missing-condition arm in `geom::generate_point` (a skipping variant always measures it).
- **Performance:** the 50 seed-2 cases took about 13 s in an unoptimised test build on one x86-64 Windows machine (the 60 s per-family budget stays [unverified] elsewhere).

## Children

_Leaf: none._
