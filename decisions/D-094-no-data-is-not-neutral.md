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
| B. Another colour | Clear to most people | A saturated colour comes close to a band for some kinds of colour vision, above all when a picture is scaled down |
| C. **A dark chequer that stays apart when it is scaled down, and one rule for what is shown** | Clear in every vision and size | Black holes in a part look severe, which is the point |

## Recommendation

Option C, in the viewport, in its colour key, in captures and wherever a deviation field is drawn. `fid_overlay::cmap::shade` holds the rule and the colours for all of them.

1. **Colours.** No data is a chequer of `#000000` and `#606060`, four pixels wide, the same in every theme. A mark too small for a pattern has `#303030`. The mean of the chequer, of the codes and of the light, and that single colour differ from every colour of the four shipped palettes by at least 15 (CIE 1976 L\*a\*b\*) in normal, protan and deutan vision (matrices of Machado and others, 2009, full severity). A test measures it.
2. **Order.** Something that stands for several samples, such as a triangle for its corners, shows the one that a reader must see: outside the tolerance limits, where they are known; then strictly beyond the first or last edge of the scale; then no data; then the larger distance from nominal.
3. **Edges.** A kernel bin holds its upper edge. A value at an edge of the scale is not beyond it, and a continuous map does not hatch it.
4. **Neighbours.** A body without a map beside one that has a map is `#692d3c`, which keeps the same distance from the palettes in every light that the renderer gives it.
5. `REQ-VIZ.OVERLAY.CMAP.LUT-003` and its AC-4 are changed to this. The palettes keep their neutral entry for the band around zero.

Not covered: no command gives a comparison its tolerance limits yet, so the first step of the order has no effect in the application. A point without data is drawn about twice as wide as the others, because it cannot show a pattern.

## Decision

_Proposed 2026-12-22 by the authoring agent under D-052._ The coordinating session set the order in point 2 after two reviews. It takes effect when an independent reviewer accepts it (AGENTS.md rule 8).
