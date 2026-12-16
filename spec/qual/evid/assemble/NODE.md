---
id: QUAL.EVID.ASSEMBLE
title: Evidence bundle assembly and completeness gate
level: 3
parent: QUAL.EVID
kind: task
status: leaf
phase: P1a
size: M
owners: []
claimed_by:
built_in: [fid-xtask]
built_pr: 916
satisfies: [REQ-QUAL.EVID-002, REQ-QUAL.EVID-003, REQ-QUAL.EVID-005]
covers: []
depends_on: [QUAL.EVID.LAYOUT]
uses_artifacts: [KRN.MAN.MANI, KRN.MAN.VAL, UNC.ORS.RUN, TRUST.REPLAY.CORPUS, KRN.MAN.XART, UNC.RDL.FREEZE, ECO.REL.SIGN.SBOM, QUAL.SBOM.VEX, QUAL.SBOM.SCAN, QUAL.EVID.IMPACT, QUAL.EVID.ANOM, ECO.REL.PROC.GATES, ECO.REL.PROC.RUNBOOK]
side_effect: W1
determinism: D0
cli: []
mcp: []
journal: []
updated: 2026-12-16
---

# QUAL.EVID.ASSEMBLE: Evidence bundle assembly and completeness gate

## Purpose

The CI step of the release workflow that collects the generated reports of other domains into the evidence bundle, recomputes every digest, writes the unsigned release-evidence statement and the completeness file `evidence/completeness.json` that `ECO.REL.PROC.GATES` gate `qual-evid` reads before the signing approval step. It copies files and never edits or recomputes their content.

## Scope

**In:**
- Member source map `release/evidence-members.toml`: kind, expected input path, producer node, required flag, redistribution class
- Copy into the bundle layout, SHA-256 per member, statement via `QUAL.EVID.LAYOUT`
- Cross-checks: the validation, ORS, XART and corpus reports name the bundled kernel, by the digest of its manifest, of the manifest's core or of its WebAssembly module; the RDL release digest equals the one in the manifest
- Completeness file listing missing, mismatched and restricted members
- Runbook step `evidence-complete` (already in `ECO.REL.PROC.RUNBOOK`) runs this tool

**Out** (and which node owns it instead):
- Producing the members (owned by the producers in `uses_artifacts`)
- Change-impact and anomalies content (owned by `QUAL.EVID.IMPACT`, `QUAL.EVID.ANOM`)
- Blocking the release (owned by `ECO.REL.PROC.GATES`); signing (owned by `ECO.REL.SIGN.CUSTODY`)

## Requirements

- **REQ-QUAL.EVID.ASSEMBLE-001** The member map shall require all eleven member kinds of `QUAL.EVID.LAYOUT` for beta, stable and lts releases.
- **REQ-QUAL.EVID.ASSEMBLE-002** If a required member's input file is absent, then the completeness file shall list it as `missing` and the tool shall exit non-zero.
- **REQ-QUAL.EVID.ASSEMBLE-003** If a report names a kernel other than that of the bundled manifest, or the RDL release digest differs from the manifest's, then the completeness file shall list the member as `mismatched` with both digests.
- **REQ-QUAL.EVID.ASSEMBLE-004** If a member's redistribution class is `restricted`, then the tool shall record its digest and pass status with `published = false` and leave the file out of the public bundle.
- **REQ-QUAL.EVID.ASSEMBLE-005** The tool shall read only files under the given inputs directory, use no clock or network, and produce byte-identical statements and completeness files from identical inputs.

## Acceptance criteria

- **AC-1** Given the inputs of `fixtures/qual/evid/assemble/` (all 11 kinds, consistent digests), when `cargo xtask qual evidence assemble --release v1.4.0 --channel stable --commit <sha> --inputs inputs/ --members release/evidence-members.toml --out out/` runs, then it exits 0, `out/evidence/completeness.json` lists no problems and `out/evidence/statement.json` equals the golden file.
- **AC-2** (error path) Given the inputs without `vex.json`, then it exits 1 and the completeness file lists `vex.json` as missing (matches `ECO.REL.PROC.GATES` fixture `evid-missing-member/`).
- **AC-3** (error path) Given ORS stats that name another manifest digest, then `ors_stats` is `mismatched` with both digests.
- **AC-4** Given `restricted.toml` (validation report class restricted), then the public bundle has no validation report file and the statement lists it with `published = false`.
- **AC-5** (determinism) Given AC-1 run twice on different OSes, then statements are byte-identical.

## Design

