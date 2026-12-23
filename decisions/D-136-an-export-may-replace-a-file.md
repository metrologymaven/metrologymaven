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

- Without it, a file that exists is refused with `would_overwrite`, and the refusal names the parameter.
- With it, an ordinary file is replaced in one step: the new file is complete before the old one goes.
- A link, a folder and a read-only file are refused in both cases. The export folder, the extensions of the command and the ban on raw paths hold as before.
- This holds for people, scripts and agents alike, as it did for reports. The journal entry records `overwrite` and the digest of what was written, not what was there before.

## What this costs

An agent that may export to a folder may replace files in it that somebody else put there, if they have an extension that the command writes. Whoever does not want that approves a folder of its own for exports, or makes the files read-only.

## Not chosen

- **No overwrite at all:** the caller deletes the file first, by other means and without a record.
- **Only for people:** the report exports would have to change as well. It can still be decided later; `overwrite` would then be refused for agents in one place.
