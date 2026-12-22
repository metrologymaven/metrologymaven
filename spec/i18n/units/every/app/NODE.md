---
id: I18N.UNITS.EVERY.APP
title: Lengths and angles of the app in the unit of the user
level: 4
parent: I18N.UNITS.EVERY
kind: module
status: open
phase: P1a
size: M
owners: []
claimed_by:
satisfies: [REQ-I18N.UNITS.EVERY-003]
covers: []
depends_on: [I18N.UNITS.PREF, KRN.NUM.FMT]
cli: []
mcp: []
journal: []
updated: 2026-12-22
---

# I18N.UNITS.EVERY.APP: Lengths and angles of the app in the unit of the user

## Purpose

The app shows lengths and angles in readouts, tables, labels and forms. A person who chose inches reads inches in each of them.

## Scope

**In:**
- The readouts, tables, labels and legends of the app in the units of the settings
- A change of the setting while the app is open

**Out** (and which node owns it instead):
- What a typed number means (`I18N.UNITS.INPUT`)
- Reports inside the app (`I18N.UNITS.EVERY.REPORT`)

## Requirements

- **REQ-I18N.UNITS.EVERY.APP-001** Every length and angle that a screen of the app shows shall come from a `KRN.NUM.FMT` formatter in the unit of the user, with the unit beside it.
- **REQ-I18N.UNITS.EVERY.APP-002** When the user changes a unit setting, the app shall show the new unit in every open view without a restart.

## Interfaces

- **Offers:** the units of the user to the views of the app
- **Consumes:** the settings of `I18N.UNITS.PREF`; the formatters
- **Consumed by:** `VIZ` readouts and tables

## Decomposition hints

Small enough for one leaf once the app has its views.

## Open questions

- None yet.

## Children

_None yet: status `open`._
