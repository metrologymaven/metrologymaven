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
- On the dark surfaces (`neutral.900` #2d2f32 to `neutral.1000` #000000), a red (OKLCH hue 15° to 35°) that reaches Lc 75.6 has chroma of at most 0.066 (#ffc7c0 at hue 26.7, a pale pink). So no saturated red NONCONFORMS can meet Lc 75 in dark. That is what forced NONCONFORMS out of its family. STALE was not forced in the same way: an in-gamut amber such as #ffcc74 (hue 79.8, chroma 0.121) reaches Lc 75.7 and passes every guard. The move to `yellow.250` was a choice made in the same pass.
- APCA ties its levels to text size and weight. Lc 75 is the minimum for body text at about 18 px / 400 or 16 px / 500. Lc 60 is the minimum for content text at about 24 px / 400, 21 px / 500 or 16 px / 700. The shipped status words are smaller: the shell's status chips use the body size, 14 px / 400 at 100 % (`crates/fid-shell/src/export.rs`), and `type.label` is 12 px / 500. At those sizes APCA asks for more than Lc 75. So neither the old Lc 75 target nor the new Lc 60 target meets APCA's size table for status words. The North Star APCA targets are benchmarks, not an APCA conformance claim.
- Status words never stand alone. Each has a glyph and a word (UX.TOKENS.STATUS `cues`, UX.ICONS.CLASS), and the WCAG 2.2 gate holds them to at least 4.5:1 (7:1 in hc).
- The release gate is UX.TOKENS.CHECK's WCAG 2.2 contrast. It requires 4.5:1 for text and 7:1 in hc, and it does not change here. Every status colour below clears it (dark minimum 7.15:1).

## Options

| Option | For | Against |
|---|---|---|
| A. Keep Lc 75 for status labels and the amber/yellow dark palette | No target change | A NONCONFORMS that reads as a warning and a STALE in INDETERMINATE's hue. Users read colour first, so a nonconformance looks like a caution. |
| B. Retag status pairs from `text` to `large-text` in `pairs.json` | One-line change | Also lowers the WCAG release gate for them to 3:1, which is a real weakening |
| C. **Split the North Star target: body text keeps Lc 75; `sem.status.*` text pairs get their own target, floor Lc 60; restore hue-faithful dark colours** (Accepted) | Body-text floor unchanged; WCAG gate unchanged; NONCONFORMS red again | Status labels in dark sit at Lc 62 to 64 rather than 75. This is a deliberate deviation from APCA's size table, carried by the glyph, the word and WCAG 7.15:1 or more. |
| D. Keep Lc 75 for status labels with an Lc 75 amber STALE (#ffcc74) and a pale-pink NONCONFORMS | Meets the old target | NONCONFORMS chroma 0.066 reads as pink, not red, so the colour cue is lost where it matters most |

## Decision

1. **Hue families.** NONCONFORMS is red (OKLCH hue about 15° to 35°). STALE is orange to amber (about 40° to 80°). INDETERMINATE stays yellow, and CONFORMS stays azure. These are advice, like UX.TOKENS.STATUS's hue-family note, and gate nothing. A future palette change that leaves its family needs a decision record.
2. **Dark bindings.** NONCONFORMS becomes `red.300` (#ffa69c, hue 26.7, chroma 0.107, Lc 62.3, WCAG 7.15:1). STALE becomes `amber.300` (#e9b869, hue 78.1, chroma 0.112, Lc 63.8, WCAG 7.37:1). CONFORMS becomes `azure.300` (#66d0f7, hue 224.9, chroma 0.112, Lc 65.9, WCAG 7.63:1), from the cyan `azure.250` (#3ceeff, hue 204.8). Light, hc and floor already sit in their families and are unchanged.
   STALE uses a ramp step rather than a new Lc 75 amber, which would be one more off-ramp primitive. The lighter `amber.200` (Lc 79.1) was tried and fails the status oracle's colour-vision distance gate.
3. **Why CONFORMS moved too.** North Star's `p2.tokens.min_cvd_delta_e` (CIE76 between CONFORMS and the nonconforming set, four themes by four visions) has a ratcheted baseline of 35. Against `azure.250`, `red.300` gives 32.52 under protanopia, and CI failed. No red in the hue band with Lc 60 or more reaches 35 against `azure.250` among the existing primitives (`red.200` 22.1, `red.300` 32.5; `red.400` reaches 48.1 but only Lc 45.8). Moving CONFORMS to `azure.300` gives 38.29, and in dark every CIEDE2000 distance between CONFORMS and another state grows, except STALE under tritanopia (52.82 to 50.08). The ratchet is not lowered.
4. **North Star.** `p2.tokens.min_apca_lc_text` now covers `text` pairs whose foreground is not `sem.status.*`; its baseline floor stays 75. A new CI-gated target, `p2.tokens.min_apca_lc_status`, covers `sem.status.*` text pairs, with floor and moonshot Lc 60. This lowers the APCA benchmark for those 18 pairs (six states on three surfaces) from 75 to 60. It is recorded here, not done silently.
5. **Shell probes.** `fid-shell` export gives a probe drawn in a status colour the status floor (`status_min_apca_lc`: 60, or 75 in hc, the mandatory text floor of `fid-northstar audit-ui` there). Other text probes keep 75. The GPUI spike (`fid-spike-gpui`) follows the same rule.

## Consequences

The new dark palette passes every gate:

CIEDE2000, from `fixtures/ux/tokens/status/expected.json` (the independent oracle). "All visions" is normal vision plus simulated protanopia, deuteranopia and tritanopia (Machado 2009, severity 1.0):

| Check | Gate | Before (main) | After, normal vision | After, all visions |
|---|---|---|---|---|
| Nonconforming set from CONFORMS, every theme | 20 | 30.66 | NONCONFORMS 49.6, STALE 44.2 (dark) | 28.65 (dark, protanopia) |
| North Star CIE76, CONFORMS to nonconforming set, all visions | ratchet 35 | 42.24 | | 38.29 (dark NONCONFORMS, protanopia) |
| Neutral states from NONCONFORMS and STALE, every theme | 10 | 11.03 | 19.9 (dark) | 10.57 (dark NONCONFORMS, deuteranopia) |
| Dark STALE from NONCONFORMS | not gated | 18.9 | 25.0 | protanopia 14.5, deuteranopia 9.9, tritanopia 5.5 (was 12.7 and 4.9 under deuteranopia and tritanopia) |

Three gated colour-vision margins are smaller than on main and still pass: North Star's CIE76 margin (42.24 to 38.29, ratchet 35), the nonconforming set's CIEDE2000 from CONFORMS (30.66 to 28.65, gate 20) and the neutral-state margin (11.03 to 10.57, gate 10). Dark NONCONFORMS and STALE now have about the same OKLab lightness (0.81), so under colour-vision deficiency they are told apart mostly by hue. Their glyphs and words carry the rest.

- **Dark CONFORMS is now closer to the interface blues.** Nothing gates this. CIEDE2000, with the old `azure.250` first:

  | Dark CONFORMS against | Normal vision | Protanopia | Deuteranopia | Tritanopia |
  |---|---|---|---|---|
  | Brand accent and focus ring | 21.5 to 14.1 | 6.7 to 1.4 | 2.0 to 4.0 | 12.8 to 10.6 |
  | Link text | 21.2 to 16.0 | 2.6 to 5.2 | 2.8 to 8.5 | 15.1 to 14.3 |
  | Agent accent | 14.6 to 16.7 | 15.3 to 15.3 | 14.7 to 12.9 | 13.7 to 8.1 |

  The nearest in-range data-palette blue also moves closer in normal vision (`step.cvd` 19.1 to 11.9, `step.tol` 16.3 to 10.0). The light theme already sits at similar distances in normal vision (19.6 for accent, 13.1 for link). Accepted, because a status is never shown by colour alone: the glyph and the word tell it from a control, a link or a palette step. Under protanopia the old cyan was already hard to tell from the accent.
- The oracle's hue advice drops from five entries to three. The three left are the existing INDETERMINATE near-neutrals.
- `fid-design color-check --root design` passes with 0 findings.
- `make_tokens.py`, every fixture tree derived from it, and the second copy of the locked palette in `fixtures/viz/theme/make_fixtures.py` are regenerated.
- `benchmarks/SCOREBOARD.md` and `scoreboard.json` are generated output that CI does not check. They still show 34 targets until the next `fid-northstar` run.

[unverified] Whether dark status words at Lc 62 to 64, at their shipped sizes, read well enough has not been tested with this project's users or displays. Rendering status words at a size and weight where APCA's table gives Lc 60 would remove the deviation. That would be a UX.TYPE change, and it is not made here.
