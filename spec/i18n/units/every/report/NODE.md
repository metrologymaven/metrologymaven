---
id: I18N.UNITS.EVERY.REPORT
title: Lengths and angles of a report with their unit
level: 4
parent: I18N.UNITS.EVERY
kind: module
status: open
phase: P1a
size: M
owners: []
claimed_by:
satisfies: [REQ-I18N.UNITS.EVERY-004]
covers: []
depends_on: [I18N.UNITS.PREF, KRN.NUM.FMT]
cli: []
mcp: []
journal: []
updated: 2026-12-22
---

# I18N.UNITS.EVERY.REPORT: Lengths and angles of a report with their unit

## Purpose

A report leaves the computer, and its reader does not see any setting. So each length and angle in it says its unit, and the report keeps the units that it was made with.

## Scope

**In:**
- The units that a new report starts with
- The unit beside each length and angle, or in the head of its column

**Out** (and which node owns it instead):
- The choice of a unit for one characteristic (`RPT.MODEL.FMT`)

## Requirements

- **REQ-I18N.UNITS.EVERY.REPORT-001** Every length and angle in a report shall have its unit beside it or in the head of its column.
- **REQ-I18N.UNITS.EVERY.REPORT-002** A report shall keep the units that it was made with, whoever opens it.

## Interfaces

- **Offers:** the default units of a report
- **Consumes:** the settings of `I18N.UNITS.PREF`; the formatters
- **Consumed by:** `RPT.MODEL.FMT`

## Decomposition hints

Small enough for one leaf.

## Open questions

- None yet.

## Children

_None yet: status `open`._
