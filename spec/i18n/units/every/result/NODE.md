---
id: I18N.UNITS.EVERY.RESULT
title: Every result says which of its numbers are lengths and angles
level: 4
parent: I18N.UNITS.EVERY
kind: task
status: leaf
phase: P1a
size: M
owners: []
claimed_by:
built_in: [fid-cli, fid-compose, fid-construct-cmd, fid-geo-cmd]
satisfies: [REQ-I18N.UNITS.EVERY-001, REQ-I18N.UNITS.EVERY-002]
covers: []
depends_on: [I18N.UNITS.PREF, AUTO.CLI.OUT, CORE.REG.DEF]
side_effect: R0
determinism: D0
cli: []
mcp: []
journal: []
updated: 2026-12-22
---

# I18N.UNITS.EVERY.RESULT: Every result says which of its numbers are lengths and angles

## Purpose

The schema language already refuses a number without a quantity. What is left are the places where a result schema says only "an object" or "a list": there nobody knows what a number means, so a person reads it bare and in SI, and an agent has to guess. This leaf closes these places, and a test keeps new ones out.

## Scope

**In:**
- A test over the result schemas of all commands of the program that finds the places without a description
- Closed result schemas for the commands `geo.*`, `construct.*` and `expr.*`
- Exact numbers given as decimal text and bits in the readable output

**Out** (and which node owns it instead):
- The schemas of the domains that other nodes own, each with its place on the list of the test: `align.*` (`ALN`), scans and meshes (`SCAN`), reports (`RPT`), statistics (`STAT`), uncertainty (`UNC`)
- The events of a dry run, which are records of the journal and not results (`CORE.JRN`)
- How a known length is shown (`I18N.UNITS.PREF`)

## Requirements

- **REQ-I18N.UNITS.EVERY.RESULT-001** The program shall have a test that fails when the result schema of any of its commands has a place that accepts any object or any list without saying what is in it, or an object with members that it does not name, unless the place is on a list with a reason.
- **REQ-I18N.UNITS.EVERY.RESULT-002** Each entry of that list shall give its reason, and no entry shall stand for a place in the domains `geo`, `construct` or `expr` that can hold a length, an area or an angle without its unit beside it.
- **REQ-I18N.UNITS.EVERY.RESULT-003** Where a result gives an exact number as decimal text and bits (`dec` and `hex`) and its schema says that it is a length, an area or an angle, the readable output shall show it as one number in the unit of the user.
- **REQ-I18N.UNITS.EVERY.RESULT-004** Closing a schema shall change no result: the output with `--json` shall stay byte for byte what it was.

## Acceptance criteria

- **AC-1** Given all commands of the program, when the test walks their result schemas, then each place without a description is on the list, and a made-up command with such a place is reported by its name and path.
- **AC-2** Given a circle of radius 25.4 mm in the origin, when `fid geo evaluate-curve` evaluates it at 0 for a user of inches, then the point reads `[1, 0, 0] in`, and with `--json` it is in metres with its bits.
- **AC-3** Given a set, an element of a coordinate system and a face made by the construction commands, when each result is checked against its schema, then it is valid, and a member that the schema does not name is refused.
- **AC-4** (error path) Given a body with an open loop, when `geo.validate_body@1` reports the gap, then the report is valid against its schema and the gap is shown in the unit of the user.

## Design

- **Registry command(s):** none new; result schemas of existing commands say more.
- **Data structures:** the list of the test: a command or a domain, a path, a reason.
- **Algorithm:** the test walks each result schema through references and choices. An object without members, or a list without a description of its items, is a place without a description.
- **Errors:** none of its own.
- **Determinism:** D0.
- **Performance budget:** none.
- **Crate:** `fid-compose` (test), `fid-geo-cmd` and `fid-construct-cmd` (schemas), `fid-cli` (output).

## Test fixtures

None; the values are written in the tests.

## Build prompt

> In `fid-compose`, add a test that walks the result schema of every command of the workspace manifest and fails for an object without members or a list without items, unless it is on a list in the test with a reason. Close the result schemas of `geo.evaluate_curve@1`, `geo.evaluate_surface@1`, `geo.invert_point@1`, `geo.validate_body@1`, `geo.extract_nominal@1`, `geo.verify_chunks@1`, `construct.create_system_element@1`, `construct.make_set@1` and `construct.auto_from_cad@1`, with `x-quantity` and `x-unit` on each length, area and angle. In `fid-cli`, let the readable output show an object of `dec` and `hex` with a quantity as one number. Change no result.

## Open questions

- The constructions `make_set`, `create_system_element` and the formulas answer with one text of hexadecimal numbers, from which their digest is made. The schema says so, but a person cannot read a length in it. A readable result is a change of the commands.
- `geo.describe_selection@1` returns the query as it was given; each length and angle in it has its unit.
- An entry of the list that is no longer needed is not reported, so that branches which close a schema do not have to change this test at the same time.
- A derivative of a curve is a length for each unit of its parameter, and a curvature is one over a length. Neither is a length, the catalogue has no kind for them, and both stay in SI with a description.
- The entries for the domains of other owners go when those schemas are closed.

## Children

_Leaf: none._
