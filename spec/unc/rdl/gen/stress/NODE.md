---
id: UNC.RDL.GEN.STRESS
title: Noise-level and outlier stress families
level: 4
parent: UNC.RDL.GEN
kind: task
status: leaf
phase: P0
size: S
owners: []
claimed_by:
built_in: [fid-rdl-gen]
built_pr: 710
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

# UNC.RDL.GEN.STRESS: Noise-level and outlier stress families

## Purpose

Null-space least-squares cases with large residuals: high noise levels relative to feature size, and a few gross outliers. Because the residuals are built in the orthogonal complement of the Jacobian's column space, the least-squares reference stays exact even with outliers. These cases test the conditioning and convergence of the fits, not outlier rejection.

## Scope

**In:**
- Families `ls.<primitive>.noise` (RMS residual from 1e-7 to 1e-2 of feature size) and `ls.<primitive>.outlier` (1 to 5 points with residuals 100 times the RMS, still in the complement) for circle, sphere and cylinder
- Metadata: relative noise level and outlier indices

**Out:**
- Outlier-rejection test data (owned by KRN.OUT tests); the null-space builder (owned by `UNC.RDL.GEN.LSNULL`)

## Requirements

- **REQ-UNC.RDL.GEN.STRESS-001** Each stress family shall build its residuals in the orthogonal complement of the Jacobian's column space, so the reference stays the constructed solution before rounding.
- **REQ-UNC.RDL.GEN.STRESS-002** Outlier cases shall record the outlier point indices and their residuals in the case metadata.

## Acceptance criteria

- **AC-1** Given seed 3, when `ls.circle.outlier` is generated, then every case passes the optimality check of LSNULL with outlier indices recorded.
- **AC-2** Given the mpmath oracle file `fixtures/rdl/gen/stress/oracle_seed3.json`, then references agree to 1e-40 relative.
- **AC-3** Given seed 3 twice, then byte-identical records.

## Design

- **Registry command(s):** none; families registered for `UNC.RDL.GEN.CMD`.
- **Data structures:** `StressSpec { rel_rms, outliers }`.
- **Algorithm:** complement projection with a residual vector whose chosen entries are scaled up and then re-projected iteratively until the outlier entries keep at least 90 % of their target magnitude.
- **Errors:** `outlier_projection_failed` if that is not reached in 20 iterations.
- **Determinism:** D0.
- **Performance budget:** each family in under 60 s [unverified until measured].
- **Crate:** `fid-rdl-gen` (module `stress`).

## Test fixtures

`fixtures/rdl/gen/stress/` oracle file for seed 3 (CC-BY-4.0).

## Build prompt

> In crate `fid-rdl-gen`, module `stress`, add families `ls.{circle,sphere,cylinder}.noise` (relative RMS 1e-7 to 1e-2) and `ls.{circle,sphere,cylinder}.outlier` (1 to 5 outliers at 100 x RMS) using the LSNULL builder. Keep residuals in the orthogonal complement of the Jacobian's column space (re-project iteratively, up to 20 times, until outliers keep >= 90 % of target magnitude, else `outlier_projection_failed`). Record noise level and outlier indices. Tests AC-1..AC-3. CONSTITUTION 8.

## Open questions

