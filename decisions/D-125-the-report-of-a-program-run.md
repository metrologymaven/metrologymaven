---
id: D-125
title: The report of a program run
status: accepted
raised_by: AUTO.RUN.EXEC build
blocks: []
decide_by: 2026-12-22
updated: 2026-12-22
---

# D-125: The report of a program run

## Question

A program is made so that every part gets its report. `report.generate_report@1` and the four exports collect over the whole project, so a run of the second part would write a report that shows the recorded part too. How does the last step of a program write the report of its own part?

## Decision

1. On the branch of a run, a report shows the run alone: the results in the stage of the run ([D-099](D-099-one-stage-per-program-run.md)), the comparisons that a step of the run made, and the features in its stage. Nobody chooses this, and no parameter turns it off. On every other branch nothing changes.
2. The features are listed with size and position, and with what was asked for, uncompared, the distances and angles between them that were not measured on this part or have no valid value. A distance or an angle that was measured on this part is among the values, with its limits and its deviation, as in any other report, and is not listed twice. What else the run has and the report does not show is named; nothing of another part is. One that the program shares, and one that follows from values written into the program ([D-120](D-120-reading-what-a-run-measured.md), 3), says that it was not measured on this part. If the run was given values or files as inputs, the second one says only that its values are also outside the run, written into the program or given to the run: both look the same there, and an input can be of this part; one with a number that a step was given says that no point of this part is in it. A comparison says the same of its scan, also of one that was calculated from such a scan. One without a valid value comes first and says so.
3. A characteristic that another part in the project has a value of and the run has none is named at the top, if the run has imported any value. The name of the part in the source file is said to be another one if it is not the serial.
4. The report names the serial, the run, the program with its version and digest, and says that a step wrote it before the run ended: whether the run succeeded is not known then. A trial says first that the program was not released, and a run with `use_recorded_inputs` that its results may be of the recorded part.
5. In a program, `resolved` is the ID of a report and never a digest, since a digest is the report of one part. `overwrite` and `preview` must not be set, and `report.generate_report@1` takes no `head`, `stages` or `runs`. The check and the run both refuse otherwise (`not_stage_bound`).
6. These exports take the folder and the name of the file apart. The name takes `{run}` and `{serial}` like any other output (D-099, 11 and 12): `program.lift_parameters@1` puts `{run}` into it and takes `overwrite` back, since a file with a name of its own replaces none. Of an export of tables, the check before the first entry looks for the file with the metadata and for all 200 names that tables can have, since how many there are shows only when the report is written.
7. A recorded `report.apply_template@1` without `version` becomes a step with the version that it took.
8. `unc.propagate_lpu@1` and `unc.propagate_mcm@1` may be in a program. For this, the results that the commands about uncertainties and decisions find on the branch of a run are those of its stage. An ID never finds a result of another part.
9. `view.set_clip@1`, `view.set_transparency@1` and `view.set_visibility@1` stay outside: a conversion skips them. What an operator sees belongs into an operator step.
10. The export of a report comes last: after it a program may only export reports, and it is in no loop and no subroutine. The check refuses it otherwise (`report_not_last`), and with it the run. So a run that fails or is cancelled in a step before the reports leaves no file that looks finished. If the second of two exports fails, the first one is complete and true, though the run counts as failed.

### The inputs of a run (2026-12-23)

The record of a run does not say which element a given value went into. So the report compares values: what has just the value of something outside the run is taken for a value of the program. A run on the recorded part itself, with the same coordinates as inputs, gives the same values as the recording. Its distances then stand under the features with the remark of item 2 and not among the values with their limits.

Decided: the run notes for each step which element got a value from an input and which input it was. A report takes the measured values from this note, with their limits. The comparison of values stays for the runs without the note, with the careful remark. Until the note is built, the case above is open. An answer that an operator gives in a step is no input of the run, so the remark does not mention it either.

## Alternatives

- Parameters that name the stage. Whoever forgets one gets a report that looks right and shows two parts.
- A report made after the run, over its branch. It could say how the run ended. It stays open: every read command that works on the branch of a run would have to be looked at (D-120).
