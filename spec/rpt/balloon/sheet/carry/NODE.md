---
id: RPT.BALLOON.SHEET.CARRY
title: Carry balloons forward to a new drawing revision
level: 4
parent: RPT.BALLOON.SHEET
kind: feature
status: leaf
phase: P1a
size: S
owners: []
claimed_by:
built_in: [fid-report, fid-compose]
built_pr: 806
satisfies: [REQ-RPT.BALLOON.SHEET-006]
covers: []
depends_on: [RPT.BALLOON.SHEET.IMPORT, CORE.BUS.PIPE]
side_effect: W2
determinism: D0
cli: [fid report carry-drawing-balloon]
mcp: [report_carry_drawing_balloon]
journal: [report.carry_drawing_balloon@1]
updated: 2026-12-23
---

# RPT.BALLOON.SHEET.CARRY: Carry balloons forward to a new drawing revision

## Purpose

When a drawing is revised, most callouts stay where they were. This leaf copies the balloons of an earlier drawing revision onto a newly imported one: each carried balloon keeps its number, characteristic link and positions, gets a new balloon ID, and the new revision records which old balloon each one came from. Balloons are written through a `BalloonSink` trait that the balloon register implements, so this leaf has no code dependency on `RPT.BALLOON.REG` (which depends on the sheet module) and no dependency cycle arises.

## Scope

