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

**In:** `PageLayout` display list (pages of boxes with text runs, and ruled lines, later images); page geometry from the report's page layout (default A4 portrait with 20 mm margins, the default of `RPT.DESIGN.PAGE`); flow layout and frame layout (later); table pagination with `repeat_header_rows` and `continuation_block`; column groups with `repeat_columns`; rows that stay together; the notes that explain the labels of values; page number and page count fill-in; overflow warnings.

**Out:** shaping and metrics (`RPT.OUTPUT.PDF.TEXT`); painting per block kind (`RPT.OUTPUT.PDF.DRAW`, `RPT.OUTPUT.PDF.CHART`); PDF bytes (`RPT.OUTPUT.PDF.WRITE`); editing frames and page formats (`RPT.DESIGN.PLACE`, `RPT.DESIGN.PAGE`, read here as data).

## Requirements

- **REQ-RPT.OUTPUT.PDF.LAYOUT-001** The layout engine shall compute all positions and sizes in integer µm with no floating point, and the same resolved report, style set and engine version shall give an identical display list on x86-64, ARM64 and wasm32.
- **REQ-RPT.OUTPUT.PDF.LAYOUT-002** When a block has a designer frame, the engine shall place it at that frame; otherwise it shall stack blocks in document order within the body area and continue on a new page where the room ends.
- **REQ-RPT.OUTPUT.PDF.LAYOUT-003** When a table goes on on another page, the engine shall repeat its titles there and, if the page starts within the rows of one characteristic, the name and the nominal of that characteristic.
- **REQ-RPT.OUTPUT.PDF.LAYOUT-004** When a table has a column-repetition slot with more columns than `max_columns_per_group`, the engine shall lay out successive column groups, each repeating the `repeat_columns`.
- **REQ-RPT.OUTPUT.PDF.LAYOUT-005** If a text or a table row is higher than the body area, then the engine shall continue it on the next page, so that nothing is lost.
- **REQ-RPT.OUTPUT.PDF.LAYOUT-006** After pagination, the engine shall fill every page-number and page-count field so that page n of m is correct on every page.
- **REQ-RPT.OUTPUT.PDF.LAYOUT-007** If the content of a designer frame does not fit into the frame, then the engine shall refuse the block with `report.unsupported_block` when it is a table, or a text with a value, a decision or a note about one, and otherwise clip it and report warning `report.block_overflow` naming the block.
- **REQ-RPT.OUTPUT.PDF.LAYOUT-008** The engine shall show every value with its unit, its markers and a sign for its labels, and explain the signs in notes: on each page of the table if they take at most a quarter of it, else once after the block.
- **REQ-RPT.OUTPUT.PDF.LAYOUT-009** If a block cannot be laid out, then the engine shall fail with `report.unsupported_block` naming that block.
- **REQ-RPT.OUTPUT.PDF.LAYOUT-010** If the report needs more than 5 000 pages, then the engine shall fail with `report.too_many_pages`.
- **REQ-RPT.OUTPUT.PDF.LAYOUT-011** The engine shall break a value or a decision only at a space.
- **REQ-RPT.OUTPUT.PDF.LAYOUT-012** When a characteristic has a name that another one has, or that a reader could not tell from another one, the engine shall show its ID with the name.
- **REQ-RPT.OUTPUT.PDF.LAYOUT-013** When the template of a table by stage asks for a column of characteristics that the report does not have, the engine shall say so in a note and report warning `report.column_absent`.
- **REQ-RPT.OUTPUT.PDF.LAYOUT-014** When the formatter found a value outside its limits, the engine shall add words that say on which side, and set the value and the name of its characteristic in bold.
- **REQ-RPT.OUTPUT.PDF.LAYOUT-015** When no result of a table by stage has an uncertainty, or none has a decision and all for the same reason, and every label of these decisions is with the values as well, the engine shall say so once in a note instead of in a row for each characteristic.
- **REQ-RPT.OUTPUT.PDF.LAYOUT-016** If a character has no glyph in the fonts, then the engine shall name it in a text on the first page, or on a page of its own at the end if the first page has designer frames, because a reader of the page does not see the warning.
- **REQ-RPT.OUTPUT.PDF.LAYOUT-017** When a table has no titles, the engine shall start it with its first row.
- **REQ-RPT.OUTPUT.PDF.LAYOUT-018** The text about characters without a glyph shall refer to the HTML export only for characters that the HTML export shows.
- **REQ-RPT.OUTPUT.PDF.LAYOUT-019** When a table by its payload asks for the look of a form, the engine shall draw a box around every cell, its heading in a bar, labels on a light ground, words for a missing value in grey, and marked cells in bold on a light ground; a table that does not ask for it shall be laid out as before.
- **REQ-RPT.OUTPUT.PDF.LAYOUT-020** The engine shall not split a form into groups of columns: it shall break a long text within its cell, and refuse the form if its values, which it does not break, need more than the width of the page.
- **REQ-RPT.OUTPUT.PDF.LAYOUT-021** When a table signs its texts itself, the engine shall show each note of its rows once below it, and refuse a table in which one sign could have two meanings.
- **REQ-RPT.OUTPUT.PDF.LAYOUT-022** The engine shall end no line within a number, between a number and its unit, or between two deviations that belong together, in any text, and refuse the block if the page has no room for them.
- **REQ-RPT.OUTPUT.PDF.LAYOUT-023** The engine shall break a word of up to 40 mm in a table, and of up to 25 mm in a title, only when the columns do not fit next to each other otherwise, and the longest words first.
- **REQ-RPT.OUTPUT.PDF.LAYOUT-024** The engine shall show the nominal value and both limits of every characteristic of a table by stage, whichever rows of results it leaves out.
- **REQ-RPT.OUTPUT.PDF.LAYOUT-025** The engine shall end a line within a word of up to 40 characters that has a digit only when its column has no room for the whole word.
- **REQ-RPT.OUTPUT.PDF.LAYOUT-026** If a value has no room, then the refusal shall name the column, the row and the value that needs the most room.
- **REQ-RPT.OUTPUT.PDF.LAYOUT-027** When a table says by `named` that its first two columns tell what a row is about, such as the characteristic and the stage, the engine shall repeat both in front of every group of columns.
- **REQ-RPT.OUTPUT.PDF.LAYOUT-028** The engine shall end no line within a number that is written with blanks between its thousands.

