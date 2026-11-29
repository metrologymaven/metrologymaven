---
id: KRN.LSQ.PLAN2D.ELL
title: Least-squares orthogonal-distance ellipse
level: 4
parent: KRN.LSQ.PLAN2D
kind: feature
status: leaf
phase: P1a
size: M
owners: []
claimed_by:
satisfies: [REQ-KRN.LSQ.PLAN2D-001, REQ-KRN.LSQ.PLAN2D-003, REQ-KRN.LSQ.PLAN2D-004, REQ-KRN.LSQ.PLAN2D-005, REQ-KRN.LSQ.PLAN2D-006]
covers: [GOM.CON.18, PW.CON.03]
depends_on: [KRN.LSQ.TRAIT, KRN.SOLV.NLLS, KRN.NUM.LA, KRN.NUM.FN, KRN.MAN.CARD]
side_effect: W2
determinism: D0
cli: [fid fit ls-ellipse]
mcp: [fit_ls_ellipse]
journal: [fit.ls_ellipse@1]
updated: 2026-11-17
---

# KRN.LSQ.PLAN2D.ELL: Least-squares orthogonal-distance ellipse

## Purpose

The ellipse in a caller-given plane that minimises the sum of squared orthogonal (geometric) distances, not the algebraic distance most quick fits use. It starts from an algebraic conic fit constrained to be an ellipse and refines with nonlinear least squares. Near-circles are refused because the orientation is undefined there.

## Scope

**In:** algorithm `fit.ellipse.ls@1.0.0`; parameters centre (2), semi-axes a >= b, orientation in [0, pi); ellipse-constrained algebraic start (direct least-squares conic fit with the ellipse constraint, solved as a small generalised eigenproblem with `fid_num::la`); orthogonal foot points by a bounded Newton on the foot-point equation; LM refinement; axis-ratio check; the command; a spec card.
**Out:** circles (`KRN.LSQ.RND`); slot and rectangle (`KRN.LSQ.PLAN2D.SLOT`, `KRN.LSQ.PLAN2D.RECT`); minimum-zone ellipse (`KRN.MZ.EXT`).

## Requirements

- **REQ-KRN.LSQ.PLAN2D.ELL-001** The module shall fit an ellipse in the given plane by minimising the sum of squared orthogonal in-plane distances, starting from an algebraic conic fit constrained to an ellipse.
- **REQ-KRN.LSQ.PLAN2D.ELL-002** Each orthogonal distance shall come from a foot point whose tangent residual is at most 1e-12 m [unverified], computed with a bounded iteration count.
- **REQ-KRN.LSQ.PLAN2D.ELL-003** If b/a is within the configured `ratio_tol` of 1, then the fit shall return `IllConditioned{measure: "axis_ratio", value}`.
- **REQ-KRN.LSQ.PLAN2D.ELL-004** The result shall report centre, semi-axes, orientation normalised to [0, pi), diagnostics and residual statistics.
- **REQ-KRN.LSQ.PLAN2D.ELL-005** When the command is committed, the system shall journal one `fit.ls_ellipse@1` event with algorithm ID, parameter digest, input digest, seed (null) and output digest; a dry run shall return the R1 result and journal nothing.

## Acceptance criteria

- **AC-1** Given fixture `fixtures/fit/ell-v1` (seeded ellipses with b/a from 0.2 to 0.98, full and half arcs, 1 micrometre noise), when `fid fit ls-ellipse --plane <id> --json` runs, then all parameters are within 3 sigma of the propagated noise [unverified bound] and the sum of squared orthogonal residuals is not greater than that at the algebraic start.
- **AC-2** (error path) Given a circle (b/a = 1) with `ratio_tol = 1e-4`, then the fit returns `IllConditioned{measure: "axis_ratio"}` and journals nothing.
- **AC-3** Given AC-1 on x86-64, ARM64 and wasm32, then output digests are identical; replay in exact mode is `IDENTICAL`.
- **AC-4** Given the algorithm ID, then a spec card exists and the card check passes.

## Design

- **Registry command(s):** `fit.ls_ellipse@1`, W2 (dry-run R1). Params: point-set handle (`PointsView`), plane frame, `ratio_tol`, `NllsConfig`. Result: `FittedFeature::Ellipse { centre, a, b, angle }`, residual statistics, diagnostics.
- **Algorithm:** algebraic start following Fitzgibbon, Pilu and Fisher 1999 [unverified citation]; geometric refinement in the spirit of Ahn, Rauh and Warnecke 2001 [unverified citation]; foot points by Newton capped at 50 iterations; LM via `fid_solv::nlls`.
- **Errors:** `TooFewPoints`, `IllConditioned`, `NotConverged`, `Solver`.
- **Determinism:** D0.
- **Performance budget:** 50 000 points < 80 ms [unverified until measured].
- **Crate:** `fid-fit` (module `ls_ell`).

## Test fixtures

`fixtures/fit/ell-v1`: seeded generator, CC-BY-4.0.

## Build prompt

