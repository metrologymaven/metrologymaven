---
id: UNC.RDL.FREEZE.CMD
title: The commands to freeze and show a release
level: 4
parent: UNC.RDL.FREEZE
kind: feature
status: leaf
phase: P0
size: S
owners: []
claimed_by:
satisfies: [REQ-UNC.RDL.FREEZE-001, REQ-UNC.RDL.FREEZE-002, REQ-UNC.RDL.FREEZE-003, REQ-UNC.RDL.FREEZE-004]
covers: []
depends_on: [UNC.RDL.FREEZE.SET, CORE]
cli: [fid rdl freeze-release, fid rdl show-release]
mcp: [rdl_freeze_release, rdl_show_release]
side_effect: [W3, R0]
determinism: D0
journal: [rdl.freeze_release@1, rdl.show_release@1]
updated: 2026-12-16
---

# UNC.RDL.FREEZE.CMD: The commands to freeze and show a release

## Purpose

Lets a human maintainer freeze a release from the datasets in the RDL store, and anybody show it. A stored release never changes.

## Scope

**In:** `rdl.freeze_release@1` (W3) and `rdl.show_release@1` (R0); the append-only store of releases; the journal entry, which says who froze it and when.

**Out:** the release file and its digest (`UNC.RDL.FREEZE.SET`); the store of datasets.

## Requirements

- **REQ-UNC.RDL.FREEZE.CMD-001** When a human principal runs `rdl.freeze_release@1` with a name and a selection file, the system shall store the release of `UNC.RDL.FREEZE.SET` in one journaled commit whose entry has the `suite_digest`.
- **REQ-UNC.RDL.FREEZE.CMD-002** If a release with the same name exists, then the command shall fail with `release_exists` and leave the stored release unchanged.
- **REQ-UNC.RDL.FREEZE.CMD-003** If freezing fails, then the command shall store nothing and return the error of `UNC.RDL.FREEZE.SET`.
- **REQ-UNC.RDL.FREEZE.CMD-004** If the principal is an agent, then the command shall not execute and shall at most file a human-approval request.
- **REQ-UNC.RDL.FREEZE.CMD-005** When `rdl.show_release@1` is called with a name, the system shall return the members and the `suite_digest` of that release.

## Acceptance criteria

- **AC-1** Given the records and the selection of `fixtures/rdl/freeze/`, when `fid rdl freeze-release --name rdl-release-0.0.0-fixture.1 --select <handle> --json` runs as a human maintainer, then the stored release equals `release/release.json` and one journal entry has its `suite_digest`.
- **AC-2** (error path) Given AC-1 again with the same name, then it fails with `release_exists` and the stored release is unchanged.
- **AC-3** (error path) Given a selection with a tier B ID, an unknown ID or a record whose cross-check is open, then it fails naming that ID and stores nothing.
- **AC-4** (agent) Given an MCP call from an agent principal, then no release is created and the result is a pending human-approval request.
- **AC-5** (replay) Given the journal from AC-1, when replayed in exact mode, then the outcome is `IDENTICAL`.

## Design

- **Registry command(s):** `rdl.freeze_release@1` (W3; `name`, `select: ImportHandle`; returns `{name, suite_digest, count}`), `rdl.show_release@1` (R0; `name`; returns the release).
- **Data structures:** `RdlRelease` of `UNC.RDL.FREEZE.SET`, stored by name, append-only.
- **Errors:** those of `UNC.RDL.FREEZE.SET`, `release_exists`, `release_not_found`.
- **Determinism:** D0.
- **Performance budget:** freeze 10,000 members in under 1 s [unverified until measured].
- **Crate:** `fid-rdl`.

## Test fixtures

`fixtures/rdl/freeze/` of `UNC.RDL.FREEZE.SET`.

## Build prompt

> Register `rdl.freeze_release@1` (side-effect class W3: human-only; on MCP an agent call only files an approval request; CLI `fid rdl freeze-release`) and `rdl.show_release@1` (R0; `fid rdl show-release`), both with `--json`. Freeze reads the selection file through an import-root handle, calls `fid_rdl::RdlRelease::freeze` on the RDL store, refuses a name that exists (`release_exists`) and stores the release append-only, with one journal entry holding the `suite_digest`. Show returns members and digest.
> Tests with `fixtures/rdl/freeze/`: AC-1 to AC-5 of spec node UNC.RDL.FREEZE.CMD. No panics, no `unwrap`.

## Open questions

- Names that end with `-candidate.<n>` are for the candidates of `UNC.RDL.GEN.MAKE`, which nobody has approved. The command has to refuse them [add the requirement when this leaf is built].
- Two release names can differ only in the case of their pre-release part (`-RC.1`, `-rc.1`). A store that keeps releases by name must not mix them up on a file system that ignores case.
- The program has no store of datasets yet, and `rdl.list_dataset@1` and `rdl.show_dataset@1` are not registered. Where it is kept comes first: a release is about the kernel and belongs to no project.

## Children

_Leaf: none._
