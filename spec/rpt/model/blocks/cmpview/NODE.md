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
- **REQ-RPT.MODEL.BLOCKS.CMPVIEW-002** The picture shall show the compared scan from the isometric side, as large as its frame allows, in the colours of the map that the project has for the comparison, with the key of the map and the counts of the points that were not judged.
- **REQ-RPT.MODEL.BLOCKS.CMPVIEW-003** If the project has no stepped map for the comparison, then the system shall choose a symmetric scale with a round step that has at most 1 % of the compared points beyond its outer edges, and the block shall say that the report chose the scale and that it is no tolerance.
- **REQ-RPT.MODEL.BLOCKS.CMPVIEW-004** The picture shall mark the places of the highest and of the lowest deviation as `A` and `B` with their values, and the table of the comparison shall name the two letters. It shall also show the labels that the project has on the comparison. If one of them is at the place of `A` or `B`, one mark shall stand there and the table shall name both. A report shall add no label to the project.
- **REQ-RPT.MODEL.BLOCKS.CMPVIEW-005** If the scan hides one of the two places in the first picture, then the system shall add a second picture from a side where it can be seen, and if there is no such side among those that it tries, the block shall say that the place is hidden.
- **REQ-RPT.MODEL.BLOCKS.CMPVIEW-006** The payload `resolved_picture@1` shall hold the digest, width and height of the PNG, a description in words and the lines below the picture, and no byte of the image and no JSON number.
- **REQ-RPT.MODEL.BLOCKS.CMPVIEW-007** When an export that is no preview has written a report, the store shall hold every picture of it, and the journal entry of the export shall name each by its digest.
- **REQ-RPT.MODEL.BLOCKS.CMPVIEW-008** When the store has the picture of an earlier export for the same comparison, map, side, size and version of the program, the system shall show that one and not draw it again.
- **REQ-RPT.MODEL.BLOCKS.CMPVIEW-009** If a picture cannot be drawn or cannot be read from the store, then the report shall be made all the same with a sentence in its place that gives the reason.
- **REQ-RPT.MODEL.BLOCKS.CMPVIEW-010** `report.export_pdf@1` and `report.export_html@1` shall show a picture over the width of the page, unbroken, and hold its bytes in the file. `report.export_spreadsheet@1` shall show it on the sheet of the comparison. Every table of a comparison, and so `report.export_csv@1`, shall name the digest of the picture.
- **REQ-RPT.MODEL.BLOCKS.CMPVIEW-011** A picture shall have at least 200 pixels for each inch of the width of the text on an A4 page, and the pictures of a comparison shall have at most 2 MB together.
- **REQ-RPT.MODEL.BLOCKS.CMPVIEW-012** Where a picture has colours for deviations above and below zero, the words below it shall say that these can look alike in black and white.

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

## Design

- **Registry commands:** none of its own. `report.generate_report@1`, `report.export_pdf@1`, `report.export_html@1`, `report.export_spreadsheet@1` and `report.export_csv@1` get `pictures: bool = true`. An export of a digest shows what the report with this digest has.
- **Data structures:** payload `resolved_picture@1 { schema, key, digest, width, height, alt, lines }`; `width` and `height` are decimal strings.
- **Algorithm:** take the values of the field; the scale is the smallest step of 1, 2 or 5 times a power of ten of which 3.5 steps hold 99 % of the absolute deviations; frame the scan; mark the two extremes; test whether a surface, or for a cloud a nearer point, hides them; draw; store by digest.
- **Errors:** none of its own: every reason is a sentence in the report.
- **Determinism:** D1. From the first export on the stored bytes are used.
- **Performance budget:** a picture of 300,000 points in under 5 s on the reference profile [unverified].
- **Crates:** `fid-compose` draws and places the block, `fid-report-pdf` and `fid-report-out` show it. No report crate links a VIZ crate (CONSTITUTION §2.1).

## Test fixtures

Made in the tests: a closed plate with a dent on its underside, a cloud, and a project without a map. No scan of a customer.

## Build prompt

> In `fid-compose`, give every scan comparison of a report a picture by the code of `capture.take_screenshot@1` (`capture/still.rs`): view `fit:isometric`, the map of the project or a symmetric scale of nine bands, the highest and lowest deviation as labels `A` and `B`, a second side when one of them is hidden. Put the digest into a resolved block `picture` (`resolved_picture@1`), store the bytes when an export is written, name them in `blob_refs`, and take a stored one for the same inputs. In `fid-report-pdf` embed the RGB PNG as an image object without decoding it, in `fid-report-out` as a data URL in HTML and as a drawing in XLSX. Never fail a report for a picture. Acceptance: AC-1 to AC-8.

## Open questions

- A scan that belongs to another stage than the active one is drawn only if the active stage has the same points; otherwise the report gives the reason.
- A scan that lies on its reference with the wrong side out: the window of the program finds this by a check of its own. The page of the comparison is to say it too, by the same check, once both can use it.
- Tolerance limits of a comparison are not known to the project yet, so the picture marks the highest and the lowest deviation and calls nothing outside.
- **Black and white (2026-12-23).** The two sides of the scale have nearly the same greys: 208, 167, 123 and 76 of 255 above zero, 200, 152, 104 and 57 below it. The sign can then be read at `A` and `B` only, and REQ-012 has the report say so. A pattern on one side would show it everywhere; it belongs to the colouring that the window has too (`fid-overlay`).
- **A label over its place.** The label of a place can cover a part of the dent that it names. Where labels stand is decided by the drawing that all pictures share.

## Children

_Leaf: none._
