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

1. `program.show_results@1` (R0) takes a run and gives the characteristics with value, unit and limits, and the elements with a value in the stage of the run. It reads the state at the end of the branch and changes nothing.
2. It decides nothing. The outcome of an imported result is the one that its source reported, and is called so.
3. An element that has the same value outside the run is marked `shared`, not left out: it is a nominal, or it says that nothing was measured anew.
4. Each list has at most 1,000 rows beside the full count, and a value of more than 4 KiB is left out as null.
5. The state of the run and whether it was a trial are always in the answer, since the results of a run that failed are only a part.

## Alternatives

- A flag that lets every read command work on the branch of a run. It gives more, such as reports of a run made later, but each read command has to be checked for state that it takes from the working branch. It stays open; nothing here is in its way.
- Copying the results into the working branch at the end of the run: the parts would lie over each other, which D-099 prevents.
