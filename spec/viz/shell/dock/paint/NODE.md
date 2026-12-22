---
id: VIZ.SHELL.DOCK.PAINT
title: Panel layout and painter for PanelUi nodes
level: 4
parent: VIZ.SHELL.DOCK
kind: task
status: leaf
phase: P1a
size: M
owners: []
claimed_by:
built_in: [fid-desktop]
satisfies: [REQ-VIZ.SHELL.DOCK-006]
covers: []
depends_on: [VIZ.SHELL.DOCK.HOST, VIZ.SHELL.THEME.TOKENS, VIZ.SHELL.A11Y.AXTREE]
side_effect: R0
determinism: D1
cli: []
mcp: []
journal: []
updated: 2026-12-22
---

# VIZ.SHELL.DOCK.PAINT: Panel layout and painter for PanelUi nodes

## Purpose

Turns the `UiNode` trees that panels emit through `PanelUi` into pixels: a dense layout of the dock tree and its panels, anti-aliased text from fonts the project owns, and a table of hit regions. The same code draws the OS window and the headless test frame, so a tested frame is the shown frame.

## Scope

**In:** dock-tree layout (splits, tab strips), panel layout (tree, table, list, button and chip rows, text), glyph rasterization and measuring, clipping and scrolling, hit regions, widget bounds for the accessibility tree, focus ring.
**Out:** OS windows, input events and presentation (`VIZ.SHELL.DOCK.WINDOW`); the 3D image inside a viewport slot (`VIZ.RENDER`); panel contents (`VIZ.SHELL.TREE`); complex-script shaping and IME (`VIZ.SHELL.A11Y.SPKIME`).

## Requirements

- **REQ-VIZ.SHELL.DOCK.PAINT-001** The painter shall take every colour from the active `ThemeTokens` and shall contain no literal colour.
- **REQ-VIZ.SHELL.DOCK.PAINT-002** When a dock tree is laid out in a window, the painter shall place every open panel inside the window with no overlap between panels.
- **REQ-VIZ.SHELL.DOCK.PAINT-003** When a table has several rows, the painter shall align the cells of each column to one left edge, and shall align a column of decimal numbers on the decimal separator.
- **REQ-VIZ.SHELL.DOCK.PAINT-004** If text is wider than its cell, then the painter shall end the drawn text with an ellipsis inside the cell, and the full text shall remain in the accessibility tree.
- **REQ-VIZ.SHELL.DOCK.PAINT-005** If a character has no glyph in the bundled fonts, then the painter shall draw a visible box in its place.
- **REQ-VIZ.SHELL.DOCK.PAINT-006** The painter shall report one hit region per drawn interactive widget, with the widget ID, its command and its visible rectangle, and none for a widget scrolled out of its panel.
- **REQ-VIZ.SHELL.DOCK.PAINT-007** When the same node trees, tokens, scale and window size are painted twice, the painter shall produce identical bytes.

## Acceptance criteria

- **AC-1** Given a source scan of the painter module, then no literal RGB colour is present.
- **AC-2** Given four panels docked in nested splits at 1280 × 800, then every panel rectangle lies inside the window and no two panel rectangles intersect.
- **AC-3** Given a table with values `12.0000`, `0.05` and `-0.012`, then the x position of the decimal separator is equal in the three rows within 1 px.
- **AC-4** Given a cell 60 px wide with a 200-character text, then the drawn text ends with an ellipsis inside the cell and the accessibility node holds the 200 characters.
- **AC-5** (error path) Given a character that no bundled font has, then the glyph drawn for it is not blank.
- **AC-6** Given a list of 100 rows scrolled by 50 rows in a panel that shows 10, then hit regions exist only for rows that intersect the panel, and each region lies inside the panel.
- **AC-7** Given two paints of one input at 100 % and at 150 % scale, then each pair is byte-identical, and the 150 % text height is 1.5 times the 100 % text height within 1 px.

## Design

- **Registry command(s):** none.
- **Data structures:** `Fonts`, `Canvas { width, height, rgba }`, `Hit { widget_id, panel, rect, command, selected }`, `Frame { canvas, hits, bounds, viewports }`.
- **Algorithm:** split the window rectangle by `DockTree` ratios; draw a tab strip per leaf; measure then place `UiNode` children by role; clip to the panel; glyph masks from `swash` cached by (font, glyph, size).
- **Errors:** `DesktopError::Font`, `DesktopError::Size`.
- **Determinism:** D1: `swash` outlines are floating point, so bytes are compared within one build only.
- **Performance budget:** a 1920 × 1080 frame with four panels under 16 ms in a release build [unverified].
- **Crate:** `fid-desktop` (module `paint`).

## Test fixtures

Panels built in the tests; `design/tokens`; the fonts of `crates/fid-report-pdf/assets/fonts` (original work of the project).

## Build prompt

> In crate `fid-desktop` (layer `app`), add module `paint`: lay out a `fid_shell::DockTree` in a window rectangle (splits by `ratio_bps`, a tab strip per leaf), lay out each panel's `UiNode` tree by role (trees, tables with aligned columns and decimal alignment, lists, wrapping rows of buttons and chips, text), and paint it into an RGBA8 canvas with colours only from `ThemeTokens` and text rasterized by `swash` from the project's report fonts. Clip and scroll per panel, end clipped text with an ellipsis, draw a box for a missing glyph, and return hit regions and widget bounds. Tests AC-1..AC-7 of spec node VIZ.SHELL.DOCK.PAINT. Rules: CONSTITUTION §8 (no `unsafe`, `unwrap`, `expect` or `panic` in shipped code).

## Open questions

- The design tokens name IBM Plex Sans and Inter. Neither is in the repository and `OFL-1.1` is not on the licence allowlist, so the painter uses the project's own report fonts until the owner decides.

## Children

_Leaf: none._