## Acceptance criteria

- **AC-1** Given fixture `fixtures/rpt/model/golden/bracket_3stage.resolved.json`, when laid out on x86-64, ARM64 and wasm32, then the canonical display lists are byte-identical and equal `fixtures/rpt/output/layout/bracket_3stage.layout.json`.
- **AC-2** Given a table of 500 rows and a footer with page number and page count, when laid out, then every page starts with the titles of the table, and the footers read "Page n of m" correctly.
- **AC-3** Given a table of 12 columns that do not fit next to each other, when laid out, then groups of columns come below each other and each repeats the first column.
- **AC-4** Given a text and a table row that are higher than a page, when laid out, then they go on on the next pages and all their words are there in order.
- **AC-5** Given a report with designer frames, when laid out, then each framed block's box equals its frame converted exactly from 0.01 mm to µm, a text without values that is higher than its frame gives `report.block_overflow`, and a table or a text with a value whose rows, words or notes the frame would cut fails with `report.unsupported_block`.
- **AC-6** Given a report with a value above its limit and no uncertainty, when `fid report export-pdf` writes it, then the value has the words "above max", and "Uncertainty of every value: not evaluated." is there once.
- **AC-7** Given a characteristic with a name in Chinese characters and no font for them, then the first page names the code points that boxes stand for.

## Design

- **Input:** the canonical JSON of the resolved report, not its Rust type: `fid-report` needs a database, and this crate also runs on wasm32 (AC-1). The page set-up is a plain struct in 0.01 mm with the fields of `RPT.DESIGN.PAGE`.
- **Data structures:** `Layout { pages: Vec<LaidPage { width, height, boxes: Vec<LaidBox { block, rect, items }> }>, warnings }`; `Item` is a line of shaped text at its baseline or a filled rectangle. A painter draws items and knows nothing of tables.
- **Tables by stage:** up to four rows for each characteristic (measured, deviation, and the uncertainty and the decision unless REQ-015 has them in a note) and one column for each stage, because four columns for each stage do not fit on A4 with several stages. The four rows stay together if they fit on a page. The titles are fixed, not those of the template's `columns`. The limits stand below the nominal value, as `min` and `max`. A column of characteristics that the resolved report does not have, such as the type, gives a note under the table; a template that asks for anything else, such as counts of outcomes, is refused.
- **Names:** one of printable ASCII and Latin-1 characters with single spaces, which no other characteristic has, stands alone. Every other name is followed by the ID, and all are if the template has the column `id`. The starter templates' `char_id` shows the name.
- **Forms:** members of a `resolved_table@1` payload: `form_look` (`band`, the heading; `widths`, percent of the body width for each column; one with a longer value gets more, and the others give way), `look` of a cell (`label`, `faint` or `marked`), `row_notes` (the notes of each row, each with its sign, `[a] ...`: the only source of the notes, which the PDF shows once below the table and the HTML and sheet exports in the row) and `none` (what a table without rows says). A text with `heading: true` is a heading. An `Item::Tone` sets the grey of what follows.
- **Columns** of a table that is no form: as wide as their longest text up to 40 mm. Columns that do not fit come in further groups with the first columns repeated (three for a table by stage, else one). If the repeated columns and one more do not fit, names and texts give way, down to 10 mm, but values do not: then the table is refused.
- **Algorithm:** greedy pagination in document order and greedy line breaking at UAX 14 opportunities. A word wider than its line is broken between characters, unless it is a number, a value or an identifier such as a serial number. Up to four headings stay with the first line or the first group of rows after them, or with its first line if they are higher than a page together. Headers and footers are laid out after the pages are counted; their height is taken before, with the widest numbers.
- **Errors:** `report.unsupported_block`, `report.layout_invalid`, `report.resolved_invalid`, `report.too_many_pages`; warnings `report.column_absent` and `report.glyph_missing`, each with its block.
- **Limits:** 5 000 pages, 1 MiB for one text and 100 MB of text to set or to repeat on further pages for one report, so that a small hostile file cannot keep the engine busy for long.
- **Determinism:** D0.
- **Performance budget:** lay out 50 pages with 20 images in under 3 s. Measured on 2026-12-13 without images: 5 pages in 50 ms in a debug build.
- **Crate:** `fid-report-pdf` (module `layout`).

