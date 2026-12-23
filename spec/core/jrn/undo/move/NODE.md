---
id: CORE.JRN.UNDO.MOVE
title: Undo, redo, undo tree and barriers
level: 4
parent: CORE.JRN.UNDO
kind: feature
status: leaf
phase: P0
size: M
owners: []
claimed_by:
satisfies: [REQ-CORE.JRN.UNDO-001, REQ-CORE.JRN.UNDO-002, REQ-CORE.JRN.UNDO-003, REQ-CORE.JRN.UNDO-004, REQ-CORE.JRN.UNDO-005, REQ-CORE.JRN.UNDO-007]
covers: [GOM.PRJ.06, PW.PRJ.04]
depends_on: [CORE.JRN.CHAIN.APPEND, CORE.JRN.BR.NAME, CORE.REG.DEF]
side_effect: [W2, W2, R0]
determinism: D0
cli: [fid journal undo, fid journal redo, fid journal show-undo-tree]
mcp: [journal_undo, journal_redo, journal_show_undo_tree]
journal: [journal.undo@1, journal.redo@1, journal.show_undo_tree@1]
built_in: [fid-journal, fid-journal-cmd]
updated: 2026-12-15
---

# CORE.JRN.UNDO.MOVE: Undo, redo, undo tree and barriers

## Purpose

Undo and redo without deleting history, the CORE answer to the incumbents' undo features. Undo appends a `head_move` entry from the branch head to its logical parent; redo appends one to a child state. A command committed after an undo becomes a sibling of the undone state, so the undo tree keeps every state reachable across sessions. Released (W3) records and commands declared `not_undoable` are barriers that undo refuses to cross.

## Scope

**In:** `journal.undo@1`, `journal.redo@1`, `journal.show_undo_tree@1`; `head_move` entries; the undo-tree model (children per state, most recently visited child); barriers for W3 entries and `not_undoable` commands.
**Out:** rebuilding document state at the new head (`CORE.RPL.RECON`); supersession (`CORE.JRN.UNDO.SUPER`); branch records (`CORE.JRN.BR.NAME`); undo menu and history panel (`VIZ`).

## Requirements

- **REQ-CORE.JRN.UNDO.MOVE-001** When `journal.undo@1` runs on a branch, the journal shall append a `head_move` entry from the current head to its logical parent and remove no entry.
- **REQ-CORE.JRN.UNDO.MOVE-002** When `journal.redo@1` runs, the journal shall append a `head_move` entry to a child state of the current head: the named child if given, otherwise the child that this branch came to last, by a commit or as the end of a move; a state that a move of several steps passes does not count.
- **REQ-CORE.JRN.UNDO.MOVE-003** If redo is invoked on a head with no child state, then the journal shall return `precondition` with reason `nothing_to_redo`.
- **REQ-CORE.JRN.UNDO.MOVE-004** When a command commits after an undo, the journal shall set its logical parent to the current head, making it a sibling of the undone state.
- **REQ-CORE.JRN.UNDO.MOVE-005** If an undo would move the head across an entry of a W3 command, then the journal shall return `precondition` with reason `released_record` and commit nothing.
- **REQ-CORE.JRN.UNDO.MOVE-006** If an undo would move the head across an entry of a command declared `not_undoable`, then the journal shall return `precondition` with reason `not_undoable` and commit nothing.
- **REQ-CORE.JRN.UNDO.MOVE-007** `journal.undo@1` and `journal.redo@1` shall be side-effect class W2, and `journal.show_undo_tree@1` class R0, returning the tree from a given state to a depth of at most 1,000 nodes per call.
- **REQ-CORE.JRN.UNDO.MOVE-008** When undo or redo runs with `steps` n (1 to 100), the journal shall move n states in one `head_move` entry, refusing the whole move if any barrier lies on the path.
- **REQ-CORE.JRN.UNDO.MOVE-009** When undo or redo without a named child counts its steps, the journal shall not count a state of a W1 command whose only effect is a file in an export root.
- **REQ-CORE.JRN.UNDO.MOVE-010** While the head is a state that REQ-009 does not count, the journal shall take the children of the counted state before it for children of the head when redo runs.
- **REQ-CORE.JRN.UNDO.MOVE-011** When an undo goes over a promotion, the journal shall take the head that the branch had before the promotion for the logical parent, count the promotion as one step, and refuse the move if the promotion brought an entry of a W3 command or of a `not_undoable` command other than a request (`journal.request_promote_branch@1`, `request.*`); that head shall count the promotion among its children.
- **REQ-CORE.JRN.UNDO.MOVE-012** When redo runs on a branch, the journal shall move only to a state that was committed on that branch or that a state committed on it follows from, and shall otherwise return `precondition` with reason `nothing_to_redo`, also for a named child.
- **REQ-CORE.JRN.UNDO.MOVE-013** (D-126) The entries on a branch that are promoted copies with the same `promoted_from` and stand directly before the entry of a promotion shall be one step with it for undo and redo: an undo goes to the head before the first of them, a redo to the entry of the promotion, and none of them is a state that redo stops at.

## Acceptance criteria

