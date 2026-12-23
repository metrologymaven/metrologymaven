---
id: RPT.OUTPUT.SHEET.XLSX
title: Deterministic spreadsheet workbook export
level: 4
parent: RPT.OUTPUT.SHEET
kind: feature
status: leaf
phase: P1a
size: M
owners: []
claimed_by:
satisfies: [REQ-RPT.OUTPUT.SHEET-001, REQ-RPT.OUTPUT.SHEET-003, REQ-RPT.OUTPUT.SHEET-005, REQ-RPT.OUTPUT.SHEET-007]
covers: [PCD.RPT.04, PW.RPT.04, SA.RPT.03]
depends_on: [RPT.OUTPUT.SHEET.CELL, RPT.OUTPUT.META]
side_effect: W1
fs_effect: write_root
determinism: D0
cli: [fid report export-spreadsheet]
mcp: [report_export_spreadsheet]
journal: [report.export_spreadsheet@1]
updated: 2026-12-22
---

# RPT.OUTPUT.SHEET.XLSX: Deterministic spreadsheet workbook export

## Purpose

Writes a resolved report's table blocks as an Office Open XML spreadsheet (ISO/IEC 29500 [unverified edition]): one worksheet per table block in block order and one metadata worksheet with the `ExportMeta` record. Numeric cells are real numbers with a number format showing exactly the formatter's decimals, so the shown digits equal the PDF. A number that a spreadsheet cannot keep as it is becomes a text. The ZIP container and XML are written deterministically.

## Scope

**In:** `report.export_spreadsheet@1` (W1, `fs_effect: write_root`); minimal workbook parts (content types, workbook, worksheets, styles with one number format per decimal count, inline strings); sheet naming; fixed ZIP entry order, fixed timestamps (1980-01-01 00:00) and no compression; dry run.

**Out:** cell model (`RPT.OUTPUT.SHEET.CELL`); export-root writes (`RPT.OUTPUT.META`); charts and images in workbooks (not exported).

## Requirements

- **REQ-RPT.OUTPUT.SHEET.XLSX-001** The workbook shall contain one worksheet per table block in block order, named `T01`, `T02`, and so on, the table `not_in_this_report` (REQ-RPT.OUTPUT.SHEET.CELL-015) as `Not in this report`, plus a final worksheet `meta` holding the canonical `ExportMeta` with renderer `xlsx`.
- **REQ-RPT.OUTPUT.SHEET.XLSX-002** Each numeric cell shall store the canonical decimal string as its value and use a number format with exactly the cell's decimals, so a spreadsheet application shows the same digits as the PDF.
- **REQ-RPT.OUTPUT.SHEET.XLSX-003** Exporting the same resolved report twice with the same exporter version shall give byte-identical files: ZIP entries in a fixed order and not compressed, every entry timestamp 1980-01-01 00:00, no extra fields, and no creation time or author in document properties.
- **REQ-RPT.OUTPUT.SHEET.XLSX-004** The command shall be side-effect class W1 with `fs_effect: write_root`, write through the export sink and journal one event holding the resolved-report digest, the renderer version and the receipt.
- **REQ-RPT.OUTPUT.SHEET.XLSX-005** If a table exceeds 1 048 576 rows (the header included) or 16 384 columns, or a text exceeds 32 767 UTF-16 units [unverified format limits], or the report has more than 65 528 tables, then the export shall fail with error `report.unsupported_block` naming the block and write nothing.
- **REQ-RPT.OUTPUT.SHEET.XLSX-006** If a spreadsheet application would not show a number as it is, because it has more than 15 significant digits, more than 15 digits before its point, more than 20 decimals, or a minus sign on a zero, then the exporter shall write its digits as a text.
- **REQ-RPT.OUTPUT.SHEET.XLSX-007** Every column shall be wider than its longest number, so that no application shows `###` in place of digits.
- **REQ-RPT.OUTPUT.SHEET.XLSX-008** If the file name does not end with `.xlsx`, then the export shall fail with error `report.export_name_invalid`.

## Acceptance criteria

- **AC-1** Given fixture `fixtures/rpt/model/golden/bracket_3stage.resolved.json`, when `fid report export-spreadsheet --resolved <d> --root <h> --name bracket.xlsx --json` runs twice with overwrite, then both files are byte-identical and equal the golden file, and one event per run is journaled.
- **AC-2** Given AC-1's file, when opened by an independent reader (for example the openpyxl library [unverified availability in CI]), then it has sheets `T01`, `T02`, `meta`; numeric cells are numbers whose formats show the formatter's decimals; injection cells start with an apostrophe.
- **AC-3** (cross-check) Given AC-1 and the PDF of `RPT.OUTPUT.PDF.WRITE` AC-1, then for every numeric cell the value formatted with its number format equals the canonical form of the PDF text.
- **AC-4** (error path) Given a synthetic table of 1 048 577 rows, then the export fails with `report.unsupported_block` and writes nothing.
- **AC-5** Given AC-1 on x86-64, ARM64 and wasm32, then the bytes are identical.

