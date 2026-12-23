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

Somebody who makes a report has reasons to leave a result out: a reading taken with the part badly clamped, a characteristic that the customer did not ask for. Without a command for it they delete the result, or edit the file before the import, and nobody sees it. This leaf lets a caller take results out of the reports of a project and put them back, and makes every report say so. The result itself does not change.

## Scope

**In:**
- `report.exclude_result@1`, `report.include_result@1`, `report.list_excluded_results@1`
- What every report says of the results that are left out
- Imported results

**Out:**
- Places of a scan comparison: they have no ID in this version (Open questions)
- Leaving a record out of a data set for statistics (`RPT.STATS.DSET.EXCL`)
- Rows and files that an import left out (`IO.RES.CSV.IN`, `RPT.CATALOG.IMPORT.BATCH`)
- What the exports for exchange write, such as `export.results_csv@1`: every result. Only their answer changes (REQ-020)

## Requirements

- **REQ-RPT.MODEL.EXCL-001** When `report.exclude_result@1` runs, the system shall leave the named results out of every report of the project that is made later, in every stage and format, as one journaled W2 command, and not change the results.
- **REQ-RPT.MODEL.EXCL-002** A result shall be named by its ID, which is the element ID that `project.list_elements@1` gives, or by the name that the same command shows for it.
- **REQ-RPT.MODEL.EXCL-003** If a name fits no result, an ID is not that of an imported result, a result that is to be left out is left out already, or either command names more than 1,000 results or one that the project does not know and that is not left out, then the command shall journal nothing and name each argument that does not fit.
- **REQ-RPT.MODEL.EXCL-004** If a name fits several results, then the command shall journal nothing and give their number and, for the first ten, the ID with what tells them apart: value, part, stage and time.
- **REQ-RPT.MODEL.EXCL-005** The reason shall be optional untrusted text of at most 500 characters without control characters or characters that change the direction of writing; where it is missing or blank, the answers and the reports say "no reason given".
- **REQ-RPT.MODEL.EXCL-006** When `report.include_result@1` runs, the system shall put the named results, also those that are gone, back into the reports that are made later, as one journaled W2 command.
- **REQ-RPT.MODEL.EXCL-007** If a result that `report.include_result@1` names is not left out, then the command shall journal nothing and name it.
- **REQ-RPT.MODEL.EXCL-008** Both commands shall be open to a person, a script and an agent alike, and the entry, the answers and the reports shall name the true actor (D-072).
- **REQ-RPT.MODEL.EXCL-009** `report.list_excluded_results@1` shall list, in the order in which they were left out and in pages of at most 1,000, each result with its ID, kind, name, outcome, reason, actor and time, and whether it is gone.
- **REQ-RPT.MODEL.EXCL-010** While results are left out that are not gone, every report shall say before its results how many results of the project these are, how many of them are outside their limits and how many cannot be compared with limits.
- **REQ-RPT.MODEL.EXCL-011** Every such report shall have behind its results a table of them: name, stage where the project has several, value, limits, outcome, reason, actor and time.
- **REQ-RPT.MODEL.EXCL-012** What REQ-010 and REQ-011 demand shall stand in a report whatever its template, layout, blocks and options are, and in the report of one run for the whole project.
- **REQ-RPT.MODEL.EXCL-013** A result that is left out shall count in no other sentence, number, table or warning of a report.
- **REQ-RPT.MODEL.EXCL-014** While results are left out, no sentence of a report shall say "all", "only" or "none" of the results, parts or files of the project or of a run, or that there are none, on the ground of those that remain.
- **REQ-RPT.MODEL.EXCL-015** If every result of the project, or of the run that a report is about, is left out, then the report shall be made all the same and say so before anything else about results.
- **REQ-RPT.MODEL.EXCL-016** If a block is bound to a result that is left out, then the report shall show "left out of this report" in place of its value, and generation shall not fail with `report.unjournaled_record`.
- **REQ-RPT.MODEL.EXCL-017** Leaving a result out shall not change the names and numbers by which a report tells the others apart.
- **REQ-RPT.MODEL.EXCL-018** If a result that is left out has no value in a stage that is still there, or its ID now stands for another result, then the system shall list it as gone, not count it, and leave no other result out in its place.
- **REQ-RPT.MODEL.EXCL-019** When a stored report is exported again, it shall show what it showed when it was made.
- **REQ-RPT.MODEL.EXCL-020** When an export for exchange with another program is made from the imported results of the project, its answer shall say how many of the results that it writes are left out of the reports, and the file shall be the same as without the exclusion.

