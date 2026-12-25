---
id: RPT.BALLOON.AUTO.PARSE
title: Deterministic dimension and GD&T callout parser
level: 4
parent: RPT.BALLOON.AUTO
kind: task
status: leaf
phase: P1a
size: M
owners: []
claimed_by:
built_in: [fid-report]
built_pr: 811
satisfies: [REQ-RPT.BALLOON.AUTO-002]
covers: []
depends_on: [RPT.BALLOON.AUTO.TEXT, GDT.CHAR.MODEL.TYPES, KRN.NUM.KDEC]
side_effect: R0
determinism: D0
cli: []
mcp: []
journal: []
updated: 2026-12-14
---

# RPT.BALLOON.AUTO.PARSE: Deterministic dimension and GD&T callout parser

## Purpose

Groups nearby PDF text runs (`TextRun`) into spatial callout clusters and deterministically parses engineering drawing requirements—linear, diameter, radius, angle, symmetric/bilateral/limit tolerances, basic dimensions, count prefixes (`4X`), thread/chamfer notes, and GD&T feature control frames—preserving exact authored decimal strings without binary floating-point rounding and keeping full bounding-box provenance back to the sheet.

## Scope

**In:**
- Pure, zero-I/O grouping of `TextRun`s into lines: pieces of one word, what stands next to each other, deviations or limits on top of each other, the compartments of a drawn frame, and the second and third line of a hole callout
- Deterministic grammar parser for:
  - Linear, diameter (`Ø`), spherical diameter (`SØ`), radius (`R`, `SR`), angle (`°`), chamfer (`C` / `×45°`), square (`□`), depth (`↧`), and repeat counts (`4X`)
  - Symmetric (`±0.015`), bilateral (`+0.018 / -0.000`), and limit (`11.985 - 12.015`) tolerances, `MAX` / `MIN` and fits (`H7`)
  - Basic dimensions (`[25.00]`) and reference dimensions (`(10.0)`)
  - Feature control frames (`⌖`, `⏥`, `○`, `⌭`, `⟂`, `∥`, `∠`, `⌓`, `⌒`, `↗`, `⌰`, `◎`, `⌯`, material modifiers `Ⓜ`/`Ⓛ`, primary/secondary/tertiary datum labels `A|B|C`)
  - Threads and surface texture: recognised, not taken apart
- Title-block unit and default-tolerance-block detection (hinted as untrusted metadata requiring human confirmation)
- Exact authored decimal preservation (`KRN.NUM.KDEC` string validation, never `f64` round-trip)
- Qualitative confidence word (`high`, `medium`, `low`) with structured reason codes

**Out** (and which node owns it instead):
- PDF decoding (`RPT.BALLOON.AUTO.TEXT`)
- Draft-branch proposal creation and OCR candidate ingestion (`RPT.BALLOON.AUTO.PROPOSE`)
- Characteristic creation and GDT rule evaluation (`RPT.BALLOON.CHAR`, `GDT`)

## Requirements

- **REQ-RPT.BALLOON.AUTO.PARSE-001** The parser shall deterministically group adjacent text runs and parse linear, diameter, radius, angle, tolerance (±, bilateral, limit) and GD&T feature control frame callouts into typed `ParsedCallout` records carrying exact authored decimal strings.
- **REQ-RPT.BALLOON.AUTO.PARSE-002** Every `ParsedCallout` shall retain the merged integer 0.01 mm `SheetRect`, the constituent `TextRun` IDs, the raw `UntrustedText` source string and a qualitative confidence word (`high`, `medium`, `low`) with reasons.
- **REQ-RPT.BALLOON.AUTO.PARSE-003** Authored numeric strings (e.g., `"12.000"`, `"+0.018"`, `"0.000"`) shall be preserved verbatim with their trailing zeros and never converted through binary floating point during parsing.
- **REQ-RPT.BALLOON.AUTO.PARSE-004** Title-block or general-note text that is not a valid requirement callout shall be excluded from characteristic candidates (or tagged `note_only`) rather than misparsed as a dimension.
- **REQ-RPT.BALLOON.AUTO.PARSE-006** If a part of a callout is missing, cannot be read or can be read in two ways, then the parser shall leave the value empty or give the callout the confidence `low`, with a reason code.
- **REQ-RPT.BALLOON.AUTO.PARSE-007** If a text right next to a callout may belong to it and is not used, then the parser shall give the callout the confidence `low` with the reason `text_nearby`.
- **REQ-RPT.BALLOON.AUTO.PARSE-005** Given identical texts, boxes and lines of a sheet, the parser shall produce byte-identical output across platforms (D0).

