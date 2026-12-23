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
2. The features are listed with size and position, and the distances and angles between them with what was asked for, which nobody compares here. One that the program shares, and one that follows from values written into the program ([D-120](D-120-reading-what-a-run-measured.md), 3), says that it was not measured on this part; one with a number that a step was given says that no point of this part is in it. A comparison says the same of its scan, also of one that was calculated from such a scan. One without a valid value comes first and says so.
3. A characteristic that another part in the project has a value of and the run has none is named at the top, if the run has imported any value. If the source file speaks against the serial (12), the report says so at its top.
4. The report names the serial, the run, the program with its version and digest, and says that a step wrote it before the run ended: whether the run succeeded is not known then. A trial says first that the program was not released, and a run with `use_recorded_inputs` that its results may be of the recorded part.
5. In a program, `resolved` is the ID of a report and never a digest, since a digest is the report of one part. `overwrite` and `preview` must not be set, and `report.generate_report@1` takes no `head`, `stages` or `runs`. The check and the run both refuse otherwise (`not_stage_bound`).
6. These exports take the folder and the name of the file apart. The name takes `{run}` and `{serial}` like any other output (D-099, 11 and 12): `program.lift_parameters@1` puts `{run}` into it and takes `overwrite` back, since a file with a name of its own replaces none. Of an export of tables, the check before the first entry looks for the file with the metadata and for all 200 names that tables can have, since how many there are shows only when the report is written.
7. A recorded `report.apply_template@1` without `version` becomes a step with the version that it took.
8. `unc.propagate_lpu@1` and `unc.propagate_mcm@1` may be in a program. For this, the results that the commands about uncertainties and decisions find on the branch of a run are those of its stage. An ID never finds a result of another part.
9. `view.set_clip@1`, `view.set_transparency@1` and `view.set_visibility@1` stay outside: a conversion skips them. What an operator sees belongs into an operator step.

10. The export of a report comes last: after it a program may only export reports, and it is in no loop and no subroutine. The check refuses it otherwise (`report_not_last`), and with it the run. So a run that fails or is cancelled in a step before the reports leaves no file that looks finished. If the second of two exports fails, the first one is complete and true, though the run counts as failed.

11. When a batch is resumed, the part whose run was cut off or cancelled is measured again, and files of that run may be there under the names that it writes. No file that is there is renamed, replaced or removed. The new run gives all its files names of its own, `<name>-resumed-<end of the run ID>`, unless `{run}` is in the name, which no other run has. It does so if a file that the cut run wrote is still there or nobody can tell, or if one of the names is taken. The batch says for the row which files belong to the run that counts, and that what is under the first names does not (`other_names`, in every answer of `show-batch`). A row that was never cut off is refused if its name is taken, as before. `program.run@1` takes `other_names` for the same outside of a batch. A step that reads what an earlier one wrote finds it under its other name.

    An earlier build gave the files of the cut run another name instead, if the journal said that it wrote them. Three reviews found a finished file renamed, each time by another way: disks that do not tell `A` from `a`, two approved folders over one place, a link or folder that had moved. The journal says what a run wrote and not into which folder its names led then, so which file is whose cannot be proven. A second name for a good file costs less than a wrong name on a finished one.
12. Three things speak against the file of a run without stopping it, and stand in `warnings` of the answer, of `program.list_runs@1` and of `program.get_run_state@1`:
    - Its content was read before by a finished run for another serial or by one where neither has a serial (a trial counts for trials only), or imported outside of a run, as the recorded part was (`same_file`). It asks whether it is a file that all parts use, since nobody can tell a nominal from a part.
    - It is of another part (`other_part`). An AQDEF file can name the single piece (`K0014`), and that is held against the serial. `K1001` is the kind of part in many files and the piece in others [unverified: from memory of the format], as is the part column of a table. If at least half of the earlier runs of the program, for the same variant, had one name there that is no serial, it is the kind of part (of two runs, both; a single one only if nothing was told of it), and a file of another kind is told each time, also without a serial. The name is held against the serial if an earlier run of the program had its serial there, unless it was there for another serial before and so is none; else only if the project knows other names and not this one. Otherwise every run would warn, and nobody would read the one warning that matters. A name that differs only in capitals is shown. A file with values, but none of a characteristic that the project has values of, is told too, by every run, since a wrong program would else be told once and never again. What is true of many rows of a batch is told once for all of them.
    - What its import warned of or dropped (`import_warning`).

    The report says the first two at its top. `same_files`, `serial_names`, `usual_parts` and `seen_parts` are members of the run record, found when the run starts; the others are `notes` and `part_names` of its outcome.
