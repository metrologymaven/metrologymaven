---
id: TRUST.REPLAY
title: Verifier replay with the reference kernel
level: 2
parent: TRUST
kind: subsystem
status: split
phase: P1a
size: L
owners: []
claimed_by:
satisfies: [REQ-TRUST-003]
covers: []
depends_on: [TRUST.PKG.READER, UNC.RDL.REP]
uses_artifacts: [KRN.MAN.WASM, KRN.MAN.KCI, KRN.MAN.MANI.SCHEMA, CORE.RPL.CLASS]
cli: [fid verify replay]
mcp: [verify_replay]
journal: []
updated: 2026-11-21
---

# TRUST.REPLAY: Verifier replay with the reference kernel

## Purpose

When a Result Package includes input points, re-run the recorded computations through the WASM build of the reference kernel inside the verifier and classify the outcome. This is the "verifier" replay mode of CONSTITUTION §4, restricted to what a package contains. It is separate from CORE's general replay engine because it must run standalone, sandboxed and without the project, the GUI or any device.

## Scope

**In:**
- Selecting replayable entries: commands whose inputs are all present in the package
- Loading the pinned WASM reference kernel matching the package's kernel manifest
- Running it in a sandbox with no I/O
- Comparing recomputed values, uncertainty statuses and decisions with the packaged ResultRecords
- Outcome classification per result and per package: `IDENTICAL | EQUIVALENT | DIVERGENT | NOT_REPLAYABLE`
- Equivalence tolerances per determinism class
- Reasons for `NOT_REPLAYABLE` (missing points, unknown algorithm version, missing kernel artifact, `RESULTS_ONLY` or `DIRECT_READING` basis)

**Out** (and which node owns it instead):
- The kernel and its WASM build (`KRN`)
- Uncertainty and decision-rule algorithms (`UNC`)
- Replay in the full app (exact, re-targeted, dry-run, cross-version) (`CORE`)
- Package contents (`TRUST.PKG`)
- Report formatting (`TRUST.VERIFY`)

## Requirements

- **REQ-TRUST.REPLAY-001** When a package includes the input points for a result, the replayer shall recompute that result with the WASM reference kernel whose version matches the kernel manifest in the package.
- **REQ-TRUST.REPLAY-002** The replayer shall classify a result `IDENTICAL` when every recomputed value is bit-equal to the packaged value.
- **REQ-TRUST.REPLAY-003** The replayer shall classify a result `EQUIVALENT` only when values differ within the tolerance published for the algorithm's determinism class and the conformance decision is unchanged.
- **REQ-TRUST.REPLAY-004** If a recomputed conformance decision differs from the packaged decision, then the replayer shall classify the result `DIVERGENT` regardless of numeric tolerance.
- **REQ-TRUST.REPLAY-005** If a result's inputs, algorithm version or kernel artifact are unavailable, or its basis is `RESULTS_ONLY` or `DIRECT_READING`, then the replayer shall classify it `NOT_REPLAYABLE` and name the reason.
- **REQ-TRUST.REPLAY-006** The package-level outcome shall be the worst result-level outcome in the order `DIVERGENT` > `NOT_REPLAYABLE` > `EQUIVALENT` > `IDENTICAL`.
- **REQ-TRUST.REPLAY-007** The WASM kernel shall run with no filesystem, network, clock or environment access, and with a memory cap (initial target 4 GiB) and a wall-clock budget set by the caller [unverified].
- **REQ-TRUST.REPLAY-008** A replay of a D0 algorithm shall give `IDENTICAL` on Windows, Linux and macOS x86-64 and arm64 for every package in the replay conformance corpus.
- **REQ-TRUST.REPLAY-009** The replayer shall verify the WASM kernel artifact's SHA-256 against the kernel manifest before executing it, and shall refuse to run a mismatched artifact.

## Research hypotheses

Research risk (D-036 rule 4): a third party holding only a Result Package and the verifier can recompute its results bit-exactly. Children must make these testable; thresholds marked [unverified] are planning targets, not results.

- **H-1 (portable bit-exact replay).** Verifier replay of every D0 result gives `IDENTICAL` on 100 % of D0 results in the frozen replay conformance corpus `fixtures/replay/corpus/<kernel-version>/` (TRUST.REPLAY.CORPUS) for the first released kernel version, including packages built from the frozen PTB TraCIM and NIST reference point sets at the versions pinned by KRN.MAN.VAL, on the six CI host targets (Windows, Linux, macOS × x86-64, arm64). Falsified by any non-`IDENTICAL` D0 result on any target. Testable in TRUST.REPLAY.CORPUS, TRUST.REPLAY.SANDBOX.
- **H-2 (classification is sound).** False-`DIVERGENT` rate 0 on corpus cases planned `IDENTICAL` or `EQUIVALENT`, and false-acceptance rate (a planned `DIVERGENT` or tampered case reported other than `DIVERGENT`) 0, against the corpus `expect.json` labels and the REP-1 table `rep-1@1.0.0`. Testable in TRUST.REPLAY.COMPARE, TRUST.REPLAY.CORPUS.
- **H-3 (independence of the verifier).** The standalone verifier, linking from outside TRUST only `fid-rep`, `fid-types`, `fid-num` and `fid-canon` (no KRN or CORE crate), reaches the same outcome as `CORE.RPL.EXEC.VERIFY` on 100 % of corpus results. Both share the classifier `fid-rep` (REQ-UNC.RDL-010), so this parity does not check the classifier; the independent check of the classifier rests on the Python reference (`fixtures/rdl/rep/`, `fixtures/replay/compare/make_cases.py`). Testable in TRUST.REPLAY.CORPUS, TRUST.REPLAY.RUN.
- **H-4 (third-party kernel provenance).** For 100 % of kernel versions in the corpus, the verifier finds offline, or a third party fetches or rebuilds (KRN.MAN.REPRO), an artifact whose SHA-256 equals the package's kernel manifest entry, and replay with it gives the same outcomes as with the bundled artifact. Testable in TRUST.REPLAY.KART.LOOKUP, TRUST.REPLAY.KART.FETCH.
- **H-5 (replayable share).** At least 95 % [unverified] of points-tier results in the corpus, excluding cases built to be `NOT_REPLAYABLE`, are selected as replayable, and every `NOT_REPLAYABLE` result carries its planned reason. Testable in TRUST.REPLAY.SELECT.
- **H-6 (containment).** Running untrusted kernel bytes causes 0 host-resource accesses and 0 verifier-process aborts on the project's hostile-module set, with every resource exhaustion reported within the caller's budget. Testable in TRUST.REPLAY.SANDBOX.

