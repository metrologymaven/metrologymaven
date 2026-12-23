---
id: UNC.ORS.RUN
title: Suite execution in CI and published pass statistics
level: 3
parent: UNC.ORS
kind: feature
status: leaf
phase: P1a
size: M
owners: []
claimed_by:
satisfies: [REQ-UNC.ORS-004]
covers: []
depends_on: [UNC.ORS.TRACE, UNC.RDL.AST, CORE]
side_effect: W2
determinism: D1
cli: [fid rdl run-suite]
mcp: [rdl_run_suite]
journal: [rdl.run_suite@1]
updated: 2026-12-22
---

# UNC.ORS.RUN: Suite execution in CI and published pass statistics

## Purpose

Runs ORS suites: each case is evaluated through the registry command its aim names (GD&T evaluations, alignments, size, filters or propagation), the result is compared with the expected value within the case's acceptance tolerance, and per-suite pass statistics are recorded and published as data for the conformance dashboard. The full ORS release runs on every merge to `main` within a 10-minute budget.

## Scope

**In:**
- `rdl.run_suite@1` (W2; `--dry-run` for scratch): run one or more suites, journal one run record
- Dispatch by case aim to the registry command (through the bus, never by calling crates directly)
- Comparison with expected values using the `UNC.RDL.AST` comparison functions, plus exact equality for outcome-type expectations (for example CONFORMS)
- Per-suite statistics JSON (cases, passed, failed, not applicable, max deviation over tolerance) for `OUTR`
- CI job definition and the time budget check
- Sharding of cases across CI workers with deterministic assignment

**Out:**
- Case content and checking (owned by the suite children and `UNC.ORS.TRACE`)
- Dashboard rendering (owned by `OUTR`)

## Requirements

- **REQ-UNC.ORS.RUN-001** For each case, the runner shall invoke, through the command bus, the registry command that evaluates the case aim, and compare the result with `expected` within `acceptance_tolerance`. That is the command the aim names, unless the suite's own table of evaluating commands names another one for that aim.
- **REQ-UNC.ORS.RUN-007** If a case is evaluated by another command than its aim names, and the answer does not name the algorithm ID and version that the aim's command uses, then the case shall be an error and shall not be compared.
- **REQ-UNC.ORS.RUN-002** When a run completes without `--dry-run`, the system shall journal one `rdl.run_suite@1` event whose record holds suite names and versions, kernel manifest digest, DMT digest and per-case outcomes.
- **REQ-UNC.ORS.RUN-003** The full ORS release shall complete in under 10 minutes on a standard CI runner with up to 4 shards [unverified], and the CI job shall fail when the budget is exceeded.
- **REQ-UNC.ORS.RUN-004** Cases whose DMT row is `unsupported` in the pinned DMT shall be reported `not_applicable` and shall not count as passed.
- **REQ-UNC.ORS.RUN-005** The runner shall emit per-suite statistics as a JSON file generated from the run record, never edited by hand.
- **REQ-UNC.ORS.RUN-006** Shard assignment shall depend only on case ID, so that the merged result is identical for any shard count.

## Acceptance criteria

