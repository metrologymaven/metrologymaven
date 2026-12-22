---
id: I18N.UNITS.CMD
title: Commands that list the display units and the choice
level: 3
parent: I18N.UNITS
kind: module
status: open
phase: P1a
size: M
owners: []
claimed_by:
satisfies: [REQ-I18N.UNITS-001]
covers: []
depends_on: [I18N.UNITS.PREF, I18N.UNITS.PRESET, CORE.STO.SET]
cli: []
mcp: []
journal: []
updated: 2026-12-22
---

# I18N.UNITS.CMD: Commands that list the display units and the choice

## Purpose

Two reads for programs, agents and the settings page: which display units there are, and which ones hold for this user and why.

## Scope

**In:**
- `locale.list_display_units@1` and `locale.show_display_units@1`, both R0

**Out** (and which node owns it instead):
- Changing a unit (`settings.set_value@1` of `CORE.STO.SET`)
- The settings (`I18N.UNITS.PREF`, `I18N.UNITS.PRESET`)

## Requirements

- **REQ-I18N.UNITS.CMD-001** `locale.list_display_units@1` shall return each kind of quantity with its display units and their symbols.
- **REQ-I18N.UNITS.CMD-002** `locale.show_display_units@1` shall return the unit in force for each kind and the scope it comes from.

## Interfaces

- **Offers:** the two commands
- **Consumes:** the settings of PREF and PRESET
- **Consumed by:** agents, the settings page of the app

## Decomposition hints

Small enough for one leaf once its open questions are settled.

## Open questions

- None yet.

## Children

_None yet: status `open`._
