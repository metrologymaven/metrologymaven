---
id: D-120
title: Reading what a program run measured
status: accepted
raised_by: AUTO.RUN.PLAY.STATE build
blocks: []
decide_by: 2026-12-22
updated: 2026-12-22
---

# D-120: Reading what a program run measured

## Question

The results of a run are in a stage of its own on the branch `run/<run_id>` ([D-099](D-099-one-stage-per-program-run.md)). Every read command works on the working branch and refuses that stage. So after a run nobody could see what it measured, but in a file that the program itself exported. How does a person read it?

## Decision

1. `program.show_results@1` (R0) takes a run and gives the characteristics with value, unit and limits, and the elements with a value in the stage of the run. It reads the state at the end of the branch and changes nothing. The characteristics that the run evaluated itself with `check.*` and `gdt.*` are a list of their own, `checks`: each with the decision that a step of the run recorded, or `NOT_EVALUATED`, what has to be true for it (`holds_if`), and whether its rules are provisional.
2. It decides nothing. A decision is one that the run recorded. The outcome of an imported result is the one that its source reported, and is called so.
3. Every element says where it comes from (`origin`): a step of the run made it, the caller named it for this run, or the program shares it. `same_outside` says that something outside the run has just this value, or that everything it is fitted to or constructed from is such a value, unless the construction has a number of its own, such as the distance of an offset, which may be of this part. For an element of the run it means that the value was written into the program or follows from what it shares, so nothing was measured anew, unless the run was given just this value as an input ([D-125](D-125-the-report-of-a-program-run.md)). The other way round it proves nothing: a value written into a program that was brought in from elsewhere is in no other place, and only `program.check@1` names such steps (`recorded_data`). Neither is left out.
4. Each list has at most 500 rows beside the full count, and the values together at most 256 KiB, so that the answer fits an envelope. A feature is shown without the residual of each point, since a fit to a scan has millions; its statistics stay. A list that is cut and values that are left out are said as a warning.
5. The state of the run, the reason if it did not succeed and whether it was a trial are always in the answer, by the same rule as in `program.get_run_state@1`, since the results of a run that failed are only a part.
6. Clouds, meshes, alignments, comparisons and reports have no stage (D-099, 10) and are not listed. An answer with nothing in it says that.

## Alternatives

- A flag that lets every read command work on the branch of a run. It gives more, such as reports of a run made later, but each read command has to be checked for state that it takes from the working branch. It stays open; nothing here is in its way.
- Copying the results into the working branch at the end of the run: the parts would lie over each other, which D-099 prevents.
