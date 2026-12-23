---
id: TRUST.VERIFY.CLI
title: fid-verify binary and verify-package command
level: 3
parent: TRUST.VERIFY
kind: feature
status: leaf
phase: P0
size: M
owners: []
claimed_by:
satisfies: [REQ-TRUST.VERIFY-001, REQ-TRUST.VERIFY-002, REQ-TRUST.VERIFY-003, REQ-TRUST.VERIFY-007]
covers: []
depends_on: [TRUST.VERIFY.REPORT, TRUST.PKG.READER]
side_effect: R1
determinism: D0
cli: [fid verify package, fid-verify]
mcp: [verify_package]
journal: [verify.package@1]
updated: 2026-12-14
built_in: [fid-verify]
built_pr: 835
---

# TRUST.VERIFY.CLI: fid-verify binary and verify-package command

## Purpose

The `fid-verify` executable and the `verify.package@1` registry command it shares with `fid verify package`. It parses arguments, opens the package, runs the composed checks, prints the human summary or JSON report, and exits with the code from `TRUST.VERIFY.REPORT`. It has no licence check, no account and no network code path.

## Scope

**In:**
- `fid-verify <package> [--trust-root F] [--revoked F] [--keys F] [--as-of T] [--replay] [--fail-fast] [--json]`
- `verify.package@1` registry entry for the main `fid` CLI, generated from the same manifest
- Offline guarantee test and fuzz target on the whole pipeline
- `--version` printing tool version, report version and supported package format versions

**Out:**
- Report composition (`TRUST.VERIFY.REPORT`)
- The replay itself, with the options that only it needs: `--rep1 F`, `--memory-limit N`, `--time-budget D` (`TRUST.REPLAY.RUN`)
- The subcommand `fid-verify mcp` (`TRUST.VERIFY.MCP`)
- MCP server (`TRUST.VERIFY.MCP`)
- Browser build (`TRUST.VERIFY.WEB`)
- Release packaging and installers (`ECO`)

## Requirements

- **REQ-TRUST.VERIFY.CLI-001** `fid-verify` shall contain no licence, account, activation or telemetry code path, checked by a CI test that the binary has no network-capable dependency in its dependency tree.
- **REQ-TRUST.VERIFY.CLI-002** When run on a golden package in a sandbox with no network interface, `fid-verify` shall produce the same report as with networking enabled.
- **REQ-TRUST.VERIFY.CLI-003** When `--replay` is given and the package has a points tier, the command shall run the replay section, which is `not_available` until `TRUST.REPLAY.RUN` is built; without `--replay` it shall report replay `not_requested`.
- **REQ-TRUST.VERIFY.CLI-004** If the package is malformed, truncated or over limits, then `fid-verify` shall exit 64 with a typed error, or with a report that names the damaged files if the package can be read otherwise.
- **REQ-TRUST.VERIFY.CLI-005** `verify.package@1` in the main CLI shall produce a report byte-identical to `fid-verify --json` for the same inputs.
- **REQ-TRUST.VERIFY.CLI-006** `fid-verify` shall accept file paths on its own command line (a human or script invoking the standalone tool) and shall open them read-only.
- **REQ-TRUST.VERIFY.CLI-007** A fuzz target over the full command shall show in CI that no input makes it panic or hang.
- **REQ-TRUST.VERIFY.CLI-008** If an argument is wrong, or names a file that cannot be opened, or a trust file that cannot be read, then `fid-verify` shall exit 65 without writing to standard output.
- **REQ-TRUST.VERIFY.CLI-009** The command shall open the package once and compare every file that a check reads with the digest in the one manifest it parsed, so that all sections speak of the same contents.
- **REQ-TRUST.VERIFY.CLI-010** If writing the report to standard output fails, then `fid-verify` shall exit 70.
- **REQ-TRUST.VERIFY.CLI-011** `fid-verify` shall exit 0 without checking a package only when `--help` is the one argument, or `--version` is, alone or with `--json`.

## Acceptance criteria