## Acceptance criteria

Every case of `fixtures/rpt/balloon/auto/callouts_corpus.json` states its texts, their places and the complete expected result. The meaning of each text is written down by hand, from the drawing standards and not from the parser.

- **AC-1** Given the corpus (over 100 callouts of all supported forms, 75 unclear ones, 69 notes and 169 layouts), when parsed, then every case gives exactly its expected result, and every decimal string keeps its trailing zeros.
- **AC-2** Given stacked deviations (`"12.000"`, `"+0.018"`, `"-0.000"` at adjacent places, in each of the four text directions), then they merge into one `ParsedCallout` with nominal `"12.000"`, upper `"+0.018"`, lower `"-0.000"` and a single union `SheetRect`.
- **AC-3** Given an ambiguous or partly hidden callout, then it is `low` with a reason code (e.g., `missing_unit`, `ambiguous_tolerance`) or a note, and no number is in the result that is not in the text. Given `fixtures/rpt/balloon/auto/drawn_frames.pdf` (193 frames in several sizes, drawn as cells, as one path, as single lines, as thin areas, as two rows in one box or only between two lines), then exactly the frames whose text has all that is drawn in them are not `low`: a missing letter, a modifier or a diameter sign drawn as lines (also in the space between two words of one text), a compartment without a text, a last compartment that no line closes, and a row without walls make it `low`; a leader line, a view with many lines beside the frame, an area behind the text, letters drawn over their own text and an edge that is not drawn do not. This also holds when any one character of any corpus text is left out, doubled or replaced.
- **AC-4** Given title-block texts (`"DRAWN BY"`, `"SCALE 1:1"`, `"REV C"`, dates, weights, materials), then none is emitted as a characteristic candidate.
- **AC-5** Given any runs and boxes, then every run is in exactly one line of the result, and the result does not depend on the order of the boxes.
- **AC-6** Given `fixtures/rpt/balloon/auto/vector_bracket.pdf`, when its extracted text is parsed, then its 15 callouts are found, each on its own and as drawn.

## Design

