---
id: AUTO.CLI.TARGET.SELECT
title: Target resolution from flags and environment
level: 4
parent: AUTO.CLI.TARGET
kind: task
status: leaf
phase: P0
size: S
owners: []
claimed_by:
satisfies: [REQ-AUTO.CLI.TARGET-004, REQ-AUTO.CLI.TARGET-005]
covers: []
depends_on: [AUTO.CLI.TREE]
side_effect: R0
determinism: D0
cli: []
mcp: []
journal: []
updated: 2026-12-15
built_in: [fid-cli]
built_pr: 857
---

# AUTO.CLI.TARGET.SELECT: Target resolution from flags and environment

## Purpose

Turns the global flags `--project` and `--app` and the environment variable `FID_PROJECT` into exactly one target (headless project, running app, or no project) before any command runs, and hands the chosen target to the transport adapter. Keeping the decision in one pure function means both transports see the same command set and the same envelope.

## Scope

**In:**
- Precedence of `--project`, `--app` and `FID_PROJECT`
- Mutual exclusion of `--project` and `--app`
- Refusing project-scoped commands when no project is selected
- One `TargetTransport` trait that both targets implement, so the command tree and envelope are target-independent

**Out:**
- Opening and locking a headless project (`AUTO.CLI.TARGET.HEADLESS`)
- Connecting to a running app (`AUTO.CLI.TARGET.APP`)
- The command tree and its help (`AUTO.CLI.TREE`)

## Requirements

- **REQ-AUTO.CLI.TARGET.SELECT-001** If both `--project` and `--app` are given, then the CLI shall exit 2 with `target_conflict` and run nothing.
- **REQ-AUTO.CLI.TARGET.SELECT-002** When `--project` is given, the CLI shall select the headless target with that value, ignoring `FID_PROJECT`.
- **REQ-AUTO.CLI.TARGET.SELECT-003** When `--app` is given, the CLI shall select the running-app target, ignoring `FID_PROJECT`.
- **REQ-AUTO.CLI.TARGET.SELECT-004** When neither flag is given, the command cannot run without a project and `FID_PROJECT` is set to a non-empty value, the CLI shall select the headless target with that value.
- **REQ-AUTO.CLI.TARGET.SELECT-005** If no target is selected and the command cannot run without a project, then the CLI shall exit 2 with `no_project_selected` and send nothing to any bus.
- **REQ-AUTO.CLI.TARGET.SELECT-006** The command tree, help text and envelope schema shall be computed from the manifest only, never from the selected target, so they are identical for both targets under one manifest digest.

## Acceptance criteria

- **AC-1** When `resolve_target` runs on each row of `fixtures/cli/select-cases.json` (flags, environment, whether the command needs a project), then the result equals the expected target or error code for every row.
- **AC-2** (error path) Given `--project root:projects/a.fid --app`, when any command runs, then exit 2 with `target_conflict` and neither transport is constructed.
- **AC-3** (error path) Given no flags, no `FID_PROJECT` and a command that needs a project, then exit 2 with `no_project_selected`; given a command that needs none, it runs.
- **AC-4** Given `fid demo run-w2 --help` without a target and with one, then the outputs are byte-identical and nothing is opened.

## Design

- **Registry command(s):** none.
- **Data structures:** `enum Target { Headless { project: String }, App, None }`, where the text is not looked at yet; `trait TargetTransport: fid_surface::BusTransport` in `AUTO.CLI.DISPATCH`.
- **Algorithm:** `resolve_target(flags, variable, needs_project) -> Result<Target, TargetError>`: conflict check, then `--project`, then `--app`; then `None` for a command that can run without a project, and `FID_PROJECT` for one that cannot, where an empty or missing value is an error. A variable set once for a working session therefore does not lock a project for a command that does not look at it. The caller reads the variable once.
- **Errors:** `target_conflict` (exit 2), `no_project_selected` (exit 2).
- **Determinism:** D0; pure function of flags, environment snapshot and manifest.
- **Performance budget:** negligible.
- **Crate:** `fid-cli`

## Test fixtures

`fixtures/cli/select-cases.json`: project-authored table of flag and environment combinations with expected outcomes (CC-BY-4.0). The other criteria run over `fixtures/manifest/cli-gate.json`.

## Build prompt

> In crate `fid-cli`, implement `resolve_target(flags, variable, needs_project) -> Result<Target, TargetError>` with `Target { Headless { project }, App, None }`. Rules: `--project` and `--app` together → exit 2 `target_conflict`; `--project` wins over `FID_PROJECT`; `--app` ignores `FID_PROJECT`; with no flag a non-empty `FID_PROJECT` selects headless; no target plus a command that needs a project → exit 2 `no_project_selected`, nothing sent. Define `trait TargetTransport` extending `fid_surface::BusTransport` so the headless and app targets plug into the same invocation path. Help and envelope schema must be computed only from the manifest. Acceptance: the table-driven test over `fixtures/cli/select-cases.json`, conflict and no-project errors, and byte-identical help under both fake transports. Constraints: no panic, no `unsafe`; deny `unwrap`/`expect`/`panic`/`todo`/`unimplemented`/`unreachable`; the caller reads the variable once.

## Open questions

- **Which command needs a project (maintainer decision 2026-12-15):** every command that has no handler on the no-project bus of the composition root (`AUTO.SURF.COMPOSE`). `Connector::runs_without_project` says so. The registry needs no field that could disagree with the handlers. Those that have one are in AC-10 of that node.
- **`--app`** is selected, and refused with `precondition_failed` until `AUTO.CLI.TARGET.APP` is built.

## Children

_Leaf: none._
