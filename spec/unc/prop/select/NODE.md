---
id: UNC.PROP.SELECT
title: Method selection, estimator policy and statement commit
level: 3
parent: UNC.PROP
kind: feature
status: leaf
phase: P1a
size: M
owners: []
claimed_by:
satisfies: [REQ-UNC.PROP-007, REQ-UNC.PROP-008]
covers: []
depends_on: [UNC.PROP.LPU, UNC.PROP.MCM, UNC.PROP.NLIN, UNC.PROP.VALID, UNC.PROP.RANK, UNC.UEC.CLASS, CORE]
side_effect: W2
determinism: D2
cli: [fid unc propagate-auto, fid unc propagate-commit, fid unc compare-methods]
mcp: [unc_propagate_auto, unc_propagate_commit, unc_compare_methods]
journal: [unc.propagate_auto@1, unc.propagate_commit@1, unc.compare_methods@1]
updated: 2026-12-22
---

# UNC.PROP.SELECT: Method selection, estimator policy and statement commit

## Purpose

The user-facing propagation commands. `unc.propagate_auto@1` picks LPU or MCM by a versioned rule, applies the versioned estimator policy and returns a scratch uncertainty statement; `unc.compare_methods@1` runs both and validates LPU against MCM; `unc.propagate_commit@1` attaches a statement to its result as a journaled W2 change. The rule and policy versions are recorded in every statement.

## Scope

**In:**
- Selection rule `unc-select@2` and its data table `nonsmooth-ops@1` (operator algorithm-ID patterns that are non-smooth)
- Estimator policy `est-policy@1`: reported value is the kernel value at the measured inputs; bias disclosure for non-negative quantity kinds near zero
- Commands `unc.propagate_auto@1` (R1), `unc.compare_methods@1` (R1), `unc.propagate_commit@1` (W2)
- Building the statement (class from `UNC.UEC.CLASS`, contributors from `UNC.PROP.RANK`)

**Out:**
- The engines (owned by `UNC.PROP.LPU`, `UNC.PROP.MCM`, `UNC.PROP.MVAR`)
- The validation computation (owned by `UNC.PROP.VALID`)

## Requirements

- **REQ-UNC.PROP.SELECT-001** When `unc.propagate_auto@1` runs, the system shall select MCM if any operator on the path to the output matches a pattern in `nonsmooth-ops@1` (minimum-zone, minimum-circumscribed and maximum-inscribed fits, max/min reductions, position with bonus) or if NLIN's outcome is not `linear_adequate`, and LPU otherwise.
- **REQ-UNC.PROP.SELECT-002** Every statement produced shall record `selection_rule = "unc-select@2"` and `estimate_convention = "est-policy@1"`.
- **REQ-UNC.PROP.SELECT-003** The reported value attached with a statement shall be the kernel value at the measured inputs and shall never be the MC mean.
- **REQ-UNC.PROP.SELECT-004** When the output quantity kind is non-negative (form, runout, position deviation) and the reported value is below 3 times its standard uncertainty [unverified], the statement shall disclose the MCM `mean_minus_fx` bias value and mark `bias_disclosed`.
- **REQ-UNC.PROP.SELECT-005** When `unc.compare_methods@1` runs, the system shall run LPU and MCM on the same model, inputs and seed, call `unc.prop.validate_lpu@1.0.0`, and return both results with `lpu_validated_by_mc`.
- **REQ-UNC.PROP.SELECT-006** When `unc.propagate_commit@1` runs on a scratch statement, the system shall verify that its model digest, input digests and seed match the result's current inputs and attach it in one journal event, and if they do not match, then it shall fail with `stale_statement` and commit nothing.
- **REQ-UNC.PROP.SELECT-007** If the result has no bound model, then `unc.propagate_auto@1` shall return a UEC-0 statement with reason from `UNC.UEC.CLASS` and shall not fail.
- **REQ-UNC.PROP.SELECT-008** If the comparison of `unc.compare_methods@1` at one and the same coverage probability fails (JCGM 101:2008, clause 8 [unverified: clause numbering]), then the statement shall be that of the Monte Carlo run and the result shall say that linear propagation was not validated.
- **REQ-UNC.PROP.SELECT-009** If the shapes of the inputs or the curvature of the model, with the shift of the mean by all its curved terms together, can move an end of the 95 % interval by more than half the tolerance of the comparison, then `unc.propagate_auto@1` shall select MCM and name the reason `not_normal` (D-118 rule 4).

