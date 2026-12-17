---
id: QUAL.EVID.LAYOUT
title: Evidence bundle layout and release-evidence statement
level: 3
parent: QUAL.EVID
kind: task
status: leaf
phase: P1a
size: S
owners: []
claimed_by:
built_in: [fid-qual]
built_pr: 915
satisfies: [REQ-QUAL.EVID-001, REQ-QUAL.EVID-005, REQ-QUAL.EVID-006, REQ-QUAL.EVID-008]
covers: []
depends_on: []
uses_artifacts: [TRUST.SIGN.DSSE, ECO.REL.SIGN.CUSTODY]
side_effect: R1
determinism: D0
cli: []
mcp: []
journal: []
updated: 2026-12-16
---

# QUAL.EVID.LAYOUT: Evidence bundle layout and release-evidence statement

## Purpose

Defines the public, versioned shape of the per-release evidence bundle: the folder layout, the closed list of member kinds, and the top-level release-evidence statement that lists every member with its SHA-256 and is the payload `ECO.REL.SIGN.CUSTODY` signs as a DSSE envelope after the human release approval. It is a small library in `fid-qual` plus a JSON Schema, so the assembler, IQ on the customer's machine, the matrix check and third parties all read the same contract.

## Scope

**In:**
- Bundle layout `evidence/<release>/` with one folder per member kind and `statement.json` at the root; a member path is relative to the bundle and starts with the folder of its kind
- Member kinds (closed): `kernel_manifest`, `validation_report`, `ors_stats`, `replay_corpus`, `xart_report`, `rdl_release`, `sbom`, `vex`, `vuln_gate`, `change_impact`, `anomalies`
- Statement schema `qual-evidence-statement/1` (JSON Schema 2020-12): release version, channel, commit, members (kind, path, SHA-256, size, `published` flag, `omission_reason`)
- DSSE payload type `application/vnd.fid.release-evidence+json` (working name until D-002)
- Rule for restricted members (REQ-QUAL.EVID-008): `published = false`, digest and pass status kept, file not in the public bundle, reason stated
- Canonical serialisation (RFC 8785), members sorted by kind then path
- A section in `VERIFY.md` (`ECO.REL.SIGN.GUIDE`) on checking the evidence offline

**Out** (and which node owns it instead):
- Collecting members and the completeness gate (owned by `QUAL.EVID.ASSEMBLE`)
- Signing (owned by `ECO.REL.SIGN.CUSTODY`)
- DSSE envelope format (owned by `TRUST.SIGN.DSSE`)

## Requirements

- **REQ-QUAL.EVID.LAYOUT-001** The statement shall hold the release version, channel, commit and, for every member, its kind, bundle path, SHA-256, size in bytes and `published` flag.
- **REQ-QUAL.EVID.LAYOUT-002** The serialiser shall emit the statement as RFC 8785 canonical JSON with members sorted by kind then path, so equal inputs give byte-identical statements.
- **REQ-QUAL.EVID.LAYOUT-003** If a member has `published = false`, then it shall carry a non-empty `omission_reason` and a `pass_status`, and the validator shall reject it otherwise.
- **REQ-QUAL.EVID.LAYOUT-004** The library shall validate a statement against the schema and reject unknown member kinds, duplicate paths and paths that leave the bundle folder.
- **REQ-QUAL.EVID.LAYOUT-005** The schema shall name the DSSE payload type under which `ECO.REL.SIGN.CUSTODY` signs the statement, and a golden envelope shall verify offline with the published release test key.

## Acceptance criteria

- **AC-1** Given fixture `fixtures/qual/evid/layout/members.json` (11 members, one restricted), when the serialiser runs twice with members in different orders, then both outputs are byte-identical and equal `statement.golden.json`.
- **AC-2** (error path) Given a restricted member without `omission_reason`, then validation fails with `EVID-RESTRICTED(path)`.
- **AC-3** (error path) Given a member path `../x`, then validation fails with `EVID-PATH`.
- **AC-4** Given `statement.golden.json` and the DSSE test envelope `statement.golden.dsse.json` signed with `fixtures/dsse/keys/ed25519-test.pem`, when verified with a DSSE v1.0 verifier offline, then it is valid.

## Design