## Design

- **Registry command:** `report.export_spreadsheet@1(resolved: Sha256 | ReportId, root: ExportRootHandle, name: ExportName, overwrite: bool, dry_run: bool, units: AuthoredOrSi) -> ExportResult` (W1, `write_root`).
- **Functions:** `workbook` (bytes), `check` (dry run), `prepare` -> `PreparedXlsx` with `receipt`, `event` and `place`, in the same two steps as the CSV export.
- **Algorithm:** build parts as XML strings (fixed attribute order, inline strings to avoid a shared-string order dependency) -> ZIP with fixed entry order and timestamps -> sink. Characters that XML cannot hold or would change are written as `_x000D_`, as the format has it, and a `_` that would start such a sequence in the file as `_x005F_`.
- **Errors:** `report.unsupported_block`, `report.units_mismatch`, sink errors.
- **Determinism:** D0.
- **Performance budget:** 100 000 cells in under 1 s [unverified: 1.5 s in a debug build].
- **Crate:** `fid-report-out` (module `sheet::xlsx`).

## Test fixtures

Golden resolved reports and the golden workbook `bracket.xlsx` under `fixtures/rpt/output/sheet/`; CC-BY-4.0. The workbook is what this exporter wrote. `check_xlsx.py` reads it with the ZIP and XML readers of the Python standard library and checks the types, relations, order and counts of its parts, and compares every cell, number format and column width with the tables that `make_csv_fixtures.py` builds without the Rust code.

## Partial build (not marked built)

The workbook, the dry run, the two steps of the write and the event are built. Open before this node counts as built:

- The command `report.export_spreadsheet@1` is in the registry, but `crates/fid-compose/src/sources.rs` lists it in `UNWIRED` (no project report resolver and export journal adapter). A user cannot run it, and nothing journals the event yet. Fetching the resolved report by digest or report ID belongs to it.
- AC-3, the comparison with the PDF, has no test. The PDF writer exists now, and the CSV export has such a test.
- The file has been read with the Python standard library and, by hand, with openpyxl 3.1.5. It has not been opened in Excel, LibreOffice or another spreadsheet application. What they show for a number follows from the format's rules, not from a test.
- AC-5 has been run on x86-64 only. No CI job builds this crate for wasm32, because the store under it has SQLite.
- The performance budget has not been measured in a release build.

## Build prompt

> In crate `fid-report-out`, add module `sheet::xlsx` and register `report.export_spreadsheet@1` (W1, `fs_effect: write_root`; CLI `fid report export-spreadsheet --json`, dry run, `--units authored|si`). Build a minimal Office Open XML workbook from the cell model: one worksheet per table block (`T01`...) plus `meta` with the canonical `ExportMeta` (renderer `xlsx`); numeric cells store the canonical decimal and a number format with exactly its decimals, or a text where a spreadsheet would change the digits; inline strings; deterministic ZIP (fixed entry order, 1980-01-01 timestamps, no extra fields, no compression, no author or dates in properties). Too many rows or columns -> `report.unsupported_block`. Write through the export sink; journal one event with the receipt. Acceptance: AC-1..AC-5 in `spec/rpt/output/sheet/xlsx/NODE.md`. Constraints: CONSTITUTION §3.1, C6, §8; any ZIP or XML library must pass the D-001 allowlist and AC-5.

## Open questions

- **Digits (maintainer decision, 2026-12-13).** Spreadsheet applications keep 15 significant digits of a number and replace the rest by zeros. The formatter can give 17. Such a number is written as a text: the digits are right, and the cell cannot be used in a calculation.
- **No compression (maintainer decision, 2026-12-13).** A compressor would be more code whose output must never change. The workbook of the bracket report has 90 kB without it, and 100 000 cells have 4 MB.
- **Sheet names (maintainer decision, 2026-12-13).** This node allowed the caption of the block as a name. Captions can be equal, empty or longer than the 31 characters a sheet name may have, so the names are always `T01` and so on. The one sheet with a fixed text of its own says what the report does not show, so that a reader finds it without opening each.
- Text that could be a formula keeps the apostrophe of the cell model although a workbook marks it as text. It stays safe when somebody saves the sheet as CSV.
- Spreadsheet applications show separators by their own locale settings; equality with the PDF is checked on digits in canonical form.

## Children

_Leaf: none._
