---
id: QUAL.CRA.CLASS
title: CRA classification record and distribution-gate status
level: 3
parent: QUAL.CRA
kind: task
status: leaf
phase: P1a
size: S
owners: []
claimed_by:
built_in: [fid-xtask]
built_pr: 922
satisfies: [REQ-QUAL.CRA-002, REQ-QUAL.CRA-004]
covers: []
depends_on: []
uses_artifacts: [QUAL.CRA.SUPPORT, ECO.REL.PROC.GATES]
side_effect: W1
determinism: D0
cli: []
mcp: []
journal: []
updated: 2026-12-20
---

# QUAL.CRA.CLASS: CRA classification record and distribution-gate status

## Purpose

Records the project's position under the EU Cyber Resilience Act (product class and the project's role, for example manufacturer or open-source steward) as fields that each carry a review status, and writes `cra/status.json`, the file `ECO.REL.PROC.GATES` gate `qual-cra` reads to disable EU distribution venues until both this record and the support statement are counsel-reviewed. It stores counsel's conclusions; it never draws them.

## Scope

**In:**
- `compliance/cra/classification.toml` schema `qual-cra-class/1`: fields `product_class` and `role`, each with value, review status `draft|counsel_reviewed`, reviewer reference and date; record-level `final` flag
- Rule: `final = true` only when every field is `counsel_reviewed`
- Status file `cra/status.json` (path proposed by `ECO.REL.PROC.GATES`, adopted here) holding support-statement and classification review statuses and digests

**Out** (and which node owns it instead):
- Support statement (owned by `QUAL.CRA.SUPPORT`)
- Disabling venues (owned by `ECO.REL.PROC.GATES`)
- The legal classification itself (counsel)

## Requirements

- **REQ-QUAL.CRA.CLASS-001** The classification record shall hold `product_class` and `role`, each with a value, a review status of `draft` or `counsel_reviewed`, and for `counsel_reviewed` a reviewer reference and date.
- **REQ-QUAL.CRA.CLASS-002** If the record has `final = true` while any field is `draft`, then the check shall fail.
- **REQ-QUAL.CRA.CLASS-003** The tool shall write `cra/status.json` with `support_status` and `classification_status`, each `counsel_reviewed` only when every entry of the respective file is `counsel_reviewed` (and, for classification, `final = true`), otherwise `draft`, plus the SHA-256 of both files.
- **REQ-QUAL.CRA.CLASS-004** If either input file is missing or unparsable, then the tool shall still write `cra/status.json` with that status `draft` and a reason, so the gate disables EU venues rather than failing open.

## Acceptance criteria

- **AC-1** Given fixture `fixtures/qual/cra/class/reviewed/` (both files fully reviewed, final), when `cargo xtask qual cra status --support support.toml --class classification.toml --out out/` runs, then `out/cra/status.json` has both statuses `counsel_reviewed` and equals the golden file.
- **AC-2** Given `draft/` (role still `draft`), then `classification_status` is `draft`.
- **AC-3** (error path) Given `bad-final/` (`final = true`, one field draft), then `qual cra check-class` exits 1.
- **AC-4** Given a missing `classification.toml`, then the status file has `classification_status = draft` with reason `missing`.
- **AC-5** (joint) Given AC-2's status file and case `cra-draft` of the `ECO.REL.PROC.GATES` fixtures (`fixtures/rel/gates/cases.json`), then the gate lists every `eu_distribution` venue as disabled and does not block.

## Design

