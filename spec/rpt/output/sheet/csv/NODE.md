---
id: RPT.OUTPUT.SHEET.CSV
title: CSV export of report tables
level: 4
parent: RPT.OUTPUT.SHEET
kind: feature
status: leaf
phase: P1a
size: S
owners: []
claimed_by:
satisfies: [REQ-RPT.OUTPUT.SHEET-001, REQ-RPT.OUTPUT.SHEET-005, REQ-RPT.OUTPUT.SHEET-007]
covers: [PCD.RPT.04, SA.RPT.03]
depends_on: [RPT.OUTPUT.SHEET.CELL, RPT.OUTPUT.META]
side_effect: W1
fs_effect: write_root
determinism: D0
cli: [fid report export-csv]
mcp: [report_export_csv]
journal: [report.export_csv@1]
updated: 2026-12-23
---

# RPT.OUTPUT.SHEET.CSV: CSV export of report tables

## Purpose

Writes each table block of a resolved report as one CSV file in a stated dialect, plus one metadata file holding the `ExportMeta` record, into an approved local export root. Numbers are the canonical ASCII decimal strings, so the digits equal those shown in the PDF.

## Scope

**In:** `report.export_csv@1` (W1, `fs_effect: write_root`); dialect: UTF-8 without BOM, comma separator, `.` decimal point, CRLF line ends, RFC 4180 quoting; file naming `<base>-<nn>.csv` in table order plus `<base>-not-in-report.csv` where the report leaves something out, and `<base>-meta.json`; dry run.

**Out:** cell model and neutralisation (`RPT.OUTPUT.SHEET.CELL`); export-root writes (`RPT.OUTPUT.META`); report-independent results CSV with column maps (`IO.RES.CSV`).

## Requirements

- **REQ-RPT.OUTPUT.SHEET.CSV-001** The command shall write one CSV file per table block in block order, named `<base>-NN.csv` with NN the 1-based ordinal in at least two digits, and one `<base>-meta.json` holding the canonical `ExportMeta` with renderer `csv`.
- **REQ-RPT.OUTPUT.SHEET.CSV-002** Each CSV shall use UTF-8 without BOM, comma separators (semicolons in the case of REQ-RPT.OUTPUT.SHEET.CSV-014), CRLF line ends, the header row first, and RFC 4180 quoting for any field containing the separator, a quote, CR or LF, and for the empty field of a row that has no other.
- **REQ-RPT.OUTPUT.SHEET.CSV-003** Numeric cells shall be written as their canonical decimal string, unquoted, except in the case of REQ-RPT.OUTPUT.SHEET.CSV-014.
- **REQ-RPT.OUTPUT.SHEET.CSV-004** Exporting the same resolved report twice with the same exporter version shall give byte-identical files.
- **REQ-RPT.OUTPUT.SHEET.CSV-005** The command shall be side-effect class W1 with `fs_effect: write_root` and journal one event holding the resolved-report digest, the renderer version and every receipt.
- **REQ-RPT.OUTPUT.SHEET.CSV-006** The export shall write every file through the export sink under a temporary name before it moves the first one into place. A failure while the files are prepared leaves nothing in place and nothing journaled.
- **REQ-RPT.OUTPUT.SHEET.CSV-007** If a move into place fails after another file is in place, then the export shall fail with error `report.export_partial`, naming the files in place.
- **REQ-RPT.OUTPUT.SHEET.CSV-008** If, in a text, `=`, `+`, `-`, `@` or the full-width form of one of them follows a semicolon, tab, CR or LF, with nothing but quotes and characters that are not visible between, then the writer shall put an apostrophe before it.
- **REQ-RPT.OUTPUT.SHEET.CSV-009** If a row starts with a negative number, then the writer shall put a column `Row` with the 1-based row number in front of the table. A program that splits at semicolons takes the line as one cell, and a minus at its start would make a formula of it.
- **REQ-RPT.OUTPUT.SHEET.CSV-010** If a report has more than 200 tables, then the export shall fail with error `report.unsupported_block`, because each file keeps a handle of the folder open until it is in place.
- **REQ-RPT.OUTPUT.SHEET.CSV-011** If the files were prepared more than `MAX_PREPARED_AGE` of `IO.REG.ENV.EXPORT` (15 minutes) ago, then the export shall fail with error `report.export_io` (`prepared_expired`) before it moves one.
- **REQ-RPT.OUTPUT.SHEET.CSV-012** The table `not_in_this_report` (REQ-RPT.OUTPUT.SHEET.CELL-015) shall be written as `<base>-not-in-report.csv`, without a number.
- **REQ-RPT.OUTPUT.SHEET.CSV-013** The result, also of a dry run, shall name in `leftovers` each file `<base>-NN.csv` or `<base>-not-in-report.csv` in the root that this export does not replace, that the `<base>-meta.json` in place or an earlier export event of the project into this root names, and whose bytes are the ones named there. A dry run shall name them in the event that it plans. The text about them shall not ask anybody to remove a file.
- **REQ-RPT.OUTPUT.SHEET.CSV-014** Where `decimal_mark` is `comma`, the writer shall write the decimal point of numeric cells, and of the numbers in a text that the report marks as nothing but quantities (such as `min 19.95 mm, max 20.05 mm`), as a comma, and separate the fields with semicolons, and the event shall name the option.
- **REQ-RPT.OUTPUT.SHEET.CSV-015** The description of the command shall say that a spreadsheet set to decimal commas misreads the numbers of the default form, and shall name the option and the workbook export as the ways around it.
- **REQ-RPT.OUTPUT.SHEET.CSV-016** If a file of the export is in the root already and `overwrite` is not set, then the refusal shall name the file and say what to do.

