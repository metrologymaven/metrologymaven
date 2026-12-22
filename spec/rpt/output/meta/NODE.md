---
id: RPT.OUTPUT.META
title: Export envelope: metadata and export-root writes
level: 3
parent: RPT.OUTPUT
kind: task
status: leaf
phase: P1a
size: M
owners: []
claimed_by:
satisfies: [REQ-RPT.OUTPUT-003, REQ-RPT.OUTPUT-007]
covers: []
depends_on: [IO.REG, CORE.STO, RPT.MODEL.BIND]
side_effect: W1
fs_effect: write_root
determinism: D0
cli: []
mcp: []
journal: []
built_in: [fid-report-out]
built_pr: 788
updated: 2026-12-22
---

# RPT.OUTPUT.META: Export envelope: metadata and export-root writes

## Purpose

The shared envelope every RPT export uses: it builds the export metadata record (resolved-report digest, template ID and version, kernel version, formatter and renderer versions) in canonical form, and it writes finished bytes into an approved **local** export root by handle, atomically, returning a receipt for the export command's journal event. The PDF, spreadsheet, CSV and SPC exporters call it, so the side-effect rules (CONSTITUTION §3.1: W1 with `fs_effect: write_root`; X1 only when data leaves the machine) are enforced in one place.

## Scope

**In:** `ExportMeta` type and canonical serialisation; `ExportSink` that resolves an export-root handle, validates the file name, writes atomically and returns an `ExportReceipt`; refusal of non-local roots for W1 exports; overwrite policy.

**Out:** embedding metadata into a specific format (PDF info, spreadsheet properties: `RPT.OUTPUT.PDF`, `RPT.OUTPUT.SHEET`); the export commands themselves (siblings); export-root configuration and handle resolution rules (`IO.REG`); atomic-write primitive (`IO.REG.WRITE`); sending to network destinations (X1 commands, not here).

## Requirements

- **REQ-RPT.OUTPUT.META-001** The system shall build an `ExportMeta` record holding the resolved-report digest, template ID and version, kernel version, every formatter ID and version, and the renderer ID and version, and shall serialise it as RFC 8785 canonical JSON.
- **REQ-RPT.OUTPUT.META-002** `ExportMeta` shall contain no wall-clock time, host name or user name, so that the same resolved report and renderer give byte-identical metadata.
- **REQ-RPT.OUTPUT.META-003** The export sink shall write only into an approved export root identified by its handle, whoever asks. Anything but the handle of a root fails with error `raw_path_forbidden`, a handle without such a root with `root_not_found`, and nothing is written.
- **REQ-RPT.OUTPUT.META-004** If the export root is on a network file system (as `CORE.STO.LAYOUT` tells one), or the caller does not name it as local, then the sink shall fail with error `report.export_root_not_local` and write nothing, because such writes are X1 and need separate commands.
- **REQ-RPT.OUTPUT.META-005** The sink shall accept a file name of at most 128 bytes made only of ASCII letters, digits, `.`, `_` and `-`, not starting with `.` and valid with the same meaning on every platform (not `CON.pdf` or `a.`; names that differ only in case are one file on some platforms), and otherwise fail with error `report.export_name_invalid`.
- **REQ-RPT.OUTPUT.META-006** If the target file exists and overwrite was not requested, then the sink shall fail with error `report.export_exists` and leave the file unchanged.
- **REQ-RPT.OUTPUT.META-007** The sink shall write atomically (temporary file in the same root, flush, rename), so that after a crash the target is either the old file or the complete new file.
- **REQ-RPT.OUTPUT.META-008** After a successful write, the sink shall return an `ExportReceipt` with root handle, file name, byte count and SHA-256 of the written bytes, for the calling command's journal event.
- **REQ-RPT.OUTPUT.META-009** When a report export command runs without `resolved`, the system shall export the report that was made or changed last at the head of the journal, and if the project has no report, then it shall fail with error `report.not_found`, say in words how to make one, and write nothing.
- **REQ-RPT.OUTPUT.META-010** When a report export command fills a report in, its result shall hold the ID of that report as `report_id`.
- **REQ-RPT.OUTPUT.META-011** When a report export command runs without `root`, the system shall write into the only approved export folder that takes this kind of file, and if there is none or more than one, then it shall fail with error `root_not_found`, name the folders to choose from, and write nothing.
- **REQ-RPT.OUTPUT.META-012** When a report export command runs without a file name, the system shall make the name from the title of the report, by the rule in the Design, so that it is valid by REQ-005.
- **REQ-RPT.OUTPUT.META-013** When a file name lacks the extension of the format, the system shall add it, and if the name ends in the extension of another report format, then the export shall fail with error `report.export_name_invalid`.
- **REQ-RPT.OUTPUT.META-014** If the target file exists and overwrite was not requested, then the refusal of a report export command shall name the file and the two ways on: another name, or `overwrite`.

