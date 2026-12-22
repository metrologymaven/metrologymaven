---
id: RPT.FORMS.FINAL.CHECK
title: Form completeness check with the authors of the content
level: 4
parent: RPT.FORMS.FINAL
kind: feature
status: leaf
phase: P1a
size: M
owners: []
claimed_by:
satisfies: [REQ-RPT.FORMS.FINAL-001, REQ-RPT.FORMS.FINAL-002, REQ-RPT.FORMS.FINAL-003, REQ-RPT.FORMS.FINAL-006]
covers: []
depends_on: [RPT.FORMS.HDR, RPT.FORMS.ROWS, RPT.FORMS.PPAP, RPT.MODEL.FMT, GDT.CHAR.INTERP, CORE.JRN, CORE.BUS.PRIN]
side_effect: [R0, R0, W2, W2]
determinism: D0
cli: [fid report check-fai, fid report check-ppap, fid report adopt-fai, fid report adopt-ppap]
mcp: [report_check_fai, report_check_ppap, report_adopt_fai, report_adopt_ppap]
journal: [report.check_fai@1, report.check_ppap@1, report.adopt_fai@1, report.adopt_ppap@1]
updated: 2026-11-19
---

# RPT.FORMS.FINAL.CHECK: Form completeness check with the authors of the content

## Purpose

Says, before anyone tries to finalise, everything that stands between an FAI or PPAP draft and a controlled record: balloons in scope without a journaled result and empty required header fields. It also names what an agent or a script wrote, so that a reader knows it; that stops nothing (D-072). The same check function is called by `RPT.FORMS.FINAL.FREEZE`, so the rules exist once.

## Scope

**In:** `FormCheckReport` type; the blocking kinds `missing_result`, `header_incomplete` and `provisional_label_missing`; the non-blocking notes `nonconforming`, `not_decidable`, `provisional_interpretation` and `written_by`; `report.check_fai@1` and `report.check_ppap@1` (R0); the library function `check_form` used by FREEZE.

**Out:** the W3 finalisation and revisions (`RPT.FORMS.FINAL.FREEZE`); row and header content (`RPT.FORMS.ROWS`, `RPT.FORMS.HDR`, `RPT.FORMS.PPAP`); disposition of nonconforming or not-decidable rows (not owned by RPT; see Open questions); profile-specific extra review steps (`TRUST.PROFILE.GATE`, applied as a bus precondition hook, not called from here).

## Requirements

- **REQ-RPT.FORMS.FINAL.CHECK-001** When `report.check_fai@1` or `report.check_ppap@1` runs for a form record at a given journal head, the system shall return a `FormCheckReport` listing every blocking condition with its kind and its balloon number or field name, sorted by kind, then ascending balloon number, then field name.
- **REQ-RPT.FORMS.FINAL.CHECK-002** If a ballooned characteristic in the form's scope has no journaled ResultRecord in the run selected for an FAI, or in any sample part of a PPAP, then the report shall contain a `missing_result` entry naming the balloon number and, for PPAP, the missing part sequence numbers.
- **REQ-RPT.FORMS.FINAL.CHECK-003** If a header field marked required by the form's field list is empty, then the report shall contain a `header_incomplete` entry naming the field ID.
- **REQ-RPT.FORMS.FINAL.CHECK-004** If a journal entry that created or changed the form record, its form 1 or form 2 entries, a balloon in scope, a characteristic in scope or a ResultRecord used by a row was committed by a principal that is no person, then the report shall contain a non-blocking `written_by` note with the entry hash, the kind and name of the principal, and the balloon number or field it affects.
- **REQ-RPT.FORMS.FINAL.CHECK-005** Rows whose decision is `NONCONFORMS` or `NOT_DECIDABLE` shall be listed as non-blocking notes and shall not make the form incomplete.
- **REQ-RPT.FORMS.FINAL.CHECK-006** The check commands shall be side-effect class R0, shall write nothing to the Record Journal, and shall return byte-identical canonical reports for the same form record and journal head.
- **REQ-RPT.FORMS.FINAL.CHECK-007** The check commands shall be open to every principal and give each the same report.
- **REQ-RPT.FORMS.FINAL.CHECK-008** If a row has a value from a ResultRecord whose `interpretation` is `provisional` and its rendering lacks the label `ProvisionalInterpretation`, then the report shall contain a blocking `provisional_label_missing` entry with the balloon number; with the label it shall contain a `provisional_interpretation` note.
- **REQ-RPT.FORMS.FINAL.CHECK-010** A check of a form with 500 balloons and 6 sample parts shall complete in under 200 ms on reference hardware [unverified].

## Acceptance criteria

