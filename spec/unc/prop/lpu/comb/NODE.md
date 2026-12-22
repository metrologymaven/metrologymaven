---
id: UNC.PROP.LPU.COMB
title: Graph accumulation, covariance combination and coverage factor
level: 4
parent: UNC.PROP.LPU
kind: task
status: leaf
phase: P1a
size: M
owners: []
claimed_by:
satisfies: [REQ-UNC.PROP.LPU-003, REQ-UNC.PROP.LPU-005]
covers: []
depends_on: [UNC.PROP.LPU.TAN, UNC.MODEL.GRAPH, UNC.MODEL.DIST, KRN.MAN.KCI, KRN.NUM.RED, KRN.NUM.FN]
side_effect: R1
determinism: D0
cli: []
mcp: []
journal: []
updated: 2026-12-15
---

# UNC.PROP.LPU.COMB: Graph accumulation, covariance combination and coverage factor

## Purpose

The LPU engine function `propagate_lpu(model, inputs, profile) -> LpuResult`. It evaluates the model graph once at the input estimates through the kernel call interface, chains operator Jacobians from `TangentTable` in topological order into the sensitivity of each scalar output to each model input, combines them with the full input covariance in a fixed-order reduction, applies the coverage-factor profile, and turns kink hints into the `lpu_not_applicable` flag.

## Scope

**In:**
- Forward accumulation of Jacobians over the graph in node-ID topological order
- Input covariance from distribution standard uncertainties (`UNC.MODEL.DIST`) and declared correlations
- u_c^2 = c^T V c, fixed order
- Profile `lpu-profile@1`: `k_mode = fixed` (default k = 2) or `welch_satterthwaite` (requires degrees of freedom on every type-A input, else error), coverage probability 0.95
- Kink evaluation: a kink with margin below `kink_factor` (default 3 [unverified]) times the propagated standard uncertainty of the kinked quantity sets `lpu_not_applicable`
- `LpuResult`: per output `y`, `u_c`, `k`, `U`, the effective degrees of freedom, the sensitivities and flags; for the whole the digests of model and covariance, the kinks and the profile

**Out:**
- Tangent providers (owned by `UNC.PROP.LPU.TAN`, `TCONS`, `TFORM`, `IMPL`, `ASET`)
- Vector outputs with joint covariance (owned by `UNC.PROP.MVAR`)
- Nonlinearity assessment (owned by `UNC.PROP.NLIN`)

## Requirements

- **REQ-UNC.PROP.LPU.COMB-001** The engine shall compute each output's sensitivity to each model input by chaining operator Jacobians in topological order with ties broken by node ID.
- **REQ-UNC.PROP.LPU.COMB-002** The engine shall compute u_c^2 as c^T V c over the full input covariance, including declared correlations, with fixed-order reductions from `fid-num`.
- **REQ-UNC.PROP.LPU.COMB-003** When the profile's `k_mode` is `fixed`, the engine shall use the profile's k (default 2), and when it is `welch_satterthwaite`, it shall compute effective degrees of freedom and k for the profile's coverage probability, failing with `dof_missing` if a type-A input has no declared degrees of freedom.
- **REQ-UNC.PROP.LPU.COMB-004** If any kink hint's margin is below `kink_factor` times the propagated standard uncertainty of the kinked quantity, then the result shall carry flag `lpu_not_applicable` naming the operator.
- **REQ-UNC.PROP.LPU.COMB-005** Given the same model digest, inputs and profile, the engine shall return byte-identical `LpuResult` encodings on x86-64, ARM64 and wasm32 (D0).

## Acceptance criteria

- **AC-1** Given `fixtures/unc/lpu/comb/gauge_block.json` (a linear length model of 5 inputs with one declared correlation and closed-form u_c), when propagated, then u_c matches the closed form to relative 1e-14 and U = 2 u_c.
- **AC-2** Given the same model with profile `welch_satterthwaite` and declared degrees of freedom, then the effective degrees of freedom and k match `fixtures/unc/lpu/comb/ws_expected.json` to 1e-12.
- **AC-3** (error path) Given `welch_satterthwaite` with a type-A input lacking degrees of freedom, then `dof_missing` naming the input.
- **AC-4** Given a formula `abs(A - B)` model with A - B = 1e-7 m and u(A - B) = 1e-6 m, then `lpu_not_applicable` is set.
- **AC-5** Given AC-1 on three targets, then results are byte-identical.
- **AC-H1** Hypothesis: the LPU combination achieves agreement to the number of significant digits the guide publishes (at most one unit in the last published digit) for u_c, the effective degrees of freedom and k on the JCGM 100:2008 Annex H examples (end-gauge calibration H.1, simultaneous resistance and reactance H.2 [unverified: annex numbering]), encoded from their published inputs, including the declared input correlations of H.2, measured by comparing `LpuResult` fields with the published values; falsified if any example disagrees beyond that.
- **AC-H2** Hypothesis: LPU intervals from this engine achieve coverage within the exact two-sided 99 % binomial band around p = 0.95 computed by `UNC.ORS.UNC.HARNESS` with N ≥ 1000 seeded repetitions on the ORS-UNC known-truth case `lin-gauss` of `UNC.ORS.UNC.BASE` (the `fid-ors` release named in the run record), measured by the harness coverage count; falsified if the count lies outside the band.
- **AC-H3** Hypothesis: `lpu_not_applicable` is never absent when `UNC.PROP.VALID` rejects LPU because of a kink: on the JCGM 101:2008 worked examples (additive model, mass calibration, comparison loss, gauge-block calibration [unverified: clause 9 numbering]), encoded from their published input definitions with the published results as reference values and the ORS-UNC known-truth case `nonlin-rect` of `UNC.ORS.UNC.BASE` (the `fid-ors` release named in the run record), every case with a kink hint margin below `kink_factor` · u has `validated = false` or the flag set, measured by tabulating the flag against `UNC.PROP.VALID`'s outcome; falsified if a kinked case is neither flagged nor rejected.

