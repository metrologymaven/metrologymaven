---
id: ALN.XFM.PAIRS
title: Rigid point-pair transform solver
level: 3
parent: ALN.XFM
kind: feature
status: leaf
phase: P1a
size: M
owners: []
claimed_by:
satisfies: [REQ-ALN.XFM-001, REQ-ALN.XFM-003, REQ-ALN.XFM-007]
covers: [SA.XFM.01]
depends_on: [ALN.BFIT.CONSTR, ALN.MODEL.ELEM, ALN.QA.REPORT, KRN.NUM, GEO.FRAME]
side_effect: W2
determinism: D0
cli: [fid align run-point-pairs]
mcp: [align_run_point_pairs]
journal: [align.run_point_pairs@1]
updated: 2026-12-12
---

# ALN.XFM.PAIRS: Rigid point-pair transform solver

## Purpose

The rigid transform that best maps N >= 3 measured points onto their corresponding reference points in the weighted least-squares sense, with optional per-axis DoF locks. It is both a user command (SpatialAnalyzer-style point-to-point best-fit) and the pure R1 building block that `ALN.PRE.PAIRS`, `ALN.XFM.LEAP` and LVM call.

## Scope

**In:**
- Closed-form weighted rigid solution (no locks)
- Locked solution through `ALN.BFIT.CONSTR`'s parameterisation and a global search over the free angles
- Input validation (count, collinearity, weights)
- `align.run_point_pairs@1` (W2) and `point_pairs_rigid(...)` (R1)

**Out** (and which node owns it instead):
- Uniform scale (`ALN.XFM.SCALE`)
- Choosing correspondences (`ALN.PRE`, `VIZ`)
- Network adjustment (`LVM`); transform uncertainty (`UNC.XFM`)

## Requirements

- **REQ-ALN.XFM.PAIRS-001** When given N >= 3 non-collinear pairs and no locks, the solver shall return the rigid transform minimising the weighted sum of squared pair distances, computed in closed form from the weighted cross-covariance with a reflection correction so that the rotation determinant is +1, then refined on the residuals.
- **REQ-ALN.XFM.PAIRS-002** When locks are given, the solver shall minimise the same objective over the free parameters of `ALN.BFIT.CONSTR`'s parameterisation by a search over every rotation the free angles can express, whatever the start pose, and return the lowest minimum found, keeping locked components at exactly 0. If a descent neither finishes within 100 iterations nor stops where another one finished, or if the refinement makes the fit worse, it shall fail with `not_converged`, because a lower minimum could exist. A descent that stops where the error is flat and has no lower point nearby does not count as a minimum. If such a stop is lower than every minimum found, or as low as the lowest at another rotation, the solver shall fail with `ambiguous_rotation`. If the lowest point needs |b| above 80 degrees, it shall fail with `lock_parameterisation_singular`.
- **REQ-ALN.XFM.PAIRS-003** Given noise-free synthetic pairs with a known transform, the recovered transform shall reproduce every target point within 1e-12 m for parts within 10 m of the origin [unverified].
- **REQ-ALN.XFM.PAIRS-004** If fewer than 3 pairs are given, any weight is negative or non-finite, or the measured points (without locks, also the reference points) are collinear (second-largest to largest singular value of the weighted centred set below 1e-4 [unverified]), then the solver shall fail with `too_few_pairs`, `invalid_weight` or `collinear_pairs`, and the command shall journal nothing.
- **REQ-ALN.XFM.PAIRS-005** The residual report shall list per pair the residual vector, its length and its weight, plus weighted RMS and maximum length.
- **REQ-ALN.XFM.PAIRS-007** If the pairs fit several rotations equally well, or so nearly that noise picks one (the curvature of the objective in some direction is below 1e-3 of that of an exact fit), then the solver shall fail with `ambiguous_rotation` instead of returning one of them, with or without locks.
- **REQ-ALN.XFM.PAIRS-006** The solver shall run in the CPU kernel under KNP-1 and declare class D0.

## Acceptance criteria

