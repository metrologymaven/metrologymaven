---
id: IO.RES.TRANS.USE
title: Tables of results in the project
level: 4
parent: IO.RES.TRANS
kind: task
status: leaf
phase: P1b
size: M
owners: []
claimed_by:
satisfies: [REQ-IO.RES.TRANS-001, REQ-IO.RES.TRANS-002, REQ-IO.RES.TRANS-005]
covers: []
depends_on: [IO.RES.TRANS.TABLE, IO.RES.TRANS.VIEW, IO.REG.ENV.IMPORT, CORE.PRJ.TREE]
side_effect: W2
determinism: D0
updated: 2026-12-22
---

# IO.RES.TRANS.USE: Tables of results in the project

## Purpose

The imports of results put one table for each file into the project (`IO.RES.TRANS.TABLE`), and everything that reads results finds each one in it: statistics with their exclusions, decisions, the results catalog, exports and reports. For a user nothing changes but the time that commands take.

## Scope

**In:**
- The import event of a results file: its record and its table, two elements instead of one for each result
- One way to go through the results of a project, and one to find a result by its ID, used by all readers
- Moving the readers in the composition: statistics, exclusions, decisions, export, results catalog
- What happens with projects that were made before

**Out:**
- The table itself (`IO.RES.TRANS.TABLE`); parsing files; what the readers compute
- Imported QIF documents and their characteristics, which stay as they are

## Requirements

- **REQ-IO.RES.TRANS.USE-001** When a file of results is imported, the project shall get one element for its transcription record and one for the table of its results, in one event of the journal.
- **REQ-IO.RES.TRANS.USE-002** Each result shall keep the ID that it has today, and every command that takes or shows the ID of a result shall go on doing so.
- **REQ-IO.RES.TRANS.USE-003** An exclusion, a decision, an entry of the results catalog and a reference in a report shall name a result by its ID alone, never by its row, so that it does not depend on the way results are stored.
- **REQ-IO.RES.TRANS.USE-004** When an import is undone, all results of its file shall be gone from statistics, decisions, exports and the catalog, and be there again after a redo; a single result cannot be undone.
- **REQ-IO.RES.TRANS.USE-005** If an exclusion or decision names a result whose import was undone, then the answer shall name it as it does today.
- **REQ-IO.RES.TRANS.USE-006** If one byte of a stored table is changed, the table is missing, or another table stands in its place, then the project shall not open, as today.
- **REQ-IO.RES.TRANS.USE-007** If a project has results that are stored one by one, then opening it shall fail with a message that says that a development version made it and that its files have to be imported again.
- **REQ-IO.RES.TRANS.USE-008** The answers of every command shall be the same as before for the same files, but for the number of elements and the digests of the elements and journal entries.
- **REQ-IO.RES.TRANS.USE-010** If a caller asks to delete a single result (D-114), then the command shall refuse with `result_not_deletable` and say that a result is what its file states, that it can be excluded from a data set with a reason, and that the import of the whole file can be undone.
- **REQ-IO.RES.TRANS.USE-011** While a call of `import-history` runs longer than two seconds, it shall show how many of the files it has read, and when it is cancelled it shall stop before the next file and leave the journal as it was.
- **REQ-IO.RES.TRANS.USE-009** With 100 000 results in a project (202 files of about 500), the release program shall on the machine of the measurement of 2026-12-22 need at most the time and space of the table in the Design.

## Acceptance criteria

