---
id: ALN.MODEL.ADOPT
title: Agent provenance and human adoption of alignments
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
side_effect: W3
determinism: D0
cli: [fid align adopt-alignment]
mcp: [align_adopt_alignment]
journal: [align.adopt_alignment@1]
updated: 2026-12-22
---

# ALN.MODEL.ADOPT: Agent provenance and human adoption of alignments

## Purpose

Implements CONSTITUTION C5 for alignments: an alignment created or changed by an agent principal is `proposed`, results depending on it cannot be released, and only a human principal can adopt it. Adoption is classed W3 (it gates release of controlled records), so on MCP it is projected only as a human-only request and agents can never complete it.

## Scope

**In:**
- Provenance state machine: `human`, `proposed`, `adopted`
- Tagging on every `align.*` W2 command by principal kind
- `align.adopt_alignment@1` and its checks
- The `release_block` query that release commands (TRUST, RPT) call for a result

**Out** (and which node owns it instead):
- Principals, authentication and the MCP request queue for W3 (`CORE.BUS`, `AUTO.MCP`)
- The release command itself (`TRUST`, `RPT`)
- Other release blockers such as `not_converged` (set by solvers; reported through the same query)

## Requirements

- **REQ-ALN.MODEL.ADOPT-001** When an agent principal's command creates or modifies an alignment, the system shall set its provenance state to `proposed` with the agent principal ID and session ID.
- **REQ-ALN.MODEL.ADOPT-002** When a human principal's command creates an alignment, the state shall be `human`; when a human modifies a `proposed` alignment, the state shall stay `proposed`.
- **REQ-ALN.MODEL.ADOPT-003** When `release_block(result)` is queried, the system shall return every alignment in the result's dependency closure whose state is `proposed` or whose status is `not_converged`, `ambiguous` or `failed`, and an empty list only when none exists.
- **REQ-ALN.MODEL.ADOPT-004** When a human principal runs `align.adopt_alignment` with the alignment ID and the expected content digest, the system shall set state `adopted` and record adopter ID, time and adopted digest.
- **REQ-ALN.MODEL.ADOPT-005** If the issuing principal is an agent (including the authoring agent), then the adopt command shall fail with `adopter_not_human` and journal nothing.
- **REQ-ALN.MODEL.ADOPT-006** If the expected digest differs from the alignment's current digest, then adoption shall fail with `digest_mismatch` and journal nothing.
- **REQ-ALN.MODEL.ADOPT-007** When an agent modifies an `adopted` alignment, the state shall return to `proposed`.
- **REQ-ALN.MODEL.ADOPT-008** When an alignment is recalled, the system shall set its state to `proposed`, also when a human principal recalls it, unless a human principal made the save that stands behind the name now, a human principal made or adopted the alignment content that its parameters come from, and, if the caller names no parent, both hold for the definition that names it and no agent has since that save taken away one of several alignments of human principals that stood for that name.
- **REQ-ALN.MODEL.ADOPT-009** If a journaled adoption meets an alignment with another content, or none, the system shall count it as not given, show it with the alignment, and keep the project readable.
- **REQ-ALN.MODEL.ADOPT-010** A named frame shall have its creator as the journal records it, and shall block like an alignment: with what is placed by it, unless a human principal made it or adopted the content it has. A frame whose creator is not recorded shall show the state `not_known` and block.

## Acceptance criteria

- **AC-1** Given fixture `fixtures/aln/model/chain3` and an agent principal `agent-1`, when `agent-1` runs a stub solver command creating A3, then A3's state is `proposed` and `release_block` of a result evaluated in A3 lists A3.
- **AC-2** Given AC-1, when human principal `qa-1` runs `fid align adopt-alignment A3 --expected-digest <d>`, then A3 is `adopted`, `release_block` is empty, and one `align.adopt_alignment@1` event records `qa-1`.
- **AC-3** (error path) Given AC-1, when `agent-1` (or any agent) issues the adopt command, then it fails with `adopter_not_human` and journals nothing.
- **AC-4** (error path) Given AC-1, when `qa-1` adopts with a stale digest, then it fails with `digest_mismatch`.
- **AC-5** Given AC-2, when `agent-1` edits A3's parameters, then A3 is `proposed` again.
- **AC-6** Given the MCP projection, then `align_adopt_alignment` called by an agent produces only a pending human request and never changes state.

