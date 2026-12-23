---
id: KRN.MAN.MANI.GEN
title: Build-time manifest generator and two-stage embedding
level: 4
parent: KRN.MAN.MANI
kind: task
status: leaf
phase: P0
size: M
owners: []
claimed_by:
built_in: [fid-manifest-gen, fid-kci, fid-kernel]
built_pr: 323
satisfies: [REQ-KRN.MAN.MANI-001, REQ-KRN.MAN.MANI-002, REQ-KRN.MAN.MANI-004]
covers: []
depends_on: [KRN.MAN.MANI.SCHEMA, KRN.MAN.MANI.IMPL, KRN.MAN.KCI, KRN.MAN.CARD, KRN.MAN.REPRO, KRN.MAN.XART, KRN.NUM.FN]
uses_artifacts: [KRN.MAN.WASM, KRN.SOLV.CONIC, UNC.RDL.FREEZE.SET]
side_effect: R1
determinism: D0
cli: []
mcp: []
journal: []
updated: 2026-12-16
---

# KRN.MAN.MANI.GEN: Build-time manifest generator and two-stage embedding

## Purpose

Fills the manifest from the build and breaks the circle between "the artifact embeds the manifest digest" and "the manifest lists the artifact hash". Stage one builds the `ManifestCore` (every field except artifact hashes) and embeds its digest as a constant in the kernel; stage two builds the artifacts, hashes them and writes the full manifest that binds the core digest to the artifact hashes. A running kernel then reports its core digest through `KRN.MAN.KCI` without reading any file.

## Scope

**In:** the `fid-manifest-gen` binary with subcommands `core` (stage one) and `finish` (stage two); field sources: source-tree digest (sorted committed files), lockfile digest, toolchain and flags digest (from the `KRN.MAN.REPRO` settings), replay runtime configuration digest (from `KRN.MAN.WASM`'s configuration file), algorithms (IDs from the algorithm table, card digests from `KRN.MAN.CARD`, implementation digests from `KRN.MAN.MANI.IMPL`), facade self-test digest (computed by running `KRN.NUM.FN`'s self-test in the tool), solver-limits digest (the limits file published by `KRN.SOLV.CONIC`), reference-suite and reference-results digests (from the frozen RDL release file of `UNC.RDL.FREEZE.SET`), `native_gate` (from a committed policy file, `measured-only` until the steering group changes it); the generated `manifest_core_digest.rs` constant; the `kernel.manifest_core_digest` query in the call interface; the CI double-run check.
**Out:** schema and encoding (`KRN.MAN.MANI.SCHEMA`); implementation-digest computation (`KRN.MAN.MANI.IMPL`); building artifacts (`KRN.MAN.WASM`, `KRN.MAN.REPRO`); signing (`TRUST`); changing `native_gate` (steering group).

## Requirements

- **REQ-KRN.MAN.MANI.GEN-001** Stage `core` shall produce a `ManifestCore` with every field of the schema filled from the listed sources, and shall fail with `MissingSource{field}` if any source is absent.
- **REQ-KRN.MAN.MANI.GEN-002** Stage `core` shall write the core digest into a generated Rust constant that the kernel exposes through the `KRN.MAN.KCI` entry point as `manifest_core_digest`, with no file read at run time.
- **REQ-KRN.MAN.MANI.GEN-003** Stage `finish` shall hash every built artifact, check that each artifact reports the same core digest (by running its self-report call), and write the full manifest and its digest; if any artifact reports a different core digest, it shall fail with `CoreDigestMismatch{artifact}`.
- **REQ-KRN.MAN.MANI.GEN-004** Running both stages twice on the same checkout and toolchain shall give byte-identical manifests, and CI shall fail otherwise.

## Acceptance criteria

- **AC-1** Given fixture `fixtures/man/gen-toy-v1` (a toy kernel with 2 algorithms, a limits file and an RDL release file), when `fid-manifest-gen core` and `finish` run, then the manifest validates against the schema and equals the expected file.
- **AC-2** Given the toy artifact built from AC-1, when its call interface is asked for `manifest_core_digest`, then it returns the stage-one core digest without any file access (checked by running under a WASI configuration with no preopened directories).
- **AC-3** (error path) Given an artifact built from a different core, then `finish` fails with `CoreDigestMismatch{artifact}`.
- **AC-4** Given two runs of both stages in different directories, then the manifests are byte-identical; given a missing RDL release file, `core` fails with `MissingSource{field: "reference_suite_digest"}`; given a release whose name has a pre-release part, or a release file with a digest that is not its own, it fails with `SourceInvalid` for that field.

## Design

