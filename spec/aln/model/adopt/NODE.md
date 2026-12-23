---
id: ALN.MODEL.ADOPT
title: Who made, changed and accepted an alignment
level: 3
parent: ALN.MODEL
kind: feature
status: leaf
phase: P1a
size: S
owners: []
claimed_by:
satisfies: [REQ-ALN.MODEL-008, REQ-ALN.MODEL-009]
covers: []
depends_on: [ALN.MODEL.ELEM, CORE.BUS, CORE.DEP]
side_effect: W2
determinism: D0
cli: [fid align adopt-alignment]
mcp: [align_adopt_alignment]
journal: [align.adopt_alignment@1]
updated: 2026-12-23
---

# ALN.MODEL.ADOPT: Who made, changed and accepted an alignment

## Purpose

Says who made, changed and accepted an alignment or a named frame, by name and kind, and what keeps a result from being released. Under [D-072](../../../../decisions/D-072-who-counts-as-a-person.md) (decided by the owner on 2026-12-22) nothing waits for a person: what an agent makes counts like what a person makes, an agent may accept its own work, and the record names the true actor and never blocks. This replaces the earlier rule of this node, by which an agent's work was a proposal that only a person could adopt.

## Scope

**In:**
- The maker, the last change and the acceptance of an alignment and of a named frame, shown as `custody`
- `align.adopt_alignment@1` and its checks
- The `release_block` query that release commands (TRUST, RPT) call for a result: fits that are not finished

**Out** (and which node owns it instead):
- Principals and their authentication (`CORE.BUS`)
- The release command itself (`TRUST`, `RPT`)

## Requirements

- **REQ-ALN.MODEL.ADOPT-001** When a command creates an alignment or a named frame, the system shall record the principal ID and the kind of the caller, and for an agent the session.
- **REQ-ALN.MODEL.ADOPT-002** When a command changes the content of an alignment, the system shall record the caller as the one who changed it last, and shall keep who made it.
- **REQ-ALN.MODEL.ADOPT-003** When `release_block(result)` is queried, the system shall return every alignment in the result's dependency closure whose status is `not_converged`, `ambiguous` or `failed`, whoever made it, also one that is changed or deleted since, and an empty list only when none exists.
- **REQ-ALN.MODEL.ADOPT-004** When a principal of any kind runs `align.adopt_alignment` with the ID of an alignment or a named frame and the expected content digest, the system shall record the principal ID, the kind, the time and the digest.
- **REQ-ALN.MODEL.ADOPT-005** The system shall show an acceptance with the kind of who gave it, and shall show none that was given for another content than the present one.
- **REQ-ALN.MODEL.ADOPT-006** If the expected digest differs from the current digest, then the command shall fail with `digest_mismatch` and journal nothing.
- **REQ-ALN.MODEL.ADOPT-007** The system shall not refuse, mark or hold back anything because of who made, changed, saved, chose or accepted an alignment, a frame or a saved method.
- **REQ-ALN.MODEL.ADOPT-008** When an alignment is made active, the system shall record who chose it and show that with the alignment.
- **REQ-ALN.MODEL.ADOPT-009** If a journaled acceptance meets an alignment with another content, or none, the system shall count it as not given, show it with the alignment, and keep the project readable.
- **REQ-ALN.MODEL.ADOPT-010** When a journal of the time before D-072 is opened or replayed, the system shall give every event the bytes that it had.

## Acceptance criteria

