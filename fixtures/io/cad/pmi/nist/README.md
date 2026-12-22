# The AP242 files of the NIST MBE PMI project

The files themselves are **not in this repository**. D-038 allows outside data in the test suites only as an optional local file with a digest. Here are the digests and what this program reads from the files (`expected.txt` the dimensions, `expected-datums.txt` the datums), and what became of the comparison with the drawings.

**Source:** [MBE PMI Validation and Conformance Testing](https://www.nist.gov/ctl/smart-connected-systems-division/smart-connected-manufacturing-systems-group/mbe-pmi-0), National Institute of Standards and Technology, whom we thank for them. Archive `NIST-PMI-STEP-Files.zip`, fetched 2026-12-22, SHA-256 `8fa78429e6d8d9b0d7681d223b6aa9ec98c3772185c55b1a0e3679b21c181911`.

**Terms** as the page has them on that day, in our words: the test cases, models and STEP files may be used without restriction; an acknowledgement is welcome; the NIST logo may not be used for promotion, and use of the files is no endorsement by NIST.

**They have errors.** NIST says that they are no reference files: different CAD programs wrote them, whose names were removed, and other checkers report faults too.

To repeat the test:

    curl -L -o nist.zip https://www.nist.gov/document/nist-pmi-step-files
    unzip nist.zip
    FID_NIST_PMI=$PWD/NIST-PMI-STEP-Files cargo test -p fid-io-pmi --test dim --test dat of_nist -- --ignored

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

- **Wrong:** `ftc_09` #9251: the drawing has .315 inch with 8 mm beside it; the file says 8.0 with the unit inch. It is taken by its word, with the doubt `differs_from_model`, because the face it belongs to has a diameter of 8 mm. The other seven are in `stc_09` (#7689, #7742, #8125, #8178, #8243, #8350, #8604): straight widths, lengths and chamfers, which the file calls curve lengths. Three of them lie on planes and have the doubt `curve_length_on_planes`; the others lie on edges and cylinders and have none.
- **Wrong faces:** `ftc_06` #149, #150 and `stc_06` #8654, #9022 are tied to planes that are one and the same or not as far apart as the value (`differs_from_model`); `stc_10` #299, #303 and #307, counterbores of 10 mm, have a plane among their faces (`plane_in_round_size`), and the first and the last also a wall of a smaller hole (`face_of_other_size`).
- No other dimension of the 17 files has one of these doubts.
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
- **Not data:** that L1 and L2 of `ftc_10` are movable; the file says it only in the text of a note.
- **Faces of the datum:** four files leave nine datum features without a face and tie the face to the datum itself. The first version of the mapper reported these nine as without a face, and this page said that the file has none; the review found it.
- Three files (`ftc_08`, `ftc_11`, `stc_10`) tie a datum feature to its face through a second aspect (`IO.CAD.PMI.READ`, REQ-012).
