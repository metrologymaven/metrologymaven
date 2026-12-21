---
id: QUAL.CRA.SUPPORT
title: Support-period statement and security-update policy
level: 3
parent: QUAL.CRA
kind: task
status: leaf
phase: P1a
size: S
owners: []
claimed_by:
built_in: [fid-xtask]
built_pr: 921
satisfies: [REQ-QUAL.CRA-001]
covers: []
depends_on: []
uses_artifacts: [ECO.REL.LTS, ECO.APPS.LIST]
side_effect: W1
determinism: D0
cli: []
mcp: []
journal: []
updated: 2026-12-17
---

# QUAL.CRA.SUPPORT: Support-period statement and security-update policy

## Purpose

Publishes, per product line (each focused app and the `fid` CLI and verifier), how many months it receives security updates, which versions get fixes and how fixes are delivered, with a counsel review status. The statement is data so the release gate can read its review status and a check can keep it consistent with the LTS lines the release process actually maintains.

## Scope

**In:**
- `compliance/cra/support.toml` schema `qual-cra-support/1`: per product line, support period in months, versions receiving fixes (rule such as "latest stable minor and every supported LTS line"), delivery (new patch release through the normal channels; no in-product download per `ECO.REL.UPD`), review status `draft|counsel_reviewed` with reviewer reference
- Rendered page `compliance/cra/SUPPORT.md`
- Consistency check: every product line in the app list has an entry; the support period is at least the LTS minimum window; every LTS line marked supported is within a stated period

**Out** (and which node owns it instead):
- LTS line dates and backport policy (owned by `ECO.REL.LTS`)
- The distribution gate status file (owned by `QUAL.CRA.CLASS`)
- Legal sufficiency of the period (counsel)

## Requirements

- **REQ-QUAL.CRA.SUPPORT-001** The support statement shall give, for every product line in the app list plus `fid` and `fid-verify`, a support period in whole months, the rule naming which versions receive security fixes, the delivery method and a review status of `draft` or `counsel_reviewed`.
- **REQ-QUAL.CRA.SUPPORT-002** If a product line in the app list has no entry, or an entry's period is shorter than the minimum LTS window in `lts.toml`, then the check shall fail and name the line.
- **REQ-QUAL.CRA.SUPPORT-003** If an entry has review status `counsel_reviewed` without a reviewer reference, then the check shall fail.
- **REQ-QUAL.CRA.SUPPORT-004** The rendered page shall be generated from the data file, shall cite legal acts by designator and article number only, and shall show the review status of each entry.

## Acceptance criteria

- **AC-1** Given fixture `fixtures/qual/cra/support/ok/` (app list with Inspect and Report, `lts.toml` with `min_window_months = 24`, `support.toml` with 4 entries of 36 months), when `cargo xtask qual cra support --data support.toml --apps apps.toml --lts lts.toml --out out/` runs, then it exits 0 and `out/SUPPORT.md` equals the golden file.
- **AC-2** (error path) Given `missing-line/` (no Report entry), then it exits 1 naming `report`.
- **AC-3** (error path) Given `short/` (Inspect 12 months), then it exits 1 naming `inspect`.
- **AC-4** (error path) Given `no-reviewer/`, then it exits 1.

## Design

