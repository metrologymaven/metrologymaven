---
id: AUTO.CLI.NAMES
title: Names in place of element IDs
level: 3
parent: AUTO.CLI
kind: task
status: leaf
phase: P0
size: M
owners: []
claimed_by:
built_in: [fid-cli]
satisfies: [REQ-AUTO.CLI-010]
covers: []
depends_on: [AUTO.CLI.DISPATCH, AUTO.CLI.TARGET, CORE.PRJ.TREE]
side_effect: R0
determinism: D0
cli: []
mcp: []
journal: []
updated: 2026-12-22
---

# AUTO.CLI.NAMES: Names in place of element IDs

## Purpose

A person who made the element "Top" types `--element Top` and not 36 characters of an ID. The command line looks the name up in the open project and sends the ID. So the journal, scripts that read it and agents see IDs only, and a later rename changes nothing that was done.

## Scope

**In:**
- A name typed for a parameter that means an element of the element tree
- What is said about the element that was taken, and the refusal when it is none or several

**Out** (and which node owns it instead):
- Names in a JSON document (`--params`), in MCP and in scripts over the bus: these take IDs
- Which parameters mean an element: the schemas of the commands (`CORE.REG.DEF`)
- Names of parts, runs, stages, reports and alignments, which are not in the element tree
- The element tree and its names (`CORE.PRJ.TREE`)

## Requirements

- **REQ-AUTO.CLI.NAMES-001** When a parameter that the schema marks as a reference to an element is typed as a text that is not an ID, the CLI shall look the text up among the current names of the elements of the open project.
- **REQ-AUTO.CLI.NAMES-002** When exactly one element has that name and a kind that the parameter takes, the CLI shall send its ID and shall write its name, its kind and its ID to standard error.
- **REQ-AUTO.CLI.NAMES-003** If no element or more than one has that name and a kind that the parameter takes, then the CLI shall refuse the command with `usage_error`, shall send nothing but the lookup, and shall list the elements in question with their kinds and IDs.
- **REQ-AUTO.CLI.NAMES-004** If elements have that name but none has a kind that the parameter takes, then the refusal shall say which kind is wanted and which kinds were found.
- **REQ-AUTO.CLI.NAMES-005** The CLI shall compare names exactly, with upper and lower case and every blank, and shall not complete or correct one; for a name that no element has it shall name the most similar ones.
- **REQ-AUTO.CLI.NAMES-006** The CLI shall send a text that is an ID unchanged and without a lookup, also if an element has that text as its name.
- **REQ-AUTO.CLI.NAMES-007** The CLI shall not look up a value from a JSON document.
- **REQ-AUTO.CLI.NAMES-008** Which parameters are looked up shall follow from the schemas of the manifest alone.

## Acceptance criteria

With the real program:

- **AC-1** Given a point set "Top", when `fid fit ls-plane --name P --element Top` runs, then a plane is fitted, the journal has the ID of the point set and not its name as the parameter, and standard error names the element and its ID.
- **AC-2** (error path) Given two point sets "Top", when the same command runs, then exit code 2, both are listed with their IDs, and the journal has no new entry; with one of these IDs it runs.
- **AC-3** (error path) Given "Top" and the text `top`, then the command is refused and "Top" is offered.
- **AC-4** (error path) Given a plane "P", when `--element P` is typed where a point set is wanted, then the refusal says that P is a plane.
- **AC-5** Given `--dry-run`, then nothing is written, and the ID that was taken is said.
- **AC-6** Given a name in `--params`, then it is not looked up, and the bus refuses it.
- **AC-7** Given a name with an escape sequence or a line break, then a message has neither.
- **AC-8** Given an element "Top", when its name stands for the ID in `project show-value`, `project describe-element`, `project show-dependencies`, `project move-element`, `geo describe-element`, `geo query-knn` and `geo create-selection`, then each runs on that element and says its ID; given an ID that nothing in the project has, or that of a group where an element is needed, then the refusal names the parameter, the ID, the two kinds or how to list the elements.

## Design

- **Registry command(s):** none; the lookup reads `project.list_elements@1` through the session of the call, page by page.
- **Data structures:** the command tree of a call knows for each command the parameters with `x-ref` and their kind, from the manifest.
- **Algorithm:** after the project is open and before the call is sent; one list for all names of the call. The kinds match as on the bus: `feature` takes `feature.plane`.
- **Errors:** `usage_error`. If the elements cannot be listed, the refusal of the bus.
- **Determinism:** D0 for a given state of the project.
- **Performance budget:** no lookup without a name; one page of 5,000 elements at a time.
- **Crate:** `fid-cli` (module `names`)

## Test fixtures

None; the tests make a project with the real program.

## Build prompt

> In crate `fid-cli`, add module `names`. From the manifest, keep for each command the parameters whose schema, or the schema of whose items, has `x-ref` `element` or `feature`. After the project is open and before the call is sent, take the values of these parameters that were typed and are no IDs, list the elements through `project.list_elements@1`, and put the ID of the one element with exactly that name and a fitting kind in place. Refuse none and several with the candidates. Say on standard error what was taken. Never touch a value from `--params`.

## Open questions

- Decided 2026-12-22 ([D-123](../../../../decisions/D-123-a-reference-to-any-entity.md)): `x-ref: "entity"` marks a parameter that takes any entity. `project.*` and `geo.*` have it; `mesh.*`, `scan.*` and `align.*` get it from their owners.
- Groups, stages, frames and selections have IDs, but the list of elements does not have them, so their names are not looked up yet. An alignment has no name in `align.list_alignments@1`, only its ID and its algorithm; once it has one, that list can be used in the same way.
- Another process can rename an element between the lookup and the call. The ID that was said is the one that is used.
- **Open: commands that are built and not offered.** 117 commands that nodes flagged built name are not in `fid`, each with its reason in `crates/fid-compose/tests/not_offered.txt`; the test `offered` keeps that list right. Next to connect: `project.set_tags`, `project.set_metadata`, `project.find_elements_by_tag` and `project.replace_input`. `ci/built-without-command.md` lists the built nodes without a command, was made once and is to move to `docs/`; whether what it calls contained is also used was not checked by hand.

## Children

_Leaf: none._