## Interfaces

- **Offers:** `verify.replay` (R1) returning per-result and package outcomes with reasons; a library used by `TRUST.VERIFY`.
- **Consumes:** WASM reference kernel and kernel manifest from `KRN`; decision-rule and uncertainty algorithm IDs from `UNC`; replay outcome definitions from `CORE`; package reader from `TRUST.PKG`.

## Decomposition hints

SELECT (replayable set), SANDBOX (WASM runtime + limits), COMPARE (classification + tolerances), CORPUS (replay conformance packages).

## Split rationale

The split follows **the replay pipeline**: decide what can be replayed (SELECT), find the kernel (KART), execute it safely (SANDBOX), judge the outcome (COMPARE), and wire them into one command (RUN); the cross-platform evidence set is its own task (CORPUS). The sandbox is isolated because it is the only place the verifier runs external code; artifact sourcing is isolated because it is blocked on a maintainer choice (D-020) and must not hold up the rest.

Alternatives considered:
- **Reuse CORE.RPL's engine directly.** Rejected for the verifier: it must run standalone without the project store or GUI crates (REQ-TRUST.VERIFY-009). CORE.RPL remains the engine for in-app modes; both must agree on outcome definitions (CONSTITUTION §4).
- **Fold KART into SANDBOX.** Rejected: hashing and running an artifact is fixed; where it comes from is policy.

## Open questions

- How the verifier obtains kernel artifacts for older versions offline: opened as D-020; `TRUST.REPLAY.KART` is blocked, the rest builds against the `ArtifactSource` trait.
- Tolerances for `EQUIVALENT` come from the REP-1 replay equivalence-tolerance table owned by `UNC.RDL` (accepted level-2 review); `TRUST.REPLAY.COMPARE` consumes it and records its digest. UNC.RDL.REP publishes it as schema `rep-table@1` (crate `fid-rep`, production table `rep-1@1.0.0`, keyed by field kind).
- CORE owns the replay engine for all in-app modes; this subsystem is the standalone verifier-mode replayer. Boundary to be confirmed with CORE.RPL.
- Boundary with CORE.RPL (2026-11-17): `CORE.RPL.EXEC` (incl. `CORE.RPL.EXEC.VERIFY`) is the product replay engine for every in-app mode, running against a project store. `TRUST.REPLAY.RUN` is the standalone verifier replayer that sees only a Result Package. They share one piece of code, the classifier `fid-rep` of `UNC.RDL.REP` with its REP-1 table (REQ-UNC.RDL-010, `depends_on`); they share the outcome vocabulary and decision-invariance rule of `CORE.RPL.CLASS` and the WASM artifact of `KRN.MAN.WASM` as `uses_artifacts`. A parity test on the replay conformance corpus (`TRUST.REPLAY.CORPUS`) is the agreement check.
- Dependencies narrowed (2026-11-17, D-034): kernel manifest, call encoding and WASM artifact (`KRN.MAN.*`) and outcome definitions (`CORE.RPL.CLASS`) are artifacts. Amended 2026-11-21 (maintainer waiver, see Change log): `fid-vreplay` links no KRN or CORE crate and, from UNC, only `fid-rep` for the single classifier; `TRUST.VERIFY.REPRO`'s allowlist is to add `fid-rep` and `fid-types`.

## Change log

- 2026-11-21 (maintainer waiver: cross-leaf, single classifier; review of #412): accepted linking `fid-rep` (UNC.RDL.REP) into `fid-vreplay` for the one replay classifier, per REQ-UNC.RDL-010. UNC.RDL.REP moves from `uses_artifacts` to `depends_on`; the "links no UNC crate" and "share no code" notes, the table-schema note and H-3 are updated. Edited from the TRUST.REPLAY.COMPARE build PR under a lane waiver.

## Children

| ID | Title | Satisfies | Covers |
|---|---|---|---|
| TRUST.REPLAY.SELECT | Replayable-set selection and NOT_REPLAYABLE reasons | 005 | none |
| TRUST.REPLAY.SANDBOX | WASM kernel sandbox with digest check and limits | 007 009 | none |
| TRUST.REPLAY.COMPARE | Replay outcome classification and aggregation | 002 003 004 006 | none |
| TRUST.REPLAY.KART | Kernel artifact sourcing for verifier replay (decision D-020) | 001 | none |
| TRUST.REPLAY.RUN | Verifier replay command | 001 | none |
| TRUST.REPLAY.VALUE | The kernel call behind a value of a project | 001 005 | none |
| TRUST.REPLAY.CORPUS | Replay conformance corpus and cross-platform gate | 008 | none |
