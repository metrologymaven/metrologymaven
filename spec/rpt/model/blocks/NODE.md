---
id: RPT.MODEL.BLOCKS
title: Content block types
level: 3
parent: RPT.MODEL
kind: module
status: split
phase: P1a
size: L
owners: []
claimed_by:
satisfies: [REQ-RPT.MODEL-001, REQ-RPT.MODEL-010, REQ-RPT.MODEL-012]
covers: [GOM.RPT.03, GOM.RPT.04, GOM.RPT.05, PCD.RPT.03, PW.RPT.03, SA.RPT.02, SA.RPT.04]
depends_on: [RPT.MODEL.DOC, RPT.MODEL.BIND, RPT.MODEL.FMT, RPT.STATS.TREND, CORE.STO]
uses_artifacts: [VIZ.VIEW.NAMED, VIZ.CAPTURE.SHOT]
cli: [fid report set-table-block, fid report set-chart-block, fid report set-view-block, fid report set-text-block, fid report set-image-block]
mcp: [report_set_table_block, report_set_chart_block, report_set_view_block, report_set_text_block, report_set_image_block]
journal: [report.set_table_block@1, report.set_chart_block@1, report.set_view_block@1, report.set_text_block@1, report.set_image_block@1]
updated: 2026-12-23
---

# RPT.MODEL.BLOCKS: Content block types

## Purpose

The standard block kinds a report is built from, each with a versioned payload schema registered with the `RPT.MODEL.DOC` block-kind registry: text with bound fields, characteristic tables with column customisation, chart blocks, restorable 3D view blocks, images, and page header and footer. Blocks describe *what* to show; they never compute values (series come from `RPT.STATS` or `LVM`) and never fix position or style (`RPT.DESIGN`).

## Scope

**In:**
- `text` block with bound fields
- `table` block: columns chosen, ordered and renamed from ResultRecord fields and characteristic attributes; row filters by decision outcome and tag
- `chart` block: lays out a `ChartSeries` (trend, histogram, control chart, vector group plot) supplied by another node
- `view` block: stores a VIZ saved-view ID plus the snapshot image digest; restores the scene when opened
- `image` block stored by content digest
- `header` and `footer` blocks with page number, report ID and digest fields

**Out** (and which node owns it instead):
- Block envelope, IDs and registry (`RPT.MODEL.DOC`)
- Computing chart series (`RPT.STATS`); vector group computation (`LVM`)
- Saved-view storage and snapshot rendering (`VIZ.VIEW`, `VIZ.CAPTURE`)
- Ballooned-drawing block (`RPT.BALLOON`) and form-field blocks (`RPT.FORMS`)

## Requirements