- **AC-1** Given fixture `fixtures/aln/xfm/pairs_known.json` (sets of 3, 4, 10 and 1,000 exact pairs under 20 known transforms, including 179-degree rotations, with points up to 10 m from the origin), when `point_pairs_rigid` runs, then every target is reproduced within 1e-12 m and the rotation determinant is +1.
- **AC-2** Given a pair set whose unweighted Kabsch solution would be a reflection (a set with three different widths, mirrored; a mirrored planar set is half a turn away and fits exactly), then the result is a proper rotation and the residual report shows the non-zero residuals.
- **AC-3** Given the 10-pair set with locks {rx, ry}, then rx and ry stay exactly 0 relative to the start pose and the result matches the fixture's expected locked solution within 1e-10 m.
- **AC-4** (error path) Given 3 collinear pairs, then the command fails with `collinear_pairs` and journals nothing.
- **AC-5** Given weights (1, 1, 1, 0) on 4 pairs, then the result equals the unweighted 3-pair result within 1e-15 m.
- **AC-6** (replay) Given a run of `fid align run-point-pairs --json`, when replayed in exact mode on another platform, then the outcome is `IDENTICAL`.

- **AC-7** Given fixture `fixtures/aln/xfm/pairs_hard.tsv` (thin, heavily weighted, distant, mirrored and half-turned noisy sets, and all 62 lock combinations), then the pose moves every point to within the case's tolerance (1e-14 m to 5e-12 m) of where the high-precision reference does.
- **AC-8** Given random poses under all 62 lock combinations with the part up to 1 km from the origin, then the weighted RMS is never above that of the pose the pairs were made with. The same holds for strips 0.2 m long and 1 km away under every lock set with a locked translation and a free angle, and for parts 1 m long and 10 to 50 mm wide with one locked rotation.

## Design

- **Registry command:** `align.run_point_pairs@1` (W2). Params: `pairs: Vec<{ measured: Coord | PointRef, reference: Coord | PointRef, weight? }>`, `dof_locks?`, `lock_frame?`, `parent?`. Result: alignment ID. R1 entry: `point_pairs_rigid(measured: &[P3], reference: &[P3], weights: Option<&[f64]>, locks: Option<&ConstraintSet>) -> Result<PairSolution, XfmError>`.
- **Data structures:** `PairSolution { transform: RigidTransform, residuals: Vec<Vec3>, weighted_rms, max_len }`.
- **Algorithm:** weighted centroids; centre and scale inputs by the RMS radius; 3 x 3 weighted cross-covariance H; fid-num SVD H = U S V^T; R = V diag(1, 1, det(V U^T)) U^T; t = q_bar - R p_bar (Arun, Huang and Blostein 1987; Umeyama 1991 reflection handling). Newton steps on the rotation follow, with the gradient summed over the residuals, because H squares the conditioning of thin sets. Locked case: each free translation has a closed form, so the objective depends on the free angles only, and the weighted moments of the points give it at a fixed cost. Evaluate it on a 15-degree grid, descend by Newton from the grid's low points and from a 45-degree grid (two minima of a thin part can share one low point), leave saddles along the direction of least curvature, take the lowest minimum, refuse it if another rotation is as good, and refine it on the residuals. With a locked translation and a part far from the origin the objective is a narrow curved valley, so each trial step is first brought back into it by Gauss-Newton on the locked coordinates (a second-order correction); a straight step would have to be very short. With all three angles free the steps turn the rotation itself, because near b = 90 degrees two of the angles do the same.
- **Errors:** `too_few_pairs`, `length_mismatch`, `collinear_pairs`, `ambiguous_rotation`, `invalid_weight`, `nan_input` (also sizes beyond the `f64` range), `not_converged`, and those of `ALN.BFIT.CONSTR` (`all_dof_locked`, `lock_parameterisation_singular`, `frame_not_found`).
- **Determinism:** D0 (fixed-order sums, fid-num SVD, fixed grid and iteration rules).
- **Performance budget:** 100,000 pairs in under 20 ms [unverified until measured].
- **Crate:** solver in `fid-align-solve`, command in `fid-align` (provisional names).

## Test fixtures

`fixtures/aln/xfm/pairs_known.json` (known transforms including 179-degree rotations, sets of 3 to 1,000 points within 10 m of the origin, and a noisy locked set) and `pairs_hard.tsv` (AC-7). `make_pairs_fixtures.py` (seeds 10 and 1010) writes both and computes the expected solutions at 100 digits: Horn's quaternion method without locks, the planar closed form for {rx, ry}, and planted poses for the other lock combinations. Project-generated, CC-BY-4.0.

## Partial build (PR #771, not marked built)

The solver and the command's run and replay functions are built in `fid-align-solve` and `fid-align`. Open before this node counts as built:

