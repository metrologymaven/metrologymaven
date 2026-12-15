---
id: TRUST.VERIFY.REPORT
title: Verification report schema, verdict and exit codes
level: 3
parent: TRUST.VERIFY
kind: task
status: leaf
phase: P1a
size: M
owners: []
claimed_by:
satisfies: [REQ-TRUST.VERIFY-003, REQ-TRUST.VERIFY-004, REQ-TRUST.VERIFY-005]
covers: []
depends_on: [TRUST.SIGN.TROOT, TRUST.CHAIN.LINKS, TRUST.REPLAY.RUN]
side_effect: R1
determinism: D0
cli: []
mcp: []
journal: []
updated: 2026-12-14
built_in: [fid-verify]
built_pr: 830
---

# TRUST.VERIFY.REPORT: Verification report schema, verdict and exit codes

## Purpose

Composes the signature, chain and replay sections into one verification report, computes the overall verdict, maps it to documented exit codes, and renders a short human summary. The report schema is a published, versioned contract that third parties parse, so it is defined once here and reused by the CLI, the MCP server and the browser build.

## Scope

**In:**
- Report JSON schema (versioned, JSON Schema 2020-12)
- Sections: package inventory, signatures, chain, replay (or `not_requested`), known limitations
- Overall verdict `PASS | FAIL | ERROR` and the exit-code mapping
- Fail-fast versus full-report modes
- Plain-text human summary (stable wording, no colour codes when not a TTY)

**Out:**
- The checks themselves (`TRUST.SIGN.TROOT`, `TRUST.CHAIN.LINKS`, `TRUST.REPLAY.RUN`)
- Argument parsing and process exit (`TRUST.VERIFY.CLI`)

## Requirements

- **REQ-TRUST.VERIFY.REPORT-001** The report shall contain separate `signatures`, `chain` and `replay` sections, with `replay.status` equal to `not_requested`, `not_applicable` (no points in the package), `not_available` (requested, but this verifier cannot replay) or `skipped` when replay did not run, and `report_version` as a semantic version.
- **REQ-TRUST.VERIFY.REPORT-002** The verdict shall be `PASS` only when every member of the package is intact, there is at least one signature, every signature of the package and of its checkpoints is `VALID_TRUSTED`, the chain is `VALID`, every checkpoint is `MATCH`, every record is `LINKED`, and replay is `IDENTICAL`, `EQUIVALENT`, `not_requested` or `not_applicable`.
- **REQ-TRUST.VERIFY.REPORT-003** The exit code shall be 0 for `PASS`; for `FAIL` it shall be the bitwise OR of 1 (signatures), 2 (chain or linkage), 4 (replay `DIVERGENT`) and 8 (replay requested but `NOT_REPLAYABLE` or `not_available`); 64 for malformed input, 65 for usage errors and 70 for internal errors.
- **REQ-TRUST.VERIFY.REPORT-004** The JSON report shall validate against the published schema for its `report_version`, enforced by a CI test over every report produced in the test suite.
- **REQ-TRUST.VERIFY.REPORT-005** In fail-fast mode, the composer shall stop after the first failing section and mark later sections `skipped`; in full mode (default), it shall run every section.
- **REQ-TRUST.VERIFY.REPORT-006** The report shall list known limitations that apply, including "signing time is signer-asserted" and "unsigned package" when relevant.
- **REQ-TRUST.VERIFY.REPORT-007** If a member of the package is not intact, then the verdict shall be `ERROR` with exit code 64, or 70 when the member could not be read.
- **REQ-TRUST.VERIFY.REPORT-008** The human summary shall consist of printable ASCII and line feeds, with every other character of a text taken from the package escaped.

## Acceptance criteria

- **AC-1** Given the section results of the combination `all-pass`, when composed, then verdict `PASS`, exit code 0, and the JSON validates against `schema/verify-report-1.json`.
- **AC-2** Given every combination in `fixtures/verify/report/combos.tsv`, then verdict, exit code, checks that ran, report bytes and summary equal those of the independent reference (e.g. signature and replay divergent gives 5).
- **AC-3** Given the combination `unsigned` (no signatures, chain valid), then verdict `FAIL`, exit code 1 and the limitation "unsigned package" is listed.
- **AC-4** Given fail-fast mode and a signature failure, then chain and replay are `skipped`.
- **AC-5** Given the human summary for AC-1 in a non-TTY, then it equals `fixtures/verify/report/all-pass.txt` byte for byte.
- **AC-6** (error path) Given a package with a changed member and otherwise good sections, then verdict `ERROR` and exit code 64.
- **AC-7** Given names that hold a line feed and `PASS (exit code 0)`, a terminal code and a bidi mark, then the summary has no line starting with `PASS` and only printable ASCII.