## Acceptance criteria

- **AC-1** Given `fixtures/unc/select/ring.fidproj` (an LS circle diameter `C-1` and a minimum-zone roundness `C-2`, both with bound models), when `fid unc propagate-auto --result C-1 --seed 7 --json` runs, then the method is `LPU`; for `C-2` it is `MCM`; both statements carry `unc-select@2` and `est-policy@1`.
- **AC-2** Given `C-2` with true roundness near zero in the fixture, when propagated, then the reported value equals the kernel roundness value bit for bit, and `bias_disclosed = true` with `mean_minus_fx > 0`.
- **AC-3** Given `C-1`, when `fid unc compare-methods --result C-1 --seed 7 --json` runs, then `lpu_validated_by_mc = true`.
- **AC-4** Given a scratch statement from AC-1, when `fid unc propagate-commit --result C-1 --statement <digest>` runs, then the result carries the statement and one `unc.propagate_commit@1` event is journaled.
- **AC-5** (error path) Given AC-4's scratch statement after the result's input points changed, when committed, then it fails with `stale_statement` and the journal head is unchanged.
- **AC-6** (UEC-0) Given a result `C-3` with no model, when propagated, then a UEC-0 statement with reason `model_missing` is returned.
- **AC-7** (replay) Given the journal from AC-1..4, when replayed in exact mode on the same platform class, then the outcome is `IDENTICAL`.
- **AC-H1** Hypothesis: statements from `unc.propagate_auto@1` achieve coverage within the exact two-sided 99 % binomial band around p = 0.95 computed by `UNC.ORS.UNC.HARNESS` with N ≥ 1000 seeded repetitions on each of the ORS-UNC known-truth cases `lin-gauss`, `nonlin-rect`, `mvar-datum` of `UNC.ORS.UNC.BASE` (the `fid-ors` release named in the run record), measured by the harness coverage count per case; falsified if any case lies outside its band.
- **AC-H2** Hypothesis: `unc-select@2` never selects LPU where LPU fails validation: on the JCGM 101:2008 worked examples (additive model, mass calibration, comparison loss, gauge-block calibration [unverified: clause 9 numbering]), encoded from their published input definitions with the published results as reference values, on the `UNC.RDL.GEN.MZEQ` cases, on the ORS-UNC cases and on the shapes of the test `what_is_propagated_linearly_passes_the_comparison` (one large rectangle, two equal ones, half a rectangle, arcsine, trapezoid, leaning triangle, scaled t with 3, 4.5 and 200 degrees of freedom, shapes that cancel), no case for which `unc.compare_methods@1` returns `lpu_validated_by_mc = false` is selected as LPU, measured by running both commands on each case; falsified by any such case.
- **AC-H3** Hypothesis: for non-negative quantities with true value near zero, the disclosed `mean_minus_fx` estimates the observed estimator bias within ±20 % [unverified] on the ORS-UNC non-negative cases (`UNC.ORS.UNC.NZERO`), measured as the harness mean of (reported value − true value) against the mean disclosed bias; falsified if outside. Blocked until `UNC.ORS.UNC.NZERO` defines its cases [gap].

## Design

