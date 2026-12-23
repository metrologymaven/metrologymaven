---
id: CORE.JRN.BR.PROMO
title: Promotion and promotion requests
level: 4
parent: CORE.JRN.BR
kind: feature
status: leaf
phase: P0
size: M
owners: []
claimed_by:
satisfies: [REQ-CORE.JRN.BR-003, REQ-CORE.JRN.BR-004, REQ-CORE.JRN.BR-005, REQ-CORE.JRN.BR-006, REQ-CORE.JRN.BR-007]
covers: []
depends_on: [CORE.JRN.BR.NAME, CORE.JRN.BR.DIFF, CORE.JRN.CHAIN.APPEND, CORE.REG.DEF]
side_effect: [W2, W3, W1]
determinism: D0
cli: [fid journal promote-branch, fid journal promote-protected-branch, fid journal request-promote-branch]
mcp: [journal_promote_branch, journal_request_promote_branch]
journal: [journal.promote_branch@1, journal.promote_protected_branch@1, journal.request_promote_branch@1]
updated: 2026-12-23
---

# CORE.JRN.BR.PROMO: Promotion and promotion requests

## Purpose

Moves work from a source branch onto a target branch. A fast-forward moves the target head; otherwise the source's commands are re-executed on the target head by the replay engine and the resulting entries are recorded on the target with a `promoted_from` reference. Promotion into an unprotected branch is W2, into a protected one W3. A person, a script and an agent promote, also their own work, and the entry names who did (D-072).

## Scope

**In:** `journal.promote_branch@1` (W2), `journal.promote_protected_branch@1` (W3), `journal.request_promote_branch@1` (W1); fast-forward detection; recording re-executed entries with `promoted_from`; the `Rebaser` and `AssertionCheck` traits this crate defines and the app wires.
**Out:** re-execution itself (`CORE.RPL.RETGT` implements `Rebaser`); producing and verifying human assertions (`TRUST` implements `AssertionCheck`); generic pending requests for `human_only` commands over MCP (`CORE.BUS.POL.PROJ`); rendering requests (`VIZ.INBOX`).

## Requirements

- **REQ-CORE.JRN.BR.PROMO-001** When the state at which the target is, after any undo or redo on it, is an ancestor of the source head, and no command between them that changed the project was made on the target itself and undone there, promotion shall move the target to the state of the source head with one entry and re-execute nothing.
- **REQ-CORE.JRN.BR.PROMO-002** When promotion is not a fast-forward, the journal shall obtain re-executed entries from the wired `Rebaser`, append them on the target branch in order, each with `promoted_from` naming the source head, and append nothing if any step's outcome is not `IDENTICAL` or `EQUIVALENT`.
- **REQ-CORE.JRN.BR.PROMO-003** `journal.promote_branch@1` shall be side-effect class W2, and if the target is protected, then it shall return `policy` with reason `target_protected`.
- **REQ-CORE.JRN.BR.PROMO-004** `journal.promote_protected_branch@1` shall be side-effect class W3 and need no confirmation (D-072); if the call names an assertion that the wired `AssertionCheck` does not confirm over the promotion's pre-image, then it shall return `policy` with reason `no_assertion` and commit nothing.
- **REQ-CORE.JRN.BR.PROMO-005** When `journal.request_promote_branch@1` runs, the journal shall append one W1 entry naming source head and target branch and the requester, and shall move no head.
- **REQ-CORE.JRN.BR.PROMO-006** If no `Rebaser` or no `AssertionCheck` is wired when one is needed, then the command shall return `precondition` with reason `capability_missing` and commit nothing.
- **REQ-CORE.JRN.BR.PROMO-007** If the source head moved between the request and the promotion, then the promotion shall use the source head named in the call and shall not include later entries.
- **REQ-CORE.JRN.BR.PROMO-008** When all of the branch that an agent session works on has been promoted, by whomever, that session's next commit shall begin a new agent branch from the target, so that later work can be promoted as well.
- **REQ-CORE.JRN.BR.PROMO-009** A call shall name both heads and may name the digest of the diff; if either head differs from the journal's, or a named digest from the diff's, then the call shall return `conflict` and commit nothing.

## Acceptance criteria

