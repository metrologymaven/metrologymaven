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
updated: 2026-12-22
---

# UNC.RDL.FREEZE.CMD: The commands to freeze and show a release

## Purpose

Lets a human maintainer freeze a release from the datasets in the RDL store, and anybody show it. A stored release never changes.

## Scope

**In:** `rdl.freeze_release@1` (W3) and `rdl.show_release@1` (R0); the append-only record of the releases in the journal of a project; the journal entry, which says who froze it and when.

**Out:** the release file and its digest (`UNC.RDL.FREEZE.SET`); a store of datasets, records and points.

## Requirements

- **REQ-UNC.RDL.FREEZE.CMD-001** When a human principal runs `rdl.freeze_release@1` with a name and a selection file, the system shall store the release of `UNC.RDL.FREEZE.SET` in one journaled commit whose entry has the `suite_digest`.
- **REQ-UNC.RDL.FREEZE.CMD-002** If a release with the same name exists, then the command shall fail with `release_exists` and leave the stored release unchanged.
- **REQ-UNC.RDL.FREEZE.CMD-003** If freezing fails, then the command shall store nothing and return the error of `UNC.RDL.FREEZE.SET`.
- **REQ-UNC.RDL.FREEZE.CMD-004** If the principal is an agent, then the command shall not execute and shall at most file a human-approval request.
- **REQ-UNC.RDL.FREEZE.CMD-005** When `rdl.show_release@1` is called with a name, the system shall return the members and the `suite_digest` of that release, and whether a person froze it in this project, it came with the program or the host, or its name says that it is a candidate.
- **REQ-UNC.RDL.FREEZE.CMD-006** If the pre-release part of the name contains `candidate`, in upper or lower case, then the command shall fail with `candidate_name`.
- **REQ-UNC.RDL.FREEZE.CMD-007** When the command freezes, the system shall take the data sets from the release directory that the call names, and check every selected record and point file against its digest.
- **REQ-UNC.RDL.FREEZE.CMD-008** If the directory does not have the suite digest that the call gives as reviewed, then the command shall fail with `source_differs`.
- **REQ-UNC.RDL.FREEZE.CMD-009** When a release is frozen or shown, the system shall return the name and digest of the directory it was selected from.
- **REQ-UNC.RDL.FREEZE.CMD-010** If the release that the call would freeze does not have the suite digest that the call gives as its result, then the command shall fail with `result_differs` and store nothing.

## Acceptance criteria

- **AC-1** Given the records and the selection of `fixtures/rdl/freeze/`, when `fid rdl freeze-release --name rdl-release-0.0.0-fixture.1 --from <handle> --source-digest <digest> --select <handle> --result-digest <digest> --json` runs as a human maintainer, then the stored release equals `release/release.json` and one journal entry has its `suite_digest`.
- **AC-2** (error path) Given AC-1 again with the same name, then it fails with `release_exists` and the stored release is unchanged.
- **AC-3** (error path) Given a selection with a tier B ID, an unknown ID or a record whose cross-check is open, then it fails naming that ID and stores nothing.
- **AC-4** (agent) Given an MCP call from an agent principal, then no release is created and the result is a pending human-approval request.
- **AC-5** (replay) Given the journal from AC-1, when replayed in exact mode, then the outcome is `IDENTICAL`.
- **AC-6** (error path) Given a name that says candidate, a name that differs from a taken one only in case, or a selected record or point file that is missing or changed, then it fails, names the data set or the file, and stores nothing.
- **AC-7** Given a release that a person froze, one that came with the program and a candidate, when each is shown, then the result says which it is.
- **AC-8** (error path) Given a selection that leaves out one data set of the reviewed release, and the result digest of the whole one, then it fails with `result_differs` and stores nothing.

## Design

- **Registry command(s):** `rdl.freeze_release@1` (W3; `name`, `from: ImportHandle` of a folder, `source_digest`, `select: ImportHandle`, `result_digest`, the suite digest that the person expects of the frozen release; returns `{name, suite_digest, count, source, source_digest}`), `rdl.show_release@1` (R0; `name`; returns `{release, source, standing}` with `standing` one of `frozen`, `supplied`, `candidate`).
- **Data structures:** `rdl-freeze/v1`, the body of the event: `{release, schema, source}` with the whole release file and the name and digest of the directory it was selected from. The releases of a project are what these events add up to. Nothing removes one.
- **Where it is kept:** in the journal of the project that the command runs in, because the confirmation by a person and the journal entry both need one. A maintainer keeps one project for reference data. The records and points stay in the release directory.
- **Errors:** those of `UNC.RDL.FREEZE.SET`, `release_exists`, `release_not_found`, `candidate_name`, `file_unreadable`, `principal_not_human`, `source_differs`, `result_differs`, `digest_invalid`, `source_invalid`, `release_too_large`.
- **Determinism:** D0.
- **Performance budget:** freeze 10,000 members in under 1 s [unverified until measured].
- **Crate:** `fid-rdl`.

## Test fixtures

`fixtures/rdl/freeze/` of `UNC.RDL.FREEZE.SET`.

## Build prompt

> Register `rdl.freeze_release@1` (side-effect class W3: human-only; on MCP an agent call only files an approval request; CLI `fid rdl freeze-release`) and `rdl.show_release@1` (R0; `fid rdl show-release`), both with `--json`. Freeze reads the selection file through an import-root handle, compares the suite digest of the release directory with the one given as reviewed and that of the new release with the one given as expected, checks every selected record and point file, refuses a name that exists (`release_exists`) and stores the release append-only, with one journal entry holding the `suite_digest`. Show returns members and digest.
> Tests with `fixtures/rdl/freeze/`: AC-1 to AC-8 of spec node UNC.RDL.FREEZE.CMD. No panics, no `unwrap`.

## Open questions

- **AC-1 is met only with a test confirmation of the person.** The shipped program has no way to confirm that a person is there (`PRESENCE_PROVIDERS` is empty, `CORE.BUS`), so it refuses everybody. It also has no command to create a project. A test pins this.
- **AC-4 is not met.** For both reasons the leaf is not marked as built. An agent freezes nothing. But the program refuses its call and files no request, because the host has no agent branches yet (`AUTO.MCP`).
- **A frozen release does not reach the kernel manifest or the program by itself.** `KRN.MAN.MANI.GEN` takes the `release.json` and the event that froze it, and a build has to bring the directory along. Neither step has a command, and `rdl.run_selftest@1` does not know a release that the project froze.
- **What freezing does not check:** the licence of a record, and which oracle agreed with it. `tools/rdl/candidate_sheet.py` checks both for a candidate.
- **Size:** one entry of the journal holds the release, so it has at most 8 MiB, between 28 000 and 58 000 data sets by the length of their IDs. `release_too_large` comes before any record is read.
- **A name is unique within a project** and against the releases of the program and the host. Two projects can freeze different data under one name; the digests tell them apart.
- **Resolved 2026-12-22:** the program has no store of datasets and needs none for this. The call names the reviewed release directory. Candidate names and names that differ only in case are refused (REQ-006, REQ-002).

## Children

_Leaf: none._
