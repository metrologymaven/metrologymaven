---
id: GDT.CHAR.MODEL.CMDS
title: Create and edit characteristic commands
level: 4
parent: GDT.CHAR.MODEL
kind: feature
status: leaf
phase: P1a
size: M
owners: []
claimed_by:
built_pr: 808
satisfies: [REQ-GDT.CHAR.MODEL-002, REQ-GDT.CHAR.MODEL-005]
covers: [PCD.DIM.02]
depends_on: [GDT.CHAR.MODEL.TYPES, GDT.CHAR.IDENT, GDT.CHAR.SPEC, GDT.CHAR.DPROF, CORE.PRJ, CORE.JRN]
side_effect: [W2, W2]
determinism: D0
cli: [fid gdt create-characteristic, fid gdt edit-characteristic]
mcp: [gdt_create_characteristic, gdt_edit_characteristic]
journal: [gdt.create_characteristic@1, gdt.edit_characteristic@1]
updated: 2026-12-13
---

# GDT.CHAR.MODEL.CMDS: Create and edit characteristic commands

## Purpose

The two registry commands that add a characteristic (with its feature control frame) to a plan and change one. Each commit journals the full post-change characteristic in canonical JSON, so replay and diff never need the previous state. Identity comes from `GDT.CHAR.IDENT` and the governing spec from `GDT.CHAR.SPEC`; neither depends on this module, so both are called directly.

## Scope

**In:** `gdt.create_characteristic@1` and `gdt.edit_characteristic@1` (W2; agents write to an agent branch per CONSTITUTION §3); dry-run; validation through the type constructors; plan membership through `CORE.PRJ`; the journal payload.
**Out:** governing-spec setting and inheritance rules (owned by `GDT.CHAR.SPEC`); creating characteristics from PMI (owned by `GDT.PMI`); comparison-point creation (owned by `SCAN.CMP.CPT`, which calls `create_characteristic` with an `Extension` kind); datum definitions (owned by `GDT.DRF.DATUM`).

## Requirements

- **REQ-GDT.CHAR.MODEL.CMDS-001** When `gdt.create_characteristic@1` succeeds, the system shall add the characteristic to the named plan, assign identity through `GDT.CHAR.IDENT`, apply governing-spec inheritance through `GDT.CHAR.SPEC`, and journal one event that holds the full characteristic, its plan, its identity and the inherited governing spec in RFC 8785 canonical JSON.
- **REQ-GDT.CHAR.MODEL.CMDS-002** When `gdt.edit_characteristic@1` succeeds, the system shall replace the named fields, keep the characteristic's identity unchanged, and journal one event that holds the full post-edit characteristic in RFC 8785 canonical JSON.
- **REQ-GDT.CHAR.MODEL.CMDS-003** The commands shall accept every FCF element the types represent (all modifiers, zone shapes, datum-reference modifiers, composite segments, simultaneous groups) as input.
- **REQ-GDT.CHAR.MODEL.CMDS-004** If validation fails or the plan or characteristic does not exist, then the command shall fail with the typed error and journal nothing.
- **REQ-GDT.CHAR.MODEL.CMDS-005** When run with `--dry-run`, the commands shall return the would-be characteristic and journal nothing.

## Acceptance criteria

The calls, results, events and errors are steps of `fixtures/gdt/model/cmds/steps.json`; the step names are in brackets.