- **Registry command(s):** none; repository tools `cargo xtask qual cra check-class --class <toml>` (R0) and `cargo xtask qual cra status --support <toml> --class <toml> --out <dir>` (W1).
- **Data structures:** `Field { value, status, reviewer_ref, reviewed_on }`; `Classification { product_class: Field, role: Field, final }`; `Status { schema: "qual-cra-status/1", support_status, classification_status, reasons, support_sha256, class_sha256 }`.
- **Algorithm:** parse both files (support with the `qual::cra::support` types); fold statuses; write canonical JSON.
- **The record.** `schema = "qual-cra-class/1"`, `final` (true or false), and the tables `[product_class]` and `[role]` with `value`, `status`, and for `counsel_reviewed` `reviewer_ref` (a ticket or file number, never a person's name) and `reviewed_on` (`YYYY-MM-DD`). A draft has neither. Texts are one line of at most 200 characters; no other field is read.
- **check-class** names, field by field, a `counsel_reviewed` field without `reviewer_ref` or `reviewed_on` (`CRA-CLASS-REVIEWER(field)`) and, in a final record, a draft field (`CRA-CLASS-FINAL(field)`). Exit 0, 1 for either, 2 for a record that cannot be read.
- **The status file.** `{class_sha256, classification_status, reasons, schema, support_sha256, support_status}` as canonical JSON (keys sorted). A digest is the SHA-256 of the file's bytes (`sha256:` and hex), or `null` for a file that is not there. `support_status` is `counsel_reviewed` only when the statement can be read, has entries for `fid` and `fid-verify` (so an empty statement is never reviewed), and every entry is reviewed and names its review (`Review::is_counsel_reviewed` of `qual::cra::support`). The statement is not checked against the app list or the LTS policy here: the workflow runs `qual cra support` first and stops when it fails, and the gate relies on that. `classification_status` is `counsel_reviewed` only when both fields are reviewed with reference and day and the record is final.
- **Reasons**, support first: `<file>: missing` (also for a path through a file), `<file>: unreadable`, `<file>: unparsable: <error>` where `<error>` starts with its code (`CRA-SUPPORT-PARSE` or `CRA-CLASS-PARSE`), `support: <line> has no entry` for `fid` and `fid-verify`, `support: <line> is a draft`, `support: <line> names no reviewer_ref`, `classification: <field> is a draft`, `classification: <field> names no reviewer_ref and reviewed_on`, `classification: not final`; `<file>` is `support` or `classification`. They name no path and no message of the system, so the file is the same on every machine.
- **Old files.** `status` removes `cra/status.json` from `--out` before it reads anything. When the command line cannot be read, or the old file cannot be removed, it exits 2 and leaves what is there: the workflow stops on exit 2.
- **Errors:** `CRA-CLASS-PARSE`, `CRA-CLASS-FINAL(field)`, `CRA-CLASS-REVIEWER(field)`, `CRA-CLASS-IO`. The status command never exits non-zero on content; it exits 2 only on bad usage or output failure.
- **Determinism:** D0.
- **Performance budget:** under 1 s.
- **Crate:** `fid-xtask` (module `qual::cra::class`).

## Test fixtures

`fixtures/qual/cra/class/{reviewed,draft,bad-final}/`; synthetic values such as `class = "placeholder-a"`, never a real legal conclusion; CC-BY-4.0.

## Build prompt

> In `fid-xtask`, add module `qual::cra::class` with `qual cra check-class --class <toml>` and `qual cra status --support <toml> --class <toml> --out <dir>`. Classification schema `qual-cra-class/1`: product_class and role, each {value, status draft|counsel_reviewed, reviewer_ref, reviewed_on}, plus final. check-class fails when final is true with any draft field, or counsel_reviewed lacks reviewer_ref. status writes `cra/status.json` (schema `qual-cra-status/1`, canonical JSON): support_status and classification_status (counsel_reviewed only when every entry is, and classification is final), reasons, SHA-256 of both inputs; a missing or unparsable input yields `draft` with a reason, never an error exit (fail closed for EU venues). Reuse the support types of `qual::cra::support`. No panics, deny unwrap/expect. Tests: AC-1..AC-5 of spec node QUAL.CRA.CLASS.

## Open questions

- Counsel review is needed for the product class and the project's role before EU distribution; when counsel input exists, maintainers should record it here and, if a choice remains, open a decision.
- AC-5 is not tested with this pull request: the gate that reads the file (`rel gates`, `ECO.REL.PROC.GATES`) is in a pull request of its own that has not been merged. Its case `cra-draft` of `fixtures/rel/gates/cases.json` is a hand-written file with the same two status fields. The joint test, to be added with whichever of the two lands second: give `fixtures/qual/cra/class/draft/expected-status.json` to the gate as `cra/status.json` and expect every `eu_distribution` venue closed and no block.
- The gate reads the schema and the two statuses: not the reasons or the digests. A status file with any other schema is refused (PR #923). A file left in the gate's inputs from an earlier run would be trusted, so the workflow writes it right before the gate runs.
- Neither `compliance/cra/classification.toml` nor `compliance/cra/support.toml` exists yet, and no workflow runs `qual cra status`; until one does, gate `qual-cra` finds no file, which blocks the release (`missing_blocks = true` in the gate list of `ECO.REL.PROC.GATES`) and closes the EU venues.
- REQ-001 asks for "a reviewer reference and date" for `counsel_reviewed`; the reader takes a field without them and `check-class` names it, so that the status file can still be written (draft) for such a record.
- Maintainer waiver 2026-12-17 (AGENTS rule 1), by the maintainer's agent under the standing delegation of such decisions: this page was changed in the PR with the code. In substance: the Design names the fields of the record, the form of the status file and its reasons, and the removal of an old file.

## Children

_Leaf: none._
