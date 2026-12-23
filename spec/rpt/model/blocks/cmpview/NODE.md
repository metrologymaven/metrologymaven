---
id: RPT.MODEL.BLOCKS.CMPVIEW
title: Picture of every scan comparison
level: 4
parent: RPT.MODEL.BLOCKS
kind: task
status: leaf
phase: P1a
size: M
owners: []
claimed_by:
satisfies: [REQ-RPT.MODEL.BLOCKS-012, REQ-RPT.MODEL.BLOCKS-013]
covers: [GOM.RPT.03]
depends_on: [RPT.MODEL.DOC, RPT.MODEL.BIND.GEN, SCAN.CMP.DEV, CORE.STO.CAS]
uses_artifacts: [VIZ.CAPTURE.SHOT]
side_effect: W2
determinism: D1
cli: []
mcp: []
journal: []
updated: 2026-12-23
---

# RPT.MODEL.BLOCKS.CMPVIEW: Picture of every scan comparison

## Purpose

The first thing that a person looks for in the report of a scan: the part in the colours of its deviations, with the key and the worst places marked. It comes by itself, once for each comparison that the report lists ([D-138](../../../../../decisions/D-138-a-picture-of-every-scan-comparison.md)).

## Scope

**In:** the resolved block kind `picture` with the payload `resolved_picture@1`; the choice of the scale, the side and the marks; the parameter `pictures` of `report.generate_report@1` and of the exports; keeping the picture with the export; showing it in PDF, HTML and XLSX and naming it in CSV.

**Out:** drawing (`VIZ.CAPTURE.SHOT`, `VIZ.OVERLAY`); a view that a person chose (`RPT.MODEL.BLOCKS.VIEW`); images of a person (`RPT.MODEL.BLOCKS.TEXT`); pictures of features and of drawings.

## Requirements

- **REQ-RPT.MODEL.BLOCKS.CMPVIEW-001** When a report lists a scan comparison with at least one compared point, the system shall put a `picture` block between the heading and the table of the comparison, unless the caller set `pictures` to false.
- **REQ-RPT.MODEL.BLOCKS.CMPVIEW-002** The picture shall show the compared scan from one of the eight isometric sides, as large as its frame allows, in the colours of the map that the project has for the comparison, with the key of the map and the counts of the points that were not judged.
- **REQ-RPT.MODEL.BLOCKS.CMPVIEW-003** If the project has no stepped map for the comparison, then the system shall choose a symmetric scale with a round step that has at most 1 % of the compared points beyond its outer edges, and the block shall say that the report chose the scale and that it is no tolerance.
- **REQ-RPT.MODEL.BLOCKS.CMPVIEW-004** The picture shall mark the places of the highest and of the lowest deviation as `A` and `B` with their values, and the table of the comparison shall name the two letters. It shall also show the labels that the project has on the comparison. If one of them is at the place of `A` or `B`, one mark shall stand there and the table shall name both. A report shall add no label to the project.
- **REQ-RPT.MODEL.BLOCKS.CMPVIEW-005** If the first picture shows one of the two places only from behind or not at all, then the system shall add a second picture from a side where it can be seen, and if there is no such side among those that it tries, the block shall say so. The words below a picture shall tell a place on the far side from one that another part of the scan hides.
- **REQ-RPT.MODEL.BLOCKS.CMPVIEW-006** The payload `resolved_picture@1` shall hold the digest, width and height of the PNG, a description in words and the lines below the picture, and no byte of the image and no JSON number.
- **REQ-RPT.MODEL.BLOCKS.CMPVIEW-007** When an export that is no preview has written a report, the store shall hold every picture of it, and the journal entry of the export shall name each by its digest.
- **REQ-RPT.MODEL.BLOCKS.CMPVIEW-008** When the store has the picture of an earlier export for the same comparison, map, side, size and version of the program, the system shall show that one and not draw it again.
- **REQ-RPT.MODEL.BLOCKS.CMPVIEW-009** If a picture cannot be drawn or cannot be read from the store, then the report shall be made all the same with a sentence in its place that gives the reason.
- **REQ-RPT.MODEL.BLOCKS.CMPVIEW-010** `report.export_pdf@1` and `report.export_html@1` shall show a picture over the width of the page, unbroken, and hold its bytes in the file. `report.export_spreadsheet@1` shall show it on the sheet of the comparison. Every table of a comparison, and so `report.export_csv@1`, shall name the digest of the picture.
- **REQ-RPT.MODEL.BLOCKS.CMPVIEW-011** A picture shall have at least 200 pixels for each inch of the width of the text on an A4 page, and the pictures of a comparison shall have at most 2 MB together.
- **REQ-RPT.MODEL.BLOCKS.CMPVIEW-012** Where a picture has colours for deviations above and below zero, the words below it shall say that these can look alike in black and white.
- **REQ-RPT.MODEL.BLOCKS.CMPVIEW-013** The first picture shall show the scan from outside of the material, where outside is the side of the reference on which a deviation is positive. Of the isometric sides the system shall take one that shows both places of REQ-004 from outside, or else the one that is farther from zero, and of these the one that shows the largest area of the scan from outside. The words below the picture shall name the side.

## Acceptance criteria