## Test fixtures

Golden display list `fixtures/rpt/output/layout/bracket_3stage.layout.json`, recorded by the test (`FID_BLESS`) and checked by rules that do not know how it was made: nothing outside of the margins, no two texts touch, every value there as often as in the report. Resolved fixtures from `RPT.MODEL.BIND.GEN`. CC-BY-4.0.

## Partial build (not marked built)

Texts, headers, footers and tables are laid out. Open before this node counts as built:

- `repeat_header_rows`, `continuation_block`, `max_columns_per_group` and `repeat_columns` are settings of the template, and a resolved report does not carry them. Titles are always repeated, a template's identifying block is not, and columns are grouped by their width instead of their number (REQ-004). The generator has to write them first (`RPT.MODEL.BIND.GEN`).
- Images, views, drawings, charts and form fields are refused. They need a `Measure` per kind from `RPT.OUTPUT.PDF.DRAW` and `.CHART`.
- Tables by run or element, and template tables without a repeated row, are refused, as in `RPT.OUTPUT.SHEET.CELL`.
- Blocks with a designer frame are placed at it (REQ-002). A text without values that is higher than its frame is clipped with a warning. A table, or a text with a value, is refused.
- The type and other columns of characteristics are missing in the resolved report. Reports made before 2026-12-13 have no limits either, which a note says if the template asks for them.
- The warnings of the report itself are not on its pages. The caller has them.
- The table of a column group does not say which stage a number stands for: a group with many columns is split into several tables, and each counts from 1. The IDs tell.
- Without a report ID the generator leaves headers and footers empty.

## Build prompt

> In crate `fid-report-pdf`, module `layout`: integer-µm page layout of a resolved report into a display list, shared later with the designer preview. Page geometry from the report's page layout (0.01 mm units, converted exactly) or its default; blocks stacked in document order (framed blocks at their frames, later); tables break between rows and repeat their titles; columns that do not fit come in groups with the first columns repeated; texts and rows higher than a page continue, with the name of the characteristic repeated; values are broken only at spaces; page n of m after pagination; labels as signs with notes. No floating point. Acceptance: AC-1..AC-5 (AC-5 with the frames) in `spec/rpt/output/pdf/layout/NODE.md`. Constraints: CONSTITUTION §4 determinism, §8.

## Open questions

- **Nothing is clipped in the flow (maintainer decision, 2026-12-13).** The node asked to clip a text or a row that is higher than a page. An inspection report must not hide a part of its content, so it continues instead. A frame, whose size a person chose, is another matter (REQ-007).
- The IDs of result records are not shown, only those of stages. They are in the resolved report. Whether a printed report needs them is open.
- Designer data (`RPT.DESIGN.PAGE`, `PLACE`, `STYLE`, P1b) is read from the report document as data; in P1a, without the designer, defaults apply.
- **Not marked built (2026-12-22):** the points under "Partial build", and AC-1 has been run on x86-64 only.
- **What a frame may cut (2026-12-22):** REQ-007 and AC-5 used to let the engine clip every block. A cut table loses whole results, and a cut text can lose the note that says that a value is claimed or provisional, while the value stays. A reader of the page cannot see either, so the engine refuses both, and a person makes the frame larger.

## Children

_Leaf: none._
