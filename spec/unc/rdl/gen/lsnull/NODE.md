---
id: UNC.RDL.GEN.LSNULL
title: Least-squares null-space generators for six primitives
level: 4
parent: UNC.RDL.GEN
kind: task
status: leaf
phase: P0
size: M
owners: []
claimed_by:
built_in: [fid-rdl-gen]
built_pr: 704
satisfies: [REQ-UNC.RDL.GEN-002, REQ-UNC.RDL.GEN-004]
covers: []
depends_on: [UNC.RDL.GEN.HPREC, UNC.RDL.FORMAT]
side_effect: R1
determinism: D0
cli: []
mcp: []
journal: []
updated: 2026-11-17
---

# UNC.RDL.GEN.LSNULL: Least-squares null-space generators for six primitives

## Purpose

Builds least-squares test cases whose solution is known by construction (the null-space method used for the NIST and PTB algorithm-testing data [unverified attribution]). Choose the solution parameters. Place nominal points on the feature. Then add residuals along the surface normals that are orthogonal to the range of the Jacobian at that solution, so the chosen parameters satisfy the optimality condition exactly. After the coordinates are rounded to 16 digits, the reference is recomputed in high precision.

## Scope

**In:**
- Families `ls.line`, `ls.plane`, `ls.circle`, `ls.sphere`, `ls.cylinder`, `ls.cone` in the kernel parameterisations
- Residual vector: random in the orthogonal complement of the Jacobian's column space (projection in `Hp`), scaled to a chosen RMS
- Recomputation for rounded coordinates by `hp_refine` and records in `rdl-dataset/v1` with aim `fit.<primitive>.ls`
- Reference outputs: parameters, RMS residual, and for each the test uncertainty (difference between constructed and recomputed solution, at least 1e-30 m)

**Out:**
- Coverage and aspect families (owned by `UNC.RDL.GEN.GEOM`); noise and outlier stress (owned by `UNC.RDL.GEN.STRESS`)

## Requirements

- **REQ-UNC.RDL.GEN.LSNULL-001** Each family shall build residuals orthogonal to the Jacobian's column space at the chosen solution, so that the chosen parameters satisfy the least-squares optimality condition in `Hp` to a relative gradient norm below 1e-50.
- **REQ-UNC.RDL.GEN.LSNULL-002** After rounding coordinates with `round16`, each family shall recompute the reference with `hp_refine` and record both the recomputed reference and its shift from the constructed solution.
- **REQ-UNC.RDL.GEN.LSNULL-003** Each record shall carry aim `fit.<primitive>.ls`, the generator record, reference outputs with at least 50 digits and a test uncertainty.

## Acceptance criteria

- **AC-1** Given seed 1 and 10 cases per family, when generated twice, then records are byte-identical and pass `rdl-dataset/v1` validation.
- **AC-2** Given each generated case, when the mpmath oracle file `fixtures/rdl/gen/lsnull/oracle_seed1.json` is compared, then references agree to 1e-40 relative.
- **AC-3** Given a cylinder case with RMS residual 1 um, then the recomputed axis direction differs from the constructed one by less than 1e-14 rad and the shift is recorded.

## Design

- **Registry command(s):** none; families registered for `UNC.RDL.GEN.CMD`.
- **Data structures:** `FamilyParams { n_points, rms, extent }` per family.
- **Algorithm:** nominal points by deterministic sampling; Jacobian of orthogonal distance at the solution; QR in `Hp`; project random vectors onto the complement; scale; displace along normals; round; refine.
- **Errors:** `hp_not_converged`, `degenerate_family_params`.
- **Determinism:** D0.
- **Performance budget:** 60 cases in under 60 s [unverified until measured].
- **Crate:** `fid-rdl-gen` (module `ls`).

## Test fixtures

`fixtures/rdl/gen/lsnull/`: oracle file produced by the external mpmath oracle for seed 1 (CC-BY-4.0).

## Build prompt

> In crate `fid-rdl-gen`, module `ls`, implement null-space families `ls.line`, `ls.plane`, `ls.circle`, `ls.sphere`, `ls.cylinder` and `ls.cone` in the kernel parameterisations: choose the solution from the seeded stream, sample nominal points, compute the orthogonal-distance Jacobian at the solution in `Hp`, draw random residuals, project them onto the orthogonal complement of the Jacobian's column space, scale to the chosen RMS, displace points along normals, round with `round16`, recompute with `hp_refine`, and write `rdl-dataset/v1` records (aim `fit.<primitive>.ls`, generator record, >= 50-digit references, test uncertainty, shift). Tests AC-1..AC-3. Constraints: no kernel fit code, CONSTITUTION 8.

## Open questions

