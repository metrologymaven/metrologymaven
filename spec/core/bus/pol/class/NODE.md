---
id: CORE.BUS.POL.CLASS
title: Class, principal and human-only matrix
level: 4
parent: CORE.BUS.POL
kind: task
status: leaf
phase: P0
size: S
owners: []
claimed_by:
built_in: [fid-bus]
built_pr: 280
satisfies: [REQ-CORE.BUS.POL-001, REQ-CORE.BUS.POL-009]
covers: []
depends_on: [CORE.REG.DEF, CORE.BUS.PRIN, CORE.BUS.PIPE.ERR]
side_effect: R0
determinism: D0
cli: []
mcp: []
journal: []
updated: 2026-12-22
---

# CORE.BUS.POL.CLASS: Class, principal and human-only matrix

## Purpose

The first check of the authorise stage: a fixed table from (principal kind, side-effect class, `human_only` flag) to allow or refuse. The class says what a command does, not who may call it (D-072): a person, a script and an agent may take the same steps, but only a person signs (S1) or releases motion (M1), and only the administrator of the computer changes what the administrator decides.

## Scope

**In:** the class matrix; `human_only`; the cancel-other-principal's-job rule as a policy hook used by `job.cancel_job@1`; refusal reasons.
**Out:** projection and pending requests (`CORE.BUS.POL.PROJ`); file handles (`CORE.BUS.POL.FS`); X1 approval (`CORE.BUS.POL.EGRESS`); motion release (`CMM`); the cancel command itself (`CORE.JOB.CMD`).

## Requirements

- **REQ-CORE.BUS.POL.CLASS-001** If an `agent` or `script` principal invokes an M1 or S1 command, a command that changes what only the administrator of the computer decides (D-101, D-112), or one that records the consent of a person, then the bus shall return `policy` with reason `class_forbidden` and commit nothing.
- **REQ-CORE.BUS.POL.CLASS-002** When an `agent` or `script` principal invokes any other command, the class check shall let it pass, whatever the class and whatever `human_only` says (D-072).
- **REQ-CORE.BUS.POL.CLASS-003** If a `service`, `device` or `system` principal invokes an M1, S1, W3 or A0 command, then the bus shall return `policy` with reason `class_forbidden`, and for any other command whose definition has `human_only: true` reason `human_only`.
- **REQ-CORE.BUS.POL.CLASS-004** If a `service`, `device` or `system` principal cancels a job whose recorded principal is another one, then the bus shall return `policy` with reason `not_job_owner`; a person, a script and an agent may cancel any job.
- **REQ-CORE.BUS.POL.CLASS-005** The matrix shall be a total function over every combination of principal kind, side-effect class and `human_only` value, published as `policy-matrix.json` for documentation generation.

## Acceptance criteria

- **AC-1** Given fixture `fixtures/core/bus/pol/class/matrix.csv` (6 principal kinds x 11 classes x 2 `human_only` values = 132 rows with expected allow or reason), when `authorise_class` runs for each row, then every outcome matches.
- **AC-2** (error path) Given an agent and a script calling an M1 test command, an S1 test command and `settings.set_admin_value@1`, then `policy` / `class_forbidden` and nothing is journaled; their W3 and A0 test commands pass, with and without `human_only`.
- **AC-3** Given a script calling a W2 test command with `human_only: true`, then it passes; given an S1 test command, then the script gets `policy` / `class_forbidden` and the same CLI session upgraded to human (D-012) passes.
- **AC-4** (error path) Given a job of another principal and one without a recorded owner, when a service, a device or the system cancels it, then `policy` / `not_job_owner`; when a person, a script or an agent cancels it, then allowed.

## Design

- **Registry command(s):** none.
- **Data structures:** `fn authorise_class(principal: &Principal, def: &CommandDef) -> Result<(), BusError>`; `fn authorise_cancel(caller: &Principal, job_owner: &PrincipalId) -> Result<(), BusError>`.
- **Algorithm:** exhaustive `match` on `(PrincipalKind, SideEffectClass, human_only)` with no wildcard arm; M1 and S1 are allowed for `human` only; motion release rules are checked later by `CMM` and the S1 ceremony is `TRUST`'s.
- **Errors:** `policy` (reasons `class_forbidden`, `human_only`, `not_job_owner`).
- **Determinism:** D0.
- **Performance budget:** < 1 µs per call [unverified until measured].
- **Crate:** `fid-bus` (module `policy::class`).

## Test fixtures

`fixtures/core/bus/pol/class/matrix.csv`, written from CONSTITUTION §3 and §3.1; CC-BY-4.0.

## Build prompt

> In crate `fid-bus`, add module `policy::class` with `authorise_class(principal, def)` and `authorise_cancel(caller, job_owner)`. Rules: REQ-001 to REQ-004. Use an exhaustive match with no wildcard arm and emit `policy-matrix.json` through `fid-canon`. Tests: AC-1..AC-4 with `fixtures/core/bus/pol/class/matrix.csv`. Constraints: CONSTITUTION §3 (side-effect classes, human-only commands D-031, principals D-012), §3.1, §8.

## Open questions

- **D-072 (2026-12-22).** The requirements changed with the decision of the owner. The IDs are the old ones. The commands of the administrator are the list `fid_registry::RESERVED_COMMANDS`, because a class cannot tell them from other commands; a command that changes machine-safety configuration belongs there as well. `fid-jobs` has its own copy of the cancel rule, which still asks for the owner of the job.
- CONSTITUTION §3 bans only agents from M1, S1, W3 and A0 explicitly. This matrix also refuses them for `script`, `service`, `device` and `system`, following D-012's context (a script cannot release directly; a person upgrades the session) and D-030 (releases on server-held records are made in a desktop app). Replay re-executes W3 entries as `system` through `CORE.RPL`, not through this check. Confirm with `ENT.IAM` and `CORE.RPL.EXEC`.
- Build: REQ-002 names `agent` and `script` for `human_only`; the build also refuses `service`, `device` and `system` with `human_only` (fail closed: a human-only command is one only a human may run). The class ban is checked first, so a non-human principal invoking a human-only W3 command gets `class_forbidden`. `authorise_cancel` takes the job's recorded owner as `Option<&PrincipalRef>` (kind and identity, so `alice` as agent does not own `alice`'s script job; no recorded owner is open to a human only) instead of `&PrincipalId`. The matrix is published at `schema/policy-matrix.json`. Confirm or relax.
- Follow-up: when `job.cancel_job@1` (CORE.JOB.CMD) is wired to `authorise_cancel`, the `recorded_owner` argument must come from the job store's recorded principal for that job, never from the request, and that wiring needs a test showing that a request naming another owner is still refused.

## Children

_Leaf: none._