## Acceptance criteria

- **AC-1** Given fixture `fixtures/rpt/model/golden/bracket_3stage.resolved.json` (two table blocks), when `fid report export-csv --resolved <d> --root <h> --base bracket --json` runs, then `bracket-01.csv`, `bracket-02.csv` and `bracket-meta.json` exist, equal golden files byte for byte, and one event with three receipts is journaled.
- **AC-2** Given AC-1 run twice with overwrite, then the files are byte-identical.
- **AC-3** Given the injection fixture, then neutralised cells appear quoted where needed, and no field begins with an unprefixed formula character, whether the reader splits at commas, semicolons or tabs.
- **AC-4** (error path) Given an existing `bracket-02.csv` without overwrite, then the command fails with `report.export_exists`, `bracket-01.csv` is not there and nothing is journaled.
- **AC-5** (cross-check) Given AC-1 and the PDF from `RPT.OUTPUT.PDF.WRITE` AC-1, then every numeric CSV field except `Row` equals the canonical form of the corresponding PDF text.
- **AC-6** (error path) Given a file that appears under the name of the second table after the checks, then the export fails with `report.export_partial`, and that file is unchanged.
- **AC-7** (CSV-012, CSV-013) Given an export of a report that leaves something out, when a report that leaves nothing out is exported with the same base and overwrite, then `leftovers` names `<base>-not-in-report.csv`, the file is unchanged, and no file is named that another person or program wrote or changed, whatever its name is. The next export and a dry run name it again.
- **AC-8** (CSV-014) Given a table with 20.013, a text with a semicolon and a text with a comma, when it is written with `decimal_mark` `comma`, then a reader that splits at semicolons finds `20,013` and both texts unchanged.

## Design

- **Registry command:** `report.export_csv@1(resolved: Sha256 | ReportId, root: ExportRootHandle, base: ExportName, overwrite: bool, decimal_mark: point | comma, dry_run: bool) -> ExportResult` (W1, `write_root`).
- **Functions:** `files` (names and bytes), `check` (dry run), `prepare` -> `PreparedCsv` with `receipts`, `event` and `place`. A command journals between `prepare` and `place`, as the exports of `IO.REG.ENV.EXPORT` do.
- **Errors:** `report.unsupported_block`, `report.units_mismatch`, `report.export_partial`, sink errors.
- **Determinism:** D0.
- **Performance budget:** 100 000 cells in under 200 ms [unverified until measured].
- **Crate:** `fid-report-out` (module `sheet::csv`).

## Test fixtures

Golden resolved reports and golden CSV files under `fixtures/rpt/output/sheet/`; CC-BY-4.0. `make_csv_fixtures.py` writes the CSV files from the resolved report without the Rust code.

## Partial build (not marked built)

The files, the dry run, the two steps of the write and the event are built. Open before this node counts as built:

- The performance budget has not been measured.

## Build prompt

> In crate `fid-report-out`, add module `sheet::csv` and register `report.export_csv@1` (W1, `fs_effect: write_root`; CLI `fid report export-csv --json`, dry run). Use the cell model; write one CSV per table block (`<base>-NN.csv`, UTF-8 no BOM, comma, CRLF, header first, RFC 4180 quoting, numbers as canonical unquoted strings) plus `<base>-meta.json` (canonical `ExportMeta`, renderer `csv`), all through the export sink: prepare every file, journal one event with all receipts, then move the files into place; on a failure before that leave nothing and journal nothing. Acceptance: AC-1..AC-6 in `spec/rpt/output/sheet/csv/NODE.md`. Constraints: CONSTITUTION §3.1, C6, §8.

## Open questions

- **Decimal commas (2026-12-23).** A spreadsheet set to comma decimals reads `20.013` as 20013, or as a date. The default form stays the same everywhere, because programs read it. `decimal_mark` `comma` writes the other one for a person with such a spreadsheet, and the XLSX export has no such problem. Numbers within a text, such as `min 19.95 mm, max 20.05 mm`, keep their point in both forms.
- **No removal of files in place (maintainer decision, 2026-12-13).** This node asked to remove the files already written when a later one fails. With overwrite the older file is already gone then, so the user would be left with neither. Every file is therefore written before the first is moved, and a failure after that is reported. On Windows such a failure is common: a spreadsheet program that has one of the older files open blocks its replacement, and only the move finds that out. The event is then already journaled. It states what was to be written. Every failure after the preparation, also of the first move and of an export that is too old, therefore comes after the event. Nothing is in place then unless the error is `report.export_partial`, which names the files that are. The command has to record such a failure as well.
- **Apostrophes inside a text (maintainer decision, 2026-12-13).** Many spreadsheets split at semicolons by their language setting, and RFC 4180 quotes do not protect a text there. The text `a;=1+1` would then give a formula. The original is in the resolved report.
- The column `Row` depends on the data: the same template gives one file with it and one without it. A program that reads the file should find columns by their title, not by their place.
- **Files of an earlier export (2026-12-22).** Exporting a report with fewer tables over an older export leaves the older files with higher numbers, and a report that leaves nothing out leaves the older list of what was missing. That list would say something false about the new files. The export removes nothing, and a file with such a name can be somebody's own measurements. So `leftovers` names only a file that the record of the export before names with the bytes it still has, and asks nobody to remove it. The record of this export takes the place of that one and does not know the older files, so the journal of the project is asked too: its export events name every file with its digest. An export of another project into the same folder is known by its record only, until the next one replaces it. The list of what was missing says of which report and which state of the project it is (`RPT.OUTPUT.SHEET.CELL` REQ-015).

## Children

_Leaf: none._
