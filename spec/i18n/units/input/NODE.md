---
id: I18N.UNITS.INPUT
title: Values typed in a display unit
level: 3
parent: I18N.UNITS
kind: module
status: open
phase: P1a
size: M
owners: []
claimed_by:
satisfies: [REQ-I18N.UNITS-006]
covers: []
depends_on: [I18N.UNITS.PREF, CORE.BUS.UNIT]
cli: []
mcp: []
journal: []
updated: 2026-12-22
---

# I18N.UNITS.INPUT: Values typed in a display unit

## Purpose

A value that a user types keeps its text and its unit, whatever unit is shown. What is missing is the meaning of a number without a unit in a field that shows one.

## Scope

**In:**
- The unit of a typed number that names none, where the field shows a unit
- Keeping the text and the unit as an authored quantity

**Out** (and which node owns it instead):
- Parsing of unit literals (`CORE.BUS.UNIT`)
- The palette forms (`VIZ.SHELL.PALETTE.FORMS`)
- Decimal separators (`I18N.LOCALE`)

## Requirements

- **REQ-I18N.UNITS.INPUT-001** When a user types a value, the system shall store it as an authored quantity with its original text and unit.
- **REQ-I18N.UNITS.INPUT-002** The system shall not convert a typed value through another unit before it is stored.
- **REQ-I18N.UNITS.INPUT-003** If a number without a unit is typed where no unit is shown beside the field, then the system shall refuse it and name the units it takes.

## Interfaces

- **Offers:** the rule for numbers without a unit
- **Consumes:** literal normalisation
- **Consumed by:** `VIZ.SHELL.PALETTE.FORMS`, the command line

## Decomposition hints

Small enough for one leaf once its open questions are settled.

## Open questions

- **Settled 2026-12-22:** on the command line a length, an area or an angle without a unit is refused, except zero (REQ-AUTO.CLI.ARGS-008 and REQ-AUTO.CLI.ARGS-009). Neither SI nor the setting is taken for it, since a script would then mean another length for another user. JSON stays in the units of its schema.

## Children

_None yet: status `open`._
