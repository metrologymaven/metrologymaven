---
id: QUAL.THREAT.REVIEW
title: Per-minor-release threat-model review record
level: 3
parent: QUAL.THREAT
kind: task
status: leaf
phase: P1a
size: M
owners: []
claimed_by:
built_in: [fid-xtask]
built_pr: 918
satisfies: [REQ-QUAL.THREAT-004]
covers: []
depends_on: [QUAL.THREAT.REG]
uses_artifacts: [ECO.REL.PROC.GATES]
side_effect: W1
determinism: D0
cli: []
mcp: []
journal: []
updated: 2026-12-16
---

# QUAL.THREAT.REVIEW: Per-minor-release threat-model review record

## Purpose

Produces and checks the review record that must exist for each `MAJOR.MINOR` before it is tagged: who reviewed, which areas changed since the previous review, and which threats were added, changed or closed. The added, changed and closed lists are computed from the register at the two review points, so the reviewer confirms rather than retypes them. `ECO.REL.PROC.GATES` (gate `qual-threat`, `--pre-tag`) blocks the tag when the record is missing, is a draft, or names the author of its PR as reviewer.

## Scope

**In:**
- Record file `security/threat/reviews/<MAJOR.MINOR>.toml`, next to the register; the release workflow hands it to the gate as `threat/reviews/<MAJOR.MINOR>.toml`. Schema `qual-threat-review/1`
- `qual threat review-draft`: computes the register diff between the previous review's register digest and the current register, and the changed coverage areas
- `qual threat review-check`: validates a record
- Reviewer rule from D-003: the reviewer is a maintainer other than the author of the record's PR

**Out** (and which node owns it instead):
- Register schema and diff library (owned by `QUAL.THREAT.REG`)
- Blocking the tag (owned by `ECO.REL.PROC.GATES`)

## Requirements

- **REQ-QUAL.THREAT.REVIEW-001** The review record shall name the `MAJOR.MINOR`, the reviewer, the PR author, the previous review's version and register SHA-256 if there was one, the current register SHA-256, the changed coverage areas and the threat IDs added, changed and closed.
- **REQ-QUAL.THREAT.REVIEW-002** When `review-draft` runs, the tool shall compute the added, changed and closed threat IDs and the changed areas from the two register versions.
- **REQ-QUAL.THREAT.REVIEW-003** If the record's lists differ from the lists recomputed from the two registers, or its current register SHA-256 differs from the committed register, then `review-check` shall fail and name the field.
- **REQ-QUAL.THREAT.REVIEW-004** If the reviewer equals the PR author or is not in the maintainer list, then `review-check` shall fail.

## Acceptance criteria

- **AC-1** Given fixture `fixtures/qual/threat/review/ok/` (registers at 1.3 and 1.4 with one added, one changed and one closed threat; maintainers list), when `cargo xtask qual threat review-draft --minor 1.4 --previous reviews/1.3.toml --previous-register register-1.3.toml --register register.toml --out out/` runs, then the draft equals `expected-1.4.toml`, in which the reviewer, the PR author and the notes are empty.
- **AC-2** Given the completed record, when `qual threat review-check --record reviews/1.4.toml --register register.toml --previous-register register-1.3.toml --maintainers maintainers.txt --pr-author alice` runs, then it exits 0.
- **AC-3** (error path) Given a record whose `closed` list omits the closed threat, then the check exits 1 naming `closed`.
- **AC-4** (error path) Given reviewer `alice` and PR author `alice`, then the check exits 1.
- **AC-5** (joint) Given inputs of the release gate without a review, then gate `qual-threat` blocks `v1.4.0-beta.1`; with AC-2's record at `threat/reviews/1.4.toml` it passes, the same file under the name `1.5.toml` does not open the gate for `v1.5.0-beta.1`, and AC-1's draft at `threat/reviews/1.4.toml` blocks.

## Design