- **AC-1** Given `fixtures/ors/run/mini/` (8 cases across 3 mini suites using simulated aims), when `rdl.run_suite@1` runs for all installed suites, then the record has 8 outcomes matching `fixtures/ors/run/expected_outcomes.json` and one `rdl.run_suite@1` event is journaled.
- **AC-2** Given a case whose expected outcome is CONFORMS and the evaluation returns INDETERMINATE, then the case fails.
- **AC-3** Given a case whose DMT row is `unsupported`, then it is `not_applicable` and the statistics count it separately.
- **AC-4** (shards) Given AC-1 run with 1 and with 3 shards, then the merged records are identical except for timing fields.
- **AC-5** (budget) Given a synthetic slow aim that makes the run exceed a 2-second test budget, then the CI wrapper exits non-zero with `budget_exceeded`.
- **AC-6** (replay) Given the journal from AC-1, when replayed in exact mode on the same platform class, then the outcome is `IDENTICAL`.
- **AC-7** (evaluating command) Given a suite whose table sends an aim to another command, when the answer names the algorithm and version of the aim's command, then the case is compared; when it names another algorithm or version or none, then the case is the error `another_algorithm`. Given a changed table, then the digest of the suite is another one.
- **AC-H1** Hypothesis: `rdl.run_suite@1` achieves a median wall time under 10 minutes [unverified] for the full ORS v1 release on 4 shards of a standard hosted CI runner (runner image recorded in the run record), measured as the median of 10 consecutive CI runs; falsified if the median exceeds 10 minutes.
- **AC-H2** Hypothesis: the runner adds no false failures, that is 100 % of cases in every released `ors-*` v1 suite pass when their aims are served by a test-only command returning the independent oracle (`fiducial-oracles`, Python and mpmath route)'s values, measured by one full run; falsified if any case fails or errors.
- **AC-H3** Hypothesis: the runner reports every seeded fault that a suite detects, that is for every mutant of a reference script the set of failing cases reported by the runner equals the set found by direct 50-digit comparison, on the mutation sets named by the suite leaves, measured by comparing both sets; falsified if they differ.

## Design

