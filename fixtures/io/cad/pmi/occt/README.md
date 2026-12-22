# AP242 parts with semantic PMI, written by an independent program

Made by `make_parts.py` with OCCT 7.9.3 (`cadquery-ocp` 7.9.3.1.1), which this project uses only as a tool to test against. Licence: CC-BY-4.0, Metrology Maven. No third-party model.

The part is a block of 100 x 60 x 20 mm with two holes of 10 mm through z. Each file has one dimension or tolerance; `cases` in the script says which. To see what the reader makes of them:

    cargo run -p fid-io-pmi --example pmi_probe -- fixtures/io/cad/pmi/occt/*.stp

What OCCT writes and what was asked of it are not always the same, so these files show how a real exporter spells things and are no reference for the meaning:

- `fit_h7`: asked for H7, the file says grade `9`.
- `common_datum`: `COMMON_DATUM_LIST` is written with two parameters. The parser takes a typed parameter with exactly one (`typed_arity`) and refuses the whole file.
- **Tolerance values are in the wrong unit.** Asked for 0.05 mm in a millimetre part, OCCT writes `0.05` with a unit entity of its own that says metre (`flatness`, `common_datum`, `position_*`, `profile_free_state`), with and without a length unit set on its document. Taken by its word the file says 50 mm. No representation context lists that entity, and on 2026-12-22 the reader gives the unit as `unresolved`. Dimensions and their limits use the millimetre of the part.
- A diameter zone is a `TOLERANCE_ZONE` beside the tolerance, which on 2026-12-22 the reader classifies as `unsupported`.
- Modifiers of a dimension are `DESCRIPTIVE_REPRESENTATION_ITEM`s in its representation, and minimum or maximum is a `TYPE_QUALIFIER`; the reader does not name either on 2026-12-22 (`dim_modifiers`, `dim_max`).
