---
id: UNC.INST.PORT.OPT
title: Scanner point covariance from range and incidence
level: 4
parent: UNC.INST.PORT
kind: task
status: leaf
phase: P1b
size: S
owners: []
claimed_by:
built_in: [fid-kunc]
built_pr: 693
satisfies: [REQ-UNC.INST.PORT-001, REQ-UNC.INST.PORT-003]
covers: [SA.UNC.01]
depends_on: [KRN.NUM, UNC.MODEL.DIST]
side_effect: R1
determinism: D0
cli: []
mcp: []
journal: []
updated: 2026-11-17
---

# UNC.INST.PORT.OPT: Scanner point covariance from range and incidence

## Purpose

Kernel function for optical scanner points: an along-beam standard uncertainty that grows with range as a declared polynomial and with incidence angle as a declared power of 1/cos(incidence), and a lateral term, assembled into a 3x3 covariance oriented along the beam. Points beyond the model's incidence limit are flagged, never extrapolated.

## Scope

**In:** parameters `beam_c0` (m), `beam_c1` (m/m), `beam_c2` (m/m²), `inc_power` (0 to 2), `inc_max` (rad, < π/2), `lat_c0` (m), `lat_c1` (m/m); range r = ‖p − sensor origin‖, beam direction b, surface normal n, incidence θ = angle between −b and n; σ_b = (c0 + c1·r + c2·r²)/cos(θ)^inc_power; σ_l = lat_c0 + lat_c1·r; Σ = σ_l²·I + (σ_b² − σ_l²)·b·bᵀ.
**Out:** range axis check and PSD check (owned by `UNC.INST.PORT.EVAL`); normal estimation (caller supplies n).

## Requirements

- **REQ-UNC.INST.PORT.OPT-001** The function shall return the covariance in m² defined in Scope for point p, sensor origin, beam direction b and normal n.
- **REQ-UNC.INST.PORT.OPT-002** If θ exceeds `inc_max`, then the function shall return `out_of_model_range` with axis `incidence` and bound `inc_max`, and no covariance.
- **REQ-UNC.INST.PORT.OPT-003** If `inc_power` lies outside [0, 2], `inc_max` ≥ π/2, or any coefficient is non-finite or makes σ_b or σ_l negative in the model's range, then the function shall fail with `invalid_parameter`.

## Acceptance criteria

- **AC-1** Given `fixtures/unc/inst/port/opt_cases.json` (150 seeded cases, seed `0x4F5054`), then each matches the mpmath reference within 1e-14 relative.
- **AC-2** Given θ = 0, then σ_b = c0 + c1·r + c2·r² within 1 ulp.
- **AC-3** (range) Given inc_max = 1.2 rad and θ = 1.25 rad, then `out_of_model_range{incidence, 1.2}`.
- **AC-4** (error path) Given inc_power = 3, then `invalid_parameter`.

## Design

- **Registry command(s):** none; kernel algorithm `unc.inst.opt_cov@1.0.0`.
- **Algorithm:** θ via `fid-num` acos of the clamped dot product; power via `fid-num` pow; fixed-order outer product.
- **Errors:** `invalid_parameter`, `invalid_direction`, `out_of_model_range`.
- **Determinism:** D0.
- **Performance budget:** ≤ 200 ns per point [unverified until measured].
- **Crate:** `fid-kunc` (module `inst`).

## Test fixtures

`fixtures/unc/inst/port/opt_cases.json` with mpmath references (CC-BY-4.0); invented parameters.

## Build prompt

> In crate `fid-kunc` (kernel; KNP-1; no panic or `unwrap`), add `inst::opt_cov(params: OptParams, p, origin, b, n) -> Result<OptCov, InstError>`, algorithm ID `unc.inst.opt_cov@1.0.0`: r = ‖p − origin‖, θ = angle(−b, n), σ_b = (c0 + c1 r + c2 r²)/cos(θ)^inc_power, σ_l = lat_c0 + lat_c1 r, Σ = σ_l² I + (σ_b² − σ_l²) b bᵀ. Return `OutOfModelRange{incidence, inc_max}` when θ > inc_max; `invalid_parameter` for inc_power ∉ [0, 2], inc_max ≥ π/2 or non-finite coefficients; `invalid_direction` for zero b or n. Tests AC-1..AC-4 with `fixtures/unc/inst/port/opt_cases.json`.

## Open questions

