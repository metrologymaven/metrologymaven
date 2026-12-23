---
id: TRUST.VERIFY.MCP
title: fid-verify local stdio MCP server
level: 3
parent: TRUST.VERIFY
kind: feature
status: leaf
built_in: [fid-verify]
phase: P1a
size: M
owners: []
claimed_by:
satisfies: [REQ-TRUST.VERIFY-006]
covers: []
depends_on: [TRUST.VERIFY.CLI]
uses_artifacts: [AUTO.MCP.PROJ, AUTO.MCP.TAINT, AUTO.MCP.SESS]
side_effect: R1
determinism: D0
cli: [fid-verify mcp]
mcp: [verify_package, verify_check_signature, verify_check_chain, verify_replay, verify_inspect_package, verify_list_files]
journal: [verify.package@1]
updated: 2026-11-17
---

# TRUST.VERIFY.MCP: fid-verify local stdio MCP server

## Purpose

Lets an agent verify a Result Package without the full app: `fid-verify mcp --root <dir>...` starts a local stdio MCP server exposing only the read and compute verification tools. Packages are addressed by handles inside the roots the user passed on the command line; the agent cannot pass paths or widen the roots. Tool definitions are generated from the same registry entries as the CLI.

## Scope

**In:**
- stdio transport, server start-up with `--root` arguments
- Tool list: `verify_package`, `verify_check_signature`, `verify_check_chain`, `verify_replay`, `verify_inspect_package`
- Handle resolution: `root_id` plus relative path, normalised and confined to the root
- A listing tool for files in the roots (R0) generated from a `verify.list_files@1` entry
- Package content returned to the agent typed as untrusted data (C6)

**Out:**
- The checks and report (`TRUST.VERIFY.CLI`, `TRUST.VERIFY.REPORT`)
- The generic MCP generator and transport library (`AUTO.MCP`)
- The main `fid mcp` server (`AUTO.MCP`)

## Requirements

- **REQ-TRUST.VERIFY.MCP-001** The server shall expose only tools whose registry class is R0 or R1, and a CI test shall fail if any other class appears in its tool list.
- **REQ-TRUST.VERIFY.MCP-002** The server shall resolve every package argument as a handle within a root given on its command line, and shall reject absolute paths, `..` segments, symlinks leaving the root and unknown root IDs with `verify.bad_handle`.
- **REQ-TRUST.VERIFY.MCP-003** The server shall offer no tool that adds, removes or changes roots.
- **REQ-TRUST.VERIFY.MCP-004** Every string taken from package content and returned in a tool result shall be marked as untrusted content per the AUTO.MCP convention.
- **REQ-TRUST.VERIFY.MCP-005** For the same inputs, each tool's structured result shall equal the corresponding CLI `--json` output.
- **REQ-TRUST.VERIFY.MCP-006** The server shall make no network connection, and a CI test shall run it with networking disabled.
- **REQ-TRUST.VERIFY.MCP-007** The trust root, the revocations and the keyring shall come only from the command line of the server, read once at the start; if a client names one, then the server shall refuse the call with `params.invalid`, and without a trust root it shall trust no signature.
- **REQ-TRUST.VERIFY.MCP-008** Each result shall name in fixed words, beside it and in the first lines of the text, every check that the tool did not make and every trust file or time that was not given.
- **REQ-TRUST.VERIFY.MCP-009** If a trust file is not given by its whole path, or if it, a link on the way to it or the program itself lies in a folder given with `--root`, then the server shall not start.
- **REQ-TRUST.VERIFY.MCP-010** If a package unpacks to more than 256 MiB, or its report is longer than 1 MiB, then the server shall refuse it with `verify.package_too_large` or `verify.answer_too_large`.

## Acceptance criteria

- **AC-1** Given `fid-verify mcp --root fixtures/pkg/golden` and an MCP test client, when `tools/list` is called, then exactly the five verification tools plus `verify_list_files` are listed.
- **AC-2** Given `verify_package` with handle `root:0/points.zip` and replay enabled, then the result equals `fid-verify points.zip --replay --json` from `TRUST.VERIFY.CLI` AC-1.
- **AC-3** (error path) Given handles with `../x`, `/etc/passwd`, `C:\\x` and root 7, then each fails with `verify.bad_handle` and no file outside the root is opened (checked by an open-file audit in the test harness).
- **AC-4** (error path) Given a package whose ResultRecord characteristic name contains an instruction-like string, then the returned string is wrapped as untrusted content.
- **AC-5** Given the server run in a network-less container, then AC-2 passes.
- **AC-6** (error path) Given a folder with a signed package and a file that trusts its signer, then no call of a client gives `PASS`, and with that file as `--trust-root` the same call does.

## Design