- **Registry command(s):** none; repository tool `cargo xtask qual cra support --data <toml> --apps <toml> --lts <toml> --out <dir>` (W1).
- **Data structures:** `compliance/cra/support.toml` is `schema = "qual-cra-support/1"` and one `[[line]]` per product line: `id`, `months` (whole, 1 to 1200), `fixes` (which versions get security fixes), `delivery`, `review = { status = "draft" | "counsel_reviewed", reviewer_ref }`. A draft has no `reviewer_ref`. `reviewer_ref` is a ticket or file number, never a person's name; it is not shown on the page. Texts are one line of at most 500 characters. `fixes` and `delivery` are plain text: none of `` ` * [ ] < > \ | @ # & _ ~ $ ``, `://` or `www.`, no `:name:`, no `GH-` with a number and no word that looks like a commit hash (the rule of `QUAL.THREAT`), since they go on the page as they are.
- **Algorithm:** load the app list (only the `[[app]]` IDs of `apps.toml` of `ECO.APPS.LIST`; `fid` and `fid-verify` are not apps), the LTS policy (`[policy] min_window_months` and each `[[line]]` with `line` as `MAJOR.MINOR`, `start`, `end`, `status` of `supported` or `ended`, each line once; other fields are not read); check; render a fixed template sorted by product line.
- **Supported LTS lines.** Every period is at least the window of each LTS line with `status = "supported"`, in whole months from `start` to `end`, a part of a month counting as one. Ended lines do not count.
- **Other lines.** A statement for a product line that is in no list fails (`CRA-SUPPORT-UNKNOWN`): it would otherwise be published for nothing, or hide a renamed app.
- **The page.** A heading `# Support periods and security updates`; a comment that the page is written by the tool from `compliance/cra/support.toml` and is not to be edited; one paragraph saying what the page lists, that the statements concern Regulation (EU) 2024/2847, Article 13 (designator and article only), and that a statement marked "draft" has not been reviewed by counsel and is not final; then a table with the columns Product line, Security updates for, Versions that get fixes, How fixes are delivered, Review. A row has the ID as code, `<months> months`, the two texts, and `reviewed by counsel` or `draft`. When a check fails, or an input cannot be read, no page is written and an old one in `--out` is removed.
- **App list reader.** `fid_app_manifest::read_app_ids` takes any token of up to 128 bytes. This module reads the IDs itself and holds them to `^[a-z][a-z0-9-]{1,15}$` of REQ-ECO.APPS.LIST-001, since each becomes a row of a public page. `fid` and `fid-verify` are no apps.
- **Errors:** `CRA-SUPPORT-PARSE`, `CRA-SUPPORT-MISSING(line)`, `CRA-SUPPORT-UNKNOWN(line)`, `CRA-SUPPORT-SHORT(line)`, `CRA-SUPPORT-REVIEWER(line)`, `CRA-SUPPORT-IO`. Exit 0; 1 when a statement fails the check; 2 when an input cannot be read or is not of its form.
- **Determinism:** D0.
- **Performance budget:** under 1 s.
- **Crate:** `fid-xtask` (module `qual::cra::support`).

## Test fixtures

`fixtures/qual/cra/support/{ok,missing-line,short,no-reviewer}/`; synthetic, CC-BY-4.0.

## Build prompt

> In `fid-xtask`, add module `qual::cra::support` with `qual cra support --data <support.toml> --apps <apps.toml> --lts <lts.toml> --out <dir>`. Schema `qual-cra-support/1`: per product line (each app in apps.toml plus `fid` and `fid-verify`) months, fixes, delivery, review {status draft|counsel_reviewed, reviewer_ref}. Fail on a missing line, a period below `lts.toml` `[policy] min_window_months`, or counsel_reviewed without reviewer_ref. Render `SUPPORT.md` from a fixed template showing each status; cite legal acts by designator and article number only (never quote). No panics, deny unwrap/expect. Tests: AC-1..AC-4 of spec node QUAL.CRA.SUPPORT.

## Open questions

- The actual support periods are maintainer decisions with counsel input; the data file starts with every entry `draft`. Neither `compliance/cra/support.toml`, nor the app list of `ECO.APPS.LIST`, nor `release/lts.toml` of `ECO.REL.LTS` exists in the repository yet, so the check runs on fixtures only.
- Question for counsel: secondary sources [unverified against the Official Journal] read Article 13(8) of Regulation (EU) 2024/2847 as asking for a support period of at least five years, unless the product is expected to be in use for less. Is that so for these product lines? If it is, the LTS minimum of 24 months in `ECO.REL.LTS` and the periods stated here have to change. This tool checks only that the statement fits the app list and the LTS policy; it says nothing about the period in law.
- `QUAL.CRA.CLASS` reads the review status of each statement (through `parse_support` and `Review::is_counsel_reviewed`) for the status file of gate `qual-cra`, and relies on this check having run first.
- Maintainer waiver 2026-12-17 (AGENTS rule 1), by the maintainer's agent under the standing delegation of such decisions: this page was changed in the PR with the code. In substance: the Design names the fields, the plain-text rule, the template of the page, the rule for supported LTS lines (from the Scope), the error for an unknown product line, and why the module reads the app list itself; `uses_artifacts` names the files read; the Build prompt says `fixes`.

## Children

_Leaf: none._
