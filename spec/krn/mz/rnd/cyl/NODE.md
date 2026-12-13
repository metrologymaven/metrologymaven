---
id: KRN.MZ.RND.CYL
title: Minimum-zone cylinder
level: 4
parent: KRN.MZ.RND
kind: feature
status: leaf
phase: P0
size: M
owners: []
claimed_by:
satisfies: [REQ-KRN.MZ.RND-001, REQ-KRN.MZ.RND-003, REQ-KRN.MZ.RND-005, REQ-KRN.MZ.RND-006, REQ-KRN.MZ.RND-007]
covers: [GOM.CON.19, PW.CON.05]
depends_on: [KRN.LSQ.AXIS.CYL, KRN.SOLV.SEQ, KRN.SOLV.CERT, KRN.MZ.VOR, KRN.MZ.LIN.FLAT, KRN.ENV.MCC.CYL, KRN.MAN.CARD]
uses_artifacts: [UNC.RDL.FREEZE]
side_effect: W2
determinism: D0
cli: [fid fit mz-cylinder]
mcp: [fit_mz_cylinder]
journal: [fit.mz_cylinder@1]
updated: 2026-12-13
---

# KRN.MZ.RND.CYL: Minimum-zone cylinder

## Purpose

Cylindricity: the pair of coaxial cylinders with the smallest radial separation containing all points. It is the hardest TraCIM Chebyshev case: non-convex in the axis direction, so it linearises in two tangent-plane axis parameters, axis point and the two radii about the least-squares cylinder, and then searches every axis direction for a narrower zone. The result is a width and a proven lower bound of it.

## Scope

**In:** algorithm `fit.cylinder.mz@1.0.0`; axis by two tangent-plane parameters, re-parameterised after each accepted step; LP steps via `KRN.SOLV.SEQ`; a branch and bound over every axis direction; coverage guards (angular coverage about the axis and axial extent relative to radius); certificate and recomputed width; the command; a spec card.
**Out:** circle and sphere (`KRN.MZ.RND.CIRC`, `KRN.MZ.RND.SPH`); the least-squares cylinder (`KRN.LSQ.AXIS.CYL`); cylindricity evaluation (`GDT`).

## Requirements

- **REQ-KRN.MZ.RND.CYL-001** The module shall compute the minimum-zone cylinder implementing the `Fit` trait, from the least-squares cylinder, through `KRN.SOLV.SEQ`.
- **REQ-KRN.MZ.RND.CYL-002** If angular coverage about the axis or axial extent relative to the radius is below its configured threshold, then the fit shall return `InsufficientCoverage` or `IllConditioned{measure: "aspect"}`.
- **REQ-KRN.MZ.RND.CYL-003** The reported width shall be the spread of every point about the final axis, so that the zone contains them all.
- **REQ-KRN.MZ.RND.CYL-004** On the PTB TraCIM Chebyshev cylinder sets from the frozen RDL release, each fit shall be within 1/10 of the TraCIM default maximum permissible errors [unverified].
- **REQ-KRN.MZ.RND.CYL-005** When the command is committed, the system shall journal one `fit.mz_cylinder@1` event with algorithm ID, parameter digest, input digest, seed and output digest; a dry run shall return the R1 result and journal nothing.
- **REQ-KRN.MZ.RND.CYL-006** The fit shall report a lower bound of the width that holds for every cylinder, from a search over every axis direction.
- **REQ-KRN.MZ.RND.CYL-007** If the width and the bound differ by more than 1 % of the width plus 2e-12 of the size of the part (its root-mean-square distance from the mean point), then the fit shall be marked `local_optimum_only` and refused through the trait.
- **REQ-KRN.MZ.RND.CYL-008** Where six contacts are a proven local minimum, the fit shall carry their certificate.

## Acceptance criteria