- **AC-7** Given a definition of a person that `agent-1` replaced with its own `align.set_matrix@1` alignment and whose source it then deleted, when `qa-1` recalls the name, then the new alignment is `proposed` and `release_block` names it and the deleted source.
- **AC-8** Given an adoption whose digest is not the content of the alignment at that place of the journal, when the journal is opened, then the alignment has the state it would have without that adoption, and can be adopted again.

- **AC-9** Given a frame that `agent-1` made and a run of `qa-1` with locks in that frame, then `release_block` of the frame, of the run and of a result evaluated in the frame names the frame, the run says `lock_frame_adopted: false`, and nothing blocks after `qa-1` adopted the frame.

## Design

- **Registry command:** `align.adopt_alignment@1` (W3; params `alignment: AlignmentId`, `expected_digest: Sha256`, optional `note`); result `{ state, adopted_digest }`. MCP projection is the W3 human-only request form (CONSTITUTION §3).
- **Data structures:** `Provenance { principal, kind, session, state: Human | Proposed | Adopted { by, at, digest } }` (stored on the element defined in `ALN.MODEL.ELEM`).
- **Algorithm:** a command-bus post-hook on all `align.*` W2 commands sets the state from the principal kind; `release_block` walks the CORE.DEP closure of the result in stable-ID order.
- **Errors:** `adopter_not_human`, `digest_mismatch`, `not_found`.
- **Determinism:** D0.
- **Performance budget:** `release_block` over a 10,000-element closure in under 20 ms [unverified until measured].
- **Crate:** `fid-align` (provisional name).

## Test fixtures

`fixtures/aln/model/chain3` (see `ALN.MODEL.ELEM`) plus two test principals: `agent-1` (kind agent) and `qa-1` (kind human).

## Build prompt

> In crate `fid-align`, implement alignment provenance and adoption: a command-bus post-hook on every `align.*` W2 command that sets provenance state (agent principal gives `proposed`; human gives `human`; a human edit of a proposed alignment keeps `proposed`; an agent edit of an adopted alignment gives `proposed`), the query `release_block(result) -> Vec<Blocker>` over the result's dependency closure (proposed state, or status not_converged, ambiguous or failed), and the command `align.adopt_alignment@1` (class W3; CLI `fid align adopt-alignment <id> --expected-digest <sha256> [--json]`; MCP `align_adopt_alignment` projected as a human-only request; journal `align.adopt_alignment@1`).
> Requirements: only human principals may adopt (`adopter_not_human` otherwise, nothing journaled); the expected digest must equal the current digest (`digest_mismatch`); adoption records adopter, time and digest.
> Acceptance: fixture `fixtures/aln/model/chain3` with principals `agent-1` and `qa-1`; tests for proposed tagging, adoption clearing the release block, agent adoption refused, stale digest refused, agent edit re-proposing, MCP call producing only a pending request.
> Constraints: CONSTITUTION C5 (humans adopt agent work; agents never adopt their own proposals) and §3 (agents never perform W3). No panic, no unwrap/expect, no unsafe; no std HashMap/HashSet.

## Open questions

