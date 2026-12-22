---
id: UNC.PROP.NLIN
title: Nonlinearity assessment for LPU
level: 3
parent: UNC.PROP
kind: task
status: leaf
phase: P1a
size: M
owners: []
claimed_by:
satisfies: [REQ-UNC.PROP-002]
covers: []
depends_on: [UNC.PROP.LPU.COMB, UNC.MODEL.GRAPH, UNC.UEC.STMT, KRN.MAN.KCI, KRN.MAN.CARD]
side_effect: R1
determinism: D0
cli: []
mcp: []
journal: []
updated: 2026-12-15
---

# UNC.PROP.NLIN: Nonlinearity assessment for LPU

## Purpose

Decides whether a first-order LPU result can be trusted for a given model and operating point, and records the outcome and its evidence values in the statement's `nonlinearity` field. The criterion `nlin@1` estimates how much the variance would change without the straight line, from evaluations of the model one standard uncertainty away from the estimates and at a fixed set of draws from the inputs' distributions, and compares that with the first-order variance. This is a probe of the model output, not a way to obtain sensitivities, which still come only from tangents. The spec card is written in our own words. It cites JCGM 100:2008 (the higher-order-terms note in its clause on uncorrelated input quantities) and the 2026 amendment on nonlinearity by designator and clause only [unverified: amendment clause numbers and criteria]. If the amendment's criteria differ, they become `nlin@2`.

## Scope

**In:**
- Spec card `nlin@1` (kernel spec-card registry), reviewed by an uncertainty expert before release
- Sigma-point curvature probe: for each input i, d_i = f(x + u_i e_i) + f(x - u_i e_i) - 2 f(x); mixed terms for the pairs among the 32 inputs that change the output most [unverified choice]
- Probe of the whole distribution: 512 fixed draws of all inputs, each with the one opposite [unverified number]
- Variance estimate V2 of what the straight line leaves over: curvature and cubic terms, or the value from the draws if that gives a worse outcome (see Design)
- Outcome `linear_adequate`, `second_order_needed` or `use_mcm`, with evidence values (V1, V2, ratio, counts of probed inputs and pairs, `cross_terms_truncated`)
- `lpu_reportable` flag on the outcome: true only for `linear_adequate`

**Out:**
- LPU itself (owned by `UNC.PROP.LPU`)
- Running MCM and refusing to commit an LPU result (owned by `UNC.PROP.SELECT` and `UNC.PROP.MCM`)
- The statement type (owned by `UNC.UEC.STMT`)

## Requirements

- **REQ-UNC.PROP.NLIN-001** When LPU is evaluated, the system shall run the nonlinearity assessment and record its outcome and evidence values in the statement's `nonlinearity` field.
- **REQ-UNC.PROP.NLIN-002** The outcome shall carry `lpu_reportable = false` for every outcome other than `linear_adequate`, so that `UNC.PROP.SELECT` does not commit the LPU result as the reported uncertainty without an MCM evaluation.
- **REQ-UNC.PROP.NLIN-003** The assessment criteria and their version shall be recorded as `nlin@<semver>` and cite JCGM 100 and its amendment by designator and clause only [unverified: clause numbers].
- **REQ-UNC.PROP.NLIN-004** The assessment shall return `use_mcm` whenever V1 is below 1e-6 times V2 (including V1 = 0), so the GUM cosine-error family (first derivative vanishing at the estimate) is never `linear_adequate`.
- **REQ-UNC.PROP.NLIN-005** The assessment shall return `linear_adequate` when V2 / V1 is at most 0.01, `second_order_needed` when it is at most 0.1, and `use_mcm` otherwise [unverified: thresholds pending expert review of the amendment].
- **REQ-UNC.PROP.NLIN-006** If any probe evaluation fails in the kernel, then the assessment shall return `use_mcm` with reason `probe_failed` and the input index, and shall not fail the propagation.

## Acceptance criteria