> In crate `fid-fit` (pure Rust, f64, no I/O, no `unsafe`; depends on `fid-num` and `fid-solv`), add module `ls_ell` implementing the `Fit` trait for `fit.ellipse.ls@1.0.0` in a given plane: ellipse-constrained algebraic start via a small generalised eigenproblem with `fid_num::la`; orthogonal foot points by bounded Newton (max 50 iterations, tangent residual <= 1e-12 m); LM refinement via `fid_solv::nlls` over centre, semi-axes and orientation; normalise a >= b and orientation in [0, pi); `IllConditioned{measure: "axis_ratio"}` within `ratio_tol` of 1. Add the registry data row `fit.ls_ellipse@1` (W2, dry-run R1, D0; CLI `fid fit ls-ellipse`; MCP `fit_ls_ellipse`; one journal event with algorithm ID, parameter digest, input digest, seed, output digest) and a spec card. Tests: `fixtures/fit/ell-v1` (incl. objective not worse than the start), near-circle error, cross-target digests on x86-64/ARM64/wasm32, exact replay IDENTICAL, card check. KNP-1: no FMA, transcendentals via `fid_num::f`, no `f64::min`/`max`, no HashMap/HashSet, no SIMD dispatch; deny `unwrap`/`expect`/`panic`. Acceptance: AC-1..AC-4 of spec node KRN.LSQ.PLAN2D.ELL.

## Open questions

- **Partial build (`fid-fit` module `ls_ell`, not marked built).** Done: `fit.ellipse.ls@1.0.0` through the `Fit` trait (`EllipseLs`) and `ls_ell::fit_ellipse` (with the ellipse's report: plane centre, semi-axes, orientation in [0, pi), the algebraic start and its objective, the largest tangent residual); the ellipse-constrained algebraic start; foot points by bounded, safeguarded Newton (`ls_ell::foot_point`); LM refinement; the axis-ratio refusal; the spec card (`crates/fid-fit/cards/`) and the `fit.ls_ellipse@1` data row (`ls_ell::ellipse_command_row`). Tested in `crates/fid-fit/tests/ls_ell.rs` against `fixtures/fit/ell-v1` (`fixtures/fit/make_ell_fixtures.py`: a 60-digit Decimal Gauss-Newton reference with Eberly foot points, the propagated noise and a Decimal direct-fit start): AC-1's fit part (all 12 noisy cases within 3 sigma, worst 2.55 sigma; objective not above the start's), AC-2's fit part, AC-3's digest part (an output pin, checked by CI on x86-64, ARM64 and wasm32) and AC-4. Remaining: the registry, CLI and MCP layer and the journal event (REQ-005; AC-1 and AC-2 as `fid fit ls-ellipse` runs, AC-2's "journals nothing", AC-3's exact replay), which, as for `KRN.LSQ.LIN`, `KRN.LSQ.RND` and `KRN.LSQ.AXIS.CYL`, waits for `CORE.REG` to read the kernel's fit data rows.
- **Choices made at build time (confirm in review).** (a) The leaf names no default `ratio_tol`; `ls_ell::DEFAULT_RATIO_TOL` is `1e-3` [unverified], which keeps AC-1's b/a = 0.98 cases. The check `1 - b/a <= ratio_tol` (inclusive) runs on the algebraic start (a near-circular start is refused before the iteration, whose orientation column would vanish) and on the fit; the reported `value` is b/a of the ellipse that failed it. (b) `IllConditioned{measure, value}` is a new contract variant `FitError::IllConditionedMeasure` (code `ill_conditioned`, additive change to `KRN.LSQ.TRAIT`'s error type), because `FitError::IllConditioned` carries only a condition number. (c) `fid_num::la` has no non-symmetric or generalised eigensolver, so the generalised eigenproblem of the direct fit is reduced through the blocked QR factor of the design rows, an SVD of its quadratic block and a symmetric eigendecomposition (Design rule 3 of `ls_ell`). (d) The plane is the contract's projection-plane constraint (the command's `--plane <id>` would resolve to it), default z = 0; the orientation is measured from the plane frame's `e1` (`ls_lin::projection_frame`). (e) AC-1's "3 sigma of the propagated noise": sigma = 1 um times the square roots of the diagonal of (J^T J)^-1 at the reference fit, the centre taken along the planted major and minor axes, the angle as the angle between the major axes. (f) The fixture's points are spaced at stratified parameter angles with 200 points per case. (g) REQ-KRN.OUT-004 / REQ-KRN.OUT.POL-006: `fit_ellipse` takes a `PointsView` and excludes, reweights and reorders nothing (it projects every point onto the plane, refuses non-uniform weights, fails the whole fit rather than dropping a point whose foot point misses its tolerance, and returns one residual per input point in input order, tested in `residuals_one_per_point_in_input_order`); it is listed with that reason in the reviewed list of `crates/fid-filter/tests/api_surface.rs` (one added entry, a disclosed cross-leaf edit).
- **Proposal (REQ-002, not applied).** The absolute tangent tolerance of 1e-12 m is below the rounding resolution of the foot-point equation for ellipses of about 1 km and more (the accepted residual includes a first-order rounding bound, so it is a true bound), and for points far beyond the ellipse's size; such fits fail closed with a numeric `foot_point_not_converged` (pinned in `req2_kilometre_ellipse_fails_closed`; 300 m still fits). Suggested wording: a tangent residual of at most `max(1e-12 m, 16 u a)` with `u = 2^-53`.

## Children

_Leaf: none._