- **Registry command(s):** reuses `verify.*@1` entries; adds `verify.list_files@1` (R0, lists files in roots). MCP names generated per CONSTITUTION §3. The standalone server writes no journal; when the same tools run inside `fid mcp` they go to the Activity Log.
- **Data structures:** `Roots(Vec<PathBuf>)` with all links resolved; a handle is the text `root:<number>/<path>`, with the number of the folder in the order of the arguments.
- **Algorithm:** canonicalise roots at start-up; resolve handle by joining and canonicalising, then prefix-check against the root; open read-only.
- **Errors:** `verify.bad_handle`, plus each tool's errors.
- **Determinism:** D0 for results.
- **Performance budget:** tool call overhead under 20 ms beyond the check itself [unverified until measured].
- **Crate:** `fid-verify` (module `mcp`). It implements a minimal stdio MCP server itself and follows the published `AUTO.MCP` conventions (tool naming and projection from `AUTO.MCP.PROJ`, untrusted-content marking from `AUTO.MCP.TAINT`, stdio framing from `AUTO.MCP.SESS`) as artifacts, not as a crate dependency: `AUTO` is layer L3, and `TRUST.VERIFY.REPRO`'s crate allowlist excludes it.

## Test fixtures

- Golden packages and a scripted MCP test client (JSON-RPC transcripts in `fixtures/verify/mcp/`).

## Build prompt

> In crate `fid-verify`, add module `mcp` and the `fid-verify mcp --root <dir>...` subcommand: a minimal local stdio MCP server (implemented in this crate, following the published AUTO.MCP naming, projection, untrusted-marking and stdio conventions; do not link any AUTO or CORE crate) with tools generated from the registry entries `verify.package@1`, `verify.check_signature@1`, `verify.check_chain@1`, `verify.replay@1`, `verify.inspect_package@1` and a new `verify.list_files@1` (R0). Only R0/R1 tools may be listed (CI check). Package arguments are handles `{root, path}` confined to the command-line roots (reject absolute, `..`, escaping symlinks, unknown roots with `verify.bad_handle`); no tool changes roots; strings from package content are marked untrusted. Results must equal the CLI JSON. No network. Tests: the five acceptance criteria with transcripts in `fixtures/verify/mcp/`. Constraints: CONSTITUTION §3 (handles only for agents), C6, C7, C8, §8.

## Open questions

- Resolved at build: a handle is `root:<number>/<path>` in one text, the form of AUTO.SURF, whose folders have names instead of numbers. So the parameters are those of the command line.
- **Built 2026-12-22.** AC-5 was run with `unshare --net` (all tests of `tests/mcp.rs`); CI does the same for the program (TRUST.VERIFY.CLI). `verify_replay` was added with `TRUST.REPLAY.RUN`, so AC-1 is met. Its parameter `rep1_table` is not offered: a file in a folder could loosen the bounds.
- **What the equality of REQ-005 leaves out:** the marks of REQ-004. A text is unmarked only if the result schema has it as a fixed word, or as an ID and it is a digest or a UUID. The schemas give no pattern for many fields that hold only numbers or digests, so these are marked too.
- **Audit of AC-3:** outside the folder lies a pipe without a writer. A server that opened it would never answer, and the test fails after 60 s. That ordinary files outside are not opened either was seen in a review with `strace`, by hand.
- **What an answer says first (REQ-008, after a review):** `verify_check_signature` alone said that both signatures are valid and trusted, although a file of the package was changed. That is true, and easily taken for a pass. The first line has the finding under a name of its own; only the full check has a `verdict`. An answer that was too large still has it, with the codes of the limitations. The counts beside the finding (`results_linked=1_of_3`, `files_intact=11_of_12`) are there because a chain can be `VALID` while the results name other entries of it.
- **What REQ-009 cannot see:** a hard link in a folder that is also the trust file elsewhere, and a file that changes between the check of its size and the check of the package.
- **Protocol:** the revisions 2025-11-25 and 2025-06-18, which begin with `initialize`. The official Python client (2.4.0) also tries 2026-07-28 first and then falls back; that and the MCP Inspector (2.20.0) were tried by hand. Requests are answered one after the other, so a cancellation has no effect.
- **Who is trusted (REQ-007, after a review):** the first version let the client choose the `trust_root` file from the folders. A supplier could deliver a package with a file that trusts its own key, and a model that passed that file got `PASS`. So the parameters `trust_root`, `revoked` and `keys` of the commands are not offered here.
- **The verifier's own sentences are marked too:** the texts under `limitations` have no fixed words in the schema. Their `code` is unmarked, and the instructions tell the model to report every code.
- **Links that change during a call:** the server resolves a handle and then opens the file. A program of the same user that swaps a link in between could show the server another file; a client that has only these tools cannot.

## Children

_Leaf: none._
