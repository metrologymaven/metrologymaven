---
id: RPT.OUTPUT.PDF.WRITE
title: Deterministic PDF writer and the PDF export command
level: 4
parent: RPT.OUTPUT.PDF
kind: feature
status: leaf
phase: P1a
size: M
owners: []
claimed_by:
satisfies: [REQ-RPT.OUTPUT.PDF-002, REQ-RPT.OUTPUT.PDF-003, REQ-RPT.OUTPUT.PDF-005, REQ-RPT.OUTPUT.PDF-006, REQ-RPT.OUTPUT.PDF-007]
covers: [GOM.RPT.06, PW.RPT.04, SA.RPT.03]
depends_on: [RPT.OUTPUT.PDF.LAYOUT, RPT.OUTPUT.PDF.DRAW, RPT.OUTPUT.PDF.TEXT, RPT.OUTPUT.META, RPT.MODEL.BIND.GEN]
side_effect: W1
fs_effect: write_root
determinism: D0
cli: [fid report export-pdf]
mcp: [report_export_pdf]
journal: [report.export_pdf@1]
updated: 2026-12-13
---

# RPT.OUTPUT.PDF.WRITE: Deterministic PDF writer and the PDF export command

## Purpose

Serialises laid-out, painted pages into PDF bytes that are identical every time for the same input and renderer version, and offers the user command `report.export_pdf@1`, which takes a resolved report, renders it and writes it into an approved local export root through the export sink. The document ID comes from the resolved-report digest, and the `ExportMeta` record is embedded in the document metadata.

## Scope

**In:** the PDF object writer (fixed object numbering, fixed key order, no timestamps, `/ID` from the resolved-report digest, cross-reference table, no compression yet); embedding fonts from TEXT and images from DRAW; XMP or Info metadata carrying `ExportMeta`; `report.export_pdf@1` (W1, `fs_effect: write_root`) with dry run; the end-to-end performance budget.

**Out:** layout, painting and fonts (siblings); metadata record and the export-root write (`RPT.OUTPUT.META`); PDF/A conformance (see Open questions); signing (`TRUST`); sending files off the machine (`egress.send@1`).

## Requirements

- **REQ-RPT.OUTPUT.PDF.WRITE-001** When the same resolved report is rendered twice with the same page set-up and the same renderer version, the writer shall produce byte-identical PDF files.
- **REQ-RPT.OUTPUT.PDF.WRITE-002** The PDF shall contain no creation or modification time, host name, user name or random value, and its `/ID` entries shall both be the first 16 bytes of the resolved-report digest.
- **REQ-RPT.OUTPUT.PDF.WRITE-003** The writer shall embed the canonical `ExportMeta` record from `RPT.OUTPUT.META` in the document metadata, with renderer ID `pdf` and the renderer version.
- **REQ-RPT.OUTPUT.PDF.WRITE-004** `report.export_pdf@1` shall be side-effect class W1 with `fs_effect: write_root`, write only through the export sink, and journal one event holding the resolved-report digest, the page set-up, the renderer version and the sink's `ExportReceipt`.
- **REQ-RPT.OUTPUT.PDF.WRITE-005** If the painter check reports `report.unsupported_block`, then the command shall fail with that error naming the block ID, write no file and journal nothing.
- **REQ-RPT.OUTPUT.PDF.WRITE-006** With `--dry-run`, the command shall render fully and return the byte count and SHA-256 it would write, without writing or journaling.
- **REQ-RPT.OUTPUT.PDF.WRITE-007** Rendering and writing a 50-page report with 20 images shall complete in under 10 s on reference hardware [unverified].
- **REQ-RPT.OUTPUT.PDF.WRITE-008** If the file name does not end with `.pdf`, then the export shall fail with error `report.export_name_invalid`.
- **REQ-RPT.OUTPUT.PDF.WRITE-009** If the page set-up names a page that the report does not have, then the export shall fail with error `report.layout_invalid`.

## Acceptance criteria

- **AC-1** Given fixture `fixtures/rpt/model/golden/bracket_3stage.resolved.json` and a temporary export root, when `fid report export-pdf --resolved <d> --root <h> --name bracket.pdf --json` runs twice with overwrite, then both files are byte-identical, they equal the golden `fixtures/rpt/output/pdf/bracket_3stage.pdf`, and two `report.export_pdf@1` events with receipts are journaled.
- **AC-2** Given AC-1's file, when parsed by an independent PDF reader (for example qpdf `--check` [unverified tool availability]), then it is valid, all fonts are embedded subsets, and the metadata holds the `ExportMeta` JSON.
- **AC-3** Given AC-1's file, when searched for date strings, host or user names, then none is found, and `/ID` equals the first 16 bytes of the resolved digest.
- **AC-4** (error path) Given a resolved report with a `chart` block and no chart painter, when exported, then it fails with `report.unsupported_block`, no file exists and the journal length is unchanged.
- **AC-5** Given `--dry-run`, then the returned SHA-256 equals AC-1's and nothing is written or journaled.
- **AC-6** (cross-platform) Given AC-1 on x86-64, ARM64 and wasm32, then the PDF bytes are identical.
- **AC-7** (performance) Given fixture `fixtures/rpt/output/pdf/perf_50p_20img`, when exported on reference hardware, then it completes in under 10 s [unverified until measured].

