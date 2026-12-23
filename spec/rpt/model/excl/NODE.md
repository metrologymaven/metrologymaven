---
id: RPT.MODEL.EXCL
title: Results left out of the reports by choice
level: 3
parent: RPT.MODEL
kind: feature
status: leaf
phase: P1a
size: M
owners: []
claimed_by:
satisfies: [REQ-RPT.MODEL-016]
covers: []
depends_on: [RPT.MODEL.BIND, CORE.JRN, CORE.PRJ.CONT, GDT.CHAR.RECORD]
side_effect: [W2, W2, R0]
determinism: D0
cli: [fid report exclude-result, fid report include-result, fid report list-excluded-results]
mcp: [report_exclude_result, report_include_result, report_list_excluded_results]
journal: [report.exclude_result@1, report.include_result@1]
updated: 2026-12-23
---

# RPT.MODEL.EXCL: Results left out of the reports by choice

## Purpose

Somebody who makes a report has reasons to leave a result out: a reading taken with the part badly clamped, a characteristic that the customer did not ask for, a point of a comparison on a burr. Without a command for it they delete the result, or edit the file before the import, and nobody sees it. This leaf lets a caller take results out of the reports of a project and put them back, and makes every report say so. The result itself does not change.

## Scope

**In:**
- `report.exclude_result@1`, `report.include_result@1`, `report.list_excluded_results@1`
- What every report says of the results that are left out

**Out:**
- Leaving a record out of a data set for statistics (`RPT.STATS.DSET.EXCL`)
- Rows and files that an import left out (`IO.RES.CSV.IN`, `RPT.CATALOG.IMPORT.BATCH`)
- What the exports for exchange write, such as `export.results_csv@1`: every result. Only their answer changes (REQ-016)

## Requirements

- **REQ-RPT.MODEL.EXCL-001** When `report.exclude_result@1` runs, the system shall leave the named results out of every later report of the project, in every stage and format, as one journaled W2 command, and not change the results.
- **REQ-RPT.MODEL.EXCL-002** A result shall be named by its ID or by the name that the project shows for it.
- **REQ-RPT.MODEL.EXCL-003** If a name fits no result or several, an ID is not that of a result, a result is left out already, or more than 1,000 results are named, then the command shall journal nothing and name what does not fit; for a name that fits several it gives the number of all and, for the first ten, the ID with what tells them apart: value, part, stage and time.
- **REQ-RPT.MODEL.EXCL-004** The reason shall be optional untrusted text of at most 500 characters; where it is missing or blank, the answers and the reports say "no reason given".
- **REQ-RPT.MODEL.EXCL-005** When `report.include_result@1` runs, the system shall put the named results back into the later reports as one journaled W2 command; if one of them is not left out, it shall journal nothing and name it.
- **REQ-RPT.MODEL.EXCL-006** Both commands shall be open to a person, a script and an agent alike, and the entry, the answers and the reports shall name the true actor (D-072).
- **REQ-RPT.MODEL.EXCL-007** `report.list_excluded_results@1` shall list, in the order in which they were left out, each result with its ID, kind, name, outcome, reason, actor and time, and whether it is gone from the project.
- **REQ-RPT.MODEL.EXCL-008** While results are left out, the first page of every report shall say how many of the project they are and how many of these are outside their limits, or cannot be compared with limits.
- **REQ-RPT.MODEL.EXCL-009** Every such report shall end with a table of these results: name, value, limits, outcome, reason, actor and time.
- **REQ-RPT.MODEL.EXCL-010** No template, layout, block or option of a report shall take away or replace what REQ-008 and REQ-009 demand.
- **REQ-RPT.MODEL.EXCL-011** A result that is left out shall count in no sentence, number, chart or statement of a report about results that are inside, outside, passed or failed, but for that of REQ-008.
- **REQ-RPT.MODEL.EXCL-012** If every result of the project is left out, then the report shall be made all the same and say so on its first page.
- **REQ-RPT.MODEL.EXCL-013** If a result that is left out is gone from the project, then the report shall not count it; when it comes back, by redo or by an import that gives it the same ID, it is left out again.
- **REQ-RPT.MODEL.EXCL-014** A place of a scan comparison shall be a result with an ID of its own, and leaving it out shall not change the numbers by which the report names the others.
- **REQ-RPT.MODEL.EXCL-015** When a stored report is exported again, it shall show what it showed when it was made.
- **REQ-RPT.MODEL.EXCL-016** When an export for exchange with another program writes results that are left out of the reports, its answer shall say how many, and the file shall be the same as without the exclusion.

## Acceptance criteria