- **AC-1** Given the project `fixtures/gdt/spec/plan_asme.fidproj`, when `gdt.create_characteristic@1` runs for `plan-1` with a position tolerance at maximum material (`position_mmc`), then the plan has one characteristic, its id is the one the deterministic test source gives, and exactly one journal event equals the fixture's event.
- **AC-2** Given AC-1, when `gdt.edit_characteristic@1` sets `fcf/segments/0/tolerance` to 0.10 mm (`tolerance`), then the id is unchanged and the one journal event equals the fixture's event.
- **AC-3** (error path) Given a composite FCF over the QIF segment limit (`five_segments`), then the command fails with `invalid_fcf` and journals nothing.
- **AC-4** (error path) Given an unknown characteristic id for edit (`no_such_characteristic`), then `not_found` and nothing journaled.
- **AC-5** Given `--dry-run` (`dry_run`, `tolerance_dry_run`), then the output is the would-be characteristic, and the journal and the state are unchanged.
- **AC-6** (replay) Exact replay of every event of the fixture gives `IDENTICAL`.
- **AC-7** (identity end to end) Given `fixtures/gdt/ident/imported_qpid.qif` and `fixtures/gdt/ident/no_qpid_slot.qif` read with `IO.QIF`'s reader and mapped by `GDT.CHAR.MODEL.QIFMAP`, when each characteristic is created with the `GDT.CHAR.IDENT` identity provider, edited three times with `gdt.edit_characteristic@1`, mapped back and written with `IO.QIF`'s test writer, and the written file is re-imported, then the outcomes of `GDT.CHAR.IDENT` AC-1 to AC-3 hold on the written files: the native QPId is byte-identical, and the slotless element carries an `fx:qpid` that re-imports to the same identity.

## Design