- **Registry command(s):** `unc.propagate_auto@1` (R1; `result_id`, `seed: u64`, `profile`; returns scratch statement plus engine outputs), `unc.compare_methods@1` (R1; same params; returns both results and validation), `unc.propagate_commit@1` (W2; `result`, `seed`, `kind`, `statement`; returns the digest of the committed statement).
- **Data structures:** `nonsmooth-ops@1` as a versioned data file of algorithm-ID glob patterns (`crates/fid-unc/data/nonsmooth-ops-1.txt`). The kinds that cannot be negative are those of `fid_kunc::prop::estimates`; the ratio is 3 [unverified].
- **Algorithm:** resolve bound model; walk operator path (sorted) against patterns; consult NLIN when LPU is a candidate; run the selected engine through the kernel; build the statement with class from `uec::assign` and contributors from RANK; a commit calculates again and compares the digest.
- **Errors:** `stale_statement`, `result_not_found`, engine errors passed through typed.
- **Pinned before the build (2026-12-22):**
  - **Nothing is kept between the calls.** A scratch statement is not cached. `unc.propagate_commit@1` gets the result, the seed, the kind (`auto` or `compared`) and the digest of the scratch statement. It calculates again with what is there now, and commits only if the digest is the same; otherwise `stale_statement`. So whatever has changed since is found: value, model, binding, declaration of another value, kernel. A straight line gives the same U for another value, so the statement also holds a digest of what it was calculated from (`evaluation`): results, estimates, value of the model, seed and kind. The event has these in full.
  - **Who answers.** The scratch statement names no principal, so that a person can commit what an agent calculated and the digests agree. The committed one names who committed it, and is a proposal if that was an agent or a script. Its digest is another one, and the answer gives both.
  - **What is committed** is one event with the result by its project-wide ID and digest, the statement, the seed and the binding. The host shows the statement as that of the result while the stored result, and every other result whose value the model took, still has the digest it had. It goes before a declaration, except with the mark `kernel_unreleased` (D-108) or while it is a proposal and a person made the declaration. A proposal does not replace what a person attached either. An event that cannot be read, such as one with a mark of a later version, takes the uncertainty of its own result away and stops nothing else; the command reads its event back before it commits it.
  - **The reported value of a result from a file stays that of the file.** REQ-003 holds for results that are evaluated here. The event records the value of the model. If the two differ, the statement has the mark `value_differs` and cannot be released (D-089 rule 10).
  - **Choice of the method.** `MCM` if an operator matches `nonsmooth-ops@1`, if linear propagation gives no derivative, if the verdict is not `linear_adequate`, if the shapes of the inputs matter (REQ-009), or if REQ-004 needs the bias; otherwise `LPU`. The answer says which of these it was. A Monte Carlo run that has not converged gives no statement (`not_converged`). It may take 4 million trials, because the 1 million of `unc.propagate_mcm@1` are not enough for a standard uncertainty whose first digits are about 95 to 99.
  - **What a decision can do with it.** With an `LPU` statement of this rule and the verdict `linear_adequate` the decision kernel may use a normal distribution, so the probability rule and the guard band both work. A straight line says nothing about the shape of the distribution, though: with one rectangular input the probability at half a width inside the limit is 0.75 and shown as 0.81. So without the comparison such a probability has the flag `normal_assumed` and releases nothing. An `MCM` statement has intervals and `u_std` and no `U` with a `k`, because no `k` belongs to it. Without its samples the probability rule answers `pdf_unavailable`. A guard band takes the farther end of the interval as `U` (flag `u_from_interval`). Giving the samples to the decision is the next step and not part of this leaf.
  - **Class.** The sources that a model names are claims. A project holds no records that confirm them, so every statement is UEC-1 with sources marked `unverified`, until such records exist.
  - **Comparison.** The two intervals are compared at the same probability, so linear propagation counts with the `k` of the normal distribution for 0.95 there and not with 2. The statement is that of linear propagation, with `lpu_validated_by_mc`, if they agree and nothing else speaks for Monte Carlo; otherwise that of the trials (`not_validated`). The ends of a run scatter with its seed. If it stopped as soon as they are stable to the tolerance, up to one good straight line in seven would fail (a review measured 29 of 200 at u = 0.3 um). So the comparison goes on until they scatter by less than a third of the tolerance, for a normal distribution `(8 u / tolerance)^2` trials, 26 000 to 2.6 million [unverified for other distributions].
  - **A later binding** leaves an attached statement as it is, as `UNC.MODEL.BIND` says for all existing results.
  - **Contributors** are stated for linear propagation. Not stated, and shown as that, are those of a Monte Carlo run, of which only approximations are known, of correlated inputs with a negative share, and of more than 1000 inputs.
  - **Sources.** A certificate on paper is cited as `declared`, because somebody typed it in.
  - **A disclosed bias** comes with the standard uncertainty that the number of trials gives it. For a straight line it is noise around zero, and the requirement discloses it all the same.
  - **Correlated inputs that are not normal** get the mark `shape_not_checked`, because no trials can check them (D-118).
  - **Repeated readings** (type A) without a scaled t distribution get the mark `dof_unknown`, and the answer says what to change in the model. The scaled t distribution needs more than 2 degrees of freedom, so at least 4 readings.
  - **The kernel.** The statement holds the digest of the manifest of its kernel, and of an unreleased one the mark (D-108).
  - **Attaching the same again** is refused (`already_attached`), except by a person who takes over a proposal.
  - **Bias.** `UNC.UEC.STMT` gets an optional member for the bias of REQ-004, for `MCM` only.
