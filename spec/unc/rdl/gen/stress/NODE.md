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

- **Built in `fid-rdl-gen` module `stress`** (`generate`, `generate_point`, `check_family`, `StressFamily`, `StressSpec`, `StressParams`, `StressCase`, `StressConstruction`, `OutlierResidual`, `StressReport`), tests `crates/fid-rdl-gen/tests/stress.rs` plus unit tests in `src/stress.rs`, oracle `fixtures/rdl/gen/stress/make_fixtures.py` writing `oracle_seed3.json`. AC-1, AC-2 and AC-3 are met with default parameters (extent 0.1 m; 16, 20 and 24 points) and 2 cases per grid point: 66 seed-3 cases, every one of the 968 reference outputs within 1e-40 relative of the oracle (worst observed 4.29e-47, a `dir_z_shift` of a 1e-2 noise cylinder). Every case passes LSNULL's optimality checks (construction and final relative gradient norm below 1e-50, Cholesky second-order certificate), which is the REQ-001 evidence that the residuals lie in the complement.
- **Grids (fixed design values, not caller parameters; initial choices for review [unverified]):** `ls.{circle,sphere,cylinder}.noise` at `rel_rms` 1e-7, 1e-6, 1e-5, 1e-4, 1e-3, 1e-2; `ls.{circle,sphere,cylinder}.outlier` with 1 to 5 outliers at `rel_rms` 1e-5. The feature size is the drawn radius `r` (in [extent/2, extent)), so the base RMS is `rel_rms * r`. The caller chooses `n_points` and `extent` (`StressParams`, checked as the base family's, field names as LSNULL's), the seed and the cases per grid point; there is no RMS parameter to override. Outlier families need at least 10 points (2 per outlier of the largest grid value, so outliers are at most half the points; `degenerate_family_params`, field `n_points`).
- **"100 times the RMS" (Scope wording):** read as 100 times the base noise RMS. The re-projection moves part of every outlier into the inliers (the complement condition `J^T r = 0` must be met by them), so on the seed-3 cases the realised inlier RMS is 7.7 to 33 times the base RMS and each outlier is 2.9 to 13.3 times the realised inlier RMS; an outlier at 100 times the realised RMS is not reachable with these point counts under REQ-001. Proposed Scope text: "residuals of 100 times the base noise RMS, still in the complement".
- **Algorithm (Design detail chosen here):** the LSNULL draws and full sampling are kept; the projected random vector is scaled to `rms_base` over the points; outlier families then draw the outlier points (partial Fisher-Yates with `Cursor::below`, first k, sorted), set each outlier's residual (its one or two components) to the target `100 rms_base` keeping its direction (a zero residual becomes `(target, 0)`), and project the whole vector again, repeating until after a projection every outlier keeps at least 90 % (`100^2 |w|^2 >= 90^2 target^2`, in `Hp`), at most 20 times, else `outlier_projection_failed` with the outlier that kept least (ties: lowest index) and its fraction. The vector written is always the last projection. Seed 3 needs 1 to 3 iterations; outliers keep 0.901 to 1.051 of the target.
- **Case metadata (REQ-002):** as in `UNC.RDL.GEN.GEOM`, `rdl-dataset/v1` has no metadata field: the grid point is in the record ID case segment (`seed3-rel1em7`, `seed3-out3`) and the provenance method carries `rms_base_m=<7 digits>` in place of LSNULL's `rms_m`, then ` rel_rms=<grid value>` and ` outliers=<index>:<components>,...` (7 significant digits; the circle's radial and axial components separated by `/`). The 7 digits keep the method under the format's 512-byte text limit in the longest valid case (tested); the exact values are on `StressConstruction`. The oracle writes the same text from components it measures on its own displaced points. The FORMAT case-metadata object proposed by GEOM would carry them in full.
- **Oracle arithmetic (AC-2 wording):** as in `UNC.RDL.GEN.LSNULL` and `GEOM`, the oracle is stdlib Python `decimal` at 130 digits, not mpmath; it loads the independent LSNULL oracle as a module and adds only the STRESS residual design, sharing no code or values with the generator. It also measures on its displaced points the RMS over the radius (noise cases equal `rel_rms` to 20 digits), the inlier RMS and each outlier's distance over the target. Records are cross-checked through `UNC.RDL.GEN.XCHECK` (all agree). Proposed AC-2 text: "the independent oracle file ... (stdlib decimal or mpmath)".
- **Records:** aim `fit.<kernel primitive>.ls` as LSNULL (`fit.circle3.ls`, `fit.sphere.ls`, `fit.cylinder.ls`); the chosen `rms` (and so `rms_shift`) is the RMS of the constructed residuals over all points.
- **RNG streams:** stream `96 + 8 * family ordinal + grid index` (96 to 143), case `k` at index `k << 32`.
- **Cross-leaf code change (LSNULL, additive):** `ls::Variant` gains a residual design (`Residuals::Fixed` for LSNULL and GEOM), `build_case` hands the projected vector to `stress::construct` for a STRESS variant and writes the constructed RMS as the chosen one, `GeneratedCase` gains a private stress record, `LsError` gains `OutlierProjectionFailed` (`outlier_projection_failed`), and the provenance method text moved into `ls::method_text`; LSNULL and GEOM records are byte-identical (their tests and oracle files are unchanged).
- **Tested at function level only:** `outlier_projection_failed` (no seed-3 or default case fails; unit tests drive the re-projection with leverage 1/2, 9/10 (fails at the 20-iteration cap keeping 0.878) and 1, ties and two-component points). Unreachable and untested: the `IllPosed` arm and the missing-construction arm in `stress::generate_point` (a STRESS variant never runs the ill-posedness check and always records its construction), and the `rng.below` refusal in `draw_outliers` (its range is at least 1).
- **Performance:** the stress test binary (the 66 cases twice plus 58 further cases) took about 34 s in an unoptimised build on one x86-64 Windows machine; the 60 s per-family budget stays [unverified] elsewhere.

## Children

_Leaf: none._