**In:**
- `report.carry_drawing_balloon@1` (W2): from-revision, to-revision, sheet map (old sheet to new sheet, default by sheet index)
- The predecessor map in the target `DrawingRevision` (`carried_from`)
- The `BalloonSink` trait (`list`, `check_add`, `commit_add`), implemented by the register as `RegisterSink`
- Reporting balloons that could not be carried (no mapped sheet, or off the new sheet's bounds)

**Out** (and which node owns it instead):
- Importing the new revision and sheet bounds (`RPT.BALLOON.SHEET.IMPORT`)
- Balloon numbering rules and storage (`RPT.BALLOON.REG`)
- Finding the place to which a callout has moved: not in scope

## Requirements

- **REQ-RPT.BALLOON.SHEET.CARRY-001** When `report.carry_drawing_balloon@1` runs, the system shall create on the target revision one balloon per carried source balloon with the same number, characteristic link, anchor and label positions, and a new UUIDv7 ID, and journal one event.
- **REQ-RPT.BALLOON.SHEET.CARRY-002** The target revision shall record, for every carried balloon, the ID of its predecessor balloon in the source revision.
- **REQ-RPT.BALLOON.SHEET.CARRY-003** If a source balloon's sheet has no mapped target sheet, or its anchor or label lies outside the target sheet bounds, then the system shall not carry it and shall list it in the result as `not_carried` with the reason.
- **REQ-RPT.BALLOON.SHEET.CARRY-004** If the target revision already has balloons, belongs to a different part revision, or has a sheet that is not ready, then the command shall fail with error `report.carry_target_invalid` and journal nothing.
- **REQ-RPT.BALLOON.SHEET.CARRY-005** The source revision and its balloons shall remain unchanged.
- **REQ-RPT.BALLOON.SHEET.CARRY-006** The answer shall name each carried balloon at which the target drawing has another text, or none, where the drawing that its characteristic was read from has one (`changed`), with both texts, and each for which nobody can tell (`not_compared`), with the reason: a sheet without readable text, a balloon beside every text, or the same callout with another text beside it or other notes on units or general tolerances.

## Acceptance criteria

- **AC-1** Given fixture `fixtures/rpt/balloon/carry_two_revs` (revision B with two sheets and ten balloons; revision C imported with two sheets of the same size and no balloons), when `fid report carry-drawing-balloon --from B --to C --json` runs, then C has ten balloons with B's numbers, links and positions, new IDs, and a predecessor map of ten entries; B is unchanged.
- **AC-2** Given revision C whose sheet 2 is 10000 units narrower, then balloons on sheet 2 beyond the new width are listed `not_carried` with reason `off_sheet` and all others are carried.
- **AC-3** (error path) Given AC-1, when the carry runs again into C, then it fails with `report.carry_target_invalid` and the journal length is unchanged.
- **AC-4** (replay) Given the journal after AC-1, when replayed in exact mode, then the outcome is `IDENTICAL` and the new balloon IDs are unchanged.
- **AC-5** Given `vector_bracket.pdf` as revision A with balloons on `60.00 ±0.05` and `18.50 ±0.05`, and `vector_bracket_b.pdf` as revision B, which has `60.30 ±0.02` at the first place, when the balloons are carried from A to B, then `changed` names the first with both texts and `not_compared` is empty; linked to the characteristic of its new text and carried on to `vector_bracket_c.pdf`, each balloon is compared with the revision that its characteristic is from.

## Design

- **Registry command:** `report.carry_drawing_balloon@1(from: DrawingRevId, to: DrawingRevId, sheet_map: Option<Vec<(SheetId, SheetId)>>) -> { carried: Vec<(BalloonId, BalloonId)>, not_carried: Vec<(BalloonId, Reason)>, committed: bool, changed: Vec<Compared>, not_compared: Vec<Compared> }`, `Compared { number, from_revision, note }`: W2, `--json`, `--dry-run`. A dry run makes the same checks and returns `committed: false`; the new IDs it shows are not used afterwards.
- **Trait:** `BalloonSink { fn list(&self, rev) -> Vec<BalloonView>; fn check_add(&self, sheets: &dyn SheetInfo, rev, &[BalloonView]) -> Result<(), SinkError>; fn commit_add(&mut self, Vec<BalloonView>, &CarryEvent); }`. `check_add` changes nothing; `commit_add` takes only balloons that `check_add` accepted and cannot fail. `BalloonView` holds the ID, number, sheet, characteristic, anchor, label and zone.
- **Algorithm:** validate target → default sheet map by index → per source balloon in number order: map sheet, bounds check through `SheetInfo`, new ID → `check_add` for all → write the predecessor map → `commit_add` → one event. Everything is checked before the first change, so no step needs a rollback.
- **Compared:** the revision that a characteristic was read from, and the place of the balloon there, are those of the first carry in the chain, as the journal has them: a balloon that was moved or removed on the old drawing later changes nothing. A balloon that was linked by hand has no earlier drawing. The lines of text below the anchor are compared without blanks, then the texts right beside them and the notes on units and general tolerances of the whole drawing. If any other note differs, the row says so beside `reads the same`. It is worked out for each answer and is no part of the event.
- **Zone:** the drawing zone is copied with the balloon, because it describes the same callout position.
- **Sheet map:** a map may name any subset of the source sheets, and several source sheets may go to one target sheet. A sheet that is not on its revision, or a source sheet named twice, is `report.bad_params`.
- **Carry again:** a target whose balloons were all removed has no balloons, so REQ-004 lets a carry run again. `carried_from` keeps the entries of the removed balloons (IDs are never reused).
- **Event:** `{from, to, sheet_map, default_map, target_sheets, carried, not_carried, balloons_digest, result_digest}`. `sheet_map` is the map that was used, also when it was the default. `target_sheets` has the size of each mapped target sheet at that time, because the size of a raster sheet can be stated again later. On replay the drawing store re-checks the revisions, the sheet map, the sheet sizes, the new IDs and `result_digest`; the register re-derives the balloons from the source revision with the sizes in the event and compares them with `carried`, `not_carried` and `balloons_digest`.
- **One event, two projections:** the drawing store and the register each keep a copy of the one event. The project journal holds it once; whoever wires the command must not append both copies.
- **Drawing number:** it may differ between the two revisions, because a drawing can be renumbered when it is revised. The part revision must be the same.
- **Errors:** `report.carry_target_invalid { reason }` with reason `target_has_balloons`, `different_part_revision`, `sheet_not_ready` or `same_revision`; `report.not_found`; `report.bad_params`; `report.store_invalid` (ID generator fault); register errors passed through with their own code.
- **Determinism:** D0; IDs journaled; processing in number order.
- **Performance budget:** carry 2000 balloons in under 50 ms [unverified until measured].
- **Crate:** `fid-report` (modules `balloon::sheet::carry` and, for REQ-006, `balloon::auto_propose::carried`); the handler in `fid-compose` puts both into one answer.

## Test fixtures

- `fixtures/rpt/balloon/carry_two_revs`: `make_fixtures.py` writes blank-sheet PDFs (source, same size, narrower sheet 2, one sheet, lower sheets), a two-page TIFF that does not state its size, and `carry_two_revs.json` with ten balloons and the expected result of nine carries, computed from the rules above in Python; CC-BY-4.0.

## Build prompt

> In crate `fid-report`, module `balloon::sheet::carry`, implement `report.carry_drawing_balloon@1` (W2, one journal event, `--json`, `--dry-run`; CLI `fid report carry-drawing-balloon`; MCP name derived).
>
> Copy every balloon of the source drawing revision to the target revision (same number, characteristic link, anchor and label; new UUIDv7 ID) through a `BalloonSink` trait that the balloon register implements (do not depend on the register module directly). Map sheets by index unless a sheet map is given; skip and report as `not_carried` any balloon with no mapped sheet or off the target sheet bounds. Record the predecessor of each carried balloon in the target revision's `carried_from` map. Refuse targets that already have balloons, belong to another part revision, or have sheets not ready (`report.carry_target_invalid`). Leave the source untouched; on any error change and journal nothing.
>
> **Acceptance tests:** AC-1 to AC-4 (fixture `fixtures/rpt/balloon/carry_two_revs`), including exact replay giving `IDENTICAL`.
>
> **Constraints:** CONSTITUTION §8 (no panic, no `unsafe`, no `unwrap`/`expect`); integers only; `BTreeMap` only. Spec: `spec/rpt/balloon/sheet/carry/NODE.md`.

## Open questions

- `RPT.BALLOON.REG` depends on the whole `RPT.BALLOON.SHEET`; depending on `RPT.BALLOON.SHEET.IMPORT` only would let this leaf use the register directly instead of the injected sink.
- The comparison of REQ-006 reads the drawing with `RPT.BALLOON.AUTO.TEXT` and `RPT.BALLOON.AUTO.PARSE`, which are not in `depends_on`: they depend on the drawings of this branch. Whether it should be a node of its own is open.
- `RPT.BALLOON.REG`: the events of `report.add_balloon@1` and `report.move_balloon@1` do not hold the sheet size, and the register's replay uses the last one. If the size of a raster sheet is later stated smaller than the position of a balloon, the replay of an honest journal is `DIVERGENT`. Since `RPT.BALLOON.SHEET.IMPORT` REQ-009 that needs a balloon that was removed or moved to another sheet first, or a journal from before that rule. A carry does not have this problem.
- `default_map`, and pairs of `sheet_map` whose source sheet has no balloons, are in the event for the record only; neither digest covers them. Their integrity rests on the hash chain of the project journal.

## Children

_Leaf: none._
