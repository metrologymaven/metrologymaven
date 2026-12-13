---
id: KRN.MZ.LIN.LINE3
title: Minimum-zone 3D line
level: 4
parent: KRN.MZ.LIN
kind: feature
status: leaf
phase: P0
size: M
owners: []
claimed_by:
satisfies: [REQ-KRN.MZ.LIN-001, REQ-KRN.MZ.LIN-004, REQ-KRN.MZ.LIN-005]
covers: [GOM.CON.19, PW.CON.05]
depends_on: [KRN.LSQ.LIN, KRN.ENV.MCC.CYL, KRN.MAN.CARD]
uses_artifacts: [UNC.RDL.FREEZE]
side_effect: W2
determinism: D0
cli: [fid fit mz-line3d]
mcp: [fit_mz_line3d]
journal: [fit.mz_line3d@1]
updated: 2026-12-13
---

# KRN.MZ.LIN.LINE3: Minimum-zone 3D line

## Purpose

Straightness of an axis in space: the thinnest cylinder that holds all points, reported as its axis, its diameter and a proven lower bound of that diameter.

## Scope

**In:** algorithm `fit.line3.mz@1.0.0`, free or with a fixed direction; the lower bound; the aspect-ratio guard (the points' extent along the axis relative to their distance from it); the command; a spec card.
**Out:** the 2D line and plane (`KRN.MZ.LIN.FLAT`); minimum circumscribed cylinder with free radius semantics (`KRN.ENV.MCC.CYL`, which solves the same geometry for envelopes and is cross-checked against this leaf in CI).

## Requirements

- **REQ-KRN.MZ.LIN.LINE3-001** The module shall compute the minimum-zone 3D line implementing the `Fit` trait, from the least-squares 3D line, reporting the axis and the zone diameter.
- **REQ-KRN.MZ.LIN.LINE3-002** The reported diameter shall be that of the critical points at the final axis and hold every point.
- **REQ-KRN.MZ.LIN.LINE3-007** The result shall carry a lower bound that no cylinder holding the points undercuts, less an allowance for rounding of 1e-15 of the largest distance of a point from the centroid.
- **REQ-KRN.MZ.LIN.LINE3-006** If the lower bound is more than 1 % below the diameter, beyond twice the allowance of REQ-007, then the result shall carry `local_optimum_only`.
- **REQ-KRN.MZ.LIN.LINE3-003** If the points' axial extent is below the configured multiple of their radial spread (not line-like), then the fit shall return `IllConditioned{measure: "aspect"}`.
- **REQ-KRN.MZ.LIN.LINE3-004** On every frozen reference case for the 3D line, CI shall compare this leaf with `fit.cylinder.mcc` (`KRN.ENV.MCC.CYL`) on the same points and fail if the diameters differ by more than 1e-9 m [unverified].
- **REQ-KRN.MZ.LIN.LINE3-005** When the command is committed, the system shall journal one `fit.mz_line3d@1` event with algorithm ID, parameter digest, input digest, seed (null) and output digest; a dry run shall return the R1 result and journal nothing.

## Acceptance criteria

- **AC-1** Given fixture `fixtures/fit/mz-line3-v1` (seeded bent and twisted axes with known zones, 1 km from the origin), when `fid fit mz-line3d --json` runs, then diameters equal the analytic zones within 1e-10 m [unverified] and output digests are identical on x86-64, ARM64 and wasm32.
- **AC-2** Given open reference cases for 3D straightness in the frozen RDL release (`UNC.RDL.FREEZE`), then results agree with reference values within the suite tolerance [unverified; TraCIM may not include the 3D line].
- **AC-3** (error path) Given a disc-like point cloud, then the fit returns `IllConditioned{measure: "aspect"}` and journals nothing.
- **AC-4** Given a committed run, when replayed in exact mode, then the outcome is `IDENTICAL`; the spec card check passes.

## Design

- **Registry command(s):** `fit.mz_line3d@1`, W2 (dry-run R1). Params: point-set handle (`PointsView`), aspect threshold. Result: `FittedFeature::Line3`, zone diameter (m), its lower bound, `local_optimum_only`, residual statistics.
- **Algorithm:** from the least-squares line, repeat: measure every distance within the slice across the current axis, and take the line whose largest such distance is least. That is a convex problem in five unknowns. It is solved by a barrier method and then Newton's method on the contacts. The module documentation in `mz_line3` has the proofs that no round makes the zone wider, but for rounding, and of the lower bound. Where that bound is too low (a part shorter than about ten times its width), the search over all directions of `KRN.ENV.MCC.CYL` decides whether any line is better by more than 1 %. A second search, limited to 4,096 directions, then looks for one that is better by more than 1e-6.
- **What an unflagged result means.** The least diameter is between the lower bound and the diameter. On thin parts the two agree to 1e-6 or better. On short parts, and on axes measured only at their two ends, the bound can stay 1 % below, and then the diameter can be up to 1 % too wide without `local_optimum_only`. Measured on 1,200 such sets: 3 were above the best result known, by at most 1.1e-6 of the diameter (without the second search 45, by up to 0.8 %). A reviewer's 10,000 sets had one at 1.2e-6.
- **Errors:** `SeqFailed{cause: "subset_rounds"}` (the set of points solved at once does not settle; never seen), `TooFewPoints`, `Collinear` (points that coincide), `IllConditioned` and `IllConditionedMeasure{measure: "aspect"}`, `InvalidParams`.
- **Determinism:** D0.
- **Performance budget:** 200 000 points < 400 ms. Measured: met by thin parts, missed by wide ones (100 000 points of a tube three times as long as wide: 0.7 to 0.9 s; 1 000 000: 12 to 13 s). Round and bulging sets are the slowest: an ellipsoid 8 % longer than wide takes 5 s at 100 000 points and 41 s at 1 000 000. The search's work is limited, so large sets of such shapes can end with `local_optimum_only`: seen for that ellipsoid at 1 000 000 points and in one run at 100 000, and for one 50 % longer than wide at 1 000 000.
- **Crate:** `fid-fit` (module `mz_line3`).

## Test fixtures

`fixtures/fit/mz-line3-v1`: seeded generator, CC-BY-4.0. Reference cases from `UNC.RDL.FREEZE` at CI time.

## Build prompt

> In crate `fid-fit` (pure Rust, f64, no I/O, no `unsafe`), module `mz_line3` implements the `Fit` trait for `fit.line3.mz@1.0.0` as the Design section says: diameter from the critical points, lower bound, `local_optimum_only` by REQ-006, `IllConditionedMeasure{measure: "aspect"}` for points that are not line-like. A CI test compares it with `fit.cylinder.mc` (fail > 1e-9 m). Registry data row `fit.mz_line3@1` (W2, dry-run R1, D0) and a spec card. KNP-1: no FMA, transcendentals via `fid_num::f`, no `f64::min`/`max`, no HashMap/HashSet, no SIMD dispatch; deny `unwrap`/`expect`/`panic`. Acceptance: AC-1..AC-4.

## Open questions

- The CI comparison with `KRN.ENV.MCC.CYL` is a test-time dependency only (P1a leaf against a P0 leaf); until MCC exists, the job is skipped and says so.
- **New method (maintainer decision, 2026-12-13).** The first version linearised the distances and asked for a certificate with five independent contacts. A median line bowed in one plane has three, so the fit refused it, and also S curves, helices and nearly straight lines: 200 of 200 plain bows of 0.01 mm on 100 mm, and 122 of 200 random lines with 0.01 mm of noise. Those are the parts straightness of an axis is for. The present method needs no particular number of contacts, and its lower bound is a proof, where the agreement of five starts was not.
- **Certificate.** REQ-KRN.MZ-004 asks for the multipliers and the outcome of a local optimality check. This leaf's certificate has the critical points and the gap between the diameter and its proven lower bound, which says more than a local check. The multipliers are the contacts' weights; they are not reported yet. REQ-KRN.MZ-004 stays as it is until that is decided for all its leaves.
- **Partial build (`fid-fit` module `mz_line3`, not marked built).** Done: the fit with a free and a fixed direction, the lower bound, the aspect guard, the spec card, the command data row, and in `crates/fid-fit/tests/mz_line3.rs` AC-1's analytic diameters on `fixtures/fit/mz-line3-v1` and the output pin, REQ-004's comparison with `fit.cylinder.mc@1.0.0` on the fixture cases, AC-3's refusal and AC-4's card check. Remaining: (1) the registry, CLI, MCP and journal layer (REQ-005, AC-3's "journals nothing", AC-4's exact replay through the command), which waits for `CORE.REG` to read kernel fit rows, as for `KRN.LSQ.LIN` and `KRN.ENV.MCC.CYL`; (2) AC-2 and REQ-004 on frozen reference cases (`UNC.RDL.FREEZE`).
- **Aspect guard.** A near-isotropic disc is already refused by the least-squares line (`IllConditioned{cond}`, passed through) before the guard runs.
- **Names.** The algorithm ID and command name use the shared contract's slugs, `fit.line3.mz@1.0.0` / `fit.mz_line3@1` (the text above says `fit.line3d.mz@1.0.0` / `fit.mz_line3d@1`), and the MCC comparison uses `fit.cylinder.mc@1.0.0` (the text says `fit.cylinder.mcc`), as `KRN.ENV.MCC.CYL` and `KRN.ENV.MIC.CIRSPH` did.

## Children

_Leaf: none._
