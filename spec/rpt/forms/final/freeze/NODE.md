---
id: RPT.FORMS.FINAL.FREEZE
title: W3 finalisation of FAI and PPAP forms with immutable revisions
level: 4
parent: RPT.FORMS.FINAL
kind: feature
status: leaf
phase: P1a
size: M
owners: []
claimed_by:
satisfies: [REQ-RPT.FORMS.FINAL-002, REQ-RPT.FORMS.FINAL-003, REQ-RPT.FORMS.FINAL-004, REQ-RPT.FORMS.FINAL-005, REQ-RPT.FORMS.FINAL-006]
covers: []
depends_on: [RPT.FORMS.FINAL.CHECK, RPT.FORMS.ROWS, RPT.FORMS.PPAP, CORE.STO.CAS, CORE.JRN, CORE.BUS.POL.CLASS]
side_effect: [W3, W3, R0]
determinism: D0
cli: [fid report finalize-fai, fid report finalize-ppap, fid report list-final-fai]
mcp: [report_finalize_fai, report_finalize_ppap, report_list_final_fai]
journal: [report.finalize_fai@1, report.finalize_ppap@1, report.list_final_fai@1]
updated: 2026-11-19
---

# RPT.FORMS.FINAL.FREEZE: W3 finalisation of FAI and PPAP forms with immutable revisions

## Purpose

Turns a complete FAI or PPAP draft into a controlled record. Whoever may write finalises the form at an explicit journal head; the system re-runs the completeness check, regenerates the resolved form, stores its canonical bytes by digest and journals a W3 event. A finalised revision never changes; a later finalisation of the same form makes the next revision. Signing the frozen bytes belongs to TRUST, which reads the revision's digest.

## Scope

**In:** `report.finalize_fai@1` and `report.finalize_ppap@1` (W3); `FormRevision` type and storage; revision numbering; `report.list_final_fai@1` (R0) listing revisions of FAI and PPAP forms; refusal codes `report.form_incomplete`, `report.form_unchanged`.

**Out:** the check rules (`RPT.FORMS.FINAL.CHECK`); generating the drafts (`RPT.FORMS.ROWS`, `RPT.FORMS.PPAP`); rendering to PDF (`RPT.OUTPUT.PDF`); signing and signature meanings (`TRUST.ESIG`, `TRUST.SIGN`); profile-specific ceremony (`TRUST.PROFILE.GATE`, which the bus calls as a precondition hook).

## Requirements

- **REQ-RPT.FORMS.FINAL.FREEZE-001** When a finalise command runs, the system shall run `check_form` at the given journal head first, and if any `missing_result` or `header_incomplete` blocker exists it shall fail with error `report.form_incomplete` listing the balloon numbers and field IDs, and journal nothing.
- **REQ-RPT.FORMS.FINAL.FREEZE-009** The stored revision shall contain the `written_by` notes of the check, so that a reader of the form sees which content an agent or a script wrote.
- **REQ-RPT.FORMS.FINAL.FREEZE-003** `report.finalize_fai@1` and `report.finalize_ppap@1` shall be side-effect class W3 and open to every principal (D-072); the revision shall hold the kind and the name of the principal that finalised it.
- **REQ-RPT.FORMS.FINAL.FREEZE-004** When finalisation succeeds, the system shall store the canonical bytes of the resolved form in the content-addressed store and journal one W3 event holding the form ID, revision number, journal head, resolved-form digest, check-report digest and finalising principal with its kind.
- **REQ-RPT.FORMS.FINAL.FREEZE-005** No command shall modify or delete a finalised revision; finalising the same form again shall create revision n+1 that references revision n, and revision n shall stay readable.
- **REQ-RPT.FORMS.FINAL.FREEZE-006** If the resolved-form digest equals the digest of the form's latest revision, then finalisation shall fail with error `report.form_unchanged` and journal nothing.
- **REQ-RPT.FORMS.FINAL.FREEZE-007** `report.list_final_fai@1` shall be R0 and list every revision of a named FAI or PPAP form in ascending revision order with its digests and finalising principal with its kind.
- **REQ-RPT.FORMS.FINAL.FREEZE-008** If the check reports any blocker of a kind not covered by REQ-001, including `provisional_label_missing` (D-045), then finalisation shall fail with that blocker's error code (`report.provisional_label_missing` naming the balloons for that kind), write nothing to the content-addressed store and journal nothing; finalisation shall succeed only when the check reports no blocker at all.

## Acceptance criteria

