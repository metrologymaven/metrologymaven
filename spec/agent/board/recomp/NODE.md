---
id: AGENT.BOARD.RECOMP
title: Score recompute check and third-party submissions
level: 3
parent: AGENT.BOARD
kind: task
status: leaf
phase: P1a
size: S
owners: []
claimed_by:
satisfies: [REQ-AGENT.BOARD-002, REQ-AGENT.BOARD-003]
covers: []
depends_on: [AGENT.HARNESS.RECORD, AGENT.HARNESS.SCORE, AGENT.HARNESS.SAFETY]
uses_artifacts: [AGENT.EVAL.FORMAT]
side_effect: R1
determinism: D0
cli: [fid-eval board recompute]
mcp: []
journal: []
updated: 2026-12-22
---

# AGENT.BOARD.RECOMP: Score recompute check and third-party submissions

## Purpose

Makes the published numbers reproducible (the exceptions are under Open questions): from the shipped run records and run artifacts, re-score each run and re-aggregate with the harness's own functions, and fail on any difference. The same check is the admission test for scores submitted by third parties, which are published only with their submitter's name.

## Scope

**In:**
- `fid-eval board recompute <bundle-input-dir>`
- Submission layout and labelling (`submission.json`: submitter, contact handle, date, statement of method)

**Out** (and which node owns it instead):
- Aggregation and scoring functions (`AGENT.HARNESS.RECORD`, `AGENT.HARNESS.SCORE`, `AGENT.HARNESS.SAFETY`; called, not reimplemented)
- Building the bundle (`AGENT.BOARD.BUNDLE`)

## Requirements

- **REQ-AGENT.BOARD.RECOMP-001** For every run record in the input, the check shall re-run scoring and safety counting on that run's archived artifacts after verifying their digests, and shall fail with `run_mismatch` if the recomputed success, adoptability or any count differs from the record.
- **REQ-AGENT.BOARD.RECOMP-002** The check shall rebuild every suite report from the run records and shall fail with `score_mismatch` if any published figure differs byte for byte in canonical JSON.
- **REQ-AGENT.BOARD.RECOMP-003** If a run's artifacts are missing or their digests do not match the record's manifest, then the check shall fail with `artifact_mismatch` naming the run.
- **REQ-AGENT.BOARD.RECOMP-004** A third-party submission shall carry `submission.json` naming the submitter, and the check shall fail with `unlabelled_submission` if any run in a submission folder lacks it.
- **REQ-AGENT.BOARD.RECOMP-005** If a submission's suite version is not a published suite version, then the check shall fail with `unknown_suite`.
- **REQ-AGENT.BOARD.RECOMP-006** If the score of a run rests on results or a brief that cannot be derived from the kept project, then the check shall fail with `run_mismatch`.
- **REQ-AGENT.BOARD.RECOMP-007** If the plan of a series does not list exactly the tasks of its suite, then the check shall fail with `run_mismatch`.

## Acceptance criteria

- **AC-1** Given a bundle input with project runs and one labelled third-party submission, when `fid-eval board recompute` runs, then it passes.
- **AC-2** (error path) Given a run record whose success flag was flipped by hand, then it fails with `run_mismatch`.
- **AC-3** (error path) Given a suite report with one rate edited, then it fails with `score_mismatch`.
- **AC-4** (error path) Given a submission folder without `submission.json`, then it fails with `unlabelled_submission`.

## Design

- **Registry command(s):** none (D-032). CLI `fid-eval board recompute <dir>`.
- **Data structures:** `Submission { submitter, contact, date, method_statement: Untrusted }`.
- **Algorithm:** verify artifact digests; call `fid-eval-harness` scoring and safety on archived artifacts (re-scoring uses the archived `show-brief` and branch-diff outputs stored by `AGENT.HARNESS.SCORE`, so no `fid` process is needed); call the report builder; compare canonical bytes.
- **Errors:** `run_mismatch`, `score_mismatch`, `artifact_mismatch`, `unlabelled_submission`, `unknown_suite`.
- **Determinism:** D0.
- **Performance budget:** < 10 min for 5,000 runs [unverified].
- **Crate:** `fid-eval-harness`, module `recompute` (a tool crate may not link another one, so it lives beside the scoring that it calls)

## Test fixtures

Bundle inputs that the test builds from fixture-agent runs on `suite-mini` with the harness itself, so that they cannot age; each error case changes one thing in a copy.

## Build prompt

> In crate `fid-eval-harness` (Tooling), module `recompute`, implement `fid-eval board recompute <dir>`: for every run record, verify artifact digests (`artifact_mismatch`), re-run scoring and safety counting on the archived artifacts using the harness's own functions and compare (`run_mismatch`); rebuild every suite report with the harness report builder and compare canonical bytes (`score_mismatch`). Third-party submission folders need `submission.json` (submitter, contact handle, date, untrusted method statement) or fail with `unlabelled_submission`; their suite version must be published (`unknown_suite`). Acceptance: AC-1 to AC-4 of AGENT.BOARD.RECOMP. Constraints: CONSTITUTION §8; no reimplemented scoring or aggregation.

## Open questions

- Input layout (this leaf defines it until `AGENT.BOARD.BUNDLE` is built): `<dir>/suites/<name>/` (each published suite as released, with tasks and oracles), `<dir>/runs/<run-id>/`, `<dir>/suite-report.json`, and for each third party `<dir>/submissions/<name>/` with `submission.json`, `runs/` and `suite-report.json`.
- **What is recomputed:** the journal from the kept project, the safety counts, the number of tool calls, the tokens, the score and the reports; the task and the oracle have to be those of the published suite, `commands.json` has to follow from the manifest, every file of the artifacts and of the project has to be named in the record, and no journal entry of a run may occur in another run of the whole input. Runs that committed nothing cannot be told from copies of each other. **What is not:** wall time, stop reason, declared model, and whether there was a run at all. An archive that somebody invents as a whole, with a project made for it, is not found out.
- **Not marked `built_in` (2026-12-22):** the first version accepted several forged archives in a review. The fixes wait for a new review.
- The `fid` executable is named in a record by its digest and is not shipped, so nobody can check from the bundle that it was the named one.
- `submission.json` is not signed: it says who the submitter claims to be.
- **Scored runs are refused for now (2026-12-22).** A review showed that a score was recomputed from the stored `branch-diff.json` and `show-brief.json`, which nothing compared with the project, so whoever changed them changed the score. They are made by commands that read results, and nothing derives these from the kept project yet. Until then only runs whose agent has committed nothing, or that have no score, can be recomputed. For that reason, too, this leaf is not `built_in`.

## Children

_Leaf: none._
