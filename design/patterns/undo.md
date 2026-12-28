```toml
# UX.PATTERN.CMDFLOW. Licence CC-BY-4.0.
format = "pattern-spec@1"
id = "pat.undo"
title = "Inspect history and undo a change"
trigger = "A person opens document history or invokes Undo or Redo on the active branch."
states = ["loading","current","inspecting","blocked","moving","restored","failed"]
commands = ["journal.show_undo_tree@1","journal.undo@1","journal.redo@1"]
cancel = ["Escape leaves the branch chooser or history and returns focus to the document. Highlighting a row never changes the head.","After dispatch, wait for the recorded result before offering another move. Closing history cannot retract a submitted command."]
failure = ["If the head changed, refresh history and ask for a new selection. Do not reuse the old step count.","For a barrier, announce the affected group and show its reason. Keep the current head and never split the group to work around the refusal."]

[[steps]]
n = 1
actor = "human"
components = ["comp.menu","comp.panel"]
input = "Open the active document’s History panel. Read the current head and next available move."

[[steps]]
n = 2
actor = "system"
components = ["comp.tree"]
input = "Read the journal tree. Mark the current state, its ancestors and the available redo children."

[[steps]]
n = 3
actor = "human"
components = ["comp.tree","comp.table"]
input = "Inspect the proposed group and any barrier. For a choice of redo branches, choose the intended child."

[[steps]]
n = 4
actor = "human"
components = ["comp.toolbar"]
input = "Invoke the labelled move for one group."

[[steps]]
n = 5
actor = "system"
components = ["comp.status-bar","comp.tree"]
input = "Read the returned head, refresh affected views and announce the group moved and the next available action."

[[keyboard]]
step = 1
keys = "Use the Edit menu, arrow to History and press Enter."

[[keyboard]]
step = 3
keys = "Up and Down browse groups. Right expands details, Left collapses them. Space selects the redo child. Tab reaches the commands in a group."

[[keyboard]]
step = 4
keys = "Tab into the toolbar. Use Left or Right to find Undo or Redo, then press Enter. From the document the active Undo or Redo binding acts on the same group."

[[journeys]]
map = "per-01"
steps = [3,6]

[[journeys]]
map = "per-02"
steps = [7,8]
```

# Inspect history and undo a change

## Before the change

Read undoability from the command definition and the active journal. For W3 release, S1 signing
and X1 egress, show “Cannot be undone” with the consequence **before** execution through
[confirmation](confirm.md). A later local edit cannot retract an external transfer or revoke
a signature. Also state any command-specific restriction. Refuse a move that would cross a
released record or an entry marked `not_undoable`.

## One row per undo group

Use the localised command title for a single edit, for example “Add drawing balloon”. Prefix
the available action with the verb, as in “Undo Add drawing balloon”. A row includes the
revision, branch, actor and undoability in text. Pure reads and scratch calculations do not
create undo steps. A blank history explains why both controls are unavailable.

An applied proposal is **one undo group**, labelled with its proposal title and command count.
For example, “Map bore characteristics · 3 commands” expands to the three titles in journal
order. Expanding is for inspection. There is no action on an individual member. A batch that
stops partway lists applied spans separately from pending work and never claims a full apply.

## Moving the head

Resolve the group boundary against the current head. Submit a single atomic journal move to
that boundary. Count logical states, never infer steps from the displayed command count.
A promotion represented by one state takes one step. If no single valid move reaches the
boundary, leave the group unavailable and explain why. Do not issue a loop of partial moves.

Redo offers the most recently visited child by default. Name the branch and revision on
each alternative. Editing after Undo creates a sibling, so the earlier path remains visible.
Keep the history cursor on the resulting head after a successful move. Restore focus to the
document on close. The append-only journal retains the edits and the head moves.