- **AC-1** (REQ-001, REQ-002, REQ-004, REQ-006) Given a comparison without a map, when `fid report generate-report --json` and an export run, then the report has one `picture` block above the table of the comparison, its payload has a digest, and the table names `A` and `B` and that digest.
- **AC-2** (REQ-003) Given deviations of up to 0.06 mm without a stray point, then the scale has nine bands and no compared point is beyond it; given one point of 5 mm among a thousand, then the step stays that of the others, and the lines below the picture say that the report chose the scale.
- **AC-3** (REQ-005) Given a closed part whose largest deviation is on the far side, when a report is generated, then it has two pictures and the second one shows the place without the mark of a hidden point.
- **AC-4** (REQ-007, REQ-008) Given an export, when the same report is exported again as PDF, HTML and XLSX, then all three hold the same bytes of the picture, the store has them, and nothing is drawn a second time.
- **AC-5** (REQ-009) Given a computer whose policy forbids pictures, or a store that lost one, when a report is exported, then the export succeeds and says why there is no picture.
- **AC-6** (REQ-010) Given the files of AC-4, when PDF and HTML are opened by independent programs, then the decoded pixels are those of the stored PNG; `report.export_csv@1` names the digest.
- **AC-7** (REQ-011) Given a scan of 300,000 points, then the picture is at least 1339 pixels wide and the pictures of the comparison have at most 2 MB; the time is recorded in the pull request.
- **AC-8** (REQ-001) Given `--pictures false`, or a comparison without a compared point, then the report has no `picture` block and says nothing about one.
- **AC-9** (REQ-004) Given a comparison with labels at its extremes, when a report is exported, then one mark stands at each of the two places, the table names the letter and says that the project has a label there, and the project has as many labels as before.
- **AC-10** (REQ-004, REQ-012) Given a part with a bump and a dent, when a report is made, then the table calls the bump the highest deviation and the dent the lowest one, whichever is farther from zero, and the words below the picture warn of a print in black and white.
- **AC-11** (REQ-013) Given a scan of a face that faces down and one of a face that faces up, when a report is made, then the picture of the first is taken from below and that of the second from above, and both show the two places, also if the triangles of the scan go round the wrong way; given something of the scan before one of the two places, then the picture is taken from another side that shows both; given a closed part with a bump of 0.2 mm on its underside and a dent of 0.1 mm on its top, then the first picture is taken from below and the second one shows the dent.

## Design

- **Registry commands:** none of its own. `report.generate_report@1`, `report.export_pdf@1`, `report.export_html@1`, `report.export_spreadsheet@1` and `report.export_csv@1` get `pictures: bool = true`. An export of a digest shows what the report with this digest has.
- **Data structures:** payload `resolved_picture@1 { schema, key, digest, width, height, alt, lines }`; `width` and `height` are decimal strings.
- **Algorithm:** take the values of the field; the scale is the smallest step of 1, 2 or 5 times a power of ten of which 3.5 steps hold 99 % of the absolute deviations; take the outward normal of the reference at the two extremes and at up to 2,000 points of the scan; rank the eight isometric sides by the extremes that they show from outside, then by the projected area in steps of 5 %; frame the scan; mark the two extremes; test whether a surface, or for a cloud a nearer point, hides them; draw; store by digest.
- **Errors:** none of its own: every reason is a sentence in the report.
- **Determinism:** D1. From the first export on the stored bytes are used.
- **Performance budget:** a picture of 300,000 points in under 5 s on the reference profile [unverified].
- **Crates:** `fid-compose` draws and places the block, `fid-report-pdf` and `fid-report-out` show it. No report crate links a VIZ crate (CONSTITUTION §2.1).

## Test fixtures

Made in the tests: a closed plate with a dent on its underside, a cloud, and a project without a map. No scan of a customer.

## Build prompt

> In `fid-compose`, give every scan comparison of a report a picture by the code of `capture.take_screenshot@1` (`capture/still.rs`): the isometric view that shows the front of the scan, the map of the project or a symmetric scale of nine bands, the highest and lowest deviation as labels `A` and `B`, a second side when one of them is hidden. Put the digest into a resolved block `picture` (`resolved_picture@1`), store the bytes when an export is written, name them in `blob_refs`, and take a stored one for the same inputs. In `fid-report-pdf` embed the RGB PNG as an image object without decoding it, in `fid-report-out` as a data URL in HTML and as a drawing in XLSX. Never fail a report for a picture. Acceptance: AC-1 to AC-11.

## Open questions

- A scan that belongs to another stage than the active one is drawn only if the active stage has the same points; otherwise the report gives the reason.
- A scan that lies on its reference with the wrong side out: the window of the program finds this by a check of its own. The page of the comparison is to say it too, by the same check, once both can use it.
- Tolerance limits of a comparison are not known to the project yet, so the picture marks the highest and the lowest deviation and calls nothing outside.
- **A scan that was joined with the wrong side out.** The side is taken from the reference, so the picture shows the right side of such a scan too. A renderer that draws the backs of triangles grey shows it grey there, which is true, but the report does not yet say why.
- **The choice of the side (2026-12-23).** The report chooses it itself (REQ-013). It is to be replaced by the view `fit:best` of `capture.take_screenshot@1`, so that a picture and a report take the same side.
- **A flat face.** It is as wide as the room beside the key. Seen at a slant it is less high than wide, so the frame stays empty above and below it.
- **Scan and reference stand twice on a page with one comparison**, in its head and in the table. The table of a CSV file or of a sheet has no head, so the two rows stay.
- **Black and white (2026-12-23).** The two sides of the scale have nearly the same greys: 208, 167, 123 and 76 of 255 above zero, 200, 152, 104 and 57 below it. The sign can then be read at `A` and `B` only, and REQ-012 has the report say so. A pattern on one side would show it everywhere; it belongs to the colouring that the window has too (`fid-overlay`).
- **A label over its place.** The label of a place can cover a part of the dent that it names. Where labels stand is decided by the drawing that all pictures share.

## Children

_Leaf: none._
