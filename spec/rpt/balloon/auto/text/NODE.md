---
id: RPT.BALLOON.AUTO.TEXT
title: Bounded PDF text runs, sheet bounding boxes and display tiles
level: 4
parent: RPT.BALLOON.AUTO
kind: feature
status: leaf
phase: P1a
size: M
owners: []
claimed_by:
satisfies: [REQ-RPT.BALLOON.AUTO-001]
covers: []
depends_on: [RPT.BALLOON.SHEET.IMPORT, IO.REG.PLUGIN.DRAW]
side_effect: R1
determinism: D0
cli: [fid report extract-drawing-text]
mcp: [report_extract_drawing_text]
journal: [report.extract_drawing_text@1]
built_in: [fid-report]
built_pr: 815
updated: 2026-12-14
---

# RPT.BALLOON.AUTO.TEXT: Bounded PDF text runs, sheet bounding boxes and display tiles

## Purpose

Extracts vector text runs, their exact integer 0.01 mm sheet bounding boxes, and safe display raster tiles from imported 2D PDF drawing sheets (`RPT.BALLOON.SHEET`). This closes the two open gaps noted in `IO.REG.PLUGIN.DRAW` (PDF text extraction and on-screen display rasterisation) in a bounded, fail-closed, deterministic way without executing PDF actions or JavaScript.

## Scope

**In:**
- Command `report.extract_drawing_text@1` (R1, Activity Log only)
- Bounded PDF content-stream interpreter covering text state (`BT`/`ET`, `Tf`, `Tm`, `Td`, `TD`, `T*`, `Tj`, `TJ`, `ToUnicode` CMap) and vector stroke/path bounding boxes for callout boxes/frames
- Fonts as the file describes them: simple and composite fonts, `ToUnicode` and encoding maps, `/Encoding` with `/Differences`, the encoding of a Type 1 font program, width lists, and the published widths of the standard fonts
- Form XObjects, inline images, and the filters `FlateDecode` (with PNG predictors), `ASCII85Decode` and `ASCIIHexDecode`, one after the other
- Coordinate mapping from PDF user space through `/CropBox`/`/MediaBox`, `/Rotate` and `/UserUnit` into top-left origin integer 0.01 mm `SheetRect` bounds
- Typing every extracted string as `UntrustedText` (CONSTITUTION C6) with hard caps on runs per page (50 000) and string bytes (10 MiB per sheet)
- Bounded display-tile rasteriser hook (vector path + glyph tiles at configurable DPI, default 150 dpi, capped at 64 Mpx per sheet) for on-screen ballooning and cropped snippet previews

**Not read yet:** text in hidden layers is extracted like all other text; the character maps that a PDF only names (`UniGB-UCS2-H` and others for Chinese, Japanese and Korean) and the built-in encoding of compact (CFF) and TrueType font programs give unknown characters, as do the fonts in which letters are pictures; `LZWDecode` and encrypted files are refused.

**Out** (and which node owns it instead):
- Dimension and GD&T grammar parsing (`RPT.BALLOON.AUTO.PARSE`)
- Balloon proposal generation (`RPT.BALLOON.AUTO.PROPOSE`)
- PDF file structure validation and encryption checks (`IO.REG.PLUGIN.DRAW`)

## Requirements

- **REQ-RPT.BALLOON.AUTO.TEXT-001** When `report.extract_drawing_text@1` runs on a vector PDF sheet, the system shall return every visible text run with its `UntrustedText` content, font size in 0.01 mm, rotation in millidegrees and integer 0.01 mm `SheetRect` in sheet coordinates.
- **REQ-RPT.BALLOON.AUTO.TEXT-002** The extractor shall ignore PDF actions, JavaScript, forms and external references, and shall never allocate beyond bounded per-sheet run and memory caps (`limit_exceeded`).
- **REQ-RPT.BALLOON.AUTO.TEXT-003** When a PDF page contains only a raster image and zero vector text runs, the extractor shall return `text_runs: []` with `page_kind: raster_only` so callers can invoke optional OCR candidates.
- **REQ-RPT.BALLOON.AUTO.TEXT-004** Extracting text from the same PDF sheet bytes twice shall return byte-identical canonical JSON and identical `SheetRect` integers (D0).
- **REQ-RPT.BALLOON.AUTO.TEXT-005** The display-tile interface shall render a bounded RGBA8 crop for any requested `SheetRect` at up to 300 dpi for Proposal Inbox snippet review and sheet viewing.

## Acceptance criteria