- **AC-1** Given alignments A0 to A2 of `qa-1` and A3 of `agent-1`, then `custody` names each with its kind, no read contains the word `proposed`, and `release_block` of each and of a result evaluated in each is empty.
- **AC-2** Given AC-1, when `agent-1` accepts A3 with its digest, then `custody` says `adopted_by: agent-1` and `adopted_by_kind: agent`, one event is journaled, and it can be undone.
- **AC-3** (error path) Given AC-1, when a person or an agent gives a stale digest, an unknown ID or no digest, then it fails with `digest_mismatch`, `not_found` or `invalid_params` and journals nothing.
- **AC-4** Given AC-2, when anybody moves A3 below another parent, then `custody` names them as `changed_by` and shows no acceptance.
- **AC-5** Given an alignment that did not converge, with a frame taken from it and a result evaluated in it, then `release_block` names it for all three, also after it was accepted, changed and deleted.
- **AC-6** Given the MCP projection, then every `align.*` command runs when an agent calls it.
- **AC-7** Given an acceptance whose digest is not the content of the alignment at that place of the journal, when the journal is opened, then it is shown as not given, and the alignment can be accepted again.
- **AC-8** Given a run of the time before D-072 whose result says `lock_frame_adopted: false`, then it opens, and its exact replay has the same bytes.

## Design

- **Registry command:** `align.adopt_alignment@1` (W2; params `alignment`: the ID of an alignment or a named frame, `expected_digest: Sha256`, optional `note`). It was W3, for persons only, and a request on MCP.
- **Custody:** `{principal, kind, session?, changed_by?, changed_by_kind?, adopted_by?, adopted_by_kind?, adopted_at?, adoption_not_given?}`, in the lists of alignments and frames and in `align.get_alignment@1`, which also has `active_set_by`. The kind is `human`, `agent` or `script`. Up to 2026-12-23 a script was recorded as `agent`; such records stay as they are. A frame of a project from before frames had makers has no principal.
- **Element form:** unchanged. Its `provenance.state` is still written as before (`human`, or `proposed` for an agent or a script), because the bytes of recorded events depend on it. No read shows it and nothing depends on it.
- **Lineage:** for every content that an alignment or a frame ever had, the project keeps whether its fit was finished and what went into it, so that neither a deletion nor a later change clears a block. A block says whether it is about the content that the alignment has now (`current`).
- **Frames:** accepted by their ID and the `digest` that `align.list_frames@1` shows. It covers the place that the frame was given, its source with the content that this had, and every deletion that moved the frame since.
- **Errors:** `digest_mismatch`, `not_found`, `invalid_params`.
- **Determinism:** D0.
- **Performance budget:** `release_block` over a 10,000-element closure in under 20 ms [unverified until measured].
- **Crate:** `fid-align`.

## Test fixtures

`fixtures/aln/model/chain3` (see `ALN.MODEL.ELEM`) plus two test principals: `agent-1` (kind agent) and `qa-1` (kind human).

## Build prompt

> In crate `fid-align`, record who made, last changed and accepted every alignment and named frame, by principal ID and kind, show it as `custody` in every read, and implement `align.adopt_alignment@1` (W2, open to every principal; CLI `fid align adopt-alignment --alignment <id> --expected-digest <sha256>`; MCP `align_adopt_alignment`) and the query `release_block(result) -> Vec<Blocker>` over the closure of a result, which lists fits that are not finished.
> Requirements: nothing is refused, marked or held back because of who did it (D-072); an acceptance is for one content and names the kind of who gave it; journals of the time before keep their bytes.
> Acceptance: AC-1 to AC-8.
> Constraints: no panic, no unwrap/expect, no unsafe; no std HashMap/HashSet.

## Open questions

- **Build status (`built_in` not set):** built in `fid-align` (`adopt.rs`, `lineage.rs`) with tests in `tests/adopt.rs` and, as typed, in `fid-compose/tests/alignment.rs`. AC-6 is shown on the rule of the projection. The composed host has no agent identity to write with, so a call from an agent is not tested end to end.
- An unknown element is `not_found`, not an empty list. So is a result that was evaluated in no alignment: the release command has to know that case.
- No release command calls `release_block` yet (`TRUST`, `RPT`), and the 20 ms budget is not measured.
- `recompute` is not journaled yet.
- CONSTITUTION C5 still says that a person adopts an agent's work. D-072 goes before it until the constitution is changed.

## Children

_Leaf: none._
