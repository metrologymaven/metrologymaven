---
id: D-061
title: Status colours keep their hue families; status labels have their own APCA floor
status: accepted
raised_by: UX.TOKENS.STATUS review after PR 761
amends: [D-056]
blocks: []
decide_by: 2026-12-12
updated: 2026-12-12
---

# D-061: Status colours keep their hue families; status labels have their own APCA floor

**Status: ACCEPTED 2026-12-12, autonomous under founder delegation and D-052.** Amends `D-056` (one North Star target split in two).

## Question

The dark theme's status colours drifted out of their hue families in the PR 761 stack. NONCONFORMS went from red to `amber.250` (#ffcb93, OKLCH hue 68). STALE went from orange to `yellow.250` (#f8d700, hue 98), which sits in INDETERMINATE's yellow family. Should the colours or the contrast target change?

## Context

- The drift came from the North Star target `p2.tokens.min_apca_lc_text`. Its ratcheted baseline floor of Lc 75 (`benchmarks/baseline.json`) applied to every `text`-tagged pair in `design/tokens/pairs.json`, status labels included.
- On the dark surfaces (`neutral.900` #2d2f32 to `neutral.1000` #000000), a red that reaches Lc 75.6 has OKLCH chroma of at most 0.065 (#ffc7c0, a pale pink). An orange has at most 0.075 (#ffc9a9). So no saturated red NONCONFORMS can meet Lc 75 in dark, and meeting it pushed the palette to amber and yellow.
- Lc 75 is APCA's level for body text. Status labels are short words always shown with a glyph (UX.TOKENS.STATUS `cues`, UX.ICONS.CLASS). APCA puts content text that is not body text at Lc 60.
- The release gate is UX.TOKENS.CHECK's WCAG 2.2 contrast. It requires 4.5:1 for text and 7:1 in hc, and it does not change here. Every status colour below clears it (dark minimum 7.15:1).

## Options

| Option | For | Against |
|---|---|---|
| A. Keep Lc 75 for status labels and the amber/yellow dark palette | No target change | A NONCONFORMS that reads as a warning and a STALE in INDETERMINATE's hue. Users read colour first, so a nonconformance looks like a caution. |
| B. Retag status pairs from `text` to `large-text` in `pairs.json` | One-line change | Also lowers the WCAG release gate for them to 3:1, which is a real weakening |
| C. **Split the North Star target: body text keeps Lc 75; `sem.status.*` text pairs get their own target, floor Lc 60; restore hue-faithful dark colours** (Accepted) | Body-text floor unchanged; WCAG gate unchanged; NONCONFORMS red again | Status labels in dark sit at Lc 62 to 64 rather than 75; the glyph and word carry the rest |

## Decision

1. **Hue families.** NONCONFORMS is red (OKLCH hue about 15° to 35°). STALE is orange to amber (about 40° to 80°). INDETERMINATE stays yellow, and CONFORMS stays azure. These are advice, like UX.TOKENS.STATUS's hue-family note, and gate nothing. A future palette change that leaves its family needs a decision record.
2. **Dark bindings.** NONCONFORMS becomes `red.300` (#ffa69c, hue 26.7, chroma 0.107, Lc 62.3, WCAG 7.15:1). STALE becomes `amber.300` (#e9b869, hue 78.1, chroma 0.112, Lc 63.8, WCAG 7.37:1). Light, hc and floor already sit in their families and are unchanged.
3. **North Star.** `p2.tokens.min_apca_lc_text` now covers `text` pairs whose foreground is not `sem.status.*`; its baseline floor stays 75. A new CI-gated target, `p2.tokens.min_apca_lc_status`, covers `sem.status.*` text pairs, with floor and moonshot Lc 60.

## Consequences

The new dark palette passes every gate:

| Check | Required | Result |
|---|---|---|
| CIEDE2000 from CONFORMS (normal vision) | 20 | NONCONFORMS 49.0, STALE 42.5 |
| STALE from NONCONFORMS | 10 | 25.0 (was 18.9) |
| Neutral states from NONCONFORMS and STALE | 10 | at least 19.9 |

- The oracle's hue advice drops from five entries to three. The three left are the existing INDETERMINATE near-neutrals.
- `fid-design color-check --root design` passes with 0 findings, and every fixture generator's `--check` passes.
- `make_tokens.py` and every fixture tree derived from it are regenerated.
- `benchmarks/SCOREBOARD.md` and `scoreboard.json` are generated output that CI does not check. They still show 34 targets until the next `fid-northstar` run.

[unverified] Lc 60 for status labels comes from APCA's published guidance for content text. It has not been tested with this project's users or displays.
