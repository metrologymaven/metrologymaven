---
id: UNC.INST.WEIGHT
title: Covariance and weight export for networks and transforms
level: 3
parent: UNC.INST
kind: task
status: leaf
phase: P1b
size: S
owners: []
claimed_by:
built_in: [fid-kunc]
built_pr: 696
satisfies: [REQ-UNC.INST-006]
covers: []
depends_on: [KRN]
side_effect: R1
determinism: D0
cli: []
mcp: []
journal: []
updated: 2026-11-16
---

# UNC.INST.WEIGHT: Covariance and weight export for networks and transforms

## Purpose

Converts per-observation covariance matrices into the weight forms that adjustment and alignment solvers consume: the inverse covariance (weight matrix) and a whitening factor (inverse Cholesky factor), with a stated rank and conditioning, in one kernel function. `LVM` adjustment and `UNC.XFM` both call it, so weighting is consistent everywhere.

## Scope

**In:**
- `weights(cov: Cov3 or CovN, policy) -> Weight { w: SymMatrix, whitening: LowerTri, rank, cond }`
- Rank-deficient handling: pseudo-inverse with declared threshold, or error, per policy
- Batch form over observation arrays

**Out:**
- Producing the covariance (owned by `UNC.INST.PORT`)
- Using the weights (owned by `LVM` and `UNC.XFM`)

## Requirements

- **REQ-UNC.INST.WEIGHT-001** Given a symmetric positive-definite covariance Σ, the function shall return W = Σ⁻¹ and a lower-triangular whitening factor L⁻¹ where Σ = L·Lᵀ, with ‖W·Σ − I‖_max ≤ 1e-12·cond(Σ).
- **REQ-UNC.INST.WEIGHT-002** If Σ is not symmetric or has a negative eigenvalue below −1e-12·‖Σ‖, then the function shall fail with `invalid_covariance`.
- **REQ-UNC.INST.WEIGHT-003** If Σ is singular or its condition estimate exceeds 1e12, then under policy `strict` the function shall fail with `ill_conditioned`, and under policy `pseudo` it shall return the pseudo-inverse with the numerical rank and flag `rank_deficient`.
- **REQ-UNC.INST.WEIGHT-004** The batch form shall return results in input order and produce outputs bit-identical to per-observation calls.

## Acceptance criteria

- **AC-1** Given `fixtures/unc/weight/spd_cases.json` (50 random SPD 3x3 matrices, seed `0x57454947`, condition numbers 1 to 1e8), when weights are computed, then each satisfies the REQ-001 residual bound and W matches the 50-digit reference within 1e-12 relative.
- **AC-2** (error path) Given `fixtures/unc/weight/indefinite.json`, then the call fails with `invalid_covariance`.
- **AC-3** (singular) Given a rank-2 3x3 covariance (a point constrained to a plane), under `strict` the call fails with `ill_conditioned`; under `pseudo` it returns rank 2 and `rank_deficient`.
- **AC-4** (batch) Given AC-1's 50 matrices as one batch, outputs equal the single calls bit for bit.
- **AC-5** (portability) Outputs are bit-identical on wasm32, x86-64 and ARM64.

## Design

- **Registry command(s):** none; kernel algorithm `unc.inst.weights@1.0.0`.
- **Data structures:** `WeightPolicy { Strict | Pseudo { rank_tol: f64 } }`; `Weight { w, whitening, rank, cond, flags }`.
- **Algorithm:** symmetric eigen decomposition from `fid-num` (which reports rank and condition); W = V·diag(1/λ)·Vᵀ over retained eigenvalues; whitening via Cholesky when full rank (from `fid-num`), else from the eigenbasis. Fixed-order reductions.
- **Errors:** `invalid_covariance`, `ill_conditioned`, `dimension_mismatch`.
- **Determinism:** D0.
- **Performance budget:** 10^6 3x3 weights in under 0.5 s single-threaded [unverified until measured].
- **Crate:** `fid-kunc`.

## Test fixtures

`fixtures/unc/weight/`: seeded random SPD matrices with 50-digit references from an mpmath script; an indefinite case; a rank-2 case (CC-BY-4.0).

## Build prompt