- **Registry commands:** `gdt.create_characteristic@1` (W2; params `plan`, `characteristic`, optional `qpid`; result `{branch, characteristic, dry_run, governing_spec, plan}`) and `gdt.edit_characteristic@1` (W2; params `char`, `set`; result `{branch, characteristic, dry_run}`). Both `--json` and `--dry-run`. The schemas of the characteristic come from `GDT.CHAR.MODEL.TYPES`.
- **State:** `GdtState` holds the characteristics with the governing specs (`GDT.CHAR.SPEC`) and defaults profiles (`GDT.CHAR.DPROF`), so that a create changes all of them or none. Everybody reads and writes the same state of a branch ([D-105](../../../../../decisions/D-105-one-gdt-state-for-each-branch.md)); a change by a program is named wherever the characteristic is read.
- **Reading (D-105):** `gdt.list_characteristics@1` (R0; params `plan`, `char`, both optional) lists the characteristics and datums of the project, each with its last changes and what a person should look at first.
- **Identity:** a new UUIDv7, or the QPId given in `qpid`, kept as written. The characteristic's `id` is always the lowercase UUID; `char` takes any spelling of it. An id that the caller's branch or the project's ID index holds is `id_collision`. So is an id that already has a governing spec. The identity is drawn only after everything else was checked: the plan, the characteristic, its governing spec and the size of the event. A dry run draws one too, so the next call gives another.
- **Edit:** `set` is a list of `{path, value}`. A path names a field of the JSON form of the characteristic, for example `fcf/segments/0/tolerance`; each step is a member name or a list index. `null` removes an optional field or a list entry, and the index after the last entry adds one, so index 0 starts a list that is not there; a list that loses its last entry is gone, because the model leaves out empty lists. Paths are checked against the model's own schema, so every field the types have can be set and no other (`unknown_field`). The fields are set in order and the characteristic is checked once, at the end, so a kind and its frame can change together. There are no short names: `--set tolerance=0.10mm` would be ambiguous for a composite frame, so the CLI takes full paths. A payload of an `Extension` is set as a whole.
- **Events:** create `{branch, characteristic, command, governing_spec, plan, principal, qpid: {source, text}}`, edit `{branch, characteristic, command, principal}`. The create event holds the inherited governing spec (with `inherited_from`), so a create is one event and no `gdt.set_governing_spec@1` event goes with it.
- **For other domains:** `GdtState::apply` runs the event of a command again, and `cmds::step` replays one event. `RPT.BALLOON.CHAR` uses them to create a characteristic within its own event.
- **Replay:** one replay takes the events of this node, of `GDT.CHAR.SPEC` and of `GDT.CHAR.DPROF` in journal order. It runs each again with the recorded identity and principal and compares bytes. A `gdt.set_governing_spec@1` event of an inheritance is `DIVERGENT`, because here the create holds it. Replay takes some things as given: that the plan exists (the project's own journal proves it), that the id was free in the project's ID index, whether an identity was assigned or imported, and everything the caller chose. The default governing specs of plans and tenant and the adopted profiles come from the start state, because no event records a change of them; if one changed between two creates, the replay is `DIVERGENT`.
- **Limit order:** both commands refuse a lower limit above the upper one (`invalid_characteristic`, reason `min_above_max`), for lengths, dual lengths and angles. QIF can express it, so the types accept it. The SI values are compared: limits closer than one rounding count as equal. An angular range across zero is written `-10` to `10` or `350` to `370`, not `350` to `10`. Limits in a unit that only the document defines are not compared.
- **Errors:** `invalid_fcf` and the other errors of the types; `not_found`; `plan_not_found`; `unknown_field`; `field_absent` (the path goes through something this characteristic does not have, or there is nothing to remove); `bad_request{reason}`; and passed through: `identity_immutable`, `malformed_qpid`, `id_collision` and the observation errors of `GDT.CHAR.IDENT`, and the errors of `GDT.CHAR.SPEC`. A refused command changes nothing.
- **Limits:** 64 fields per edit, 256 bytes per path, 16 MiB per event.
- **Determinism:** D0.
- **Performance budget:** < 2 ms per command excluding journal I/O [unverified].
- **Crate:** `fid-gdt` (module `chars::cmds`).

## Test fixtures

`fixtures/gdt/model/cmds/steps.json`, 45 calls written by the Python reference next to it. Synthetic, CC0.

## Build prompt

> In crate `fid-gdt`, implement registry commands `gdt.create_characteristic@1` and `gdt.edit_characteristic@1` (both W2, `--json`, `--dry-run`; CLI `fid gdt create-characteristic` / `edit-characteristic`; MCP `gdt_create_characteristic` / `gdt_edit_characteristic`). Create validates input through the `model` type constructors, takes the identity from the `GDT.CHAR.IDENT` assigner and the governing spec from `GDT.CHAR.SPEC`, adds the characteristic to the plan and journals one event with the full characteristic, its plan, its identity and the inherited spec in RFC 8785 canonical JSON. Edit applies a typed field patch, keeps identity and journals the full post-edit characteristic. Errors journal nothing; dry-run journals nothing. Tests per acceptance criteria, including exact replay `IDENTICAL`. Constraints: CONSTITUTION §3 (agents write to an agent branch), §8 (no `unwrap`/`expect`/`panic`/`unsafe`), no std `HashMap`/`HashSet`.

## Open questions

- **Built flag taken back.** AC-7 needs `GDT.CHAR.MODEL.QIFMAP`, which is not built.
- AC-7 waits for `GDT.CHAR.MODEL.QIFMAP`. The half that needs no QIF mapping is tested: an imported QPId keeps its text through create and replay.
- The commands are library entry points with registry definitions. They are not in the workspace registry yet, and `fid-compose` has no handler for them: that needs characteristics in the bus's state view. Plans are known through the `PlanIndex` trait until then.
- The default governing specs of plans and tenant (`GDT.CHAR.SPEC`) and adopted profiles (`GDT.CHAR.DPROF`) change without a journal event. Until those nodes journal them, a journal with such a change in the middle replays `DIVERGENT` though nothing was tampered with.
- `GdtState` cannot be loaded from a saved project or saved to one yet. `GDT.CHAR.SPEC` saves the governing specs alone; the project format has no place for characteristics.
- The frame holds the IDs of its simultaneous requirement groups. The groups themselves (`SimultaneousGroup`) are not part of a characteristic, and no command creates one.
- The work of an agent gets into `main` by promoting its journal branch (`CORE.JRN.BR`), which the agent may do itself ([D-072](../../../../../decisions/D-072-who-counts-as-a-person.md)). The list says who gave each value.
- No command deletes a characteristic.

## Children

_Leaf: none._
