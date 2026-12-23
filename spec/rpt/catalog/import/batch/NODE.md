---
id: RPT.CATALOG.IMPORT.BATCH
title: Historical import command, duplicates and limits
level: 4
parent: RPT.CATALOG.IMPORT
kind: feature
status: leaf
phase: P1b
size: M
owners: []
claimed_by:
satisfies: [REQ-RPT.CATALOG.IMPORT-002, REQ-RPT.CATALOG.IMPORT-003, REQ-RPT.CATALOG.IMPORT-004, REQ-RPT.CATALOG.IMPORT-005]
covers: []
depends_on: [RPT.CATALOG.STORE.REG, IO.RES.CSV, IO.RES.AQDEF, IO.REG.ROOTS, IO.REG.LIMITS]
side_effect: W2
determinism: D0
cli: [fid stats import-history]
mcp: [stats_import_history]
journal: [stats.import_history@1, import.results_csv@1, import.results_aqdef@1]
updated: 2026-12-23
---

# RPT.CATALOG.IMPORT.BATCH: Historical import command, duplicates and limits

## Purpose

`stats.import_history@1` takes the result files of a folder (CSV or workbook with a column map, Q-DAS DFQ) into the open project in one go. It names files that are already in, that have changed, that are faulty and that it does not read, and it can be repeated until nothing is left (D-115).

## Scope

**In:** the command; the folder; order; duplicates and changed files against the imports of the project; checking all files before the first write; as many files as fit into one entry; the next command.

**Out:** parsing (`IO.RES.CSV`, `IO.RES.AQDEF`); QIF Statistics until `IO.RES.QIFR.STATS` is built; registering with the catalog (`RPT.CATALOG.STORE.REG`) and indexing (`RPT.CATALOG.STORE.INDEX`).

## Requirements

- **REQ-RPT.CATALOG.IMPORT.BATCH-001** `stats.import_history@1` shall be side-effect class W2 and accept the folder only as a handle of an approved import root, except from a person.
- **REQ-RPT.CATALOG.IMPORT.BATCH-002** The command shall take the files in the order of their names, with numbers in names compared as numbers, and list them in that order.
- **REQ-RPT.CATALOG.IMPORT.BATCH-003** If any file cannot be read, is malformed, has no results, has more results than one journal entry holds, or has a name that a handle cannot hold, then the command shall journal nothing and name every such file with its first offending line or its reason; characters that a handle cannot hold stand as escapes.
- **REQ-RPT.CATALOG.IMPORT.BATCH-004** Where the caller asks to leave faulty files out (`skip_faulty`), the command shall import the others as if the faulty ones were not in the folder, and list the faulty ones in the answer.
- **REQ-RPT.CATALOG.IMPORT.BATCH-005** If the content of a file is already in a stage of the project that has not been removed, or in an earlier file of the same call, then the command shall skip the file and list it as a duplicate with the file that it repeats and the stage that has it.
- **REQ-RPT.CATALOG.IMPORT.BATCH-006** If a file was imported from the same place with other content, then the command shall skip it and list it as changed.
- **REQ-RPT.CATALOG.IMPORT.BATCH-007** The command shall commit the import events of as many whole files as one journal entry holds, in one entry.
- **REQ-RPT.CATALOG.IMPORT.BATCH-008** If files are left, then the answer shall say how many and give the exact command that continues, with the project.
- **REQ-RPT.CATALOG.IMPORT.BATCH-009** The command shall read subfolders only when asked to (`recursive`), never follow a symbolic link but treat it as a faulty file, and list files of other types as ignored.
- **REQ-RPT.CATALOG.IMPORT.BATCH-010** If the folder holds more than 10 000 files, then the command shall refuse it and journal nothing.
- **REQ-RPT.CATALOG.IMPORT.BATCH-011** The results of a folder shall be linked to the same characteristics as if its files had been imported one by one in the same order.
- **REQ-RPT.CATALOG.IMPORT.BATCH-012** Where the caller gives a unit, the answer shall say for each file and in total how many results got it, and a file in which every result states its unit shall be imported as it is.
- **REQ-RPT.CATALOG.IMPORT.BATCH-013** When the folder has tables and neither a column map nor readings are given, the command shall store nothing and shall answer with one reading for each kind of headings, with the first file that has it, its rows as REQ-IO.RES.CSV.IN-011 has them, and the complete command that stores exactly that.
- **REQ-RPT.CATALOG.IMPORT.BATCH-014** If two tables with the same headings would be read in different ways, then the command shall name the second one, in the order of the names, as faulty, both when it shows the readings and when it stores by them.
- **REQ-RPT.CATALOG.IMPORT.BATCH-015** If readings are given and the tables of the folder are others than those they were made for, or a table has headings that none of them has, then the command shall fail and store nothing.
- **REQ-RPT.CATALOG.IMPORT.BATCH-016** When files are imported and faulty or changed ones are not, the journal entry shall keep the number of these, for the first 100 faulty ones the place, the SHA-256 of the content where it could be read, and the reason, and for all others a mark of the place, for changed ones also of the content, as far as the entry has room.
- **REQ-RPT.CATALOG.IMPORT.BATCH-017** The answer shall say whether the project keeps every file that this call left out, from this import or an earlier one (`faulty_kept`).