> In crate `fid-kunc` (kernel; KNP-1; linear algebra only through `fid-num`; no panics, no `unwrap`), add `inst::weights(cov, policy) -> Result<Weight, WeightError>` and a batch form, algorithm ID `unc.inst.weights@1.0.0`.
> Return W = Σ⁻¹ and a lower-triangular whitening factor L⁻¹ (Σ = L·Lᵀ), plus numerical rank and condition estimate. Fail `invalid_covariance` if Σ is not exactly symmetric or has an eigenvalue below −1e-12·‖Σ‖. If singular or cond > 1e12: policy `Strict` fails `ill_conditioned`; policy `Pseudo{rank_tol}` returns the eigen pseudo-inverse with rank and flag `rank_deficient`. Batch output order equals input order and is bit-identical to single calls.
> Tests: `fixtures/unc/weight/spd_cases.json` residual ‖WΣ − I‖ ≤ 1e-12·cond and 1e-12 relative agreement with references; indefinite case; rank-2 case under both policies; batch equality; bit-identical on wasm32, x86-64, ARM64.

## Open questions

- Build notes (`fid-kunc` `inst::weight`, card `crates/fid-kunc/cards/unc.inst.weights@1.0.0.toml`, tests `crates/fid-kunc/tests/inst_weight.rs`, fixtures from `fixtures/unc/weight/make_cases.py`). Choices the Design left open, stated in the module documentation:
  - **Dimensions:** `n` = 1, 2 or 3 (point, plane and line observations); `n > 3` is refused with `dimension_unsupported`. Proposal: extend `CovN` beyond 3 only when a consumer (LVM, UNC.XFM) needs it; the exact evaluation below is written for `n <= 3`.
  - **Full-rank algorithm:** the Design's eigen inverse `V diag(1/lambda) V^T` cannot meet AC-1 as written: its error is about `cond * u` (about 1e-8 at cond 1e8), not 1e-12 relative. The eigendecomposition from `fid-num` still gives the rank and the condition estimate, but a full-rank `W` is `adj(S) / det(S)` and `L^-1` comes from the leading minors, all evaluated exactly in integer arithmetic and rounded once each. Every `W` entry is within `W_REL_ERR` (about 3u) of the exact inverse and every whitening entry within `WHITEN_REL_ERR` (about 6u). A seeded random search against exact rational references (`--search 20000`: 19 708 full-rank cases) gives worst cases of 2.63u and 3.70u. Positive definiteness is decided exactly (Sylvester), so an indefinite covariance never takes this path. Proposal: update the Design's algorithm line to match.
  - **Norms and thresholds:** REQ-002's `||S||` is read as the 2-norm estimate `max |lambda|` from the computed eigenvalues. `cond > 1e12` is tested in the product form `lambda_min < 1e-12 lambda_max`. Decisions within `16 n u ||S||` of a limit are reported as `near_limit` (the error of a refusal) or as `cond_near_limit` (a flag on a result, which makes it not validated). That margin covers the `KRN.NUM.LA.EIG` REQ-006 eigenvalue error `10 n u ||S||`, which is measured, not proven [unverified]; the oracle's random search found at most 0.12 of it.
  - **Pseudo policy:** `rank_tol` must be finite with `1e-12 <= rank_tol < 1` (`invalid_policy`). A smaller tolerance would keep eigenvalues that REQ-003 calls ill-conditioned. A well-conditioned positive-definite covariance gets the exact inverse under either policy, so `rank_deficient` appears only when fewer than `n` eigenpairs are kept. A pseudo-inverse is always flagged `pseudo_inverse` and is not validated: no accuracy bound is stated, and its rounded form may be slightly indefinite. Its whitening factor is the `rank x n` eigenbasis form, not lower-triangular.
  - **Errors added** beyond the Design: `dimension_unsupported`, `invalid_policy`, `unsupported_scale` (largest entry subnormal, which `sym_eig` refuses), `empty_batch` and `allocation_failed`. An output that would overflow binary64 is `numeric`, and one rounded into the subnormal range sets `output_underflow`.
  - **References:** the "50-digit reference from an mpmath script" is computed with stdlib `fractions` (exact) and `decimal` (50 digits) instead, so that no third-party package is needed. The fixtures add `rank2.json` (AC-3) and `edge_cases.json` (every other path) to the two named files.
- Performance budget [unverified] not met. Measured 1.9 s for 10^6 3x3 calls (release build, single-threaded, one x86-64 laptop), of which about 1.5 s is `fid_num::la::sym_eig`. Proposal: compute the condition estimate without the full Jacobi decomposition (for example by an exact inertia test at the threshold) and keep `sym_eig` for the pseudo-inverse path only.

## Children

_Leaf: none._
