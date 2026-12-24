---
id: I18N.UNITS.INPUT
title: Values typed in a display unit
level: 3
parent: I18N.UNITS
kind: task
status: leaf
phase: P1a
size: S
owners: []
claimed_by:
built_in: [fid-cli, fid-compose]
satisfies: [REQ-I18N.UNITS-006]
covers: []
depends_on: [I18N.UNITS.PREF, CORE.BUS.UNIT]
side_effect: R0
determinism: D0
cli: []
mcp: []
journal: []
updated: 2026-12-22
---

# I18N.UNITS.INPUT: Values typed in a display unit

## Purpose

A value that a user types keeps its text and its unit, whatever unit is shown. A number without a unit is refused, so that nobody has to know what the program would have taken it for.

## Scope

**In:**
- A typed number that names no unit, on the command line
- Keeping the text and the unit as an authored quantity

**Out** (and which node owns it instead):
- Parsing of unit literals (`CORE.BUS.UNIT`)
- The palette forms, and a number in a field that shows its unit (`VIZ.SHELL.PALETTE.FORMS`)
- Decimal separators (`I18N.LOCALE`)

## Requirements

- **REQ-I18N.UNITS.INPUT-001** When a user types a value, the system shall store it as an authored quantity with its original text and unit.
- **REQ-I18N.UNITS.INPUT-002** The system shall not convert a typed value through another unit before it is stored.
- **REQ-I18N.UNITS.INPUT-003** If a number without a unit is typed where no unit is shown beside the field, then the system shall refuse it and say what to type.
- **REQ-I18N.UNITS.INPUT-004** Where a command takes a plain number in another unit than the SI unit of its kind, the system shall give the same result for that number as for the same quantity entered with its unit.

## Acceptance criteria

With the real program:

- **AC-1** Given a user of inches and radians, when a point is built with `--x 1.000in --z "0.300 mm"`, then the journal keeps `1.000` with `in` and `0.300` with `mm`.
- **AC-2** Given a user of millimetres and degrees who types the same, then the journal keeps the same parameters.
- **AC-3** (error path) Given a user of inches who types `--x 1`, then the command is refused with `Say the unit: 1mm or 1in`, and the journal has no new entry.
- **AC-4** Given the parameter and result schemas of every command of the program, then each length, area and angle has its SI unit, and a number under a key that names a unit is in that unit; a command whose plain numbers are in another unit is on a list with the reason. The one form that needs no place on the list is a closed object with exactly one key, `mm`, `deg` or `number`, and under it a number or a list of numbers of fixed length, where an `x-unit`, if there is one, agrees with the key.
- **AC-5** Given each command on that list, when the same length is entered as a plain number and with its unit, in two units, then the results are the same.

## Design

- **Registry command(s):** none.
- **Data structures:** none of its own.
- **Algorithm:** the text and the unit go to the bus as typed, which normalises them once (`CORE.BUS.UNIT`). The settings of the user are not read for it.
- **Errors:** none of its own.
- **Determinism:** D0.
- **Performance budget:** none.
- **Crate:** `fid-cli` (reading, `AUTO.CLI.ARGS`), `fid-compose` (test)

## Test fixtures

None; the values are written in the test (`crates/fid-compose/tests/units_invariant.rs`).

## Build prompt

> In `fid-compose`, add a test with the real `fid` program that a typed length keeps its text and unit in the journal, whatever units the user reads, and that a number without a unit is refused. The reading of arguments is that of `AUTO.CLI.ARGS`.

## Open questions

- The forms of the app are not built from this leaf. A field that shows its unit may take a number without one; `VIZ.SHELL.PALETTE.FORMS` says so for its fields and stores the unit that was shown.
- **Settled 2026-12-23:** `{"mm": 0.05}` is no trap, because the key says the unit, and the values of `check.*` are in this form. Everything beside it stays refused: two keys, an open object, an `x-unit` that says another unit than the key, a number of millimetres that stands alone, a list of open length. An input in this form has no `x-unit`: a number that was entered with a unit of its own reaches the handler in SI, and the handler has to look at how it was entered (REQ-I18N.UNITS.INPUT-004).
- **Settled 2026-12-22:** on the command line a length, an area or an angle without a unit is refused, except zero (REQ-AUTO.CLI.ARGS-008 and REQ-AUTO.CLI.ARGS-009). Neither SI nor the setting is taken for it, since a script would then mean another length for another user. JSON stays in the units of its schema.

## Children

_Leaf: none._
