---
id: RPT.BALLOON.CHAR
title: Characteristics from balloons
level: 3
parent: RPT.BALLOON
kind: feature
status: leaf
phase: P1a
size: M
owners: []
claimed_by:
built_in: [fid-report]
built_pr: 810
satisfies: [REQ-RPT.BALLOON-002]
covers: []
depends_on: [RPT.BALLOON.REG, GDT.CHAR.MODEL.TYPES, GDT.CHAR.MODEL.CMDS, GDT.CHAR.SPEC, CORE.BUS.PIPE]
side_effect: W2
determinism: D0
cli: [fid report add-char-balloon]
mcp: [report_add_char_balloon]
journal: [report.add_char_balloon@1]
updated: 2026-12-13
---

# RPT.BALLOON.CHAR: Characteristics from balloons

## Purpose

When a part has no CAD or PMI, the drawing is the only source of requirements. This leaf adds one composite command that creates a characteristic from what the user reads on the drawing (type, nominal, tolerances, unit, dialect) through the characteristic model owned by `GDT.CHAR`, and places its balloon in the register, as one atomic, journaled operation. It owns no characteristic rules: validation and identity stay in GDT.

## Scope

**In:**
- Command `report.add_char_balloon@1`: create the characteristic through `gdt.create_characteristic@1`'s handler and add the balloon through the `RPT.BALLOON.REG` register API in the same transaction
- Input of the characteristic as `GDT.CHAR.MODEL.TYPES` defines it, with authored decimals and units, and of the drawing's dialect
- The kinds whose requirement the model can hold: lengths, angles, and the form, orientation, location, runout and profile callouts
- Passing GDT validation errors through unchanged
- Exact replay of the event for both domains

**Out** (and which node owns it instead):
- Characteristic model, identity, validation, governing spec and evaluation (`GDT.CHAR.MODEL.CMDS`, `GDT.CHAR.IDENT`, `GDT.CHAR.SPEC`)
- Balloon numbering, positions and renumbering (`RPT.BALLOON.REG`)
- A short form such as `--type diameter --nominal 12.000mm` (the CLI)
- Attribute (pass/fail) characteristics from drawing notes: not in this leaf until GDT defines them (see Open questions)

## Requirements

- **REQ-RPT.BALLOON.CHAR-001** When `report.add_char_balloon@1` runs, the system shall create the characteristic and add its balloon in one transaction and journal exactly one `report.add_char_balloon@1` event that contains the full created characteristic and balloon.
- **REQ-RPT.BALLOON.CHAR-002** If the characteristic fails GDT validation, or the balloon fails a register rule, then neither the characteristic nor the balloon shall be created, nothing shall be journaled, and the GDT or register error shall be returned unchanged.
- **REQ-RPT.BALLOON.CHAR-003** Nominal and tolerance values shall be stored and journaled as authored decimals with their unit, and no rounded value shall be stored or journaled.
- **REQ-RPT.BALLOON.CHAR-004** If the dialect (ASME or ISO) is not given explicitly, then the command shall fail with error `report.dialect_missing` and journal nothing.
- **REQ-RPT.BALLOON.CHAR-005** If the requested characteristic type is one whose tolerance or limits `GDT.CHAR.MODEL.TYPES` cannot hold, then the command shall fail with error `report.char_type_unsupported` naming the type.
- **REQ-RPT.BALLOON.CHAR-006** On exact replay, the characteristic ID and balloon ID shall be read back from the journal event, never generated anew.
- **REQ-RPT.BALLOON.CHAR-007** If the characteristic inherits a governing spec of another dialect than the one given, then the command shall fail with error `report.dialect_conflict` naming both dialects.
- **REQ-RPT.BALLOON.CHAR-008** If a dimension has no nominal and its limits are not limits of size, then the command shall fail with error `report.nominal_missing` and journal nothing.

## Acceptance criteria