- **Registry command(s):** none; library `fid_qual::evid::layout` (R1, pure) and `schemas/qual/evidence-statement-1.schema.json`.
- **Data structures:** `Statement { schema, release, channel, commit, members: Vec<Member> }`; `Member { kind: MemberKind, path: BundlePath, sha256, size, published, pass_status: Option<Pass|Fail>, omission_reason: Option<String> }`.
- **Forms:** `release` is the version without `v` and fits its channel (`1.4.0`, `1.4.0-beta.2`, `1.4.0-nightly.20261216`). Each number has at most 9 digits. The date of a nightly build has a month from 01 to 12 and a day from 01 to 31; whether the day exists is for the tag check (`ECO.REL.PROC.VERSION`). `commit` has 40 hexadecimal digits; `sha256` has 64 without a prefix, as in `SHA256SUMS`; `size` is a decimal text, as in `sums-statement.json`, and not 0. `omission_reason` is one line without spaces at its ends (else `EVID-SCHEMA`), and a published member has none (else `EVID-RESTRICTED`).
- **Paths:** lowercase letters, digits, `.`, `_` and `-`, at most 120 bytes, because Windows by default allows 260 characters for a whole path; no name begins or ends with a dot or is a device name of Windows; no path is also a folder of another one. So a path names the same file on every system.
- **Algorithm:** validate, sort, canonicalise. The reader refuses all bytes but the canonical ones: one statement, one form, one digest.
- **Errors:** `EVID-SCHEMA`, `EVID-KIND(kind)`, `EVID-DUP(path)`, `EVID-PATH(path)`, `EVID-RESTRICTED(path)`.
- **Determinism:** D0.
- **Performance budget:** trivial.
- **Crate:** `fid-qual` (module `evid::layout`), plus the schema file (D-065). The installed program reads the statement too (`QUAL.IQOQ.IQ`), and no shipped crate may depend on the tool crate `fid-xtask`, which uses this one.

## Test fixtures

`fixtures/qual/evid/layout/` synthetic members and the shared DSSE test key from `TRUST.SIGN.DSSE` fixtures; CC-BY-4.0.

## Build prompt

> In `fid-qual`, add module `evid::layout` and `schemas/qual/evidence-statement-1.schema.json` (JSON Schema 2020-12). Types: Statement {schema "qual-evidence-statement/1", release, channel, commit, members}; Member {kind (closed: kernel_manifest, validation_report, ors_stats, replay_corpus, xart_report, rdl_release, sbom, vex, vuln_gate, change_impact, anomalies), path (relative, no `..`, inside the bundle), sha256, size, published, pass_status, omission_reason}. Restricted members (published false) need omission_reason and pass_status. Serialise as RFC 8785 canonical JSON, members sorted by kind then path. Document DSSE payload type `application/vnd.fid.release-evidence+json`; add a golden envelope signed with the DSSE Ed25519 test key and a test that verifies it offline. No panics, deny unwrap/expect. Tests: AC-1..AC-4 of spec node QUAL.EVID.LAYOUT.

## Open questions

- Build provenance (SLSA) and the MCP tool-definition manifest digest are candidate member kinds once `ECO.REL.REPRO` is specified; adding a kind is a minor schema version.
- A member that is not published keeps a path, although the bundle has no such file. The path names what was checked.
- The library does not ask for a member of every kind (`QUAL.EVID.ASSEMBLE` does), and a `fail` status is no error in it.
- `VERIFY.md` can only describe the check of the signature: no release is signed, and no key is published yet.
- A bundle may hold several members of one kind, for example one SBOM for each download. Exactly one `kernel_manifest` is for `QUAL.EVID.ASSEMBLE` to ensure, and `QUAL.IQOQ.IQ` has to refuse a statement with none or several.
- Pages that still say it otherwise, to change when they are built: `ECO.REL.PROC.NOTES` and `QUAL.IQOQ.IQ` read `evidence/statement.json`, without a folder for the release; `QUAL.MATRIX.PAGE` compares the release with a tag (`v1.4.0`), and the statement has no `v`.
- A commit of a repository with SHA-256 object names has 64 digits and needs a new schema version.
- Maintainer waiver 2026-12-16 (AGENTS rule 1), by the maintainer's agent under the standing delegation of such decisions: this page and the crate named on `QUAL.EVID.ASSEMBLE` and `QUAL.VAP.SUPQ` were changed in the PR with the code.

## Children

_Leaf: none._
