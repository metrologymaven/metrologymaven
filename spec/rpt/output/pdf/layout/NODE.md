---
id: RPT.OUTPUT.PDF.LAYOUT
title: Page layout engine with page breaks and continuation headers
level: 4
parent: RPT.OUTPUT.PDF
kind: task
status: leaf
phase: P1a
size: M
owners: []
claimed_by:
satisfies: [REQ-RPT.OUTPUT.PDF-002]
covers: [GOM.RPT.06]
depends_on: [RPT.OUTPUT.PDF.TEXT, RPT.MODEL.BIND.GEN]
uses_artifacts: [RPT.DESIGN.PAGE, RPT.DESIGN.PLACE, RPT.DESIGN.STYLE]
side_effect: R1
determinism: D0
cli: []
mcp: []
journal: []
updated: 2026-12-13
---

# RPT.OUTPUT.PDF.LAYOUT: Page layout engine with page breaks and continuation headers

## Purpose

Turns a `ResolvedReport` into positioned pages: page size and body area, block placement (designer frames when present, otherwise top-to-bottom flow), text wrapping, table row heights, page breaks inside tables, repetition of header rows and identifying blocks on continuation pages, column groups for wide tables, and page-number fields. Its output is a display list in integer units that the PDF writer draws and that the designer preview (`RPT.DESIGN.PREVIEW`) shows, so preview and export cannot disagree.

## Scope

**In:** `PageLayout` display list (pages of boxes with text runs, and ruled lines, later images); page geometry from the report's page layout (default A4 portrait with 20 mm margins, the default of `RPT.DESIGN.PAGE`); flow layout and frame layout; table pagination with `repeat_header_rows` and `continuation_block`; column groups with `repeat_columns`; rows that stay together; the notes that explain the labels of values; page number and page count fill-in; overflow warnings.

**Out:** shaping and metrics (`RPT.OUTPUT.PDF.TEXT`); painting per block kind (`RPT.OUTPUT.PDF.DRAW`, `RPT.OUTPUT.PDF.CHART`); PDF bytes (`RPT.OUTPUT.PDF.WRITE`); editing frames and page formats (`RPT.DESIGN.PLACE`, `RPT.DESIGN.PAGE`, read here as data).

## Requirements

- **REQ-RPT.OUTPUT.PDF.LAYOUT-001** The layout engine shall compute all positions and sizes in integer µm with no floating point, and the same resolved report, style set and engine version shall give an identical display list on x86-64, ARM64 and wasm32.
- **REQ-RPT.OUTPUT.PDF.LAYOUT-002** When a block has a designer frame, the engine shall place it at that frame; otherwise it shall stack blocks in document order within the body area, starting a new page when the next block does not fit.
- **REQ-RPT.OUTPUT.PDF.LAYOUT-003** When a table does not fit in the remaining body area, the engine shall break it between rows, and on every continuation page shall repeat its first `repeat_header_rows` rows and its `continuation_block`, if any.
- **REQ-RPT.OUTPUT.PDF.LAYOUT-004** When a table has a column-repetition slot with more columns than `max_columns_per_group`, the engine shall lay out successive column groups, each repeating the `repeat_columns`.
- **REQ-RPT.OUTPUT.PDF.LAYOUT-005** If a text or a table row is higher than the body area, then the engine shall continue it on the next page, so that nothing is lost.
- **REQ-RPT.OUTPUT.PDF.LAYOUT-006** After pagination, the engine shall fill every page-number and page-count field so that page n of m is correct on every page.
- **REQ-RPT.OUTPUT.PDF.LAYOUT-007** If the content of a designer frame is higher than the frame, then the engine shall clip it and report warning `report.block_overflow` naming the block.
- **REQ-RPT.OUTPUT.PDF.LAYOUT-008** The engine shall show every value with its unit, its markers and a sign for its labels, and explain the signs in notes: on each page of the table if they take at most a quarter of it, else once after the block.
- **REQ-RPT.OUTPUT.PDF.LAYOUT-009** If a block cannot be laid out, then the engine shall fail with `report.unsupported_block` naming the first such block.
- **REQ-RPT.OUTPUT.PDF.LAYOUT-010** If the report needs more than 5 000 pages, then the engine shall fail with `report.too_many_pages`.

## Acceptance criteria

