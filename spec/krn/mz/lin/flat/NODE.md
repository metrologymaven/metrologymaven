---
id: KRN.MZ.LIN.FLAT
title: Minimum-zone 2D line and plane (LP)
level: 4
parent: KRN.MZ.LIN
kind: feature
status: leaf
phase: P0
size: M
owners: []
claimed_by:
satisfies: [REQ-KRN.MZ.LIN-001, REQ-KRN.MZ.LIN-002, REQ-KRN.MZ.LIN-003, REQ-KRN.MZ.LIN-004]
covers: [GOM.CON.19, PW.CON.05]
depends_on: [KRN.LSQ.LIN, KRN.SOLV.CONIC, KRN.SOLV.SEQ, KRN.SOLV.CERT, KRN.MAN.CARD]
uses_artifacts: [UNC.RDL.FREEZE]
side_effect: W2
determinism: D0
cli: [fid fit mz-line2d, fid fit mz-plane]
mcp: [fit_mz_line2d, fit_mz_plane]
journal: [fit.mz_line2d@1, fit.mz_plane@1]
updated: 2026-12-13
---

# KRN.MZ.LIN.FLAT: Minimum-zone 2D line and plane (LP)

## Purpose

Chebyshev fits for straightness in a plane (2D line) and flatness (plane): the pair of parallel lines or planes with the smallest separation that contains all points. Linearised about the least-squares solution they become small LPs; the reported width is recomputed from the critical points (3 for a 2D line, 4 for a plane in the generic case), never taken from the solver's last iterate. Both are in the TraCIM Chebyshev set.

## Scope

**In:** algorithms `fit.line2d.mz@1.0.0` and `fit.plane.mz@1.0.0`; direction or normal parameterised by tangent-plane parameters about the least-squares solution; sequential LP (minimise t subject to -t/2 <= d_i <= t/2) through `KRN.SOLV.SEQ`; active-set callbacks for `KRN.SOLV.CERT` (equal-deviation system for the critical points: two on one side and one on the other for a 2D line; 3-1 or 2-2 for a plane); recomputed width; the two commands; spec cards.
**Out:** the 3D line (`KRN.MZ.LIN.LINE3`); least-squares starts (`KRN.LSQ.LIN`); straightness and flatness evaluation with filters (`GDT`).

## Requirements