- **AC-1** Given the TraCIM Chebyshev cylinder sets (`rdl/tracim-cheb-v0`, from `UNC.RDL.FREEZE` at CI time), when `fid fit mz-cylinder --json` runs on each case, then parameters and width are within 1/10 of the TraCIM default MPE [unverified].
- **AC-2** Given fixture `fixtures/fit/mz-cyl-v1` (planted zones with lobing, taper and bending, full and half circumference), then widths equal the planted zones within 1e-9 m and the lower bounds are not above them. A fit whose width is not proven to within 1 % has `local_optimum_only` set.
- **AC-3** (error path) Given a 60-degree sector with a 120-degree threshold, then the fit returns `InsufficientCoverage` and journals nothing.
- **AC-4** Given AC-2 on x86-64, ARM64 and wasm32 with the same seed, then output digests are identical; replay in exact mode is `IDENTICAL`.

## Design

- **Registry command(s):** `fit.mz_cylinder@1`, W2 (dry-run R1). Params: point-set handle (`PointsView`), seed of the least-squares start, coverage threshold, `SeqConfig`. Result: `FittedFeature::Cylinder` (mean cylinder), zone width and its lower bound (m), contacts, certificate, `local_optimum_only`.
- **Algorithm:** linearised radial deviations on a growing subset of the points; LP steps via `fid_solv::seq::solve`; `ActiveSetProblem` callbacks; certify via `fid_solv::cert::certify_set`; fewer than six contacts by Newton's method on their optimality conditions; branch and bound over the axis directions with `KRN.MZ.VOR` and the minimum-width strip as bounds (module documentation of `mz_cyl` and `mz_cyl::global`).
- **Errors:** the contract's and the least-squares cylinder's, `InsufficientCoverage`, `IllConditioned{measure: "aspect"}`, `SeqFailed`, `SideViolation`; through the trait `FlaggedFit`.
- **Determinism:** D0 for a given seed.
- **Performance budget:** 100 000 points < 1.5 s (measured 0.35 to 0.6 s on a desktop, 2026-12-13, 3-lobed and tapered; see Open questions for long and symmetric parts).
- **Crate:** `fid-fit` (module `mz_cyl`).

## Test fixtures

TraCIM Chebyshev sets from `UNC.RDL.FREEZE` (terms [unverified]). `fixtures/fit/mz-cyl-v1`: seeded generator, CC-BY-4.0.

## Build prompt

> In crate `fid-fit` (pure Rust, f64, no I/O, no `unsafe`; depends on `fid-num` and `fid-solv`), add module `mz_cyl` implementing the `Fit` trait for `fit.cylinder.mz@1.0.0`: least-squares cylinder start, axis by two tangent-plane parameters, LP steps minimise the difference of the two radii via `fid_solv::seq::solve`, certificate via `fid_solv::cert::certify_set`, width measured over every point, a lower bound from a branch and bound over every axis direction with `local_optimum_only` when they differ by more than 1 %, `InsufficientCoverage` and `IllConditioned{measure: "aspect"}` guards. Add the registry data row `fit.mz_cylinder@1` (W2, dry-run R1, D0 per seed; CLI `fid fit mz-cylinder`; MCP `fit_mz_cylinder`; one journal event with algorithm ID, parameter digest, input digest, seed, output digest) and a spec card. Tests: TraCIM Chebyshev cylinder sets at CI time, `fixtures/fit/mz-cyl-v1` incl. local-optimum flag, sector error, cross-target digests on x86-64/ARM64/wasm32, exact replay IDENTICAL. KNP-1: no FMA, transcendentals via `fid_num::f`, no `f64::min`/`max`, no HashMap/HashSet, no SIMD dispatch; no reference-dataset constants in source; deny `unwrap`/`expect`/`panic`. Acceptance: AC-1..AC-4 of spec node KRN.MZ.RND.CYL.

## Open questions

