---
id: RPT.BALLOON.BLOCK
title: Ballooned-drawing report block
level: 3
parent: RPT.BALLOON
kind: feature
status: leaf
phase: P1a
size: M
owners: []
claimed_by:
built_in: [fid-report]
built_pr: 817
satisfies: [REQ-RPT.BALLOON-009]
covers: []
depends_on: [RPT.BALLOON.REG, RPT.BALLOON.SHEET, RPT.BALLOON.AUTO.TEXT, RPT.MODEL.DOC, RPT.MODEL.FMT, RPT.DESIGN.PLACE.FRAME]
uses_artifacts: [UX.REPORT]
side_effect: W2
determinism: D0
cli: [fid report set-drawing-balloon]
mcp: [report_set_drawing_balloon]
journal: [report.set_drawing_balloon@1]
updated: 2026-12-23
---

# RPT.BALLOON.BLOCK: Ballooned-drawing report block

## Purpose

A report block kind `drawing` that shows one drawing sheet, or a cropped region of it, with its balloons drawn at their stored sheet coordinates and optionally marked with each characteristic's decision outcome. FAI packages and general reports include it so readers can find every form 3 row on the drawing. The block stores only references (sheet ID, crop, styling options); balloon numbers and positions are resolved from the register at generation time.

## Scope

**In:**
- Block kind `drawing` (version 1) with its payload and the checks on it
- Command `report.set_drawing_balloon@1`, which sets the payload
- A pure resolver from the payload, the register, the sheets and the decisions to the content of the block: the reference to the sheet's image, the map from the sheet to the frame, and one vector balloon for each balloon in the region shown
- Outcome marks: colour role, symbol and word
- The size of the balloons on paper, as built-in values until `UX.REPORT` publishes a balloon style

**Out** (and which node owns it instead):
- Painting the content into PDF bytes or preview pixels (`RPT.OUTPUT.PDF`, `RPT.DESIGN.PREVIEW`)
- Block frame position and size on the page (`RPT.DESIGN.PLACE`)
- Balloon register and sheets (`RPT.BALLOON.REG`, `RPT.BALLOON.SHEET`)
- Decisions (`UNC.DEC`); the caller gives those of the generation head
- Calling the resolver when a report is generated (`RPT.MODEL.BIND.GEN`): not wired yet, see Open questions

## Requirements

- **REQ-RPT.BALLOON.BLOCK-001** The resolver shall place each balloon's anchor and label at its stored sheet coordinates mapped by the block's sheet-to-block transform, using integer arithmetic in 0.01 mm units with one half-even rounding per coordinate.
- **REQ-RPT.BALLOON.BLOCK-002** The resolver shall read balloon numbers from the register at the generation journal head, so that a renumbering is shown without editing the block.
- **REQ-RPT.BALLOON.BLOCK-003** When outcome marking is on, each balloon glyph shall carry its characteristic's outcome as a colour role and a symbol of `design/tokens/status.json` and a word of the `RPT.MODEL.FMT` catalogue, and a characteristic with no ResultRecord shall be marked `not evaluated`.
- **REQ-RPT.BALLOON.BLOCK-004** Balloon glyphs and leader lines shall be emitted as vector primitives separate from the sheet image, so that a PDF renderer can draw them as vectors.
- **REQ-RPT.BALLOON.BLOCK-005** When a crop region is set, the resolver shall include only balloons whose anchor lies inside the region and shall list the excluded balloon numbers in the content.
- **REQ-RPT.BALLOON.BLOCK-006** If the payload names a sheet that does not exist, or a crop region that is empty or outside the sheet bounds, then `report.set_drawing_balloon@1` shall fail with error `report.invalid_block_payload` and journal nothing.
- **REQ-RPT.BALLOON.BLOCK-007** The scale-to-fit transform shall preserve the sheet's aspect ratio and centre the sheet or crop region in the block frame.
- **REQ-RPT.BALLOON.BLOCK-008** If the anchor of a balloon is outside the frame at a fixed scale, then the resolver shall list its number as excluded with the reason `outside_frame`.
- **REQ-RPT.BALLOON.BLOCK-009** If the frame shows only a part of a balloon, then the resolver shall list its number as cut.
- **REQ-RPT.BALLOON.BLOCK-010** If the sheet is not ready or the crop is no longer inside it when the block is resolved, then the resolver shall fail with error `report.invalid_block_payload`.
- **REQ-RPT.BALLOON.BLOCK-011** If the anchor of a balloon is inside the frame but no part of the balloon itself is, then the resolver shall list its number as excluded with the reason `label_outside_frame`.
- **REQ-RPT.BALLOON.BLOCK-012** If the anchor of a balloon is not on the sheet, whose size may have changed since, then the resolver shall list its number as excluded with the reason `outside_sheet`.

