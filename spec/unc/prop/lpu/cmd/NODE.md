---
id: UNC.PROP.LPU.CMD
title: The unc.propagate_lpu@1 command
level: 4
parent: UNC.PROP.LPU
kind: feature
status: leaf
phase: P1a
size: S
owners: []
claimed_by:
satisfies: [REQ-UNC.PROP.LPU-005]
covers: []
depends_on: [UNC.PROP.LPU.COMB, UNC.MODEL.BIND, CORE.BUS.PIPE, CORE.REG.DEF]
side_effect: R1
determinism: D0
cli: [fid unc propagate-lpu]
mcp: [unc_propagate_lpu]
journal: [unc.propagate_lpu@1]
updated: 2026-12-22
---

# UNC.PROP.LPU.CMD: The unc.propagate_lpu@1 command

## Purpose

The registry command that runs LPU on the model bound to a result and returns the scratch `LpuResult`. It is a pure compute (R1): it commits nothing; committing a statement goes through `UNC.PROP.SELECT`.

## Scope

**In:**
- `unc.propagate_lpu@1` (R1): resolve the bound model and current input values of a result, call `propagate_lpu`, return the result with input digests
- Activity Log entry while recording or inside a Command Program (CONSTITUTION 3, D-031)

**Out:**
- The engine (owned by `UNC.PROP.LPU.COMB`)
- Commit (owned by `UNC.PROP.SELECT`)

## Requirements

- **REQ-UNC.PROP.LPU.CMD-001** When `unc.propagate_lpu@1` runs on a result with a bound model, the system shall return the `LpuResult` together with the model digest and input digests used.
- **REQ-UNC.PROP.LPU.CMD-002** If the result has no bound model, then the command shall fail with `model_missing` and return no numbers.
- **REQ-UNC.PROP.LPU.CMD-003** The command shall change no document state and write no Record Journal entry.

## Acceptance criteria

- **AC-1** Given `fixtures/unc/select/ring.fidproj` (result `C-1`, LS circle diameter with a bound model), when `fid unc propagate-lpu --result C-1 --json` runs, then the output carries `u_c`, `k`, `U`, sensitivities, the model digest and input digests.
- **AC-2** (error path) Given result `C-3` with no model, then the command fails with `model_missing`.
- **AC-3** Given AC-1, then the Record Journal head is unchanged.
- **AC-4** (replay) Given a Command Program step calling AC-1, when replayed in exact mode, then the result bytes are `IDENTICAL`.
- **AC-H1** Hypothesis: `unc.propagate_lpu@1`, run end to end on the JCGM 100:2008 Annex H examples (end-gauge calibration H.1, simultaneous resistance and reactance H.2 [unverified: annex numbering]), encoded from their published inputs, reproduces the published combined standard uncertainty and expanded uncertainty with agreement to the number of significant digits the guide publishes (at most one unit in the last published digit), measured by comparing `u_c` and `U` from the command's JSON output with the published values; falsified if any example disagrees beyond that.

## Design

- **Registry command(s):** `unc.propagate_lpu@1` (R1; params `result`, `profile: String = "lpu-profile@1"`; returns the numbers as decimals, `LpuResult` with its bits, and the digests). `result` is named as in the other commands on results.
- **Data structures:** none new.
- **Algorithm:** resolve binding (`UNC.MODEL.BIND`), gather inputs, call the engine, return.
- **Errors:** `result_not_found`, `model_missing`, engine errors typed.
- **Determinism:** D0.
- **Performance budget:** dispatch overhead under 1 ms beyond the engine [unverified until measured].
- **Crate:** `fid-unc`.

## Test fixtures

Reuses `fixtures/unc/select/ring.fidproj` (CC-BY-4.0).

## Build prompt

> In crate `fid-unc`, add registry command `unc.propagate_lpu@1` (R1; CLI `fid unc propagate-lpu`; MCP `unc_propagate_lpu`; `--json`). Resolve the result's bound model through the model-binding API, gather current input values, call `fid_kunc::prop::lpu::propagate_lpu` with the profile (default `lpu-profile@1`), and return the `LpuResult` with the model digest and input digests. Fail `model_missing` when nothing is bound. R1: no state change and no Record Journal entry; Activity Log only while recording or inside a Command Program. Tests AC-1..AC-4. Constraints: values of record only from the kernel (C1); CONSTITUTION 8.

## Open questions

- **What a mapped measured value does** is [D-089](../../../../../decisions/D-089-mapped-value-replaces-the-mean.md) (accepted 2026-12-22, provisional).
- **Built (2026-12-22)** in `fid_unc::propagate`, over `fid_unc::inputs`. The result shows each input with its estimate, what the model declares, and the digest of the result the value comes from (D-089 rule 8), the marks of D-089, and the verdict of `UNC.PROP.NLIN`: `reportable` is false if linear propagation is not good enough here, and `held_back_by` lists all that keeps a release from resting on the number. Tested through the bus on a project with results from a file (`crates/fid-compose/tests/propagation.rs`), with the kernel of the program and a manifest that the test writes.
- **Not flagged as built**, because these are open:
  - No version of the program has been released. The shipped one calculates in the state `kernel_unreleased`, which holds back every release and decision (D-108).
  - `fixtures/unc/select/ring.fidproj` (AC-1) does not exist, and no result that this program evaluates is stored in a project yet. The tests use a results file instead.
  - AC-4 replays a Command Program, and `fid-program` has no handler in the program yet. The tests show that the same call gives the same bytes in another session.
  - AC-H1 needs operators for products and ratios in the kernel, and for H.1 a coverage factor from effective degrees of freedom. Neither the operators nor a place for the degrees of freedom of an input in `uncertainty-model/v1` exist. The hypothesis is untested, neither supported nor refuted.
- **The value of the model and the measured value** are both shown. If they differ, the mark `value_differs` holds back a release (D-089 rule 10). `UNC.PROP.SELECT` has to decide which of them is reported before that can be lifted. A one-sided effect with a mean (rule 5) is held back by this as well.
- **Quantities that cannot be negative** are recognised by the `quantity_kind` that the model gives an input (`form`, `runout`, `position_deviation`). A flatness that a model calls a `length` gets no mark.

## Children

_Leaf: none._
