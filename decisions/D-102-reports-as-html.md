---
id: D-102
title: Reports as one HTML file
status: accepted
raised_by: the path from an imported file to a report on 2026-12-22
blocks: []
decide_by: 2026-12-22
updated: 2026-12-22
---

# D-102: Reports as one HTML file

## Question

Which form does a report have for a reader who opens it in a browser, on a phone or with a screen reader, and which leaf owns it?

## Context

[RPT.OUTPUT](../spec/rpt/output/NODE.md) specifies PDF, CSV, XLSX and results formats. It has no HTML. A PDF fixes the page and the size of the text, and its tables are hard to read on a small screen.

## Options

| Option | For | Against |
|---|---|---|
| PDF only | One format to maintain | Poor on small screens and for screen readers |
| HTML from the display list of the PDF | Same picture | Positioned text, no tables for a screen reader |
| HTML from the blocks as the PDF engine reads them | Real tables, and the same digits, notes and refusals as in the PDF | A second renderer with its own version |

## Decision

Under [D-052](D-052-autonomous-zero-human-bottlenecks.md), the third option:

1. `report.export_html@1` writes one file. It reads every block with the reader of the PDF layout (`fid_report_pdf::layout::content`). A block that the PDF refuses is refused here too.
2. The file loads nothing and runs nothing. Its content security policy allows only the style in the file.
3. Text of the project is escaped. Control characters, and characters that change the direction of text, are replaced with U+FFFD.
4. Each page of the report is a section. A page number is the number of its section, because a browser has no fixed pages.
5. The metadata record of the PDF export is in a `meta` element. The renderer has its own ID and version (`html`, `1.0.0`).
6. A row can be copied out of the file without its table. So a table that has the notes of its signs for each row (`row_notes`) shows them in full in a last column.
7. The command follows REQ-RPT.OUTPUT-002, -003, -005, -007 and -008.
8. No line ends within a number, between a number and its unit, or within an identifier that a table gives as such, on a screen or on paper: half of a number reads as another number.
9. The result of every export has `left_out` as that of `report.generate_report@1` does (REQ-RPT.MODEL.BIND.GEN-010), so a person who exports without looking first is told what is missing. A workbook has it as the sheet `Not in this report`, and a CSV export as the file `<base>-not-in-report.csv`, because a comment within a file of values would break its readers. The name has no number, so the next export with the same base replaces the file. When that export has nothing to say there, or fewer tables, it removes no file, and `leftovers` in its result names those of the earlier one.
10. On paper nobody can scroll to the last columns. So the export measures each table for an A4 page, with the fonts of the PDF. Words are broken where that brings all columns onto the page, the longest first, and values never. If even that is not enough, a form is refused as in the PDF when the PDF refuses it, and any other table gives the warning `report.table_wide`: a browser may print the page smaller or without the last columns. In such a table no word of up to six characters is broken, and in no table one of a comparison with the limits or of a status in a file. Another font of the reader's computer can need up to about a tenth more room, for which the margins of the page have a reserve.

## Consequences

- A leaf for the HTML export below `RPT.OUTPUT` has to be written in a spec expansion. Until then this decision is its only specification, and no leaf is marked built for it.
- Images, charts and views are missing as in the PDF. They need a form for HTML when the PDF gets them.
