---
id: UNC.MODEL.GRAPH.STORE
title: Create, validate and show commands and version immutability
level: 4
parent: UNC.MODEL.GRAPH
kind: feature
status: leaf
phase: P1a
size: M
owners: []
claimed_by:
built_in: [fid-unc]
built_pr: 327
satisfies: [REQ-UNC.MODEL.GRAPH-006, REQ-UNC.MODEL.GRAPH-007]
covers: []
depends_on: [UNC.MODEL.GRAPH.CHECK, UNC.MODEL.GRAPH.SCHEMA, CORE.STO.CAS, KRN.MAN.MANI]
side_effect: [W2, R1, R0]
determinism: D0
cli: [fid unc create-model, fid unc validate-model, fid unc show-model]
mcp: [unc_create_model, unc_validate_model, unc_show_model]
journal: [unc.create_model@1, unc.validate_model@1, unc.show_model@1]
updated: 2026-12-22
---

# UNC.MODEL.GRAPH.STORE: Create, validate and show commands and version immutability

## Purpose

The registry commands around the model graph: `unc.create_model@1` stores a validated model version immutably, `unc.validate_model@1` returns findings without storing, and `unc.show_model@1` returns a stored version by reference or digest. A name and semver, once stored, always mean the same digest, and results keep pointing at the exact version they were computed under.

## Scope

**In:** the three commands; the project model store keyed by (name, semver) and by digest; the author principal kind recorded at creation (consumed by `UNC.MODEL.BIND` for adoption); `resolve(ModelRef) -> ValidModel` for engines.
**Out:** binding and adoption (owned by `UNC.MODEL.BIND`); validation passes (owned by `UNC.MODEL.GRAPH.CHECK`).

## Requirements

- **REQ-UNC.MODEL.GRAPH.STORE-001** When `unc.create_model@1` is given a model that passes validation against the current kernel manifest, the system shall store it under (name, semver) and digest, record the author principal kind, and journal one event with the digest.
- **REQ-UNC.MODEL.GRAPH.STORE-002** If `unc.create_model@1` is given an existing (name, semver) with a different digest, then it shall fail with `version_conflict` and commit nothing; with the same digest it shall succeed without a new store entry (idempotent).
- **REQ-UNC.MODEL.GRAPH.STORE-003** If the model fails validation, then `unc.create_model@1` shall fail with `model_invalid` carrying all findings and commit nothing.
- **REQ-UNC.MODEL.GRAPH.STORE-004** The store shall offer no command that deletes or overwrites a stored model version, and `resolve(ModelRef)` shall fail with `digest_mismatch` if the stored digest differs from the reference.
- **REQ-UNC.MODEL.GRAPH.STORE-005** When `unc.validate_model@1` runs, the system shall return the findings and the digest without storing anything.

## Acceptance criteria

- **AC-1** Given `fixtures/unc/model/graph/bore_ls.json`, when `fid unc create-model --file <handle> --json` runs, then the model is stored with the expected digest and one `unc.create_model@1` event is journaled; running it again commits nothing new.
- **AC-2** (error path) Given `bore_ls_param.json` with the same name and semver, then `version_conflict` and the journal head is unchanged.
- **AC-3** (error path) Given `bad/cycle.json`, then `model_invalid` with the `cycle` finding.
- **AC-4** Given `fid unc show-model --ref um:bore-ls@1.0.0 --json`, then the stored model and digest are returned; given a reference with a wrong digest, then `digest_mismatch`.
- **AC-5** (replay) Given the journal from AC-1, when replayed in exact mode, then the outcome is `IDENTICAL`.
- **AC-6** (manifest provenance) `unc.create_model@1` and `unc.validate_model@1` validate only against the release kernel manifest, read with `KernelManifest::parse_canonical`, whose core digest equals the `manifest_core_digest` the running kernel artifact reports; given a manifest whose core digest differs, then the command fails and commits nothing; no command parameter can supply or replace the manifest. A program without a released manifest uses the digest of its own kernel table from its build instead, and marks everything that comes from it `kernel_unreleased` ([D-108](../../../../../decisions/D-108-uncertainty-with-an-unreleased-program.md)). A kernel that the host gives without its manifest is refused. `UNC.PROP` refuses a `ValidModel` whose `manifest_digest()` differs from the running kernel's manifest digest.

## Design

- **Registry command(s):** `unc.create_model@1` (W2; `file: ImportHandle | inline`); `unc.validate_model@1` (R1; same input; returns `{digest, findings}`); `unc.show_model@1` (R0; `ref: ModelRef | name@semver`).
- **Data structures:** `StoredModel { model_ref, author_kind: human|agent|script, created_entry }`, blob in content-addressed store.
- **Errors:** `version_conflict`, `model_invalid{findings}`, `model_not_found`, `digest_mismatch`.
- **Determinism:** D0.
- **Performance budget:** create of a 1 000-node model under 100 ms [unverified until measured].
- **Crate:** `fid-unc` (module `model_store`).