- **AC-1** Given `fixtures/pkg/golden/two-signatures.zip` and `fixtures/troot/roots/both.json`, when `fid-verify two-signatures.zip --trust-root both.json --json` runs, then exit code 0, the report verdict is `PASS`, and its sections equal the results of `verify.inspect_package@1`, `verify.check_signature@1` and `verify.check_chain@1`; with `--replay`, exit code 8 and replay `not_available`.
- **AC-2** Given AC-1 in a CI container started with `--network none`, then the report is byte-identical to AC-1.
- **AC-3** (error path) Given every file in `fixtures/pkg/malformed/`, then exit 64, with the expected error code and reason on stderr, or with a report equal to the expected inventory where only the contents of a file are wrong.
- **AC-4** Given AC-1 inputs to `fid verify package --json`, then the report equals AC-1's.
- **AC-5** (fuzz) Given the whole-pipeline fuzz target run 10 minutes in CI, on changed packages and on packages built again with one changed file, then no crash or hang, and no package passes whose statement is not the signed one.
- **AC-6** Given `cargo tree` for `fid-verify`, then it holds no crate beyond the list in `crates/fid-verify/tests/offline.rs`, and no source of the listed crates of this repository uses the network or the clock.
- **AC-7** (error path) Given every case of `fixtures/troot/cases.json`, then the signatures section equals the expected report, and the exit code is 0 for none (their records are stubs).
- **AC-8** (error path) Given wrong arguments, or a name with a line feed, a terminal code or a bidi mark, then exit 65, an empty standard output, and only printable ASCII on standard error, also with `--json`.
- **AC-9** (error path) Given a package whose reads begin to fail after any number of them, then exit 65 before it is open and 70 after that, never a verdict; given a standard output that nobody reads, then exit 70.

## Design

- **Registry command(s):** `verify.package@1`, R1; params `package`, `trust_root?`, `revoked?`, `keys?`, `as_of?`, `replay?: bool`, `fail_fast?: bool`; result `VerificationReport`. Activity Log only when run inside `fid`; the standalone binary writes no journal.
- **Algorithm:** parse args → open package read-only via `fid-pkg::reader` → signatures → chain → replay (if requested) → report → print → exit.
- **Output:** the report on standard output; an error on standard error, as `{"error": {code, reason, message}}` with `--json`. Text for people (summary and errors) is printable ASCII; the JSON report is UTF-8 for programs and holds names as they are in the package. A caller that closes standard output itself gets the exit code of the verdict: the operating system interface gives no error then. A script that passes on a file name it did not choose puts `--` before it, or a file named `--help` would give exit code 0.
- **Damaged packages:** a check that needs a damaged file fails as a whole. There is a report all the same: the inventory, with the other sections `skipped`.
- **Errors:** exit codes from `TRUST.VERIFY.REPORT`: 65 for `params.invalid`, for a named file that cannot be opened (or is a folder) and for a trust file that cannot be read, 70 when reading the opened package fails, 64 for every fault of the contents, also of a trust file.
- **Determinism:** D0.
- **Performance budget:** a 100 MB results-and-features package fully verified (no replay) in under 3 s. Measured at build: 0.3 s for 105 MB with a release build on a desktop PC, hashing the package once per run.
- **Crate:** `fid-verify` (binary `fid-verify`; library shared with `fid` CLI registration).

## Test fixtures

- Golden and malformed packages (`TRUST.PKG.FIXTURE`), trust roots and signed packages (`TRUST.SIGN.TROOT`). None of its own.

## Build prompt

> Build the `fid-verify` binary in crate `fid-verify` and register `verify.package@1` (R1; CLI `fid verify package`; MCP `verify_package`). Arguments: `<package> [--trust-root F] [--revoked F] [--keys F] [--as-of T] [--replay] [--fail-fast] [--json]`, plus `--version`. Open inputs read-only; run signatures (`fid-sign-core::troot`), chain (`fid-chain::links`), replay when `--replay` (as `verify.replay@1` does with its defaults), compose with `report`, print summary or JSON, exit with the report's code (64 malformed, 65 usage, 70 internal). No licence, account, activation, telemetry or network code; list every crate of the program in a test, and run it in CI with the network cut. Add a whole-pipeline fuzz target. Tests: the nine acceptance criteria. Constraints: CONSTITUTION C7, C8, §8 (never panic), D0; must not depend on GUI, GPU, device or project-store crates.

## Open questions

- Resolved at build: `--replay` is there and answers `not_available` (D-025), as `TRUST.REPLAY.RUN` waits for a reference kernel. The options that only change a replay come with it: an option that does nothing would look like a promise.
- Resolved at build: the list of crates is complete instead of a deny-list, so a new dependency of the verifier is always a decision.
- The main program has no `fid verify` group yet; `fid_verify::cli::run` is what it will call, and the tests compare both names.
- Maintainer waiver (AGENTS rule 1): the requirement changes above were found while building and are in the same PR as the code, so that the reviewer sees both.
- A P0 chain-only verifier is proposed in the phase decision referenced from `TRUST.VERIFY`.

## Children

_Leaf: none._
