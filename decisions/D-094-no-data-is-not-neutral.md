---
id: D-094
title: No data has a colour and a pattern that no palette has
status: proposed
raised_by: VIZ.SHELL.DOCK.WINDOW (review of the deviation colours)
blocks: []
decide_by: before the desktop application is released
updated: 2026-12-22
---

# D-094: No data has a colour and a pattern that no palette has

## Question

`REQ-VIZ.OVERLAY.CMAP.LUT-003` draws points without data in the palette's neutral colour. Is that the right colour on a part that is judged by its colours?

## Context

The neutral colour of the shipped palettes is a light grey. The band around zero is a light grey too, so a region that was never measured looks like one that is within tolerance.

## Options

| Option | For | Against |
|---|---|---|
| A. Keep the neutral colour | As LUT-003 says | Missing data looks good |
| B. Another colour | Clear to most people | A colour alone comes close to dark blue bands for some kinds of colour vision |
| C. **Another colour and a pattern** | Clear without colour vision too | Points are too small for a pattern |

## Recommendation

Option C, in the viewport, in its colour key and wherever the same scene is drawn.

1. No data is magenta `#c000c0`, chequered with light grey. The hatching of values beyond a continuous map is another pattern.
2. A point without data is drawn about twice as wide as the others, because it cannot show a pattern.
3. One corner without data marks its triangle.
4. The palettes keep their neutral entry. LUT-003 still holds for a use that has no judgement by colour.

## Decision

_Proposed 2026-12-22 by the authoring agent under D-052._ It takes effect when an independent reviewer accepts it (AGENTS.md rule 8).
