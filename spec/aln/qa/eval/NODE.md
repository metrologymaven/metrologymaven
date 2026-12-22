---
id: ALN.QA.EVAL
title: Evaluation of an alignment method without a project
level: 3
parent: ALN.QA
kind: feature
status: leaf
phase: P1a
size: M
owners: []
claimed_by:
satisfies: [REQ-ALN.QA-008]
covers: []
depends_on: [ALN.BFIT.ICP.LOOP, ALN.BFIT.FEAT.SOLVE, ALN.RPS.CLASSIC, ALN.RPS.ITER, ALN.RPS.LOCK, ALN.RPS.VECTOR.LOOP, ALN.XFM.PAIRS]
uses_artifacts: [UNC.ORS.ALN]
side_effect: R1
determinism: D0
cli: [fid align evaluate-input]
mcp: [align_evaluate_input]
journal: [align.evaluate_input@1]
updated: 2026-12-22
---

# ALN.QA.EVAL: Evaluation of an alignment method without a project

## Purpose

Evaluates one alignment method on an input document and returns the pose ([D-106](../../../../decisions/D-106-alignment-evaluation-without-a-project.md)). It reads a document and writes nothing. The suite `ors-aln` of independent reference answers is evaluated with it, and a person can check a method with their own numbers.

## Scope

**In:** the four published input formats; one answer for all methods; the same solver, version and defaults as the command that aligns in a project.
**Out:** comparison with expected values (`UNC.ORS.RUN`); which evaluating command stands for which aim (the table of the frozen suite); datum systems (`UNC.ORS.DRF`); elements of a project (`align.run_*`).

## Requirements

- **REQ-ALN.QA.EVAL-001** When given a method and an input document, the command shall return the transform `x -> R x + t` with the translation in metres and the rotation vector in radians, its angle from 0 to pi, and the status.
- **REQ-ALN.QA.EVAL-002** The command shall use the solver, algorithm version and default parameters of the `align.run_*` command that the method names.
- **REQ-ALN.QA.EVAL-003** The answer shall name the algorithm with its version, and the digest of the input document.
- **REQ-ALN.QA.EVAL-004** For a best-fit the answer shall also give the RMS as the input format defines it, the number of iterations, the estimated rest and, with locks, the six parameters as the solver held them.
- **REQ-ALN.QA.EVAL-005** The command shall change neither a project nor the Record Journal, and shall work without a project.
- **REQ-ALN.QA.EVAL-006** If the document has an unknown `schema`, an unknown member, a number that is not finite, or a `command` other than the method, then the command shall fail with a code that names the member, and give no pose.
- **REQ-ALN.QA.EVAL-007** If the method cannot solve the data, then the command shall fail with the code of the solver.
- **REQ-ALN.QA.EVAL-008** When a run ends without `ok`, the answer shall have the status `not_converged`, what would help, and the best pose so far under `best_so_far` instead of `transform`.
- **REQ-ALN.QA.EVAL-009** The command shall take exactly one of `file`, a handle to an approved import root that the host opens, and `input`, the document itself, and shall open no path from its input.

## Acceptance criteria

- **AC-1** Given every case of the suite `ors-aln`, when its input is evaluated through the bus, then translation, rotation and, where the case has them, RMS and parameters are within the tolerances of the case, for the default metric and for point to point.
- **AC-2** Given data of each input format as elements of a project and as a document, then the pose, the algorithm and the version of the `align.run_*` command and of the evaluation are bit-identical.
- **AC-3** Given an open project, when an evaluation runs, then its journal head is the same before and after; without a project the same evaluation gives the same bytes.
- **AC-4** (error path) Given documents with an unknown schema, an unknown member, a number that is not finite, another `command`, and both or none of `file` and `input`, then each fails with its code and no pose.
- **AC-5** Given a best-fit with a limit of one iteration, then the answer is `not_converged` with `best_so_far` and advice, and has no `transform`.
- **AC-6** Given AC-1 on x86-64 and aarch64, then the answers are bit-identical.

## Design

- **Registry command:** `align.evaluate_input@1` (R1, `fs_effect: read_root`). Params: `method`, one of `align.run_321@1`, `align.run_321_iterative@1`, `align.run_bestfit@1`, `align.run_bestfit_features@1`, `align.run_point_pairs@1`, `align.run_rps@1` and `align.run_rps_vector@1`; `file` or `input`; optional `metric` and `max_iterations` for best-fits. Without `metric` the default of `align.run_bestfit@1` holds.
- **Input formats:** `ors-align-input/v1`, `ors-bestfit-input/v1`, `ors-featurefit-input/v1` and `ors-constrained-bestfit-input/v1`. What a member means is in `fixtures/ors/aln/FORMATS.md` (UNC.ORS.ALN). A change of meaning is a new `schema`.
- **Algorithm:** parse the document strictly; give directions length 1; build the solver's input (the faces of the best-fit formats become `fid-geo-cad` bodies, the polynomial face a NURBS patch of degree 3); call the solver; put its answer into the one form.
- **Vector RPS:** every direction in which a point is held is one vector point.
- **Errors:** `input_schema_unknown`, `input_member_unknown`, `input_invalid`, `method_mismatch`, `input_source_required`, and the codes of the solvers.
- **Determinism:** D0.
- **Performance budget:** reading and building take less than a tenth of the solver's time for 10^5 points [unverified until measured].
- **Crate:** `fid-align`.

## Test fixtures

The suite `ors-aln` (UNC.ORS.ALN, CC-BY-4.0). Two of its inputs are too large for the repository and are generated in CI by `ors-gen`.

## Build prompt

> In crate `fid-align`, register `align.evaluate_input@1` (R1, D0; CLI `fid align evaluate-input --method <command ID> (--file <handle> | --input <json>) [--metric] [--max-iterations] --json`; MCP `align_evaluate_input`; Activity Log only, never the Record Journal). Parse the four input formats of `fixtures/ors/aln/FORMATS.md` strictly (unknown members are errors), build the input of the solver that the method's `align.run_*` command uses, call it with the same version and defaults, and return transform (translation, rotation vector), status, algorithm with version, input digest and, for best-fits, RMS, iterations, estimated rest and held parameters. A run without `ok` gives `best_so_far`, never `transform`. The host opens the import handle; no path from the input is opened. Tests: AC-1 to AC-6. Constraints: CONSTITUTION §8 (no `unwrap`/`expect`/`panic`/`unsafe`), KNP-1 for all arithmetic that goes into the answer.

## Open questions

- The runner compares algorithm and version of the answer with those of the `align.run_*` command, and finds the evaluating command in a table of the frozen suite. Both are for UNC.ORS.RUN.
- `UNC.ORS.ALN` is on the branch claude/mm-unc and not yet on the base of this branch.

## Children

_Leaf: none._
