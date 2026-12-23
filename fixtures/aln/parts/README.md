# Parts for the figures of D-131

Twenty closed meshes made with a script (unions and differences of boxes, cylinders and hulls), in millimetres: the numbers of points and triangles in the first line, then the points, then the triangles.

- `a-…`: parts that two reviews of 2026-12-23 described and like ones. The rules of D-131 were chosen with them.
- `b-…`: made at the same time and never used to choose a rule: a housing, a hub with five holes, a plate with one larger hole, a hexagon with a small one, a slotted rail, a turned part with a flat, a plate of pockets, a rod, a bent shell and a wedge.

`scan-panel.txt` is no part but a scan in millimetres: the number of its points, then the points. The review made it by script (its case `panel.311.lines.mid`), and `crates/fid-align/tests/doubts.rs` reads it and makes the panel itself.

`crates/fid-align/tests/doubt_rates.rs` and `doubt_cases.rs` read them. All data is made up. CC-BY-4.0.