- **AC-1** Given fixture `fixtures/core/jrn/undo/move/linear` (states s0..s5 on `main`), when `fid journal undo --json` runs twice, then the head is s3, two `head_move` entries are appended, and all 5 command entries still exist.
- **AC-2** Given AC-1, when a new command commits, then its logical parent is s3, s4 and the new state are siblings, and `fid journal show-undo-tree --json` shows both; `fid journal redo --child s4` moves to s4.
- **AC-3** Given a head with children visited in order a then b, when redo runs without a child, then the head moves to b.
- **AC-4** (error path) Given fixture `fixtures/core/jrn/undo/move/released` (s2 is a W3 release), when undo is asked to cross s2, then `precondition` / `released_record` and nothing is journaled; the same for a `not_undoable` test command with reason `not_undoable`.
- **AC-5** (replay) Given the journal of AC-1 and AC-2 reopened in a new session, then the undo tree and head are identical, and exact replay is `IDENTICAL`.
- **AC-6** (MOVE-009) Given an import followed by two exports, when undo runs with one step, then the head is the state before the import; when redo runs with one step, then the head is the import.
- **AC-7** (MOVE-010) Given an import, an undo and two exports, when redo runs with or without the import as named child, then the head moves from the second export to the import; behind a command that is no export, redo returns `nothing_to_redo`.
- **AC-8** (MOVE-011) Given a branch with two commands that was promoted into `main` and a command after it, when undo runs twice, then `main` has the head it had before the promotion; when redo runs once, then the promotion is the head again; an exact replay of those moves is `IDENTICAL`. (error path) Given a promoted branch with a W3 release, then undo returns `released_record`.
- **AC-9** (MOVE-012) (error path) Given a branch of an agent that begins at the head of `main`, when redo runs on `main`, with or without the first state of that branch as named child, then `nothing_to_redo` and `main` does not move; after an undo on `main`, redo goes to the state that was undone there.
- **AC-10** (MOVE-013) Given a branch of which two commands were copied to `main` with a promotion after them, when undo runs once, then `main` has the head from before the copies; when redo runs once, then the promotion is the head; a copy as named child gives `nothing_to_redo`. (error path) Given a copy of a W3 command among them, then `released_record`. The same holds for a tree that is built from headers alone.

## Design

- **Registry command(s):**
  - `journal.undo@1` W2, D0; params `{ branch?: BranchRef, steps?: 1..100 }`; result `{ from, to }`.
  - `journal.redo@1` W2, D0; params `{ branch?, child?: EntryHash, steps?: 1..100 }`; result `{ from, to }`.
  - `journal.show_undo_tree@1` R0; params `{ branch?, from?: EntryHash, depth?: ≤1,000 }`; result `{ nodes: [{ state, parent, children, visited_at, command }] }`.
- **Data structures:** undo tree as a projection of `logical_parent` links and `head_move` entries; `last_visited` per state derived from `head_move` order.
- **Algorithm:** walk `logical_parent` n steps, checking each crossed entry's class and undo flag; emit `HeadMoved { branch, from, to }`; the bus commits it as a `head_move` entry.
- **Errors:** `precondition` (`released_record`, `not_undoable`, `nothing_to_redo`), `not_found`.
- **Determinism:** D0.
- **Performance budget:** undo or redo < 2 ms excluding state reconstruction [unverified until measured].
- **Crate:** `fid-journal` (module `undo`).

## Test fixtures

`fixtures/core/jrn/undo/move/` (`linear`, `released`), generated by a committed script; CC-BY-4.0.

## Build prompt

> In crate `fid-journal`, add module `undo` and register `journal.undo@1` (W2), `journal.redo@1` (W2) and `journal.show_undo_tree@1` (R0); CLI `fid journal undo | redo | show-undo-tree`, MCP `journal_undo`, `journal_redo`, `journal_show_undo_tree`. Undo emits `HeadMoved` from the head to its logical parent (or n steps, 1..100); redo to the named child or the most recently visited child (`nothing_to_redo` if none). Refuse any move that crosses a W3 entry (`released_record`) or a `not_undoable` command (`not_undoable`), all-or-nothing. A command committed after an undo gets the current head as logical parent, so states become siblings. Never delete entries. The undo tree is derived from `logical_parent` links and `head_move` order and survives sessions. Tests: AC-1..AC-5 with `fixtures/core/jrn/undo/move/`. Constraints: CONSTITUTION §6 (append-only), §3 (classes), §8.

## Open questions

- An agent's undo on its own branch stays W2 and is routed to the agent branch by `CORE.BUS.ROUTE`.
- On the bus since 2026-12-15: the three commands are in the registry manifest, the commit stage writes the `head_move` entry (`CORE.BUS.PIPE.STAGE` REQ-014), and `fid-compose` shows the project at the new head (`AUTO.SURF.COMPOSE` REQ-024, AC-16).
- Build (2026-12-15): the bus names the newest entry of a branch as the logical parent, whatever its kind. A session header and a principal upgrade therefore stand for the state before them in the undo tree; before, the first command after one was refused as tampered. A journal of more than 1,000,000 entries is refused with `validation/input_limit`; before, the reader stopped after 100,001 entries without saying so, and would have moved a head that was not the head. Only undo, redo and the tree have this limit: where a head is, `head_path` reads from the moves of the branch and the entries that lead to it. An entry without a state whose logical parent is no entry, or is not at the head of its branch, is refused as tampered.

- The creation (2026-12-23): a project begins with the entry that created it. An undo does not go over that entry, and the refusal says that the project is as it was created. Open: in a copy that was saved under another name, and in its original, the entry of the saving follows that of the creation, so the refusal there is still "cannot undo across not_undoable entry". In the copy it should say that the project is as it was saved under its name, and in the original that an undo does not go back over a saving under another name. The first import can be undone, and a redo brings it back. A project without that entry, as the store alone makes it in tests, has no state before its first command.
- Exports (2026-12-22): an export was `not_undoable`, so nothing before the first exported report could be undone. An export changes nothing in the project, so it is declared `head_move` and is not counted (REQ-009). Its file stays where it is, and its entry stays in the journal.

## Children

_Leaf: none._