## Test fixtures

`fixtures/unc/model/graph/` (shared with siblings).

## Build prompt

> In crate `fid-unc`, module `model_store`, implement registry commands `unc.create_model@1` (W2; CLI `fid unc create-model`; MCP `unc_create_model`), `unc.validate_model@1` (R1) and `unc.show_model@1` (R0), with `--json` and `--dry-run`. Parse and digest with `fid-kunc` `model`, validate with `model::validate` against the current kernel manifest (`model_invalid{findings}`), store blobs content-addressed keyed by (name, semver) and digest, record author principal kind; same (name, semver) with a different digest → `version_conflict` (idempotent on the same digest); no delete or overwrite command; `resolve(ModelRef)` fails `digest_mismatch` on disagreement. Tests AC-1..AC-5. No panic or `unwrap`; BTreeMap only.

## Open questions

- **Restore after restart (shared follow-up with #309).** `ModelStore::restore(events, blobs)`: fold the recorded `unc.create_model@1` events, verify each blob's digest, keep the recorded `kernel_manifest_digest`, no re-validation; needed for REQ-002/004 across restarts. Not built here; today the index is rebuilt only by exact replay, which re-validates against the running manifest.

## Resolved at build

As built in crate `fid-unc`, module `model_store` (2026-11-20):

- **Manifest provenance (AC-6).** The host supplies two seams, never a parameter: `RunningKernel` (the running kernel; implemented for `fid_kci::AlgorithmTable` through `fid_kci::evaluate`) and `ReleaseManifestSource` (the bytes of the release manifest file). `bind_release_manifest` asks the kernel first (`kernel.manifest.core_digest@1.0.0`), then reads the file with `KernelManifest::parse_canonical` and compares core digests. While the committed constant of `fid-kernel-wasm` is `None`, the kernel answers `manifest_core_digest_unset` and both `unc.create_model@1` and `unc.validate_model@1` fail with `kernel_manifest_unset`. **Host trust:** the host must wire the kernel's own compiled-in core digest (the `fid-kernel-wasm` constant `MANIFEST_CORE_DIGEST`, its successor in the assembly crate, or the kernel artifact itself) and must never derive it from the release manifest file, which would make the comparison check the file against itself. The tests use `fixtures/unc/model/graph/store/toy_release_manifest.json` (kernel name `toy-test-only-not-a-release`) with a test-only kernel table reporting its core digest.
- **PROP check.** `ensure_running_manifest(&ValidModel, &ReleaseManifest)` fails `model_manifest_stale` when the model was validated against another manifest; `resolve` re-validates against the running release manifest, so its `ValidModel` always passes. The `UNC.PROP` command leaves (unbuilt) call it.
- **Errors beyond the four named.** `bad_params`, `policy_refused`, `file_unreadable`, `model_unreadable` (the document does not parse), `kernel_manifest_unset`, `kernel_unavailable`, `kernel_manifest_unavailable`, `kernel_manifest_invalid`, `kernel_manifest_mismatch`, `model_manifest_stale`, `blob_store`, `journal_failed`, `internal`.
- **Order of checks in create.** Class, author kind (human, agent, script; service, device and system principals are refused), branch (a person off agent branches, nobody but an agent on an agent branch; where else an agent may write is for the router of the bus), manifest binding, input (exactly one of `file` and `inline`), parse, validation, version rule, then `dry_run` stops; otherwise blob put and read-back, journal commit, then the index entry. Validation runs before the version rule, so `bad/cycle.json` is `model_invalid` whether or not `bore-ls@1.0.0` is stored.
- **References.** `unc.show_model@1` takes `um:<name>@<semver>`, `um:<name>@<semver>#sha256:<hex>` or a bare digest.
- **Storage.** The canonical bytes go to the CORE.STO.CAS blob store; the `unc.create_model@1` event records the blob address and size, the author kind and identity, the branch and the release manifest digest, not the bytes. Exact replay reads the blob back, re-validates against the release manifest and compares event bytes. Because the event names the blob instead of carrying the bytes (a model may be 16 MiB, an event at most 4096 bytes), the blob of every committed `unc.create_model@1` event is a permanent garbage-collection root of the content-addressed store (open question recorded in `CORE.STO.CAS`). An idempotent re-create reads the stored bytes back, so a lost or changed blob is reported (`blob_store`, `digest_mismatch`) instead of a silent success.

## Children

_Leaf: none._