- **Registry command(s):** none; repository tool `cargo xtask qual evidence assemble --release <tag> --channel <c> --commit <sha> --inputs <dir> --members <toml> --out <dir>` (W1, local output root).
- **Data structures:** `MemberSpec { kind, input, producer, required, redistribution: Public|Restricted }`; `Completeness { schema: "qual-evid-completeness/1", release, status: complete|incomplete, problems: Vec<{kind, path, problem: Missing|Mismatched, detail}>, restricted: Vec<path> }`.
- **Algorithm:** for each spec, stat and hash; extract `kernel_manifest_digest` fields from reports by a per-kind adapter; compare; copy public files; build statement with the layout library.
- **List of members.** Each entry has `kind`, `input`, `producer`, `required`, `redistribution` (with `omission_reason` and `status` when restricted), and may have `status` (the field of the report that says whether it passed, and its two values) and `names` (fields of the report, and the digest of the manifest that each must equal: `kernel_manifest`, `kernel_core`, `kernel_wasm`, `rdl_suite`). So no field name is built into the tool. A list in which one of the four kinds does not name the kernel, or the validation report or the RDL release does not name the suite digest, is refused. `sbom/*.spdx.json` stands for every file that ends so, at least one if required: there is one SBOM for each download.
- **Output.** `<out>/evidence/` is the bundle: `statement.json` and the members in the folder of their kind. `completeness.json` lies next to them for the gate and is no member. With a problem it is the only file: no statement, nothing to sign. `<out>` has to be new or empty.
- **Completeness file.** `problems` has only what stops the release. Members that are not published are in `restricted`, so a gate need not tell the two apart.
- **Errors:** `ASM-CONFIG`, `ASM-IO`. An unparsable report or an empty file counts as mismatched. Exit 0 complete, 1 incomplete, 2 config.
- **Determinism:** D0.
- **Performance budget:** under 30 s including hashing 2 GB of inputs [unverified].
- **Crate:** `fid-xtask` (module `qual::evid::assemble`).

## Test fixtures

`fixtures/qual/evid/assemble/`: one set of small synthetic reports about the toy kernel, and the expected files of four cases: complete, missing-vex, wrong-kernel, restricted. The tests make the last three from the one set; CC-BY-4.0.

## Build prompt

> In `fid-xtask`, add module `qual::evid::assemble`: `qual evidence assemble --release <tag> --channel <c> --commit <sha> --inputs <dir> --members <evidence-members.toml> --out <dir>`. Member map entries: kind, input path, producer, required, redistribution public|restricted. For each: missing → problem; hash; extract the kernel manifest digest from validation, ORS, XART and replay-corpus reports and the RDL release digest, compare with the bundled kernel manifest, mismatch → problem; restricted → keep digest and pass status, published=false, omit file. Write the bundle, `statement.json` via `fid_qual::evid::layout`, and `evidence/completeness.json` (schema `qual-evid-completeness/1`, canonical JSON, sorted). No clock, no network, read only under --inputs; exit 0/1/2. No panics, deny unwrap/expect. Tests: AC-1..AC-5 of spec node QUAL.EVID.ASSEMBLE.

## Open questions

- The step that exports the issues for `QUAL.EVID.ANOM` must prove that the export is whole: fetch all pages and all states, and compare the number of issues with the number that GitHub gives. The check itself cannot see that issues are missing while its list is empty.
- `UNC.ORS.RUN`, `TRUST.REPLAY.CORPUS`, `QUAL.SBOM.VEX`, `QUAL.SBOM.SCAN` and `QUAL.EVID.IMPACT` are not built. `release/evidence-members.toml` says which file and which field the first two have to write (`kernel_manifest_digest`); change it when they are built otherwise.
- A report that says `fail` does not stop this step: `pass_status` only records it. The XART and vulnerability gates stop the release for theirs. No gate does that yet for a validation report with a failed case (`ECO.REL.PROC.GATES`).
- Maintainer waiver 2026-12-16 (AGENTS rule 1), by the maintainer's agent under the standing delegation of such decisions: this page was changed in the PR with the code. What changed in substance: REQ-003 speaks of the kernel and not of one digest, because the built reports name the WebAssembly module; `restricted` is a list of its own.
- TraCIM report redistribution terms are unverified (also raised in `KRN.MAN.VAL`). The validation report is `public` all the same: it leaves out the numbers of every set that is not named as publishable (REQ-KRN.MAN.VAL.RPT-004), so it holds counts and statuses only.

## Children

_Leaf: none._
