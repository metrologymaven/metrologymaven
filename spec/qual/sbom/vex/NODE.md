---
id: QUAL.SBOM.VEX
title: VEX statements, review and publication
level: 3
parent: QUAL.SBOM
kind: task
status: leaf
phase: P1a
size: M
owners: []
claimed_by:
built_in: [fid-xtask]
built_pr: 919
satisfies: [REQ-QUAL.SBOM-005, REQ-QUAL.SBOM-006, REQ-QUAL.SBOM-007]
covers: []
depends_on: []
uses_artifacts: [ECO.REL.SIGN.SBOM]
side_effect: W1
determinism: D0
cli: []
mcp: []
journal: []
updated: 2026-12-17
---

# QUAL.SBOM.VEX: VEX statements, review and publication

## Purpose

Records, for every dependency vulnerability finding, whether the shipped product is affected, in a machine-readable exploitability (VEX) document that is reviewed in PRs and published with each release. It also hands every `affected` finding to the vulnerability process so customers get one advisory stream. The scanner (`QUAL.SBOM.SCAN`) reads the statements this leaf defines.

## Scope

**In:**
- VEX source file `security/vex/statements.toml` (one statement per vulnerability ID and component) and its schema
- Statuses `not_affected`, `affected`, `fixed`, `under_investigation`; justification codes for `not_affected`; reviewer and date fields
- Published format: OpenVEX JSON, version 0.2.0 of its specification, one document per release, generated from the source file
- Check: every finding in a findings file has a statement; `not_affected` carries a justification code, and `not_affected` and `fixed` a reviewer other than the author
- Hand-off: `sbom/affected.json` listing `affected` statements and their triage references; check that each `affected` statement older than 1 working day carries a triage reference
- The VEX library types used by `QUAL.SBOM.SCAN`

**Out** (and which node owns it instead):
- Finding vulnerabilities and the release gate (owned by `QUAL.SBOM.SCAN`)
- Triage, advisories and embargo (owned by `QUAL.VULN.TRIAGE` and `QUAL.VULN.ADVIS`)
- Signing the published document (owned by `ECO.REL.SIGN.CUSTODY` as a release artefact)

## Requirements

- **REQ-QUAL.SBOM.VEX-001** Each VEX statement shall hold vulnerability ID, component package URL, status, timestamp, author, for `not_affected` one justification code from a closed list, and for `affected` an action statement that says what a user should do.
- **REQ-QUAL.SBOM.VEX-002** If a finding in the supplied findings file has no VEX statement for its vulnerability ID and component, then the check shall fail and name the finding.
- **REQ-QUAL.SBOM.VEX-003** If a `not_affected` statement lacks a justification code, or a `not_affected` or `fixed` statement lacks a reviewer or has its author as reviewer, then the check shall fail and name the statement.
- **REQ-QUAL.SBOM.VEX-004** When the publish step runs for a release, the tool shall write one VEX document covering every finding in that release's findings file, and the release workflow shall publish it next to the SBOMs.
- **REQ-QUAL.SBOM.VEX-005** If an `affected` statement is older than 1 working day at the check time and has no triage reference, then the check shall fail and name it [unverified target].
- **REQ-QUAL.SBOM.VEX-006** The tool shall write `sbom/affected.json` listing every `affected` statement with its vulnerability ID, component, first-affected time and triage reference.
- **REQ-QUAL.SBOM.VEX-007** Given the same source file, findings file and check time or release timestamp, the tool shall produce byte-identical outputs.

## Acceptance criteria