## Acceptance criteria

- **AC-1** Given a folder with `part2.csv`, `part10.csv`, a DFQ file and a text file, when `fid stats import-history --folder root:in/history --map root:in/map.json --source-software CMM --json` runs, then one entry is journaled, the files stand in the answer as `part2`, `part10`, the text file is ignored, and a data set over the project has the results in that order.
- **AC-2** When the same command runs again, then every file is a duplicate and no result is added; a copy under another name is a duplicate that names the first; a file with changed content is listed as changed and not imported.
- **AC-3** (error path) Given two malformed files and a good one, then the command fails, names both with their lines and journals nothing; with `skip_faulty` the good one is imported and both are listed.
- **AC-4** Given files that together do not fit into one entry, when the command that the answer gives is run until nothing is left, then every result is in the project exactly once, and one undo takes back one call.
- **AC-5** (error path) Given a symbolic link in the folder, then it is faulty; given a subfolder, then it is read only with `recursive`; given an agent with a raw path, then it is refused.
- **AC-6** (replay) Given the journal after AC-1, when it is read again, then the state of the project is the same.
- **AC-7** Given two tables with the same headings, one with other headings and no map, when the command runs, then nothing is journaled and the answer has two readings and the command; when that command runs, then the three files are imported.
- **AC-8** (error path) Given tables with the same headings in millimetres and in inch, with limits and with allowed deviations, also after an earlier import with other columns, when the shown readings are stored with `skip_faulty`, then only the files that were counted for them are imported; when one of the tables has changed since, then nothing is.
- **AC-9** Given 1,800 good files and 300 faulty ones that go in with several calls, then the project keeps all 300; given a folder with only faulty files that no import kept, then `faulty_kept` is false, and true when an earlier import has them.

## Design

- **Registry command:** `stats.import_history@1(folder, recursive=false, map?, builtin_map?, sheet?, reading?: [String], unit?, limit_unit?, stage?, source_software?, source_version?, skip_faulty=false) -> { dry_run, readings, imported, results, units_filled, duplicates, changed, faulty, faulty_kept, ignored, unnamed, left, next }`, W2, reads files. Characteristics that the project does not have are created.
- **Events:** the import events of the readers (`import.results_csv@1`, `import.results_aqdef@1`), one for each file.
- **Algorithm:** list → order → hash, set duplicates and changed files aside → read every other file → stop if one is faulty → prepare the events in order until the entry is full → commit.
- **Readings:** tables are grouped by their headings, and the one with the most columns says how a group is read, because allowed deviations are not read as limits. A table belongs to the group if by these columns it has the same reading, its unit included, and is recognised like the first clear one in the order of the names. `file=` of a reading is made of the marks of all tables of its group, so that no table can be added, changed or removed between showing and storing. Showing and storing decide by the same function, from the files and the shown reading alone, which tables belong to it. Where a person takes `file=` out, every table with the headings is read by the reading, and nothing is recognised or compared.
- **Errors:** `reading_of_another_file`, `reading_headings_missing`, `stats.import_faulty` with the files, `stats.import_too_many`, errors of the root policy.
- **Determinism:** D0; IDs are those of the ordinary imports.
- **Crates:** `fid-catalog` (`import::batch`: definition, order, sorting out, next command), `fid-compose` (files and events).

## Test fixtures

Written by the tests. The example of the fifty parts (`fixtures/rpt/stats/fifty_parts`) split into files.

## Build prompt

> In crate `fid-catalog`, module `import::batch`, declare `stats.import_history@1` and implement the pure part: natural order of names, sorting out duplicates and changed files, the answer and the next command. In `fid-compose` read the folder through the held folder of the file policy, read each file with the results readers of `fid-io-res`, and return their import events in one outcome. Read everything before the first event. Tests AC-1 to AC-9. CONSTITUTION §8 and C6 apply. Spec: `spec/rpt/catalog/import/batch/NODE.md`, D-115.

## Open questions

- A call that finds nothing new still leaves an entry without events in the journal: the command says that nothing changed only when it shows readings. One undo then takes back nothing.
- A file whose content is in another stage is a duplicate, also with `stage`. It goes into a second stage by an import of its own.
- The import folder itself cannot be the folder, because a folder handle names something below its root. The refusal says so.
- QIF Statistics files are ignored until their reader is built.
- **Speed, measured 2026-12-22** (release build of 0881df45, 4 cores of a shared cloud machine, each command a process of its own, one to three runs each, so good to about 20 %):

  | Results in the project | `list-dataset` | `save-dataset` | `import-history`, 4,000 more |
  |---|---|---|---|
  | none | not measured | not measured | 2.4 s |
  | 4,000 | 0.7 s | not measured | 3.2 s |
  | about 24,000 | 2.1 s | 3.2 s | 6.6 s |
  | 100,000 | 8.2 s | 19.8 s | 30.6 s |

  Any command without a project takes 0.3 s. Before a project was opened in one pass, `list-dataset` with 100,000 results took 16.3 s on the same day and machine. Commands that write did not get faster: they open the project, and read every payload once more for the table of branches, which is a quarter of `save-dataset` with 4,000 results. All of it grows with the size of the journal, about 1.9 kB for a result. More than 20,000 results stay slow until results are stored more densely.

## Children

_Leaf: none._