## Acceptance criteria

- **AC-1** Given fixture `fixtures/rpt/balloon/ballooned_a3` (one A3 landscape sheet of 42000 × 29700 units, ten balloons, a 21000 × 14850 block frame), when the block is resolved, then every glyph anchor equals the stored anchor divided by 2 exactly, and ten glyphs are emitted in ascending number order; every other case of the fixture gives exactly its expected content.
- **AC-2** Given AC-1, when balloon 9 is renumbered to 11 and the block is resolved again at the new head, then the glyph that was 9 shows 11 and the block payload is unchanged.
- **AC-3** Given AC-1 with results C1 CONFORMS, C2 NONCONFORMS and no result for C3, when outcome marking is on, then glyphs 1–3 carry colour roles and symbols for CONFORMS, NONCONFORMS and `not evaluated`.
- **AC-4** Given a crop region covering the left half of the sheet, when resolved, then only balloons with anchors in that half appear and the rest are listed as excluded.
- **AC-5** (error path) When `fid report set-drawing-balloon --block <id> --sheet <unknown> --json` runs, then it fails with `report.invalid_block_payload` and the journal length is unchanged.
- **AC-6** (replay) Given the journal after AC-2, when replayed in exact mode, then the outcome is `IDENTICAL` and the resolved content digest is byte-identical.
- **AC-7** Given a crop closely around the anchor of balloon 1, whose label is far from it, when resolved, then the number 1 is listed with `label_outside_frame`; given an A3 sheet that was made smaller after balloons 6–10 were placed, then these are listed with `outside_sheet`.

## Design

- **Registry command:** `report.set_drawing_balloon@1(report, block, sheet, crop?: {x0, y0, x1, y1}, scale?: "1:2", outcome_marking?: bool, show_leaders?: bool) -> {block, kind, kind_version, payload}` (W2, one journal event; `--dry-run` is `preview_set_drawing_balloon`). It replaces the whole payload: what is left out gets its default (the whole sheet, fitted to the frame, without marks, with leaders).
- **Payload:** `{crop, outcome_marking, scale, sheet, show_leaders}`, all keys present. `crop` is null or a rectangle in 0.01 mm on the sheet with `x0 < x1` and `y0 < y1`. `scale` is null (fit) or a ratio as drawings state it, both numbers from 1 to 9999.
- **Map:** scale = the fixed scale, or min(frame_w / region_w, frame_h / region_h). The centre of the region goes to the centre of the frame. The map is kept exact as `x' = (num * x + dx) / den` and `y' = (num * y + dy) / den` in lowest terms, so that a coordinate is rounded once (half to even) and the renderer can place the image by the same map.
- **Content:** `{sheet, image, region, frame, transform, style, glyphs, excluded, cut}`. A glyph has `number`, `anchor`, `label`, `leader`, `half_width` and `outcome`. It is drawn as a line from anchor to label, over it a filled shape with its centre at the label, and the number in it. `excluded` holds `{number, reason}` with `outside_sheet`, `outside_crop`, `outside_frame` or `label_outside_frame`, the first that applies. `cut` holds the numbers of the balloons that the frame shows only in part. `image` is null for a PDF sheet; the renderer finds its page by the sheet ID. At a fixed scale the frame cuts the sheet off.
- **Balloon size:** radius 3.5 mm, type 8 pt, lines 0.25 mm, whatever the scale of the sheet, so that the numbers stay readable. Three digits fit in the circle; each further digit makes it 1.6 mm wider.
- **Outcome marks:** colour roles `status.*` and symbols `state.*` are those of `design/tokens/status.json`; the words are those of the `RPT.MODEL.FMT` catalogue.
- **Consumed interfaces:** `SheetInfo` from `RPT.BALLOON.SHEET`, the register's list from `RPT.BALLOON.REG`, `SheetRect` from `RPT.BALLOON.AUTO.TEXT`, `BlockFrame` from `RPT.DESIGN.PLACE.FRAME`, `BlockKind` and the report events from `RPT.MODEL.DOC`.
- **Errors:** `report.invalid_block_payload {field, reason}`, `report.not_found`, `report.bad_params`.
- **Determinism:** D0; integers only, ordered output.
- **Performance budget:** resolve a sheet with 2000 balloons in under 20 ms on reference hardware [a debug build on a desktop PC takes about 6 ms; not measured on reference hardware].
- **Crate:** `fid-report` (module `balloon::block`).

