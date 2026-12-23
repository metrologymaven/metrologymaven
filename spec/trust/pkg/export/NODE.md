---
id: TRUST.PKG.EXPORT
title: Export an unsigned Result Package to an export root
level: 3
parent: TRUST.PKG
kind: feature
status: leaf
phase: P1a
size: M
owners: []
claimed_by:
satisfies: [REQ-TRUST.PKG-008, REQ-TRUST.PKG-009]
covers: []
depends_on: [TRUST.PKG.MANIFEST, TRUST.PKG.CONTENT, CORE.REG.DEF, CORE.BUS.PIPE.HANDLER, CORE.BUS.POL.FS]
side_effect: W1
determinism: D0
cli: [fid sign export-package]
mcp: [sign_export_package]
journal: [sign.export_package@1]
updated: 2026-12-23
---

# TRUST.PKG.EXPORT: Export an unsigned Result Package to an export root

## Purpose

The registry command `sign.export_package@1`: takes an export selection and evidence tier, asks `TRUST.PKG.CONTENT` for the content set, serialises it with `TRUST.PKG.MANIFEST`, and writes the unsigned package atomically into an approved local export root. Per D-007 / CONSTITUTION §3.1 a write into a local export root is W1 with `fs_effect: write_root`.

## Scope

**In:**
- The registry entry, parameters, result type and generated CLI/MCP surfaces
- Export-root handle resolution and file-name rules
- Atomic write (temporary file, flush, rename) and overwrite refusal
- Dry-run that returns the manifest without writing
- The journal event and its result digest

**Out:**
- Content selection (`TRUST.PKG.CONTENT`)
- Serialisation (`TRUST.PKG.MANIFEST`)
- Signing the exported package (`TRUST.ESIG`)
- Export to a destination off the machine (would be X1; not offered here)
- Export-root approval and management (`AUTO` / `CORE` handle model)

## Requirements

- **REQ-TRUST.PKG.EXPORT-001** The command `sign.export_package@1` shall be side-effect class W1 with `fs_effect: write_root` and shall take parameters `selection`, `tier` (`results | features | points`), `root` (export-root handle) and `name` (file stem).
- **REQ-TRUST.PKG.EXPORT-002** If `root` is not a handle to an approved export root, or the caller passes a filesystem path, then the command shall fail with `pkg.bad_root` and write nothing.
- **REQ-TRUST.PKG.EXPORT-003** If `name` contains a path separator, a `..` segment, a reserved Windows device name or more than 128 bytes, then the command shall fail with `pkg.bad_name`.
- **REQ-TRUST.PKG.EXPORT-004** The command shall write to a temporary file in the same root and rename it to `<name>.fidpkg` only after a durable flush, so that no partial package is ever visible under the final name.
- **REQ-TRUST.PKG.EXPORT-005** If `<name>.fidpkg` already exists in the root, then the command shall fail with `pkg.exists` and leave the existing file unchanged.
- **REQ-TRUST.PKG.EXPORT-006** When run with `--dry-run`, the command shall return the manifest it would write and shall write no file and append no journal entry.
- **REQ-TRUST.PKG.EXPORT-007** When the command succeeds, it shall append one `sign.export_package@1` journal event whose result digest is the SHA-256 of the package's `statement.json`.
- **REQ-TRUST.PKG.EXPORT-008** When `elements` names elements of the project instead of a selection, the command shall write a package of tier `points` with their values in the active stage in `results/values.json` (TRUST.REPLAY.VALUE) and no ResultRecord.
- **REQ-TRUST.PKG.EXPORT-009** The journal segment of such a package shall hold every entry from the start that TRUST.PKG.CONTENT.JSEG chooses to the last entry of the stream that changes the project, which is a command or a move of a head, so that a later value cannot be left out. (A session header after it holds no value, and a replay of the export has it already.)
- **REQ-TRUST.PKG.EXPORT-010** The segment shall hold the events of its entries, and shall hold neither the identities, the reasons nor the arguments of the entries in readable form.
- **REQ-TRUST.PKG.EXPORT-011** If an element has no value in the active stage that a fit command made from points in the journal, then the command shall refuse, name the element and write nothing.

## Acceptance criteria