- **Registry command(s):** none; build-time tool run by the release pipeline (`ECO`).
- **Data structures:** inputs listed in Scope; output `kernel-manifest.json` and `manifest_core_digest.rs`.
- **Algorithm:** stage one: gather, validate, canonicalise, digest, emit constant; build artifacts; stage two: hash artifacts, query each artifact's core digest through the artifact runner of `KRN.MAN.XART`, assemble and write the full manifest.
- **Solver limits:** `crates/fid-solv/solver-limits.json` (`KRN.SOLV.CONIC.WRAP`), canonical JSON with `constants`, `name` and `version`, digested as its bytes. It covers the conic solver. What the other solvers have built in (trust-region factors, pivot and search limits) are constants in the source of `fid-solv` and `fid-fit`, so the implementation digests of the algorithms that use them cover them.
- **Reference data:** `core` reads the `release.json` of `UNC.RDL.FREEZE.SET` with the strict reader of `fid-rdl` and computes both digests from it. `reference_suite_digest` is the suite digest, over the data sets and the name of the release. `reference_results_digest` is the digest over the data sets alone (`members_digest`): the reference results are in the records, so it changes when one of them does, and releases with other names and the same data have the same one. So it is derived from the same file and is no evidence of its own. A release whose name has a pre-release part, such as `-candidate.1`, is refused: a kernel release names a final release of reference data. A name can be given to any list, so `core` also needs `rdl_freeze`, the event `rdl-freeze/v1` of `UNC.RDL.FREEZE.CMD` as the journal has it, and refuses one that froze another release (`SourceInvalid`) or none (`MissingSource`). It does not see that a person froze it: that is in the journal entry around the event, which the maintainer checks.
- **Errors:** `MissingSource{field}`, `SourceInvalid{field, reason}`, `CoreDigestMismatch{artifact}`, `SchemaInvalid`, `Io`.
- **Determinism:** D0 over the same inputs.
- **Performance budget:** both stages excluding the artifact build < 30 s on CI [unverified until measured].
- **Crate:** `fid-manifest-gen` (binary; build-time tool, outside the shipped kernel artifact, file I/O allowed); generated constant in `fid-kernel`.
- **Hand-off from `KRN.MAN.MANI.IMPL` (recorded when IMPL was built, PR #204):** `fid_manifest_gen::implclosure::impl_digests_from_files` (or `impl_digests`) takes five inputs, and GEN owns where each comes from:
  - *Cargo metadata:* GEN shall run `cargo metadata --format-version 1 --locked --offline` itself, in the same run that computes the digests, from the workspace root and scoped to the artifact's own packages and features (the `--features`/`--no-default-features` set and the packages the artifact build uses, with `--filter-platform` left off so every platform's edges count). It shall never read a metadata file produced earlier or elsewhere: enabled features are part of each digest, so a stale or differently scoped file would give digests for a different build. `--locked` makes Cargo fail rather than change `Cargo.lock`; `--offline` keeps resolution to vendored sources.
  - *Tracked files:* `implclosure::git_tracked_files` on the workspace root (hardened `git ls-files -z --stage`); the CI clean-tree check runs before it.
  - *Algorithm IDs:* the kernel assembly's `AlgorithmTable::ids()` (`KRN.MAN.KCI`).
  - *Registrations:* one (algorithm ID, registering crate name) pair per algorithm, emitted by the kernel assembly next to its table (each algorithm crate declares the IDs it registers); GEN must not infer them from crate names.
  - *Allowlist:* the workspace members whose layer is `num` or `kernel` in `layers.toml`, plus every `name` in `kernel-allowlist.toml` (`ECO.REPO.ALLOW`), read with duplicate keys rejected.
  GEN then checks the written manifest with `implclosure::check_manifest`, which reads it only through `KernelManifest::parse_canonical`.

## Test fixtures

`fixtures/man/gen-toy-v1`: toy kernel workspace, limits file and RDL release file with the expected manifest, and two pre-releases that are refused, CC-BY-4.0.

## Build prompt

> Create the build-time binary `fid-manifest-gen` (not linked into the kernel artifact; file I/O allowed; no `unsafe`) with subcommands `core` and `finish`. `core` gathers the source-tree, lockfile and toolchain digests, replay runtime configuration digest, algorithm list with card digests (`fid-kci` cards) and implementation digests (`implclosure`), the `fid-num` facade self-test digest, the solver-limits file digest, the frozen RDL release suite and results digests and the committed `native_gate` policy; validates with `fid_kci::manifest`; writes the core digest into a generated `manifest_core_digest.rs` exposed by the kernel call interface as `manifest_core_digest` (no run-time file read). `finish` hashes every built artifact, queries each artifact's reported core digest, fails with `CoreDigestMismatch{artifact}` on any difference, and writes `kernel-manifest.json` and its digest. Errors: `MissingSource{field}`, `CoreDigestMismatch`, `SchemaInvalid`. Add a CI job that runs both stages twice in different directories and compares bytes. Tests: `fixtures/man/gen-toy-v1` expected manifest, no-file-access self-report under WASI without preopens, mismatch error, missing-source error, double-run identity. Deny `unwrap`/`expect`/`panic`. Acceptance: AC-1..AC-4 of spec node KRN.MAN.MANI.GEN.

