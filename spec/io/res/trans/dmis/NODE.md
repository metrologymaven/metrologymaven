---
id: IO.RES.TRANS.DMIS
title: DMIS results import command
level: 4
parent: IO.RES.TRANS
kind: feature
status: leaf
built_in: [fid-io-res]
phase: P1a
size: M
owners: []
claimed_by:
satisfies: [REQ-IO.RES.TRANS-006]
covers: [PW.IMP.05]
depends_on: [IO.RES.TRANS.MODEL, IO.DMIS.OUT, IO.REG.ENV.IMPORT]
side_effect: W2
determinism: D0
cli: [fid import results-dmis]
mcp: [import_results_dmis]
journal: [import.results_dmis@1]
updated: 2026-12-22
---

# IO.RES.TRANS.DMIS: DMIS results import command

## Purpose

`import.results_dmis@1` imports the results of a DMIS output file (`.dmo`) of any CMM software as transcribed results. `IO.DMIS.OUT` reads the file into rows; this leaf links the tolerance results to characteristics by their label, asks what the numbers of sizes and distances are, and commits through the import envelope. This is the P1a path for reporting on incumbent CMM results.

## Scope

**In:**
- `import.results_dmis@1` (W2) on the import skeleton
- Row mapping: label, number, unit, limits of the tolerance in the same file and `INTOL`/`OUTOL` to `SourceRow`
- The question whether sizes are measured sizes or deviations, and refusing an answer that the file contradicts
- Linking by DMIS label to existing characteristics, or creating transcribed-only ones when `create_missing` is set

**Out:**
- DMIS lexing, parsing and output-statement reading (`IO.DMIS.OUT`, `IO.DMIS.PARSE`); program import (`IO.DMIS.PROG`)
- Results of a folder (`RPT.CATALOG.IMPORT.BATCH`)

## Requirements

- **REQ-IO.RES.TRANS.DMIS-001** The command shall take the source software from the caller and fail with `source_software_required` without it, because no header statement is known to name the producing software [unverified]; what the header statements say shall stand in the answer.
- **REQ-IO.RES.TRANS.DMIS-002** Each tolerance result with one number shall become one transcribed result through `IO.RES.TRANS.MODEL`, with outcome `NONCONFORMS` for `OUTOL` and `CONFORMS` for `INTOL`; the grammar knows no result without one of the two, so such a line is named with `form_unknown` and gives none [unverified: whether files have them].
- **REQ-IO.RES.TRANS.DMIS-003** Each result shall link to the characteristic whose ID or name is the DMIS label; if none matches and `create_missing` is false, then the import shall fail with `characteristic_not_found` as the other results imports do.
- **REQ-IO.RES.TRANS.DMIS-004** Each result shall carry the evaluation basis `RESULTS_ONLY`: the file does not say which feature a result is about.
- **REQ-IO.RES.TRANS.DMIS-005** The import shall follow the import envelope: one journal event on success, nothing on failure, `dry_run` supported.
- **REQ-IO.RES.TRANS.DMIS-006** The number of each result shall stay as written, except that a missing zero before or after the point is added, with the unit in force at its statement; the unit words of DMIS shall be written as the unit symbols of the program, and any other word unchanged.
- **REQ-IO.RES.TRANS.DMIS-007** If the file has a result for a size, a distance, an angle between directions or a coordinate and the caller does not say whether these numbers are measured values or deviations (`sizes_are`), then the import shall fail with `sizes_unclear` and show one such line with its limits and both readings in words.
- **REQ-IO.RES.TRANS.DMIS-008** What the two numbers of a tolerance are, limits of the size itself or allowed deviations from nominal, shall be one property of each kind of tolerance in a file, decided from all its results with their `INTOL` and `OUTOL`, or by the caller (`limits_are`). How far one value lies from the limits shall never take them away from a result. Results shall have their limits where number and limits are of the same sort; where they are not, no result of that kind has limits, because the file has no nominal, and the answer says so with an example (`limits_not_comparable`).
- **REQ-IO.RES.TRANS.DMIS-009** If the results of a kind fit neither sort of limits, or some fit only one and some only the other, then the import shall fail with `sizes_contradicted` and name the lines with their limits. A result does not fit limits of its own sort if it is outside them with `INTOL` or inside with `OUTOL`, by more than half of its last digit. A deviation with `INTOL` does not fit limits of the size if it is larger than their distance, and a measured size with `INTOL` does not fit allowed deviations if nothing would be left for its nominal. A diameter, radius or width must be larger than 0, and limits of the size itself are 0 or more; 0 stands for a maximum alone.
- **REQ-IO.RES.TRANS.DMIS-014** If the results of a kind fit both sorts of limits and the other kinds of the file do not show it, then the import shall fail with `limits_unclear` and ask for `limits_are`; limits around 0 shall count as allowed deviations then. As long as the caller says nothing, allowed deviations of more than a tenth of a measured size, or as large as the part, shall not be assumed.
- **REQ-IO.RES.TRANS.DMIS-015** What the caller says with `limits_are` shall hold for the kinds of tolerance that do not show it themselves, or, if all of them do, for those that it can be true for; if there is none, the import shall fail. The answer shall name for each kind how its limits were read and what shows it (`limits_read_as`).
- **REQ-IO.RES.TRANS.DMIS-010** The upper limit of a result for the width of a zone shall be the one number of its tolerance in the same file and unit, unless a material condition enlarges the zone.
- **REQ-IO.RES.TRANS.DMIS-013** If one label stands for results of different kinds, directions or preceding features, then the answer shall name the label and what it stands for (`label_repeated`).
- **REQ-IO.RES.TRANS.DMIS-012** If a `UNITS` statement is not understood, then the values after it shall have no unit, the answer shall say so, and an import with a given unit shall fail with `units_not_understood`.
- **REQ-IO.RES.TRANS.DMIS-011** The answer shall name which reading of the sizes was used, each result that was left out with its line, and the statements that were not read by their kind, number and first line.
- **REQ-IO.RES.TRANS.DMIS-017** If the first of the two numbers of a tolerance is larger than the second, then its results shall have no limits and the answer shall name how many they are and one of them (`limits_reversed`).
- **REQ-IO.RES.TRANS.DMIS-016** If the caller says that the numbers are deviations, and one in tolerance and its limits look like a measured size, because the limits are more than 20 times their distance away from 0, then the import shall fail with `sizes_unclear`, unless `limits_are` says deviations too.

