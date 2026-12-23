---
id: D-123
title: A mark for a parameter that takes any entity
status: accepted
raised_by: AUTO.CLI.NAMES
blocks: [AUTO.CLI.NAMES]
decide_by:
updated: 2026-12-22
---

# D-123: A mark for a parameter that takes any entity

**Status: ACCEPTED 2026-12-22** under [D-052](D-052-autonomous-zero-human-bottlenecks.md) by the coordinating agent, with the four conditions below.

## Question

How does a schema say that a parameter is the ID of an entity of the project, whatever its kind is?

## Context

- `x-ref` names one kind out of a closed list, such as `element` or `feature`. The bus checks with it that the entity exists and has that kind.
- `project.show_value@1`, `project.move_element@1` and most commands of `geo` take entities of many kinds. Their parameters have only the pattern of an ID, and nothing says that they mean an entity. So the command line cannot look up a name for them (`AUTO.CLI.NAMES`), and the app cannot offer a list.

## Options

| Option | For | Against |
|---|---|---|
| A. **A value `entity` of `x-ref`, which every kind passes** (chosen) | One word, one rule, the same check on the bus | The vocabulary of the registry gets a new version |
| B. `x-ref` as a list of kinds | Exact | Each command would have to list every kind, and be wrong as soon as there is a new one |
| C. A list of parameters in the command line | No change of the registry | Written by hand, and each surface would have its own |

## Decision

Option A. `REGISTRY_KEYWORDS_VERSION` goes from 3 to 4.

1. **The refusal** of the bus for a reference names the parameter, the ID, the kind that it has and the kind that is expected, and how to see what there is. It is not less than what the command said before.
2. **An entity that was deleted or undone** is named as such where the command did that before.
3. **Replay:** the check is for new calls. An old entry is replayed without it, also a command inside of another one (D-111). An inner command of a new call is checked against the view that it is given.
4. **Who marks what:** `project.*` and `geo.*` with this decision; the commands for scans and alignments by their owners.

A name that somebody types is resolved before the call, so the entry has the ID, and a rename changes nothing in a replay.

## Not done yet

- Point 3 for replay: `journal.replay_exact@1` runs each entry on the state that it was made on, where its entities exist, so the check changes nothing there. A bus that repeats an entry on another state has to leave the check out.
- Groups and stages have IDs and names too, but are not in the list of elements. Their parameters are not marked yet, since a name could not be found.
- Alignments by name: `align.list_alignments@1` gives them no name. That comes first, by the owner of `align.*`.
- The members of groups and layers (`add` and `remove` of `geo.assign_group@1` and `geo.assign_layer@1`) name a body and a face inside of an object, where neither the command line nor the bus looks yet.

## What the first build taught

- The bus only knows what its view of the project knows. The results of scan commands stand in the journal and in no tree, so the view has to give them too, or a mark refuses what the command takes.
- In a program, an ID that an earlier step answered with is a text. A parameter with `entity` takes it, and an element of any kind.