- **AC-1** Given a project with five results of which one is above its upper limit, when `fid report exclude-result --results <that id> --results <another> --reason "clamped badly" --json` runs and reports are made as PDF, HTML, CSV and XLSX, then none has the two among its results, the first page says that 2 results of this project are not in this report and that 1 of them is outside its limits, and the last table has both with the reason, the actor and the time.
- **AC-2** Given AC-1, then the report says that the three others are inside their limits, and says nowhere that all results are.
- **AC-3** Given AC-1, when `fid report include-result --results <that id>` runs, then the next report has the result again and names one that is left out; after `fid journal undo` it names two.
- **AC-4** (error path) Given a name that three results have, an unknown ID, the ID of a scan, a result that is left out already and one that is not, when they are given to the two commands, each together with a good one, then nothing is journaled and the answer names the bad one.
- **AC-5** Given a template that has only a title, or one with positions for all blocks, then AC-1 holds for its report too.
- **AC-6** Given all results left out, then the report is made in every format and its first page says so.
- **AC-7** Given a scan comparison with places 1 to 6, when place 3 is left out by its ID, then the report has the places 1, 2, 4, 5 and 6 under these numbers, and place 3 in the last table with its distance.
- **AC-8** Given an agent that leaves a result out without a reason, then the report says "no reason given" and names the agent, and no sentence says or suggests that a person did it.
- **AC-9** Given a result that is left out and whose import is undone, then the list has it as gone and the report does not count it; after redo it is left out again.
- **AC-10** (replay) Given the journal of AC-1 and AC-3, when it is replayed, then the state is the same and the reports are `IDENTICAL`.
- **AC-11** Given a report that was stored before AC-1, when it is exported with `--resolved` after it, then it is the same file as before.
- **AC-12** Given AC-1, when `fid export results-csv` runs, then the file has all five results and is the same as before AC-1, and the answer says that it contains 2 results that are left out of the reports.

## Design

- **Registry commands:**
  - `report.exclude_result@1(results: [text], reason?: UntrustedText) -> { excluded: [Excluded], total }`, W2.
  - `report.include_result@1(results: [text]) -> { included: [{id, name}], total }`, W2.
  - `report.list_excluded_results@1() -> { results: [Excluded] }`, R0.
  - `Excluded = { id, kind, name, outcome, reason, by, at, gone }`; `kind` is `imported_result` or `comparison_place`, and further kinds come with the commands that make them; `reason` is null where none was given; `outcome` is the text that the report shows, and null where the result is gone.
- **Events:** the command ID with the IDs in the order of the call, and the reason. The actor and the time are those of the entry. A program that does not know the events must refuse the project or open it without damage; which of the two the last shared version does is to be tried and written here before the leaf is built.
- **Algorithm:** fold the events into a map from ID to (reason, entry). The host asks this map for each result while it collects what a report shows; a result in it goes with its name, value, limits and outcome into the list of what is left out instead. The sentence and the table are made beside the ones about the source files, after the template is applied.
- **Names:** as `project.list_elements@1` shows them, compared after Unicode normalisation and without outer blanks. An argument that is a UUID is an ID and nothing else.
- **Wording, first page:** "2 results of this project are not in this report, 1 of them outside its limits." With results that cannot be compared: "..., 1 of them outside its limits and 1 not compared with limits." With all: "All 5 results of this project are left out of this report, ...". Heading of the table: "Left out of this report". In the answer of an export: "contains 3 results that are left out of the reports" (`results_left_out_of_reports`).
- **Errors:** `report.result_unknown`, `report.result_ambiguous`, `report.already_excluded`, `report.not_excluded`, `report.too_many_results`, `report.reason_too_long`.
- **Determinism:** D0; no arithmetic.
- **Crate:** `fid-report` (commands, events, state), `fid-compose` (handlers, reports).

## Test fixtures

- None of its own: the tests make their projects with the commands of the program.

## Build prompt

> In crate `fid-report`, module `excl`, declare `report.exclude_result@1`, `report.include_result@1` (W2) and `report.list_excluded_results@1` (R0) and implement the pure part: check the arguments, build the event, fold events into `Excluded` by ID. In `fid-compose`, module `reporting::excluded`, resolve names and IDs against the results of the project, serve the three commands, and take the results in the map out of the data of every report; add the sentence of the first page and the last table of REQ-008 and REQ-009 where no template can take them away. The reason is untrusted text (C6). CONSTITUTION §8: no panics, no unwrap, bounded inputs. Do not declare `human_only`. The exports of results (`export.results_csv@1`, QIF, DFQ, and those that come later) take the number from the same map for their answer. Tests AC-1 to AC-12, each format. Spec: `spec/rpt/model/excl/NODE.md`.

## Open questions

- Statistics keep an excluded result, because leaving a value out of a capability needs a decision of its own with a reason (`RPT.STATS.DSET.EXCL`). A chart in a report over such a data set therefore still has it; REQ-011 needs either a refusal or a sentence there when charts can be placed in reports.

## Children

_Leaf: none._