## Test fixtures

- `fixtures/rpt/balloon/ballooned_a3`: synthetic sheets and balloons with the expected contents, computed with fractions by the independent generator `make_fixture.py` next to it, CC-BY-4.0.

## Build prompt

> In crate `fid-report`, module `balloon::block`, implement report block kind `drawing` (version 1) and the command `report.set_drawing_balloon@1` (W2, one journal event, `--json`, `--dry-run`; CLI `fid report set-drawing-balloon`, MCP name derived by the registry).
>
> Register the kind with the `BlockKind` trait of the report document model. Validate the payload: the sheet exists, the crop is non-empty and inside the sheet bounds, else fail with `report.invalid_block_payload { field }` and journal nothing. Write a pure resolver `resolve(payload, register_at_head, sheet_info, outcomes) -> DrawingContent`: rational scale-to-fit preserving aspect ratio and centring; coordinates in 0.01 mm integers, one half-even rounding per coordinate; balloon numbers read from the register at the generation head; glyphs sorted by number; balloons that are not shown listed as excluded with the reason; when outcome marking is on, each glyph gets a colour role and a symbol of the design tokens and a word of the formatter's catalogue, and characteristics without a result get `not evaluated`. Glyphs and leaders are vector primitives, never baked into the sheet image. Glyph sizes are built-in values.
>
> **Acceptance tests:** AC-1 to AC-7 (fixture `fixtures/rpt/balloon/ballooned_a3`), including exact replay giving `IDENTICAL`.
>
> **Constraints:** CONSTITUTION §8 (no panic, no `unsafe`, no `unwrap`/`expect`); no floating point; `BTreeMap` only, never std `HashMap`; the block never stores numbers or positions copied from the register. Do not implement PDF or raster painting. Spec: `spec/rpt/balloon/block/NODE.md`.

## Open questions

- **No handler yet:** nobody can run `report.set_drawing_balloon@1` from `fid`: `fid-compose` has no handler for it, and a call answers `handler not wired`.
- **Generation:** the generator of `RPT.MODEL.BIND.GEN` gives each block to a resolver that knows only values and records. It needs the register, the sheets and the block's frame before it can resolve a `drawing` block. Until then nothing but tests registers the block kind, and the command has no handler in the command line and MCP programs, so AC-5 is tested through the command's function.
- **A sheet that gets another size:** `RPT.BALLOON.SHEET` can restate the size of a scan and leaves the balloons where they were, so that they no longer point at their features. REQ-010 and REQ-012 notice only what is off the new sheet. The sheet node has to move the balloons with the scan, or refuse while there are any.
- **Precision:** `RPT.OUTPUT.PDF.DRAW` AC-3 wants the centre of a balloon within 1 µm. The places in the content are rounded to 10 µm, an error of up to 5 µm. Either the tolerance or the unit of the content has to change.
- Balloons can cover each other in a small frame, because their size does not change with the scale. The content does not report it.
- **Cross-domain:** rendering vector PDF sheet content to pixels (for preview and on-screen display) has no owner (raised in `IO.REG.PLUGIN.DRAW`). The resolver emits a sheet reference; for vector PDF sheets `RPT.OUTPUT.PDF` can embed the source page directly, but preview needs a page renderer.

## Children

_Leaf: none._