- **AC-1** Given the answers of the statistics, decisions, exports and the catalog for the example of the fifty parts and for the fixtures of the imports, recorded with the version before, when the same commands run on tables, then the answers are the same but for what REQ-008 names.
- **AC-2** Given a data set with excluded results, when the import of their file is undone and the file imported again, then the exclusions hold for the same IDs.
- **AC-3** Given two imported files, when the second is undone, then no reader has its results; after the redo all have them, with the same IDs.
- **AC-4** (error path) Given a project with a table, when one byte of its payload is changed, its payload is removed, or another well-stored payload is put in its place, then the project does not open; each of the three tests fails if the check behind it is taken out.
- **AC-5** (error path) Given a project of the version before with results, then opening it fails with the message of REQ-007 and changes nothing.
- **AC-6** Given 100 000 results, then `tools/` has a script that measures REQ-009, and its numbers with date and machine stand in this node.
- **AC-8** Given the source code of the workspace, then a test fails if any file but the refusal of REQ-007 names the element type of a single result; it is shown to fail with such a line added.
- **AC-9** (error path) Given a table of results, when one of its results is to be deleted, then the command fails with the message of REQ-010 and the journal is unchanged.
- **AC-10** Given a folder whose import takes longer than two seconds, then progress is reported; when it is cancelled between two files, then the journal has no new entry and the same command can run again.
- **AC-7** (replay) Given the journal of AC-1, when it is read again, then the state is the same.

## Design

- **Registry commands:** none new. The imports keep their names and major versions, because nothing is released; their event has two entities instead of one for each result.
- **How a result is found by its ID:** the readers go through the tables in the order of the imports. A lookup by ID builds an index from ID to table and row at the first question of a command and keeps it for that command only. Nothing of it is stored.
- **What refers to one result today, and stays:** the excluded records of a data set (`record` in its definition), the record named by a decision with the digest of the result, `record_id` in the catalog and in the entries of `compute-dataset`, and the IDs in answers. All of them are the ID of the result, and the digest is that of its canonical bytes, which `IO.RES.TRANS.TABLE` gives back.
- **What changes for a reader of the project:** a result is no element of the tree any more. `list-elements` shows the table with the name of its file and the number of results.
- **Undo** works on entries of the journal and needs no change.
- **Goals with 100 000 results** (today: measured on 2026-12-22; the goals are `[unverified]`):

  | | Today | Goal |
  |---|---|---|
  | `list-dataset`, which is mostly the opening | 8.2 s | 1.0 s |
  | `save-dataset` | 19.8 s | 3 s |
  | `import-history`, 4,000 more | 30.6 s | 3 s |
  | `import-history`, all 100,000 in an empty project | about 25 calls | 2 calls, 15 s together |
  | Disk | 196 MB | 10 MB |
  | First `query-results` after the import (no goal) | 29.9 s, and 6.2 s for the next one | to be measured |

- **Errors:** `results_stored_one_by_one` (REQ-007), those of the table.
- **Determinism:** D0.
- **Crate:** `fid-compose` (module `interop::results`), with the readers in `statistics`, `decisions`, `interop` and `inspection`; `fid-catalog` reads the event through `IO.RES.TRANS.TABLE`.

## Test fixtures

The fixtures of the imports and the fifty parts (`fixtures/rpt/stats/fifty_parts`); recorded answers of the version before under `fixtures/io/res/trans/use/`; a project of the version before, as small as possible.

## Build prompt

> In crate `fid-compose`, let the three imports of results store a transcription record and one `transcribed-table@1`, and add module `interop::results`: go through all results of the live stages, and find one by its ID. First record the answers of the present version (AC-1). Then move the readers one after the other (statistics, decisions, export, catalog) with the recorded answers as tests. Refuse projects with results stored one by one. Measure REQ-009 at the end and write the numbers here, whatever they are. CONSTITUTION §8 applies. Tests AC-1 to AC-7.

## Open questions

- Agreed on 2026-12-22: old projects are refused (REQ-007), a result is no element of the tree any more, and this leaf is built when the branches with further readers of single results (first article forms, `gdt.list_results@1`, the results list of the window, programs that name results) are on the base.
- Answers that list every value of a data set (`compute-dataset`) stay as large as they are. They are not part of these goals.
- The results catalog keeps one row and one document for each result in its own database. It is filled when a query runs, so the first query after an import takes the time in the table above.
- The number of results that one call of `import-history` takes would rise from about 4 400 to about 100 000. REQ-011 is for that.

## Children

_Leaf: none._