## Design

- **Registry command:** `report.export_pdf@1(resolved: Sha256 | ReportId, page_setup: Setup, root: ExportRootHandle, name: ExportName, overwrite: bool, dry_run: bool) -> ExportResult` (W1, `fs_effect: write_root`).
- **Algorithm:** load the resolved report -> layout, which checks every block -> paint -> write objects in fixed order (catalog, page tree, information dictionary, fonts in font-ID order, images in digest order, then each page with its content stream) -> xref -> trailer with derived `/ID` -> write the file under a temporary name (`ExportSink::prepare`) -> journal the event -> move the file to its name (`place`). If the move fails after the event is journaled, the command has to say so.
- **Errors:** of the layout and the writer `report.unsupported_block`, `report.layout_invalid`, `report.resolved_invalid`, `report.too_many_pages`, `report.text_limit` and `report.font_invalid`; of the sink `raw_path_forbidden`, `root_not_found`, `report.export_root_not_local`, `report.export_name_invalid`, `report.export_exists` and `report.export_io`; of the command `report.resolved_not_found`.
- **Determinism:** D0; renderer version recorded.
- **Performance budget:** REQ-007 [unverified until measured].
- **Warnings:** the dry run and the export return the warnings of the layout, `report.column_absent` and `report.glyph_missing`.
- **Crate:** `fid-report-pdf` (module `write`); the command in `fid-report-out` (module `pdf`), next to the spreadsheet exports, because `fid-report-pdf` runs on wasm32 and the export sink does not.

## Test fixtures

Golden resolved reports from `RPT.MODEL.BIND.GEN`; `fixtures/rpt/output/pdf/perf_50p_20img` (generated with seed 13); golden PDF `fixtures/rpt/output/pdf/bracket_3stage.pdf`. CC-BY-4.0.

## Partial build (not marked built)

`write` gives the bytes of the file (REQ-001, REQ-002, AC-6), with the metadata record as the text entry `ExportMeta` of the information dictionary (REQ-003). `fid_report_out::pdf` adds the record, the dry run, the write through the sink and the event (REQ-004 to -006, AC-4, AC-5). The command is registered and journaled since 2026-12-22 (`fid report export-pdf`). REQ-006 is its parameter `preview`, which writes no file and no journal entry, because the CLI keeps `--dry-run` for the dry run of the bus, which returns only events. Open before this node counts as built:

- Images, and with them the 50-page fixture (REQ-007, AC-7).

`fixtures/rpt/output/pdf/check_pdf.py` reads the recorded file with the Python standard library only. It compares every text and every rule of each page, with its place, with the recorded layout, counts the values and decisions against the report, and checks the cross-reference table, the page sizes, the tables of the embedded fonts, the ID and the metadata. On 2026-12-13 qpdf (through pikepdf), pypdf and MuPDF also read it without a complaint. It was not opened in Adobe Reader.

The file does not hold the warnings of the layout, such as a character without a glyph: the export returns them. The ID comes from the report alone (REQ-002), so files of one report with different page set-ups have the same ID and the same metadata record; the event tells them apart.

## Build prompt

> In crate `fid-report-pdf`, add module `write`; in `fid-report-out`, register `report.export_pdf@1` (W1, `fs_effect: write_root`; CLI `fid report export-pdf --json` with `--dry-run`; MCP generated). Serialise PDF deterministically: fixed object order and key order, no timestamps or host/user data, `/ID` = first 16 bytes of the resolved-report digest (both entries), no compression, embedded font subsets and images from the sibling modules, and the canonical `ExportMeta` (renderer `pdf` + version) in the metadata. Check painters first (`report.unsupported_block`, no file, nothing journaled). Write only through the `RPT.OUTPUT.META` export sink and journal one event with the resolved digest and receipt; dry run returns size and SHA-256 only. Acceptance: AC-1..AC-7 in `spec/rpt/output/pdf/write/NODE.md`. Constraints: CONSTITUTION §3.1 (local export is W1 `write_root`; leaving the machine goes only through `egress.send@1`), C7 (no network), §8.

## Open questions

- **No compression (maintainer decision, 2026-12-13).** The bracket report has 120 KB. A compressor would have to give the same bytes for ever, so it is a decision of its own.
- The information dictionary is deprecated in PDF 2.0 in favour of XMP metadata. PDF/A needs XMP as well; both can come together.
- PDF/A (ISO 19005) conformance for archiving is likely wanted by regulated users [unverified]; it would add an output intent and XMP rules and is not required yet.
- **Set-up of a page that is left out (2026-12-23).** An export leaves out a page without blocks (REQ-RPT.MODEL.BIND.GEN-022), and REQ-009 refuses a set-up for a page that the report does not have. No command stores a page set-up in a project yet. When `report.set_page_layout@1` is connected, a set-up of a page that was left out has to be ignored, or it stops the whole export.

## Children

_Leaf: none._
