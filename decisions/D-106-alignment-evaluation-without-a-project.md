---
id: D-106
title: Alignment evaluation without a project
status: proposed
raised_by: ALN and UNC.ORS.RUN
blocks: [UNC.ORS.RUN]
decide_by: 2027-01-31
updated: 2026-12-22
---

# D-106: Alignment evaluation without a project

## Question

How does one get the answer of an alignment method for data in a file, without a project and without writing anything?

## Context

[UNC.ORS.RUN](../spec/unc/ors/run/NODE.md) sends each reference case through the command bus "as a scratch (R1) evaluation" to the command that the case names, and never calls a crate directly. The cases of `ors-aln` name `align.run_321@1`, `align.run_bestfit@1` and the like. These are W2: they need elements in a project, and they write an alignment. A dry run writes nothing, but still needs the project.

The same is of use to a person who wants to check a method with their own numbers, or to compare with other software.

No leaf under [ALN](../spec/aln/NODE.md) covers it. [ALN.QA.CMP](../spec/aln/qa/cmp/NODE.md) is R1, but compares alignments that exist in a project.

## Options

| Option | For | Against |
|---|---|---|
| A. One R1 command `align.evaluate_input@1`: the method's command ID and an input document in one of the published formats | One command, one schema for the answer; the W2 commands stay as they are; the runner maps every `align.run_*` aim to it by one rule | The runner needs that rule: aim `align.run_*` with an input document goes to `align.evaluate_input@1` |
| B. The `run_*` commands also take inline data with `--dry-run` | The aim is the command that runs | A W2 command with a second kind of input that may only be used dry; ten schemas change; the class no longer says what a call does |
| C. The runner makes a scratch project per case | No new command | Slow for the large cases; a failure can come from import or project code instead of the solver |

## Recommendation

Option A, as a new leaf **ALN.QA.EVAL** next to ALN.QA.CMP. Proposed content:

**Purpose.** Evaluates one alignment method on an input document and returns the pose. Reads a document, writes nothing.

**Requirements**

- **REQ-ALN.QA.EVAL-001** When given a method and an input document, the system shall return the transform `x -> R x + t` (translation in m, rotation vector in rad), the status, and for best-fits the RMS, the estimated rest, the number of iterations and the parameters as the solver held them.
- **REQ-ALN.QA.EVAL-002** The evaluation shall use the same solver entry point, algorithm version and default parameters as the `align.run_*` command of the method, and name the algorithm in the answer.
- **REQ-ALN.QA.EVAL-003** The command shall be R1 and shall leave the project, if there is one, and the Record Journal unchanged.
- **REQ-ALN.QA.EVAL-004** If the document has an unknown `schema`, an unknown member, or data that the method cannot take, then the command shall fail with a code that names the member, and give no pose.
- **REQ-ALN.QA.EVAL-005** When a run ends without `ok`, the answer shall have the status `not_converged` and what would help, with the pose marked as the best so far.

**Acceptance criteria**

- **AC-1** Given every case of `ors-aln`, when evaluated through the bus, then the answer is within the tolerance of the case.
- **AC-2** Given the data of a case both in a project and as a document, then the poses of the `run_*` command and of the evaluation are bit-identical.
- **AC-3** Given an open project, when an evaluation runs, then its journal head is the same before and after. Without a project the command works too.
- **AC-4** Given documents with an unknown schema, an unknown member, a number that is not finite, or too few points, then each fails with its code.

**Input formats.** `ors-align-input/v1`, `ors-bestfit-input/v1`, `ors-featurefit-input/v1` and `ors-constrained-bestfit-input/v1`, as `fixtures/ors/aln/FORMATS.md` of UNC.ORS.ALN describes them.

**Files.** The command takes exactly one of `file`, a handle to an approved import root that the host opens (`fs_effect: read_root`, as `migrate.check_source@1` does), and `input`, the document itself. It opens no path from its input (CONSTITUTION §3).

**Crates.** Reader and command in `fid-align`. The faces of the best-fit formats become `fid-geo-cad` bodies. The polynomial face needs `fid-geo-nurbs`.

## What stays open

- Whether the runner may map an aim to another command. This changes REQ-UNC.ORS.RUN-001, which belongs to UNC.
- Datum-system alignment is not covered: its cases depend on an interpretation and belong to UNC.ORS.DRF.

## Decision

_Open._