- **Enclosure obligation (from KRN.SOLV.CERT.RECOMP, #321):** every `ActiveSetProblem` must implement `value_enclosure`, and a nonlinear one also `residual_enclosure` and `jacobian_enclosure`; otherwise recomputation, and so `certify`, fails with `BoundNotProven`. For a linear problem the proven bound applies to the f64 data as given (the Jacobian and residuals at p = 0 are taken as the exact system).
- **Partial build (`fid-fit` module `mz_cyl`, not marked built).** Done: `fit.cylinder.mz@1.0.0` through the `Fit` trait, the guards of REQ-002, the spec card `crates/fid-fit/cards/fit.cylinder.mz@1.0.0.toml`, the command data row, and in `crates/fid-fit/tests/mz_cyl.rs` AC-2, AC-3's refusal and AC-4's output pin. Remaining: (1) the registry, CLI, MCP and journal layer (REQ-005, AC-3's "journals nothing", AC-4's exact replay), which waits for `CORE.REG` to read kernel fit rows, as for `KRN.MZ.LIN.LINE3`; (2) REQ-004 and AC-1 on the TraCIM sets (`UNC.RDL.FREEZE`), not run.
- **Maintainer decision (2026-12-13): a search over every direction instead of a multi-start.** Starts that agree do not show that no better axis exists. The search gives a number, the lower bound, that does. REQ-001, REQ-003, AC-2, Scope, Design and the build prompt were changed to match, with REQ-006 to REQ-008 new. The parent's REQ-002 (multi-start) and REQ-004 (width from the contacts) now name the circle and the sphere only, its new REQ-007 asks for the bound here, and it says that `KRN.MZ.VOR` is in this fit's call path. "Near-equal optima" left AC-2: either one is a right answer when the width is proven.
- **What the bound rests on.** The inequalities in `mz_cyl/global.rs`, the minimum-zone circle of `KRN.MZ.VOR` and the minimum-width strip, in `f64` with an allowance for rounding of 1e-13 of the size of the part, and of 1e-9 of it where the zone is a straight strip (an axis too far away to tell from one). In the second review of #781 no bound was above the true width in 340,000 planted zones and 3,600 whole fits. That allowance is an estimate, not a proof: the bound is not computed in interval arithmetic.
- **The bound needs the exact circle to be exact.** The review found sets on which `KRN.MZ.VOR` returned too wide a circle, which would have put the bound too high. They are fixed there (2026-12-13); this module still computes the width from the centre itself.
- **Long parts.** Seen across, all points of a part of length L and diameter D have a zone of one diameter, and the bound of all points loses about L h for directions within h. That took (L / D)^2 directions, and every full cylinder from 20 diameters on was refused (review of #781). A direction is now tried first on the points of a few short slabs across the part. Of 236 noisy parts 1 to 300 diameters long, full or 90 or 45 degrees of one, one was marked, with 60 points in six rings on 45 degrees.
- **Time.** One fit tests at most 131,072 directions, in 2,048 passes and a fixed amount of work, and it stops as soon as the bound is within 0.5 % of the width after 4,096 directions, or within 1 % after 16,384. The search keeps what it has proven when the fit starts again from a better axis, up to forty times. Symmetric parts with one defect are the slow ones, because many directions are nearly as good as the best. In the last review of #781 four even rings with one dent or bump took 20 to 40 s; with the stop at 1 %, the three that were timed again took 8 to 11 s, and eight similar ones 1 to 12 s. The 236 noisy parts took 0.3 to 5 s on average and 14 s at most, and two rings up to 21 s before that stop. Points on a ball, for which there is no good cylinder, end marked after 5 to 15 s. 100,000 points of a lobed and tapered part took 0.35 to 0.6 s.
- **Measured against another solver (before the changes above).** 1,000 random hard cases (10 to 110 points; short, half-round, oval, box-shaped, with form up to half the size) against a separate program, and 2,100 cases of 14 shapes by the reviewer against another: no bound was above the width of a cylinder either program found, and no fit that is not marked was more than 0.4 % too wide. 45 of the 1,000 were marked, 34 of them boxes; 21 were refused, all with form above a tenth of the size, because the least-squares cylinder to start from was refused.
- **Still marked.** Some boxes, balls, a few parts measured in few rings (one of three with four rings of 36 points and a dent), and some sparse narrow sectors or grids on them: the limits end the search before the width is proven.
- **Two nearly equal encoders.** `Out` in `mz_cyl/encode.rs` and `mz_line3/encode.rs` could be shared.
- **No fixed axis direction.** The constraint is refused; with the direction given the problem is the circle of `KRN.MZ.VOR`.

## Children

_Leaf: none._
