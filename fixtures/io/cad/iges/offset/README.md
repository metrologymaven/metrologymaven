# A sheet with an offset surface

Made by `make_offset.py` with OCCT 7.8.1 (`cadquery-ocp` 7.8.1.1), which is only a tool to test against. The shape is the project's own: a wavy spline face made 2 mm thick. Licence: CC-BY-4.0, Metrology Maven. STEP writes the far side as `OFFSET_SURFACE`, IGES as type 140.

The spline is bent sharply along its last hundredth, with a radius of about 1 mm. `sheet_2` is 2 mm thick, so its far side runs back over itself there; `sheet_05` is 0.5 mm thick, and its far side does not. The points of `truth.json` lie 10 % or more away from the borders, off that strip.