- **Registry command(s):** none; repository tools `cargo xtask qual threat review-draft ...` (W1) and `cargo xtask qual threat review-check ...` (R0).
- **Data structures:** `Review { schema, minor, reviewer, pr_author, previous: { minor, register_sha256 }, register_sha256, changed_areas, added, changed, closed, notes }`. `notes` is free text of at most 2000 characters that no tool prints.
- **Algorithm:** diff entries by ID; an entry is changed when any field other than `owner` and `issue` differs; areas changed are the union of areas of added, changed and closed entries; an entry that moved to another area counts for both.
- **Order.** IDs are sorted; areas stand in the order of `QUAL.THREAT.REG`. A record with another order fails.
- **First review.** Without `--previous` and `--previous-register` every entry is added, and the record has no `previous`. The check wants `--previous-register` exactly when the record has `previous`.
- **The review before.** All records lie in one folder. The record cannot choose the review before it: `review-check` takes the record of the greatest earlier `MAJOR.MINOR` in the record's folder (files named `<MAJOR.MINOR>.toml`), and `previous` has to name it and its register digest, it has to be signed (a reviewer named), and `--previous-register` has to be that register. A record without `previous` passes only when there is no earlier record. `review-draft` also refuses an unsigned record as the review before.
- **Names.** `reviewer`, `pr_author` and `--pr-author` are single account names: 1 to 64 printable ASCII characters without spaces. They are compared without regard to case, as GitHub does. The maintainers list has the form that `ECO.CI.BOTS.BLOCK` uses: one account per line, `#` for comments, at most 64 KiB.
- **What the gate checks itself.** The release gate reads the record with this node's parser and blocks a draft (no reviewer or no PR author) and a record whose reviewer is its PR author. Whether the lists fit the registers and the reviewer is a maintainer is left to `review-check` in the record's PR.
- **Errors:** `REVIEW-PARSE`, `REVIEW-MISMATCH(field)`, `REVIEW-REVIEWER`, `REVIEW-IO`. Exit 0; 1 when the record does not fit the registers, the folder or the call; 2 when an input or output cannot be read or written, or is not of its form (a record that is not a record exits 2 too, since nothing could be compared).
- **Determinism:** D0.
- **Performance budget:** under 1 s.
- **Crate:** `fid-xtask` (module `qual::threat`, file `review.rs`).

## Test fixtures

`fixtures/qual/threat/review/ok/` with two synthetic register versions and a maintainers list; CC-BY-4.0.

## Build prompt

> In `fid-xtask` module `qual::threat`, add `qual threat review-draft --minor <M.m> --register <toml> [--previous <review.toml> --previous-register <toml>] --out <dir>` and `qual threat review-check --record <toml> --register <toml> [--previous-register <toml>] --maintainers <txt> --pr-author <login>`. Record schema `qual-threat-review/1` stored at `security/threat/reviews/<MAJOR.MINOR>.toml`: minor, reviewer, pr_author, previous {minor, register_sha256}, register_sha256, changed_areas, added, changed, closed, notes. Draft computes the diff by threat ID (changed = any field other than owner or issue differs). Check recomputes and fails on any mismatch, on a `previous` that is not the signed record of the greatest earlier minor in the record's folder, on names that are not single accounts, on reviewer equal to PR author, or on a reviewer not in the maintainers list. The release gate reads the record with the same parser and blocks a draft or a self-review. Use the register parser from `qual::threat`. Canonical TOML ordering; no panics, deny unwrap/expect. Tests: AC-1..AC-5 of spec node QUAL.THREAT.REVIEW.

## Open questions

- The check shows that the record fits the registers and names a maintainer who did not write the PR. It does not show that the named person agreed or read the model: for that the PR has to carry that person's approval. The workflow that runs the check has to take `--pr-author` from GitHub and compare the approvals with `reviewer`; it is not built.
- `--maintainers` is a file that the caller supplies; the repository has no maintainers list yet. The reviewer has to be a maintainer who did not open the record's PR. With one maintainer that is possible only when somebody else (a contributor, or a separate account) opens the PR and the maintainer reviews it. Under today's practice, where every PR is opened from the maintainer's account, no record can pass.
- That rule comes from QUAL.THREAT's reading of D-003, which is about decision records. D-052 later removed human architectural review gates during the build and made independent agent review (AGENTS rule 8) their replacement, but it does not speak of the review before a release. This page keeps the stricter rule: the gate is not enforced by any workflow yet, nothing is released, and loosening a security review is not done in passing. Before the first minor release a decision has to say whether an independent agent review, recorded on the PR, may stand in for a second maintainer, and how such a reviewer is named and checked.
- The parent QUAL.THREAT still says that this node adopts the gate's proposed path; the record lies at `security/threat/reviews/` and the workflow hands it to the gate as `threat/reviews/`. To be corrected on the parent page.
- Maintainer waiver 2026-12-16 (AGENTS rule 1), by the maintainer's agent under the standing delegation of such decisions: this page was changed in the PR with the code, together with `release/gates.toml`, `release/runbook.toml`, the rendered `release/RUNBOOK.md`, `fixtures/rel/gates/` and the gate's reading of the record in `rel::gates` (ECO.REL.PROC.GATES). In substance: the record lies next to the register, the draft also needs the previous register, the first review has no previous one, the review before is taken from the record's folder, names are single accounts, the gate blocks a draft and a self-review, and AC-1, AC-2 and AC-5 were changed to fit.
- External reviewers (non-maintainers) are not provided for; D-003 requires a maintainer other than the author.

## Children

_Leaf: none._
