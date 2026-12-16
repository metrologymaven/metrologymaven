---
id: UNC.RDL.FREEZE.SET
title: Release file, suite digest and release directory
level: 4
parent: UNC.RDL.FREEZE
kind: task
status: leaf
phase: P0
size: S
owners: []
claimed_by:
satisfies: [REQ-UNC.RDL.FREEZE-001, REQ-UNC.RDL.FREEZE-003, REQ-UNC.RDL.FREEZE-005]
covers: []
depends_on: [UNC.RDL.FORMAT]
cli: []
mcp: []
side_effect: R0
determinism: D0
journal: []
built_in: [fid-rdl]
built_pr: 905
updated: 2026-12-16
---

# UNC.RDL.FREEZE.SET: Release file, suite digest and release directory

## Purpose

The data of a frozen release: which datasets belong to it, with which digests, and one digest over all. With the release file alone a reader can check that a directory of records and points is the one that was frozen.

## Scope

**In:**
- The release file `rdl-release/v1`: name, members (ID and digest), `suite_digest`
- Reading a selection file
- The release directory: where the records and inputs of a release are, and the check of each against the release

**Out:**
- Storing a release, refusing a name that exists, and who may freeze (`UNC.RDL.FREEZE.CMD`)
- Reading and writing files (the caller)
- Comparing a kernel with the references (`KRN.MAN.VAL.RUN`, `UNC.RDL.AST`)

## Requirements

- **REQ-UNC.RDL.FREEZE.SET-001** When a list of dataset IDs is frozen under a name, the system shall take the current digest of each dataset, sort the members by ID, and compute `suite_digest` as SHA-256 over the RFC 8785 canonical form of members, name and schema.
- **REQ-UNC.RDL.FREEZE.SET-002** If a listed dataset is missing, is tier B or has an open cross-check, or a line of the selection is not a dataset ID, then freezing shall fail with a typed error that names the dataset or the line.
- **REQ-UNC.RDL.FREEZE.SET-003** If a release file is not the canonical form of a valid release with its own digest, then reading it shall fail.
- **REQ-UNC.RDL.FREEZE.SET-004** If the bytes given for a member or for an input are not those that were frozen, then the system shall refuse them with a typed error.
- **REQ-UNC.RDL.FREEZE.SET-005** The `suite_digest` shall be identical on every platform for the same release.
- **REQ-UNC.RDL.FREEZE.SET-006** If the frozen record of a member has another ID, is tier B or has an open cross-check, then opening it shall fail with a typed error, whatever the release file says.

## Acceptance criteria

- **AC-1** Given the five records in `fixtures/rdl/freeze/release/records/` and the selection `sel_v0.txt`, when they are frozen as `rdl-release-0.0.0-fixture.1`, then the release file equals `release/release.json` to the byte on wasm32, x86-64 and ARM64, and `suite_digest` equals the one in `digests.txt`.
- **AC-2** Given the same selection in another order, with a repeat, an empty line and CR LF, then the release is the same; given another name, then the digest of the member list is the same and `suite_digest` is another.
- **AC-3** (error path) Given a selection with a tier B ID, an unknown ID, a record whose cross-check is open, or a line that is no ID, then freezing fails and names it.
- **AC-4** (error path) Given a release file in which a digest, an ID, the name, the order, a key or white space was changed, then reading it fails.
- **AC-5** Given the release directory, then every record and input is accepted, and refused after a change or in the place of another.
- **AC-6** (error path) Given a release file written by hand with a right `suite_digest`, whose member is another record, a blind one, one with an open cross-check or not in canonical form, then opening the member fails.

## Design

