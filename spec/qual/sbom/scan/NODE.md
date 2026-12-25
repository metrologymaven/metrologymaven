---
id: QUAL.SBOM.SCAN
title: Dependency vulnerability scan and release gate
level: 3
parent: QUAL.SBOM
kind: task
status: leaf
phase: P1a
size: M
owners: []
claimed_by:
built_in: [fid-xtask]
built_pr: 920
satisfies: [REQ-QUAL.SBOM-003, REQ-QUAL.SBOM-004, REQ-QUAL.SBOM-008]
covers: []
depends_on: [QUAL.SBOM.VEX]
uses_artifacts: [ECO.REL.SIGN.SBOM, ECO.CI.WF.CALL, ECO.REL.PROC.GATES]
side_effect: W1
determinism: D0
cli: []
mcp: []
journal: []
updated: 2026-12-17
---

# QUAL.SBOM.SCAN: Dependency vulnerability scan and release gate

## Purpose

Matches every SBOM component against an offline mirror of a public advisory database on PRs that change a lockfile, nightly and on every release candidate, and writes the vulnerability gate file that `ECO.REL.PROC.GATES` reads. The gate fails a release with a critical finding not cleared by VEX, and fails rather than passes when the database snapshot is stale.

## Scope

**In:**
- Matcher from SPDX package URLs and versions to advisory affected ranges in an OSV-format database snapshot [unverified format coverage]
- Database snapshot metadata: source, snapshot time, digest
- Modes `pr`, `nightly`, `release` and their triggers, as a workflow file calling ECO's reusable workflows
- Severity banding: critical when CVSS base score is 9.0 or higher, or the database's own critical band when no score is given
- Gate file `sbom/vuln-gate.json` and findings file `sbom/findings.json`
- Freshness rule: release mode fails when the snapshot is older than 24 hours at the given check time or cannot be loaded

**Out** (and which node owns it instead):
- VEX statements and their review (owned by `QUAL.SBOM.VEX`)
- SBOM completeness (owned by `QUAL.SBOM.COMPLETE`)
- Folding the gate into the release verdict (owned by `ECO.REL.PROC.GATES`)
- Mirroring the database into CI (CI infrastructure in `ECO.CI.WF`; this leaf only reads the snapshot directory)

## Requirements

- **REQ-QUAL.SBOM.SCAN-001** The workflow file shall run the scan in `pr` mode on every PR that changes a `Cargo.lock` or `native-components.toml`, in `nightly` mode once a day on the default branch, and in `release` mode on every release candidate.
- **REQ-QUAL.SBOM.SCAN-002** When the scan runs, the tool shall report every component whose version falls in an advisory's affected range, with vulnerability ID, aliases, component package URL, severity band and score.
- **REQ-QUAL.SBOM.SCAN-003** If, in `release` mode, any finding has band `critical` and no VEX statement that clears it by the rules of `QUAL.SBOM.VEX` (status `not_affected` or `fixed`, and every review rule kept), then the gate file shall have verdict `block` and name each such finding.
- **REQ-QUAL.SBOM.SCAN-004** If, in `release` mode, the database snapshot cannot be loaded or its snapshot time is more than 24 hours before the check time, then the gate verdict shall be `block` with reason `db_stale` or `db_unavailable`.
- **REQ-QUAL.SBOM.SCAN-005** In `pr` and `nightly` modes, the tool shall exit non-zero on a new critical finding without a clearing VEX statement, and shall never write a release gate file.
- **REQ-QUAL.SBOM.SCAN-006** The gate file shall record the release candidate, the database source, snapshot time and SHA-256, the SBOM digests scanned and the VEX source digest.
- **REQ-QUAL.SBOM.SCAN-007** The tool shall make no network request; it shall read the database only from the given snapshot directory.

## Acceptance criteria

- **AC-1** Given fixture `fixtures/qual/sbom/scan/clean/` (2 SBOMs, a synthetic OSV snapshot of 6 advisories taken 2027-03-02T06:00Z, VEX file), when `cargo xtask qual vuln-scan --mode release --rc v1.4.0-beta.1 --inputs clean/ --now 2027-03-02T09:00:00Z --out out/` runs, then it exits 0 and `out/sbom/vuln-gate.json` has verdict `pass` and equals the golden file.
- **AC-2** (error path) Given `critical-open/` (component in the range of a CVSS 9.8 advisory, VEX `under_investigation`), then verdict is `block` naming the finding; after changing the statement to `not_affected` with justification and reviewer, verdict is `pass`.
- **AC-3** (error path) Given `clean/` with `--now 2027-03-03T07:00:00Z` (25 h after snapshot), then verdict is `block` with reason `db_stale`.
- **AC-4** (error path) Given an empty snapshot directory, or one whose files do not have the digest that `db/meta.json` gives, then verdict is `block` with reason `db_unavailable`.
- **AC-5** Given `critical-open/` in `--mode pr`, then the tool exits 1 and no `vuln-gate.json` is written.
- **AC-6** Given the `ECO.REL.PROC.GATES` fixture adapter for `qual-sbom`, when it reads AC-1's and AC-2's gate files, then it reports `pass` and `block` respectively.
- **AC-7** (offline) Given AC-1 run in a sandbox without network, then it passes identically.

