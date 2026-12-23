---
id: AUTO.CLI.GATE
title: Dry-run handling and class gating at the CLI
level: 3
parent: AUTO.CLI
kind: task
status: leaf
phase: P0
size: S
owners: []
claimed_by:
satisfies: [REQ-AUTO.CLI-003, REQ-AUTO.CLI-004, REQ-AUTO.CLI-008]
covers: []
depends_on: [AUTO.CLI.TREE, AUTO.SURF.ROOTS]
side_effect: R0
determinism: D0
cli: []
mcp: []
journal: []
updated: 2026-12-23
built_in: [fid-cli]
built_pr: 856
---

# AUTO.CLI.GATE: Dry-run handling and class gating at the CLI

## Purpose

The checks the CLI makes before it sends anything to the bus: whether `--dry-run` is allowed for this command, whether the command's class can be executed from a terminal at all (M1, S1 and the settings of the administrator cannot), and whether raw paths are allowed for the current principal. It refuses early with a message that tells the user where the action must happen instead.

## Scope

**In:**
- `--dry-run` acceptance or refusal from the projection's dry-run flag
- Forwarding dry run to the bus as the dry-run invocation mode
- Refusal of M1 and S1 commands and of the settings of the administrator with a pointer to the approval station, the out-of-band signing path or the GUI admin settings
- Calling the raw-path gate from `AUTO.SURF.ROOTS`

**Out:**
- Dry-run semantics inside commands and replay (`CORE.BUS`, `CORE.RPL`)
- Motion approval and run tickets (`CMM.EXEC`)
- Signing (`TRUST.SIGN`)

## Requirements

- **REQ-AUTO.CLI.GATE-001** When `--dry-run` is given and the projection declares dry-run support, the CLI shall invoke the command in dry-run mode and shall render the reported changes with outcome `dry_run`.
- **REQ-AUTO.CLI.GATE-002** If `--dry-run` is given and the projection does not declare dry-run support, then the CLI shall exit 2 with `dry_run_unsupported` and send nothing to the bus.
- **REQ-AUTO.CLI.GATE-003** If the command's class is M1, then the CLI shall exit 3 without contacting the bus and shall tell the user that motion runs only through the approval station.
- **REQ-AUTO.CLI.GATE-004** If the command's class is S1, then the CLI shall exit 3 without contacting the bus and shall name the out-of-band signing path; if it is A0 and changes a setting of the administrator or the roots (`is_root_config`), then the CLI shall exit 3 and name the settings page of the app.
- **REQ-AUTO.CLI.GATE-005** Before sending, the CLI shall pass every raw-path value to the `AUTO.SURF.ROOTS` gate with the session's principal kind and shall exit 3 on `raw_path_refused`.

## Acceptance criteria

- **AC-1** Given fixture command `demo.set_offset@1` (W2, dry-run declared), when `fid demo set-offset --offset 1mm --dry-run --json` runs on the fake bus, then the bus receives one request, marked as a dry run, and the envelope outcome is `dry_run`; without `--dry-run` the request is not marked.
- **AC-2** (error path) Given a command without dry-run support, when run with `--dry-run`, then exit 2 with `dry_run_unsupported` and the fake bus receives nothing.
- **AC-3** (error path) Given a fixture command of class M1, when invoked by any principal kind, with or without `--dry-run`, then exit 3, the message names the approval station, and the fake bus receives nothing.
- **AC-4** (error path) Given one of class S1 and, for a `human`, a setting of the administrator, then each exits 3 with its named path and the fake bus receives nothing. For every other principal kind that command is absent (`AUTO.CLI.DISPATCH` REQ-010).
- **AC-5** (error path) Given principal kind `script` and a raw path value for a `path_like` parameter, then exit 3 with `raw_path_refused`.

## Design

- **Registry command(s):** none.
- **Data structures:** `PreSend` implements the trait `Gate` of `AUTO.CLI.DISPATCH`; a refusal is a `failed` envelope. `Hint` is a closed enum (approval station, out-of-band signing, admin settings) rendered from fixed text, with its name in the error details as `hint`. It is chosen by a `match` over all classes without a wildcard.
- **Tree:** `cli-tree.json` (`cli-tree-v4`) says with `nested_path_like` whether a command declares a path below the top level of its parameters. The gate refuses such a command, as the bus does.
- **Dry run:** the request carries the mode (`AUTO.SURF.JOBS` REQ-007). The answer is shown as it is: should a bus commit in spite of it, the user sees `committed`.
- **Algorithm:** order: class check, dry-run check, then, on the parameters, the raw-path gate; first refusal wins. The bus makes all of these checks too.
- **Errors:** `dry_run_unsupported`, `policy_refused`, `raw_path_refused`.
- **Determinism:** D0.
- **Performance budget:** negligible.
- **Crate:** `fid-cli`

## Test fixtures

Manifest `fixtures/manifest/cli-gate.json`: one command of every class, one with a path parameter and one with a nested path. The fake bus is test code in `crates/fid-cli/tests/`.

## Build prompt

> In crate `fid-cli`, implement a pre-send gate. Order: (1) class M1 → exit 3, message "motion runs only through the approval station"; S1 → exit 3, name the out-of-band signing path; A0 → exit 3, name the settings page of the app; never contact the bus for these. (2) `--dry-run`: if the projection declares dry-run support, invoke in dry-run mode and render outcome `dry_run`; otherwise exit 2 `dry_run_unsupported` and send nothing. (3) Pass raw-path values to `fid_surface::roots::gate_path_params` with the session principal kind; exit 3 on `raw_path_refused`. Acceptance: the five cases using the fake bus. Constraints: no panic, no `unsafe`, deny `unwrap`/`expect`/`panic`/`todo`/`unimplemented`/`unreachable`; hint texts are fixed project-authored strings.

## Open questions

- Which principal kind the CLI session has is D-012; this gate takes it as an input.
- Whether a human CLI user should be able to file a motion run request (instead of a refusal) belongs to `CMM.EXEC`; this leaf only refuses.

## Children

_Leaf: none._