## Open questions

- `CORE` and `TRUST` must record and check the full `kernel_manifest_digest` from the release manifest file and confirm it contains the core digest the running artifact reports (see the parent's open question).
- `KRN.SOLV.CONIC` must publish its limits as a file with a stable name and schema for this tool to read; confirm when that node is finished.

## Resolved at build

As built in PR 323 (2026-11-20):

- **Query name.** The `manifest_core_digest` query of the call interface is `kernel.manifest.core_digest@1.0.0`, answered by `fid_kci::evaluate` (see `KRN.MAN.KCI` "Resolved at build"). The module `kernel` is reserved (refused in the generator configuration, the algorithm table, the manifest schema and spec cards). New errors: `ReservedAlgorithm` and `ManifestCoreDigestUnset` in the KCI; in the generator, besides `MissingSource`, `CoreDigestMismatch`, `SchemaInvalid` and `Io`: `SourceInvalid`, `ImplDigest`, `ConstantInClosure`, `ConstantInvalid` and `SelfReportFailed`.
- **Generated constant.** `crates/fid-kernel/src/manifest_core_digest.rs` holds `None` as committed; `core --constant` writes it only at `<workspace>/<constant>`. Stage one requires the file to be exactly the generator's output for `None` or a well-formed digest (`ConstantInvalid` otherwise), excludes it from the source-tree digest, and fails with `ConstantInClosure` if any implementation closure reads it, so embedding the digest never changes the core.
- **Digest formulas** (SHA-256 throughout, canonical JSON by the kernel's writer):
  - `source_tree_digest`: over `{"excluded":[<constant path>],"files":[{"path","sha256"},..]}`, every tracked file of the workspace except the constant, `/`-separated paths sorted by bytes, each file hashed as its committed bytes.
  - `facade_selftest_digest`: over `{"functions":[{"inputs","name","outputs"},..],"inputs_per_fn":"10000"}` in self-test order, `inputs`/`outputs` being the SHA-256 of the u64 little-endian bit patterns as `fixtures/num/fn-selftest-v1.txt` defines them; computed by running the `fid-num` self-test in the tool.
  - `replay_runtime`: `version` is the file's `wasmtime_version`, `config_digest` the SHA-256 of the canonical `wasm-runtime.toml`; `finish` requires the runtime file the WASM runner uses to have that digest.
  - `toolchain_digest`: the SHA-256 of the canonical `KRN.MAN.REPRO` record (`fid-manifest-gen toolchain-digest --record`), whose `lockfile` must equal `lockfile_digest`.
- **Release blocked.** A real release manifest cannot be generated yet: no release of reference data is frozen (a human has to do that, REQ-UNC.RDL.FREEZE-004), so `core` on the real tree stops at `missing_source`. AC-1..AC-4 are met on the toy fixture `fixtures/man/gen-toy-v1`.
- **Artifact commands.** The artifact list names role, target and file only; the command is derived (native: the file; role `host`, a program that has the kernel in it beside other things such as `fid`: the file and `kernel-call` (D-090); wasm: `fid-wasm-check run <runtime> <allow> <file>`) and sent through `fid-xart run`, so the file hashed is the file that answers.
- Maintainer waiver 2026-12-16 (AGENTS rule 1), by the maintainer's agent under the standing delegation of such decisions: the points on solver limits and reference data in Design, the part of AC-4 on releases, the links to `UNC.RDL.FREEZE.SET` and the point above on the blocked release came in the PR with the code.
- **Configuration of the real kernel (D-090).** `crates/fid-kernel/release/`: `manifest-gen.toml`, whose algorithms and allowlist a test writes from the table of `fid-kernel`, `layers.toml` and `kernel-allowlist.toml`, and `native-gate.toml`. `rdl_release` is not in it: until a person has frozen a release of reference data, `core` stops with `missing_source`. The metadata file and the toolchain record are made in the release. Nothing has run both stages on the real kernel yet.
- **Order in a release (D-090).** `core`, build, sign, `finish` on every platform with its signed file, publish. `ECO.REL.PKG` has to follow it; no release step does so yet.

## Children

_Leaf: none._
