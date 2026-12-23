---
id: UNC.RDL.FREEZE
title: Frozen RDL release sets and suite digest
level: 3
parent: UNC.RDL
kind: feature
status: split
phase: P0
size: L
owners: []
claimed_by:
satisfies: [REQ-UNC.RDL-005]
covers: []
depends_on: [UNC.RDL.FORMAT, CORE]
side_effect: W3
determinism: D0
cli: [fid rdl freeze-release, fid rdl show-release]
mcp: [rdl_freeze_release, rdl_show_release]
journal: [rdl.freeze_release@1, rdl.show_release@1]
updated: 2026-12-16
---

# UNC.RDL.FREEZE: Frozen RDL release sets and suite digest

## Purpose

Freezes a named, versioned set of RDL datasets into an immutable release whose digest (`rdl_suite_digest`) enters the kernel manifest. The frozen set defines what "bit-identical on the reference set" means for kernel patch releases and for the native-versus-WASM gate. Freezing is a controlled-record action.

## Scope

**In:** the release file, its digest, and the check of the files that belong to it (`SET`); the commands that store and show a release, and who may freeze (`CMD`).

**Out:**
- Recording the digest in the kernel manifest (owned by `KRN.MAN`)
- Running the release set (owned by `UNC.RDL.AST` and `KRN.MAN.VAL`)
- Signing the release (owned by `TRUST`)

## Requirements

- **REQ-UNC.RDL.FREEZE-001** The system shall freeze a list of dataset IDs under a name into a release that holds the current digest of each dataset and one `suite_digest` over members, name and schema.
- **REQ-UNC.RDL.FREEZE-002** If a release with the same name exists, then freezing shall fail with `release_exists`, and no release shall ever be modified after it is stored.
- **REQ-UNC.RDL.FREEZE-003** If any listed dataset is missing, fails validation, is tier B, or has an open cross-check, then freezing shall fail with a typed error naming it and store nothing.
- **REQ-UNC.RDL.FREEZE-004** The command `rdl.freeze_release@1` shall not refuse a caller for being no person (D-072); who may run a W3 command is for the bus policy, and the journal entry names the true actor.
- **REQ-UNC.RDL.FREEZE-005** The `suite_digest` shall be identical on every platform for the same release.

## Acceptance criteria

- **AC-1** Given the five records of the fixture release, when they are frozen by the command and by the library, then both give the same release file, and its `suite_digest` is the one computed without the crate.

## Interfaces

- **Consumes:** records and digests of `UNC.RDL.FORMAT`.
- **Provides:** the release file `rdl-release/v1` and the release directory, to `KRN.MAN.MANI`, `KRN.MAN.VAL`, `UNC.RDL.AST` and `UNC.RDL.LINT`.

## Constraints and invariants

- A release never holds a tier B dataset.
- A release file that does not have its own digest is refused wherever it is read.

## Decomposition hints

One leaf for the data (no store, no principal, usable in CI and in the validation harness), one for the commands.

## Open questions

- **Split 2026-12-16.** The commands need a store of datasets in the program, which does not exist: `rdl.list_dataset@1` and `rdl.show_dataset@1` are not registered either. The release format does not, and the validation harness is waiting for it.

## Children

| ID | Title | Satisfies | Covers |
|---|---|---|---|
| UNC.RDL.FREEZE.SET | Release file, suite digest and release directory (leaf) | 001 003 005 | none |
| UNC.RDL.FREEZE.CMD | The commands to freeze and show a release (leaf) | 001 002 003 004 | none |
