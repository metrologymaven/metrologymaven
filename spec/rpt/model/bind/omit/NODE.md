---
id: RPT.MODEL.BIND.OMIT
title: Leaving a result out of the reports
level: 4
parent: RPT.MODEL.BIND
kind: feature
status: leaf
phase: P1a
size: M
owners: []
claimed_by:
satisfies: [REQ-RPT.MODEL.BIND-011]
covers: []
depends_on: [RPT.MODEL.BIND.GEN, CORE.JRN]
side_effect: W2
determinism: D0
cli: [fid report exclude-result, fid report include-result]
mcp: [report_exclude_result, report_include_result]
journal: [report.exclude_result@1, report.include_result@1]
updated: 2026-12-23
---

# RPT.MODEL.BIND.OMIT: Leaving a result out of the reports

## Purpose

Somebody compares a scan with the wrong file and does not want the result in the report that goes to the customer. Until now only an undo helped, which also takes back everything that came later. A result can be left out of the reports and put back. It stays in the project, and every report says on its first page what was left out, by whom and why.

## Scope

**In:** the two commands; finding a result by its name or ID; leaving it out of every report of the project, in all formats; the sentence on the first page.

**Out:** deleting a result; hiding something in the window of the program, which changes no report; choosing results for one report only; an outcome of a decision (`UNC.DECIDE`).

## Requirements

- **REQ-RPT.MODEL.BIND.OMIT-001** When `report.exclude_result@1` runs with the name or the ID of a scan comparison, of a place on a scan, of a distance or angle or of an imported value that the reports show, the system shall journal one event with the ID of the result, the reason if one was given, and the kind and the ID of the caller.
- **REQ-RPT.MODEL.BIND.OMIT-002** While a result is excluded, no report that is generated shall show a value of it in a table, a picture or a count.
- **REQ-RPT.MODEL.BIND.OMIT-003** While a result is excluded, the first page of every report that would have shown it shall say that it was left out, with its name, who left it out, and the reason or that no reason was given.
- **REQ-RPT.MODEL.BIND.OMIT-004** If the value of an excluded result is outside its limits, then the sentence of REQ-003 shall say so.
- **REQ-RPT.MODEL.BIND.OMIT-005** When `report.include_result@1` runs with the name or the ID of an excluded result, the system shall journal one event, and the reports shall show the result as if it had never been left out.
- **REQ-RPT.MODEL.BIND.OMIT-006** If a name fits several results, then the command shall be refused with `report.result_ambiguous` and the name and ID of each, and journal nothing.
- **REQ-RPT.MODEL.BIND.OMIT-007** If nothing that the reports show has the name or the ID, or if the result is already in the state that was asked for, then the command shall be refused with a sentence that says which of these it is, and journal nothing.
- **REQ-RPT.MODEL.BIND.OMIT-008** The entry shall name the true actor, and the sentence of REQ-003 shall say whether that was a person, a script or an agent (D-072).

## Acceptance criteria

- **AC-1** (REQ-001, REQ-002, REQ-003) Given two comparisons, when `fid report exclude-result --result <ID> --reason "wrong file"` runs and the report is exported as PDF, HTML, XLSX and CSV, then none of the files has a number of the first comparison, all have the second, and the first page names the first with its reason and who left it out.
- **AC-2** (REQ-004) Given a value above its upper limit that is left out, then the first page says that it is outside its limits.
- **AC-3** (REQ-005) Given an excluded result, when it is included again, then the first page says nothing of it and the tables have it as before.
- **AC-4** (REQ-006, REQ-007) Given two comparisons of one scan, when its name is given, then the refusal lists both IDs; given an unknown name, an exclusion of an excluded result and an inclusion of one that is not excluded, then each is refused with its own sentence, and the journal has no new entry.
- **AC-5** (REQ-008) Given an exclusion by a script and one by an agent, then the first page says which of them did it and never that a person did.
- **AC-6** (REQ-001, REQ-005) Given an exclusion, when it is undone and redone, then the report has the result and lacks it again.
- **AC-7** (REQ-002) Given a result of each kind of REQ-001, when it is left out, then it is in no table of a report.

## Design

- **Registry commands:** `report.exclude_result@1(result: string, reason?: string) -> { result, name, excluded }` and `report.include_result@1(result: string) -> { result, name, excluded }`. `excluded` lists the IDs that are out after the command.
- **Data structures:** event data `{ command, result, name, reason, by: { kind, id } }`. The state is the fold of the events on the active head; there is no list of its own.
- **Algorithm:** the names are those that the report shows. A comparison is found by the name of its scan or of its scan and reference. The filter runs where the results are read, before the templates see them.
- **Side effect:** W2 like the other commands that change the reports of a project: it changes the working document, and undo takes it back.
- **Errors:** `report.result_not_found`, `report.result_ambiguous`, `report.result_state`.
- **Determinism:** D0.
- **Crates:** `fid-report` has the definitions, `fid-compose` the handler.

## Test fixtures

Made in the tests.

## Build prompt

> Add `report.exclude_result@1` and `report.include_result@1` to `fid-report` (definitions) and `fid-compose` (`reporting/omit.rs`, the handler). Fold their events at the head, filter the comparisons, places and values where `reporting` reads them, and put one sentence for each actor on the first page, before the values that are outside. A result that is left out is named with what speaks against it. Refuse an ambiguous name with the IDs. Acceptance: AC-1 to AC-7.

## Open questions

- A value that was measured in several stages is left out in all of them.
- An export that was made before stays as it is: its content is in the journal.
- A single report cannot have a choice of its own yet.

## Children

_Leaf: none._