- **Built in `fid-rdl-gen` module `ls`** (`generate`, `generate_case`, `Family`, `FamilyParams`, `GeneratedCase`, `LsError`), tests `crates/fid-rdl-gen/tests/lsnull.rs`, oracle `fixtures/rdl/gen/lsnull/make_fixtures.py` writing `oracle_seed1.json`. AC-1, AC-2 and AC-3 are met with the default parameters (RMS 1 um, extent 0.1 m; 10, 16, 16, 20, 24 and 30 points for line, plane, circle, sphere, cylinder and cone). On the seed-1 cases the worst relative deviation from the oracle is below 1e-50 (the test asserts 1e-40 per output and 1e-50 overall); every cylinder axis shift is below 1e-14 rad (about 1e-16 observed).
- **Oracle arithmetic (AC-2 wording).** The oracle is stdlib Python `decimal` at 130 digits, not mpmath, as in `UNC.RDL.GEN.HPREC`, so CI needs no third-party package. It shares no code or values with the generator: it re-implements Philox4x32-10, the draws and the sampling, uses finite-difference Jacobians, a normal-equations projection and a re-centred Gauss-Newton, and must reproduce the generator's rounded coordinates digit for digit and its points-blob digest. Proposed AC-2 text: "the independent oracle file ... (stdlib decimal or mpmath)".
- **Aim spelling (REQ-003).** `fit.<primitive>.ls` is written with the kernel's primitive names, because the aim grammar is a kernel algorithm ID: `fit.line3.ls`, `fit.plane.ls`, `fit.circle3.ls` (circle in space: centre, normal, radius), `fit.sphere.ls`, `fit.cylinder.ls`, `fit.cone.ls`. `fit.line.ls` and `fit.circle.ls` name no kernel algorithm. Proposed REQ-003 text: "aim `fit.<kernel primitive>.ls`".
- **Representation.** References use the kernel's: the line, cylinder and cone axes are anchored at the foot of the centroid of the rounded points (the cone's radius is the radius there, plus its half-angle), the plane point is the foot of the centroid, the circle and sphere give the centre; directions keep the sign of the chosen solution's direction. Outputs per record: the references, `<name>_shift` (reference minus chosen value, the chosen value anchored at the same centroid; the chosen RMS is the requested one), and `dir_shift_angle` or `normal_shift_angle` (rad). Test uncertainty: `max(|shift|, 1e-30)` rounded up to binary64 for each reference, the 1e-30 floor for the shift and angle outputs. `precision_digits` is 50; values carry 55 digits.
- **Polish steps (Design deviation, REQ-002 kept).** `hp_refine` stops as soon as the relative gradient norm is below 1e-50, which leaves parameter errors near 1e-50 m: too coarse for 1e-40 relative agreement of the shift outputs (about 1e-17). After `hp_refine` the generator takes at most 8 further Gauss-Newton steps (Householder QR in `Hp`), stops once every step is at most 2^-240 of its parameter's scale, and re-checks the gradient (`hp_not_converged` otherwise). The `hp_refine` certificate and the final gradient norm are both kept on `GeneratedCase`. **Second-order certificate:** the written reference must also be a strict local minimum. The Hessian `J^T J + sum r_i Hess(r_i)` of half the sum of squares is taken as the central difference of the exact analytic gradient (step 2^-80 of each parameter's scale; truncation error of order 2^-160 relative), scaled by the parameter scales, and checked by Cholesky in `Hp`. A pivot at or below 2^-100 of the largest diagonal entry refuses the case with `hessian_not_positive_definite` and the failing pivot. The passed margin (smallest pivot over largest diagonal entry) is kept as `GeneratedCase::hessian_margin`. All 60 seed-1 cases pass.
- **Construction check (REQ-001).** The Jacobian is the exact derivative of the orthogonal-distance residuals (line: the perpendicular vector; circle: radial deviation and height; surfaces: signed distance, the cone's in the meridian plane) in local parameters about the chosen solution; the random vector is drawn over each point's normal directions. At the displaced, unrounded points the generator checks that every residual equals the constructed one (to 2^-220 extent) and that the relative gradient norm (the `hp_refine` definition) is below 1e-50; otherwise `construction_not_optimal`.
- **Errors added** (none displaces the two listed): `construction_not_optimal`, `hessian_not_positive_definite`, `hp_singular` / `hp_domain` passed through from `Hp`, `record_invalid`. `degenerate_family_params` covers n_points outside min..=1000 (min 3, 4, 4, 5, 6, 7), extent outside [1e-6, 1e6] m or not finite, rms not in (0, extent] or below 1e-10 times extent (an exact comparison; below that the residuals are under the coordinates' rounding resolution), n_cases outside 1..=9999, more than 1 000 000 points (n_cases times n_points) per `generate` call, index >= 9999, a rank-deficient Jacobian, a vanished projection, and a residual beyond a quarter of the local radius (circle, sphere, cylinder, cone; the foot point would move). With rms equal to extent the line and plane fail closed with `hp_not_converged` (Gauss-Newton contracts too slowly when the residuals are as large as the feature); tested. Not reachable with validated parameters and therefore untested: the rank-deficient and vanished-projection refusals (the sampling designs give full rank), `construction_not_optimal` (holds by the envelope theorem), `hessian_not_positive_definite` on a generated case (the Cholesky refusal itself is tested on indefinite, singular, near-floor, malformed and non-finite matrices), `hp_domain` and `record_invalid`.
- **Cross-node: generator record (UNC.RDL.GEN.HPREC).** `GeneratorRecord::to_rdl_record` builds an ID such as `ls.line:null-space-hp-gn@p256d55`, which the `rdl-dataset/v1` grammar for `generator.id` (`[a-z][a-z0-9_.-]*`) refuses. LSNULL therefore writes `generator.id = fid-rdl-gen` and `generator.version = <tool version>+<family>.v<family version>.p256.d55`, and keeps the HPREC `GeneratorRecord` on `GeneratedCase`. HPREC's helper should be aligned with the grammar.
- **Cross-node: points blob and RNG streams.** Each record's input names, by SHA-256, a canonical JSON `rdl-points/v1` blob `{format, points: [[x, y, z] as 16-digit decimals], unit: "m"}`; no node owns that format yet (proposed for `UNC.RDL.FORMAT`). Families use RNG streams 0..5 (line ... cone) and case k starts at index k << 32, so a case does not depend on how many others are generated; `UNC.RDL.GEN.GEOM` and `STRESS` must take other stream numbers, and `UNC.RDL.GEN.CMD` should register these families under these names.
- **Performance.** 60 cases took about 7 s in an unoptimised test build on one x86-64 Windows machine (the 60 s budget stays [unverified] elsewhere).

## Children

_Leaf: none._