- **Registry command(s):** none (pure library called by `RPT.BALLOON.AUTO.PROPOSE`).
- **Function:** `parse_sheet(map: &DrawingTextMap, drawn: Drawn { segments, words, complete }, given: Option<Unit>) -> ParsedSheet { callouts, notes, stated_unit }`. `drawn` has the lines of the sheet and the places of the words in each text, as the extraction gives them. `given` is the unit the caller knows the drawing to have.
- **Callout:** `ParsedCallout { requirement, count, unit: (Unit, UnitSource)?, confidence, reasons, raw_text, bbox, run_ids }`. `requirement` is a `Dimension { form, toleranced, nominal, upper, lower, fit, chamfer_angle }`, a `Frame { symbol, tolerance, zone, modifiers, datums }` with `symbol` in the kinds of `GDT.CHAR.MODEL.TYPES`, or `Other` (thread, surface texture), which only says what it is. Numbers are decimal texts as written. Two things are made uniform: a digit 0 before a leading point, and a point for a decimal comma. `±0.1` gives `+0.1` and `-0.1`. One line can hold several requirements (`Ø6.6 THRU ⌴ Ø11 ↧ 6.8`); they share text, place and count.
- **Notes:** every line that gives no callout is a `DrawingNote` with the tag `note_only`, `units` or `general_tolerance`. So no text is dropped, and the caller can show what was not used. The general tolerances are not read: a person has to.
- **Units:** a unit written in the callout wins, then `given`, then the one that a note on the sheet states (`DIMENSIONS ARE IN MM`; other words between give none, and `DIMENSIONS IN [ ] ARE IN MM` gives both units, because it says that there are two). The last is marked `sheet` and needs a person's confirmation. Without any the callout is `missing_unit`; if the sheet states another unit than the one used, it is `unit_conflict`. A unit that stands only at the tolerance counts for the nominal too, but the callout is `unit_conflict` if that unit is µm (`12.0 ±50 µm`) or not the one that is given or stated (`12.0 ±.001"` on a drawing in mm).
- **Lines (`layout`):** each run is turned so that it reads from left to right; runs at other angles than quarter turns are not joined with any other. Then, with limits in parts of the letter height: (1) runs that touch become words; (2) two signed deviations, or two numbers on top of each other, become one part; (3) parts on one level become a line, within 1.2 letter heights or, across compartments of one drawn frame, 5, but not a number after another one outside of a frame, unless it is a `0` deviation, a number of places or a depth; (4) a line that begins with `⌴`, `⌵` or `↧` goes on with the line above it. Two numbers on top of each other are limits only if the larger one is on top, they have the same number of decimals and they differ by at most 10 %. A third number that could be a limit of one of them rules it out. So rows of a table do not become tolerances. `↧` goes on only with a line of a hole.
- **Text nearby:** a text on a line of its own that is no callout and has a count, a deviation, a depth or `TYP` in it, or is short and has a number, a modifier or a word such as `REF` or `MAX` (`THRU 4 PLACES`, `(+0.1/0)`, `(H7)`, `Ⓔ`), is not joined with the callout next to it (at most 1 letter height above or below, 2 beside). The callout is `low` with the reason `text_nearby`. The same holds for a depth, a value in brackets, two numbers on top of each other that are no limits by the rule above, one length in two units (`25.4 ±0.1` over `1.000 ±0.004`), and a dimension in a box or with bars under a frame, which may be a row of it. `SECTION A-A`, `SCALE 2:1` and the letter of a datum say nothing about a callout. A slanted text is compared with the others of the same angle, along its own direction. A frame without a count takes the one of the dimension above it, also through other frames (`count_from_above`); if that line has text that could not be read, or a text next to it that may be its count, the frame is `low`.
- **Boxes:** a drawn box that fits a dimension tightly makes it basic, with the reason `drawn_box`, because the cell of a table looks the same. Cells give the compartments of a frame; if it is drawn with single lines, they are worked out from the lines around its symbol. A frame is compared with the lines drawn around it (`frame`), because a letter that is drawn as lines is not in the text. The next level lines above and below the texts bound its row; upright lines over at least four fifths of the row are its walls; compartments lie side by side between walls and have a line above and below. The frame is `low` (`unparsed_text`) if their number is not that of the symbol, the tolerance and the datums together, if there are lines above and below but no compartments, if these two lines go on past the last wall, or one of them does and there is another wall further on, if a line or a curve lies in the row and neither on a word nor on a wall, or if not all lines of the sheet are known. Only lines from the beginning to the end of the row count; the lines above and below say how far it goes. To be taken for such a line, one has to be longer than the font is high; shorter ones count where they continue it, because the compartment of a single letter can be narrower than that. Without lines between them, bars in the text must separate the compartments. Without any lines around it, a frame on a sheet with a picture is always `low`: its lines are in the picture, and a letter that was not read there leaves no trace. An image inside a compartment that also has a text is not noticed. A frame is also `low` (`ambiguous_letter`) if a letter has a box of its own that is lower than the one around another text of the frame: it is a modifier in a circle that is drawn, not a datum.
- **Grammar:** a hand-written reader over tokens. A line has to be one of the known forms from its first character on, or it is a note. Text left over after a requirement makes it `low`. A digit that touches an unknown character is not read as a number, because it may be part of a longer one. At most 12 requirements are read from one line.
- **Two readings:** limits on one line that are more than 10 % apart or have different numbers of decimals are `low`, because `25.40/1.000` is one value in two units. A second value in brackets is the first one in another unit (`dual_dimension`) only if one is 25.4 times the other, to within one in the last digit of each; that also says which is in inches. If not, the callout is `low`. A whole number alone is `bare_integer`, also in brackets or a box. `⌒ 25.4` without datum or compartments may be the length of an arc (`ambiguous_symbol`). A fit has a class of ISO 286 (`X` is left out, it is more often a times sign); the grade has to be 5 or more, after `Ø` M and R give one only with the grade 7 and A, B and C only from 9 on (`Ø5.0 M6` is a thread, `Ø40 R6` has a radius), and without `Ø` only the capitals H, J, JS, N and P and the small letters do (`25 R5` may be two callouts, `5 B2` a zone); a pair such as `H7/g6` always is one, and `6061 T6` is a note. Where bars or cells divide a frame, there is one datum in each compartment and none in that of the tolerance; a datum of two letters has the same letter twice, so `CZ` or `MD` is none.
- **Confidence:** the worst of the reasons; `high` if there is none or only `stacked_tolerance`. `missing_tolerance` is `medium`: the general tolerance applies, and the parser does not know it. There is no score.
- **Symbols:** Unicode, and the `%%c`, `%%d` and `%%p` codes. A bare `M` or `L` in a frame counts as the modifier only in parentheses or where bars or cells show that it is not a datum.
- **Errors:** none of its own. Reasons are attached to each callout. Never panics on any text or coordinates.
- **Determinism:** D0 (integers and strings, ordered maps only).
- **Performance budget:** 500 text runs parsed in < 10 ms [not measured in a release build; 16 ms in a debug build on the development machine]. At most 128 neighbours and 512 boxes are looked at for each text, and at most 2 048 long level lines near each frame, 2 048 short ones at its edges and 2 048 lines in its row, and 2 million kept lines and 50 million comparisons for a sheet; with more, frames are `low`. So 50 000 runs, the most that extraction gives, take seconds in a debug build, also when all lie in one place.
- **Crate:** `fid-report` (module `balloon::auto_parse`).

