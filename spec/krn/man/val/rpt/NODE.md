---
id: KRN.MAN.VAL.RPT
title: Per-release validation report and spec-card evidence
level: 4
parent: KRN.MAN.VAL
kind: task
status: leaf
built_in: [fid-val]
built_pr: 899
phase: P0
size: M
owners: []
claimed_by:
satisfies: [REQ-KRN.MAN.VAL-003, REQ-KRN.MAN.VAL-004]
covers: []
depends_on: [KRN.MAN.VAL.RUN, KRN.MAN.KCI]
uses_artifacts: [KRN.MAN.CARD, UNC.RDL.FREEZE]
side_effect: R1
determinism: D0
cli: []
mcp: []
journal: []
updated: 2026-12-15
---

# KRN.MAN.VAL.RPT: Per-release validation report and spec-card evidence

## Purpose

Turns the harness results into the published evidence: a canonical JSON report per release with its digest, a generated human-readable page, and the validation evidence of each algorithm's spec card, as a file beside the card. The report is regenerated in CI, and a committed copy that differs from the regenerated one fails the build, so nobody can hand-edit pass status.

## Scope

**In:** `ValidationReport { kernel_semver, rdl_release, rdl_suite_digest, artifact_sha256, criteria_versions, per_algorithm: [{ id, status, per_set: [{ set, version, status, passed, failed, not_run, worst_deviation }] }] }` in canonical JSON with SHA-256; a generated Markdown page from it; the regeneration check; evidence entries `{ release, set, version, status, passed, failed, not_run, report_digest }` merged into card evidence files (`cards/evidence/<algorithm>.toml`, generated, never hand-edited); a redaction switch that omits reference values when redistribution terms forbid them.
**Out:** running cases (`KRN.MAN.VAL.RUN`); card schema and registry (`KRN.MAN.CARD`); publishing on the website or in bundles (`OUTR`, `ECO`).

## Requirements

- **REQ-KRN.MAN.VAL.RPT-001** The report shall be generated from `RunResults` as canonical JSON with a SHA-256 digest, and generating it twice from the same inputs shall give identical bytes.
- **REQ-KRN.MAN.VAL.RPT-002** If a committed report or evidence file differs from the regenerated one, then CI shall fail and name the file.
- **REQ-KRN.MAN.VAL.RPT-003** For every algorithm with a spec card and at least one run case, the tool shall write an evidence entry with release, reference set, set version, pass and fail counts and the report digest; algorithms with a card but no case shall get an explicit `no_reference_cases` entry.
- **REQ-KRN.MAN.VAL.RPT-004** When the redaction switch is on, the report and page shall contain pass status and counts but no reference values or deviations.

## Acceptance criteria

- **AC-1** Given the `RunResults` of `fixtures/man/val-toy-v1`, when the report is generated twice, then both outputs and digests equal the expected files.
- **AC-2** Given a committed report with one count edited by hand, then the CI check fails naming the report.
- **AC-3** Given a toy card set with one algorithm lacking cases, then its evidence file contains `no_reference_cases`.
- **AC-4** Given redaction on, then the report contains no numeric deviation fields.
- **AC-H1** Hypothesis: the per-release validation report is reproducible by a third party: regenerating it on clean Windows, Linux and macOS runners from the public parts of the frozen RDL release named in the kernel manifest (`rdl-release-<semver>`, identified by its `rdl_suite_digest`), the published WASM reference artifact and the published criteria files gives a SHA-256 digest equal to the published report digest in 100% of attempts, measured by comparing digests; falsified if any regeneration differs.
- **AC-H2** Hypothesis: the evidence is complete: for the frozen release, 100% of algorithms with a spec card carry either an evidence entry naming the reference set, set version and pass counts, or an explicit `no_reference_cases` entry, measured by joining the card registry with the generated evidence files; falsified if any card has neither.
- **AC-H3** Hypothesis: the redacted report leaks no reference data: with redaction on, a search of the report and page for every reference output decimal string of the TraCIM-sourced and other non-redistributable cases in the frozen release finds 0 matches, measured by exact string search; falsified if any match is found.

## Design

