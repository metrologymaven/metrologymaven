---
id: D-094
title: No data has a colour and a pattern that no palette has
status: accepted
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
| C. **A dark chequer that stays apart when it is scaled down, and one rule for what is shown** | Clear in every vision, and when a picture is scaled down | A sliver thinner than the squares shows one of them, and `#606060` alone is 7.9 from the middle of `pal.cont.seq-cvd`. Black holes in a part look severe, which is the point |

## Recommendation

Option C, in the viewport, in its colour key, in captures and wherever a deviation field is drawn. `fid_overlay::cmap::shade` holds the rule and the colours for all of them.

1. **Colours.** No data is a chequer of `#000000` and `#606060`, four pixels wide, the same in every theme. A mark too small for a pattern has `#303030`. The mean of the chequer, of the codes and of the light, and that single colour differ from every colour of the four shipped palettes by at least 15 (CIE 1976 L\*a\*b\*) in normal, protan, deutan and tritan vision (matrices of Machado and others, 2009, full severity). A test measures it.
2. **Order.** Something that stands for several samples, such as a triangle for its corners, shows the one that a reader must see: outside the tolerance limits, where they are known; then strictly beyond the first or last edge of the scale; then no data; then the larger distance from nominal. Two samples equally far on both sides are told apart by their colour, so the order of corners never counts. Every key says that a triangle shows its worst corner, because a coarse mesh then shows a coloured area larger than the fault; counts come from the samples.
3. **Edges.** A kernel bin holds its upper edge. A value at an edge of the scale is not beyond it, and a continuous map does not hatch it.
4. **Neighbours.** A body without a map beside one that has a map is `#692d3c`, which keeps the same distance from the palettes in every light that the renderer gives it. When the view hides the map, bodies have their usual colour again. It is 4.7 from a point without data in protan vision; the points are marks on a surface and the neighbour is a body.
5. **Background.** Every picture that shows a map stands on `#c8c8c8`, in every theme and in captures. It is at least 15 from the marks of no data, the outline, the band around zero and a neighbour, and 14.6 from the nearest colour of a palette in normal, protan and deutan vision. In tritan vision it is 8.5 from a colour of `pal.cont.seq-a`, and no light grey exceeds 10.3; dark greys reach 28.6, but the marks of no data and the outline are dark. The outline separates these.
6. **Limits.** A key says "No tolerance given" when no limits were applied.
7. **Outside the limits.** A value outside the tolerance limits of its comparison keeps the colour of its band, under crossed diagonal lines: dark, two pixels wide, with a light edge of one pixel on each side, every twelve pixels in both directions. Dark beside light is seen on every colour, in every kind of vision and in a grey print, and 44 % of the area keeps the colour of the band. The lines are fixed to the pixels of the picture, so zooming neither thins nor merges them, and every spot of eight by eight pixels has some of them. A value beyond the scale has single diagonal lines and no data has squares, so the three stay apart. The mark comes before that of a value beyond the scale. It says where a value lies: the key says "Beyond the limits", with the number of measured points and "no decision", because the decision about a part also takes the uncertainty. Points are too small for lines; the key counts them and leads to the worst. A point beyond a continuous scale is dark, inside the limits and outside, because the end colour alone would look like a value on the scale.
8. `REQ-VIZ.OVERLAY.CMAP.LUT-002`, -003 and AC-4 are changed to this. The palettes keep their neutral entry for the band around zero.

Not covered: no command gives a comparison its tolerance limits yet, so the first step of the order and the mark of point 7 do not appear in the application. A cloud draws every point, all of one size, so points that lie over each other on the screen are ordered by depth and not by point 2. Captures use `shade_field` once `claude/mm-video` has taken it over; today the interactive view is its only user.

## Decision

_Proposed 2026-12-22 by the authoring agent under D-052._ The coordinating session set the order in point 2 after two reviews. _Accepted 2026-12-22 by an independent review of commits 94b501152 and cd1e87e31_, which the coordinating session reported, on condition of a correction to the sentence about greys in point 5, made here.

_Point 7 added 2026-12-22._ The coordinating session agreed to the mark and set its conditions; the change waits for an independent review.