- **AC-1** Given fixture `fixtures/rpt/model/golden/bracket_3stage.resolved.json`, when laid out on x86-64, ARM64 and wasm32, then the canonical display lists are byte-identical and equal `fixtures/rpt/output/layout/bracket_3stage.layout.json`.
- **AC-2** Given a table of 500 rows and a footer with page number and page count, when laid out, then every page starts with the titles of the table, and the footers read "Page n of m" correctly.
- **AC-3** Given a table of 12 columns that do not fit next to each other, when laid out, then groups of columns come below each other and each repeats the first column.
- **AC-4** Given a text and a table row that are higher than a page, when laid out, then they go on on the next pages and all their words are there in order.
- **AC-5** Given a report with designer frames, when laid out, then each framed block's box equals its frame converted exactly from 0.01 mm to µm, and a block that is higher than its frame gives `report.block_overflow`.

## Design

- **Input:** the canonical JSON of the resolved report, not its Rust type: `fid-report` needs a database, and this crate also runs on wasm32 (AC-1). The page set-up is a plain struct in 0.01 mm with the fields of `RPT.DESIGN.PAGE`.
- **Data structures:** `Layout { pages: Vec<LaidPage { width, height, boxes: Vec<LaidBox { block, rect, clip, items }> }>, warnings }`; `Item` is a line of shaped text at its baseline or a filled rectangle. A painter draws items and knows nothing of tables.
- **Tables by stage:** four rows for each characteristic (measured, deviation, uncertainty, decision) and one column for each stage, because four columns for each stage do not fit on A4 with several stages. The four rows stay together. A name that two characteristics share is followed by the ID.
- **Columns:** as wide as their longest text up to 40 mm. Columns that do not fit come in further groups with the first columns repeated (three for a table by stage, else one).
- **Algorithm:** greedy pagination in document order and greedy line breaking at UAX 14 opportunities. A word wider than its line is broken between characters. A heading needs 40 mm below it. Headers and footers are laid out after the pages are counted; their height is taken before, with the widest numbers.
- **Errors:** `report.unsupported_block`, `report.layout_invalid`, `report.resolved_invalid`, `report.too_many_pages`; warnings `report.block_overflow` and `report.glyph_missing`.
- **Determinism:** D0.
- **Performance budget:** lay out 50 pages with 20 images in under 3 s. Measured on 2026-12-13 without images: 5 pages in 50 ms in a debug build.
- **Crate:** `fid-report-pdf` (module `layout`).

## Test fixtures

Golden display list `fixtures/rpt/output/layout/bracket_3stage.layout.json`, recorded by the test (`FID_BLESS`) and checked by rules that do not know how it was made: nothing outside of the margins, no two texts touch, every value there as often as in the report. Resolved fixtures from `RPT.MODEL.BIND.GEN`. CC-BY-4.0.

## Partial build (not marked built)

Texts, headers, footers, tables and frames are laid out. Open before this node counts as built:

- `repeat_header_rows`, `continuation_block`, `max_columns_per_group` and `repeat_columns` are settings of the template, and a resolved report does not carry them. Titles are always repeated, an identifying block is not (REQ-003), and columns are grouped by their width instead of their number (REQ-004). The generator has to write them first (`RPT.MODEL.BIND.GEN`).
- Images, views, drawings, charts and form fields are refused. They need a `Measure` per kind from `RPT.OUTPUT.PDF.DRAW` and `.CHART`.
- Tables by run or element, and template tables without a repeated row, are refused, as in `RPT.OUTPUT.SHEET.CELL`.
- The generator never writes a frame yet. They are read as integers of 0.01 mm from the corner of the body, as `RPT.DESIGN.PLACE.FRAME` stores them.
- Without a report ID the generator leaves headers and footers empty.

## Build prompt

> In crate `fid-report-pdf`, module `layout`: integer-µm page layout of a resolved report into a display list, shared later with the designer preview. Page geometry from the report's page layout (0.01 mm units, converted exactly) or its default; framed blocks at their frames, others stacked in document order; tables break between rows and repeat their titles; columns that do not fit come in groups with the first columns repeated; texts and rows higher than a page continue; only a frame clips, with `report.block_overflow`; page n of m after pagination; labels as signs with notes. No floating point. Acceptance: AC-1..AC-5 in `spec/rpt/output/pdf/layout/NODE.md`. Constraints: CONSTITUTION §4 determinism, §8.

## Open questions

- **Nothing is clipped in the flow (maintainer decision, 2026-12-13).** The node asked to clip a text or a row that is higher than a page. An inspection report must not hide a part of its content, so it continues instead. Only a frame, whose size a person chose, clips.
- The IDs of result records are not shown, only those of stages. They are in the resolved report. Whether a printed report needs them is open.
- Designer data (`RPT.DESIGN.PAGE`, `PLACE`, `STYLE`, P1b) is read from the report document as data; in P1a, without the designer, defaults apply.

## Children

_Leaf: none._
