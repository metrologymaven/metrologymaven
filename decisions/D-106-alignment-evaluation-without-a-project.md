---
id: D-106
title: Alignment evaluation without a project
status: accepted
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

Option A, as the new leaf [ALN.QA.EVAL](../spec/aln/qa/eval/NODE.md) next to ALN.QA.CMP, which has the requirements and the acceptance criteria. The command takes a method and one of the four input formats that `fixtures/ors/aln/FORMATS.md` of UNC.ORS.ALN describes.

## What stays open

- Datum-system alignment is not covered: its cases depend on an interpretation and belong to UNC.ORS.DRF.

## Decision

Accepted on 2026-12-22 by the coordinating session: option A. Which command evaluates an aim is said by one table that is part of the frozen suite, not by the code of the runner. The answer names algorithm and version, and the runner compares them with those of the `align.run_*` command. REQ-UNC.ORS.RUN-001 changes accordingly on the side of UNC.
