---
id: KRN.ENV.MIC.CYL
title: Maximum inscribed cylinder
level: 4
parent: KRN.ENV.MIC
kind: feature
status: leaf
phase: P1a
size: M
owners: []
claimed_by:
satisfies: [REQ-KRN.ENV.MIC-001, REQ-KRN.ENV.MIC-005]
covers: [GOM.CON.20, PW.CON.05]
depends_on: [KRN.ENV.MIC.TR, KRN.LSQ.AXIS.CYL, KRN.SOLV.SEQ, KRN.SOLV.CERT, KRN.SOLV.MSTART, KRN.MAN.CARD]
uses_artifacts: [UNC.RDL.FREEZE]
side_effect: W2
determinism: D0
cli: [fid fit mic-cylinder]
mcp: [fit_mic_cylinder]
journal: [fit.mic_cylinder@1]
updated: 2026-12-23
---

# KRN.ENV.MIC.CYL: Maximum inscribed cylinder

## Purpose

The largest cylinder that fits inside the points: the mating envelope of a bore, used for Rule #1 and MMC bonus on holes. It is non-convex in both centre and axis, so the axis is linearised about the least-squares axis, the axis point is held in the trust region, and a deterministic multi-start reports when the optimum is only local.

## Scope

**In:** algorithm `fit.cylinder.mic@1.0.0`; axis by two tangent-plane parameters; axis point constrained to the trust region of `KRN.ENV.MIC.TR` (applied in the plane normal to the current axis); linearised LP steps; multi-start; contact set, certificate and `local_optimum_only`; optional fixed axis direction; the command; a spec card.
**Out:** circle and sphere (`KRN.ENV.MIC.CIRSPH`); trust region (`KRN.ENV.MIC.TR`); least-squares cylinder (`KRN.LSQ.AXIS.CYL`).

## Requirements

- **REQ-KRN.ENV.MIC.CYL-001** The module shall compute the maximum inscribed cylinder implementing the `Fit` trait, from the least-squares cylinder start, with the axis point inside the trust region.
- **REQ-KRN.ENV.MIC.CYL-002** The result shall carry the contact set, the radius recomputed from the contacts and final axis, the local optimality check, the multi-start agreement flag and `local_optimum_only` whenever global optimality is not proven.
- **REQ-KRN.ENV.MIC.CYL-003** If the optimum axis point lies on the trust-region boundary, then the fit shall return `unbounded_envelope` and no envelope.
- **REQ-KRN.ENV.MIC.CYL-004** When a fixed axis direction is given, the module shall solve the 2D maximum inscribed circle of the projected points (as in `KRN.ENV.MIC.CIRSPH`) and return it as a cylinder along that direction.
- **REQ-KRN.ENV.MIC.CYL-005** When the command is committed, the system shall journal one `fit.mic_cylinder@1` event with algorithm ID, parameter digest, input digest, seed and output digest; a dry run shall return the R1 result and journal nothing.
- **REQ-KRN.ENV.MIC.CYL-006** When the caller asks how far the axis can be from another one that is as good, the module shall give upper bounds, over the length of the points and over a given projected zone, of the distance between the reported axis and every axis in the trust region whose empty cylinder has a radius within `gap` of the largest, and of the angle between them; when the fit is not proven it shall give the reason and no number.
- **REQ-KRN.ENV.MIC.CYL-007** When higher datums hold the axis square to a direction, on a line or at a distance from an axis along a given direction, or wholly, the module shall give the largest empty cylinder whose axis obeys the hold in a stated region, and a proven bound of how much better its radius could be there.

## Acceptance criteria

- **AC-1** Given fixture `fixtures/fit/mic-cyl-v1` (seeded bores with lobing and taper, 2 000 to 200 000 points), when `fid fit mic-cylinder --tr-fraction 0.2 --seed 5 --json` runs, then the radius is within 1e-8 m of the generator's analytic inscribed radius [unverified] and no point lies inside the cylinder by more than 1e-12 m.
- **AC-2** Given a bore scanned over 90 degrees of circumference, then the fit returns `unbounded_envelope` and journals nothing.
- **AC-3** Given a fixed axis direction, then the result equals the 2D MIC circle of the projected points within 1e-12 m.
- **AC-4** Given AC-1 on x86-64, ARM64 and wasm32 with the same seed, then output digests are identical; replay in exact mode is `IDENTICAL`.
- **AC-5** Given short bores, bores with few or evenly worn contacts, with three contacts nearly on one side, and with a keyway, then no axis that a search independent of the bound finds within `gap` is farther from the reported one than the bound says, in shift, projected shift or tilt.
- **AC-6** Given holds of every kind and parts with form from 1e-3 to 1e-5 of 10 mm, then no axis that a dense scan or a random walk within the hold finds is better by more than the stated bound.

## Design

- **Registry command(s):** `fit.mic_cylinder@1`, W2 (dry-run R1). Params: point-set handle (`PointsView`), `tr_fraction` (required), `boundary_tol`, seed, optional fixed axis direction, `SeqConfig`. Result: `FittedFeature::Cylinder`, contact set, certificate, multi-start summary, residual statistics.
- **Algorithm:** linearise each point's distance to the axis in the axis parameters, the axis point offsets and r; LP steps through `fid_solv::seq::solve`; multi-start over axis-direction perturbations; certify.
- **Errors:** `TooFewPoints`, `IllConditioned`, `UnboundedEnvelope`, `NotConverged`, `Solver`.
- **Determinism:** D0 for a given seed.
- **Performance budget:** 50 000 points with 8 starts < 600 ms [unverified until measured].
- **Crate:** `fid-fit` (module `mic_cyl`).