- **AC-1** Given fixture `fixtures/rpt/balloon/auto/vector_bracket.pdf` (A3 landscape vector PDF with 12 dimensions and 3 GD&T frames), when `fid report extract-drawing-text --sheet <s1> --json` runs, then all 15 callout runs are extracted with `SheetRect` coordinates within ±5 units (0.05 mm) of the fixture ground truth.
- **AC-2** Given `fixtures/rpt/balloon/auto/scanned_only.pdf` (raster-only page), then `page_kind` equals `raster_only` and `text_runs` is empty.
- **AC-3** (error path) Given a hostile PDF with 100 000 synthetic text runs or nested stream bombs, then extraction fails closed with `limit_exceeded` and zero panics.
- **AC-4** Given two runs on `vector_bracket.pdf`, then the canonical JSON outputs are byte-identical.
- **AC-5** Given a page with `/Rotate` 0, 90, 180 or 270 (clockwise), whose box does or does not begin at the origin, then texts and frame boxes are at the places, and the texts at the angle, at which a viewer shows them; the same holds if `/Rotate` is inherited, a reference, a real number, negative or above 360. A value that is no multiple of 90 is no rotation.
- **AC-6** Given the files of `fixtures/rpt/balloon/auto/producers/`, written by seven other programs or font settings, then every line of text that MuPDF reads is extracted with the same characters, and its box agrees within 0.06 mm.
- **AC-7** Given a font that does not say what a code means, then that character is U+FFFD and the result has the warning `pdf_text_unreadable`; no character is guessed. This holds for an embedded font whose encoding is only in a font program that is not read (CFF, and TrueType unless the font says that it is not symbolic), for a font that the page does not have, for a name of an encoding that is not known, for control characters and characters of private use, and for the letters and digits of fonts of pictures (GDT fonts of CAD programs, Wingdings, Dingbats).
- **AC-8** Given text in nested form XObjects, then it is extracted where the forms are drawn; given forms that draw each other without end or ten times each over ten levels, then extraction ends with `limit_exceeded`.
- **AC-9** Given two numbers with a gap as narrow as pdfTeX (0.222 em) or Calibri (0.226 em) set it, then they are two words; given one number whose digits are spread by character spacing or placed one by one without a visible gap, then it is one word. Where numbers of `TJ` take back the character spacing, what is left of it is a gap everywhere, also between two characters without such a number. A gap counts as taken back, or as set by hand, only from 0.15 em on: two numbers that stand apart by equal character spacing and a smaller number are still one word.
- **AC-10** Given fonts, forms or graphics states that share a large object, then it is read once where that is possible, and extraction ends with `limit_exceeded` when the objects read need more than 64 MiB of memory for one or 256 MiB in all (estimated from their length, values and dictionaries), each counted every time it is read.

## Design

- **Registry command:** `report.extract_drawing_text@1(sheet: SheetId, include_frame_boxes?: bool) -> DrawingTextMap` (R1, MCP exposed, Activity Log only).
- **Data structures:** `SheetRect { x0: i64, y0: i64, x1: i64, y1: i64 }` (0.01 mm, top-left origin); `TextRun { id: u32, text: UntrustedText, bbox: SheetRect, font_h_cmm: i64, angle_mdeg: i32 }`; `DrawingTextMap { sheet: SheetId, page_kind: Vector | Mixed | RasterOnly, runs: Vec<TextRun>, frame_boxes: Vec<SheetRect>, warnings: Vec<String> }`.
- **Algorithm:** walk decoded PDF content streams with bounded operator count and stack depth; turn codes into characters by `ToUnicode`, else by the font's encoding, else U+FFFD; advance by the width of each character, character and word spacing and the numbers of `TJ`, where a visible gap of 0.15 em (in a narrow font three quarters of its space, but at least 0.08 em) is a space, and one of a whole em or a step back by half an em begins a new run; transform glyph origin and advance vectors by CTM × text matrix into top-left 0.01 mm integers with single half-even rounding; sort runs deterministically by `(y0, x0, id)`.
- **Lines:** for the parser and the placing of balloons the extraction also has the drawn lines, at most 300 000 for a sheet, and the places of the words in each text that has several, also at most 300 000, and says if there are more. Neither is in the result of the command. A curve is two lines through its middle. A path that is not painted has none, and neither has a filled rectangle of at least 1 mm by 1 mm, which is an area behind something.
- **Errors:** `report.not_found`, `report.limit_exceeded { limit }`, `report.pdf_malformed { at }`.
- **Determinism:** D0.
- **Performance budget:** 20-page vector engineering drawing extracted in < 1 s [unverified].
- **Crate:** `fid-report` (module `balloon::auto_text`).

## Test fixtures

`fixtures/rpt/balloon/auto/vector_bracket.pdf` and `scanned_only.pdf`: generated by a committed Python script (CC-BY-4.0); hostile seeds from `IO.CORP`. `producers/`: recorded files of other PDF writers with free fonts only, and `seen.json`, what MuPDF reads in them (`make_producers.py`). `glyphs.txt` in the crate: names, encodings and widths published by Adobe (`make_glyphs.py`).

## Build prompt

> In crate `fid-report`, add module `balloon::auto_text` implementing `report.extract_drawing_text@1` (R1, `--json`, MCP `report_extract_drawing_text`). Parse PDF content streams in bounded pure Rust (no JS/action execution, hard cap 50 000 runs and 10 MiB text per sheet) to emit `TextRun`s (`UntrustedText`, integer 0.01 mm `SheetRect` top-left origin, font height, rotation) plus optional callout frame boxes, classifying pages as `Vector | Mixed | RasterOnly`. Provide a bounded snippet/tile raster crop helper (up to 300 dpi, ≤ 64 Mpx/sheet) for Proposal Inbox previews and sheet display. Deterministic D0 output sorted by `(y0, x0, id)`. Tests AC-1..AC-8. Rules: CONSTITUTION §8 (no panic, no `unsafe`, no `unwrap`/`expect`), C6 untrusted text, no std `HashMap`.

## Open questions

- None blocking.

## Children

_Leaf: none._