13. A new version of `fid` can bring a new version of a calculation, and then the next part gets other values than the parts before it, of the same program. So a run notes what its steps calculated with, and compares it with the last run of the program that succeeded (a trial does not count for a run). What differs is told as `algorithm_changed`. It stands where the warnings of 12 stand, so also in the rows of a batch that is resumed with another version, and at the top of the report.
    - A step calculated with what its result names. A command can have many calculations in the registry and use one of them, so its list there counts only if it has one entry.
    - Many commands name none, above all those that compare and work on scans. Whether they still calculate the same, nobody can tell. So a run notes the digest of the sources of its `fid`. If that is another one than in the last run, the warning names the steps of which nobody can tell. The commands that calculate nothing are listed (`fid_run::recalc::NO_CALCULATION`); one that is not in the list counts as one that calculates.
    - The outcome of the run has `calculated`, as has the note before a report, and the record of the next run takes it over as `last_calculated`. A run of an older build has none; then what the events of its steps name is taken, and every other step counts as one of which nobody can tell.
    - No run is refused for it: which values are right is for whoever compares them. The project itself refuses one thing. It calculates a scan result again before a step goes on from it, and stops if the result is another one now (`scan.replay_mismatch`). A project whose recorded scans another version made can then not run the program; a new project can.
14. A run says which elements came from an input. Two equal values do not tell whether one was measured or written into the program, and the first thing that a person does with a new program is to run it on the part it was recorded from. For every element that a step made, also a scan or a mesh, the record of the run has a row in `from_inputs` for each input that reached an argument of the step: `{element, step, parameter, input, digest}`. `parameter` is the argument of the command, `input` the parameter of the program or `answer:<step_id>` for what an operator entered, `digest` that of the file or the value.
    - What reaches an argument is read from the program: over expressions, variables, loops and subroutines. A result of a step brings nothing along, since the element is followed to what it is made from. A parameter that keeps its default, and a value of a variant that is no file, were written with the program and are no input.
    - A report is made by a step, when the run has no outcome. So the host notes the rows so far with `project.record_run_inputs@1` before each such step, and all of them with the outcome.
    - An argument that only names an element, or says what it should be, makes no value of this part; the reader decides that by `parameter`.
    - A run without the member, of an older build or with more than 10,000 rows, is read as before: an equal value counts as written into the program.
15. A run can fail because it cannot write a file: the disk is full, the folder is closed, or the name is taken by a file that appeared during the run. That says nothing of the part. The run counts as failed, and a batch that is resumed measures the part again, as if its run had been cut off, with the names of 11. This changes `REQ-AUTO.RUN.BATCH-004`, by which a failed row is left alone; every other failed row still is. The names of the files are known before a run starts, also where a parameter gives them. Only a name that a step computes is not: then a file in the way shows when the step writes.
16. Two rows of a batch with one serial and different files are told (`same_serial`). Both are measured, since a part can be measured twice on purpose.
17. `program.resume_batch@1` sees the batches of the branch that its caller works on. An agent whose session ended has another branch in the next one. The refusal names the branches on which batches were started; one of them is taken into `main`, and the batch is resumed there.

## Alternatives

- Parameters that name the stage. Whoever forgets one gets a report that looks right and shows two parts.
- A report made after the run, over its branch. It could say how the run ended. It stays open: every read command that works on the branch of a run would have to be looked at (D-120).