- **AC-1** Given fixture `fixtures/core/jrn/br/promo/ff` (target `main` is an ancestor of `trial`), when a human runs `fid journal promote-branch --source trial --target main --json`, then `main`'s head equals `trial`'s head, one `head_move` entry is appended, and the fake `Rebaser` is not called.
- **AC-2** Given fixture `fixtures/core/jrn/br/promo/fork` and a fake `Rebaser` returning 3 `IDENTICAL` steps, when promoted, then 3 entries are appended on `main` with `promoted_from` = the source head.
- **AC-3** (error path) Given the fork fixture and a fake `Rebaser` whose second step is `DIVERGENT`, then nothing is appended and the result names the step.
- **AC-4** Given a protected target, then `promote_branch` returns `policy` / `target_protected` (error path), and `promote_protected_branch` of a person, an agent or a script promotes; with an assertion that is not confirmed it returns `policy` / `no_assertion`.
- **AC-5** Given an MCP agent, when it calls `journal_request_promote_branch`, then one W1 entry is appended and no head moves; when it calls `journal_promote_branch` for its own branch, then the target's head moves, the entry on the target names the agent, and the next commit of that session begins a new branch from the target. A service, a device and the system get `policy` / `human_only`.
- **AC-6** (replay) Given the journal of AC-1 and AC-2, when replayed in exact mode, then the outcome is `IDENTICAL`.
- **AC-7** Given a target on which work was done and undone again, when a branch that began at that state is promoted, also one that itself began with an undo, then it is a fast-forward and the `Rebaser` is not called; after an undo of the promotion the same branch can be promoted again.

## Design

- **Registry command(s):**
  - `journal.promote_branch@1` W2, D0, long-running; params `{ source: BranchRef, source_head: EntryHash, target: BranchRef }`.
  - `journal.promote_protected_branch@1` W3, D0, long-running; params as above plus `assertion?: AssertionRef`.
  - `journal.request_promote_branch@1` W1, D0; params `{ source, source_head, target, note?: Untrusted<String> (≤2,000) }`.
- **Data structures:** `trait Rebaser { fn rebase(&self, source_head, target_head, cancel) -> Result<RebaseResult, _>; }` with per-step outcome; `trait AssertionCheck { fn confirm(&self, pre_image: &EntryHash, assertion: &AssertionRef) -> bool; }`; events `HeadMoved`, `PromotedEntry`, `PromotionRequested`.
- **Algorithm:** check protection and principal; if fast-forward, emit `HeadMoved`; else call `Rebaser`, require every step `IDENTICAL` or `EQUIVALENT`, emit the entries with `promoted_from`; for W3, compute the pre-image (target head plus source head plus diff digest) and call `AssertionCheck` before emitting.
- **Errors:** `policy` (`target_protected`, `no_assertion`), `precondition` (`capability_missing`, `divergent_step`), `conflict`, `cancelled`.
- **Determinism:** D0 for the decision; re-executed entries keep their own classes.
- **Performance budget:** fast-forward < 5 ms [unverified until measured].
- **Crate:** `fid-journal` (module `promote`).

## Test fixtures

`fixtures/core/jrn/br/promo/` (`ff`, `fork`), generated by a committed script; fake `Rebaser` and `AssertionCheck` in the test crate; CC-BY-4.0.

## Build prompt

> In crate `fid-journal`, add module `promote`, define traits `Rebaser` and `AssertionCheck`, and register `journal.promote_branch@1` (W2, long-running; refuse a protected target with `target_protected`), `journal.promote_protected_branch@1` (W3, long-running; an assertion that the call names needs `AssertionCheck::confirm` over the pre-image, else `no_assertion`) and `journal.request_promote_branch@1` (W1; records source head, target, requester and an untrusted note; moves no head). Fast-forward when the target head is an ancestor of the named source head (one `head_move` entry, no re-execution); otherwise call the wired `Rebaser` and append its entries on the target with `promoted_from`, only if every step is `IDENTICAL` or `EQUIVALENT`. Missing wiring gives `capability_missing`. CLI `fid journal promote-branch | promote-protected-branch | request-promote-branch`; MCP `journal_promote_branch` (request-only), `journal_request_promote_branch`. Tests: AC-1..AC-6 with `fixtures/core/jrn/br/promo/` and fakes. Constraints: CONSTITUTION C5 (humans adopt agent work), §3 (W3 human only, human-only commands), §8.

## Open questions