## Acceptance criteria

- **AC-1** Given `fixtures/io/dmis/out/twelve_results.dmo` (12 tolerance results, 2 `OUTOL`), when `fid import results-dmis --source root:in/twelve_results.dmo --source-software CMM --sizes-are deviations --create-missing --json` runs, then 12 results are committed, 2 of them `NONCONFORMS`, in one journal entry.
- **AC-2** (error path) Given the same command without `--source-software`, then it fails with `source_software_required` and journals nothing.
- **AC-3** (error path) Given it without `--sizes-are`, then it fails with `sizes_unclear`, shows `TA(D1)` with -0.05 to 0.05 and both readings; given `actuals`, then it fails with `sizes_contradicted` and names the line of `D1`.
- **AC-4** Given a file with form and position results only, then the import needs no `sizes_are`; a result with more than one number is left out and named.
- **AC-5** Given `units_switch.dmo`, then the units read `mm` and `in`, the numbers are unchanged, and the result before `UNITS` has none.
- **AC-6** (replay) Given the journal of AC-1, when the project is read again, then the state is the same.
- **AC-7** Given an unknown statement and an unknown form of a tolerance result, then the answer names both with their lines.
- **AC-8** Given limits 9.95 to 10.05 and the measured sizes 16.0 `OUTOL` and 3.0 `OUTOL`, then both have these limits; given 4.9 `INTOL` as well, then the import is refused with its line.

## Design

- **Registry command:** `import.results_dmis@1` W2; params `source`, `source_software?`, `source_version?`, `create_missing=false`, `sizes_are?: actuals | deviations`, `limits_are?: sizes | deviations`, `unit?`, `stage?`, `dry_run=false`; result `ImportReport`.
- **Algorithm:** read → parse leniently with the built-in grammar → `read_dmis_output` → rows → check `sizes_are` → `transcribe` → link → stage → commit. A label that stands several times counts its occurrences.
- **Errors:** `source_software_required`, `sizes_unclear`, `sizes_contradicted`, `limits_unclear`, `characteristic_not_found`, envelope errors.
- **Determinism:** D0.
- **Performance budget:** 10^4 results imported in < 1 s [unverified until measured].
- **Crate:** `fid-io-res` (module `dmis`).

## Test fixtures

`fixtures/io/dmis/out/` of `IO.DMIS.OUT` and small texts in the tests. A file that a CMM has written is still missing.

## Build prompt

> In crate `fid-io-res`, add module `dmis` with `import.results_dmis@1` (W2; CLI `fid import results-dmis`, MCP `import_results_dmis`) on the `fid-io-reg` import skeleton. Parse leniently, read rows with `read_dmis_output`, map them as REQ-002 to REQ-010 say, refuse unclear and contradicted sizes with the line, and name what was left out. One journal event; nothing on failure; `dry_run`. CONSTITUTION §8: no panics, no unwrap. Tests AC-1 to AC-7.

## Open questions

- One `sizes_are` holds for the whole file. A file that has angles as values and diameters as deviations cannot be imported correctly; the answer counts the results of each kind so that it can be seen.
- An entry of the journal holds about 4,000 results, so a file with more has to be split.
- The grammar and the meaning of the numbers rest on public sources only. No file of a real CMM has been read. `[unverified]`
- The part that was measured is named by statements that the grammar does not know; the results have no part number.

## Children

_Leaf: none._
