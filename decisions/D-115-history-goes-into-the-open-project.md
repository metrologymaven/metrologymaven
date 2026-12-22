---
id: D-115
title: Taking over years of result files
status: accepted
raised_by: RPT.CATALOG.IMPORT.BATCH
blocks: []
decide_by: 2026-12-31
updated: 2026-12-22
interpretation: provisional
---

# D-115: Taking over years of result files

**Status: ACCEPTED 2026-12-22** (coordinating session, under D-052).

## Question

RPT.CATALOG.IMPORT.BATCH wanted up to 10 000 000 records in one journaled event, in a project of its own that the command creates, and registered with the catalog by the same command. Measured with the program: a stored result takes about 1.9 kB and an entry of the journal holds 8 MiB, so about 4,400 results fit into one entry. A handler writes one entry, into the open project, and not into the catalog of the user, which is another store.

## Decision

1. **The open project takes the results**, as ordinary import events. Statistics, the catalog, exports and undo work on them as on any import. A user who wants the history apart makes a project for it. The mapping of RPT.CATALOG.IMPORT.MAP into parts and runs is not used by the command.
2. **A folder.** A single file has the ordinary imports. A list of files is not offered: the file policy checks one path for each parameter. Subfolders only when asked for. A symbolic link is never followed and counts as a faulty file. Files of other types are listed as ignored.
3. **The order is by name**, with numbers in names compared as numbers (`part2` before `part10`), and stands in the answer. It is the order of the rows for the statistics (D-104).
4. **Everything is read before anything is written.** All faulty files are named at once and nothing is written, unless the caller asks to leave faulty files out. They are then listed in the answer.
5. **As many whole files as fit go into one entry.** The answer says how many are left and ends with the exact next command. A file that is in is skipped by its content, so the command can be repeated, also after an interruption. One undo takes back one call.
6. **Same content, other name** is a duplicate and is named with the file it repeats. **Same place, other content** is a changed file. It is named and not taken: its old results are in the project, and both together would count parts twice.
7. **Registering with the catalog stays its own command.**

## Consequences

- REQ-RPT.CATALOG.IMPORT-001, -003 and -005 change.
- A single file with more results than one entry holds is faulty for this command and refused by the ordinary imports, with the number of results and how many fit. A denser store of results can lift that limit and gets a leaf of its own.