- **Registry command(s):** `rdl.run_suite@1` (W2; `suites: Vec<String>`, all installed ones without it; `shard_index` and `shard_count` together; a dry run is that of the bus; returns the run record).
- **Data structures:** `SuiteRunRecord { suites: Vec<(name, version)>, kernel_manifest_digest, dmt_digest, cases: Vec<CaseOutcome>, stats: Vec<SuiteStats> }`; timing fields excluded from the record digest.
- **Algorithm:** load suites in name order, cases in ID order; shard = hash(case_id) mod count with SHA-256; dispatch each case through the bus as a scratch (R1) evaluation; compare; aggregate; merge shard records sorted by case ID.
- **Errors:** `suite_not_found`, per-case `error` outcomes for command failures.
- **Determinism:** D1 (depends on the evaluated commands' classes; the record digest is stable on a platform class).
- **Performance budget:** full ORS v1 under 10 minutes on 4 CI shards [unverified until measured].
- **Crate:** `fid-ors`, module `run`. The commands are called in `fid-compose`, module `suites`. The CI wrapper is `ors-ci` there.

### Pinned at build

- **Record `ors-run/v1`:** `{cases, kernel_manifest_digest, kernel_note, passed, schema, shard, stats, suites}`. Each suite has its handle, its digest, that of its decision table and that of the list of all its case IDs. Each case has the command that was called, its verdict, a detail for an error, and the largest `(|d| + U_d) / tolerance`. It holds no time. `kernel_note` is there only without a manifest digest, and says in words that no released version was tested (D-108); a record with neither is refused. `passed` needs at least one case that passed and none that failed or gave an error.
- **Reading and merging a record:** a record that no run can give is refused, for example one with a case in the wrong shard, a pass above its tolerance, or a case that is not applicable and was called. Merged shards have to have all cases of every suite. This finds losses and mistakes. A record is not signed, so it is no protection from somebody who makes one up.
- **Command and aim:** the aim of the data set has to be the ID of the command in the input, or that ID and more parts (`align.run_321.exact` for `align.run_321@1`). Otherwise the case is the error `command_is_not_the_aim`.
- **Evaluating commands (D-106, not built yet):** a suite can have a table with rows `{aim, command, algorithm}`: the aim's command, the command that evaluates it, and the algorithm ID with its version that has to be in the answer. It is a file of the suite, so it is covered by the suite's digest and frozen with it. The runner has no table of its own. Each aim is written out, without patterns, so nobody sends a case elsewhere by adding a command with a similar name. The record names the command that was called and the aim. For `ors-aln` every `align.run_*` with an input document goes to `align.evaluate_input@1`.
- **Uncertainty of the reference:** its output has to be of the kind of the number (length, angle, dimensionless), else `case_not_comparable`.
- **Statistics `ors-stats/v1`:** `{kernel_manifest_digest, kernel_note, passed, record_digest, schema, suites}`, written by `ors-ci --stats`.
- **Verdicts:** `passed`, `failed`, `not_applicable` (row `unsupported`), `error`. There is an error where there is no result to compare. A command that is missing or cannot be called is an error, so that a suite that nothing evaluates does not look good.
- **Input `ors-call/v1`:** `{command, params, read, schema}`. `read` is `{"outcome": [path]}` or `{"values": {name: {path, unit}}}`. The command is in the input, because the aim of a data set has no version.
- **Which commands are called:** those of class R0 and R1 that run without a project, on a bus of their own. So a case can change nothing. A command of another class is the error `not_a_read`, and a read that needs a project `needs_a_project`.
- **Outcomes:** `expected` can be `{"outcome": "CONFORMS"}`, without a tolerance (`UNC.ORS.TRACE`).
- **Suites with findings are not run** (`suite_not_in_order`).
- **Shard:** the first eight bytes of the SHA-256 of the case ID, as a big-endian number, modulo the count.
- **Budget:** looked at before each case and at the end. A command that hangs is for the CI job to stop.

## Test fixtures

`fixtures/ors/run/mini/`: 3 tiny suites of synthetic cases whose aims are served by test-only registry commands, plus expected outcomes (CC-BY-4.0).

## Build prompt

> In crate `fid-ors`, implement `rdl.run_suite@1` (W2; CLI `fid rdl run-suite`; MCP `rdl_run_suite`; journal `rdl.run_suite@1` plus record digest; `--json`, `--dry-run`).
> Load suites by name order and cases by ID order; optional sharding where shard = SHA-256(case_id) mod count; for each case, invoke the registry command named by its aim through the command bus as a scratch evaluation (never call crates directly); compare numeric results with the `fid-rdl` AST comparison functions within `acceptance_tolerance` and outcome-type expectations by exact equality; DMT rows marked `unsupported` in the pinned DMT -> `not_applicable` (not passed). Record suite names and versions, kernel manifest digest, DMT digest, per-case outcomes and per-suite stats; exclude timing from the digest. Emit stats JSON for the dashboard from the record. Provide a CI wrapper that fails with `budget_exceeded` past the configured budget (10 minutes default).
> Tests with `fixtures/ors/run/mini/`: outcomes match; CONFORMS vs INDETERMINATE fails; unsupported row is not_applicable; 1 vs 3 shards merge identically; budget wrapper; exact replay IDENTICAL. No panics, no `unwrap`.

## Open questions

- **No published suite can be run yet.** The alignment commands (`UNC.ORS.ALN`) work on features of a project, so their cases give `input_not_supported`. `align.evaluate_input@1` (D-106, `ALN.QA.EVAL`) will evaluate their input documents without a project; REQ-001 and REQ-007 allow for it, and the runner is changed once that command exists. The GD&T commands need something of the kind too. The leaf is not marked as built for this reason.
- **AC-H1 is not measured:** there is no released suite, and the CI job is not defined. `ors-ci run` and `ors-ci merge` are what it would call.
- **AC-H2 and AC-H3 hold for `ors-aln@0.1.0`** (2026-12-22): with the values of the independent solver all 19 cases pass, and for each of 24 faults the runner reports the cases that a comparison with 130 digits finds. The answers were given to the runner directly and not through a command.

- **The kernel in a CI record:** `ors-ci` does not find the release manifest by itself. The CI job has to give `--kernel-manifest-digest`. Without it the record names no kernel and `ors-ci` says so. `ors-ci merge` refuses shards without one, because they could be of different builds, unless `--one-build` says that they are not.
- **In the browser** the command is declared as available, but the host there has no user account, which the inner bus needs, so it ends with an error [unverified: only read, not run].
- Whether nightly runs on all platforms (not only per merge) are also required is for CI owners in ECO.

## Children

_Leaf: none._
