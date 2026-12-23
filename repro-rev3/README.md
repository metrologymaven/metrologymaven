# Files of a review of 9af59ae59 and 4874c9bdf

**Not for the shared version.** Working material: belongs to no hash, take the files and leave the folder.

A reviewer (a sub-agent, 2026-12-23) made the parts with Open CASCADE 7.8.1 as a tool; own shapes, CC-BY-4.0, no third-party model. `scripts/` is as it was written: paths of the machine, `gen.py` also reads `shapes.py` of `research/iges-review` (81f4b0c91). `r3.rs` is the harness, to be put into `crates/fid-io-iges/examples/`. `big_0.2.igs` (1.6 MB, impeller with 41 faces, edges 0.2 mm off) is left out for its size; `n2.py` and `gen.py` make its like. Points are mm; `slot.pts` and `obl.pts` have x y z first.

| File | Expected | Seen by the reviewer |
|---|---|---|
| `boss__d0.001s1`, `ball__d0.001s1`, `torus__d0.001s1` | sound parts, edges 1 um off: come in | refused (`turned`, `unsure`) |
| `slot0.02_m0.03` (`faces`, `stp`), `slot0.01_m0.01` with `slot.pts` | slot of 20 or 10 um, edges 30 or 10 um off: refused by name, or right | 16 and 17 of 64 answers wrong by millimetres |
| `wall__d0.4s496_all` | edges 0.4 mm off: faces named | nothing named, every comparison fails |
| `shim0.1__d0`, `shim0.15__d0`, `chamf0.1__d0`, `rnd0.1__d0` | sound closed spline walls 0.1 to 0.15 mm high: come in; the shim reaches to x = 20.0199 | refused by 4874c9bdf (H5, seam across the end); size 20.000 |
| `obl_brep.igs` with `obl.pts` | ellipse 24 x 10 mm, 20 mm high, extruded along (2, 3, 20): +1.0 at 11.64 0 -1 | -0.30 at 30 of 585 points |
| `obl_stp.stp` | the same as STEP | refused by name (`surface_unsupported`), with both distance codes |
| `offset.pts` | for `offset_shell-MM000.igs` of `research/iges-review`: +1.0 | -3.0 |
| `plate.pts` | for `fixtures/io/cad/iges/off/plate__0.1__*`: +0.0555 | -0.0057 |
