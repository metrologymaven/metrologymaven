---
id: RPT.OUTPUT.SHEET.CELL
title: Table-to-cell model, unit headers and formula-injection neutralisation
level: 4
parent: RPT.OUTPUT.SHEET
kind: task
status: leaf
phase: P1a
size: S
owners: []
claimed_by:
satisfies: [REQ-RPT.OUTPUT.SHEET-002, REQ-RPT.OUTPUT.SHEET-003, REQ-RPT.OUTPUT.SHEET-004, REQ-RPT.OUTPUT.SHEET-006]
covers: [PCD.RPT.04]
depends_on: [RPT.MODEL.BIND.GEN, RPT.MODEL.BLOCKS.TABLE]
side_effect: R1
determinism: D0
cli: []
mcp: []
journal: []
built_in: [fid-report-out]
built_pr: 790
updated: 2026-12-23
---

# RPT.OUTPUT.SHEET.CELL: Table-to-cell model, unit headers and formula-injection neutralisation

## Purpose

The format-neutral step shared by the CSV and workbook writers: it turns each resolved `table` block into a grid of typed cells. Numeric cells carry the kernel formatter's canonical decimal string (so the cell value and the PDF text show the same digits) and the number of decimals; the unit moves into the column header; text cells are neutralised so no spreadsheet treats them as formulas.

## Scope

**In:** `SheetTable { name, header: Vec<HeaderCell>, rows: Vec<Vec<Cell>> }` and `Cell { Number { canonical, decimals } | Text(SafeText) | Empty }`; header text with unit (`Measured [mm]`); unit-system check against the resolved report's unit override; formula-injection neutralisation; refusal of reports with no table block or with cells that cannot be represented.

**Out:** CSV bytes (`RPT.OUTPUT.SHEET.CSV`); workbook bytes (`RPT.OUTPUT.SHEET.XLSX`); value text (`RPT.MODEL.FMT`).

## Requirements

- **REQ-RPT.OUTPUT.SHEET.CELL-001** For each decimal `ValueText` in a table, the cell model shall produce a numeric cell whose value is the `ValueText.canonical` string and whose decimals equal the digits after its decimal point, and shall put the unit symbol in the column header, not in the cell.
- **REQ-RPT.OUTPUT.SHEET.CELL-002** If a column holds values in more than one unit, then the cell model shall split it into one column per unit, each with its unit in the header, in order of first appearance.
- **REQ-RPT.OUTPUT.SHEET.CELL-003** When SI output is requested and the resolved report's unit override is not SI, the cell model shall fail with error `report.units_mismatch` telling the caller to regenerate with SI units; it shall never convert values itself.
- **REQ-RPT.OUTPUT.SHEET.CELL-004** If a text starts with a tab (U+0009), line feed (U+000A) or carriage return (U+000D), or its first visible character (after spaces, controls and the forbidden characters of `fid-types`, such as U+FEFF) is `=`, `+`, `-`, `@` or the full-width form of one of them, then the cell model shall put an apostrophe in front, so that a spreadsheet takes the cell for a text; the original stays in the cell's untrusted source field.
- **REQ-RPT.OUTPUT.SHEET.CELL-005** If the resolved report has no `table` block, or a table cell is of a kind the cell model cannot represent, then it shall fail with error `report.unsupported_block` naming the block.
- **REQ-RPT.OUTPUT.SHEET.CELL-006** Values with a nonconformance marker shall become text cells holding the display string with the marker, so the marker is never lost.
- **REQ-RPT.OUTPUT.SHEET.CELL-007** The labels that the resolved report has with a value, outcome or uncertainty shall be in a notes column of the same row.
- **REQ-RPT.OUTPUT.SHEET.CELL-008** An angle in degrees, minutes and seconds (unit `dms`) shall become a text cell with the display string and the unit, because it is no decimal number.
- **REQ-RPT.OUTPUT.SHEET.CELL-009** If a stage's cell has a status beside a result, a cell names another stage than its column, or a value has a unit that the formatter does not know, then the conversion shall fail with error `report.unsupported_block`.
- **REQ-RPT.OUTPUT.SHEET.CELL-010** When the formatter found a value outside its limits, the notes of the row shall say on which side.
- **REQ-RPT.OUTPUT.SHEET.CELL-011** When a report has a table with rows, the conversion shall leave out its tables without rows, except one that has a word for that, such as `none`: this word shall be its only row.
- **REQ-RPT.OUTPUT.SHEET.CELL-012** If a text has a character that changes the direction of text, then the cell model shall put U+FFFD in its place, as the HTML export does (D-102); the original stays in the cell's untrusted source field.
- **REQ-RPT.OUTPUT.SHEET.CELL-013** When a table has the look of a form with a heading, every row shall have this heading in a first column `Table`.
- **REQ-RPT.OUTPUT.SHEET.CELL-014** When a table signs its texts itself, the notes of a row shall be in the notes column of this row, and a table in which one sign could have two meanings shall be refused.
- **REQ-RPT.OUTPUT.SHEET.CELL-015** When a report with a table has the block `rpt.about.left_out`, the conversion shall add its lines as the rows of a last table `not_in_this_report`, so that a workbook has a sheet and a CSV export a file of its own for what the report does not show. Each row shall have the digest of the report and that of the state of the project, since the file can stay beside those of a later export.
- **REQ-RPT.OUTPUT.SHEET.CELL-016** Where a table without stages has a title for a column, a cell of the kind `source_value` with a plain decimal number, alone or followed by a blank and a unit of the formatter other than `dms`, shall become a numeric cell as in REQ-001, with the digits as they stand. So a negative number of another file is a number and no text with an apostrophe.
- **REQ-RPT.OUTPUT.SHEET.CELL-017** A table of names with what they are, which has two columns without titles, shall get the columns `Name`, `Value`, `Unit` and, if a row has notes, `Notes`. A value that the report gives as a number shall be a numeric cell, with the symbol of its unit in the column `Unit`; every other value shall be a text.

