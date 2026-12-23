# STEP parts written by an independent program

Made by `make_parts.py` with OCCT 7.9.3 (`cadquery-ocp` 7.9.3.1.1), which this project uses only as a tool to test against. Licence of the files: CC-BY-4.0, Metrology Maven. They hold no third-party model.

`reference.json` has, per part, in millimetres: area, volume, extent (`min`, `max`) and the number of solids, shells, faces, edges (without degenerate ones) and vertices as OCCT counts them. A name with `__` is a variant of the part before it: another schema (`AP203`, `AP242DIS`; the others are `AP214IS`), another unit of the file (`INCH`, `M`), or without pcurves (`nopc`).

Two things to know when comparing:

- **Areas and volumes of B-spline faces.** OCCT integrates them with a fixed number of points. On `ellipse_prism` its area is 1072.14 mm² where the closed form (perimeter of the ellipse times height plus two ellipses) gives 1074.34 mm². On `bspline_rational_prism` its volume is 23998.52 mm³; its own triangulation tends to 24000.00 mm³. The test holds those parts to 0.3 % and says so; all others to 1e-6.
- **Spheres.** OCCT counts the seam and the two poles of a whole sphere, which it does not write to the file.

`compare.py` runs a reader over all the parts and prints the differences; how to call it is at its top. `torus_cut` and `torus_part` are expected to differ: the kernel cannot decide the inside of a torus face with a seam (IO.CAD.STEP.BREP, 2026-12-22).

`ellipse_moved_in.stp` is not in `reference.json` and not made by `make_parts.py`: one face, an ellipse of 12 x 5 mm extruded 20 mm along (0.1, 0.2, 1) and moved in by 2 mm, written with OCCT 7.8 by the script of a review. The smallest radius that is left is 0.08 mm, and the search for a closest point does not end there.
