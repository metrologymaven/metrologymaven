---
id: KRN.LSQ.AXIS.CYL
title: Least-squares cylinder
level: 4
parent: KRN.LSQ.AXIS
kind: feature
status: leaf
phase: P0
size: M
owners: []
claimed_by:
satisfies: [REQ-KRN.LSQ.AXIS-001, REQ-KRN.LSQ.AXIS-002, REQ-KRN.LSQ.AXIS-003, REQ-KRN.LSQ.AXIS-005, REQ-KRN.LSQ.AXIS-006]
covers: [GOM.CON.18, PW.CON.02, SA.REL.01]
depends_on: [KRN.LSQ.TRAIT, KRN.LSQ.INIT, KRN.SOLV.NLLS, KRN.SOLV.MSTART, KRN.MAN.CARD]
uses_artifacts: [UNC.RDL.FREEZE]
side_effect: W2
determinism: D0
cli: [fid fit ls-cylinder]
mcp: [fit_ls_cylinder]
journal: [fit.ls_cylinder@1]
updated: 2026-12-16
---

# KRN.LSQ.AXIS.CYL: Least-squares cylinder

## Purpose

The orthogonal-distance least-squares cylinder, the most measured axial feature and a TraCIM Gaussian primitive. It is non-convex in the axis direction, so it runs every start from `KRN.LSQ.INIT` through `KRN.SOLV.MSTART` and flags disagreement. Its result is also the start for minimum-zone, envelope and tangential cylinders.

## Scope

**In:** algorithm `fit.cylinder.ls@1.0.0`; residual r_i = dist(p_i, axis) - R; axis parameterised by two tangent-plane parameters about the current axis with the axis point re-centred to the foot of the centroid after each accepted step; constraints fixed radius and fixed axis direction; multi-start and agreement; diagnostics; the command; a spec card.
**Out:** start heuristics (`KRN.LSQ.INIT`); cone and torus (`KRN.LSQ.AXIS.CONE`, `KRN.LSQ.AXIS.TORUS`); MZ, MCC, MIC and tangential cylinders (`KRN.MZ.RND`, `KRN.ENV`).

## Requirements

- **REQ-KRN.LSQ.AXIS.CYL-001** The module shall fit a cylinder by minimising the sum of squared orthogonal distances, with the axis direction parameterised by two tangent-plane parameters about the current estimate and re-parameterised after every accepted step.
- **REQ-KRN.LSQ.AXIS.CYL-002** The fit shall run every start in the `StartSpec` from `KRN.LSQ.INIT` through `KRN.SOLV.MSTART`, select by the MSTART rule, and set `local_optimum_only` when starts disagree beyond the spec's tolerances.
- **REQ-KRN.LSQ.AXIS.CYL-003** On the PTB TraCIM Gaussian cylinder test sets and the NIST algorithm-testing cylinder datasets from the frozen RDL release, each fit shall be within 1/10 of the TraCIM default maximum permissible errors [unverified].
- **REQ-KRN.LSQ.AXIS.CYL-004** With a fixed radius, the radius shall not be a parameter; with a fixed axis direction, the problem shall reduce to a 2D circle fit of the projected points and the result shall equal `fit.circle2d.ls` on them bit for bit.
- **REQ-KRN.LSQ.AXIS.CYL-005** Each result shall report gradient norm, Jacobian rank, condition number, iteration count, residual statistics, the start list and per-start outcomes.
- **REQ-KRN.LSQ.AXIS.CYL-006** When the command is committed, the system shall journal one `fit.ls_cylinder@1` event with algorithm ID, parameter digest, input digest, seed and output digest; a dry run shall return the R1 result and journal nothing.
- **REQ-KRN.LSQ.AXIS.CYL-007** If neither an axis direction nor a start is given, then the fit shall also solve from the three principal axes and the 49 directions with integer components up to 2, with at most 80 of the points, and run its starts again about the best cylinder found if that has a lower RMS on all points or the fit was refused as `multi_start` or `implausible_fit`.