- **AC-1** Given `fixtures/unc/nlin/linear.json` (a linear gauge-block model), when assessed after LPU, then the outcome is `linear_adequate` with V2 = 0 exactly and `lpu_reportable = true`.
- **AC-2** Given `fixtures/unc/nlin/cosine_error.json` (length L cos(theta) at theta = 0 with u(theta) = 1 mrad), then the outcome is `use_mcm` and `lpu_reportable = false`.
- **AC-3** Given `fixtures/unc/nlin/product.json` (Y = X1 X2 with means 0 and unit uncertainties, a known second-order case), then V2 equals the analytic value to relative 1e-12 and the outcome is `use_mcm`.
- **AC-4** Given a model with 100 inputs, then evidence shows the 496 pairs among 32 inputs and `cross_terms_truncated = true`.
- **AC-5** Given a statement built from AC-1, then its `nonlinearity` field carries `nlin@1`, the outcome and V1, V2.
- **AC-6** Given AC-3 on x86-64, ARM64 and wasm32, then the outcome bytes are identical.
- **AC-H1** Hypothesis: `nlin@1` never declares a non-linear case adequate: across the JCGM 101:2008 worked examples (additive model, mass calibration, comparison loss, gauge-block calibration [unverified: clause 9 numbering]), encoded from their published input definitions with the published results as reference values, the ORS-UNC known-truth cases `lin-gauss`, `nonlin-rect` of `UNC.ORS.UNC.BASE` (the `fid-ors` release named in the run record) and the cosine-error and product families of this node's fixtures, no case with outcome `linear_adequate` has `validated = false` from `UNC.PROP.VALID`, and at most 20 % [unverified] of cases with outcome other than `linear_adequate` have `validated = true`, measured by tabulating both outcomes; falsified if any false `linear_adequate` occurs or the over-conservative rate exceeds 20 %.

## Design

- **Registry command(s):** none; called by `UNC.PROP.SELECT` after `propagate_lpu`. Algorithm ID `unc.prop.assess_nonlinearity@1.0.0`, criteria `nlin@1`, with a spec card. The module documentation of `prop::nlin` holds the pinned rules.
- **Function:** `assess_nonlinearity(model, engine, lpu) -> one NlinOutcome per output`, each `{ output, verdict, v1, v2, curvature, cubic, sampled, ratio?, probed_inputs, probed_pairs, cross_terms_truncated, reason? }`. `to_statement` gives the record for `UncertaintyStatement.nonlinearity`.
- **Probes:** the estimates, which are those of the `LpuResult`; every input up and down by its standard uncertainty; the four corners of every pair among the paired inputs, which are all inputs up to 32 and otherwise the 32 that change the output most. Ranking goes by that change and not by the first-order contribution, which is zero for just the inputs that matter here.
- **Draws:** 512 draws of all inputs at once from their own distributions and correlations, each with the one opposite, at fixed addresses of the generator. Terms that one standard uncertainty hides show up here: a fourth power, an angle known to about one turn, a product of three inputs, cubic terms of correlated inputs, and what two inputs outside the 32 do together, such as a coefficient of expansion and a temperature beside the points of a fitted cylinder.
- **What is compared:** the change of the output less the straight line `sum c_i s_i`. The steps `s_i` are the differences of the numbers that the model really gets. So a linear model leaves nothing over, also where an uncertainty is in the last digits of its value.
- **V2** is the sum of the first two, or the third if that gives a worse outcome:
  - `curvature`: tr((H V)^2) / 2 from the second differences, with the correlations among the paired inputs. Without correlations it is the sum of d_i^2 / 2 and of the squared mixed terms.
  - `cubic`: along each input and for each pair, each term alone with its first-order contribution. Second differences cannot see an odd term: for y = x + a x^3 at x = 0 they are zero for every a.
  - `sampled`: the variance of what is left over at the draws, plus the size of twice its covariance with the line. It leaves no term out, but it scatters: about 13 to 26 % for terms of second and third order and 65 % for a fourth power. That is why the exact differences stay beside it.
