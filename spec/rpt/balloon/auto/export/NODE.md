---
id: RPT.BALLOON.AUTO.EXPORT
title: Quick ballooned-PDF and AS9102 Form 3 starter pack export
level: 4
parent: RPT.BALLOON.AUTO
kind: feature
status: leaf
phase: P1a
size: S
owners: []
claimed_by:
built_in: [fid-report, fid-report-out]
built_pr: 822
satisfies: [REQ-RPT.BALLOON.AUTO-005]
covers: []
depends_on: [RPT.BALLOON.REG, RPT.BALLOON.BLOCK, RPT.BALLOON.AUTO.TEXT, RPT.BALLOON.SHEET, RPT.MODEL.FMT, RPT.OUTPUT.META, RPT.OUTPUT.SHEET.CSV, GDT.CHAR.MODEL.CMDS, IO.REG.ROOTS]
uses_artifacts: [UX.REPORT.BALLOON]
side_effect: W1
determinism: D0
cli: [fid report export-balloon-pack]
mcp: [report_export_balloon_pack]
journal: [report.export_balloon_pack@1]
updated: 2026-12-23
---

# RPT.BALLOON.AUTO.EXPORT: Quick ballooned-PDF and AS9102 Form 3 starter pack export

## Purpose

Gives job shops immediate Day-1 output from 2D drawing ballooning in a single command (`report.export_balloon_pack@1`): writes a **vector-overlaid ballooned PDF** (source PDF sheets with crisp vector balloons and leader lines drawn at exact 0.01 mm coordinates per `UX.REPORT.BALLOON`) alongside an **AS9102 Form 3 starter CSV** ordered by balloon number (balloon #, zone, requirement with exact authored decimals, tolerance, dialect, status/result if evaluated), into an approved local export root.

## Scope

**In:**
- Command `report.export_balloon_pack@1` (W1, `fs_effect: write_root`, CLI `fid report export-balloon-pack`, MCP `report_export_balloon_pack`)
- Pure-Rust vector balloon overlay onto PDF sheets (preserving original PDF page geometry and adding clean vector balloon circles/shapes, leader lines with a dot at their end, and numbers in ascending balloon order; never baking balloons into lossy rasters)
- Starter AS9102 Form 3 CSV export with verbatim authored requirement strings, zones, and any existing kernel-formatted results (or blank/not-evaluated status when no readings exist yet)
- Deterministic output bytes (D0: fixed PDF metadata/timestamps, sorted rows, SHA-256 digests returned in the command result and journaled)
- Export-root confinement through `IO.REG.ROOTS` (fail closed on path traversal or unapproved roots)

**Out** (and which node owns it instead):
- Final W3 signed AS9102 forms (`RPT.FORMS.FINAL`) and the rows of a whole FAI (`RPT.FORMS.ROWS`)
- Drawings imported as images: there is no PDF to draw on
- Choosing the result that counts for a characteristic: the caller gives it
- Multi-page custom report layouts (`RPT.OUTPUT.PDF`, `RPT.DESIGN`)
- Data egress off the machine (`egress.send@1`, X1)

## Requirements

- **REQ-RPT.BALLOON.AUTO.EXPORT-001** When `report.export_balloon_pack@1` runs on a drawing revision, the system shall write a vector-overlaid ballooned PDF and a Form 3 starter CSV in ascending balloon-number order into the approved local export root and return their SHA-256 digests.
- **REQ-RPT.BALLOON.AUTO.EXPORT-002** Balloon overlays shall be written as vector PDF graphics at the exact stored 0.01 mm sheet coordinates in the style of `RPT.BALLOON.BLOCK`, with non-colour cues when outcome marking is enabled.
- **REQ-RPT.BALLOON.AUTO.EXPORT-003** Form 3 starter rows shall emit authored nominal and tolerance strings verbatim (and kernel-formatted result strings where results exist), quoting untrusted text safely against CSV formula injection (`=`, `+`, `-`, `@` prefixes in free-text note/zone fields).
- **REQ-RPT.BALLOON.AUTO.EXPORT-004** If the destination path escapes the approved local export root, then the command shall fail closed with `io.root_violation` and write nothing.
- **REQ-RPT.BALLOON.AUTO.EXPORT-005** Running `report.export_balloon_pack@1` twice on the same journal head shall produce byte-identical PDF and CSV files (D0).
- **REQ-RPT.BALLOON.AUTO.EXPORT-006** The ballooned PDF shall begin with the imported drawing file, byte for byte.
- **REQ-RPT.BALLOON.AUTO.EXPORT-007** Where a characteristic asks for something that has no column of its own, its row shall state it as text in `Also required`.
- **REQ-RPT.BALLOON.AUTO.EXPORT-008** If a file of the pack exists already, then the command shall fail with `report.export_exists` and leave it as it is.
- **REQ-RPT.BALLOON.AUTO.EXPORT-009** If a carried balloon is `changed` (REQ-RPT.BALLOON.SHEET.CARRY-006), then the command shall fail with `report.callout_changed`, name the balloon and both texts, and write nothing.
- **REQ-RPT.BALLOON.AUTO.EXPORT-010** The row of any other carried balloon shall say in `Also required` from which drawing revision the requirement is, and whether the callout reads the same there or was not compared and why.
- **REQ-RPT.BALLOON.AUTO.EXPORT-011** Where a callout stands for n features (n > 1) and the row has its one result, the row shall say that n - 1 results are missing.

## Acceptance criteria

- **AC-1** Given `fixtures/rpt/balloon/auto/vector_bracket.pdf` with the 15 balloons of `fixtures/rpt/balloon/auto/export/pack.json`, when `fid report export-balloon-pack --drawing-rev <d> --out-dir root://<root> --json` runs, then `ballooned.pdf` and `form3-starter.csv` are in the root, the PDF shows every number in its balloon, the CSV is byte for byte the expected table with rows 1 to 15, and both SHA-256 digests match the journal entry.
- **AC-2** Given AC-1 run twice on the same head with two values of `base`, then both PDF and both CSV files are byte-identical; a second run with the same names fails with `report.export_exists`.
- **AC-3** (error path) Given an `out_dir` of `../outside`, an absolute path, a handle below a root, an unknown root, an import root or a root that is not local, then the command fails with `io.root_violation` and writes no files.
- **AC-4** Given a balloon zone `=1+1` and a characteristic named `=CMD|'/C calc'!A0`, then the CSV neutralises both and has no cell that a spreadsheet could take for a formula.
- **AC-5** Given three of the balloons with results and `include_unmeasured` false, then the CSV has these three rows with the texts of the formatter, their decisions and their labels, and the PDF still has all 15 balloons.
- **AC-6** (error path) Given a drawing revision without balloons, then the command fails with `report.no_balloons` and writes no files.
- **AC-7** (error path) Given balloons that were carried to a drawing with another text at one of them, then the command fails with `report.callout_changed` and writes no files; when that balloon is linked to the characteristic of the new text, then the CSV has the new requirement for it and names the earlier revision in the other rows.

## Design

- **Registry command:** `report.export_balloon_pack@1(drawing_rev, out_dir, base?, outcome_marking?: bool = false, include_unmeasured?: bool = true) -> {pdf_path, pdf_digest, csv_path, csv_digest, balloon_count, row_count, over_edge}` (W1, `fs_effect: write_root`, `--json`, `--dry-run`).
- **Where to:** `out_dir` is the handle `root://<root-id>` of a local export root, as for the other exports of `RPT.OUTPUT`; a handle of a folder below it is refused. The files are `ballooned.pdf` and `form3-starter.csv`. With `base` they are `<base>-ballooned.pdf` and `<base>-form3-starter.csv`, so that several drawings can go into one root. There is no overwriting, by the rule of `CORE.BUS.POL.FS` for `write_root`.
- **Functions:** `fid_report::balloon::auto_export::pack` makes the bytes of the PDF and the rows from the state of the head. `fid_report_out::balloon_pack` has `check` (dry run) and `prepare` -> `PreparedPack` with `result`, `event` and `place`. A command journals between `prepare` and `place`. The event holds the parameters, the digests of the drawing and of both files, and the record of the result of each balloon that shows one. If the CSV cannot be moved to its name after the PDF was, the PDF stays and the error `report.export_partial` names it.
- **PDF:** an incremental update after the bytes of the source (`balloon::auto_text::overlay_pages`), so that the drawing itself cannot change. Each page with balloons gets one form XObject in the coordinates of the sheet. All leaders are drawn before the balloons, so that no leader goes over a number. The numbers are Helvetica, one of the standard fonts that every reader has.
  - What the page's own content leaves open is closed before the balloons: texts, marked content, paths and graphics states. A content that ends within a string, a list or an image is refused, because the balloons would become a part of it. So is one that draws after it restored a graphics state that it never saved and had changed, because readers show that differently.
  - The page has to be as large as the sheet that the balloons were placed on (to 0.01 mm each way).
  - An annotation of the drawing, such as a comment or a stamp, lies above the content of the page and so can cover a balloon.
  - A signed drawing keeps its signed bytes. A reader reports that the file was changed after it was signed, which is true.
- **Decisions without colour:** conforms has one closed line, does not conform has two, indeterminate is dashed, not decidable is dash-dotted, and no result is dotted. The colours are those of the light theme of `design/tokens/status.json`.
- **CSV:** the file format of `RPT.OUTPUT.SHEET.CSV`, with the columns Balloon, Sheet, Zone, Characteristic, Type, Nominal, Lower limit, Upper limit, Limits are (`size` or `deviation`), Tolerance, Unit, Also required, Standards, Result, Result unit, Decision, Notes.
  - Numbers are the authored texts. If the numbers of a row have different units, each is written with its own and Unit is empty.
  - Tolerance is the frame in plain letters, for example `dia 0.20 (M) | A | B (M) | C`, with ` / ` between the segments of a composite frame, or a fit such as `H7`.
  - Also required lists everything else the characteristic holds as `member: value`. Only its identity, the inspected item, an imported measurement, the features and named attributes are left out. One attribute is kept: the number of features of a callout such as `4X`, as `number of features: 4`.
  - A result with a marker is a text with the marker, and an angle in degrees, minutes and seconds is a text with its unit.
  - CSV has no types. A spreadsheet that opens the file directly can still take a text such as `10-32` for a date. Importing the columns as text avoids that.
  - A characteristic without a result has the decision `not_evaluated`, or no row if `include_unmeasured` is false.
- **Errors:** `io.root_violation`, `report.not_found`, `report.no_balloons`, `report.drawing_not_pdf`, `report.balloon_outside_sheet`, `report.callout_changed`, `report.export_exists`, `report.export_name_invalid`, `report.export_partial`, `report.bad_params`, and those of `RPT.BALLOON.AUTO.TEXT` for a PDF that cannot be read.
- **Determinism:** D0.
- **Performance budget:** 100-balloon drawing pack exported in < 250 ms [unverified].
- **Crate:** `fid-report` (module `balloon::auto_export`) and `fid-report-out` (module `balloon_pack`), because the export roots belong to the latter, which depends on the former.

## Test fixtures

- `fixtures/rpt/balloon/auto/export/pack.json`: the 15 balloons with their characteristics; `form3-starter.csv`: the expected table. Both come from the independent generator `make_fixture.py` next to them, in which every cell is stated by hand. Invented values, CC-BY-4.0.

## Build prompt

> In crate `fid-report`, add module `balloon::auto_export` implementing `report.export_balloon_pack@1` (W1, `fs_effect: write_root`, `--json`, `--dry-run`, CLI `fid report export-balloon-pack`, MCP `report_export_balloon_pack`). Overlay crisp vector balloons and leader lines onto the source PDF sheets at exact stored 0.01 mm coordinates styled from `UX.REPORT.BALLOON` (with non-colour cues when outcome marking is on), and export an ascending-balloon-number AS9102 Form 3 starter CSV (verbatim authored requirements, kernel-formatted results or `not_evaluated`, neutralising CSV formula injection on untrusted text) into an approved local export root (`IO.REG.ROOTS`). Output deterministic D0 bytes (fixed PDF metadata/timestamps) and return SHA-256 digests. Tests AC-1..AC-4. Rules: CONSTITUTION §8 (no panic, no `unsafe`, no `unwrap`/`expect`), C6, clean-room balloon style.

## Open questions

- `depends_on` does not name `RPT.BALLOON.AUTO.PROPOSE`, whose module compares the carried balloons (REQ-009).
- The balloon style moves to `UX.REPORT.BALLOON` when that is built.
- A label at the edge of a sheet is cut off by the page. The result names it in `over_edge`; the balloon is not moved.

## Children

_Leaf: none._