- **AC-1** Given fixture `fixtures/qual/sbom/vex/` (`statements.toml` with one statement of each status and one without a finding, `findings.json` with 4 findings, check time `2027-03-02T09:00:00Z`), when `cargo xtask qual vex check --source statements.toml --findings findings.json --now 2027-03-02T09:00:00Z --out out/` runs, then it exits 0 and `out/sbom/affected.json` equals `expected-affected.json`.
- **AC-2** (error path) Given a finding with no statement, then it exits 1 naming the vulnerability ID and component.
- **AC-3** (error path) Given a `not_affected` or `fixed` statement whose reviewer equals its author or is absent, then it exits 1 naming the statement.
- **AC-4** (error path) Given an `affected` statement since Friday 10:00 without triage reference and check time Tuesday 11:00, then it exits 1 and names it; with check time Monday 09:00 it does not name it.
- **AC-5** Given AC-1 inputs, when `qual vex publish --release v1.4.0 --timestamp 2027-03-02T08:00:00Z ...` runs, then `out/sbom/vex.json` equals the golden file, which the fixture script holds to the rules of the OpenVEX 0.2.0 JSON schema.
- **AC-6** (determinism) Given AC-1 and AC-5 run twice, then all outputs are byte-identical.

## Design

- **Registry command(s):** none; repository tools `cargo xtask qual vex check --source <toml> --findings <json> --now <rfc3339> --out <dir>` and `cargo xtask qual vex publish --release <tag> --timestamp <rfc3339> --source <toml> --findings <json> --out <dir>` (both W1, local output root).
- **Data structures:** `Statement { vuln_id, purl, status: NotAffected|Affected|Fixed|UnderInvestigation, justification: Option<Justification>, action: Option<String>, author, reviewer: Option<String>, timestamp, triage_ref: Option<String>, note: Untrusted<String> }`; `Justification` = the five OpenVEX justification codes. `author` and `reviewer` are GitHub account names (1 to 39 letters, digits and `-`, compared without regard to case). The findings file `{ schema: "qual-findings/1", findings }` is owned by `QUAL.SBOM.SCAN`: this node reads only `vuln_id` and `purl` of each finding, ignores the other fields, and refuses a pair that is there twice.
- **Algorithm:** parse; index statements by (vuln_id, purl); check coverage and review rules; working-day age counts Monday to Friday in UTC with no holiday calendar; publish by mapping to OpenVEX with the release tag in the document ID and the release commit time as document timestamp.
- **Time of a statement.** `timestamp` says since when the status holds. For `affected` that is the first-affected time of REQ-006. A timestamp after the check time fails.
- **One version.** The package URL has the version, so after an update of the component its findings need a new look. A statement without a finding is checked by `check` and left out by `publish`.
- **Product.** In the document the release is the product (`pkg:github/metrologymaven/metrologymaven@<tag>`) and the component a part of it.
- **What each command does with a fault.** Both first remove their own file from `--out`, so that an old one cannot outlive a run that fails. `check` writes `sbom/affected.json` also when the statements fail: the vulnerability process needs it most then. `publish` writes nothing when a finding has no statement or its statement fails the review rules. A late triage does not stop it.
- **Clearing a finding.** `qual::vex::clears(statements, key, now)` is true when the statement for the finding says `not_affected` or `fixed` and keeps every review rule at `now`. `QUAL.SBOM.SCAN` takes a critical finding out of its gate only when this function says so; the status alone is not enough.
- **No findings.** The document then has an empty `statements` list, which the OpenVEX JSON schema does not allow (D-066).
- **Time.** Timestamps are `YYYY-MM-DDThh:mm:ssZ`; a leap second (`:60`) is refused.
- **Errors:** `VEX-PARSE`, `VEX-UNCOVERED(vuln, purl)`, `VEX-REVIEW(statement)`, `VEX-TRIAGE-LATE(statement)`, `VEX-IO`. Exit 0; 1 when a finding or statement fails; 2 when an input or output cannot be read or written.
- **Determinism:** D0; the check time is an explicit argument, never the wall clock.
- **Performance budget:** under 1 s for 500 statements.
- **Crate:** `fid-xtask` (module `qual::vex`, also used as a library by `qual::vuln_scan`).

## Test fixtures

`fixtures/qual/sbom/vex/`: one set that passes, from which the tests make the others, with synthetic vulnerability IDs (`TEST-0001`…) and package URLs; golden OpenVEX output; CC-BY-4.0.

## Build prompt

