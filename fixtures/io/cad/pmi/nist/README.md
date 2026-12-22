# The AP242 files of the NIST MBE PMI project

The files themselves are **not in this repository**. D-038 allows outside data in the test suites only as an optional local file with a digest. Here are the digests and what this program reads from the files (`expected.txt` the dimensions, `expected-datums.txt` the datums, `expected-tolerances.txt` the geometric tolerances), and what became of the comparison with the drawings.

**Source:** [MBE PMI Validation and Conformance Testing](https://www.nist.gov/ctl/smart-connected-systems-division/smart-connected-manufacturing-systems-group/mbe-pmi-0), National Institute of Standards and Technology, whom we thank for them. Archive `NIST-PMI-STEP-Files.zip`, fetched 2026-12-22, SHA-256 `8fa78429e6d8d9b0d7681d223b6aa9ec98c3772185c55b1a0e3679b21c181911`.

**Terms** as the page has them on that day, in our words: the test cases, models and STEP files may be used without restriction; an acknowledgement is welcome; the NIST logo may not be used for promotion, and use of the files is no endorsement by NIST.

**They have errors.** NIST says that they are no reference files: different CAD programs wrote them, whose names were removed, and other checkers report faults too.

To repeat the test:

    curl -L -o nist.zip https://www.nist.gov/document/nist-pmi-step-files
    unzip nist.zip
    FID_NIST_PMI=$PWD/NIST-PMI-STEP-Files cargo test -p fid-io-pmi --test dim --test dat --test tol of_nist -- --ignored

## Dimensions compared with what NIST drew (2026-12-22)

By one agent, by eye: `ctc_*` and `stc_*` with the drawings, `ftc_*` with the feature and specification indexes that NIST gives for them. A second agent then compared 78 of them with the drawings again and the faces of all with the text of the files through a reader of its own; what it found is worked in here. A callout such as `4X` counts once.

- "Right" has kind, value, limits and unit as drawn.
- "Wrong" is a value or a kind that the file has otherwise than the drawing.
- "Not data" is on the drawing, but in the file at most as lines or text.
- "Wrong faces" are dimensions, counted in one of the other columns too, that the file ties to faces they do not belong to. For the rest the faces are those that the file names; whether they are the drawn ones was looked at only for some.

| File | Right | Wrong | Named as unsupported | Not data in the file | Missing without a word | Wrong faces |
|---|---|---|---|---|---|---|
| ctc_01 | 8 | 0 | 0 | 0 | 0 | 0 |
| ctc_02 | 7 | 0 | 0 | 0 | 0 | 0 |
| ctc_03 | 9 | 0 | 0 | 0 | 0 | 0 |
| ctc_04 | 8 | 0 | 2 | 0 | 0 | 0 |
| ctc_05 | 2 | 0 | 4 | 0 | 0 | 0 |
| ftc_06 | 20 | 0 | 4 | 2 | 0 | 2 |
| ftc_07 | 17 | 0 | 0 | 0 | 0 | 0 |
| ftc_08 | 10 | 0 | 0 | 0 | 0 | 0 |
| ftc_08 tg | 0 | 0 | 0 | 10 | 0 | 0 |
| ftc_09 | 20 | 1 | 0 | 2 | 0 | 0 |
| ftc_10 | 20 | 0 | 6 | 2 | 0 | 0 |
| ftc_11 | 4 | 0 | 2 | 0 | 0 | 0 |
| stc_06 | 17 | 0 | 0 | 1 | 0 | 2 |
| stc_07 | 11 | 0 | 0 | 4 | 0 | 0 |
| stc_08 | 7 | 0 | 0 | 0 | 0 | 0 |
| stc_09 | 15 | 7 | 0 | 0 | 0 | 0 |
| stc_10 | 18 | 0 | 3 | 5 | 0 | 3 |
| Sum | 193 | 8 | 21 | 26 | 0 | 7 |

- **Wrong:** `ftc_09` #9251: the drawing has .315 inch with 8 mm beside it; the file says 8.0 with the unit inch. It is taken by its word, with the doubt `differs_from_model`, because the face it belongs to has a diameter of 8 mm. The other seven are in `stc_09` (#7689, #7742, #8125, #8178, #8243, #8350, #8604): straight widths, lengths and chamfers, which the file calls curve lengths. Three of them lie on planes and have the doubt `curve_length_on_planes`; the others lie on edges and cylinders, #8604 on cones, and have none.
- **Wrong faces:** `ftc_06` #149, #150 and `stc_06` #8654, #9022 are tied to planes that are one and the same or not as far apart as the value (`differs_from_model`); `stc_10` #299, #303 and #307, counterbores of 10 mm, have their plane bottom among their faces, which is no doubt since a flat bottom belongs to many holes, and the first and the last also a wall of a smaller hole (`face_of_other_size`).
- No other dimension of the 17 files has one of these doubts.
- `ctc_05` has four qualifiers `designed` that nothing refers to. They are listed in `unused` and say nothing.
- **Unsupported:** features without a face or edge, mostly lines and thread curves (13, among them the basic dimensions of `ctc_05` and the reference dimensions of `ftc_06`), the fit G6 written as `'G6','hole',''` or `'G','','6'` (6), sizes with the qualifier `average` (2).
- **Not data:** `stc_07` ties the texts of four depths to the radius of a groove; `stc_10` has the diameter and depth of the M3 threads, but their class only as text; `ftc_08` tg has no data of PMI at all, as NIST says; `ftc_10` and `stc_10` have the radii 0.2 and 0.15 MAX only as text.
- `ctc_01`, `ctc_03`: five dimensions that carry a geometric tolerance have no value in the file and none on the drawing. They are listed as untoleranced and not counted here. `ftc_09` #9192 (3.000 inch, `unsupported`) is not in the index and not counted either.
- `ctc_03` and others write .438 as `0.438000000001753`. That is the number of the file; how many decimals to show is a remark.

## Datums compared with what NIST drew (2026-12-22)

By the same agent; a second one compared labels, targets, order, common datums, modifiers and faces of all files with their text through a parser of its own, but not with the drawings. The systems of `ftc_*` were compared by a script with the frames in the text of NIST's feature indexes, including the modifier M; those of `ctc_*` and `stc_*` by eye with the drawings. That the faces are the drawn ones was not checked.

| File | Datums | Targets | Different systems | Systems as drawn | Datums whose face is tied to the datum, not to its feature |
|---|---|---|---|---|---|
| ctc_01 | 3 | 0 | 2 | 2 | 0 |
| ctc_02 | 10 | 9 | 14 | 14 | 1 (D) |
| ctc_03 | 6 | 0 | 6 | 6 | 2 (D, E) |
| ctc_04 | 8 | 0 | 5 | 5 | 0 |
| ctc_05 | 4 | 2 | 5 | 5 | 0 |
| ftc_06 | 10 | 4 and 2 unsupported | 12 | 12 | 4 (A, C, D, E) |
| ftc_07 | 5 | 0 | 5 | 5 | 0 |
| ftc_08 | 11 | 0 | 9 | 9 | 0 |
| ftc_08 tg | 0 | 0 | 0 | 0 | 0 |
| ftc_09 | 8 | 0 | 8 | 8 | 0 |
| ftc_10 | 11 | 4 | 12 | 12 | 0 |
| ftc_11 | 2 | 0 | 1 | 1 | 0 |
| stc_06 | 6 | 0 | 9 | 9 | 0 |
| stc_07 | 5 | 0 | 5 | 5 | 0 |
| stc_08 | 8 | 0 | 9 | 9 | 2 (A, D) |
| stc_09 | 8 | 0 | 8 | 8 | 0 |
| stc_10 | 9 | 0 | 12 | 12 | 0 |
| Sum | 114 | 19 and 2 unsupported | 122 | 122 | 9 |

- No drawn system is missing, and none is in a file that is not drawn (`ftc_08` tg has no data of PMI at all).
- **Unsupported:** the targets G1 and H1 of `ftc_06`, circular lines, for which `GDT.DRF.DATUM` has no kind.
- **Exchanged in the file:** the targets J1 and J2 of `ftc_06`. The drawing (view C) has J1 on the outer side, at x = 96.6, the file at 68.5. The systems are not concerned; nothing doubts it.
- **Not data:** that L1 and L2 of `ftc_10` are movable; the file says it only in the text of a note.
- **Faces of the datum:** four files leave nine datum features without a face and tie the face to the datum itself. The first version of the mapper reported these nine as without a face, and this page said that the file has none; the review found it.
- Three files (`ftc_08`, `ftc_11`, `stc_10`) tie a datum feature to its face through a second aspect (`IO.CAD.PMI.READ`, REQ-012).

## Geometric tolerances compared with what NIST drew (2026-12-22)

By the first agent. `ftc_*`: kind, value and datums with modifiers were compared by a script with the text of NIST's feature indexes; zone, projection and the modifiers of the value were not, because the text has them as symbols that the script does not read. `ctc_*` and `stc_*`: every frame by eye with the drawings. The drawings of `stc_*` are the PDF files of NIST's archive STC-PMI-v4, those of `ctc_*` and `ftc_*` of its test case definitions. A second agent then compared 303 frames with the text of the files through a parser of its own, and 114 frames of seven files (`ctc_02`, `ctc_03`, `ftc_07` to `ftc_11`) with the drawings by eye; what it found is worked in here. That the faces are the drawn ones was not checked. A composite frame counts once; the 17 files have 362 tolerances in 320 frames.

| File | Frames in the file | As drawn | Wrong in the file | Unsupported | On the drawing, not data |
|---|---|---|---|---|---|
| ctc_01 | 6 | 6 | 0 | 0 | 0 |
| ctc_02 | 22 | 21 | 1 | 0 | 0 |
| ctc_03 | 13 | 13 | 0 | 0 | 0 |
| ctc_04 | 5 | 4 | 0 | 1 | 0 |
| ctc_05 | 10 | 9 | 0 | 1 | 0 |
| ftc_06 | 24 | 23 | 0 | 1 | 0 |
| ftc_07 | 21 | 16 | 4 | 1 | 0 |
| ftc_08 | 27 | 27 | 0 | 0 | 1 |
| ftc_08 tg | 0 | 0 | 0 | 0 | 0 |
| ftc_09 | 29 | 0 | 29 | 0 | 0 |
| ftc_10 | 37 | 33 | 0 | 4 | 0 |
| ftc_11 | 4 | 4 | 0 | 0 | 0 |
| stc_06 | 21 | 21 | 0 | 0 | 1 |
| stc_07 | 16 | 8 | 0 | 8 | 1 |
| stc_08 | 26 | 25 | 0 | 1 | 0 |
| stc_09 | 25 | 25 | 0 | 0 | 0 |
| stc_10 | 34 | 34 | 0 | 0 | 1 |
| Sum | 320 | 269 | 34 | 17 | 4 |

- **Wrong in the file:** all of `ftc_09`: its dimensions are in inches, its tolerances have the inch numbers with the unit millimetre (.010 inch is 0.010 mm), 25 times too small. Each has the doubt `unit_not_of_dimensions`, and no tolerance of another file has it. `ctc_02` #82 says 0.254 mm, the drawing 0.25; nothing doubts it. `ftc_07` has two frames of .040 at maximum material with .045 MAX to A, B, C; the file makes two tolerances of each, #14544 and #14579, #14781 and #14816, and the word MAX is lost. The first version of this table counted them as drawn, because the script did not read the word.
- **Unsupported:** 13 frames whose feature the file gives as curves or as a centre of symmetry (`stc_07` 8, all of the latter, `ftc_10` 3, `ctc_04`, `ctc_05`), and the general notes on the whole part of `ftc_06`, `ftc_07`, `ftc_10` and `stc_08`.
- **Not data:** the profile of a general note in `ftc_08`, `stc_06`, `stc_07` and `stc_10`.
- `ftc_10` #19248: the index says .08, the file 0.8, and so does the drawing of `stc_10` for the same hole.
- `no_diameter_sign` occurs on 17 tolerances: 15 of holes and slots, all drawn without the sign too, and the straightness per length of `ftc_10` and `stc_10`, which is that of lines. So here it is a doubt to look at and no fault of the files.
- **Beside the frame:** 41 tolerances have the doubt `text_at_feature`, 32 for a text at their own feature and 9 for one at another aspect with the same faces or some of them. Some texts only repeat a number (`4X`), others limit the tolerance: `L1<#h>L2` at the flatness #104 of `ftc_08`, which the drawing gives for the hatched area only, `EACH LINE ELEMENT`, `AT SURFACE F65`, `ALL SURFACES INSIDE POCKET` at the profile #483 of `stc_10`. They are counted as drawn, because the text is told with them.
- **One is counted as drawn although its text stands elsewhere:** `ftc_06` #112, position .02 to F, applies individually to 4 holes. The file has `4X INDIVIDUALLY` only at the holes of datum F; the tolerance has the doubt `text_at_datum` for it.
- **At a datum:** 49 tolerances in 7 files have the doubt `text_at_datum`. Most of the texts describe the datum feature (`4 COPLANAR SURFACES`) and do not limit the tolerance.
- **Texts told with nothing:** 44, listed by `texts_left`: 32 of the 96 texts named `semantic text`, and 12 callouts that repeat none of them, 9 of these about items that are unsupported. Most are general notes, single letters and labels, and symbols. Some are requirements that are no data: radii such as `4X R0.15 MAX` (`ftc_10`, `stc_10`), the general profile of `stc_06`, a state of restraint (`ftc_11`, `stc_08`), a taper (`ftc_06`) and the thread `M12x1.75-6H` (`ctc_04`).
- **`second_frame_alike`** occurs on 14 tolerances, seven pairs, and each time the drawing says something that the file has not as data: the word MAX (`ftc_07`, two pairs), at the surface or at the bottom of the counterbores (`ftc_10`, two pairs), in the direction X or Y (`ftc_09` and `stc_09`, one pair each), or across the hole in the horizontal direction (`ctc_03` #45). `stc_09` was taken from `ftc_09`, which is the same part.

## Compared with the callouts in the files (2026-12-22)

Four files (`ctc_04`, `ftc_07`, `stc_06`, `stc_10`) have the text of their callouts beside the data, and seven (`ctc_02`, `ctc_03`, `ctc_04`, `ftc_06`, `ftc_07`, `stc_06`, `stc_08`) the list of datums of each tolerance. The program compares them itself (`IO.CAD.PMI.TOL`, Callouts). 451 of these entries agree with everything they are about. The same exporter wrote data and callout, so that is a check of the reading and not of the drawing.

- **One differs:** `ftc_07` #15389, 4X diameter .250 +.003/-.001 in the data, of which one callout says +.003/-.000. This page counted it as right.
- **Callouts that say more** (`callout_says_more`, 11 dimensions with #15389 and 6 tolerances): the thread `M3 x 0.5-6g` of three untoleranced diameters (`stc_10` #313, #315, #317); the depths of five holes (`stc_10` #299, #301, #303, #307, #311), which are no data; `THRU` (`stc_06` #8982, #9022); and words beside frames, such as `INNER AND OUTER WALL` and `SIM REQT` (`ftc_07`). The mark of `ftc_07` #14391 is a character without a public meaning.
