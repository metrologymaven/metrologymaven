---
id: RPT.BALLOON.AUTO.PROPOSE
title: Batched balloon and characteristic proposal command
level: 4
parent: RPT.BALLOON.AUTO
kind: feature
status: leaf
phase: P1a
size: M
owners: []
claimed_by:
built_in: [fid-report]
built_pr: 816
satisfies: [REQ-RPT.BALLOON.AUTO-003, REQ-RPT.BALLOON.AUTO-004]
covers: []
depends_on: [RPT.BALLOON.AUTO.TEXT, RPT.BALLOON.AUTO.PARSE, RPT.BALLOON.CHAR, CORE.JRN.BR, CORE.BUS.PIPE]
side_effect: W1
determinism: D0
cli: [fid report propose-balloons]
mcp: [report_propose_balloons]
journal: [report.propose_balloons@1]
updated: 2026-12-23
---

# RPT.BALLOON.AUTO.PROPOSE: Batched balloon and characteristic proposal command

## Purpose

Turns a 2D drawing into a numbered list of proposed balloons and characteristics in one command (`report.propose_balloons@1`, W1). It reads the text of the sheets, parses the callouts, accepts texts that an OCR or vision program read from a scanned sheet, finds a free place and the drawing zone for each balloon, and makes a ready characteristic of every callout that is clear. A person looks at the list and adopts what they accept: each accepted proposal becomes one `report.add_char_balloon@1`, all of them or none.

## Scope

**In:**
- Command `report.propose_balloons@1` (W1; CLI `fid report propose-balloons`, MCP `report_propose_balloons`). It changes neither the balloon register nor the characteristics
- `auto_text`, then the texts given by the caller (validated as `UntrustedText` inside the sheet), then `auto_parse`, drawing zones from a stated grid, free places for the balloons, and numbers that go on after the highest one in use
- From a parsed callout to the input of `report.add_char_balloon@1`, or a remark that says why there is none
- Adoption: the accepted proposals, changed or not, as one atomic series of `report.add_char_balloon@1`, with the text as drawn, its place and its origin as attributes of each characteristic

**Out** (and which node owns it instead):
- Running an LLM or vision model inside the command engine (external/MCP or local adapter supplies optional OCR candidate boxes as untrusted input)
- Proposal Inbox UI rendering (`VIZ.INBOX`)
- The branch that the event goes to (`CORE.BUS.ROUTE`)
- The rules of a characteristic and of a balloon (`RPT.BALLOON.CHAR`, `GDT.CHAR.MODEL.CMDS`, `RPT.BALLOON.REG`)

## Requirements

- **REQ-RPT.BALLOON.AUTO.PROPOSE-001** `report.propose_balloons@1` shall change no balloon and no characteristic; its only effect is its own event.
- **REQ-RPT.BALLOON.AUTO.PROPOSE-002** Every proposal shall have its balloon number, sheet, anchor and label `SheetPoint`, drawing zone, origin (`vector_parse` or `ocr_candidate`), the parsed callout with its raw `UntrustedText`, area, confidence and reasons, and either a ready characteristic or a remark that says why there is none.
- **REQ-RPT.BALLOON.AUTO.PROPOSE-003** When a sheet is `raster_only` and no OCR candidates are given for it, the command shall propose nothing for it and answer the diagnostic `report.raster_sheet_needs_ocr`.
- **REQ-RPT.BALLOON.AUTO.PROPOSE-004** When an OCR candidate is not inside its sheet, the command shall fail with `report.balloon_off_sheet`; every other candidate goes through `auto_parse`, and each proposal that depends on one is marked `ocr_text`.
- **REQ-RPT.BALLOON.AUTO.PROPOSE-005** When proposals are adopted, the system shall run `report.add_char_balloon@1` for each with its number and the authored decimal strings, or change nothing.
- **REQ-RPT.BALLOON.AUTO.PROPOSE-006** Running `report.propose_balloons@1` twice on the same drawing revision, register state and parameters shall produce byte-identical proposals (D0).
- **REQ-RPT.BALLOON.AUTO.PROPOSE-007** Any principal that may write shall be able to adopt proposals, and the journal entry shall name it (D-072).
- **REQ-RPT.BALLOON.AUTO.PROPOSE-008** A callout with the confidence `low`, or with a part that the characteristic model cannot hold, shall have no ready characteristic.
- **REQ-RPT.BALLOON.AUTO.PROPOSE-009** An OCR candidate that lies on a text of the PDF shall have no effect on any proposal.
- **REQ-RPT.BALLOON.AUTO.PROPOSE-010** If a callout got a balloon after the list was made that is not from the list, then the system shall refuse the adoption of its proposal with `report.proposal_stale`.
- **REQ-RPT.BALLOON.AUTO.PROPOSE-011** If a sheet has another size than when the list was made, then the system shall refuse the adoption of its proposals with `report.proposal_stale`.
- **REQ-RPT.BALLOON.AUTO.PROPOSE-012** If the balloon at a callout was carried from a drawing with another text there, then the callout shall be proposed with the remark `callout_changed`.
- **REQ-RPT.BALLOON.AUTO.PROPOSE-013** A ready characteristic shall hold the text of the drawing, its area, its origin and, for a callout such as `4X`, the number of features.

