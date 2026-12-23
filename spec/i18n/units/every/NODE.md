---
id: I18N.UNITS.EVERY
title: Every shown length and angle in the display unit
level: 3
parent: I18N.UNITS
kind: module
status: split
phase: P1a
size: L
owners: []
claimed_by:
satisfies: [REQ-I18N.UNITS-003, REQ-I18N.UNITS-007]
covers: []
depends_on: [I18N.UNITS.PREF, KRN.NUM.FMT]
cli: []
mcp: []
journal: []
updated: 2026-12-22
---

# I18N.UNITS.EVERY: Every shown length and angle in the display unit

## Purpose

`I18N.UNITS.PREF` shows in the unit of the user what a result of the command line says is a length or an angle. This node covers the rest: results that do not say it, the screens of the app and the reports. It is done when nobody sees a bare number for a length or an angle.

## Scope

**In:**
- Results of commands whose numbers have no quantity in their schema, and the events of a dry run
- Readouts, tables and forms of the app
- The default units of a report

**Out** (and which node owns it instead):
- The settings and the output of what is known (`I18N.UNITS.PREF`)
- The layout and binding of report values (`RPT.MODEL.FMT`)
- Which unit is chosen for small lengths (`I18N.UNITS.PRESET`)

## Requirements

- **REQ-I18N.UNITS.EVERY-001** Every number in the result schema of a command that is a length, an area or an angle shall have its quantity and unit there.
- **REQ-I18N.UNITS.EVERY-002** A test over all result schemas shall fail for a new number without a quantity, unless it is on a list with a reason.
- **REQ-I18N.UNITS.EVERY-003** Every length and angle on a screen of the app shall be produced by a `KRN.NUM.FMT` formatter in the unit of the user, with the unit beside it.
- **REQ-I18N.UNITS.EVERY-004** Every length and angle in a report shall have its unit beside it or in the head of its column.

## Interfaces

- **Offers:** a test over the schemas; the units for the app and for reports
- **Consumes:** the settings of `I18N.UNITS.PREF`; the formatters
- **Consumed by:** `VIZ` readouts and tables, `RPT.MODEL.FMT`

## Decomposition hints

RESULT (schemas and the test), APP (screens), REPORT (defaults of a report).

## Open questions

- The known bare numbers are listed in `I18N.UNITS.PREF`.

## Split rationale

Divided by **who shows the number**. RESULT is about what a command says of its own result; the command line, agents and the app read the same schema, so it comes first. APP and REPORT each have a display of their own and need nothing of each other. Together they are everything that a person reads.

## Children

| ID | Title | Satisfies | Covers |
|---|---|---|---|
| I18N.UNITS.EVERY.RESULT | Every result says which of its numbers are lengths and angles | REQ-I18N.UNITS.EVERY-001, REQ-I18N.UNITS.EVERY-002 | none |
| I18N.UNITS.EVERY.APP | Lengths and angles of the app in the unit of the user | REQ-I18N.UNITS.EVERY-003 | none |
| I18N.UNITS.EVERY.REPORT | Lengths and angles of a report with their unit | REQ-I18N.UNITS.EVERY-004 | none |