## Design

- **Registry command(s):** none (engine function used by `UNC.PROP.LPU.CMD`, `UNC.PROP.SELECT`, `UNC.PROP.NLIN`).
- **Algorithm ID:** `unc.prop.lpu@1.0.0`, with a spec card. The module documentation of `prop::lpu::comb` holds the pinned rules.
- **Two steps.** `prop::propagate::propagate_lpu` binds the model to the kernel and evaluates every operator once at the estimates, with the code that evaluates a Monte Carlo trial (`UNC.PROP.MCM.BLOCK`). `prop::lpu::comb::combine` gets the values and not the operators. It is under the lint of `UNC.PROP.LPU.TAN`, so a finite difference cannot be written there. The allowlist of that lint has the paths it needs: fixed-order sums, `sqrt`, SHA-256, the distributions, the coverage factor and the types of the model.
- **Data structures:** `LpuProfile { k_mode: fixed{k} | welch_satterthwaite{p}, kink_factor }` with the version tag `lpu-profile@1`; `LpuResult { model_digest, covariance_digest, profile, outputs, kinks }`. Each output of the model has its own entry: `y`, `u_c`, effective degrees of freedom, `k`, `U`, one sensitivity per input of the model, and flags. Covariances between outputs are up to `UNC.PROP.MVAR`.
- **Encoding:** RFC 8785, every double as IEEE-754 hex. `covariance_digest` is over the standard uncertainties, the correlation groups and, with `welch_satterthwaite`, the degrees of freedom, not over a matrix of all inputs, which for 30 000 of them would have 900 million entries.
- **Estimates and uncertainties:** expectation and standard deviation of the distribution of each input (`UNC.MODEL.DIST`). `propagate_lpu_at` takes measured values as estimates (`prop::estimates`, D-089 rule 1): value and sensitivities are those at the estimates, the uncertainties stay those of the stored model. `LpuResult.estimates` has the estimates of all inputs if one is mapped. Without a mapped input the result is the same to the bit. A bounded distribution with an end at exactly zero cannot be mapped (`one_sided_distribution_mapped`, rule 5). Correlation groups may join inputs of any distribution, because only second moments count here.
- **Variance:** c^T V c as one fixed-order sum over the squares and the pairs of correlated inputs, the products split exactly, on values scaled by one power of two. So two equal, fully correlated contributions cancel to zero and not to the rounding error of their squares.
- **What a correlation matrix can tell:** `UNC.MODEL.DIST` accepts one whose smallest eigenvalue is down to `-n 1e-12`. If the variance left is within that of the sum of the squares, it could be anything up to that limit. Then the limit is what counts, 1.4 ppm of the parts for two inputs, and the flag `cancelled` says so. Zero would claim more than the matrix says.
- **Degrees of freedom** are given by the caller per input, at least 1; the model document has no place for them, except in a scaled-t distribution. With `welch_satterthwaite`:
  - An input from a type-A dataset must have them (`dof_missing`). Any other input without is taken as exactly known.
  - A scaled-t input counts with its scale s, the experimental standard deviation of the mean. Its standard deviation is larger by √(ν/(ν−2)), which is the same allowance for few readings that k then makes.
  - A correlation group is one part of the variance, with the smallest degrees of freedom of its members that contribute. If its parts all add to the variance, that is exact for readings taken together.
  - Parts that work against each other are another matter, because the model does not say how the readings were taken. If the uncertainties were found apart from each other, then their errors do not cancel as the parts do. So the share of a group is the sum of the sizes of its parts. Example: contributions of 1 and 0.5 with a correlation of -0.9 and 20 degrees of freedom each have 4.4 together.
  - The flag `group_dof` says that the result is such a lower bound. `dof_floor` says that it would be below 1, where Student's t has no k that is worth anything; 1 is used, and k may be too small.
  - The effective degrees of freedom are not rounded down to a whole number.