## Acceptance criteria

- **AC-1** Given `fixtures/rpt/balloon/auto/vector_bracket.pdf`, dialect ASME and unit mm, when `report.propose_balloons@1` runs, then it gives 15 proposals numbered 1 to 15 with the zones, kinds and remarks written down in the test: ten have a ready characteristic with the authored decimal strings; no balloon is on a text, on another balloon or on a leader line; and the register and the characteristics are unchanged.
- **AC-2** Given AC-1, when a person adopts the ten as they are and two with a tolerance they add, then 12 characteristics and balloons exist with the proposed numbers; an agent does the same on its own branch; a series with one refused proposal changes nothing; and the next call proposes only the three that are left.
- **AC-3** Given `scanned_only.pdf` without candidates, then there is no proposal and the diagnostic is `report.raster_sheet_needs_ocr`; given the candidates of `ocr_candidates_5.json`, then there are five proposals of origin `ocr_candidate`, of which the four dimensions are ready and the frame is not.
- **AC-4** (replay) Given the event of AC-1 and the state before it, replay yields `IDENTICAL`, and `DIVERGENT` for other parameters, another digest or another register; the events of AC-2 replay `IDENTICAL` by the rules of `RPT.BALLOON.CHAR`.
- **AC-5** Given every form of callout that the parser knows, then each gives the kind or the remark that the test states, and each ready one is accepted by `report.add_char_balloon@1`.
- **AC-6** Given `split_callouts.pdf`, in which each part of a frame and of a dimension is a text of its own, when candidates lie on the callouts as a whole or word by word, also with wrong digits, then the proposals are the same as without candidates; when a candidate stands next to a callout and changes how it reads, then the proposal is marked `ocr_text`, and if the callout was complete without the candidate, it has no ready characteristic.
- **AC-7** Given two lists of one drawing and adoptions from both, in either order, or a balloon that a person added by hand with any number, then no callout gets a second balloon for the same requirement; a list that is not the one of its event is refused; so is every proposal on a scan that got another size since.
- **AC-8** Given a balloon that was carried from a drawing with another text, then its callout is proposed with `callout_changed` and `balloon_at_same_place`; given `2X` callouts, then the ready characteristic, added by hand, has the number of features in the exported table.

## Design

