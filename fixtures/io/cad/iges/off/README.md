# Parts whose edges lie off their faces

Made by `make_off.py` with OCCT 7.8.1 (`cadquery-ocp` 7.8.1.1); OCCT is only a tool to test against. The parts are the project's own: a plate with an oblique hole, a sheet of splines with a hole, and a twisted blade of splines. Licence of the files: CC-BY-4.0, Metrology Maven. They hold no third-party model.

`<part>__<d>__<kind>`: every edge keeps its ends, and its curve in space is moved by up to `d` mm in the middle, in a random direction; the trimming curves in the parameter planes stay where they were, so the two contradict each other. `stp` is STEP, `faces` IGES with loose trimmed surfaces, `brep` IGES with a solid (186), `seed<n>` STEP with other directions. At 0.1 mm the edges of the blade pass the middle of its narrow roundings (radius about 0.1 mm).

`truth.json` is from the parts before the edges were moved: number of faces, size in mm, and points 0.1 mm off the faces as `[x, y, z, distance from the skin (negative inside), distance from the nearest edge]` in mm.
