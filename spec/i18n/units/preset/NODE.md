---
id: I18N.UNITS.PRESET
title: Small lengths, angle style, presets and precision mapping
level: 3
parent: I18N.UNITS
kind: module
status: open
phase: P1a
size: M
owners: []
claimed_by:
satisfies: [REQ-I18N.UNITS-001, REQ-I18N.UNITS-005]
covers: []
depends_on: [I18N.UNITS.PREF, KRN.NUM.FMT, CORE.STO.SET]
cli: []
mcp: []
journal: []
updated: 2026-12-22
---

# I18N.UNITS.PRESET: Small lengths, angle style, presets and precision mapping

## Purpose

Gives deviations and form values a unit of their own (micrometre or thou beside millimetre or inch), angles in degrees, minutes and seconds, and one setting that chooses a whole system. Where a display has a fixed number of decimals, it says how many a change of unit gives.

## Scope

**In:**
- Settings `units.small_length` and `units.angle_style`
- Presets metric and inch, with single settings that override them
- The table of default precisions as data

**Out** (and which node owns it instead):
- The units of lengths and angles (`I18N.UNITS.PREF`)
- Rounding and the side-preserving rule (`KRN.NUM.FMT`)

## Requirements

- **REQ-I18N.UNITS.PRESET-001** `units.small_length` and `units.angle_style` shall be user-scope settings declared through `CORE.STO.SET`.
- **REQ-I18N.UNITS.PRESET-002** When a preset is chosen, each unit without a setting of its own shall be that of the preset.
- **REQ-I18N.UNITS.PRESET-003** When the unit changes and no precision is set, the number of decimals shall be that of the default table.
- **REQ-I18N.UNITS.PRESET-004** The default table shall be data, and a test shall cover every pair of units in it.

## Interfaces

- **Offers:** the settings, the presets and the table
- **Consumes:** the settings API; the formatters
- **Consumed by:** `RPT.MODEL.FMT`, `VIZ` readouts

## Decomposition hints

Small enough for one leaf once its open questions are settled.

## Open questions

- Which results are "small lengths" is not said by any schema today. A mark in the schema, or a rule by name, has to be decided.
- The usual number of decimals in inch shops is an assumption [unverified].

## Children

_None yet: status `open`._