- **Build status (`built_in` not set):** built in `fid-align` (`adopt.rs`). AC-1 to AC-4 are met on a chain of the test's own, and through the CLI with a person that the test host confirms. AC-5 is met with `align.set_parent@1`, because no command edits the parameters of an alignment. AC-6 is open: the projection rule makes the call a request, but the composed host has no agent identity to write with, so filing one is not tested end to end. The shipped `fid` has no way yet to confirm a person, so there the command is refused.
- **Build notes:**
  - A session and an adoption are kept beside the element (`Custody`), whose stored form does not change. Reads show them as `custody`. The session is the number the host gave it, which is unique within one run of the program only.
  - `release_block` stands on a record of contents (`lineage.rs`): for each content an alignment ever had, whether a person stands behind it, whether its fit was finished, and what went into it (the parent of a solved alignment, the frame that locks are named in, an alignment it was moved out of). A frame and a result keep the contents they were made from. So neither a deletion nor a later change or adoption of another content clears a block.
  - An adoption takes over what went into the content, so an alignment below a deleted proposal can be released again. It clears no bad status, and nothing of a parent that is still there. A frame made from a proposal that is deleted has to be made again.
  - A change by a person also ends an adoption: it was for another digest. What a person made returns to `human` then, and what an agent made to `proposed`. REQ-002 and REQ-007 do not say this.
  - `not_converged`, `ambiguous` and `failed` keep blocking when the alignment becomes `outdated`. `outdated` alone does not block, as REQ-003 lists the states.
  - A block names the alignment and whether it is about the content it has now (`current`). One about an earlier content goes when what was made from that is made again or adopted itself.
  - **Frames** are adopted with the same command, by their ID and the `digest` that `align.list_frames@1` shows. The digest covers the place the frame was given, its source with the content it had, and every deletion that moved the frame since. An adoption holds when a deletion moves the frame, unless something nobody stands behind came in by that; then the frame shows `proposed`. Where it holds, the frame shows `adopted` without the name and the time, which were for the digest before. Results in a frame that nobody stands behind have the warning `frame_not_adopted`, also when that is a frame further back that is deleted since. Whoever wrote a frame of an older project is not known: the project view gives no access to the header of the journal entry, which has it.
  - An unknown element is `not_found`, not an empty list. So is a result that was evaluated in no alignment: the release command has to know that case.
  - Every event of a command names its caller now. Re-parentings and deletions of older projects name none: what an agent changed there still shows as `human`. A definition of an older project has no saver, so what is recalled from it is `proposed`.
  - Of a definition only the parameters count (REQ-008), not how the alignment it was saved from turned out or what that stood on. The block names the alignment the numbers came from, also when that is deleted. It goes when a person adopts that content or the recalled alignment. Where an agent made the save itself, only adopting the recalled alignment clears it: a save has nothing that can be adopted.
  - Every save of a definition is its own: an agent that puts back what a person has replaced makes a proposal, although the content is one the person once saved.
  - A recall finds the parent by the name of its definition and refuses when several alignments stand for it. An agent that deletes one of them, or gives one another name, has chosen the other one, so what is recalled below that name is a proposal until a person saves the name again. A recall of the definition itself is not touched by this, and neither is an agent that takes away what only agents had a part in. A person has a part in an alignment that they made, recalled, moved or adopted, also when it is a proposal. A person can also name the parent in the call.
  - An agent that makes another alignment active (`align.set_active@1`) chooses where a person's next comparison is made. The event names the agent, but nothing blocks. This needs a decision.
  - No command takes back an adoption that was a mistake. This belongs with D-072, which is not decided.
  - An adoption is a W3 record, so `journal.undo@1` stops there (`released_record`). REQ-009 is for branches that come together. That case is tested on journals put together by hand, because no command merges branches yet.
  - `recompute` is not journaled yet. An adoption of a recomputed content needs that first.
  - No release command calls `release_block` yet (`TRUST`, `RPT`), and the 20 ms budget is not measured.
- **Revise for D-036/D-037 (accepted 2026-11-17):** an adoption command is now an item of the H2 batched release-and-adoption queue (AGENT.GATEPREP), not a separate stop; keep it `human_only`.
- Classing adoption as W3 is this leaf's reading of CONSTITUTION §3 (adoption gates release of controlled records). The parent listed adopt without an MCP pattern; the W3 projection keeps it out of agents' reach while still letting an agent ask a human. Reviewers should confirm.
- This leaf takes the principal kind (human or agent) as CORE.BUS supplies it. How a human at the CLI or a Python script is classed is open in D-012; this leaf does not depend on the outcome, but its test principals must follow whatever D-012 decides.

## Children

_Leaf: none._