- The polynomial-and-cosine form is a project parameterisation, not taken from a standard; whether it can represent published scanner noise data needs checking against public sources [unverified].
- **Build notes (fid-kunc `inst::opt`, algorithm `unc.inst.opt_cov@1.0.0`, card `crates/fid-kunc/cards/unc.inst.opt_cov@1.0.0.toml`).** Choices made where the Design is silent or could not be followed, for review:
  - **Signature.** `opt_cov(&OptParams, p, origin, b, n)` with `[f64; 3]` arrays (no shared `Vec3` type exists in the kernel crates), returning `OptCov`. It wraps the shared `Cov3` with the range, incidence, cosine, incidence factor, `sigma_b`, `sigma_l`, unit beam and flags.
  - **Incidence (deviation from the Design).** The Design says "θ via `fid-num` acos of the clamped dot product". The build uses `atan2(||b x n||, -b . n)` instead, on exactly formed (correctly rounded) dot and cross products of the power-of-two scaled vectors. `acos` of a rounded dot product loses about half the digits of a small angle, while `atan2` keeps θ accurate to about `0.9u + 2u θ` everywhere. cos θ is `-(b . n) / (||b|| ||n||)`, which is exactly 1 when b is exactly antiparallel to n. So AC-2 holds for any direction, not only axis-aligned ones.
  - **Power.** `fid-num` has no `pow` (the Design names one). The factor is 1, c, c*c or `exp(inc_power ln c)` through `fid_num::f` for `inc_power` 0, 1, 2 or otherwise.
  - **Exact arithmetic.** Both polynomials, the dot and cross products and the sums of squares in the norms are formed exactly in a fixed-width integer accumulator and rounded once. So `sigma_b`'s numerator is the correctly rounded polynomial at the computed range. AC-2's 1 ulp is met against the exact polynomial at the returned range, and also at the exact range when that is exact. The numerator is never negative when REQ-003 admits the parameters.
  - **REQ-003 reading.** The model's range is every `r >= 0` and every incidence up to `inc_max`. `beam_c0`, `beam_c2`, `lat_c0` or `lat_c1` below zero is `negative`. A negative `beam_c1` is accepted when `beam_c2 > 0` and `beam_c1^2 <= 4 beam_c0 beam_c2` (decided exactly), because the polynomial then never goes negative. Otherwise it is refused with the new reason `negative_in_range`. `inc_max >= pi/2` is decided exactly: every double up to `FRAC_PI_2` lies below pi/2, so `FRAC_PI_2` is accepted. An `inc_max` below zero is `negative`.
  - **REQ-002 tie-breaks.** `out_of_model_range` carries the computed θ and `near_limit`, which is set when |θ - inc_max| is within `2^-52 + 2^-51 θ`, so the exact angle may lie on the other side. The same test on an accepted point sets the flag `incidence_near_limit` (not validated). `-b . n <= 0` (θ >= pi/2) and exact antiparallel (θ = 0) are decided exactly and never near.
  - **Extra error codes.** `invalid_observation{p_x .. origin_z, not_finite}` covers a non-finite point or origin. `invalid_direction{b | n, below_minimum_norm}` covers an all-zero b or n. Any non-zero length is usable, since the vectors are only normalised. `numeric` covers an overflow, or a cosine or factor that underflows to zero.
  - **Accuracy and flags.** The first-order relative Frobenius bound 64 * 2^-53 (about 7.1e-15, below AC-1's 1e-14) charges a unit roundoff of 2^-53 per rounding and assumes `fid-num` log, exp and atan2 within 1 ulp (REQ-KRN.NUM.FN-006 [unverified]). It holds up to θ = 1.0 rad (the budget is about 61 * 2^-53 there and about 86 * 2^-53 at 1.5 rad), with `beam_c1 >= 0` and no underflow. Outside that, the result is flagged `incidence_outside_validated`, `beam_slope_negative`, `scale_below_validated` or `zero_covariance`, and not validated. AC-1's seeded incidences are drawn inside 1.0 rad.
  - **Definiteness.** The exact covariance is positive semi-definite. The rounded one can be slightly indefinite when a sigma is zero or far below the other: with `sigma_l = 0` the determinant can be about -6.6e-54, and with `sigma_b = 0` `b_hat^T Σ b_hat` about -4.7e-17 tr Σ. These are flagged `singular` (a zero sigma) and `anisotropy_extreme` (min < 10^-6 max, decided exactly), and neither result is validated. Without them, inside the validated domain, the rounded covariance is positive definite to first order. The review of #693 asked for both flags, following ARM (#690).
  - **Beam direction.** `b` is used as given (normalised). It is not checked against `p - o`, because scanners with an offset beam origin report both. Whether EVAL should check the two agree is open.
  - **Oracle.** The 50-digit reference of AC-1 is computed with the Python standard library `decimal` module rather than mpmath, so the oracle has no third-party dependency (as for SPH and ARM). The bit patterns come from a Python model of the documented order that uses the bit-exact fid-num libm models, so no platform libm decides a printed bit.
  - **Performance.** The budget (<= 200 ns per point) is not measured here and stays [unverified]. The exact accumulators cost several thousand integer operations per point, so the budget may need revisiting once measured.

## Children

_Leaf: none._