The calls, results, events and errors are steps of `fixtures/rpt/balloon/char/steps.json`; the step names are in brackets. The sheets are those of `fixtures/rpt/balloon/two_sheet_drawing`, the plans those of `fixtures/gdt/spec/plan_asme.fidproj`.

- **AC-1** Given a plan without characteristics, when a diameter of nominal 12.000 mm, upper +0.018 mm and lower 0 mm with dialect ASME is added at anchor (1000, 2000) and label (1500, 2000) on sheet S1 (`diameter`), then one characteristic and balloon 1 linked to it exist, and the journal gains exactly one event, equal to the fixture's.
- **AC-2** Given AC-1, when the characteristic is read from the GDT state, then its nominal is the authored literal `12.000` mm and its tolerances are the authored literals.
- **AC-3** (error path) When a characteristic is added whose lower limit exceeds the upper limit, in one unit or two (`reversed`, `reversed_in_two_units`, `reversed_angles`), then the GDT validation error is returned unchanged, no characteristic and no balloon are created and the journal length is unchanged.
- **AC-4** (error path) When the dialect is omitted (`no_dialect`), then it fails with `report.dialect_missing`; when number 1 is given again (`number_taken`), then it fails with `report.balloon_number_taken` and no characteristic is created; when the dialect is ISO in a plan that hands down an ASME spec (`other_dialect`), then it fails with `report.dialect_conflict`; when a diameter has deviations or a fit but no nominal (`deviations_without_nominal`, `fit_without_nominal`), then it fails with `report.nominal_missing`.
- **AC-5** (replay) Given the journal of the fixture, alone or mixed with later edits of the characteristics and moves, renumberings, relinks and removals of the balloons, when replayed in exact mode, then the outcome is `IDENTICAL` and both states are the same as before; an event in which any member was changed does not replay.

## Design

- **Registry command:** `report.add_char_balloon@1(plan, dialect, characteristic, drawing_rev, sheet, anchor, label, number?, mode?, zone?) -> {balloon, branch, characteristic, dialect, dry_run, governing_spec, plan}` (W2, `--json`, `--dry-run`). `characteristic` is GDT's own `CharacteristicInput`, so a callout can have everything the model has (modifiers, zones, datums, lower segments) and there is no second model to keep in step. The other parameters are those of `report.add_balloon@1`.
- **Supported kinds:** every QIF kind with a tolerance frame, limits of a length or limits of an angle. Refused are thread, surface texture, the 17 weld kinds, the user-defined quantities other than length and angle, and extensions. For most of them the model holds only a name, so a balloon would point at an empty requirement; the limits of a user-defined unit have no quantity that an evaluation could use. A dimension needs a nominal unless it has limits of size, for the same reason. Limits that are defined elsewhere in the document (`defined`) are accepted with their reference as it is: nothing resolves it yet.
- **Dialect:** it must be stated (the published schema lets a call without it through, so that the answer is `report.dialect_missing` and not a schema error), because a drawing without a stated standard is the usual cause of a wrong reading. It is checked against the governing spec that the plan or tenant hands down, and it is in the event and the result. It does not set a governing spec: a dialect alone has no edition. A characteristic in a plan without a default has no governing spec until `gdt.set_governing_spec@1` sets one, and cannot be evaluated before that.
- **Limits in the wrong order:** QIF can express a lower limit above the upper one, so the types accept it. `gdt.create_characteristic@1` and `gdt.edit_characteristic@1` refuse it (`invalid_characteristic`, reason `min_above_max`). This leaf only passes the error on.
- **Algorithm:** (1) check the parameters, the dialect and the kind; (2) run the GDT create handler as a dry run, which gives the identity, the governing spec and the event; (3) compare the dialects; (4) let the register check and number the balloon; (5) apply the create event to the GDT state, add the balloon, and journal one event.
- **Atomicity:** steps 1 to 4 change nothing. Step 5 applies an event that the same state has just accepted; the register cannot refuse any more.
- **Event:** `{balloon, characteristic, dialect, kind, result_digest}`, where `characteristic` is the event that `gdt.create_characteristic@1` would have journaled and `balloon` the one of `report.add_balloon@1`. Each domain reads its half with its own reader. `result_digest` is the SHA-256 of the rest of the event in RFC 8785 form, and the reader refuses an event with another one. It finds a changed member. It does not find an event that was changed and signed anew: what follows from the journal (numbers, governing spec, balloon) is worked out again and compared, but what the caller chose is only protected by the journal's hash chain (`CORE.JRN`). At most 16 MiB.
- **Replay:** `balloon::char::replay` takes the events of this command, the balloon register and `GDT.CHAR` in journal order. The register also keeps the event in its own journal, so it replays its half alone. A journal is that of one branch: what was done before the branch was made, then what was done on it. Two branches that went different ways number their balloons apart, so their events do not replay together. The register's notes on the sheets at the time of an event hold here too.
- **Branches:** the characteristic follows the caller (`GDT.CHAR.MODEL.CMDS`: an agent writes an overlay). The register has no branches of its own; the caller passes the one of its branch.
- **IDs:** a refused call can use up a characteristic ID, because the identity is drawn before the register is asked. IDs are never reused, so nothing depends on it.
- **Units:** the model keeps `{text, unit}`. An SI value is worked out on use by `GEO.FRAME.UNITS` with one rounding, which is the value `CORE.BUS.UNIT` gives.
- **Errors:** `report.dialect_missing`, `report.dialect_conflict`, `report.char_type_unsupported`, `report.nominal_missing`, `report.bad_params`, GDT errors and register errors, unchanged.
- **Determinism:** D0; IDs are journaled values.
- **Performance budget:** under 5 ms per command excluding journal I/O [unverified until measured].
- **Crate:** `fid-report` (module `balloon::char`).