- **REQ-KRN.MZ.LIN.FLAT-001** The module shall compute the minimum-zone 2D line (points projected into a caller-given plane) and plane, implementing the `Fit` trait, from the least-squares solution.
- **REQ-KRN.MZ.LIN.FLAT-002** The reported zone width shall be recomputed by `KRN.SOLV.CERT` from the critical point set by solving its equal-deviation system, and the result shall carry the certificate (critical points, multipliers, local optimality outcome).
- **REQ-KRN.MZ.LIN.FLAT-003** On the PTB TraCIM Chebyshev 2D line and plane sets from the frozen RDL release, each fit shall be within 1/10 of the TraCIM default maximum permissible errors [unverified].
- **REQ-KRN.MZ.LIN.FLAT-004** The zone width is not convex in the direction or normal (a certificate proves a strict local minimum only), so the result shall carry `local_optimum_only: false` only when a global argument holds (the closed-form fixed-direction and zero-width cases; for a free 2D line, agreement with the hull's minimum width by rotating calipers; for a free plane, a sufficient global test), and `true` otherwise. (Amended in review of #765: the earlier text assumed convexity near the optimum and took the flag from the certificate check alone, which a single `seq` certificate never sets.)
- **REQ-KRN.MZ.LIN.FLAT-005** When a command is committed, the system shall journal one `fit.mz_<primitive>@1` event with algorithm ID, parameter digest, input digest, seed (null) and output digest; a dry run shall return the R1 result and journal nothing.

## Acceptance criteria

- **AC-1** Given the TraCIM Chebyshev 2D line and plane sets in RDL release `rdl/tracim-cheb-v0` (from `UNC.RDL.FREEZE` at CI time), when `fid fit mz-line2d --json` and `fid fit mz-plane --json` run on each case, then every parameter and the zone width are within 1/10 of the TraCIM default MPE [unverified].
- **AC-2** Given fixture `fixtures/fit/mz-flat-v1` (seeded flat and straight features with known zones, 1 km from the origin), when fitted on x86-64, ARM64 and wasm32, then output digests are identical and widths equal the analytic zones within 1e-12 m.
- **AC-3** Given a result, then its width equals the width recomputed independently from its critical points bit for bit.
- **AC-4** (error path) Given collinear points for a plane, then the fit returns `Collinear` and journals nothing.
- **AC-5** Given a committed run, when replayed in exact mode, then the outcome is `IDENTICAL`; spec card checks pass.

## Design

- **Registry command(s):** `fit.mz_line2d@1`, `fit.mz_plane@1`; W2 (dry-run R1). Params: point-set handle (`PointsView`), projection plane (line2d), `SeqConfig`. Result: `FittedFeature::{Line2, Plane}` (mid-zone feature), zone width (m), certificate, residual statistics.
- **Algorithm:** least-squares start; LP steps via `fid_solv::conic::solve_lp` inside `fid_solv::seq::solve`; `ActiveSetProblem` implementation for the equal-deviation systems; certify via `fid_solv::cert::certify`.
- **Errors:** `TooFewPoints`, `Collinear`, `NotConverged`, `Solver`.
- **Determinism:** D0.
- **Performance budget:** 1 M-point plane < 400 ms [unverified until measured].
- **Crate:** `fid-fit` (module `mz_flat`).

## Test fixtures

TraCIM Chebyshev sets from the RDL release (`UNC.RDL.FREEZE`; terms [unverified]; fetched at CI time). `fixtures/fit/mz-flat-v1`: seeded generator, CC-BY-4.0.

## Build prompt

> In crate `fid-fit` (pure Rust, f64, no I/O, no `unsafe`; depends on `fid-num` and `fid-solv`), add module `mz_flat` implementing the `Fit` trait for `fit.line2d.mz@1.0.0` (points projected into a given plane) and `fit.plane.mz@1.0.0`: least-squares start, direction or normal by tangent-plane parameters, sequential LP minimise t s.t. |d_i| <= t/2 via `fid_solv::seq::solve` and `fid_solv::conic::solve_lp`, `ActiveSetProblem` callbacks for the equal-deviation systems (2-1 for a line; 3-1 or 2-2 for a plane), certificate via `fid_solv::cert::certify`, width recomputed from critical points, `local_optimum_only` from the certificate check. Add registry data rows `fit.mz_line2d@1`, `fit.mz_plane@1` (W2, dry-run R1, D0; CLI `fid fit mz-<primitive>`; MCP `fit_mz_<primitive>`; one journal event with algorithm ID, parameter digest, input digest, seed, output digest) and spec cards. Tests: TraCIM Chebyshev 2D line and plane sets from the frozen RDL release at CI time (1/10 of TraCIM default MPE), `fixtures/fit/mz-flat-v1` cross-target digests on x86-64/ARM64/wasm32, width recomputation identity, collinear error, exact replay IDENTICAL. KNP-1: no FMA, transcendentals via `fid_num::f`, no `f64::min`/`max`, no HashMap/HashSet, no SIMD dispatch; no reference-dataset constants in source; deny `unwrap`/`expect`/`panic`. Acceptance: AC-1..AC-5 of spec node KRN.MZ.LIN.FLAT.

## Open questions

- **Enclosure obligation (from KRN.SOLV.CERT.RECOMP, #321):** every `ActiveSetProblem` must implement `value_enclosure`, and a nonlinear one also `residual_enclosure` and `jacobian_enclosure`; otherwise recomputation, and so `certify`, fails with `BoundNotProven`. For a linear problem the proven bound applies to the f64 data as given (the Jacobian and residuals at p = 0 are taken as the exact system).
- As built (2026-12-12, landed from #607): the D0 digest pins in `crates/fid-fit/tests/mz_*.rs` were set on this build. CI checks them on Linux and Windows x86-64, macOS ARM64 and wasm32 (`wasm32-wasip1`), which is the digest-equality part of AC-2. The pin was re-set when the fit moved onto main's reworked `fid-solv` sequential solver and certificate code: five of nine cases changed by a few hundred ulps (zone width relative about 7e-14), with the same certified optimum.
- **Partial build (`fid-fit` module `mz_flat`, not marked built).** Done: `fit.line2.mz@1.0.0` and `fit.plane.mz@1.0.0` with the fixed-direction (closed-form) and projection-plane variants, sequential LP with active-set certificates, the width recomputed from the critical points (AC-3, bit for bit), the global test below, the spec cards `crates/fid-fit/cards/fit.line2.mz@1.0.0.toml` and `fit.plane.mz@1.0.0.toml`, the two command data rows, and in `crates/fid-fit/tests/mz_flat.rs` AC-2 on `fixtures/fit/mz-flat-v1` (analytic zones within 1e-12 m and the per-target output pin), AC-3, AC-4's `Collinear` and the card checks of AC-5. Remaining: (1) the registry, CLI, MCP and journal layer (REQ-005, AC-4's "journals nothing", AC-5's exact replay through the command), which waits for `CORE.REG` to read kernel fit rows, as for `KRN.LSQ.LIN` and `KRN.ENV.MCC.CYL`; (2) AC-1 and REQ-003, the TraCIM Chebyshev sets from the RDL release (`UNC.RDL.FREEZE`); (3) the performance budget (not met, see "Large and tied planes").
- **Global optimality (review of #765).** The free fits solve a nonconvex problem and a `seq` certificate proves only a strict local minimum: the build from #607 returned the first certifying start (the least-squares one) with `local_optimum_only: false`, and on dense points along edge AB plus an apex C of an acute triangle it certified 0.0900 against a true minimum of 0.0832. As built now: (a) **2D line**: the exact convex hull (adaptive `orient2d`) and rotating calipers give the minimum strip width in O(n log n); the local frame is the caliper-optimal edge's direction, so the primary start is the global direction, and `local_optimum_only` is false only when the certified width is within `GLOBAL_TOL = 1e-11 m` of the caliper width (the caliper widths are `f64` and can only err low beyond rounding). (b) **Plane**: no 3D hull. A sufficient test: with the vertical zone `V(a, b)` convex and `s = sqrt(1 + k^2 (a^2 + b^2))` `k`-Lipschitz, if `W0 grad s` lies inside the hull of the active rows' subgradients at distance at least `2 k W0` from its boundary, no normal gives a width below `W0 - 2 eps`; the first start passing it (within `GLOBAL_TOL`) is returned unflagged, otherwise the smallest certified width over all five starts, flagged. Thin, well-supported data pass (every fixture plane case does); fat or poorly supported clouds are flagged even when the result is global (test case: a regular tetrahedron, where the least-squares start certifies the face altitude 0.0816 m against the opposite-edge distance 0.0707 m). Multi-start agreement alone never clears the flag. Open: an exact global method for the plane (3D hull with antipodal face-vertex and edge-edge pairs) so that fat clouds get a proven result. The 2D line output pin was re-set for this change: the three certified 2D line cases moved by rounding only (zone width by at most 4.4e-18 m), the plane and zero cases are unchanged.
- **Names.** The algorithm IDs and command names use the shared contract's slugs, `fit.line2.mz@1.0.0` / `fit.mz_line2@1` (the text above says `fit.line2d.mz@1.0.0` / `fit.mz_line2d@1`), as `KRN.ENV.MCC.CYL` and `KRN.ENV.MIC.CIRSPH` did; `fit.plane.mz@1.0.0` / `fit.mz_plane@1` match.
- **Large and tied planes (found in review of #776).** The sequential solver takes at most 9,994 points at once (the sparse factorisation's ordering limit, 20,000 rows), needs about 5 s near that size, and refused many sets with tied points, such as a flat grid with one raised point. As built now, up to `PLANE_DIRECT_MAX = 2048` points are solved at once, as before. Larger sets are solved on a subset: the outline, the points farthest to each side of its longest chord and the extremes of every start, then, after each solve, the worst point outside the zone in each octant of the plane on each side, until none of them is new. Where no start certifies, the other way is tried (the direct one up to 9,994 points), so no set that earlier builds fitted is refused. `KRN.SOLV.CERT`'s `certify_set` then certifies the contacts against **every** point, and the global test is unchanged, so the result carries the same proof as a direct solve. Where the solver converged on tied rows but the basis re-derived for the certificate is close to singular, the solver's own contacts are certified instead, by the same check. For sets of 2,049 to 9,994 points the contacts and the flag may differ from earlier builds; in the review the widths agreed within 2e-19 m on 296 sets, and the flag went from true to false in 36. Measured on one machine: 100,000 points in 0.12 to 0.14 s and 1,000,000 in 1.2 to 1.3 s, so the 400 ms budget at 1 M points is **not met**. In 6,000 random tied grids (3 x 3 to 20 x 20) refusals fell from 630 to 11 and no width was wrong. Sets that are nearly a line are often refused, as before: of 4,000 random lines of 200 mm with points beside them, 536 on the subset, all but 21 of them at most 0.1 mm wide. The direct solve then fits a few of those up to 9,994 points but can take 50 s to refuse the rest. Open: the remaining refusals (about 0.2 % of tied grids, and lines), the 1 M budget, and the global test on tied points: it reads only the four certified contacts, so most tied grids are flagged `local_optimum_only` although the result may be global.
- **Large lines (2026-12-13).** Until now only the plane had the subset, so a 2D line was refused above 9,994 points and took 0.5 to 2.5 s from 4,000 to 9,990. Both now share one solve: above `LINE_DIRECT_MAX = 2048` points a line starts from its two ends and the extremes of every start, and then takes in the worst point outside the zone in each half of the line on each side. The proof is the same: the contacts are certified against every point, and the width is compared with the caliper width of the exact hull. After each round a line is solved from its start again, because slope 0 is already the caliper's best and the zone of a few points can lead away from it (the plane goes on from the last slopes). An independent review compared 5,058 large lines with its own hull calculation: of 1,860 thin or ordinary ones none was refused, six were marked although their width was right (repeated points in oblique planes), and no unmarked width was more than 2.3e-12 m too wide. Small lines can now fall back to the subset as well, and 267 of 7,224 small sets that were refused before are fitted (mostly ties). **Limit:** dense ovals and other thick, smoothly curved outlines (zones of millimetres and more, not straightness data) can be marked `local_optimum_only` or refused with `SideViolation`: 15 and 4 of 120 ellipses with 20,000 points, 2 and 2 of 240 with 2,049 and 3,000. 100,000 points take about 0.1 s on one machine.
- **Points on one line or plane (reviews of #785 and #786, 2026-12-13).** The closed form for zero width needed distances of exactly 0. Once the direction is rounded, points on an axis-parallel line or a flat grid have distances near 1e-32. About 7 % of such lines and 2 % of flat grids were refused (`SeqFailed`), and some others had a negative width, which the form checks report as `nan_input`. The closed form is now used where the exact hull of the centred 2D points has no area (line), where the distances differ by at most 2^-50 of the furthest distance along the plane from the centroid (plane), and where the certified width is not positive (both). The widths this sets to 0 for planes are at most about 7e-16 of the size of the set, far below any measurement. In 3 million random sets on or near one line none had a negative width or was refused, except 3 of 300,000 slivers whose width is the 1e-13 m between two of their points. Still open: those slivers; flat sets that are still refused, depending on their kind up to about 1 in 3,000 (tilted grids with rounded coordinates 10 in 30,000, three distinct points with some repeated 4 in 30,000, three distinct points 1 in 30,000); and a few exactly coplanar sets on which the least-squares plane does not converge (`jacobi_sweeps`).
- **Errors as built.** Besides `TooFewPoints` and `Collinear`: `SeqFailed` when no start certifies (no iterate is ever returned), `SideViolation` when a certified zone leaves a point outside by more than `SIDE_TOL = 1e-11 m`, and `InvalidParams` for a wrong method, weights or constraint.

## Children

_Leaf: none._