- **Determinism:** D2 (MCM seeded); LPU paths are D0.
- **Performance budget:** dispatch overhead under 1 ms beyond the engine's time [unverified until measured].
- **Crate:** `fid-unc`.

## Test fixtures

`fixtures/unc/select/ring.fidproj`: synthetic ring with 360 points generated from a known circle plus seeded noise (seed `0x52494E47`), with bound models; built by a test helper (CC-BY-4.0).

## Build prompt

> In crate `fid-unc`, implement three registry commands: `unc.propagate_auto@1` (R1; CLI `fid unc propagate-auto`; MCP `unc_propagate_auto`), `unc.compare_methods@1` (R1; `fid unc compare-methods`; `unc_compare_methods`) and `unc.propagate_commit@1` (W2; `fid unc propagate-commit`; `unc_propagate_commit`). Each is journaled with its command ID and result digest.
> Selection rule `unc-select@2`: choose MCM if any operator on the model path matches the versioned glob table `nonsmooth-ops@1` (minimum-zone, minimum-circumscribed, maximum-inscribed fits; max/min reductions; position with bonus) or the NLIN outcome is not `linear_adequate`; else LPU. Estimator policy `est-policy@1`: the reported value is the kernel value at the measured inputs, never the MC mean; for non-negative kinds (form, runout, position deviation) with value < 3·u, set `bias_disclosed` and copy the MCM output `mean_minus_fx`. Record both versions in every statement. Class comes from `fid-kunc` `uec::assign`; contributors from `prop::rank`.
> compare_methods: run LPU and MCM with the same seed, call `prop::validate_lpu` (`unc.prop.validate_lpu@1.0.0`), return both and the flag. propagate_commit: verify the scratch statement's model digest, input digests and seed against the result's current state, else `stale_statement` with nothing committed. No bound model: return UEC-0 (no error).
> Tests with `fixtures/unc/select/ring.fidproj`: LPU for the LS diameter, MCM for minimum-zone roundness; reported value bit-equal to the kernel value; bias disclosed near zero; LPU validated for the diameter; commit journals one event; stale commit refused; UEC-0 for the unbound result; exact replay IDENTICAL. Values of record are computed only in the kernel (CONSTITUTION C1). No panics, no `unwrap`.

## Open questions

- **`unc-select@2`** (2026-12-22) replaces `unc-select@1`: the reason `not_normal` (D-118 rule 4) selects MCM where version 1 selected LPU. A statement of version 1 gives no leave to use a normal distribution any more.

- **Built and tested (2026-12-22),** but not flagged as built: AC-3 to AC-7 hold for models of the shipped operators, and AC-1 and AC-2 with a test operator in the place of a minimum-zone fit, because no fit is an operator of a model yet. **H2 was falsified on 2026-12-22** by a model with one rectangular input much larger than the rest: linear propagation was chosen and the comparison fails. The rule now looks at the shapes (REQ-009, D-118), and H2 holds for the shapes in its list. Its U = 2 u was too large for the rectangle, and it would have been 7 % too small for a right triangle and 10 % for a curved model at the limit of `linear_adequate`. The new rule was found on these shapes, so they are no independent evidence; the examples of JCGM 101 and the ORS cases have not been run. It does not hold for correlated inputs that are not normal, which the Monte Carlo engine cannot draw. Open are `ring.fidproj`, the three hypotheses and a program with a released manifest. Replay recalculates each event (`propagate::replay`); a whole project is not replayed by any command yet.
- **What a mapped measured value does** is [D-089](../../../../decisions/D-089-mapped-value-replaces-the-mean.md) (accepted 2026-12-22, provisional).
- The disclosure threshold (value < 3u) is a placeholder for review by an uncertainty expert [unverified].
- Bias correction methods (rather than disclosure) are future `est-policy` versions; GUM-11 Bayesian estimation is the tracked option.

## Children

_Leaf: none._