## Test fixtures

`fixtures/fit/mic-cyl-v1`: seeded generator with analytic inscribed radii and partial-coverage cases, CC-BY-4.0; open reference cases from `UNC.RDL.FREEZE` at CI time.

## Build prompt

> In crate `fid-fit` (pure Rust, f64, no I/O, no `unsafe`; depends on `fid-num` and `fid-solv`), add module `mic_cyl` implementing the `Fit` trait for `fit.cylinder.mic@1.0.0`: least-squares cylinder start, axis by two tangent-plane parameters, axis point held in the `mic_tr` trust region (required `tr_fraction`), linearised LP steps via `fid_solv::seq::solve`, multi-start via `fid_solv::mstart`, certificate via `fid_solv::cert::certify`, radius recomputed from contacts, `local_optimum_only` when unproven, `UnboundedEnvelope` on the boundary; a fixed axis direction reduces to the 2D MIC circle. Add the registry data row `fit.mic_cylinder@1` (W2, dry-run R1, D0 per seed; CLI `fid fit mic-cylinder`; MCP `fit_mic_cylinder`; one journal event with algorithm ID, parameter digest, input digest, seed, output digest) and a spec card. Tests: `fixtures/fit/mic-cyl-v1`, 90-degree partial bore error, fixed-direction equivalence, cross-target digests on x86-64/ARM64/wasm32, exact replay IDENTICAL. KNP-1: no FMA, transcendentals via `fid_num::f`, no `f64::min`/`max`, no HashMap/HashSet, no SIMD dispatch; deny `unwrap`/`expect`/`panic`. Acceptance: AC-1..AC-4 of spec node KRN.ENV.MIC.CYL.

## Open questions

- No NMI reference exists for the MIC cylinder [unverified]; evidence is synthetic and open-suite only.
- **The bound on the axis (REQ-006, as built 2026-12-22).** Module `axis_span`, shared with `KRN.ENV.MCC.CYL`; parameters `axis_bound` and `projected_zone` of the command. On the cases of AC-5 it is up to a quarter above what the search found, most often a few hundredths; when its limits end the search (`resolved: false`) it can be many times too large. It is about the measured points: their errors and the surface between them are not in it. Not available in `fit.reject_outliers`.
- **Held axes (REQ-007, as built 2026-12-22).** Module `held_cyl`, `fit_held_cylinder` with `Side::Inscribed`; algorithm `fit.cylinder.mi_held@1.0.0`, `axis_span::held_axis_span` for the axis. `GDT.DRF.BUILD` uses it for a cross feature on a first plane, held in direction only; `fid_gps::drf::bore_sim::simulate_held` takes a place. No fit command has it: the hold comes from a datum system. 10 000 points take about 1 s and 100 000 about 6 s (opt-level 2, one machine). Points of a single section are refused.
- **Answers without a proof (as built 2026-12-23).** `Fit::fit_flagged` of the inscribed circle, sphere and cylinder, and so the commands and kernel calls, gives a fit without a certificate and a proof as `not proven to be the best one`, with the radius of the trust region as the gap; before, it was refused. A fit with a certificate and without a proof has that gap too: the certificate is about the nearest axes only. Points that lie as well on another cylinder are refused as `axis_ambiguous` (see `KRN.ENV.MCC.CYL`). `fit_mic_cylinder` and `Fit::fit` still refuse it, and an axis on the edge of the trust region is `unbounded_envelope` in both (REQ-003). Of 216 random holes 205 are proven, 6 open and 5 refused, those with `unbounded_envelope`.
- **How errors of the points come in (for `GDT` and `UNC`; holds for `KRN.ENV.MCC.CYL` and held axes too).** Let every true point be within `U` of the measured one, all at once. Then every distance from any axis is within `U` of the measured distance, and so is the least of them, `f`, the radius of the empty cylinder about that axis. Let `a` be the best axis for the true points and `m` the best one for the measured ones. `f_measured(a) >= f_true(a) - U >= f_true(m) - U >= f_measured(m) - 2 U`. So **the axis for the true points is one whose measured radius is within `2 U` of the best**, and the bound for it is `axis_span` with `gap + 2 U` in place of `gap`: the same function on the same points, proven in the same sense. The radius itself moves by at most `U`. For an inscribed cylinder this is about axes in the trust region of the measured points.
  - *How it depends on contacts and length.* Where the contacts hold the axis from all sides the bound is about `(gap + 2 U) / c`, with `c` the radius of the largest ball about 0 in the hull of the contacts' gradients `((1 - s) u, s u)` (`u` the direction of a contact, `s` its place along the feature from 0 to 1): `c` is below 1/2, it falls to 0 when the contacts leave a half turn free or lie in one section, and the tilt is that bound divided by the length. Where only curvature holds the axis, as with two opposite contacts, it grows with the square root, `sqrt(2 r (gap + 2 U))`: 1 um at a radius of 10 mm is 0.14 mm. No closed form covers both, so the number has to come from `axis_span` and not from a formula.
  - *What `U` has to be.* A limit that holds for all points that matter at once, and not the expanded uncertainty of one: with `n` independent points of the coverage probability `p` each, all are inside with `p^n` only. A part of the error that is common to all points, such as a shift of the whole scan, moves the axis with it and need not be in `U`; it has to be added to the result.
  - *What stays out.* The surface between the points. Nothing about the points bounds it; it needs a statement about the form, or a density of points.

## Children

_Leaf: none._