- **Built in `fid-rdl-gen` module `stress`** (`generate`, `generate_point`, `check_family`, `StressFamily`, `StressSpec`, `StressParams`, `StressCase`, `StressConstruction`, `OutlierResidual`, `StressReport`). Tests are in `crates/fid-rdl-gen/tests/stress.rs` plus unit tests in `src/stress.rs`. The oracle `fixtures/rdl/gen/stress/make_fixtures.py` writes `oracle_seed3.json`. AC-1, AC-2 and AC-3 are met with default parameters: extent 0.1 m; 16, 20 and 24 points for the noise families and 800 for the outlier families. The seed-3 set is 2 cases per noise grid point and 1 per outlier grid point, 51 cases in all. Every one of the 748 reference outputs is within 1e-40 relative of the oracle (worst observed 4.29e-47, a `dir_z_shift` of a 1e-2 noise cylinder; pinned below 1e-46). Every case passes LSNULL's optimality checks: the construction and final relative gradient norms are below 1e-50, and the Cholesky second-order certificate passes. That is the REQ-001 evidence that the residuals lie in the complement.
- **Grids (fixed design values, not caller parameters; initial choices for review [unverified]):** `ls.{circle,sphere,cylinder}.noise` at `rel_rms` 1e-7, 1e-6, 1e-5, 1e-4, 1e-3, 1e-2, and `ls.{circle,sphere,cylinder}.outlier` with 1 to 5 outliers at a pre-projection `rel_rms` of 1e-5. The feature size is the drawn radius `r`, in [extent/2, extent). The caller chooses `n_points` and `extent` (`StressParams`, checked as the base family's, field names as LSNULL's), the seed and the cases per grid point. There is no RMS parameter to override. Outlier families need at least 800 points (`degenerate_family_params`, field `n_points`); see the sizing note.
- **"100 times the RMS" (Scope wording; provisional interpretation, [unverified] pending maintainer review, D-045):** read as at least 100 times the realised RMS of the inliers (the points that are not outliers) of the written residual vector. Each iteration sets the target to 1000/9 times the current realised inlier RMS, scales the outliers to it and projects again. It stops when every outlier keeps at least 90 % of that target (the Design) and is at least 100 times the new realised inlier RMS. The 100 is therefore met as written, against the RMS the record actually has; it is not reached by scaling a pre-projection RMS. Other readings (100 times the overall case RMS, or times the pre-projection noise RMS) give different cases. Proposed Scope text: "residuals of at least 100 times the realised inlier RMS, still in the complement".
- **Sizing (estimate, [unverified], not a proof):** a projection moves about `h T^2` of an outlier of leverage `h` and target `T` into the inliers. Once the inlier RMS includes that energy, the factor rule can be met only while `(1000/9)^2 k p / (n (n - k))` stays below about 1, with `k` outliers of leverage about `p / n` and `p` parameters. This matches the reviewer's bound for one outlier, a ratio of at most `sqrt((n - 1)(1 - h)/h)`. For the circle (`p = 6`, uniform leverage 6/n) with 5 outliers the quantity is 0.58 at 800 points, so 800 is the minimum and the default. Outliers are drawn from the low-leverage pool: points whose leverage is at most 17/16 of the mean. On seed 3 all 800 circle points have leverage 7.5e-3, and the sphere and cylinder outliers have leverage 3.8e-3 to 6.5e-3. Every outlier is 100.2 to 109.0 times the realised inlier RMS, and the inlier RMS is 1.02 to 1.39 times the pre-projection RMS. One or two iterations suffice. A case where the rule is not reached fails closed with `outlier_projection_failed`.
- **Algorithm (Design detail chosen here):**
  - LSNULL's draws and full sampling are kept, and the projected random vector is scaled to the pre-projection RMS `rel_rms * r` over the points.
  - Outlier families compute each point's leverage (QR projector diagonal, summed over the point's components) and form the pool. They then draw the outliers after the residual draws: a partial Fisher-Yates over the pool with `Cursor::below`, first k, sorted. The draw covers every point if the pool holds fewer than k.
  - Each iteration scales each outlier's residual (one or two components) to the target, keeping its direction; a zero residual becomes `(target, 0)`.
  - Acceptance is decided in `Hp`: `100^2 d^2 >= 90^2 T^2` and `n_in d^2 >= 100^2 sum_inliers`. There are at most 20 iterations, else `outlier_projection_failed` names the outlier with the smallest distance (ties: lowest index), its kept fraction and its inlier ratio (or that the inlier residuals vanished).
  - The vector written is always the last projection.