## Acceptance criteria

- **AC-1** Given the TraCIM Gaussian cylinder sets in RDL release `rdl/tracim-gauss-v0` (from `UNC.RDL.FREEZE` at CI time), when `fid fit ls-cylinder --json` runs on each case, then every parameter error is within 1/10 of the TraCIM default MPE [unverified].
- **AC-2** Given the NIST algorithm-testing cylinder datasets `rdl/nist-ats-v0`, then reference parameters are reproduced within the same limits [unverified].
- **AC-3** Given fixture `fixtures/fit/axis-cyl-v1` (seeded cylinders, 30-degree to full arcs, 1 km from the origin), when fitted on x86-64, ARM64 and wasm32 with the same seed, then output digests are identical; on 30-degree arcs with two plausible axes, `local_optimum_only` is set.
- **AC-4** (error path) Given 4 points, then the fit returns `TooFewPoints` and journals nothing; given coplanar points on a circle, it returns `IllConditioned` with the condition number.
- **AC-5** Given a committed run, when replayed in exact mode, then the outcome is `IDENTICAL`; the spec card check passes.

## Design

- **Registry command(s):** `fit.ls_cylinder@1`, W2 (dry-run R1). Params: point-set handle (`PointsView`), seed, optional fixed radius (m), optional fixed axis direction, `NllsConfig`, `StartSpec` overrides. Result: `FittedFeature::Cylinder`, residual statistics (m), diagnostics, multi-start summary.
- **Algorithm:** centred and scaled input (TRAIT); analytic Jacobian of distance-to-axis; `fid_solv::nlls` (Levenberg-Marquardt); `fid_solv::mstart`. References: Forbes 1989, "Least-squares best-fit geometric elements" (NPL report) [unverified citation]; Shakarji 1998 (NIST ATS fits).
- **Wrong-axis check (as built).** Multi-start agreement is not proof of correctness: every start can converge to the same wrong axis (review of #358). Two rules, with `rms` the fit's residual RMS:
  - **Certificate (`ImplausibleFit`, code `implausible_fit`).** `bound_rms` is the RMS of the best plane the cylinder family tends to as its radius grows: the least-squares plane without constraints, the best plane containing the axis direction with a fixed direction (the least-squares line of the projections). The family's least-squares infimum is at most the bound's, so a converged fit with `rms >= (1 + 1e-9) bound_rms` is not the global optimum, or none exists. A fixed radius has no plane limit and no certificate.
  - **Flag (`suspect_axis`: axis weakly determined or wrong).** `ratio = rms / plane_rms` with `plane_rms` the least-squares plane's RMS; flagged when `ratio > 0.3` [unverified]. The review of #362 recomputed all 27 reference cases (agreement within 3e-12 at 1 km) and searched the fixture's minima: no wrong minimum fell below a ratio of 0.44 (a wrong axis on a half cylinder is about 0.47), and well-determined correct fits stay below 0.01, so 0.3 leaves a margin below the 0.44 floor. On the fixture's 12 short noisy 30-degree arcs (see Open questions) the flag also marks weakly determined correct axes: 3 of the 12 are flagged, and all match the reference. Points on two rings have wrong minima below 0.44 and even below 0.3, which this flag does not see; the search below is for those. With a fixed radius the ratio mostly measures the mismatch between the fixed and the data's radius.
  - **Trait (fail closed).** `Fit::fit` refuses a fit with `local_optimum_only` or `suspect_axis` as `FlaggedFit` (code `flagged_fit`), so a generic caller never receives a flagged fit unflagged; `fit_cylinder` returns flagged fits with their flags.
- **Polishing step.** A residual is a distance minus the radius, so it has the rounding errors of the distance, and close to the minimum the sum of squares cannot tell a better step from a worse one. The fit then goes by the gradient. If a step with a damping of at most 1e-6 and a length of at most 1e-6 (scaled) is rejected, it is taken after all when the sum of squares grows by no more than rounding and the largest component of the scaled gradient falls below a quarter.
  - **On short arcs (2026-12-16).** Until then this was done only up to a condition of 100. The fit's bound for the condition is about 290 at 30 degrees, 2 600 at 10 and 10 400 at 5. There the fit rejected good steps and stopped early. The limit is now that of the fast path, 1e5.
  - **Before a start counts as converged.** A start whose sum of squares no longer changes under damping has only shown that so short a step is hidden by rounding. It now goes on undamped once, until the first step that is not accepted. Without that a few starts stayed further away than the agreement tolerance, and the fit was flagged although all starts had found the same cylinder. This makes such flags fewer, but not zero: on arcs of 4 to 14 degrees with 6 to 10 points some starts still end about one tolerance apart, and a few good fits are flagged that were not before.
  - **Measured** against generated references (`KRN.MAN.VAL.TRUTH`). With six seeds and ten cases each the largest error of the radius for 5 degrees went from 3.7e-8 to 2.6e-11 m at 10 m, and from 1.6e-9 to 1.4e-13 m at 0.1 m. With 60 other seeds the largest at 10 m are 2.7e-10 m for 5 degrees, 1.2e-10 m for 10 and 3.7e-11 m for 30. Why a few cases are ten times worse than the rest is not known. The largest error of a direction for cylinders of 1 m with 1 % of noise went from 8.0e-10 to 1.2e-10 rad.
  - **Refusals.** Two samples of random arcs: 20 000 of 3 to 33 degrees with 6 to 45 points, and 40 000 of 4 to 14 degrees with 6 to 10 points, 10 to 100 radii from the origin. In the first, one flag `local_optimum_only` disappeared and none came. In the second 18 of 3 309 disappeared and 6 came. Of these, two fits now have a start that ends at a different minimum, and in others the starts differ by about the tolerance of 1e-6.
  - **Sphere and circle** use the general solver, which has the same weakness and is not changed: with 1 % of noise a sphere at 10 m is off by up to 9.1e-9 m.
- **Search (REQ-007, 2026-12-13).** INIT ranks its directions by an algebraic residual. A direction far from the axis can have the lowest one, often with few points, and also with many if they lie on two rings. All eight starts then end at a wrong cylinder and agree.
  - **Measured.** 17 398 random sets of 6 to 1 000 points on a cylinder (radius 20 mm, length 10 to 320 mm, 4 µm of form; scattered, on two rings or on three lines; full, half and quarter turns and 30 degrees), against the best of 200 directions spread evenly over the half sphere. An RMS more than 1 % above it, without a flag: 1 358 sets before the search and 2 with it. Most are two rings: 503 of 1 999 sets of 6 to 9 points, and 57 of 600 sets of 200 to 999. Good sets that were refused: 75 before, none with it.
  - **What is left.** Of 1 500 sets each of 65 to 965 points, the result was silently worse than the best known one in 4 with a ring and one to five points far from it (up to 3 times its RMS) and in 23 on a spiral (less than 1.5 times). The independent review, with 18 patterns and 33 000 sets, found no set that came out worse than before the search and no success that became a refusal. So this is no proof of the global optimum.
  - **Choices.** The 16 directions of INIT instead of 52 miss up to 1 % of the sets of few points on two rings. Solving only from the directions with the best circles misses many more. The 64 points are mixed over the list, because an even step through points that alternate between two rings takes one ring only. 16 points that lie far apart are added. Without them, 60 instead of 4 of the 1 500 sets with one to five far points were wrong, and 19 instead of none with a second ring of 5 % of the points.
  - **Cost.** On a laptop, release build: 0.2 ms before and 0.8 ms with it for 8 points, 0.1 and 2.3 ms for 64, 0.5 and 4.5 ms for 1 000, 3.3 and 9 ms for 10 000, 31 and 43 ms for 100 000. Where the search finds a better cylinder, all starts are run twice, and a set on which they converge slowly then takes twice as long.
  - **Bits.** The second run happens only if the first is beaten by more than rounding, so the recorded cases keep their bits but for `shortarc-3`, which was wrong.
- **Errors:** `TooFewPoints`, `Coplanar`, `IllConditioned`, `NotConverged`, `Solver`, `MultiStartFailed` (code `multi_start`, every start failed), `ImplausibleFit` (code `implausible_fit`), `FlaggedFit` (code `flagged_fit`, trait only).
- **Determinism:** D0 for a given seed.
- **Performance budget:** 1 M points, 8 starts < 1.5 s [unverified until measured].
- **Crate:** `fid-fit` (module `ls_cyl`).

## Test fixtures

TraCIM Gaussian and NIST ATS cylinder datasets from the RDL release (`UNC.RDL.FREEZE`; licence and redistribution terms [unverified]; fetched at CI time, not committed). `fixtures/fit/axis-cyl-v1`: seeded generator, CC-BY-4.0. As built: `fixtures/fit/make_axis_cyl_fixtures.py` (stdlib, 60-digit Decimal, no libm) computes each case's least-squares cylinder by Gauss-Newton in Decimal on the rounded input. It covers coverage 360/180/90/60/30 degrees with axes 0.01 m, 0.3 m and 1 km from the origin, half cylinders 1.066 radii long (and a sweep 1.03 to 1.11) where the principal axes mix, fixed-radius and fixed-direction cases, 12 short noisy 30-degree arcs, a one-start wrong-axis case, 4 points and a coplanar circle.

## Build prompt

> In crate `fid-fit` (pure Rust, f64, no I/O, no `unsafe`; depends on `fid-num` and `fid-solv`), add module `ls_cyl` implementing the `Fit` trait for `fit.cylinder.ls@1.0.0`: residuals dist(p, axis) - R on centred, scaled data; axis by two tangent-plane parameters re-parameterised after each accepted step; analytic Jacobian; `fid_solv::nlls` LM; all starts from `ls_init`'s `StartSpec` via `fid_solv::mstart` with `local_optimum_only` on disagreement; fixed radius and fixed axis direction (the latter equals `fit.circle2d.ls` on projected points bit for bit). Report diagnostics, residual statistics, starts and per-start outcomes. Add the registry data row `fit.ls_cylinder@1` (W2, dry-run R1, D0 per seed; CLI `fid fit ls-cylinder`; MCP `fit_ls_cylinder`; one journal event with algorithm ID, parameter digest, input digest, seed, output digest) and a spec card. Tests: TraCIM Gaussian and NIST ATS cylinder sets from the frozen RDL release at CI time (1/10 of TraCIM default MPE), `fixtures/fit/axis-cyl-v1` cross-target digests on x86-64/ARM64/wasm32 and partial-arc flag, error paths, exact replay IDENTICAL. KNP-1: no FMA, transcendentals via `fid_num::f`, no `f64::min`/`max`, no HashMap/HashSet, no SIMD dispatch; no reference-dataset constants in source; deny `unwrap`/`expect`/`panic`. Acceptance: AC-1..AC-5 of spec node KRN.LSQ.AXIS.CYL.

## Open questions

- **The warm start (rule 5a of `ls_cyl`) can lose `local_optimum_only` (review of PR 809, 2026-12-24).** With 512 points or more, a first descent on 128 of them can bring all starts to the same worse minimum, and the flag is then not set. On 39 395 clouds built to provoke it (rings with a few far points, points on two cylinders) 510 gave the same cylinder with the flag only without the warm start, 85 with the flag only with it; a worse minimum without a flag came 7 times with it and 8 times without. In one case the axis was 16 degrees from the one found without the stage, with an RMS 0.2 % higher. Without the stage 2 500 clouds of 512 points or more gave the same bits as before the PR. The sentence in the module that every fit chose the same minimum is too strong. Measured on the PR merged with main, not on a version that has `axis_ambiguous`. The reviewer proposes to switch the stage off; it helps on exact cylinders (0.57 to 0.28 ms for 2 000 points) and little on noisy ones (1.05 to 0.90 ms).
- **Points on more than one cylinder (2026-12-23).** The `Fit` trait and `fit.cylinder` refuse points that also lie on another cylinder (`axis_ambiguous`, module `ls_cyl::rivals`), give an answer whose radius is only somewhat in doubt with that doubt, and take a rough direction `near`; the rule, its limits and what was measured are in `KRN.ENV.MCC.CYL`.
- None beyond the parent's.
- **Partial build (#362, `fid-fit` module `ls_cyl`, not marked built).** Done: `fit.cylinder.ls@1.0.0` with fixed radius and fixed axis direction, INIT starts through `fid_solv::mstart`, `local_optimum_only`, the wrong-axis check, diagnostics and the multi-start record (`CylinderFit`), the spec card `crates/fid-fit/cards/fit.cylinder.ls@1.0.0.toml`, the command data row `fit.ls_cylinder@1` with optional multi-start and check fields, and AC-3 and AC-4 in `crates/fid-fit/tests/ls_cyl.rs`. Remaining: (1) the registry, CLI and MCP layer and the journal event (REQ-006, AC-5), which, as for `KRN.LSQ.LIN`, waits for `CORE.REG` to read the kernel's fit data rows; (2) AC-1 and AC-2, which need the TraCIM and NIST ATS sets in the RDL (`UNC.RDL.FREEZE`); (3) REQ-004's bit-identity of the fixed-direction fit with `fit.circle2d.ls`, which waits for `KRN.LSQ.RND`. The fixed-direction fit is a three-parameter circle fit of the projections from INIT's algebraic circle and must be made to share that leaf's rules when it is built.
- **Choices made at build time (confirm in review).** (a) REQ-001 says the axis is re-parameterised after every accepted step; the NLLS driver has no per-step hook, so the axis is re-anchored (foot of the centroid, new tangent-plane frame) after each converged solve and the solve repeated, at most 8 rounds; the reported diagnostics are those about the final axis. (b) AC-4's coplanar circle returns the contract's typed `Coplanar` (with the condition number), as the Errors list allows, not `IllConditioned`. (c) Outcomes are compared by `mstart` as parameters in INIT's start frame (tangents, metres) with INIT's tolerances. (d) `seed: None` uses seed 0.
- **AC-3's "two plausible axes" as found.** On 30-degree arcs 0.2 radii long with 40 to 100 micrometres of noise, `KRN.LSQ.INIT` often starts nearly perpendicular to the true axis (85 to 90 degrees off), and the starts end on several minima. With the search of REQ-007 all 12 fixture cases match the reference; 9 of them are flagged `local_optimum_only`, because their starts end on distinct minima, and through the trait every flagged one is `FlaggedFit`.
- **Re-anchoring reach.** The tangent-plane parameters are relative to INIT's frame and singular at 90 degrees from it, and the 15-degree start box does not reach that far, so a start cannot converge to an axis about 90 degrees from INIT's. When INIT's start is that far off (the short arcs above), the true axis is out of reach; the search of REQ-007 finds it. Re-anchoring after each converged solve helps only within a solve's reach. A later round that fails keeps the converged earlier round.
- **Request for `KRN.SOLV.NLLS`: a per-step hook** (a callback after each accepted step that may re-parameterise the problem), so the axis can be re-anchored after every accepted step as REQ-001 says, which would also extend the reach.
- Maintainer waiver 2026-12-16 (AGENTS rule 1), by the maintainer's agent under the standing delegation of such decisions: the paragraph on the polishing step in Design came in the PR with the code, because it records what the code does and measured.
- **Unsupported input.** INIT states a supported range only for the torus (at least 90 degrees of the major angle for fat tori); refusing input outside it belongs to `KRN.LSQ.AXIS.TORUS`. For the cylinder the wrong-axis check is the guard.

## Children

_Leaf: none._