## Design

- **Registry command(s):** none; repository tool `cargo xtask qual vuln-scan --mode pr|nightly|release [--rc <tag>] --inputs <dir> --now <rfc3339> --out <dir>` (W1, local output root). `--rc` is the tag of the release candidate in the form of `ECO.REL.PROC.VERSION` (a beta, or the release itself); `--mode release` is for every tag, nightly ones too, because the release gate `qual-sbom` reads the file for every channel. Workflow `ci/qual/vuln-scan.yml` calls the reusable workflows of `ECO.CI.WF.CALL` (not built, see Open questions).
- **Inputs** below `--inputs`: `sbom/*.spdx.json` (SPDX 2.3, from `rel sbom`), `vex/statements.toml` (`qual::vex`), and `db/`: one OSV file for each advisory and `db/meta.json` `{schema: "qual-advisory-db/1", source, snapshot_time, sha256}`, where `sha256` is the digest of the lines `<sha256 of the file>  <name>\n` of every advisory file (`*.json` in `db/` itself, other files and sub-folders are not read) sorted by the bytes of the name (`LC_ALL=C`), as `sha256sum` writes them. A database whose files do not have that digest counts for nothing. `snapshot_time` is `YYYY-MM-DDThh:mm:ssZ` exactly; another form, two files with one advisory ID, or a file that cannot be read makes the whole database unavailable.
- **Data structures:** `SnapshotMeta { source, snapshot_time, sha256 }` from `db/meta.json`; `Finding` (here; `qual::vex` reads only `vuln_id` and `purl` of `qual-findings/1`); `GateFile { schema: "qual-sbom-gate/1", rc, checked_at, verdict: pass|block, reasons, findings, db: SnapshotMeta, sbom_sha256: Vec, vex_sha256, unscanned }`; `db` is left out when no database could be read. `findings.json` has schema `qual-findings/1` and each finding `{vuln_id, purl, aliases, severity, score?, unclear, source_db, vex_status?}`; `qual vex check` reads it. `unscanned` lists the components that no database of this scan can know: a package URL of another type than `cargo`, a `cargo` package URL that names another repository, and a package without a package URL that is not the download itself. The release gate copies the list into its notes; it does not block. Crates of this repository (package URLs with this repository's `repository_url`) are skipped. `rel sbom` writes a crate from git or of another registry as a plain crates.io package URL, so such a crate is matched as a crates.io crate, which errs on the safe side. `checked_at` is `--now`.
- **Algorithm:** load SBOM packages (purl, version); load advisories, index by ecosystem and package name (crates.io names compared without case and with `_` as `-`); evaluate `versions` and `SEMVER` ranges per the pseudocode of the OSV schema (`introduced`, `fixed`, `last_affected`, `limit`; `0` is the first version; SemVer 2.0.0 precedence); a range of another type, or a version that is no SemVer, gives an `unclear` finding, which counts as affected; an advisory with `withdrawn` is skipped; band severity is the worse of the band of the highest CVSS 3.0/3.1 base score (formula of CVSS 3.1, section 7.1 and Appendix A, by multiplication) and the database's label (`database_specific.severity`), else `unknown`; an `ECOSYSTEM` range of crates.io is read as SemVer, since crates.io versions are SemVer; an `affected` entry without a package (about a git repository alone) is left out; an entry with a package and neither ranges nor versions is `unclear`, where the OSV pseudocode would say not affected; a score that cannot be read (CVSS 2 or 4) without a label counts as critical; join with VEX (a finding leaves the gate only when `qual::vex::clears` says so, which joins the status with every review rule; `vex_status` is shown only for a statement that keeps the review rules); apply mode rules; write canonical JSON sorted by (vuln_id, purl).
- **Errors:** `SCAN-SBOM-PARSE`, `SCAN-DB-UNAVAILABLE` (in release mode the gate file then says `db_unavailable`; in the other modes exit 2), `SCAN-RANGE(advisory)` (a note: the range counts as affected and is reported), `SCAN-CONFIG`, `SCAN-IO`. A stale database is the reason `db_stale` in release mode and a note in the others. Exit 0 pass, 1 block or open critical, 2 bad call or unreadable input. Each run first removes `sbom/vuln-gate.json` and `sbom/findings.json` from `--out`.
- **Determinism:** D0; check time explicit.
- **Performance budget:** under 30 s for 5,000 components against a full-size snapshot [unverified].
- **Crate:** `fid-xtask` (module `qual::vuln_scan`).

## Test fixtures

`fixtures/qual/sbom/scan/{clean,critical-open}/` with synthetic OSV advisories (`TEST-` IDs, invented package names) and SPDX documents; CC-BY-4.0. No real advisory data is committed.

## Build prompt

> In `fid-xtask`, add module `qual::vuln_scan`: `qual vuln-scan --mode pr|nightly|release [--rc <tag>] --inputs <dir> --now <rfc3339> --out <dir>`. Inputs: SPDX 2.3 SBOMs, an OSV-format advisory snapshot directory with `db/meta.json` (source, snapshot_time, sha256), and the VEX source (`qual::vex` types). Match components by purl ecosystem, name and version ranges; band severity (critical = CVSS base ≥ 9.0, else the database's critical label). Release mode writes `sbom/vuln-gate.json` (canonical JSON, schema `qual-sbom-gate/1`) with verdict block when any critical finding lacks VEX `not_affected` or `fixed`, or when the snapshot is missing or older than 24 h at `--now`; also write `sbom/findings.json`. PR and nightly modes exit 1 on uncleared critical findings and never write the gate file. No network at all. Add `ci/qual/vuln-scan.yml` triggering on lockfile or native-component changes, nightly, and release candidates, using ECO's reusable workflows. No panics, deny unwrap/expect, BTreeMap only. Tests: AC-1..AC-7 of spec node QUAL.SBOM.SCAN.

## Open questions

- Maintainer waiver 2026-12-16 (AGENTS rule 1), by the maintainer's agent under the standing delegation of such decisions: this page was changed in the PR with the code. In substance: the tag of AC-1 is a beta, since `ECO.REL.PROC.VERSION` has no `-rc` suffix; REQ-003 names the review rules of `QUAL.SBOM.VEX` besides the status; the Design names the inputs, the database digest and its order, `unscanned`, `checked_at`, the severity rule, `ECOSYSTEM` ranges of crates.io, entries without a package, and the rules for withdrawn advisories, unreadable ranges and scores. `release/gates.toml` (which now also copies `unscanned` into the notes of gate `qual-sbom`), `release/evidence-members.toml`, `release/runbook.toml` and their rendered files and fixtures were changed with it.
- REQ-001 is not met: there is no `ci/qual/vuln-scan.yml`, because there is no copy of an advisory database to give it (mirroring is `ECO.CI.WF`). Until there is, the release gate `qual-sbom` blocks every release, since its file is missing.
- REQ-005 says a *new* critical finding. The tool fails on every critical finding without a clearing statement, whether it is new or not: an old one has had the time for a statement.
- Withdrawn advisories are skipped, which the OSV schema does not say.
- CVSS 4.0 scores are not computed (a table of 270 groups, not a formula). Such an advisory is critical unless the database gives a label.

- The advisory database (for example the OSV data for crates.io) and how CI mirrors it for air-gapped builds are unverified. This page calls the mirror CI infrastructure (`ECO.CI.WF`), but no page of `ECO.CI` speaks of an advisory database: the thing that the gate waits for has no owner yet. Whether real OSV records of crates.io use `ECOSYSTEM` or `SEMVER` ranges, and which other fields they carry, is unverified.
- Not matched against any database: vendored crates (for example `vendor/fid-clarabel/crate`, a fork of Clarabel under another name, which the SBOM writes as a crate of this repository) and native components (`native-components.toml`). Both show up in no finding. A later step could map vendored crates to their upstream name and version.
- One finding per advisory ID: a RUSTSEC and a GHSA record of the same CVE give two findings and need two statements (the aliases are shown), and a database that changes the primary ID of a record leaves its statement without a finding. `QUAL.SBOM.VEX` asks for findings merged across databases and stable IDs; that is not done here.
- Severity `unknown` (no score and no label, as many RustSec records) never blocks; such findings depend on the VEX coverage rule (REQ-QUAL.SBOM-005), which no workflow runs yet.
- One record that cannot be read makes the whole database unavailable and stops every release. That fails closed; with real data it may be too strict, and entries of other ecosystems could be skipped with a note instead.
- The release gate checks `rc` and not `checked_at`: a gate file written at the tag still passes a release approved later. `checked_at` is recorded so that the gate or an auditor can judge its age.
- Pages that do not fit this one yet: `QUAL.EVID.ASSEMBLE` lists this node as not built; `QUAL.SBOM.VEX` says that this page's REQ-003 speaks of the status alone, which is no longer so.
- `ECO.REL.PROC.GATES` proposes `sbom/vuln-gate.json`; this leaf adopts that path.

## Children

_Leaf: none._