- **REQ-RPT.MODEL.BLOCKS-001** Each block kind shall register a payload schema with a version number, and a payload that fails its schema shall be rejected by the registry.
- **REQ-RPT.MODEL.BLOCKS-002** A `table` block shall let the user choose, order and rename columns from ResultRecord fields and characteristic attributes, and shall store the column list in the block payload.
- **REQ-RPT.MODEL.BLOCKS-003** A `table` block shall support row filters by decision outcome and by tag, applied at generation time.
- **REQ-RPT.MODEL.BLOCKS-004** A `chart` block shall reference a `ChartSeries` by stable ID and chart type, and shall not compute any series value itself.
- **REQ-RPT.MODEL.BLOCKS-005** A `view` block shall store the VIZ saved-view ID and the snapshot image digest, and when the user opens the block the system shall restore the scene to that saved view.
- **REQ-RPT.MODEL.BLOCKS-006** If a `view` block's saved view no longer exists, then the block shall keep its stored snapshot and generation shall report warning `report.view_missing`.
- **REQ-RPT.MODEL.BLOCKS-007** An `image` block shall store its image by content digest, and an image larger than 50 MiB [unverified limit] shall be rejected with error `report.image_too_large`.
- **REQ-RPT.MODEL.BLOCKS-008** `header` and `footer` blocks shall offer page number, page count, report ID and resolved-report digest fields.
- **REQ-RPT.MODEL.BLOCKS-009** A `text` block's bound fields shall be resolved only through `RPT.MODEL.FMT` and shall never evaluate user text as an expression or instruction (CONSTITUTION C6).
- **REQ-RPT.MODEL.BLOCKS-010** A block kind whose payload holds values shall declare every value field in `value_fields`, and each such field shall hold a `value_binding@1` (record ID, record digest, field pointer, statement digest) and never a literal value, number or pre-formatted value text (`RPT.MODEL.DOC` refuses one with `report.value_literal_refused`). Chart blocks are out of this rule: their numbers come through series bindings (REQ-RPT.MODEL.BLOCKS.CHART-005).
- **REQ-RPT.MODEL.BLOCKS-011** When a block renders a bound value, it shall show the value text produced by `RPT.MODEL.FMT` from the resolved binding together with that value's own labels (`Claimed`, `DeclaredInput`, `UncharacterizedInput`) and markers, and shall never drop, merge or move a label from one value to another.
- **REQ-RPT.MODEL.BLOCKS-012** Block payloads shall hold no JSON numbers; integers shall be decimal strings (REQ-CORE.JRN-003), and a payload holding a JSON number shall be rejected by the registry.
- **REQ-RPT.MODEL.BLOCKS-013** When a report lists a scan comparison, it shall show a picture of the compared scan in the colours of its deviations without being asked, and a picture that cannot be made shall never stop the report.

## Interfaces

- **Offers:** block kinds `text`, `table`, `chart`, `view`, `image`, `header`, `footer`; commands `report.set_table_block@1`, `report.set_chart_block@1`, `report.set_view_block@1` (W2) that edit payloads.
- **Consumes:** block registry (`RPT.MODEL.DOC`), `ChartSeries` (`RPT.STATS.TREND` contract; LVM for vector group plots), saved views and snapshots (`VIZ.VIEW`, `VIZ.CAPTURE`).

## Decomposition hints

TABLE (table block and column model), CHART (chart block), VIEW (view block and restore), TEXT (text, image, header and footer blocks).

## Open questions

- Chart blocks are P1a in this node, but their main series source (`RPT.STATS`) starts in P1b; P1a can ship table, text, view and image blocks first.
- **Applied at split (2026-11-17, D-034):** `VIZ.VIEW` and `VIZ.CAPTURE` were code dependencies on an L3 surface, which CONSTITUTION §2.1 forbids for an L2 domain. The view block now reads NamedView and capture-manifest records as published artifacts (`uses_artifacts`) and returns the NamedView ID to the GUI, which performs the restore. Text and image editing commands were added (`set-text-block`, `set-image-block`) within the parent's `*-block` pattern.
- **CMPVIEW added (2026-12-23, D-138):** a picture that comes by itself for each scan comparison is another thing than a view that a person chose, so it is a leaf beside VIEW.
- **Applied at split:** `RPT.MODEL.BLOCKS.CHART` is phase P1b, as this node's earlier note proposed; P1a ships table, text, image, header, footer and view blocks.

## Children

| ID | Title | Satisfies | Covers |
|---|---|---|---|
| RPT.MODEL.BLOCKS.TABLE | Characteristic table block with column and row customisation (leaf) | 001 002 003 010 011 012 | GOM.RPT.04, PW.RPT.03, SA.RPT.04 |
| RPT.MODEL.BLOCKS.CHART | Chart block referencing ChartSeries (leaf, P1b) | 001 004 012 | GOM.RPT.05, PCD.RPT.03, SA.RPT.02 |
| RPT.MODEL.BLOCKS.VIEW | Restorable 3D view block (leaf) | 001 005 006 012 | GOM.RPT.03, PW.RPT.03 |
| RPT.MODEL.BLOCKS.CMPVIEW | Picture of every scan comparison (leaf) | 012 013 | GOM.RPT.03 |
| RPT.MODEL.BLOCKS.TEXT | Text, image, header and footer blocks (leaf) | 001 007 008 009 010 011 012 | PCD.RPT.03 |
