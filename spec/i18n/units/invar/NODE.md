---
id: I18N.UNITS.INVAR
title: Proof that a display unit changes no value
level: 3
parent: I18N.UNITS
kind: task
status: leaf
phase: P1a
size: S
owners: []
claimed_by:
built_in: [fid-compose]
satisfies: [REQ-I18N.UNITS-002]
covers: []
depends_on: [I18N.UNITS.PREF, CORE.JRN.CHAIN]
side_effect: R0
determinism: D0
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

- **REQ-I18N.UNITS.INVAR-001** When the project of the test is worked through under each combination of units, every value shall be equal, bit for bit.
- **REQ-I18N.UNITS.INVAR-002** When the project of the test is worked through under each combination of units, every conformance decision shall be equal, with its value and its limits.

## Acceptance criteria

With the real program, one project for each user:

- **AC-1** Given users of `mm` and `deg`, `in` and `deg`, `mm` and `rad`, and `in` and `rad`, when each fits two planes, builds a point from typed lengths and takes the angle of the planes, then the values are equal.
- **AC-2** Given the same users and an imported file with one result inside its limits, one 0.000001 in over its limit and one on its limit, when each is decided, then all users have the outcomes `CONFORMS`, `NONCONFORMS` and `CONFORMS`, with equal values and limits.
- **AC-3** (error path) Given that one user had another value, then the test names the units of that user.

## Design

- **Registry command(s):** none.
- **Data structures:** none of its own.
- **Algorithm:** each user has a home and a project of their own; the results of the commands with `--json` are compared, without the IDs, which are new in each project.
- **Errors:** none of its own.
- **Determinism:** D0.
- **Performance budget:** none.
- **Crate:** `fid-compose` (test)

## Test fixtures

None; the values are written in the test (`crates/fid-compose/tests/units_invariant.rs`).

## Build prompt

> In `fid-compose`, add a test that works through one small project with the real `fid` program as four users, one for each combination of `units.length` and `units.angle`, and compares every value and every decision.

## Open questions

- Digests of entries differ between two projects whatever the units are, since IDs, times and salts are new in each. So the values are compared and not the entries.
- Reports are not in the test yet; their units are those of `I18N.UNITS.EVERY.REPORT`.

## Children

_Leaf: none._