> In `fid-xtask`, add module `qual::vex` with subcommands `qual vex check --source <statements.toml> --findings <findings.json> --now <rfc3339> --out <dir>` and `qual vex publish --release <tag> --timestamp <rfc3339> --source ... --findings ... --out <dir>`. Statement fields: vuln_id, purl, status (not_affected|affected|fixed|under_investigation), justification (closed OpenVEX list, only and always for not_affected), action (only and always for affected), author and reviewer (GitHub account names; reviewer required for not_affected and fixed, must differ from author), timestamp, triage_ref, note (untrusted text). Remove the command's own output first. Export `clears(statements, key, now)` for the scanner. Check: every finding (vuln_id, purl) has a statement; review rules; an `affected` statement older than 1 working day (Mon-Fri, UTC, no holidays) at `--now` must have triage_ref. Write `sbom/affected.json` (canonical JSON, sorted). Publish: one OpenVEX JSON document per release covering every finding, timestamp = release commit time passed in, never the wall clock. Expose the types as a library for `qual::vuln_scan`. Exit 0/1/2; no panics, deny unwrap/expect, BTreeMap only. Tests: AC-1..AC-6 of spec node QUAL.SBOM.VEX.

## Open questions

- `fixed` opens the release gate like `not_affected` does, although the version of the component is one that the database calls affected (for example because our copy has the fix). So it needs a reviewer too.
- The check shows who is named as reviewer, not that this person looked. For that the PR has to carry the approval of that person; the workflow that compares the two is not built.
- The JSON schema of OpenVEX wants at least one statement, and its text speaks of one or more. A release without findings gets a document with an empty list all the same, which therefore does not validate; D-066 says why and when to revisit. The schema itself is not in this repository; nothing has checked a document with it, and the fixture script applies only some of its rules.
- Partly built: REQ-004 also wants the release workflow to publish the document next to the SBOMs. No workflow or runbook step runs `qual vex publish` or `qual vex check` yet.
- The product is `pkg:github/metrologymaven/metrologymaven@<tag>`, which no SBOM names: the root package of each artefact in `ECO.REL.SIGN.SBOM` has a name, a version and a SHA-256, but no package URL. Tools that apply VEX to an SBOM or an artefact may therefore not match it [unverified tool behaviour]. One product per artefact with its SHA-256, or a package URL on the SBOM's root package, would. Related: a statement covers its component in every artefact, although a justification such as `vulnerable_code_not_in_execute_path` can hold for one binary and not for another.
- `QUAL.SBOM.SCAN` owns `qual-findings/1`. It has to merge findings of two databases into one per vulnerability and component, and keep the primary ID stable, or statements stop matching when a database changes its primary ID.
- Pages that do not fit this one yet: `QUAL.SBOM.SCAN` (REQ-003 and its Design speak of the status alone; `clears` is the rule), `QUAL.EVID.ASSEMBLE` (lists this node as not built), `ECO.REL.SIGN.SBOM` (OpenVEX or CSAF), and the release runbook (no VEX step).
- The triage clock starts at the `timestamp` that the author writes; a new timestamp starts it again, and nothing compares it with the history of the file.
- An `affected` statement with its action lies in a public file and says that the product can be attacked, possibly before an advisory is out. That fits badly with the embargo of `QUAL.VULN` and the private triage item of REQ-QUAL.SBOM-007: such a statement may have to wait for the advisory, or live in a private file until then.
- A second document for the same release would have to raise `version`, which is 1 here. Releases are not changed after publication, so there is no option for it.
- Maintainer waiver 2026-12-16 (AGENTS rule 1), by the maintainer's agent under the standing delegation of such decisions: this page was changed in the PR with the code. In substance: REQ-001 asks for an action statement and REQ-003 covers `fixed`; REQ-007 also names the release timestamp; the document is `sbom/vex.json`, where the release evidence looks for it; the Scope and the Design rules (time of a statement, one version, product, faults, clearing, names, no findings) were added; AC-1 to AC-5 were changed to fit. `release/evidence-members.toml` and the evidence fixtures were changed with it (QUAL.EVID).
- OpenVEX versus CSAF VEX is a leaf-level choice made here as OpenVEX [unverified tool support]; `ECO.REL.SIGN.SBOM` lists both as candidates and should reference this leaf.
- The working-day rule ignores public holidays; maintainers may add a holiday file.

## Children

_Leaf: none._
