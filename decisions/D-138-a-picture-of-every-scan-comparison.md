---
id: D-138
title: A picture of every scan comparison in a report
status: accepted
raised_by: RPT.MODEL.BLOCKS.CMPVIEW
blocks: []
decide_by: 2026-12-23
updated: 2026-12-23
---

# D-138: A picture of every scan comparison in a report

## Question

A person who opens the report of a scan wants to see the part in its colours first. `RPT.MODEL.BLOCKS.VIEW` gives a block that a person sets by hand from a saved view and a stored snapshot. Nobody does that before the first report. Where does a picture come from that nobody asked for, which scale and which side does it show, and what keeps it the same when the same report is written again?

## Decision

1. A report shows every scan comparison that it lists with a picture, without being asked. `--pictures false` leaves them out. `RPT.MODEL.BLOCKS.VIEW` stays as it is: a view that a person chose.
2. The picture is what `capture.take_screenshot@1` draws of the same field: the same code places the scan, paints the colours, writes the key and refuses what it cannot judge. The view is one of the eight isometric ones. A viewport such as `main` stands wherever somebody left it. The report takes a side that shows the scan from outside of the material, since from behind a bump looks like a hollow: first of all one that shows both marks of point 4, or else the one farther from zero, and then the one that shows most of the scan. Which way is outside comes from the reference, as the sign of the deviation does. If sides are as good as each other, `fit:isometric` is taken, and then the same from below.
3. The colours are those of the map that the project has for the comparison. If it has none, or a continuous one, the report chooses a scale of its own: nine bands, symmetric around zero, with a round step, so that at most one compared point in a hundred is beyond the outer edges. The report says that it chose the scale and that the scale is no tolerance.
4. The highest and the lowest deviation are marked `A` and `B` in the picture and in the table below it. They are not called the largest and the smallest: a dent of -0.3 mm beside a bump of 0.01 mm is the largest deviation for a reader. If the surface hides one of them, the comparison gets a second picture from a side where it can be seen, the opposite one first. If no side shows it, the report says so. The marks exist in the picture only: a report adds no label to the project. The labels that the project has on the comparison are drawn too, by the same layout. Where one of them is at the place of `A` or `B`, one mark stands there, and the table says that the project has a label there.
5. The resolved report holds the digest of a picture and never its bytes (REQ-RPT.MODEL.BIND.GEN-006). `report.generate_report@1` stores nothing (REQ-RPT.MODEL.BIND.GEN-004), so it draws the picture to know the digest and throws it away. An export stores the picture and names it in its journal entry.
6. A graphics adapter may round a pixel otherwise than another one. So an export takes a picture that an earlier export of the project stored for the same comparison, map, side and version of the program. Whoever has the project gets the same bytes on every computer. Only the first picture is drawn by the adapter that is there, or by the software renderer if there is none. The four exports of a report are therefore of determinism class `D1`. The writers of the formats stay `D0`: the same resolved report and the same pictures give the same bytes everywhere.
7. A picture that cannot be drawn never stops a report. The reason stands in its place.

## Alternatives

- **A parameter that names a view.** A person can already set a view block. A choice that everybody has to make before the first report would leave most reports without a picture.
- **Always the software renderer.** It would not give the same bytes on every computer either, and a large scan would take longer.
- **The picture inside the resolved report.** The report is kept in the journal, which holds 16 MiB for an entry. Ten comparisons would fill it.
- **A scale from the smallest to the largest deviation.** One stray point would then make the rest one colour.
