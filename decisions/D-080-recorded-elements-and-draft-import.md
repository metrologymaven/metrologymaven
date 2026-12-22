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

1. An **identity** is a UUID, 32 hexadecimal digits (a frame) or a `sha256:` digest; all zeros is the world frame and none. Every identity in a program is one of two things:
   - **linked**: `meta.recorded_elements` maps it to `{"counts", "event", "path", "step"}`: the step that makes it, a JSON Pointer into that step's journal events, the event's type, and the length of every list on the way. After that step ran, a literal argument that is this identity is sent as the one now at that place. Another event type or another length stops the run (`element_unresolved`): the second of two meshes means nothing in a file with three.
   - **shared**: `meta.shared_elements` lists it. Every run uses this very element, for example the nominal. The caller of `program.from_journal@1` or `program.record_stop@1` names these with `shared`.
   Anything else could be the recorded part, and a run on it would succeed. So it is refused three times: by the conversion (`foreign_element`), by `program.check@1` and with it by the release (`foreign_element`, and `element_not_ready` where the step that makes it has not run on every path), and at run time, where the final arguments of every step may name only what this run made, what is shared, and what the caller or the operator gave.
   Some commands also find a stage, layer, group, frame or run by its **name** (`fid_program::refs::NAMED`). There a text that is no identity must be shared too, or be the name an earlier step of the program gave to such a thing. `active`, for the stage in use, is such a text: it must be shared, since the stage in use may hold the recorded part. What is listed in `shared` and used by no step refuses the conversion (`bad_shared`).
   Keys, parts of strings and expressions are never replaced, so an identity there must be shared. File handles name no element.
2. `program.import_draft@1` (W1) reads a program file through a read-root handle and makes it the open draft of its program ID. Replacing an open draft needs that draft's digest. The caller is the author of every step that is new or changed, and of the **header** if anything outside the steps changed: parameters and defaults, variants, variables, metadata with its links, subroutine signatures, and which steps there are in which order. The header has the program's own ID in every list of authored, unadopted or adopted steps. So a script's or an agent's change of a default, or of the order, needs a person's adoption before release like any step. A person's edit vouches only for what the person wrote: it does not vouch for a header that a script changed before it, nor for a step that it only moved, or changed along with another one.
3. A `path_like` parameter has the static type `element<data_handle>`, so a `data_handle` program parameter can be passed to it.

## Consequences

- Drafts recorded by builds before this decision have no author for their header, so a journal in which one was released does not open its program state. None was shipped.
- Rejected on review: linking a result field to the recorded ID. Imports return no IDs, other commands return them in lists, and a missing link was silent.
- Commands that find their input by themselves (the active alignment, for example) name no identity, so nothing here sees which one they take. The same holds for an export of the active stage, which in a run also holds what the working branch had.
- A program that writes a file names the file it was recorded with, and an export never replaces a file. Until a parameter can name an output file, a second run needs the first run's file moved.
- A recorded step whose caller chose the element's ID explicitly gets no link, and a second run of it is refused as an ID collision.
- `program.show@1` and the editor views should show the links next to the steps they concern.