## Design

- **Registry command(s):** none (used by `verify.package@1` in `TRUST.VERIFY.CLI`).
- **Data structures:** `VerificationReport { report_version, tool: { name, version }, package: PackageInventory, signatures: { status, report? }, chain: { status, report? }, replay: { status, kernel?, rep1_version?, rep1_digest?, rep1_production?, results? }, verdict, exit_code, limitations: Vec<String> }`. `signatures.report` and `chain.report` are the results of `verify.check_signature@1` and `verify.check_chain@1`, unchanged.
- **API:** `compose(package: PackageInventory, options: { mode, replay }, checks: &mut impl Checks) -> Result<VerificationReport, Checks::Error>`. `Checks` has one method per section; the composer calls them in order, each at most once. It decides itself what is skipped or not applicable, so no caller can hand in a skipped section and get `PASS`.
- **Algorithm:** inventory, signatures, chain, replay; verdict and exit code by the fixed rules above. The links and the replay results themselves count, not the summaries their producers give beside them. The worst replay outcome gives the one replay status (`DIVERGENT` over `NOT_REPLAYABLE`), so bits 4 and 8 never occur together.
- **Schema:** generated from the Rust types; `schema/verify-report-1.json` is compared with it by a test.
- **Errors:** none of its own; the first error of a check ends the run without a report, and the CLI maps it to 64 or 70.
- **Determinism:** D0 (report contains no timestamps; the CLI may add `checked_at` outside the hashed body).
- **Performance budget:** trivial.
- **Crate:** `fid-verify` (library module `report`).

## Test fixtures

- `fixtures/verify/report/*`, written by `make_fixtures.py`, an independent reference that validates every report it makes against the published schema: `sections.json` (synthetic section results), `combos.tsv` (1,626 combinations with the SHA-256 of report and summary), and five combinations as files to read (`all-pass`, `all-fail`, `unsigned`, `fail-fast`, `damaged`).

## Build prompt

> In the `fid-verify` crate's library, add module `report`. Compose section results (signatures from `fid-sign-core::troot`, chain from `fid-chain::links`, replay from `fid-vreplay::run`) into a `VerificationReport` with `report_version` 1.0.0, publish `schema/verify-report-1.json`, compute verdict (`PASS` only if every member is intact; at least one signature and all `VALID_TRUSTED`, also on checkpoints; chain `VALID`, checkpoints `MATCH`, records `LINKED`; replay `IDENTICAL`, `EQUIVALENT`, `not_requested` or `not_applicable`) and exit code (0 pass; OR of 1 signatures, 2 chain/linkage, 4 replay divergent, 8 replay not replayable or not available; 64 malformed input, 65 usage, 70 internal). Support fail-fast (later sections `skipped`) and full mode; list applicable limitations. Render a stable plain-text summary that escapes text from the package. Tests: the seven acceptance criteria, plus schema validation of every report produced in tests. Constraints: CONSTITUTION C8 (free verifier), §8, D0.

## Open questions

- `TRUST.SIGN.TROOT` adds the per-signature status `UNKNOWN_KEY` (no listed key can check the signature); it is blocking like `INVALID` and never yields `PASS` (maintainer decision on #408; maintainer waiver: cross-leaf edit from the TROOT build).
- Resolved at build: a `VALID_UNTRUSTED` signature beside a trusted one gives `FAIL`. REQ-002 allowed it, REQ-TRUST.VERIFY-004 of the parent does not; the parent wins. A user who accepts a countersignature adds its key to the trust root.
- Whether an unsigned package with a valid chain should be `PASS` with a warning for Lean users; proposed no (exit 1), revisit with `TRUST.PROFILE`.
- Resolved at build (D-025): replay has the status `not_available` for a verifier without `TRUST.REPLAY.RUN`, which is not built yet. It gives exit bit 8, as somebody asked for a replay and did not get one. Signatures need no such status: the check is built.

## Children

_Leaf: none._