## Test fixtures

`fixtures/rpt/balloon/auto/callouts_corpus.json`, written by `make_corpus.py` next to it (CC-BY-4.0); `drawn_frames.pdf` and `drawn_frames.json`, written by `make_fixtures.py`; `vector_bracket.pdf` of `RPT.BALLOON.AUTO.TEXT`.

## Build prompt

> In crate `fid-report`, add pure module `balloon::auto_parse`: cluster spatially adjacent `TextRun`s (integer 0.01 mm `SheetRect` proximity scaled by font height, handling stacked bilateral tolerances and FCF compartments) and parse engineering callouts (linear, diameter, radius, angle, repeat counts `NX`, symmetric `±`, bilateral `+a/-b`, limit `lo-hi`, basic/reference dims, and GD&T FCFs with modifiers and datum refs) into `ParsedCallout` records. Preserve all decimal strings verbatim (never binary float), retain merged `SheetRect` and raw `UntrustedText`, exclude title-block noise, and emit a qualitative confidence word (`high`/`medium`/`low`) with reason codes. Pure D0, `BTreeMap` only, no I/O. Tests AC-1..AC-6 with `callouts_corpus.json`. Rules: CONSTITUTION §8 (no panic, no `unsafe`, no `unwrap`/`expect`), C6.

## Open questions

- **Symbol fonts:** many CAD systems write the GD&T symbols with a font of their own, in which a position symbol is the letter `j`. `TextRun` does not name the font, so such a symbol cannot be told from a letter, and the frame becomes a note. `RPT.BALLOON.AUTO.TEXT` has to give the font, or map these glyphs to Unicode, before this parser can read them.
- The corpus is synthetic. How well the parser does on real drawings is not measured: that needs drawings with a licence that lets us keep them and with known requirements.
- Composite frames: two frames on top of each other are read as two callouts. Whether they are one characteristic is for `RPT.BALLOON.AUTO.PROPOSE` or the person to say.
- A count, a fit or a tolerance on a line of its own is only reported, not read. Joining `4X` or `4 PLACES` to the callout would spare the person a step.
- The surface value `3.2` next to a symbol that is drawn with lines is read as a dimension, `medium`.
- A letter in a drawn circle next to a dimension (`12.0 ±0.1 Ⓔ`) is only a text nearby, and if the letter is drawn too, nothing shows it: only frames are compared with the lines.
- Aligned parallel dimensions that are closer than one letter height are both `low`, though a person sees two.
- Flag notes, hole tables and weld symbols are not read.

## Children

_Leaf: none._
