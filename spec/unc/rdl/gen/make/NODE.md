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
- **REQ-UNC.RDL.GEN.MAKE-002** If the oracle disagrees with a record or has no result for it, then no candidate shall be written.
- **REQ-UNC.RDL.GEN.MAKE-003** If the name has no pre-release part, then the program shall refuse it.
- **REQ-UNC.RDL.GEN.MAKE-004** If a file of the draft does not have the digest in its name, then no candidate shall be written.
- **REQ-UNC.RDL.GEN.MAKE-005** The cross-check script shall compute its reference values from its own points, and fail if these are not the points of the record to the last digit.

## Acceptance criteria

- **AC-1** Given seed 1, one case of each null-space family and of each arc of `ls.cylinder.partial`, and `fixtures/rdl/gen/make/oracle.json`, when the two steps run, then the release directory equals `fixtures/rdl/gen/make/release/` to the byte.
- **AC-2** (error path) Given an oracle file with one changed value, with a missing record, or with the ID of the generator, then `oracle_disagreement`, `oracle_missing` or `oracle_not_independent`, and nothing is written.
- **AC-3** (error path) Given the name `rdl-release-0.1.0`, a directory that is not empty, or an unknown family, then the program refuses.
- **AC-4** (error path) Given a draft in which a record or a list of points was changed, then the program refuses and names the file.
- **AC-5** Given the records of the fixture, when `cross_check.py` runs, then it writes `oracle.json` to the byte; given a record with other points, or of a family without an oracle, then it fails.

## Design

- **Three steps, two languages.** `fid-rdl-make draft`, then `cross_check.py`, then `fid-rdl-make candidate`. The oracle reads only the directory of the draft, and the program reads only the result file. Neither calls the other.
- **What is independent.** The oracle is Python with decimal numbers of 130 digits. It has its own random numbers, points, derivatives (finite differences) and solver, and takes from a record only the ID, the family and the digest of the points. The generator is Rust with binary numbers of 256 bits and analytic derivatives. Both follow the same spec pages, so a mistake in a page would be in both.
- **Oracle ID:** `rdl-oracle.null-space-decimal`. It names the script in this repository.
- **Names:** only with a pre-release part, such as `rdl-release-0.1.0-draft.1`. So an agent or a CI job can make candidates, and none of them can be taken for a release.
- **Errors:** those of `XCHECK` and `UNC.RDL.FREEZE.SET`, and file errors with the path. The program returns 1 if the work fails and 2 for a wrong command line.
- **Files:** a step writes only into an empty or new directory, the release file last. So a directory without a release file is not complete.
- **Determinism:** D0.
- **Crate:** `fid-rdl-gen`, module `make` and the program `fid-rdl-make`. The program runs on the build hosts, so its tests do not run on wasm32.

## Test fixtures

`fixtures/rdl/gen/make/`: the results of the oracle and the candidate made with them, 11 cases. CC-BY-4.0. It is not a release of reference data.

## Build prompt

> In crate `fid-rdl-gen`, module `make`: `generate(seed, cases, families)` over all families of `ls`, `geom` and `stress`; `write_draft(dir, cases)` with `records/<hex>.json` and `inputs/<hex>` of `UNC.RDL.FREEZE.SET`; `candidate(draft, oracle, name)` that checks every file against the digest in its name, enters the cross-checks with `finalize_rdl_datasets(require_all = true)` and freezes the records, only under a name with a pre-release part; `Candidate::write`. The program `fid-rdl-make` offers both. `tools/rdl/cross_check.py` makes each case again with the Python oracles of `fixtures/rdl/gen/`, compares the digest of the points and writes `oracle-result/v1`.
> Tests AC-1 to AC-5. No panics, no `unwrap`.

## Open questions

- **The record has no version of the oracle.** REQ-UNC.RDL.GEN-003 asks for ID, version and agreement, but `rdl-dataset/v1` (`UNC.RDL.FORMAT`) has only the ID, so `XCHECK` drops the version there. It is in the result file. The format needs a field for it before the first real release.
- **Where the oracle is.** `UNC.RDL.GEN` and `XCHECK` speak of an external repository `fiducial-oracles` with mpmath. It does not exist. The oracles are scripts in this repository that use only the standard library. They are outside the crates and share no code with them.
- Maintainer waiver 2026-12-16 (AGENTS rule 1), by the maintainer's agent under the standing delegation of such decisions: this node came in the PR with the code, because the parent had no node for the step between its leaves and a release.

## Children

_Leaf: none._