## Acceptance criteria

- **AC-1** Given a project with five results of which one is above its upper limit and one has no limits, when `fid report exclude-result --results <ID of the first> --results <name of the second> --reason "clamped badly" --json` runs and reports are made as PDF, HTML, CSV and XLSX, then none has the two among its results; each says that 2 results of this project are not in this report, 1 of them outside its limits and 1 not compared with limits; and each has both in the table behind the results with the reason, the actor and the time.
- **AC-2** Given AC-1 and the three others inside their limits, then the report says that 3 values in this report are inside, and no sentence says how many there are with "all", "only" or "none", for results, parts and files; the same with one left, and with values without limits, with contradicting limits, with an unknown unit and with a status other than OK.
- **AC-3** Given AC-1, when `fid report include-result --results <ID of the first>` runs, then the next report has the result again and names one that is left out; after `fid journal undo` it names two.
- **AC-4** (error path) Given an unknown name or ID, the ID of a scan, a result that is left out already and one that is not, 1,001 results, a reason of 501 characters or with a control character, when each is given to each command that it does not fit, together with a good result, then nothing is journaled and the answer names what does not fit; the same result twice in one call counts once.
- **AC-5** (error path) Given a name that twelve results in two stages have, then the answer says 12 and shows ten of them, each with ID, value, part, stage and time.
- **AC-6** Given a template that has only a title, one with positions for all blocks, one with a table over two stages of which one has the value left out, and the report of one run, then AC-1 holds for each, and the place of the value says "left out of this report"; given a run whose only value of a characteristic is left out while another part has one, then the report of the run does not say that the run has none.
- **AC-7** Given all results left out, then the report is made in every format, says so first, and does not say that nothing was imported or that the project has no results; given a run whose results are all left out in a project with others, then its report does not say that the run has no results.
- **AC-8** Given an agent, a script and a person who each leave a result out without a reason, then the list and the report say "no reason given" and name each as what it is, and no sentence suggests that a person did what another one did.
- **AC-9** Given a result that is left out in a stage that is then removed, then the list has it as gone and the report does not count it; after undo of the removal it is left out again; while it is gone, `report.include_result@1` takes it off the list by its ID.
- **AC-10** Given an import and an exclusion that are both undone, when one step is redone, then the result is in the report, and after the second one it is left out.
- **AC-11** Given the event of an exclusion and a result under the same element ID whose own `id` is another one, when the events are folded over that state, then the exclusion is listed as gone and nothing is left out.
- **AC-12** Given three values of one characteristic, when the first is left out, then the two others have the names and numbers that they had before.
- **AC-13** (replay) Given the journal of AC-1 and AC-3, when it is replayed, then the state is the same and the reports are `IDENTICAL`; given two branches, an exclusion on one is not in the reports of the other before it is promoted.
- **AC-14** Given a report that was stored before AC-1, when it is exported with `--resolved` after it, then it is the same file as before.
- **AC-15** Given AC-1, when `fid export results-csv` and the export as DFQ run, then the files are the same as before AC-1 and the answers say how many of the results in them are left out of the reports.
- **AC-16** Given 1,001 results that were left out with two calls, then the list gives them in the order of the calls, 1,000 and `next`, and with `after` the last one, each with ID, kind, name, stages, outcome, reason, actor and time.

## Design

- **Registry commands:**
  - `report.exclude_result@1(results: [text], reason?: UntrustedText) -> { excluded: [Excluded], total }`, W2.
  - `report.include_result@1(results: [text]) -> { included: [{id, name}], total }`, W2.
  - `report.list_excluded_results@1(after?: id) -> { results: [Excluded], total, next? }`, R0.
  - `Excluded = { id, kind, name, stages, outcome, reason, by, at, gone }`; `kind` is `imported_result`, and further kinds come with the results that have IDs of their own; `reason` is null where none was given; `outcome` is the text that the report shows, and null where the result is gone; `name` is the one at the time of the exclusion where the result is gone.