## Test fixtures

- `fixtures/rpt/balloon/char/steps.json`: 36 calls written by the Python reference next to it. Synthetic, CC-BY-4.0.

## Build prompt

> In crate `fid-report`, module `balloon::char`, implement the composite command `report.add_char_balloon@1` (W2, `--json`, `--dry-run`; CLI `fid report add-char-balloon`, MCP name derived).
>
> It creates a characteristic by calling the handler of `gdt.create_characteristic@1` (GDT owns validation, identity and governing-spec inheritance) and then adds its balloon through the balloon-register API, in one bus transaction that commits exactly one journal event carrying both results. Any GDT or register error rolls back everything and is returned unchanged; nothing is journaled. Require an explicit dialect (`report.dialect_missing`) that agrees with the inherited governing spec (`report.dialect_conflict`), and accept only kinds whose requirement the GDT model can hold (`report.char_type_unsupported`), and no dimension without a nominal unless it has limits of size (`report.nominal_missing`). Take the characteristic in GDT's own input type and keep nominal and tolerances as authored decimals with units. IDs are generated by the handlers and read back from the journal on replay.
>
> **Acceptance tests:** AC-1 to AC-5 with `fixtures/rpt/balloon/char/steps.json`, including exact replay giving `IDENTICAL`.
>
> **Constraints:** CONSTITUTION §8 (no panic, no `unsafe`, no `unwrap`/`expect`); C6 (names and datum labels are untrusted text); agents run this W2 command on their own branch by default, and the entry names them (D-072). Do not reimplement characteristic validation. Spec: `spec/rpt/balloon/char/NODE.md`.

## Open questions

- **Cross-domain:** attribute (pass/fail) characteristics from drawing notes are not defined by `GDT.CHAR.MODEL.TYPES` yet; when GDT adds them, this leaf adds them to its kinds in a minor version. The same holds for thread, surface texture and weld details, which are common on drawings.
- The stated dialect is in the event and the result, but no state keeps it. If a characteristic has no governing spec and somebody later sets one of the other dialect, nothing warns.
- The command is registered, but `fid-compose` has no handler for it yet, as for the other balloon commands.

## Children

_Leaf: none._
