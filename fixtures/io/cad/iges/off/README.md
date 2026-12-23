# Parts whose edges lie off their faces

Made by `make_off.py` with OCCT 7.8.1 (`cadquery-ocp` 7.8.1.1); OCCT is only a tool to test against. The parts are the project's own: a plate with an oblique hole, a sheet of splines with a hole, and a twisted blade of splines. Licence of the files: CC-BY-4.0, Metrology Maven. They hold no third-party model.

`<part>__<d>__<kind>`: every edge keeps its ends, and its curve in space is moved by up to `d` mm in the middle, in a random direction; the trimming curves in the parameter planes stay where they were, so the two contradict each other. `stp` is STEP, `faces` IGES with loose trimmed surfaces, `brep` IGES with a solid (186), `seed<n>` STEP with other directions. At 0.1 mm the edges of the blade pass the middle of its narrow roundings (radius about 0.1 mm).

`truth.json` is from the parts before the edges were moved: number of faces, size in mm, and points 0.1 mm off the faces as `[x, y, z, distance from the skin (negative inside), distance from the nearest edge]` in mm.

`review/` has four STEP parts that a reviewer of this reader made with the same program and the same way to move edges (own shapes, CC-BY-4.0; the scripts are not kept): `boss__0.001` with rounds, edges 1 micrometre off; `slot__0.01`, a spline wall with a slot of 10 micrometres and edges as far off, so that its bounds cross; `wall__0.4`, edges 0.4 mm off, further than any is trimmed; `shim__0`, a closed spline 0.1 mm high whose largest x, 20.0199 mm, lies just before the end of its edge.