- **Case metadata (REQ-002):** as in `UNC.RDL.GEN.GEOM`, `rdl-dataset/v1` has no metadata field. The grid point goes in the record ID case segment (`seed3-rel1em7`, `seed3-out3`). The provenance method carries, all at 7 significant digits:
  - `pre_projection_rms_m=<rel_rms * r>` in place of LSNULL's `rms_m`; it is the RMS before the outlier re-projection, and the realised RMS for noise families;
  - ` rel_rms=<grid value>`;
  - ` inlier_rel_rms=<realised inlier RMS / r>`;
  - for outlier families, ` constructed_outliers=<index>:<components>,...`, with the circle's radial and axial components separated by `/`.

  The 7 digits keep the longest valid method at 510 of the format's 512 bytes when values are in [1e-99, 1e99] (tested). A value outside that range would be refused with `record_invalid`, not truncated. The exact values are on `StressConstruction`. The oracle writes the same text from quantities it measures on its own displaced points. The FORMAT case-metadata object proposed by GEOM would carry them in full.
- **Oracle arithmetic (AC-2 wording):** as in `UNC.RDL.GEN.LSNULL` and `GEOM`, the oracle is stdlib Python `decimal` at 130 digits, not mpmath. It loads the independent LSNULL oracle as a module and adds only the STRESS residual design, sharing no code or values with the generator; its leverages come from the normal equations of its finite-difference Jacobian. On its displaced points it also measures:
  - the RMS over the radius (noise cases equal `rel_rms` to 20 digits);
  - the inlier RMS;
  - each outlier's distance over the inlier RMS (at least 100, agreeing with the generator to 1e-18) and its leverage.

  Records are cross-checked through `UNC.RDL.GEN.XCHECK`, and all agree. Proposed AC-2 text: "the independent oracle file ... (stdlib decimal or mpmath)".
- **Records:** aim `fit.<kernel primitive>.ls` as in LSNULL (`fit.circle3.ls`, `fit.sphere.ls`, `fit.cylinder.ls`). The chosen `rms`, and so `rms_shift`, is the RMS of the constructed residuals over all points.
- **RNG streams:** stream `96 + 8 * family ordinal + grid index` (96 to 143), case `k` at index `k << 32`.
- **Cross-leaf code change (LSNULL, additive):**
  - `ls::Variant` gains a residual design (`Residuals::Fixed` for LSNULL and GEOM).
  - `build_case` hands the projected vector to `stress::construct` for a STRESS variant and writes the constructed RMS as the chosen one.
  - `GeneratedCase` gains a private stress record.
  - `LsError` gains `OutlierProjectionFailed` (`outlier_projection_failed`).
  - `ls::qr::Qr` gains `leverages`.
  - The provenance method text moved into `ls::method_text`.
  - Outside the leaf: a `[profile.dev.package.fid-rdl-gen] opt-level = 2` override in the root `Cargo.toml` (see Performance).

  LSNULL and GEOM records are byte-identical: their tests and oracle files are unchanged.
- **Tested at function level only:** `outlier_projection_failed`. No seed-3 or default case fails it. The unit tests drive the re-projection with:
  - an outlier on a coordinate in the column space (keeps 0);
  - leverage 9/10 with one inlier (stays near a third of the inlier);
  - two failing outliers;
  - no inliers, and vanished inlier residuals;
  - two-component points;
  - the acceptance rule at both exact boundaries.

  Unreachable and untested:
  - the `IllPosed` arm and the missing-construction arm in `stress::generate_point`: a STRESS variant never runs the ill-posedness check and always records its construction;
  - the `rng.below` refusal in `draw_outliers`: its range is at least 1;
  - the "no projection was run" arm in `reproject_outliers`: the loop runs at least once.
- **Performance:** an 800-point outlier case takes about 5 s at opt-level 0 and 0.3 s in release on one x86-64 Windows machine, and the oracle takes about 76 s. The root `Cargo.toml` therefore builds `fid-rdl-gen` at opt-level 2 in the dev profile; overflow checks and debug assertions stay on. With that, the stress test binary takes about 22 s. The seed-3 checks share one test, so they generate the set once per test process. The 60 s per-family budget stays [unverified] elsewhere; an outlier family of 5 cases fits it in release.

## Children

_Leaf: none._
