---
id: D-136
title: An export may replace a file when the caller says so
status: decided
raised_by: IO.REG.ENV.EXPORT build
blocks: []
decide_by:
updated: 2026-12-23
---

# D-136: An export may replace a file when the caller says so

## Question

CORE.BUS.POL.FS-005 refused every export to a file that exists. The report exports went past that refusal when `overwrite` was given; the exports of 3MF, QIF, STEP, AQDEF and PiWeb offered `overwrite` and refused it all the same. Writing a result again under the same name was not possible.

## Decision

Every command that writes a file to an export folder has `overwrite`, false by default, and it works.

- Without it, a file that exists is refused with `would_overwrite`, and the refusal names `--overwrite`.
- With it, an ordinary file in an approved folder for exports is replaced in one step: the new file is complete before the old one goes. It keeps the rights of the old file.
- A link, a folder, a read-only file and any file in the folder of a project are refused in both cases. So is a file outside the approved folders, which a person can name by its path. The extensions of the command and the ban on raw paths hold as before.
- This holds for people, scripts and agents alike. Nothing asks a person.
- The journal entry names the replaced file with its digest and size, so that one can see later what was there. A file that changes after this was noted is not replaced.
- Whether the target can be written is asked before anything is computed, and again when the file is written. The one exception is the name that PiWeb wants, which comes from the results: it is asked as soon as they are read.

## What this costs

An agent that may export to a folder may replace files in it that somebody else put there, if they have an extension that the command writes. The journal then says what the file was, but its content is gone. Whoever does not want that approves a folder of its own for exports, or makes the files read-only. The old file is read once more for its digest, and a file that the program may not read cannot be replaced.

## Not chosen

- **No overwrite at all:** the caller deletes the file first, by other means and without a record.
- **Only for people:** the report exports would have to change as well. It can still be decided later; `overwrite` would then be refused for agents in one place.