- **Events:** the command ID. For each result, in the order of the call: the element ID, the `id` in the result itself (made of file, characteristic, part and occurrence) and the name; then the reason. Both IDs have to match, because the element ID counts the rows of a file. By the commands an ID cannot come to stand for another row while the exclusion stands; the rule guards a merged or a damaged state. Actor and time are those of the entry. The events are among the operations that the host keeps of a project.
- **Corrected files:** a file with other content gives new IDs, so its results are in the reports, and the old ones stay left out as long as their import stands. The answer of the import does not speak of it.
- **Undo:** steps are undone from the last one back, so an import cannot be undone while a later exclusion stands.
- **Actor:** a command line and a script look the same to the program, so both are named "ACCOUNT, by command line or script"; an assistant is "the assistant NAME, for ACCOUNT".
- **Older programs:** a version that does not know the events opens the project and passes over them without a word (by reading of `Folded::add`; to be tried with the last shared version before the leaf is built). Its reports then show these results. The release notes say so.
- **Algorithm:** fold the events into a map from element ID to (own ID, name, reason, entry). The host collects the results as before, gives them their names and numbers, and only then moves those in the map to the list of what is left out. The characteristics that a run did not measure are found before that: a value of the run that is left out counts as measured, and one of another stage that is left out does not count. Sentence and table are made beside those about the source files, after the template is applied.
- **Place in a report:** the sentence stands first among the facts above the results; the table stands behind the source files and before "About this report". CSV and XLSX have tables only, so a table of one row with the same three numbers stands before all other tables and in every format; the metadata record does not change.
- **Wording:** "2 results of this project are not in this report, 1 of them outside its limits and 1 not compared with limits." With all: "All 5 results of this project are left out of this report, ...". With all of a run, beside the sentence for the project: "All 3 results of this run are left out of this report." The others: "3 values in this report are inside their limits." Heading of the table: "Left out of this report". Answer of an export: "contains 3 results that are left out of the reports" (`results_left_out_of_reports`).
- **Names:** compared after Unicode normalisation and without outer blanks. The additions by which a report tells equal names apart are no part of a name here. An argument that is a UUID is an ID and nothing else.
- **What it cannot reach:** a typed text, an image or a saved view in which somebody wrote or shows the value.
- **Errors:** `report.result_unknown`, `report.result_ambiguous`, `report.already_excluded`, `report.not_excluded`, `report.too_many_results`, `report.reason_invalid`.
- **Determinism:** D0; no arithmetic.
- **Crate:** `fid-report` (commands, events, state), `fid-compose` (handlers, reports).

## Test fixtures

- None of its own: the tests make their projects with the commands of the program.

## Build prompt

> In crate `fid-report`, module `excl`, declare `report.exclude_result@1`, `report.include_result@1` (W2) and `report.list_excluded_results@1` (R0) and implement the pure part: check the arguments, build the event, fold events into `Excluded` by ID. In `fid-compose`, module `reporting::excluded`, resolve names and IDs against the results of the project, serve the three commands, and move the results in the map out of the data of every report after these have their names and numbers; add the sentence and the table of REQ-010 and REQ-011 where no template can take them away, and go through every sentence of `about.rs` and `run.rs` for REQ-013 and REQ-014. The reason is untrusted text (C6). CONSTITUTION §8: no panics, no unwrap, bounded inputs. Do not declare `human_only`. The exports that are built from the imported results (`export.results_csv@1`, DFQ, PiWeb, and those that come later; not `export.qif`, which writes a stored document) take the number from the same map for their answer. Tests AC-1 to AC-16. Spec: `spec/rpt/model/excl/NODE.md`.

## Open questions

- **Blocks bound by an ID.** No command of the program makes a template or a block that names a characteristic by its ID today. REQ-016 is met for tables over stages; the way for a named characteristic is tested in parts only.
- **Places of a scan comparison.** A report shows only totals of a comparison today, and a stored place has no ID. When places have IDs and are listed in reports, this leaf gets the kind `comparison_place`: left out by ID, the others keep their numbers, and the report says beside the totals that these cover all points. The commands and events above take a new kind without a new version.
- Statistics keep an excluded result, because leaving a value out of a capability needs a decision of its own with a reason (`RPT.STATS.DSET.EXCL`). A chart in a report over such a data set therefore still has it; REQ-013 needs either a refusal or a sentence there when charts can be placed in reports.

## Children

_Leaf: none._
