---
id: UNC.PROP.MCM.CMD
title: The unc.propagate_mcm@1 command and block scheduling
level: 4
parent: UNC.PROP.MCM
kind: feature
status: leaf
phase: P1a
size: M
owners: []
claimed_by:
satisfies: [REQ-UNC.PROP.MCM-001, REQ-UNC.PROP.MCM-004]
covers: []
depends_on: [UNC.PROP.MCM.BLOCK, UNC.PROP.MCM.ADAPT, UNC.PROP.MCM.INTVL, UNC.PROP.MCM.SAMP, UNC.MODEL.BIND, CORE.BUS.PIPE, CORE.REG.DEF, CORE.JOB.PROG, CORE.STO.CAS]
side_effect: R1
determinism: D2
cli: [fid unc propagate-mcm]
mcp: [unc_propagate_mcm]
journal: [unc.propagate_mcm@1]
updated: 2026-12-22
---

# UNC.PROP.MCM.CMD: The unc.propagate_mcm@1 command and block scheduling

## Purpose

The registry command that runs adaptive Monte Carlo on the model bound to a result. It schedules blocks over worker threads, gathers them in block-index order, asks the adaptive rule after each completed prefix, enforces the failure-ratio limit, summarises the samples, and returns the scratch `McmResult` with the digest of the sample set. Thread count never changes the result.

## Scope

**In:**
- `unc.propagate_mcm@1` (R1, long-running job with progress and cancellation)
- Scheduling: workers take block indices; results are consumed strictly in block-index order; speculative blocks beyond the stop point are discarded
- Failure-ratio verdict: fail with `trial_failures` above 0.1 % of attempted trials [unverified], naming the lowest failing trial index
- The digest of the sample set `mcm-samples@1`, which is not stored here
- `McmResult { trials, interval, u, mc_mean, mean_minus_fx, samples_ref, flags, profile }`

**Out:**
- Engine functions (owned by BLOCK, ADAPT, INTVL, SAMP)
- Commit and method selection (owned by `UNC.PROP.SELECT`)

## Requirements

- **REQ-UNC.PROP.MCM.CMD-001** When `unc.propagate_mcm@1` runs, the system shall evaluate blocks until the adaptive rule returns stop or cap, considering only the completed prefix of blocks in index order.
- **REQ-UNC.PROP.MCM.CMD-002** Given the same model digest, inputs, seed and profile, the command shall return a bit-identical trial count, interval and sample-set digest on the same platform class for 1, 2 and 8 worker threads.
- **REQ-UNC.PROP.MCM.CMD-003** If failed trials exceed 0.1 % of attempted trials [unverified], then the command shall fail with `trial_failures` naming the lowest failing trial index and the count.
- **REQ-UNC.PROP.MCM.CMD-004** When cancelled, the command shall stop scheduling, return `cancelled` and give no numbers.
- **REQ-UNC.PROP.MCM.CMD-005** The command shall change no document state and write no Record Journal entry.

## Acceptance criteria

