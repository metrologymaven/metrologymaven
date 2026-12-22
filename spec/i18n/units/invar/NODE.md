---
id: I18N.UNITS.INVAR
title: Proof that a display unit changes no value
level: 3
parent: I18N.UNITS
kind: module
status: open
phase: P1a
size: M
owners: []
claimed_by:
satisfies: [REQ-I18N.UNITS-002]
covers: []
depends_on: [I18N.UNITS.PREF, CORE.JRN.CHAIN]
cli: []
mcp: []
journal: []
updated: 2026-12-22
---

# I18N.UNITS.INVAR: Proof that a display unit changes no value

## Purpose

A test over a whole project: the same work done by a user of millimetres and by a user of inches gives the same entries, digests and decisions.

## Scope

**In:**
- The fixture project and the comparison of its digests and decisions under each combination of units

**Out** (and which node owns it instead):
- The settings and the output (`I18N.UNITS.PREF`)
- The decisions themselves (`UNC.DEC`)

## Requirements

- **REQ-I18N.UNITS.INVAR-001** When the fixture project is worked through under each combination of units, every value digest shall be equal.
- **REQ-I18N.UNITS.INVAR-002** When the fixture project is worked through under each combination of units, every conformance decision shall be equal.

## Interfaces

- **Offers:** a test
- **Consumes:** the program
- **Consumed by:** release checks

## Decomposition hints

Small enough for one leaf once its open questions are settled.

## Open questions

- `I18N.UNITS.PREF` already tests one project this way for JSON output and value digests. This node adds decisions and reports.

## Children

_None yet: status `open`._