- The command is not in the registry list (`fid_align::command_defs`), so the CLI and MCP do not offer it. Its parameters are limited to 64 KiB, about 400 to 800 pairs.
- `PointRef` inputs (pairs that name document points) and a start pose from the CLI or MCP are not implemented. The engine call takes a start pose and records it.
- A named `lock_frame` together with a `parent` alignment is refused, because the parent's frame is not in the frame tree.
- Replay on another platform (AC-6) is not tested; the tests replay on the platform that recorded.
- The search is not proven to find the global minimum. Evidence on the present code: 110,000 random problems with parts of 10 mm to 3 m up to 50 m away, under all lock sets, against a different solver: no worse fit, 4 refused without need.
- Before the last change to the search (steps limited per direction, and no escape for a gain within rounding), about 476,000 cases of the fourth review and 180,000 of the third review's programs gave no worse fit either. Of those with extreme sizes, distances and weights about 4 % were refused with `not_converged`, mostly parts of 1 mm or less. The programs for these have not been run on the present code.
- Bars and shafts lying on a coordinate axis: a few in 10,000 are refused without need when a translation is locked (1 of 24,000 in one sample, 9 of 24,000 in another that also had rectangular sections and turned targets; about 1 in 60 before the last change). The refusal is `not_converged`, never a wrong pose.
- The refinement steps of a locked fit have no test of their own: the other tests pass without them. Six precautions of the search have none either, because no problem was found that needs them (40,000 small ones searched): the check that refinement does not worsen the fit, the exemption of an unfinished descent next to a finished one, the limit on the step at which a blocked descent counts as finished, the preference for a finished minimum over a stalled descent at the same level, the refusal of a flat lowest point, and the number of starts above 4.
- With the start pose and the lock frame both 3 km away, about a fifth of exact problems are refused with `lock_drift`, because rounding moves the locked components by more than the 1e-12 allowed. At 500 m none were.
- The 20 ms budget is missed: 100,000 pairs took 51 to 76 ms in one review and, on a busy machine, about 170 ms without locks and 270 to 500 ms with them. Locked solves of 6 pairs took 0.3 to 3 ms with only rotations locked and 25 to 85 ms with locked translations, at worst 160 ms.
- When a locked translation contradicts the data by tens of metres, the pose can be up to 0.1 mm from the true minimum.
- If storing the report or the alignment fails because a store is full, the dependency edges are already recorded.
- A zero-weight pair appears in the stored report as rejected (`zero_weight`) with a placeholder weight of 1, because the report takes only positive weights. The command's result shows 0.

## Build prompt

> Implement the rigid point-pair transform: R1 solver `point_pairs_rigid` in kernel crate `fid-align-solve`, and command `align.run_point_pairs@1` in `fid-align` (class W2; CLI `fid align run-point-pairs --json`; MCP `align_run_point_pairs`; journal `align.run_point_pairs@1`).
> Requirements: N >= 3 pairs (`too_few_pairs`); weights non-negative and finite (`invalid_weight`); non-collinear measured points (ratio of second-largest to largest singular value of the weighted centred set at least 1e-4, else `collinear_pairs`). Without locks: closed-form weighted solution (centroids, centring and RMS scaling, cross-covariance SVD via fid-num, reflection correction so det R = +1). With locks: use the best-fit constraint parameterisation (locked parameters held at exactly 0), a global search over the free angles as in Design, at most 100 iterations per start. Residual report: per pair residual vector, length and weight; weighted RMS; max length. Errors journal nothing.
> Acceptance: fixture `fixtures/aln/xfm/pairs-known` (seed 10); tests: exact recovery within 1e-12 m including near-180-degree rotations and 10 m offsets; mirrored set gives a proper rotation; locked solution keeps locked parameters at 0 and matches the expected solution within 1e-10 m; collinear rejection; zero weight equals dropping the pair; cross-platform exact replay IDENTICAL.
> Constraints: KNP-1 (no FMA, fid-num for SVD and sqrt, no runtime SIMD dispatch, fixed-order reductions, no std HashMap/HashSet, NaN is an error); no panic, no unwrap/expect, no unsafe; determinism D0.

## Open questions

- `LVM.MOVE` should call `point_pairs_rigid` for its quick pose solve rather than `ALN.XFM.LEAP` (cross-domain note; no edit made there).

## Children

_Leaf: none._