## Acceptance criteria

- **AC-1** Given fixture `fixtures/rpt/model/golden/bracket_3stage.resolved.json`, when converted, then every numeric cell's canonical string equals the corresponding `ValueText.canonical`, decimals match, and headers carry units.
- **AC-2** Given a table mixing mm and deg values in one column, then two columns `... [mm]` and `... [deg]` are produced.
- **AC-3** (C6) Given fixture `fixtures/rpt/output/sheet/injection.json` (`=HYPERLINK(...)`, `+1`, `-2+3`, `@SUM`, tab-prefixed, full-width `＝1+1`), when converted, then each text marked `true` there starts with an apostrophe, the others do not, and every one keeps its original in the source field.
- **AC-4** (error path) Given a report with only text blocks, then conversion fails with `report.unsupported_block`; given SI requested on a non-SI resolved report, it fails with `report.units_mismatch`.
- **AC-5** Given a value with a tie marker, then its cell is text with the marker; given labels (`claimed`), then they are in the notes of the row.
- **AC-6** Given a report with a value above its limit, then the notes of its row have "above max"; given a table without rows beside one with rows, then only the second is converted.
- **AC-7** (CELL-012) Given the text `1.5`, U+202E, `9.8`, then the cell has U+FFFD between the two numbers.
- **AC-8** (CELL-015) Given a report that says in two lines what it does not show, then the last CSV file and the last sheet before the metadata have these two lines, and the other tables are as without them.
- **AC-9** (CELL-016) Given the cells `-0.012 mm`, `none` and `20.05 mm` of the kind `source_value` or `text` in the column `Deviation`, then the column is `Deviation [mm]` with the numbers -0.012 and 20.05 and the text `none`; the text `-x` still gets its apostrophe.
- **AC-10** (CELL-017) Given the facts of a scan comparison with `19 980` points, a lowest deviation of `-0.2970 mm` and a highest of `+0.2030 mm`, then the CSV file has the rows `...,19980,`, `...,-0.2970,mm` and `...,0.2030,mm`, and the workbook has the same as numeric cells; a scan that is called `4711` stays a text.

## Design

- **Algorithm:** walk table blocks in document order; map each cell; split multi-unit columns; neutralise text; no arithmetic.
- **Errors:** `report.unsupported_block`, `report.units_mismatch`.
- **Determinism:** D0.
- **Performance budget:** 100 000 cells in under 100 ms [unverified until measured].
- **Crate:** `fid-report-out` (module `sheet::cell`).

## Test fixtures

Golden resolved reports from `RPT.MODEL.BIND.GEN`; `fixtures/rpt/output/sheet/injection.json` (in-project, CC-BY-4.0).

## Build prompt

> In crate `fid-report-out`, add module `sheet::cell`: convert each resolved `table` block into a `SheetTable` of typed cells. Numeric cells hold `ValueText.canonical` and its decimal count; units go into headers (split multi-unit columns); SI output requires a resolved report generated with SI units (`report.units_mismatch`, never convert); text starting with a tab, LF or CR, or whose first visible character is `= + - @` or a full-width form, gets an apostrophe prefix, original kept as untrusted source; marked values become text cells with the marker; no table or unrepresentable cells -> `report.unsupported_block`. Acceptance: AC-1..AC-5 in `spec/rpt/output/sheet/cell/NODE.md`. Constraints: CONSTITUTION C1, C6, §8.

## Open questions

- **Notes (maintainer decision, 2026-12-13).** A value comes with labels such as `claimed`, `transcribed: ...` or `interpretation: provisional`, which the PDF shows beside it. A bare number in a spreadsheet would lose them, so they go into a notes column: one for each stage, or one for the row. A column without any note is left out.
- **Hostile documents.** A resolved report can be read from a file. A value is a number only if its text is a plain decimal (`-?digits[.digits]`); otherwise a formula could pass as one.
- **Values without a unit** (the formatter writes `1`) have a column of their own beside those with one, and no unit in the header.
- **Limits** have two columns after the nominal value, `Lower Limit` and `Upper Limit`. They are left out if the report was made before 2026-12-13 and has no member `limits`, so that a row with both cells empty says that there is no limit. With limits in several units each has a column for each unit, as every value.
- **Units** are the eight of `fid_num::fmt::Unit`. A document with another one is refused. This also limits how many columns a small hostile file can ask for.
- **Stage tables** have fixed titles, not those of the template's `columns`. The stages are numbered, and each has a column with its ID. The table of a column group does not say which stage a number stands for: a group with many columns is split into several tables, and each counts from 1.
- **Not supported yet:** tables with a row for each stage, run or element, and tables without a repeated row. A report with one of them is refused as a whole.
- A formatted value can have up to 17 digits, and some spreadsheets keep 15. The XLSX writer has to deal with that.
- The numeric cell carries the formatted decimal, not the full-precision f64, as the parent assumed; full precision belongs to QIF and `IO.RES` exports.

## Children

_Leaf: none._