- **Registry command(s):** none; CI tool. `fid-val report` runs the cases and writes the files of a release below `--out`; `--check` compares them and writes nothing. It takes the harness options of `fid-val run`, so the report cannot come from results that were edited. `--artifact-file` names the kernel artifact whose digest the report has; it must be the program that runs or one of its arguments, and have the same digest after the run. `--artifact` must be the path of a file and is not looked up on PATH.
- **What the artifact digest says:** that the command of the run named this file. It does not prove that the file answered the calls: a program can ignore its arguments. The job that makes a release has to start the runner it has built itself. The report does not name that runner, since its digest is another on every system and nobody else could make the same report again (AC-H1).
- **Files of a release:** `validation-report.json` (canonical JSON, schema `val-report/v1`), `validation-report.md`, and `cards/evidence/<algorithm>.toml` for every spec card.
- **Report:** per algorithm one row for each set, version and primitive, with the counts, the reasons of cases that were not run, and the largest deviation per parameter (binary64 bits). Counts are decimal strings. Every card has an entry, also without a case. Cases without a mapping are in `unmapped`. `criteria_versions` has the digest of the limits beside their version, because the version alone does not change when somebody edits a limit.
- **Status:** `passed` only if every case passed, else `failed`, for each row and for each algorithm; `no_reference_cases` for a card without a case. A case that the kernel refused counts as `not_run` and makes the status `failed`: whether a refusal is right is for a person to decide, see AC-H3 of `KRN.MAN.VAL.RUN`. Rows in `unmapped` are `not_run`. The evidence files have the same status, and the page starts with the totals.
- **Writing:** every file is first written beside its place and then renamed. A link, a folder in the place of a file, or a file that is not a part of the release (anything else in `cards/evidence`, or a name like that of the report) is refused and not deleted.
- **Redaction (REQ-004)** is on for every set until the caller names it with `--publish <set>@<version>`. So a new set, or a new version with other terms, is not published by accident. A withheld set has `worst_deviation: null`. A name that no case has is refused, and so is an `@` in the name or version of a set.
- **Not in the kernel manifest:** the artifact has the digest of the manifest core compiled in (`KRN.MAN.MANI.GEN`), and the report has the digest of the artifact. So the core cannot have the digest of the report, and the rest of the manifest has no field for it. The core's `reference_results_digest` is that of the reference results in the RDL release. Nor can the evidence be in the card files, whose digests are in the core. The report names the artifact instead, the evidence names the report, and the manifest lists the artifact.
- **Exit codes:** 0 made or equal, 1 different or failed, 2 wrong call. Cases that fail are in the report and do not change the code; `fid-val run` exits with 1 for them.
- **Algorithm:** deterministic transform of `RunResults`; canonical JSON and SHA-256 through `KRN.MAN.KCI`; Markdown page from a fixed template with no timestamps.
- **Errors:** `RegenerationMismatch{paths}` (every file that differs, is missing, or is left over), `CardMissing{algorithm}`, `ReportInvalid`, `Io`. Names of sets, primitives, parameters and reasons may have letters, digits and `._+@{}-` only, as they go into TOML, Markdown and file names.
- **Determinism:** D0.
- **Performance budget:** < 5 s for 500 algorithms [unverified until measured].
- **Crate:** `fid-val` (module `rpt`; CI tool, file I/O allowed).

## Test fixtures

`fixtures/man/val-toy-v1` results plus toy cards and expected report, page and evidence files, CC-BY-4.0. `make_fixtures.py` writes the expected files from `expected_results.json` without the crate, once with the set published (`report/`) and once not (`report-withheld/`).

## Build prompt

> In the CI tool crate `fid-val` (outside the kernel graph; file I/O allowed; no `unsafe`), add module `rpt`: build `ValidationReport` from `RunResults` as canonical JSON with SHA-256 (via `fid-kci`), render a timestamp-free Markdown page from a fixed template, write generated evidence files `cards/evidence/<algorithm>.toml` (release, set, version, counts, report digest; `no_reference_cases` where a card has no case), support a redaction switch that drops reference values and deviations, and add a CI check that fails with `RegenerationMismatch{path}` when committed report or evidence files differ from regenerated ones. Tests: double generation identity on `fixtures/man/val-toy-v1`, hand-edited report detection, `no_reference_cases` entry, redaction schema check. Deny `unwrap`/`expect`/`panic`. Acceptance: AC-1..AC-4 of spec node KRN.MAN.VAL.RPT.

## Open questions

- TraCIM test-result redistribution terms are unverified; redaction is on by default, for these sets and all others, until they are checked.
- No release of the kernel or of the reference data exists yet, so no report is committed and no CI step runs `--check` on one. The release workflow has to run it with the sealed WASM module. Until then CI runs the toy release.
- The harness (`KRN.MAN.VAL.RUN`) still sends calls in a form of its own (`points`, named parameters) and not in the call format of the kernel (`KRN.MAN.KCI`) with the encodings of the registered algorithms. It must do that before the kernel itself can be validated.
- The version of the kernel is an argument. Once a release has a manifest, the report should read version and artifact digest from it and name the digest of the manifest, which `QUAL.EVID.ASSEMBLE` compares. Until then a wrong version is not noticed.
- AC-H1 to AC-H3 need a frozen RDL release.
- The parent's REQ-KRN.MAN.VAL-004 says that evidence goes into the card. It is in a file beside the card, because the digest of the card is in the manifest. The requirement should say so when that page is next revised.
- Maintainer waiver 2026-12-15 (AGENTS rule 1): this page and two lines of its parent `KRN.MAN.VAL` (what becomes of the report's digest) changed in the PR with the code, because they record what the code does.

## Children

_Leaf: none._
