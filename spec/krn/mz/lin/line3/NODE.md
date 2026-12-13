---
id: KRN.MZ.LIN.LINE3
title: Minimum-zone 3D line (SOCP)
level: 4
parent: KRN.MZ.LIN
kind: feature
status: leaf
phase: P0
size: M
owners: []
claimed_by:
satisfies: [REQ-KRN.MZ.LIN-001, REQ-KRN.MZ.LIN-002, REQ-KRN.MZ.LIN-004]
covers: [GOM.CON.19, PW.CON.05]
depends_on: [KRN.LSQ.LIN, KRN.SOLV.CONIC, KRN.SOLV.SEQ, KRN.SOLV.CERT, KRN.MAN.CARD]
uses_artifacts: [UNC.RDL.FREEZE]
side_effect: W2
determinism: D0
cli: [fid fit mz-line3d]
mcp: [fit_mz_line3d]
journal: [fit.mz_line3d@1]
updated: 2026-12-12
---

# KRN.MZ.LIN.LINE3: Minimum-zone 3D line (SOCP)

## Purpose

Straightness of an axis in space: the smallest cylinder containing all points, reported as the minimum-zone line (the cylinder's axis) and its diameter. Linearised about the least-squares line, each step is a second-order cone program (minimise r subject to the distance from each point to the axis being at most r). The zone width is recomputed from the critical points.

## Scope

**In:** algorithm `fit.line3d.mz@1.0.0`; direction by two tangent-plane parameters about the least-squares direction, axis point in the plane normal to it; sequential SOCP through `KRN.SOLV.SEQ`; active-set callbacks for `KRN.SOLV.CERT`; recomputed diameter; aspect-ratio guard (points' axial extent relative to their radial spread); the command; a spec card.
**Out:** the 2D line and plane (`KRN.MZ.LIN.FLAT`); minimum circumscribed cylinder with free radius semantics (`KRN.ENV.MCC.CYL`, which solves the same geometry for envelopes and is cross-checked against this leaf in CI).

## Requirements

- **REQ-KRN.MZ.LIN.LINE3-001** The module shall compute the minimum-zone 3D line implementing the `Fit` trait, from the least-squares 3D line, reporting the axis and the zone diameter.
- **REQ-KRN.MZ.LIN.LINE3-002** The reported diameter shall be recomputed from the critical point set at the final axis, and the result shall carry the certificate and `local_optimum_only` whenever the certificate check fails.
- **REQ-KRN.MZ.LIN.LINE3-003** If the points' axial extent is below the configured multiple of their radial spread (not line-like), then the fit shall return `IllConditioned{measure: "aspect"}`.
- **REQ-KRN.MZ.LIN.LINE3-004** On every frozen reference case for the 3D line, CI shall compare this leaf with `fit.cylinder.mcc` (`KRN.ENV.MCC.CYL`) on the same points and fail if the diameters differ by more than 1e-9 m [unverified].
- **REQ-KRN.MZ.LIN.LINE3-005** When the command is committed, the system shall journal one `fit.mz_line3d@1` event with algorithm ID, parameter digest, input digest, seed (null) and output digest; a dry run shall return the R1 result and journal nothing.

## Acceptance criteria

- **AC-1** Given fixture `fixtures/fit/mz-line3-v1` (seeded bent and twisted axes with known zones, 1 km from the origin), when `fid fit mz-line3d --json` runs, then diameters equal the analytic zones within 1e-10 m [unverified] and output digests are identical on x86-64, ARM64 and wasm32.
- **AC-2** Given open reference cases for 3D straightness in the frozen RDL release (`UNC.RDL.FREEZE`), then results agree with reference values within the suite tolerance [unverified; TraCIM may not include the 3D line].
- **AC-3** (error path) Given a disc-like point cloud, then the fit returns `IllConditioned{measure: "aspect"}` and journals nothing.
- **AC-4** Given a committed run, when replayed in exact mode, then the outcome is `IDENTICAL`; the spec card check passes.

## Design

- **Registry command(s):** `fit.mz_line3d@1`, W2 (dry-run R1). Params: point-set handle (`PointsView`), aspect threshold, `SeqConfig`. Result: `FittedFeature::Line3`, zone diameter (m), certificate, residual statistics.
- **Algorithm:** least-squares start; SOCP steps via `fid_solv::conic::solve_socp` inside `fid_solv::seq::solve`; `ActiveSetProblem` callbacks; certify via `fid_solv::cert::certify`.
- **Errors:** `TooFewPoints`, `IllConditioned`, `NotConverged`, `Solver`.
- **Determinism:** D0.
- **Performance budget:** 200 000 points < 400 ms [unverified until measured].
- **Crate:** `fid-fit` (module `mz_line3`).

## Test fixtures

`fixtures/fit/mz-line3-v1`: seeded generator, CC-BY-4.0. Reference cases from `UNC.RDL.FREEZE` at CI time.

## Build prompt

> In crate `fid-fit` (pure Rust, f64, no I/O, no `unsafe`; depends on `fid-num` and `fid-solv`), add module `mz_line3` implementing the `Fit` trait for `fit.line3d.mz@1.0.0`: least-squares 3D line start, direction by two tangent-plane parameters, sequential SOCP minimise r s.t. dist(p_i, axis) <= r via `fid_solv::seq::solve` and `fid_solv::conic::solve_socp`, `ActiveSetProblem` callbacks, certificate via `fid_solv::cert::certify`, diameter recomputed from critical points, `local_optimum_only` when the check fails, `IllConditioned{measure: "aspect"}` for non-line-like data. Add a CI test comparing with `fit.cylinder.mcc` on every frozen 3D-line case (fail > 1e-9 m). Add the registry data row `fit.mz_line3d@1` (W2, dry-run R1, D0; CLI `fid fit mz-line3d`; MCP `fit_mz_line3d`; one journal event with algorithm ID, parameter digest, input digest, seed, output digest) and a spec card. Tests: `fixtures/fit/mz-line3-v1`, open reference cases from the frozen RDL release, aspect error, cross-target digests on x86-64/ARM64/wasm32, exact replay IDENTICAL. KNP-1: no FMA, transcendentals via `fid_num::f`, no `f64::min`/`max`, no HashMap/HashSet, no SIMD dispatch; deny `unwrap`/`expect`/`panic`. Acceptance: AC-1..AC-4 of spec node KRN.MZ.LIN.LINE3.

## Open questions

- The CI comparison with `KRN.ENV.MCC.CYL` is a test-time dependency only (P1a leaf against a P0 leaf); until MCC exists, the job is skipped and says so.
- **Enclosure obligation (from KRN.SOLV.CERT.RECOMP, #321):** every `ActiveSetProblem` must implement `value_enclosure`, and a nonlinear one also `residual_enclosure` and `jacobian_enclosure`; otherwise recomputation, and so `certify`, fails with `BoundNotProven`. For a linear problem the proven bound applies to the f64 data as given (the Jacobian and residuals at p = 0 are taken as the exact system).
- As built (2026-12-12, landed from #607): the D0 digest pins in `crates/fid-fit/tests/mz_*.rs` were set on this build. CI checks them on Linux and Windows x86-64 and macOS ARM64. The wasm32 part of the digest-equality criterion (AC-1) is not run in CI yet and stays [unverified]. The pin was re-set once for the same `fid-solv` change: every field moved by about 2e-18 m at most, and the MCC cross-check still agrees within 1e-9.
- **Partial build (`fid-fit` module `mz_line3`, not marked built).** Done: `fit.line3.mz@1.0.0` with the free and fixed direction, the aspect guard, the SOCP-centred start, sequential linearisation with active-set certificates, the diameter recomputed from the critical points at the final axis (REQ-002), the spec card `crates/fid-fit/cards/fit.line3.mz@1.0.0.toml`, the command data row, and in `crates/fid-fit/tests/mz_line3.rs` AC-1's analytic diameters on `fixtures/fit/mz-line3-v1` (within 1e-10 m) and per-target output pin, REQ-004's comparison with `fit.cylinder.mc@1.0.0` on the fixture cases, AC-3's refusal and AC-4's card check. Remaining: (1) the registry, CLI, MCP and journal layer (REQ-005, AC-3's "journals nothing", AC-4's exact replay through the command), which waits for `CORE.REG` to read kernel fit rows, as for `KRN.LSQ.LIN` and `KRN.ENV.MCC.CYL`; (2) AC-2 and REQ-004 on frozen reference cases (`UNC.RDL.FREEZE`); (3) the wasm32 run of AC-1; (4) the performance budget (unmeasured).
- **Algorithm as built.** The SOCP (`fid_solv::conic::solve_socp`, interior point) only centres the start: the fixed-axis minimum enclosing circle about the least-squares axis. The `seq` steps are LPs (`Cone::Nonneg` over the linearised distances, `mz_line3/problem.rs` `local_problem`), not SOCPs as Scope and Design say. A free-direction `local_optimum_only: false` means the five starts (the SOCP-centred start and four small tilts) did not disagree and none converged without certifying; it is not a proof of the global minimum (the cap-cover cross-check of `KRN.ENV.MCC.CYL`, which solves the same geometry, is not run here). A fixed direction is convex: when no start certifies because the zone has exactly two antipodal contact positions (2 active rows where the certifier needs 3), the fit returns the circle on those contacts as diameter, centre and radius recomputed from the two contacts alone and checked to contain every point within `INSIDE_TOL = 1e-11 m` (the exact minimum for the direction; no certificate). Anything else fails closed (`SeqFailed`); the build from #607 returned the raw interior-point SOCP circle there.
- **Fails closed on realistic data (limitation).** (a) Planar bowed axes: all points in one plane through the axis give at most 3 contacts where the free certificate needs 5, so the free fit returns `SeqFailed { cause: "cert" }`; with the direction fixed the two-contact circle gives the bow's sagitta (test `bowed_planar_cloud_fails_closed_free_and_succeeds_fixed_axis`, a 100 mm bow with a 0.010 mm sagitta generated in the test). (b) An exact straight line whose coordinates carry only rounding error (tilted, 1 km from the origin) returns `SeqFailed` (`step_bound_collapsed`): the zone is rounding noise. (c) A fixed direction whose points are all contacts (three points on a circle) returns `SeqFailed { cause: "cert" }`; one interior point more and it certifies. (d) Points on an exact cylinder: #607 recorded `SeqFailed { cause: "cert" }`; on main the fit certifies the right diameter but flags it `local_optimum_only`. Open: a degenerate-active-set certificate (as for `KRN.ENV.MCC.CYL`'s oval sections), so that planar and exact cases get a zone rather than a refusal.
- **Errors as built.** REQ-003's aspect refusal is `IllConditionedMeasure { measure: "aspect", value }` with `value = axial extent / radial spread` (code `ill_conditioned`). A near-isotropic disc is already refused by the least-squares 3D line's eigenvalue-ratio check (`IllConditioned { cond }`, passed through) before the aspect guard runs. Also `SeqFailed` (no start certified) and `SideViolation` (a point beyond the recomputed radius by more than `INSIDE_TOL`).
- **Names.** The algorithm ID and command name use the shared contract's slugs, `fit.line3.mz@1.0.0` / `fit.mz_line3@1` (the text above says `fit.line3d.mz@1.0.0` / `fit.mz_line3d@1`), and the MCC comparison uses `fit.cylinder.mc@1.0.0` (the text says `fit.cylinder.mcc`), as `KRN.ENV.MCC.CYL` and `KRN.ENV.MIC.CIRSPH` did.

## Children

_Leaf: none._