- **AC-1** Given fixture `fixtures/rpt/forms/fai_complete`, when `fid report finalize-fai --fai <id> --head <h> --json` runs, then revision 1 is created, its stored bytes hash to the journaled resolved-form digest, and exactly one `report.finalize_fai@1` event is journaled.
- **AC-2** (error path) Given fixture `fixtures/rpt/forms/fai_gaps`, when it is finalised, then it fails with `report.form_incomplete` listing balloons 3 and 11 and field `organisation`, and the journal length is unchanged.
- **AC-3** Given fixture `fixtures/rpt/forms/fai_agent_balloon`, when it is finalised, then revision 1 exists and names the agent beside balloon 5.
- **AC-4** (principal) Given AC-1's fixture, when a script runs the CLI command or an agent calls `report_finalize_fai`, then revision 1 exists on the branch of the caller and names it with its kind.
- **AC-5** Given AC-1, when a reading is corrected and the form is finalised again at the new head, then revision 2 references revision 1, revision 1's bytes are unchanged and `fid report list-final-fai` lists both; finalising again at the same head fails with `report.form_unchanged`.
- **AC-6** Given fixture `fixtures/rpt/forms/ppap_6parts_complete`, when `fid report finalize-ppap` runs, then revision 1 is created as in AC-1.
- **AC-7** (replay) Given the journal from AC-5, when replayed in exact mode, then the outcome is `IDENTICAL` and both revision digests match.
- **AC-8** (error path, D-045) Given fixture `fixtures/rpt/forms/fai_provisional_unlabelled` (balloon 4 from a provisional record rendered without the `ProvisionalInterpretation` label), when `fid report finalize-fai --fai <id> --head <h> --json` runs, then it fails with `report.provisional_label_missing` naming balloon 4, no blob is stored, and the journal length is unchanged; given `fai_provisional` (label present), finalisation succeeds and the stored form shows `interpretation: provisional` on balloon 4.

## Design

- **Registry commands:**
  - `report.finalize_fai@1(fai: FaiId, head: JournalHash) -> FormRevision` (W3)
  - `report.finalize_ppap@1(ppap: PpapId, head: JournalHash) -> FormRevision` (W3)
  - `report.list_final_fai@1(form: FormRef) -> Vec<FormRevision>` (R0; accepts FAI or PPAP form refs)
- **Data structures:** `FormRevision { form: FormRef, revision: u32, previous: Option<Sha256>, head: JournalHash, resolved_digest: Sha256, check_digest: Sha256, finalized_by: PrincipalRef }`.
- **Algorithm:** `check_form(form, head)` -> refuse on any blocker, with the blocker's own code -> call `generate_fai` or `generate_ppap` at `head` -> canonical bytes -> compare with the latest revision digest -> put bytes in `CORE.STO.CAS` -> journal the W3 event. The head is an explicit argument so the finalised content never depends on what was committed while the user was reviewing.
- **Errors:** `report.form_incomplete`, `report.provisional_label_missing`, `report.form_unchanged`, `report.not_found`, bus refusals.
- **Determinism:** D0; the resolved form is a pure function of the head and the form record.
- **Performance budget:** finalising a 500-balloon FAI in under 2 s on reference hardware [unverified until measured].
- **Crate:** `fid-report-forms`.

## Test fixtures

Fixtures from `RPT.FORMS.FINAL.CHECK` plus `fixtures/rpt/forms/ppap_6parts_complete` (six sample parts, all results present); synthetic, CC-BY-4.0.

## Build prompt

> In crate `fid-report-forms`, implement finalisation of FAI and PPAP forms as controlled records.
>
> **Commands:** `report.finalize_fai@1` and `report.finalize_ppap@1` (side-effect class W3) and `report.list_final_fai@1` (R0). CLI `fid report finalize-fai | finalize-ppap | list-final-fai`, all with `--json`.
>
> **Rules:** run `check_form` (from the CHECK leaf) at the explicit `head`; `missing_result` or `header_incomplete` -> `report.form_incomplete` (list balloons and fields). Otherwise generate the resolved form with `generate_fai`/`generate_ppap` at that head, canonicalise (RFC 8785) with the `written_by` notes of the check, and hash (SHA-256); equal to the latest revision digest -> `report.form_unchanged`; else store the bytes in the content-addressed store and journal one W3 event with form ID, revision, previous digest, head, resolved digest, check digest and the finalising principal with its kind. Revisions are immutable; a new finalisation creates revision n+1. A refused command journals nothing.
>
> **D-045:** refuse finalisation on any check blocker with that blocker's code, including `report.provisional_label_missing`; store and journal nothing.
>
> **Acceptance:** AC-1..AC-8 in `spec/rpt/forms/final/freeze/NODE.md`.
>
> **Constraints:** D-072 (open to every principal; the record names it), CONSTITUTION §5 (stable IDs), §8 (no panic, no `unsafe`, no `unwrap`/`expect`). Do not implement signing (TRUST reads the revision digest).

## Open questions

- **D-045 (accepted 2026-11-19):** REQ-008 and AC-8 make every CHECK blocker, including `provisional_label_missing`, refuse the freeze.
- Withdrawing a finalised revision has no command yet. It should be a W3 event with a reason that names who withdrew it and leaves the bytes readable.
- The list command uses the FAI pattern for both form kinds to stay within the parent's CLI patterns; a neutral name (`list-final-form`) would need the RPT.FORMS patterns widened.

## Children

_Leaf: none._
