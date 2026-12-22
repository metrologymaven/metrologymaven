---
id: CORE.JRN.ERASE
title: Erase a private source file and keep the journal verifiable
level: 3
parent: CORE.JRN
kind: feature
status: leaf
phase: P0
size: M
owners: []
claimed_by:
satisfies: [REQ-CORE.JRN-005]
covers: []
depends_on: [CORE.JRN.ENTRY, CORE.JRN.CHAIN, CORE.STO.CAS, CORE.BUS.PIPE]
side_effect: W3
determinism: D0
cli: [fid journal erase-blob]
mcp: [journal_erase_blob]
journal: [journal.erase_blob@1]
updated: 2026-12-22
---

# CORE.JRN.ERASE: Erase a private source file and keep the journal verifiable

## Purpose

An import keeps a copy of its source file, so that it can be replayed (D-076). Such a file can be private. This node lets a person remove the copy and leaves a journal that says so: a verifier tells an erased blob from one that was lost or removed in secret.

## Scope

**In:** `journal.erase_blob@1`; the form of its entry; the rule that decides which blobs can be erased; the removal of the file.
**Out:** how a verification counts erased blobs (`CORE.JRN.CHAIN.VERIFY`); the removal of payloads; collection of unreferenced blobs (`CORE.STO.CAS`); copies outside the project, such as a backup, an exported package or a project saved under another name.

## Requirements

- **REQ-CORE.JRN.ERASE-001** When a person runs `journal.erase_blob@1` on a blob that only replay records name, the system shall commit one entry whose header has the output `blob:<digest>` as a tombstone, and shall then remove the blob's bytes from the store.
- **REQ-CORE.JRN.ERASE-002** If the blob is a payload, or an argument, event or result of any entry names its digest, then the command shall be refused with `precondition` and nothing shall be removed.
- **REQ-CORE.JRN.ERASE-003** If no entry references the blob, then the command shall be refused with `not_found`.
- **REQ-CORE.JRN.ERASE-004** When the blob is already absent or already erased, the command shall still commit its entry, so that an erasure that was interrupted after its commit can be finished.
- **REQ-CORE.JRN.ERASE-005** When a principal other than a person runs the command, the system shall refuse it.
- **REQ-CORE.JRN.ERASE-006** The command's description shall say that imports keep copies of their source files in the project's `blobs` folder, and that erasing one makes the entries that read it not replayable.

## Acceptance criteria

- **AC-1** Given a project with one import of a file, when a person erases the file's blob, then the blob is gone, the journal holds one more command entry with the tombstone `blob:<digest>`, `journal.verify_chain@1` is `ok` with one erased blob, and a replay of the import is `NOT_REPLAYABLE` naming the blob.
- **AC-2** (error path) Given a payload blob, a blob that an event names, and a digest that no entry references, then the command is refused with `precondition`, `precondition` and `not_found`, and no file and no entry changes.
- **AC-3** (error path) Given a script or an agent, then the command is refused.
- **AC-4** Given an erasure whose entry was committed and whose file was not removed, when the command runs again, then the file is removed.

## Design

- **Registry command(s):** `journal.erase_blob@1`, W3, D0, human only, on MCP as a request only, undo `none`; params `{ blob: Digest, reason: string }`; result `{ blob, entries: [EntryHash] }`, the entries that read it.
- **Algorithm:** read every verified entry once; note the entries that reference the digest, and refuse if one has it as its payload or names the text of the digest in its arguments, events or result. Return a prepared removal, which the pipeline runs after the commit (`CORE.BUS.PIPE.STAGE` REQ-011). A chunked blob loses its manifest and every chunk that no other blob has.
- **Errors:** `not_found`, `precondition`, `policy`, `conflict`.
- **Determinism:** D0.
- **Crate:** `fid-journal-cmd` (module `erase`), with the removal in `fid-store`.
- **What stays:** the digest of the file stays in the reference rows and in the replay record. Who has the same file can tell that it was imported.

## Test fixtures

None: the tests make their projects.

## Build prompt

> In crate `fid-journal-cmd`, add module `erase` with `journal.erase_blob@1` (W3, D0, human only, MCP request only, undo none). Read the journal through a source trait; refuse a blob that is a payload or that an argument, event or result names, and one that nothing references. Commit one entry whose output is the tombstone of `blob:<digest>`, and remove the bytes afterwards through a prepared effect. Add the removal to `fid-store`. Tests: AC-1 to AC-4 through the composed bus.

## Open questions

- A payload cannot be erased by a command yet. Verification already tolerates an absent payload (REQ-CORE.JRN.CHAIN.VERIFY-007).

## Children

_Leaf: none._