- **Registry command:** `report.propose_balloons@1(drawing_rev, sheets?, dialect?, default_unit?, zone_grid?, ocr_candidates?) -> Proposals { drawing_rev, dialect, proposals, sheets }` (W1). Which branch the event goes to is the bus's affair, so the command has no parameter for it.
- **Proposal:** `{ number, sheet, anchor, label, zone?, origin, callout: ParsedCallout, characteristic: CharacteristicInput?, remarks, balloons }`. `balloons` are those that were on the callout already; any other one there later makes the proposal stale. Per sheet there is also what is *not* proposed: every line that is not a callout, with its text and place, because it may hold a requirement in a form that the parser does not know (`(12.0 ±0.1)`); the numbers of callouts that have balloons already, of texts outside the sheet, and of candidates that were left out; and what the file has that was not read. A text outside the sheet is not read, because nobody sees it; but a callout that it stands next to has no ready characteristic (`unclear`), because a part of it may be cut off.
- **Ready characteristics:** for dimensions with deviations, limits or a fit, and for frames. A plain length becomes the kind `Length` with the remark `kind_assumed`, because a drawing does not say whether it is a width or a distance. There is none, and a remark says why, for `low` callouts (so for every frame on a scan, because nobody can tell whether all of its compartments were read), numbers such as `.5` with the unit mm (`unit_doubtful`), dimensions without a tolerance (the general tolerance is not read), basic and reference dimensions, threads, surface texture, chamfers (QIF has no such kind), fits of two parts (`H7/g6`), and modifiers that need a value (projected, unequal). The sign for concentricity becomes `Coaxiality` in ISO and needs a stated dialect. A frame without a material modifier gets `NONE`, also where a standard gives that a meaning.
- **Several features:** `4X` gives one proposal with the remark `several_features`; the count goes into the attributes. Whether an inspector needs four characteristics is for the person to say.
- **Remarks on ready ones:** `text_near` if another text stands one letter height from the callout, or four along it, or if a part of its line could not be read: `ALL OVER` or `BOTH SIDES` changes what the requirement means. `unit_from_sheet` if the unit is from a note on the sheet and nobody stated one. `callout_changed` if the balloon at the callout was carried from a drawing with another text there.
- **Numbers:** by sheet, then from top to bottom and from left to right. Adoption uses the proposed numbers, so a number that is left out leaves a gap (`report.renumber_balloon@1` closes it), and a number that another balloon took in the meantime refuses the series.
- **Already there:** a callout has its balloons if as many of them have their anchor on it as the line has requirements. If some are missing, the line is proposed again in whole, marked `balloon_at_same_place`. A balloon whose anchor is on several lines that touch each other counts for one of them; until all of these lines have their balloons, each without enough of its own is proposed again. A balloon that was carried from a drawing with another text there does not count.
- **Places:** a balloon has a radius of 4 mm and 1 mm of free space around it [unverified: `UX.REPORT.BALLOON` will set both]. Eight directions are tried in twelve rings. A place is free if it is on the sheet and has no text, no balloon and no leader line in it, and if its own leader line meets no balloon. If there is none, the first place is used and marked `no_free_place`. Drawn lines of the part are not looked at, and a leader line may cross a text. The sheet is divided into squares of 1 mm or more with a table of sums, so that the cost per place does not depend on the amount of text.
- **Zones:** the grid has to be stated: number of columns and rows, the edge they are counted from, and the divided area. There is no default, because the standards differ. The letters leave out I and O.
- **OCR candidates:** `{ sheet, text, bbox, font_h_cmm, angle_mdeg? }`, at most 5 000 with 1 MiB of text. One that shares more than a quarter of the smaller area with a text of the PDF is left out, because the PDF is right; so is one that repeats another candidate. Candidates with different texts on each other have no ready characteristic (`ocr_conflict`). The sheet is read without and with the candidates: a callout of the PDF that only the candidates change is marked `ocr_text`, it keeps the unit it has without them, and one that lost a part of its line has no ready characteristic. A callout that was complete without the candidates never has one if they change it: `12.0 ±0.1` with a `5` next to it is not ±0.15. If it is only a note with them (`SEE 12.0 ±0.1`), it is proposed as the PDF has it, also not ready.
- **Event:** `{ kind, params, result_digest }`. The list itself is worked out again when it is needed, from the state before the command; the register must be the one of that time.
- **Adoption:** `adopt(gdt, register, env, principal, (event, proposals), { plan, dialect?, accepted })` compares the list with the digest of its event, runs on copies of both states, and puts them in place at the end. It is no command of its own: the journal gets the events of `report.add_char_balloon@1`. The attributes are `drawing_text`, `drawing_area` (`x0 y0 x1 y1` in 0.01 mm), `drawing_origin` and `drawing_count`.
- **Errors:** `report.bad_params`, `report.not_found`, `report.balloon_off_sheet`, `report.limit_exceeded` (2 000 proposals, 5 000 candidates, 1 MiB of their text), `report.text_invalid`, `report.store_invalid`, the errors of `report.extract_drawing_text@1`; adoption: `report.proposal_incomplete`, `report.proposal_stale` and the errors of `report.add_char_balloon@1` with the number of the proposal.
- **Determinism:** D0.
- **Performance budget:** 50-callout drawing proposed in < 200 ms [unverified].
- **Crate:** `fid-report` (module `balloon::auto_propose`).

## Test fixtures

`fixtures/rpt/balloon/auto/vector_bracket.pdf`, `scanned_only.pdf`, `two_sheets.pdf`, `empty_sheet.pdf`, `cut_off.pdf`, `split_callouts.pdf` and `ocr_candidates_5.json` (project-authored, CC-BY-4.0).

## Build prompt

> In crate `fid-report`, add module `balloon::auto_propose` implementing `report.propose_balloons@1` (W1) as designed above: `auto_text`, validated untrusted `ocr_candidates`, `auto_parse`, zones from a stated grid, free places, numbers, and a ready `CharacteristicInput` only for what was read completely and the model can hold. Add `adopt`, atomic over both states, which runs `report.add_char_balloon@1` per accepted proposal. Tests AC-1..AC-7. Rules: CONSTITUTION §8 (no panic, no `unsafe`, no `unwrap`/`expect`), D-072 (every principal may adopt), C6 (untrusted text).

## Open questions

- **Frames on scans** are never ready. A vision program could also report the compartments that it sees; then they can be compared like drawn ones.
- The Proposal Inbox (`VIZ.INBOX`) has to show the list and call `adopt`.
- **General tolerances:** a dimension without its own tolerance is the most common callout of many drawings. A node of its own could read the stated general tolerance once a person has confirmed it.
- **Real drawings:** not tried; the samples are synthetic.

## Children

_Leaf: none._
