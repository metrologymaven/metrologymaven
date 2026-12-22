# Plan of video 2: from a CAD file and a scan to a report

Not recorded. This is the list of commands that the recording will run, as far as they exist on 2026-12-22. "Built" means that `fid` of this branch has the command. Steps 3, 5 to 7 and 9 to 11 were run on 2026-12-22 with the files of video 1, step 14 as well. The names marked `[unverified]` come from the source and the specs of formats whose command is not in `fid` yet.

**Said on the page and in the captions.** The part is made up and the scan is simulated, with errors we planted. The first half shows the same scan before it is aligned, not a bad part. The numbers are counts of scan points off by more than 0.15 mm. There is no pass or fail.

## Commands

`P` is `--project root:work/video2`. IDs in capitals are read from the answers before.

| Step | Command | State |
|---|---|---|
| 1. Nominal | `fid import cad-step P --source root:part/flange.step` | Missing in `fid`. `import.cad_step@1` `[unverified]` |
| 2. Scan | `fid import mesh-stl P --source root:part/scan.stl --unit mm` | Written in `fid-io-mesh` (`import.mesh_stl@1`), not in `fid` |
| 3. Which IDs | `fid project list-elements P` before and after each import | Built, awkward (see 1 below) |
| 4. Before | `fid compare surface-cad P --actual SCAN --nominal NOMINAL --alignment none --method shortest --max-distance "3 mm" --max-angle "45 deg"` | Built |
| 5. Align | `fid align run-bestfit P --measured SCAN --reference NOMINAL --metric point_to_plane` | Built for a mesh; with a STEP body as reference not tried by this plan |
| 6. | `fid align set-active P --alignment ALIGNMENT` | Built |
| 7. After | the command of step 4 without `--alignment` | Built |
| 8. Colours | `fid view set-colormap P --field FIELD --spec JSON`, for both fields | Built, awkward (see 3) |
| 9. Film | `fid capture render-animation P --params -`: `fields` [BEFORE, AFTER], 240 frames, angle 720, `fit:isometric`, legend, ground `#c8c8c8` | Built |
| 10. Picture for the report | `fid capture take-screenshot P --view fit:isometric --field AFTER --overlays '{"legend":true}' --width 1600 --height 900` | Built |
| 11. Report | `fid report create-report P --params -` with `{"project":"PROJECT","title":"Flanged hub"}` on standard input | Built and tried, awkward (see 4) |
| 12. | `fid report set-image-block` for the picture of step 10, and a table with the counts | `report.set_image_block@1` is in `fid-report`, not in `fid`. `add-block --kind image` is there, but refused every payload tried |
| 13. PDF | `fid report export-pdf P --report REPORT --root exports` | `report.export_pdf@1` is in `fid-report-out`, not in `fid` |
| 14. Files out | `fid capture export-media P --root exports --items all` | Built |

## Missing or awkward, seen as a user

1. **An import does not say what it made.** The answer of `import mesh-3mf` has no element ID, so a script has to list the elements before and after and take the difference. It should return `element`.
2. **Steps 1, 2, 12 and 13 cannot be run yet.** Without them there is no video 2.
3. **A colour map is much typing.** The edges are texts in metres (`"-0.00015"`) although the display unit is millimetres, and there is no command for the usual case: one limit, one palette. Something like `--limit "0.15 mm"` would do.
4. **`create-report` asks for the ID of the project** that is already open, and no command shows that ID: it had to be read out of the file `format` in the project folder. With another ID the answer is `NotFound(Uuid([1, 144, ...]))`, which nobody can read. The ID should default to the open project.
5. **Numbers for the report.** No command gives "how many points are off by more than 0.15 mm" directly. `compare surface-bin --bands` does, with edges in metres.
6. **The payload of a report block is guesswork.** The answers are `unexpected_keys`, `bad_schema` and `wrong_schema`, without the names that are expected.
7. **The PDF cannot be in the film.** Every frame comes from the renderer, and the renderer draws no report pages. The page of the video links the PDF and shows nothing of it as a frame.

## Still to prepare

- `flange.step`: done, `flange-turntable/source/make_step.py` writes it. One solid with 16 exact faces. Another reader (springrep 2.6.0 in its strict mode, on 2026-12-22) finds the volume and area of the closed form, 174557.628773 mm³ and 34832.372209 mm². Our own reader cannot import a solid yet.
- `scan.stl`: the scan of video 1 in another format. STL has no unit, so the command has to say it.
- The per-point check of video 1 (`check.py`) for both halves.
