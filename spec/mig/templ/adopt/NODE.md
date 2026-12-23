---
id: MIG.TEMPL.ADOPT
title: Provenance and adoption of form maps
level: 3
parent: MIG.TEMPL
kind: feature
status: leaf
phase: P1a
size: S
owners: []
claimed_by:
built_in: [fid-mig]
built_pr: 930
satisfies: [REQ-MIG.TEMPL-005]
covers: []
depends_on: [MIG.TEMPL.MAP, CORE.BUS.PRIN, CORE.JRN.CANON]
side_effect: W2
determinism: D0
cli: [fid migrate adopt-form-map]
mcp: [migrate_adopt_form_map]
journal: [migrate.adopt_form_map@1]
updated: 2026-11-17
---

# MIG.TEMPL.ADOPT: Provenance and adoption of form maps

## Purpose

A form map drafted or changed by an agent or a script is `proposed`; it cannot fill a release-labelled form or be used by a released report until it is adopted with `migrate.adopt_form_map@1`. Anybody may adopt, also who proposed it (D-072): the step binds the digest of what was looked at, and waits for nobody. The record says who adopted which exact digest and what they are; any later change by an agent returns the form map to `proposed`.

## Scope

**In:**
- Provenance states for form maps: `human`, `proposed`, `adopted`
- `migrate.adopt_form_map@1` (W2): adopt a form-map template version by digest, bringing it from the agent branch to the working branch
- `form_map_release_block(template_version)` query used by `MIG.TEMPL.FILL` and by RPT release checks

**Out:**
- Creating form maps (owned by `MIG.TEMPL.MAP`)
- Branch promotion mechanics (owned by `CORE.JRN.BR`) and principals (owned by `CORE.BUS.PRIN`)

## Requirements

- **REQ-MIG.TEMPL.ADOPT-001** When `migrate.adopt_form_map@1` runs with a template version and its expected form-map digest, the system shall set the form map's provenance to `adopted` with the adopter, their principal kind, the time and the digest, and store it as a version of the working state of the branch of the call.
- **REQ-MIG.TEMPL.ADOPT-002** The provenance shall name the principal kind of whoever proposed and whoever adopted as the bus knows it, and shall never call a caller that is no person `human`.
- **REQ-MIG.TEMPL.ADOPT-003** If the expected digest differs from the form map's current digest, then the command shall fail with `digest_mismatch` and journal nothing.
- **REQ-MIG.TEMPL.ADOPT-004** When a principal that is no person modifies an `adopted` or `human` form map, the new version's provenance shall be `proposed`.
- **REQ-MIG.TEMPL.ADOPT-005** When `form_map_release_block` is queried, it shall return the template version and reason `proposed` for a `proposed` form map, and nothing otherwise.

## Acceptance criteria

- **AC-1** Given fixture `fixtures/mig/templ/adopt/agent-draft/` (a form map created by `agent-1`), when human `qa-1` runs `fid migrate adopt-form-map --template <v> --expected-digest <d>`, then the form map is `adopted` by `qa-1` on the working branch and the release block is empty.
- **AC-2** Given the same, when `agent-1` or a script runs the command, then the form map is `adopted` by it with the kind `agent` or `script`, and it can fill a release-labelled form.
- **AC-3** (error path) Given a stale digest, then it fails with `digest_mismatch`.
- **AC-4** Given AC-1, when `agent-1` edits a binding, then the new version is `proposed` and the release block lists it.
- **AC-5** (replay) Given the journal from AC-1, when replayed in exact mode, then the outcome is `IDENTICAL`.

## Design

- **Registry command(s):** `migrate.adopt_form_map@1`, W2; params `template: TemplateVersionId`, `expected_digest: Sha256`, `note?: UntrustedText`; result `{ provenance, adopted_digest }`.
- **Data structures:** `FormMapProvenance = Human | Proposed { agent, session, kind } | Adopted { by, at, digest, kind }`, stored on the form-map extension block. `kind` is absent in records of earlier versions.
- **Algorithm:** digest check → copy the version to the working state as one journaled change with provenance `adopted`. On which branch the change stands is the business of the bus.
- **Errors:** `digest_mismatch`, `not_proposed`, `template_not_found`.
- **Determinism:** D0.
- **Performance budget:** under 20 ms [unverified until measured].
- **Crate:** `fid-mig` (module `templ::adopt`).

## Test fixtures

`fixtures/mig/templ/adopt/`: small projects with agent-branch form maps produced by the test harness, CC0-1.0.

## Build prompt

> In crate `fid-mig`, add module `templ::adopt` and register `migrate.adopt_form_map@1` (W2; CLI `fid migrate adopt-form-map`, MCP `migrate_adopt_form_map`). Implement spec node MIG.TEMPL.ADOPT: provenance `Human | Proposed{agent,session,kind} | Adopted{by,at,digest,kind}` on form maps; adoption is open to every principal and requires the current digest (`digest_mismatch`), journals nothing on failure, and brings the version from the agent branch to the working branch as `adopted`; any agent edit yields a `proposed` version; `form_map_release_block` returns proposed versions. Tests for AC-1..AC-5. No `unwrap`/`expect`/`panic`/`unsafe`.

## Open questions

- **D-072 (decided 2026-12-22):** nothing waits for a person. `human_only` is gone from the command, and the kind of the actor is in the record.
- None.

## Children

_Leaf: none._
