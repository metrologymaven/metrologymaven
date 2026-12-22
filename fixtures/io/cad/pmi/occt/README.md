# AP242 parts with semantic PMI, written by an independent program

Made by `make_parts.py` with OCCT 7.9.3 (`cadquery-ocp` 7.9.3.1.1), which this project uses only as a tool to test against. Licence: CC-BY-4.0, Metrology Maven. No third-party model.

The part is a block of 100 x 60 x 20 mm with two holes of 10 mm through z. Each file has one dimension or tolerance; `cases` in the script says which. To see what the reader makes of them:

    cargo run -p fid-io-pmi --example pmi_probe -- fixtures/io/cad/pmi/occt/*.stp

What OCCT writes and what was asked of it are not always the same, so these files show how a real exporter spells things and are no reference for the meaning:

- `fit_h7`: asked for H7, the file says grade `9`.
- `common_datum`: `COMMON_DATUM_LIST` is written with two parameters, without the brackets of its list. The parser reads it as the list and reports the instance (IO.CAD.STEP.P21, REQ-008).
- **Tolerance values are in the wrong unit.** Asked for 0.05 mm in a millimetre part, OCCT writes `0.05` with a unit entity of its own that says metre (`flatness`, `common_datum`, `position_*`, `profile_free_state`), with and without a length unit set on its document. Taken by its word the file says 50 mm, and OCCT reads its own file back as 50 mm. To repeat it: `python3 make_parts.py OUT flatness` with `cadquery-ocp` 7.9.3.1.1, then look for the unit of the `LENGTH_MEASURE_WITH_UNIT` of 5.E-02. No representation context lists that entity. Dimensions and their limits use the millimetre of the part.
- A diameter zone is a `TOLERANCE_ZONE` beside the tolerance. With it OCCT writes a `RUNOUT_ZONE_DEFINITION` that lacks its last attribute, on positions too, and a `RUNOUT_ZONE_ORIENTATION` of 0 that nothing names. It means nothing.
- Modifiers of a dimension are `DESCRIPTIVE_REPRESENTATION_ITEM`s in its representation, minimum or maximum is a `TYPE_QUALIFIER`, and limits of size differ from the nominal value by the name of the value only.
- **An angle is in the wrong unit.** Asked for 90 degrees, `angle` says 90 with the unit radian.
- Modifiers of a datum are written with their type (`SIMPLE_DATUM_REFERENCE_MODIFIER(.PLANE.)`) on a box of its own and without it (`.MAXIMUM_MATERIAL_REQUIREMENT.`) on an element of a common datum (`common_mmb`, `datum_modifiers`).
- A modifier with a value is broken: asked for a projected datum of 12.5, OCCT reports an error and writes `$` in place of the value. No file here has one.
- `datum_targets`: a target is a `PLACED_DATUM_TARGET_FEATURE` tied to an aspect with the face by `FEATURE_FOR_DATUM_TARGET_RELATIONSHIP`. Its datum has no `DATUM_FEATURE`.