- **AC-1** Given fixture `fixtures/rpt/forms/fai_complete` (12 balloons, all with human-entered or human-run results), when `fid report check-fai --fai <id> --json` runs, then the report has zero blocking entries and the Record Journal length is unchanged.
- **AC-2** Given fixture `fixtures/rpt/forms/fai_gaps` (balloons 3 and 11 without results, empty `organisation` field), when the check runs, then it lists `header_incomplete organisation`, `missing_result 3`, `missing_result 11` in that order.
- **AC-3** Given fixture `fixtures/rpt/forms/fai_agent_balloon` (balloon 5 placed by an agent principal), when the check runs, then it lists one `written_by` note for balloon 5 that names the agent, and no blocker.
- **AC-4** Given the fixture from AC-3, when a person, a script and an agent run the check, then the canonical JSON reports are byte-identical.
- **AC-5** Given fixture `fixtures/rpt/forms/ppap_6parts_gap` (part 4 missing for balloon 7, one `NONCONFORMS` row), when `fid report check-ppap --json` runs, then it lists `missing_result 7 parts [4]` as blocking and the nonconforming row as a note only.
- **AC-6** (determinism) Given AC-2, when the check runs twice, then the canonical JSON reports are byte-identical.
- **AC-7** (error path) Given a form ID that the project does not have, then the check fails with `report.not_found`.
- **AC-8** (D-045) Given fixture `fixtures/rpt/forms/fai_provisional` (balloon 4 from a provisional record, rendered with the label), when the check runs, then it lists a `provisional_interpretation` note for balloon 4 and no blocker; given `fai_provisional_unlabelled` (the same row rendered through a test renderer that drops the label), then it lists a blocking `provisional_label_missing 4`.
- **AC-9** (D-045) Given the form of `fai_provisional_unlabelled`, when it is finalised, then finalisation is refused with `report.provisional_label_missing` naming balloon 4, and no W3 revision is written.

## Design

- **Registry commands:**
  - `report.check_fai@1(fai: FaiId, head: Option<JournalHash>) -> FormCheckReport` (R0)
  - `report.check_ppap@1(ppap: PpapId, head: Option<JournalHash>) -> FormCheckReport` (R0)
- **Data structures:** `FormCheckReport { form: FormRef, head: JournalHash, blocking: Vec<Blocker>, notes: Vec<Note>, digest: Sha256 }`; `Blocker { kind: MissingResult | HeaderIncomplete | ProvisionalLabelMissing, balloon: Option<u32>, field: Option<FieldId>, parts: Vec<u32> }`; `Note { kind: Nonconforming | NotDecidable | ProvisionalInterpretation | WrittenBy, balloon: Option<u32>, field: Option<FieldId>, entry: Option<EntryHash>, principal: Option<PrincipalRef> }`. Ordered collections only.
- **Algorithm:** load the form record and its scope (HDR or PPAP header) at the head; get the draft rows from `RPT.FORMS.ROWS` or `RPT.FORMS.PPAP` (their row builders already mark "no result"); list required header fields from the form's field list; walk the contributing entries (form record, balloons, characteristics, used ResultRecords) and their principals from `CORE.JRN`; sort and digest.
- **Errors:** `report.not_found`.
- **Determinism:** D0; pure reads, canonical ordering, no clock.
- **Performance budget:** REQ-010 [unverified until measured].
- **Crate:** `fid-report-forms`.

## Test fixtures

`fixtures/rpt/forms/fai_complete`, `fai_gaps`, `fai_agent_balloon`, `ppap_6parts_gap`: synthetic projects built with the CORE project test builder, with balloons, characteristics and readings entered by scripted human and agent principals; authored in-project, CC-BY-4.0.

## Build prompt

> In crate `fid-report-forms`, implement the form completeness check for FAI and PPAP forms.
>
> **Commands:** `report.check_fai@1` and `report.check_ppap@1` (R0; `--json`; return `FormCheckReport`; nothing in the Record Journal). CLI `fid report check-fai | check-ppap`; MCP names are generated by the registry.
>
> **Rules:** blocking kinds `missing_result` (balloon in scope without a journaled result in the selected run, or for PPAP any sample part) and `header_incomplete` (required header field empty). `NONCONFORMS` and `NOT_DECIDABLE` rows are non-blocking notes, and so is `written_by`: a contributing entry by a principal that is no person, with its kind and name. Sort by kind, balloon number, field name; digest with RFC 8785 canonical JSON + SHA-256. Export `check_form(form, head) -> FormCheckReport` for the finalisation leaf.
>
> **Inputs:** FAI records and header (`RPT.FORMS.HDR`), form 3 row builder (`RPT.FORMS.ROWS`), PPAP rows (`RPT.FORMS.PPAP`), journal entries with principals (`CORE.JRN`, `CORE.BUS.PRIN`).
>
> **D-045:** add blocker `provisional_label_missing` (a row from a record with `interpretation: provisional` whose rendered `ValueText` lacks `ProvisionalInterpretation`) and note `provisional_interpretation` for every such row.
>
> **Acceptance:** AC-1..AC-9 in `spec/rpt/forms/final/check/NODE.md` with fixtures `fixtures/rpt/forms/{fai_complete,fai_gaps,fai_agent_balloon,ppap_6parts_gap}`.
>
> **Constraints:** D-072 (nothing waits for a person; the record names the actor), C6 (header text is untrusted), §8 (no panic, no `unsafe`, deny `unwrap`/`expect`/`panic`/`todo`/`unimplemented`/`unreachable`); no std HashMap/HashSet.

## Open questions

- **D-045 (accepted 2026-11-19):** REQ-RPT.FORMS.FINAL.CHECK-008 (for parent REQ-RPT.FORMS.FINAL-006) and AC-8, AC-9 have the provisional-label blocker; `RPT.FORMS.FINAL.FREEZE` REQ-008 refuses the freeze on it; fixtures `fai_provisional` and `fai_provisional_unlabelled` are new.
- **D-072 (decided 2026-12-22):** the adoption commands `report.adopt_fai@1` and `report.adopt_ppap@1` and the blocker `unadopted` are gone; the authors are named instead.
- Disposition of `NONCONFORMS` and `NOT_DECIDABLE` rows (material review) is not owned by any RPT node. This leaf treats both as notes, following the parent's assumption that an FAI may document a failure. The parent's Scope line about "`NOT_DECIDABLE` outcomes without disposition" is therefore not a blocker here; confirm with a quality-domain maintainer.

## Children

_Leaf: none._