- **Coverage factor:** quantile of Student's t for any real number of degrees of freedom from 1 and p from 0.5 to 0.9999, relative error at most 5e-12 (`UNC.MODEL.DIST`, `coverage_factor`). With infinitely many, the normal quantile.
- **Kinks:** the flag `lpu_not_applicable` names the operator node, the input component, the margin and the standard uncertainty there, which is the standard deviation also for a scaled-t input. Every output that depends on the operator has the flag `kink_in_reach`. The numbers are still in the result. No derivative of a real operator reports a kink yet, so until one does, the flag is silent for every model. A kink in a combination of inputs of one operator, as in `max(a, b)`, cannot be reported at all.
- **Limits of the profile:** k from 1 to 100, `kink_factor` from 1 to 1 000. An expanded uncertainty below `u_c`, or a kink within `u` that does not count, is not a choice.
- **Size:** at most 2^24 sensitivities that are not zero are kept, else `too_large`.
- **Underflow:** contributions all below 2^-500, or a product of derivatives that becomes zero, are `numeric`, because the result would look like no uncertainty.
- **Errors:** `invalid_profile{field}`, `invalid_dof{input, reason}`, `dof_missing{input}`, `no_derivative` and the other codes of `UNC.PROP.LPU.TAN` with the operator node, `operator_failed` (no finite value at the estimates), the binding errors of `UNC.PROP.MCM.BLOCK` (`provenance`, `unsupported_model`, `kernel`), `numeric`. A covariance that is not valid cannot get here: `UNC.MODEL.GRAPH.CHECK` refuses the model.
- **Determinism:** D0.
- **Performance budget:** model with 30 000 inputs and 20 operators in under 200 ms. Measured 2026-12-15: 152 ms, one run on a laptop with other builds running.
- **Crate:** `fid-kunc` (modules `prop::lpu::comb` and `prop::propagate`; KNP-1 applies).

## Test fixtures

`fixtures/unc/lpu/comb/` (CC-BY-4.0, invented numbers), written by `make_fixtures.py` with the Python standard library only: the length model of AC-1 and AC-2, the model of AC-4, a network of five operators with two correlation groups, and a table of t-quantiles. Expected values come from exact rational arithmetic and from numerical integration of the density with 50 digits, so they share no formula with the crate beyond the law of propagation itself. `crate_bits.txt` pins the bytes for AC-5.

## Build prompt

> In crate `fid-kunc`, module `prop::lpu`, implement `propagate_lpu(model, inputs, profile) -> Result<LpuResult, LpuError>`. Evaluate the validated model graph once at the input estimates through the kernel `evaluate` interface; for each operator node, in topological order with node-ID tie-break, take its Jacobian from `TangentTable` and chain into output-to-input sensitivities. Build the input covariance from distribution standard uncertainties and declared correlations; compute u_c^2 = c^T V c with fixed-order reductions. Profile `lpu-profile@1`: fixed k (default 2), or Welch-Satterthwaite (`dof_missing` if a type-A input lacks degrees of freedom). Set `lpu_not_applicable` when a kink margin is below `kink_factor` (default 3) times the propagated standard uncertainty of the kinked quantity. Encode the result canonically. Tests AC-1..AC-5 with `fixtures/unc/lpu/comb/`. Constraints: KNP-1, no finite differences, CONSTITUTION 8.

## Open questions

- The defaults (k = 2, kink_factor = 3) are for review by an uncertainty expert [unverified].
- So are three choices where the guide leaves room: the degrees of freedom of a correlation group whose parts all add up, the bound for one whose parts work against each other, and taking an input without declared degrees of freedom as exactly known unless it is of type A.
- Open: a place in the model for how the readings of a correlation group were taken. With it, the bound for opposed parts could give way to the exact number where they were taken together.
- **Maintainer waiver, 2026-12-15** (AGENTS rule 1): PR 896 has spec and code, because this page and `UNC.MODEL.DIST` record what the code does. It also adds the new function to the float lint of `fid-report`.
- A first-order budget is too small where a sensitivity vanishes at the estimates, for example a thermal expansion measured at 20 °C. Nothing in the result says so; `UNC.PROP.NLIN` and `UNC.PROP.VALID` are there for it. Open: a flag for a contribution whose sensitivity is zero only at the estimates.
- Build status (partial): REQ-001 to REQ-005 and AC-1 to AC-5 are implemented and tested. `built_in` is not set, because AC-H1 to AC-H3 need published examples encoded by someone who has the documents, and the harness `UNC.ORS.UNC.HARNESS`.

## Children

_Leaf: none._