## Acceptance criteria

- **AC-1** Given fixture `fixtures/rpt/output/resolved_small` (a resolved report document), when `ExportMeta` is built and serialised, then the bytes equal the golden file `fixtures/rpt/output/resolved_small.meta.json` exactly, and building it twice gives identical bytes.
- **AC-2** Given a temporary approved export root handle, when 1 MiB of seeded random bytes (seed 7) is written as `report_a.pdf`, then the file exists, the receipt's SHA-256 and byte count match, and no temporary file remains in the root.
- **AC-3** (error path) Given an agent principal, when a raw path is passed instead of a handle, then the sink fails with `raw_path_forbidden` and the root is unchanged.
- **AC-4** (error path) Given names `../x.pdf`, `.hidden`, `a/b.pdf` and a 129-byte name, when each is written, then each fails with `report.export_name_invalid`.
- **AC-5** Given an existing `report_a.pdf`, when written again without overwrite, then it fails with `report.export_exists`; with overwrite, the file is replaced and the receipt reflects the new bytes.
- **AC-6** (error path) Given a root that the caller does not name as local, or one on a network share, when a write is attempted, then it fails with `report.export_root_not_local` and nothing is left in the root.
- **AC-7** (crash safety) Given a fault injected after the temporary write and before the rename, when the sink runs, then the target file is unchanged, and a sink call on that root removes the temporary file once it is an hour old.
- **AC-8** Given a computer with one approved export folder and a project named `Gehäuse 7/2` with a report made from `tmpl:char-table`, when `fid report export-pdf` runs with no parameter, then the file `Gehaeuse-7-2.pdf` is in that folder and the result holds the ID of the report. The same holds for HTML, CSV and the spreadsheet with their extensions.
- **AC-9** Given two reports, when a block is added to the first after the second was made, then an export without `resolved` writes the first; after an undo of that block it writes the second.
- **AC-10** (error path) Given a project without a report, no approved export folder, two approved export folders, or a file of that name, when `fid report export-pdf` runs with no parameter, then it fails with a sentence that names the next step, and no file and no journal entry is written.

## Design

- **Registry commands:** none of its own; used by `report.export_pdf@1`, `report.export_spreadsheet@1`, `report.export_csv@1`, `stats.export_qdas@1`, `stats.export_qif@1`, `stats.export_csv@1` (all W1, `fs_effect: write_root`).
- **Data structures:** `ExportMeta { report_digest: Sha256, template: Option<(TemplateId, u32)>, kernel_version, formatters: Vec<(FormatterId, Version)> (sorted), renderer: (RendererId, Version) }`; `ExportReceipt { root: ExportRootHandle, name: ExportName, bytes: u64, sha256: Sha256 }`; `ExportName` is a validated newtype.
- **Interfaces consumed:** `RootSet` (`IO.REG.ROOTS`) for the handle and `AtomicWriter` (`IO.REG.WRITE`) for the write. The caller names the roots that are meant as local; `fid_store::layout::is_network_folder` checks their folders.
- **Algorithm:** validate name -> parse handle -> look the root up -> local check -> resolve the root -> `AtomicWriter` (exists and overwrite check, stale temporary files, write, sync, move, SHA-256) -> receipt. `prepare` stops before the move, for exports of several files; `check` is the dry run.
- **Name from a title (REQ-012):** ASCII letters, digits, `.` and `_` stay; `ä ö ü ß` become `ae oe ue ss`, and a capital `Ae Oe Ue ss`; every run of other characters becomes one `-`; `.` and `-` at both ends go; at most 100 bytes stay. If nothing is left, or the rest is no valid name on some platform (`CON`), the name is `report`. A report that is named by the digest of an earlier export has no title at hand: its name is `report-` and the first eight digits of the digest.
- **Errors:** `raw_path_forbidden`, `report.export_root_not_local`, `report.export_name_invalid`, `report.export_exists`, `root_not_found`, `report.export_renderer_invalid`, `report.export_io { kind }`. On Windows a file that is open in another program gives the kind `permission_denied`, as a read-only one does. A link with the name of the export that leaves the root gives `path_outside_root`, also without overwrite. One that stays inside gives `report.export_exists`, or `not_a_regular_file` with overwrite.
- **Determinism:** D0 for metadata bytes; file writing is I/O with a deterministic result.
- **Performance budget:** write throughput limited by disk; metadata build under 1 ms [unverified until measured].
- **Crate:** `fid-report-out`.