- **V1** is computed here from the sensitivities, the standard deviations and the correlations. `u_c` of the first-order result is not used, because it can stand for something else (the scale of a t distribution, or parts that cancel).
- **Reasons** beside a large ratio: `probe_failed` with the input, `not_finite` (an estimate overflows), `kink_in_reach` (the flag of `UNC.PROP.LPU.COMB`), `first_order_vanishes` (REQ-004).
- **Errors:** a probe that fails is an outcome. An error is only that the first-order result belongs to another model (`values`) or that the model does not bind to the kernel.
- **Rounding** of the model's own values can raise V2. It matters when an uncertainty is in the last digits of its value.
- **Not seen:** what happens only where hardly any of the 1024 points is, such as a step more than three standard uncertainties away. `UNC.PROP.VALID` compares with a full propagation of distributions.
- **Determinism:** D0.
- **Performance budget:** 1 + 2n + 1024 evaluations of the model and four for each pair, at most 4 * 496 for one output. Outputs share them, but each can have its own 32 inputs; under 2 s for a 1 000-point cylinder model [unverified until measured].
- **Crate:** `fid-kunc` (module `prop::nlin`; KNP-1 applies).

## Test fixtures

`fixtures/unc/nlin/` (CC-BY-4.0, invented numbers), written by `make_fixtures.py` with the Python standard library only: linear, cosine error, product, and a quadratic polynomial with correlated inputs. The expected values come from second derivatives taken symbolically in exact rational arithmetic. `crate_bits.txt` pins the bytes for AC-6.

## Build prompt

> In crate `fid-kunc`, module `prop::nlin`, implement `assess_nonlinearity(model, x, lpu_result) -> NlinOutcome` (algorithm `unc.prop.assess_nonlinearity@1.0.0`, criteria `nlin@1`). Compute V1 from the LPU sensitivities and covariance. For each input i (model order), evaluate the model through the kernel `evaluate` at x plus or minus u_i e_i and form d_i = f+ + f- - 2 f0; add mixed terms from corner evaluations for the 32 inputs that change the output most, cubic terms and the draws as in Design (set `cross_terms_truncated` when inputs exceed 32). V2 as in Design, with fixed-order sums. Outcome: `use_mcm` if V1 < 1e-6 V2; else `linear_adequate` if V2/V1 <= 0.01, `second_order_needed` if <= 0.1, else `use_mcm`; `lpu_reportable` only for `linear_adequate`. A failed probe gives `use_mcm` with reason `probe_failed`. Write a spec card `nlin@1` in your own words citing JCGM 100:2008 and its nonlinearity amendment by designator and clause only (no pasted text). Tests AC-1..AC-6 with `fixtures/unc/nlin/`. Constraints: KNP-1, CONSTITUTION 8; sensitivities never come from these probes.

## Open questions

- **Changed when built (2026-12-15), for review by an uncertainty expert with the thresholds:** V2 has the cubic terms and the correlations, inputs are ranked by their effect, the inputs' distributions are drawn from, and a kink in reach rules the linear result out. Each of them closes a case that the first design took as linear. The cubic terms enter with their sign dropped, so a term that lowers the variance counts as well.
- AC-4 said "32 probed pairs"; the budget of 4 * 496 evaluations shows that the pairs among 32 inputs were meant.
- Build status (partial): REQ-002 to REQ-006 and AC-1 to AC-6 are implemented and tested. For REQ-001 the record for the statement is there; `UNC.PROP.SELECT` builds the statement. `built_in` is not set because of that and of AC-H1, which needs the published examples and the known-truth cases of `UNC.ORS.UNC.BASE`.
- **Applied:** the amendment text has still not been read for this spec. `nlin@1` uses the classical second-order-term criterion, which the free JCGM 100:2008 text describes. An uncertainty expert must compare it with the amendment and confirm or replace the thresholds as `nlin@2` [unverified].
- **Maintainer waiver, 2026-12-15** (AGENTS rule 1): this page and its code are in one PR, because the page records what the code does.
- The draws replace the question of what the truncation to 32 inputs misses. Whether 512 are the right number is unmeasured on real point clouds [unverified]. A ratio near a threshold can fall on either side of it, but always on the same for the same model.

## Children

_Leaf: none._