- **Registry command(s):** none.
- **Release file:** RFC 8785 JSON of `{members: [{digest, id}], name, schema: "rdl-release/v1", suite_digest}`, members ascending by ID (byte order). `suite_digest` is SHA-256 over the canonical form of `{members, name, schema}`. Only these exact bytes are accepted, so there is one file for a release and its own SHA-256 is fixed too.
- **Who and when are not in the file.** They belong to the event of freezing, which `UNC.RDL.FREEZE.CMD` journals. So two people who freeze the same datasets get the same file, and a published release names nobody.
- **Name:** `rdl-release-<major>.<minor>.<patch>`, with an optional pre-release part after a hyphen, at most 64 bytes. Build metadata is refused: two versions that differ only in it have the same precedence.
- **Selection file:** UTF-8, one dataset ID per line, LF or CR LF, at most 100 000 lines and 24 MiB. Empty lines are skipped and repeats count once. There are no comments, and white space around an ID is refused.
- **Release directory:** `release.json`, `records/<64 hexadecimal digits>.json` (by the digest of the record) and `inputs/<64 hexadecimal digits>` (by the digest that the record names). A `reference_only` dataset can be a member. Its record and inputs are then missing in a public copy of the directory.
- **Validation:** a record gets into a store only through its validation (`UNC.RDL.FORMAT`), so freezing has no case for an invalid one. Opening a member of a release validates the record again.
- **Cross-checks:** a generated record (tier G) can be frozen only after an oracle agreed with it (`UNC.RDL.GEN.XCHECK`), and no record of any tier can be frozen if one disagrees. The oracle must have another ID than the generator of the record. Whether it really is independent is decided where the cross-check is entered (`UNC.RDL.GEN.XCHECK`) and not found out again here.
- **Opening a member** does not trust the release file, which anybody can write with a right digest: the bytes must have the frozen digest, the record the ID of the member, and its cross-checks must be done. The ID holds the tier, so a blind record is refused too.
- **Errors:** `invalid_name`, `selection_too_large`, `selection_invalid{line}`, `selection_empty`, `dataset_not_found{id}`, `blind_not_allowed{id}`, `cross_check_open{id}`, `release_invalid{reason}`, `not_a_member{id}`, `record_invalid{id, error}`, `record_mismatch{id}`, `input_mismatch{role}`, `internal_error`. An error names an ID only if it matches the ID grammar.
- **Determinism:** D0.
- **Performance budget:** 10 000 members frozen in under 1 s. Measured once in review on a Windows laptop: 100 000 in 0.4 s, and reading their file in 0.9 s.
- **Crate:** `fid-rdl`, module `release`. No file I/O, so it also works on wasm32.

## Test fixtures

`fixtures/rdl/freeze/`: the synthetic records of `fixtures/rdl/format/` without the blind one, and one with three points on a line; their inputs, two selection files and the digests. `make_fixtures.py` writes all of it without the crate. CC-BY-4.0. It is not a release of reference data.

## Build prompt

> In crate `fid-rdl`, module `release`, without file I/O: `RdlRelease` with private fields; `freeze(name, ids, store)` that sorts, removes repeats, refuses tier B (`blind_not_allowed`), missing IDs (`dataset_not_found`) and open cross-checks (`cross_check_open`); `canonical_bytes`, the RFC 8785 JSON of `{members: [{digest, id}], name, schema, suite_digest}` with `suite_digest` = SHA-256 over the canonical `{members, name, schema}`; `from_json` that accepts only these bytes; `members_digest`; `open_record(id, bytes)` and `check_input(input, bytes)` against the digests, where `open_record` also refuses a record with another ID or an open cross-check; `parse_selection` (one ID per line, at most 100 000). Names are `rdl-release-<semver>` without build metadata.
> Tests with `fixtures/rdl/freeze/`: file equal to the byte, order of the selection, error paths, every kind of change to a release file, records and inputs changed or swapped. No panics, no `unwrap`.

## Open questions

- **No release of reference data exists yet.** Freezing one is for a human maintainer (REQ-UNC.RDL.FREEZE-004). The fixture has the name `rdl-release-0.0.0-fixture.1` and is none.
- `KRN.MAN.MANI.SCHEMA` has a `reference_results_digest` next to the `reference_suite_digest`, and `KRN.MAN.MANI.GEN` reads it as `results_digest` from the release file (marked there as an assumption). A release has no such field: the reference results are in the records, so `suite_digest` covers them. It cannot stand for the answers of the kernel either, because the core is compiled into the artifact that gives them. To settle in those nodes: drop the field, or set it to the suite digest. Until then `fid-manifest-gen core` cannot read a frozen release.
- **Names on other pages.** `UNC.RDL.AST` uses `rdl-release-mini`, and `KRN.LSQ.AXIS.CYL`, `KRN.LSQ.AXIS.CONE`, `KRN.MZ.LIN.FLAT`, `KRN.MZ.RND.CIRC`, `KRN.MZ.RND.CYL`, `KRN.MZ.RND.SPH` and `KRN.MZ.VOR` name releases `rdl/tracim-gauss-v0` or `rdl/tracim-cheb-v0`. The grammar here refuses all of them; those pages need names such as `rdl-release-0.0.0-mini`.
- Maintainer waiver 2026-12-16 (AGENTS rule 1), by the maintainer's agent under the standing delegation of such decisions: this node, the split of its parent and the line of the parent in the table of `UNC.RDL` came in the PR with the code, because the parent was a single leaf that mixed the data with commands that cannot be built yet.

## Children

_Leaf: none._