- **AC-1** Given project fixture `fixtures/projects/plate-3holes` and an approved export root handle, when `fid sign export-package --selection run:last --tier points --root out --name plate --json` runs, then `plate.fidpkg` exists, the JSON result holds the statement digest, and that digest equals the one recorded in the new journal event.
- **AC-2** Given AC-1 repeated into a second root, then both files are byte-identical.
- **AC-3** (error path) Given `--root C:/tmp` (a raw path) from an agent principal over MCP, when `sign_export_package` is called, then it fails with `pkg.bad_root`, no file is written and no journal entry is appended.
- **AC-4** (error path) Given `--name ../x`, `--name CON` and `--name` of 129 bytes, then each fails with `pkg.bad_name`.
- **AC-5** (error path) Given an existing `plate.fidpkg`, when AC-1 runs again, then it fails with `pkg.exists` and the file's digest is unchanged.
- **AC-6** (crash) Given a fault-injection hook that aborts after half the bytes are written, then no `plate.fidpkg` exists and only a temporary file remains, which the next export removes.
- **AC-7** (replay) Given the journal from AC-1, when replayed in exact mode, then the outcome is `IDENTICAL`.
- **AC-8** Given a new project with points and a fitted cylinder, all typed on the command line, when the cylinder is exported by its element ID, then `fid-verify replay` finds that its entry names no kernel (`KERNEL_UNNAMED`), and with the reference kernel as `--kernel` that the value is the same.
- **AC-9** (privacy) Given AC-8, then no name of the user of the computer and no reason given with a call stands in the package.
- **AC-10** (error path) Given an element that is no fitted feature, one that does not exist, and a file name that is taken, then the command refuses and writes nothing.
- **AC-11** Given a value that an agent fitted, on its own branch and after its promotion with later work of the agent on another branch, when it is exported, then the verifier finds the value the same.

## Design

- **Registry command(s):** `sign.export_package@1`, W1, `fs_effect: write_root`; params `selection: ExportSelection`, `tier: EvidenceTier`, `root: ExportRootHandle`, `name: FileStem`, `dry_run: bool`; result `{ path_in_root, statement_sha256, manifest }`. MCP tool `sign_export_package` (named tool; agent writes route per CORE bus rules).
- **Data structures:** `FileStem` newtype with validation.
- **Algorithm:** validate handle and name; `CONTENT::assemble`; `MANIFEST::serialise` into a temp file named `.<name>.<uuidv7>.tmp`; fsync file; rename; fsync directory where supported; journal.
- **Errors:** `pkg.bad_root`, `pkg.bad_name`, `pkg.exists`, `pkg.io`, plus errors passed through from content assembly.
- **Determinism:** D0 for the package bytes; temp file names are not part of the output.
- **Performance budget:** a 1 GiB points package written in under 15 s on reference hardware [unverified until measured].
- **Crate:** `fid-pkg` (module `export`), registered with the command registry.

## Test fixtures

- `fixtures/projects/plate-3holes`: small synthetic project with three hole results and their point sets (generated with a fixed seed, CC-BY-4.0).
- A fault-injection writer used only in tests.

## Build prompt

> In crate `fid-pkg`, add module `export` implementing registry command `sign.export_package@1` (side-effect class W1, `fs_effect: write_root`, CLI `fid sign export-package`, MCP `sign_export_package`). Parameters: `selection`, `tier` (`results|features|points`), `root` (an export-root handle, never a path), `name` (file stem, max 128 bytes, no separators, no `..`, no Windows device names), `dry_run`. Call the content assembler (`fid-pkg::content::assemble`) and the serialiser (`fid-pkg::manifest`), write to a temp file in the same root, flush durably, rename to `<name>.fidpkg`; refuse to overwrite (`pkg.exists`). Dry run returns the manifest and writes nothing. On success append one journal event `sign.export_package@1` whose result digest is the SHA-256 of `statement.json`. Errors: `pkg.bad_root`, `pkg.bad_name`, `pkg.exists`, `pkg.io`. Tests: the seven acceptance criteria (happy path with digest match, byte-identical second export, agent raw-path refusal over MCP, bad names, overwrite refusal, crash leaves no final file, exact replay `IDENTICAL`) on fixture `fixtures/projects/plate-3holes`. Constraints: CONSTITUTION §3 (W1, agents get handles only), §8 (no panics, no unwrap/expect, hostile input), determinism D0 for output bytes.

## Open questions

- **First step (2026-12-22, D-127).** The command takes `elements`, `root` (`root:<id>`), `name` (a file name with `.fidpkg`) and `preview`, as the exports of reports do. `selection`, `tier` and result records come with TRUST.PKG.CONTENT.SELECT. A person will then pick the values of a report, not element IDs.
- **What the package says of others.** The segment holds the events of all steps in its range, also of parts and names that have nothing to do with the exported value. Leaving them out would hide a later value. The help says so. Some events say themselves who did something and why, such as a rejection or the note of a request, and they are in the package; REQ-010 is about the fields of the entry. What a package should tell of the kind of actor is open (D-127).
- **Which entry (2026-12-23).** The value and its points are taken from the entries that lead to what the session sees. The same fit on a branch that nobody promoted is not named. The verifier looks for a later value in the order of the stream and does not tell branches apart, and says so (TRUST.REPLAY.VALUE).
- **Profile.** The package names the reserved digest of nothing as its profile until the journal has a field for it.

- The `.fidpkg` extension uses the internal working name and is renamed with D-002.
- The TRUST domain MCP pattern is `verify_*`; `sign_export_package` widens it (already raised in TRUST's open questions).

## Children

_Leaf: none._
