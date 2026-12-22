---
id: D-080
title: Recorded element links and importing a program file as a draft
status: accepted
raised_by: AUTO.REC.CONV and AUTO.PROG.INTERP builds
blocks: []
decide_by: 2026-12-22
updated: 2026-12-22
---

# D-080: Recorded element links and importing a program file as a draft

## Question

1. How does a program made from the journal run a second time, when its steps name elements by the IDs the recording gave them?
2. How does a program that a person wrote in an editor become a draft in a project?

## Context

[AUTO.REC.CONV](../spec/auto/rec/conv/NODE.md) stores every argument as a literal, byte for byte as journaled (REQ-001). A new run creates new elements with new IDs, so a later step that names an element an earlier step made would name the recorded one. The expression language cannot replace such an ID in general: it has no way to build a list or an object, and construction commands take their inputs as a list of objects.

[AUTO.PROG.EDIT.OPS](../spec/auto/prog/edit/ops/NODE.md) edits a draft that exists, and `program.from_journal@1` makes one from a recording. No command turns a program file into a draft.

## Options

| Option | For | Against |
|---|---|---|
| Bind results and rewrite arguments to expressions | Uses existing constructs | Cannot reach IDs inside lists and objects; breaks REQ-001 |
| Give every created element an explicit recorded ID | No new concept | The ID already exists on the branch a run forks from |
| **Links in the program's `meta`, applied by the interpreter to literals** | Literals stay as recorded; works at any nesting; an exact replay sends the recorded bytes | A literal may be sent with another ID than the document shows |

## Decision

1. A program's `meta.recorded_elements` maps a step ID to `{"field", "id"}`: the result field that names what the step made, and the ID it had when recorded. After that step runs, the interpreter sends every string equal to `id` in a literal argument of a later step as the field's present value. Keys, parts of strings and expression arguments are never changed. `program.from_journal@1` writes the links that later steps need.
2. `program.import_draft@1` (W1) reads a program file through a read-root handle and makes it the open draft of its program ID. Replacing an open draft needs that draft's digest. The caller is the author of every step that is new or changed, so a script's or an agent's file still needs a person's adoption before release.
3. A `path_like` parameter has the static type `element<data_handle>`, so a `data_handle` program parameter can be passed to it.

## Consequences

- A recorded step whose caller chose the element's ID explicitly gets no link, and a second run of it is refused as an ID collision.
- `program.show@1` and the editor views should show the links next to the steps they concern.
