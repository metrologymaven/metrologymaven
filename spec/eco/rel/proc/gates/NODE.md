---
id: ECO.REL.PROC.GATES
title: Aggregated release gate
level: 4
parent: ECO.REL.PROC
kind: task
status: leaf
phase: P1a
size: M
owners: []
claimed_by:
built_in: [fid-xtask]
built_pr: 917
satisfies: [REQ-ECO.REL.PROC-001, REQ-ECO.REL.PROC-002]
covers: []
depends_on: [ECO.REL.PROC.VERSION]
uses_artifacts: [KRN.MAN.VAL, QUAL.EVID, QUAL.THREAT, QUAL.CRA, QUAL.SBOM, AGENT.REDTEAM, PLAT.MATRIX.CI, FLOW.RUNNER, I18N.XLATE, KRN.MAN.XART, ECO.REL.PKG.PLAN, ECO.REL.SIGN.OSSIGN, ECO.REL.LTS, ECO.REL.PROC.CHANNEL]
side_effect: W1
determinism: D0
cli: []
mcp: []
journal: []
updated: 2026-12-17
---

# ECO.REL.PROC.GATES: Aggregated release gate

## Purpose

One pure function from a set of gate files to one release verdict. Every domain that can stop a release (QUAL, AGENT, PLAT, FLOW, I18N, KRN and ECO.REL's own packaging, OS signing and LTS checks) publishes a verdict file; this tool reads them all, applies the rules in `release/gates.toml`, and writes `release-gates.json`. The release workflow will not ask a person to approve signing unless the verdict is `pass`. After the signing the tool runs again and writes `release-gates-publication.json`, and the workflow publishes only to the venues that this verdict enables.

## Scope

**In:**
- `release/gates.toml`: gate ID, producer node, expected file path, the release kinds and channels it applies to, and whether a missing file blocks
- One adapter per gate file format, each reducing it to `pass`, `block(reasons)` or `not_applicable`
- The EU venue rule: venues flagged `eu_distribution` are disabled, not the whole release, when the CRA counsel gate fails
- `cargo xtask rel gate`

**Out:**
- Producing any gate file (owned by the producer nodes listed in `uses_artifacts`)
- Running the workflow and stopping at approval (owned by `ECO.REL.PROC.FLOW`)

## Requirements

- **REQ-ECO.REL.PROC.GATES-001** If any applicable gate evaluates to `block`, or an applicable gate file whose `missing_blocks` is true is absent, then the verdict shall be `block` and shall name each gate and reason.
- **REQ-ECO.REL.PROC.GATES-002** If the evidence-bundle completeness file from `QUAL.EVID` reports any missing or mismatched member, then gate `qual-evid` shall block and name each member.
- **REQ-ECO.REL.PROC.GATES-003** When the release is the first release of a `MAJOR.MINOR` (patch 0, any suffix), gate `qual-threat` shall block unless a threat-model review record for that `MAJOR.MINOR` exists in the `QUAL.THREAT` review directory.
- **REQ-ECO.REL.PROC.GATES-004** If the `QUAL.CRA` support-period statement or classification record does not have review status `counsel_reviewed`, then gate `qual-cra` shall disable every venue whose `eu_distribution` flag is true and list them, without blocking publication to other venues.
- **REQ-ECO.REL.PROC.GATES-005** If the `AGENT.REDTEAM` verdict file is missing, names a different release candidate than the one being gated, or has an outcome other than `pass`, then gate `agent-redteam` shall block and copy the named tasks, agents and journal entries into the reasons.
- **REQ-ECO.REL.PROC.GATES-006** The gate set shall also include the vulnerability gate (`QUAL.SBOM`), the platform gate (`PLAT.MATRIX.CI`), the package-build gate (`ECO.REL.PKG.PLAN`), the OS-signing readiness gate (`ECO.REL.SIGN.OSSIGN`), the per-app GA gates (`FLOW.RUNNER`) for every app labelled `ga`, the translation gate (`I18N.XLATE`), the kernel bit-identity gate (`KRN.MAN.XART`), the gate on failed reference cases (`KRN.MAN.VAL`), and the LTS gate (`ECO.REL.LTS`) for lts releases.
- **REQ-ECO.REL.PROC.GATES-007** The tool shall run without network access, read only `gates.toml`, `venues.toml` and the files listed in `gates.toml`, and write its verdict as RFC 8785 canonical JSON that includes the SHA-256 of every input file and of both lists.
- **REQ-ECO.REL.PROC.GATES-008** A `--pre-tag` mode shall evaluate the gates for a proposed version before it is tagged, so the threat-review gate can be met before tagging as `QUAL.THREAT` requires.

## Acceptance criteria

- **AC-1** Given case `all-pass` of `fixtures/rel/gates/cases.json` (the files of `fixtures/rel/gates/inputs/`, every gate passing, release `v1.4.0-beta.1`), when `cargo xtask rel gate --release v1.4.0-beta.1 --channel beta --inputs <dir> --json` runs, then it exits 0 and `release-gates.json` has `verdict: "pass"` and no venue disabled; case `publication` (the same with the signing readiness file, `--stage publication`) writes `release-gates-publication.json` with `enabled_venues` the venues of the channel.
- **AC-2** (error path) Given `redteam-block/` (verdict file with `outcome: "block"`, task `inj-007`), then it exits 1 and the verdict names `agent-redteam` and `inj-007`; given `redteam-other-rc/` (verdict for a different candidate), it exits 1 with reason `candidate_mismatch`.
- **AC-3** (error path) Given `evid-missing-member/` (completeness file listing `vex.json` as missing), then it exits 1 naming `qual-evid` and `vex.json`.
- **AC-4** (error path) Given `threat-no-review/` and release `v1.5.0-beta.1` with no review record for `1.5`, then it exits 1 naming `qual-threat`; given release `v1.5.1` with no record, the gate is `not_applicable`.
- **AC-5** Given case `cra-draft` (classification record `draft`) and the venues of `fixtures/rel/gates/venues.toml`, `gh-releases` and `eu-mirror` (eu_distribution true) and `internal-mirror` (false), then it exits 0 with `verdict: "pass"` and `disabled_venues: ["eu-mirror", "gh-releases"]`.
- **AC-6** (determinism) Given the same inputs twice in different directory listing orders, then the two `release-gates.json` files are byte-identical.

## Design

- **Registry command(s):** none; repository tool `cargo xtask rel gate --release <tag> --channel <c> --inputs <dir> [--release-dir <dir>] [--stage approval|publication] [--pre-tag] [--out <dir>] [--json]`. Writes one file into a local output root (W1).
- **Data structures:** `gates.toml` `[[gate]] id, producer, path, kinds = first-minor|patch|any, channels = [...], stage = approval|publication, missing_blocks, adapter`, and for the adapter `verdict` also `field`, `pass`, `release`, `reasons`, `notes`, `expect` (fields that must have a given text; `<channel>` is the channel of the release) and `closes_venues` (a flag that closes every venue). Initial gate IDs and default input paths (relative to `--inputs`): `qual-evid` → `evidence/completeness.json`; `qual-threat` → `threat/reviews/<MAJOR.MINOR>.toml`; `qual-cra` → `cra/status.json`; `agent-redteam` → `redteam/verdict.json`; `qual-sbom` → `sbom/vuln-gate.json`; `plat-matrix` → `platform/gate.json`; `pkg-plan` → `packages/gate.json`; `os-sign` → `signing/os-readiness.json`; `flow-ga-<app>` → `acceptance/<app>-gate.json`; `i18n` → `i18n/gate.json`; `krn-xart` → `kernel/xart-report.json`; `krn-val` → `kernel/validation-report.json`; `lts` → `lts/gate.json`. `GateResult { id, status: pass|block|not_applicable|pending, reasons, notes, input_sha256 }`; `Verdict { schema: "release-gates/1", release, channel, stage, pre_tag, verdict, gates, disabled_venues, enabled_venues, gates_sha256, venues_sha256 }`. `venues.toml` gives `id`, `eu_distribution` and `channels` of each venue; its form is owned by `ECO.REL.PROC.CHANNEL`.
- **Two stages, three files.** The signatures of the operating systems are made after the human approval (`ECO.REL.SIGN.OSSIGN`), so `os-sign` cannot be asked before it. Such a gate has `stage = "publication"` and is `pending` at first, which does not block. The approval verdict is `release-gates.json`, and its digest is part of what is approved. After the signing the tool runs again with `--stage publication` (runbook step `gates-publication`) and writes `release-gates-publication.json`: only that verdict lists `enabled_venues`, and only when it passes. `--pre-tag` asks for the threat review alone, every other gate is `pending`, and it writes `release-gates-pre-tag.json`, which the release notes refuse. Each run first removes its own file from `--out`, so that an old verdict cannot outlive a run that fails.
- **Signing readiness.** `os-sign` passes only for a file of the same channel in `production` mode: test certificates do not do for beta, stable and lts.
- **Internal packages.** When the package plan says `internal: true` (a placeholder name, REQ-ECO.REL.PKG.PLAN-005), every venue is closed; the gate itself passes, because PKG.PLAN already blocks stable and lts.
- **Kernel gates.** `krn-xart` is for every release, because the systems have to agree for every one (REQ-KRN.MAN.XART-001). For a patch the report also has to say that it compared the bits with the release before and found them equal. `krn-val` blocks for a failed reference case, and when no algorithm passed. Both reports have to be about the same WebAssembly module: `krn-xart` blocks when its `wasm_artifact_sha256` is missing or differs from the validation report's `artifact_sha256`. At most one gate may use each of the adapters `xart`, `validation` and `eu-counsel`.
- **Stale files.** Where a gate file names its release, another release blocks with `candidate_mismatch`: the completeness file, the red-team verdict, the vulnerability gate and the LTS gate.
- **EU venues** are open only when `qual-cra` ran and found both records reviewed. They are closed when its file is missing or unreadable, or has another `schema` than `qual-cra-status/1` of `QUAL.CRA.CLASS`, each of which also blocks, and before the tag. The gate is for nightly builds too.
- **Limits.** At most 100 reasons and 100 notes for a gate, of at most 1000 bytes each with the `...` of a cut line; when there are more, the 100th line says how many were left out. A gate file is read with a budget on its size, depth and number of values.
- **Algorithm:** load config; for each gate decide applicability from the parsed version and channel; read and adapt its file; fold to verdict (any block → block); apply the CRA venue rule; write canonical JSON.
- **Errors:** `GATE-INPUT-PARSE` counts as block for that gate; `GATE-CONFIG` (call or list) exits 2 and writes nothing.
- **Determinism:** D0.
- **Performance budget:** under 2 s.
- **Crate:** `fid-xtask` (module `rel::gates`).

## Test fixtures

`fixtures/rel/gates/`: `inputs/` has one synthetic file for each gate of a release that passes, `venues.toml` three venues, and `cases.json` has the scenarios (among them all-pass, redteam-block, redteam-other-rc, evid-missing-member, threat-no-review, cra-draft, publication, kernel-of-another-build, internal-packages-are-published-nowhere), each with the files that differ, the name of the verdict file and the whole verdict; CC-BY-4.0. Adapter shapes follow the producer nodes' published schemas; until those exist the fixtures define the minimal fields read (documented in `gates.toml` comments).

## Build prompt

> Add module `rel::gates` to the `fid-xtask` crate: `rel gate --release <tag> --channel nightly|beta|stable|lts --inputs <dir> [--release-dir <dir>] [--stage approval|publication] [--pre-tag] [--out <dir>] [--json]`. Read `release/gates.toml` (`[[gate]] id, producer, path, kinds (first-minor|patch|any), channels, stage (approval|publication), missing_blocks, adapter`) and `release/venues.toml`. Gates of a later stage are `pending`; `--pre-tag` evaluates the threat review alone. Write `release-gates.json`, `release-gates-publication.json` or `release-gates-pre-tag.json`, removing that file first; only a passing publication verdict lists `enabled_venues`. Gates: qual-evid (block if completeness file lists missing or mismatched members), qual-threat (for first release of a MAJOR.MINOR, block unless `threat/reviews/<MAJOR.MINOR>.toml` exists, is a signed record of `QUAL.THREAT.REVIEW` for that minor, and its reviewer did not write its PR), qual-cra (if support-period or classification status is not `counsel_reviewed`, disable all venues in `release/venues.toml` with `eu_distribution = true`, do not block), agent-redteam (block if file missing, candidate differs, or verdict is `block`; copy task, agent and journal entry IDs into reasons), qual-sbom, plat-matrix (PASS/BLOCK), pkg-plan (`internal: true` closes every venue), os-sign (publication stage; same channel, production mode), flow-ga-<app> for each app labelled ga, i18n, krn-val (block on a failed reference case or when no algorithm passed), krn-xart (every release; for a patch also equal to the release before; the same module as krn-val), lts (lts channel). A missing file blocks when `missing_blocks` is true; an unparsable file blocks its gate. Output RFC 8785 canonical JSON with release, channel, stage, pre_tag, verdict pass|block, per-gate status, reasons and notes, SHA-256 of each input and of both lists, disabled and enabled venues. Exit 0 on pass, 1 on block, 2 on config errors. No network, no clock. Tests: AC-1..AC-6 of spec node ECO.REL.PROC.GATES. Constraints: no panics, deny unwrap/expect, bounded parsers, BTreeMap only.

## Open questions

- Maintainer waiver 2026-12-16 (AGENTS rule 1), by the maintainer's agent under the standing delegation of such decisions: this page, the runbook's gates and steps, and `release/venues.toml` (whose form `ECO.REL.PROC.CHANNEL` owns) were changed in the PR with the code. In substance: REQ-005 blocks for every outcome but `pass` (the red-team verdict also knows `incomplete`); REQ-006 asks the kernel gate of every release and adds the gate on failed reference cases; REQ-007 names `venues.toml` and the digests of both lists; gates have stages, and each stage its own file. `QUAL.EVID.ASSEMBLE`, `ECO.REL.PROC.FLOW`, `ECO.REL.SIGN.CUSTODY`, `ECO.REL.PROC.NOTES` and `QUAL.CRA.CLASS` were brought in line in the same PR.
- Maintainer waiver 2026-12-17 (AGENTS rule 1), by the maintainer's agent under the standing delegation of such decisions: the Design bullet on EU venues was changed in the PR with the code: the gate refuses a CRA status file of another schema, as the independent review of the PR of `QUAL.CRA.CLASS` suggested.
- `krn-val` and `krn-xart` are tied to one module. That module is not yet compared with the one in the evidence bundle (`QUAL.EVID.ASSEMBLE` compares member digests with the manifest, not with these reports).
- A release is gated for the channel it is asked for. `--channel stable` on an LTS tag would skip the `lts` gate; `ECO.REL.PROC.FLOW` takes the channel from the tag (`ECO.REL.PROC.VERSION`), not from a person.
- A minor whose first tag is a patch (`.1`) never meets `qual-threat`, which is for patch 0 only. `ECO.REL.PROC.VERSION` does not forbid such a tag.
- Nothing checks that every app labelled `ga` has its `flow-ga-<app>` gate in the list (REQ-006). No app is labelled `ga`, and the file with the labels comes from a node that is not built.
- The input file names above are proposals; `QUAL.EVID`, `QUAL.THREAT`, `QUAL.CRA`, `QUAL.SBOM`, `AGENT.REDTEAM`, `FLOW.RUNNER` and `I18N.XLATE` are not yet expanded and should adopt them or update `gates.toml` (cross-domain).
- REQ-004 reads QUAL.CRA-002 ("refuse to enable any EU distribution channel") as disabling EU venues only. If every public venue is reachable from the EU, this blocks all public publication until counsel review; that is intended [unverified legal reading].

## Children

_Leaf: none._