## Test fixtures

- `fixtures/rpt/output/resolved_small` and its golden `resolved_small.meta.json`: a small synthetic resolved report authored in-project (CC-BY-4.0).
- Temporary export roots created per test; seeded random payloads (seed 7).

## Build prompt

> In crate `fid-report-out`, implement the export envelope used by all report and statistics exports.
>
> **Types:** `ExportMeta` (resolved-report digest, optional template ID and version, kernel version, sorted formatter IDs and versions, renderer ID and version; no time, host or user fields) serialised as RFC 8785 canonical JSON; `ExportName` (1–128 bytes of `[A-Za-z0-9._-]`, not starting with `.`); `ExportReceipt { root, name, bytes, sha256 }`.
>
> **Sink:** `ExportSink::new(roots: &RootSet, local: &BTreeSet<RootId>)` and `write(principal, root, name, bytes, overwrite) -> Result<ExportReceipt, ExportError>`. Only `root://<root-id>` names a root; anything else gets `raw_path_forbidden`. A root that is not in `local` or is on a network file system gets `report.export_root_not_local` (CONSTITUTION §3.1: local export is W1 `write_root`, anything leaving the machine is X1 and is not this sink's job). Existing target without overwrite -> `report.export_exists`. Write through `fid_io_reg::AtomicWriter`; return SHA-256 and byte count.
>
> **Acceptance tests:** AC-1 to AC-7 above with fixture `fixtures/rpt/output/resolved_small` and golden `resolved_small.meta.json`, including the fault-injection crash test.
>
> **Constraints:** CONSTITUTION §8 (no panic, no `unsafe`, no `unwrap`/`expect`; all input hostile); C7 (no network); never follow symlinks out of the root (rely on the resolver and re-check the final path). Do not implement any file format. Spec: `spec/rpt/output/meta/NODE.md`.

## Open questions

- **One writer (maintainer decision, 2026-12-13).** The sink uses `AtomicWriter` and has no writer of its own. Its rule for leftovers replaces the one this node had: removing every `.*.tmp-*` file at each call would delete the file another export is still writing, and files of other programs.
- **Which roots are local (maintainer decision, 2026-12-13).** Both the caller and the file system have to say so. Nothing in `IO.REG` has the setting yet, so the caller names the roots. A folder on a network share is refused even then, before anything is created: through a share `AtomicWriter` wrote its temporary file, could neither move nor remove it, and left the whole report there. That leftover is a fault of `IO.REG.WRITE` for its other users. On Linux and macOS the file systems are told by a fixed list in `CORE.STO.LAYOUT`: mounts through FUSE, such as sshfs, count as local, and 9P, which WSL uses for the Windows drives, as a network.
- **A report edited in memory.** `ExportMeta` takes the digest that `ResolvedReport` carries. Its fields are public, so code that changes them without `finalize` gets a record with the old digest.
- PDF/A or spreadsheet formats may need metadata in format-specific fields; those mappings belong to the PDF and SHEET children.

## Children

_Leaf: none._
