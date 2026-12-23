# IGES files written by an independent program

Made by `make_igs.py` with OCCT 7.8.1 (`cadquery-ocp` 7.8.1.1) from the parts in `fixtures/io/cad/step/brep/occt`, which the project made itself. OCCT is only a tool to test against. Licence of the files: CC-BY-4.0, Metrology Maven. They hold no third-party model.

Each part is there twice: `<part>__faces.igs` as loose trimmed surfaces in groups (402), `<part>__brep.igs` as solids (186). `__INCH` is in inches. Volumes, areas and extents to compare with are in the `reference.json` of the STEP parts.

`cylinder_oblique` is wrong in the file: OCCT 7.8.1 writes the ellipse of its oblique cut as a rational B-spline whose weights are all 1, so the curve lies up to 1.4 mm off its cylinder. The reader has to refuse that face and say so.