- **D-072 (2026-12-22).** The requirements changed with the decision of the owner: a person, an agent and a script promote, also their own work, and no confirmation is asked for. An agent's promotion is the one entry of an agent that `CORE.BUS.ROUTE` writes to a branch that is not its own. Notes below that speak of a person or of `human_only` tell how it was before.
- **Not marked `built_in` (2026-12-22).** AC-1 writes one command entry instead of the `head_move` it names, and a rebased promotion is refused, because nothing can execute the steps again yet. So work can be promoted only while the target has not moved since the branch began.
- **Revise for D-035 (accepted 2026-11-17):** in the Lean profile, the `AssertionCheck` for protected-branch promotion is satisfied by CORE.BUS.PRIN's `HumanPresence` confirmation; TRUST.ESIG is the Regulated path.
- `CORE.RPL.RETGT` (REQ-CORE.RPL.RETGT-005) implements `Rebaser`, and `TRUST` implements `AssertionCheck`; both are wired by the app at start-up. A `depends_on` would create a cycle (`CORE.RPL` depends on `CORE.JRN`; `TRUST` is a higher layer), so none is declared.
- **Build choices (maintainer decisions for the build, pinned in `fid_journal::promote`):** every call is bound to `source_head`, `target_head` and `diff` (SHA-256 of the canonical `journal.diff_branch@1` result it was approved against) and refused with `conflict/expected_head_mismatch` if either head moved (compare-and-swap on both heads, replacing REQ-007's "use the named source head") or `conflict/expected_digest_mismatch` if the diff differs, so a promotion cannot be replayed. Each command emits one event (`BranchPromoted`, `ProtectedBranchPromoted`, `PromotionRequested`, reserved to their commands in `fid_registry::RESERVED_EFFECTS`) instead of the Design's `HeadMoved`/`PromotedEntry`, because one registry effect has one owning command and one event lands whole. Source equal to target, a target in the `agent/` namespace, nothing to promote, or `promote_protected_branch` into an unprotected target are `precondition/false`. The fold accepts each event only from its command's handler and only with `source_head`/`target_head` equal to the logical heads before its entry (which the replay of the verified journal supplies), so a replay or a made-up or stale head is refused; promotions need a human principal on an entry of the target branch, requests an entry of the source branch, and no event may target an `agent/` branch.
- **Assertion binding (choice):** `ProtectedBranchPromoted` records the assertion reference, which must equal the verified entry header's `human_assertion` (carried in `EntryOrigin::human_assertion`), and the fold re-checks it through the wired `AssertionCheck` over the pre-image recomputed from the event's binding (no `AssertionCheck` wired: refused, as unprovable). Binding the pre-image into what the header's assertion signs was not chosen, because ENTRY's assertion pre-image is the entry hash without `human_assertion`, owned by TRUST.
- **Requester (REQ-005):** the requester's identity is the entry header's principal commitment; the fold keeps only its principal kind.
- **Obligation on the bus commit stage and `CORE.BUS.ROUTE`:** AC-1 and AC-2 are met at the event level. Writing the promotion as a `head_move` entry (fast-forward) or as one entry per re-executed step with `promoted_from` (rebased), each with the `logical_parent` BR.DIFF expects, is the commit stage's job, and it is not built yet. The commit stage must also (1) verify the entry header's `human_assertion` and fill `EntryOrigin::human_assertion` from that verified header (the fold re-checks it through the wired `AssertionCheck`; there is no `asserted` flag any more), and (2) commit a `journal.request_promote_branch@1` entry on the request's source branch: the handler cannot see the branch the bus routes the entry to and builds the origin it checks with `branch` = the source (`crates/fid-journal-cmd/src/promote.rs`, the `EntryOrigin` of `run_promote`), so routing an agent's request onto its own `agent/` branch would be refused by the fold. AC-6 (exact-mode replay of the journal) needs that stage and `CORE.RPL`; here, planning and folding are tested to be deterministic.
- **Commit stage and wiring (built 2026-12-22).** `fid-compose` registers the three commands. A fast-forward is one command entry on the target branch, holding its `BranchPromoted` event, whose `logical_parent` is the approved source head (`fid-bus`, `pipeline::promote`), instead of a `head_move` entry, which could hold no event and so no proof of what was approved. The undo tree, the diff and the project state follow that parent, so the target then has the source's entries without writing them again. An undo of a promotion is one step all the same (`CORE.JRN.UNDO.MOVE` REQ-011), and what was taken back can be promoted again as long as the target has nothing new. An entry has to lie on the branch the route stage chose: an agent can request only the promotion of its own session's branch. Not built: writing the steps of a rebased promotion as entries, so a promotion that is no fast-forward is refused with `capability_missing`, as is a protected one that names an assertion, because no `AssertionCheck` is wired. The `diff` parameter is the SHA-256 of the canonical diff result; an agent over MCP cannot compute it from the marked result it is shown, which needs a field or command of its own.
- An export or a request on the target is an entry after the ancestor, although it changes nothing in the project; so is an earlier promotion of the same branch, whose agent went on working on it. The branch is then no fast-forward and needs the `Rebaser`, which is not wired yet.
- `long-running` in the Design has no registry field yet; the Rebaser call takes the call's cancel token.
- `journal.request_promote_branch@1` overlaps with the generic pending request filed when an agent calls the `human_only` `journal.promote_branch@1` over MCP; both are kept because REQ-CORE.JRN-012 names the explicit request. `VIZ.INBOX` should show both kinds.

## Change log

- 2026-11-21 (review of #366): the commit-stage obligation now says the stage fills `EntryOrigin::human_assertion` from the verified header (the earlier `asserted` flag no longer exists) and commits request entries on the request's source branch, because the handler cannot see the routed branch and the fold refuses a request on another branch.

## Children

_Leaf: none._