- **AC-1** Given `fixtures/unc/select/ring.fidproj` result `C-2` (minimum-zone roundness), when `fid unc propagate-mcm --result C-2 --seed 7 --threads 1 --json` and the same with `--threads 8` run, then trial count, interval and samples digest are identical.
- **AC-2** Given `fixtures/unc/mcm/block/linear2.json` bound to a result, then the interval matches the analytic normal interval within the achieved tolerance.
- **AC-3** (error path) Given `fixtures/unc/mcm/cmd/fail_often.json` (about 1 % failing trials), then `trial_failures` with the lowest index.
- **AC-4** Given a cancel after the first block, then `cancelled`, and no numbers.
- **AC-5** Given a cap of 20 000 on a slowly converging model, then the result has flag `not_converged`.
- **AC-H1** Hypothesis: `unc.propagate_mcm@1` reproduces the published Monte Carlo estimate, standard uncertainty and coverage-interval endpoints of the JCGM 101:2008 worked examples (additive model, mass calibration, comparison loss, gauge-block calibration [unverified: clause 9 numbering]), encoded from their published input definitions with the published results as reference values, with agreement to the number of significant digits the guide publishes (at most one unit in the last published digit), measured by comparing the command's JSON output (seed recorded) with the published values; falsified if any example disagrees beyond that.
- **AC-H2** Hypothesis: Monte Carlo intervals from this command achieve coverage within the exact two-sided 99 % binomial band around p = 0.95 computed by `UNC.ORS.UNC.HARNESS` with N ≥ 1000 seeded repetitions on the ORS-UNC known-truth case `nonlin-rect` of `UNC.ORS.UNC.BASE` (the `fid-ors` release named in the run record), measured by the harness coverage count; falsified if the count lies outside the band.
- **AC-H3** Implementation check of the adaptive stop rule `mcm-adapt@1` (moved from `UNC.PROP.MCM.ADAPT`, #311): for the mass-calibration, comparison-loss and gauge-block examples of JCGM 101:2008 [unverified: clause 9 numbering], with p = 0.95, n_dig = 2 and the default cap, run `unc.propagate_mcm@1` adaptively over 1000 seeds. Count the runs whose stopped estimate, u(y) and each interval endpoint lie within delta of the reference values (the published values, or a long-run reference where the guide gives none). Each count must agree with the rate that an independent reference simulation of the §7.9.4 rule predicts [simulated], by a two-sided exact binomial test at level 0.01. Also report the median trial count at stop next to the adaptive trial counts the guide reports. §7.9 gives no coverage-of-truth guarantee: a shortfall below 0.95 is a property of the rule (s with h - 1 degrees of freedom, optional stopping). The check fails if any count disagrees with its predicted rate.

## Design

- **Registry command(s):** `unc.propagate_mcm@1` (R1; params `result`, `seed`, `profile: String = "mcm-profile@1"`, `max_trials`, `threads` (without it as many as the machine has, up to 8); returns `McmResult`).
- **Data structures:** `McmResult` with canonical encoding.
- **Algorithm:** resolve binding; validate; worker pool over block indices; ordered collector; ADAPT after each prefix block; INTVL on the final set; SAMP encode for the digest.
- **Errors:** `model_missing`, `trial_failures{first, count}`, `cancelled`, engine errors typed.
- **Determinism:** D2.
- **Performance budget:** C-2 in under 30 s on 8 threads [unverified until measured].
- **Crate:** `fid-unc`.

## Test fixtures

`fixtures/unc/select/ring.fidproj` and `fixtures/unc/mcm/` (CC-BY-4.0).

## Build prompt

> In crate `fid-unc`, add registry command `unc.propagate_mcm@1` (R1; CLI `fid unc propagate-mcm`; MCP `unc_propagate_mcm`; `--json`; runs as a job with progress and cancellation). Resolve the bound model; run `fid_kunc::prop::mcm::block::run_block` on worker threads by block index; consume completed blocks strictly in index order and call `mcm_adapt` after each; discard speculative blocks past the stop. Fail `trial_failures` if failures exceed 0.1 % of attempted trials (name the lowest index). Summarise with `interval::summarize` (fx = the kernel value at the measured inputs), and encode samples with `samples::encode` for their digest. Return `McmResult`. Results must be identical for any thread count. No Record Journal entry (R1). Tests AC-1..AC-5. Constraints: C1, CONSTITUTION 8.

## Open questions

- **What a mapped measured value does** is [D-089](../../../../../decisions/D-089-mapped-value-replaces-the-mean.md) (accepted 2026-12-22, provisional).
- **Built (2026-12-22)** in `fid_unc::propagate` (`mcm`, `trials`), over `fid_unc::inputs` as `unc.propagate_lpu@1` is. Tested on models in memory (`crates/fid-unc/tests/propagate_mcm.rs`) and through the bus on a project with results from a file (`crates/fid-compose/tests/propagation.rs`). Choices:
  - The parameters are `result`, `seed`, `profile`, `max_trials` (20 000 to 10 000 000, by default 1 000 000) and `threads`. `mcm-profile@1` has p = 0.95 and two digits. `seed` is a whole number up to 4294967295 and has no default, because the registry has no wider integer.
  - The run is ended by the interval with as much probability on each side. The shortest one is given as well.
  - Failed trials are counted after each block over all trials so far, and more than 1 in 1000 ends the run at once. A later block cannot save it, so the outcome does not depend on `max_trials`. With `reaches_below_zero` one failed trial ends it (D-089 rule 5).
  - **The sample set is not stored.** The command is R1 and only calculates. Storing would write into a project that was opened to be read, and each call with another seed would leave up to 64 MiB that nothing refers to. The digest is in the result, and the seed gives the same set again. `UNC.PROP.SELECT` stores it with the statement that refers to it. A set larger than `mcm-samples@1` allows has no digest.
  - After each block the rule takes the standard uncertainty of all trials from the counts, means and standard uncertainties of the blocks (`pooled_u`), so the work grows with the number of trials and not with its square. The numbers of the result are made from all values together.
  - Only the values of the evaluated output are kept for the whole run. Those of others are kept as long as the sample set is within its size.
  - A thread that fails or panics counts where its block would have been looked at. The caller gets an error and no panic.
- **Not flagged as built**, because these are open:
  - No version of the program has been released. The shipped one calculates in the state `kernel_unreleased`, which holds back every release and decision (D-108).
  - AC-1 names a minimum-zone roundness of `ring.fidproj`. That project does not exist, and no fit is an operator that a model of a stored result can use. The same bytes for 1, 2, 3 and 8 threads are shown for a sum.
  - AC-2 and AC-3 name fixtures with test operators, which no released kernel has. The tests use the operators of `fid-kunc`: a sum of two normal inputs, and the thermal operator with 1 % of its temperatures below 0 K.
  - A cancellation is looked for between pieces of 500 trials in each thread, and not within one. With the operators there are now that is milliseconds; a slow operator would need a look of its own.
  - An input from repeated readings without a scaled t distribution is drawn from the normal one of the model and held back with `dof_unknown`.
  - The command has cancellation and no progress: a handler has no way to report it yet.
  - AC-H1 to AC-H3 have not been measured. They need operators for products and quotients in the kernel, and AC-H2 the harness of `UNC.ORS.UNC`.
- The 0.1 % failure limit is from the parent and unreviewed [unverified].
- **From `UNC.PROP.MCM.ADAPT` (#311):** the stop-rule checks on the three worked examples without a closed form are AC-H3 here. They need end-to-end models and published reference values, and ADAPT's own AC-H1 covers the two closed-form additive-model examples.

## Children

_Leaf: none._
