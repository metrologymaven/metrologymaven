# Bodies read from STEP files

The bodies that the reader of IO.CAD.STEP.BREP (commit `67727286e`) builds from the 77 files under `fixtures/io/cad/step/brep/` of that commit, in the format of the other GEO.CAD.TOPO fixtures: metres, one line per entity. OCCT 7.9.3 wrote the files that `reference/mass.json` lists; the others were made by hand. Files that give the same body are here once (63 bodies). Licence: CC-BY-4.0, Metrology Maven. They hold no third-party model.

`reference/body_json.rs` made them. It needs that reader, so it runs as an example of `fid-io-step` once the reader is on the same branch. The fixtures let the tests of `fid-geo-cad` and `fid-geo-dist` see what real files contain without it.

`open_loop.json` has a gap in a loop on purpose; `unsewn.json`, `open_face.json` and `loop_apart.json` are not solids.
