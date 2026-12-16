---
id: UNC.RDL.GEN.MAKE
title: From the generator families to a release candidate
level: 4
parent: UNC.RDL.GEN
kind: task
status: leaf
phase: P0
size: S
owners: []
claimed_by:
satisfies: [REQ-UNC.RDL.GEN-001, REQ-UNC.RDL.GEN-003]
covers: []
depends_on: [UNC.RDL.GEN.LSNULL, UNC.RDL.GEN.GEOM, UNC.RDL.GEN.STRESS, UNC.RDL.GEN.XCHECK, UNC.RDL.FREEZE.SET]
side_effect: R1
determinism: D0
cli: []
mcp: []
journal: []
built_in: [fid-rdl-gen]
built_pr: 906
updated: 2026-12-16
---

# UNC.RDL.GEN.MAKE: From the generator families to a release candidate

## Purpose

Makes a directory of reference data that a human maintainer can check and freeze: the cases of the generator families, each with the agreement of an independent oracle, under the digest of one release file.

## Scope

**In:**
- The program `fid-rdl-make` with two steps: `draft` writes the generated records and points, `candidate` enters the cross-checks and writes the release directory of `UNC.RDL.FREEZE.SET`
- `tools/rdl/cross_check.py`, which runs the independent Python oracles on a draft

**Out:**
- Freezing a release (`UNC.RDL.FREEZE.CMD`, human maintainers only)
- The generator families and the comparison with the oracle (`LSNULL`, `GEOM`, `STRESS`, `XCHECK`)
- Minimum-zone families (`MZEQ`), which do not exist yet
- Asking the kernel (`KRN.MAN.VAL.RUN`)

## Requirements

- **REQ-UNC.RDL.GEN.MAKE-001** The same families, seed, number of cases, oracle results and name shall give the same release directory to the byte.
- **REQ-UNC.RDL.GEN.MAKE-002** If the oracle has no result for a record, has one for another record, or differs from a reference value by more than 1e-50 m or rad, then no candidate shall be written.
- **REQ-UNC.RDL.GEN.MAKE-003** If the name does not end with `-candidate.<n>`, then the program shall refuse it.
- **REQ-UNC.RDL.GEN.MAKE-004** The candidate shall contain only records that the program generated itself in the same run.
- **REQ-UNC.RDL.GEN.MAKE-005** The cross-check script shall compute its reference values from its own points, and fail if these are not the points of the record to the last digit.
- **REQ-UNC.RDL.GEN.MAKE-006** If the results of the oracle are not those of the oracle code in this repository, by the version in the file, then no candidate shall be written.

## Acceptance criteria

- **AC-1** Given seed 1, one case of each null-space family and of each arc of `ls.cylinder.partial`, and `fixtures/rdl/gen/make/oracle.json`, when the two steps run, then the release directory equals `fixtures/rdl/gen/make/release/` to the byte.
- **AC-2** (error path) Given an oracle file with one value changed in its ninth digit, then `oracle_disagreement`; changed in its 40th, which is far inside the test uncertainty, then the record is named; with a record missing, then `oracle_missing`; with one more, then the program refuses.
- **AC-3** (error path) Given the name `rdl-release-0.1.0` or `rdl-release-0.1.0-rc.1`, no or 10 000 cases, a directory that is not empty, or an unknown family, then the program refuses.
- **AC-4** (error path) Given an oracle file with another oracle ID or version, then the program refuses it.
- **AC-5** Given the records of the fixture, when `cross_check.py` runs, then it writes `oracle.json` to the byte; given a record with other points, with the ID of another aim, or of a family without an oracle, then it fails.

## Design

- **Three steps, two languages.** `fid-rdl-make draft`, then `cross_check.py`, then `fid-rdl-make candidate`. The oracle reads only the directory of the draft. `candidate` does not read that directory: it makes the records again from the seed, the number of cases and the families, and looks for each in the result file by its digest. So a draft that was changed, forged or not written completely cannot get into a release; its records have other digests, or no result. Neither calls the other.
- **What is independent.** The oracle is Python with decimal numbers of 130 digits. It has its own random numbers, points, derivatives (finite differences) and solver, and takes from a record only the ID, the family and the digest of the points. The generator is Rust with binary numbers of 256 bits and analytic derivatives. Both follow the same spec pages, so a mistake in a page would be in both.
- **What an agreement says.** `XCHECK` compares with the test uncertainty of the record. That is at least the distance from the reference to the solution the case was built around, about 1e-17 to 1e-14, and so says nothing about the 50 digits of the reference. The candidate therefore also needs an agreement to 1e-50 m or rad. The largest difference in 64 cases with seed 1 was 1.1e-55.
- **Oracle ID and version.** `rdl-oracle.null-space-decimal` names the script in this repository. The version is the start of the SHA-256 over the digests of the script and the three oracle files it uses. The program has the same files built in. This catches results of older or other code. It does not stop someone who writes a result file by hand with the right version: whoever freezes a release has to run the oracle.
- **Names:** only `rdl-release-<version>-candidate.<n>`. So an agent or a CI job can make candidates. `UNC.RDL.FREEZE.SET` takes such a name like any other pre-release; `UNC.RDL.FREEZE.CMD` has to refuse to freeze under it, so that the tag always means a candidate.
- **Errors:** those of `XCHECK` and `UNC.RDL.FREEZE.SET`, and file errors with the path. The program returns 1 if the work fails and 2 for a wrong command line, which includes an unknown family, the number of cases and the name.
- **Files:** a step writes only into an empty or new directory, the release file last. So a directory without a release file is not complete.
- **Determinism:** D0.
- **Crate:** `fid-rdl-gen`, module `make` and the program `fid-rdl-make`. The program runs on the build hosts, so its tests do not run on wasm32.

## Test fixtures

`fixtures/rdl/gen/make/`: the results of the oracle and the candidate made with them, 11 cases. CC-BY-4.0. It is not a release of reference data.

## Build prompt

> In crate `fid-rdl-gen`, module `make`: `generate(seed, cases, families)` over all families of `ls`, `geom` and `stress`; `write_draft(dir, cases)` with `records/<hex>.json` and `inputs/<hex>` of `UNC.RDL.FREEZE.SET`; `candidate(cases, oracle, name)` that takes generated cases, refuses results of another oracle ID or version or for other records, enters the cross-checks with `finalize_rdl_datasets(require_all = true)`, refuses a difference above 1e-50 and freezes the records, only under a name that ends with `-candidate.<n>`; `Candidate::write`. The program `fid-rdl-make` offers both. `tools/rdl/cross_check.py` makes each case again with the Python oracles of `fixtures/rdl/gen/`, compares the digest of the points and writes `oracle-result/v1`.
> Tests AC-1 to AC-5. No panics, no `unwrap`.

## Open questions

- **The record has no version of the oracle,** so REQ-UNC.RDL.GEN-003 is met only in part. It asks for ID, version and agreement, but `rdl-dataset/v1` (`UNC.RDL.FORMAT`) has only the ID, so `XCHECK` drops the version there. It is in the result file. The format needs a field for it before the first real release.
- **Where the oracle is.** `UNC.RDL.GEN` and `XCHECK` speak of an external repository `fiducial-oracles` with mpmath. It does not exist. The oracles are scripts in this repository that use only the standard library. They are outside the crates and share no code with them.
- Maintainer waiver 2026-12-16 (AGENTS rule 1), by the maintainer's agent under the standing delegation of such decisions: this node came in the PR with the code, because the parent had no node for the step between its leaves and a release.

## Children

_Leaf: none._
