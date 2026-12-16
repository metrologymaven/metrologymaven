---
id: KRN.CONS.REL.CMD
title: The relationships as a command
level: 4
parent: KRN.CONS.REL
kind: task
status: leaf
phase: P1a
size: M
owners: []
claimed_by:
satisfies: [REQ-KRN.CONS.REL-003, REQ-KRN.CONS.REL-005]
covers: []
depends_on: [KRN.CONS.REL.MATH, KRN.CONS.OPS.CMD, KRN.NUM.KDEC]
side_effect: W2
determinism: D0
cli: [fid construct relate-elements]
mcp: [construct_relate_elements]
journal: [construct.relate_elements@1]
updated: 2026-12-15
---

# KRN.CONS.REL.CMD: The relationships as a command

## Purpose

Makes a command of the relationships of `KRN.CONS.REL.MATH`: it finds the two features in the project, computes the value, and puts it into the project together with what it was computed from and, if the user gives them, the nominal and the limits that a report will show beside it.

## Scope

**In:**
- `construct.relate_elements@1` with `inputs`, `variant`, `toward`, the two thresholds, `name`, and optional `nominal` and `limits`
- The value as an element of the project, of type `value.relation`, and its check when a project is opened

**Out** (and which node owns it instead):
- The numbers (`KRN.CONS.REL.MATH`)
- Whether the value lies within the limits (`UNC`), and how it is shown (`RPT`)
- Computing the value again when a feature changes (`CORE.DEP`)

## Requirements

- **REQ-KRN.CONS.REL.CMD-001** When the command is committed, the system shall journal one `construct.relate_elements@1` event with the algorithm ID, the input element IDs, the parameter digest and the output digest.
- **REQ-KRN.CONS.REL.CMD-002** The stored value shall hold the nominal and the limits in the characters in which the caller wrote them, with their unit.
- **REQ-KRN.CONS.REL.CMD-003** The command shall not say whether the value lies within the limits.
- **REQ-KRN.CONS.REL.CMD-004** If the unit of a nominal or a limit does not fit the quantity of the variant, then the command shall be refused.
- **REQ-KRN.CONS.REL.CMD-005** If the lower limit is greater than the upper one, compared as decimals, then the command shall be refused.

## Acceptance criteria

- **AC-1** Given a point and a plane of a project, when `fid construct relate-elements --variant point_plane` runs with `--toward`, then the value is that of a direct call of the kernel, and `project.show_value@1` shows it.
- **AC-2** Given a nominal of `12.500 mm` and limits of `-0.05 mm` and `+0.05 mm`, then the stored value has these characters, and no member that states a decision.
- **AC-3** (error path) Given two planes 2 degrees apart and `plane_plane_distance`, then the command is refused and the journal stays as it is.
- **AC-4** Given a project with a relationship, when it is closed and opened again, then the value is the same; and given an event whose value does not have the listed members, then the project is refused.

## Design

- **Pattern:** as `KRN.CONS.OPS.CMD`: definition, handler and shape check in an engine crate, with the same lookup of features, the same thresholds and the same `toward`.
- **Decimals** (`KRN.NUM.KDEC`) are parsed for the checks of REQ-004 and REQ-005, and stored as text.
- **Crate:** `fid-construct-cmd`.

## Build prompt

> In crate `fid-construct-cmd`, add `construct.relate_elements@1` (W2, D0; CLI `fid construct relate-elements`, MCP `construct_relate_elements`) after the pattern of the six construction commands: two feature inputs in the order of the row, `variant` from the table of `fid_construct::rel`, `toward` where the row needs it, thresholds with the same defaults, and optional `nominal` and `limits` as decimals with a unit, stored as written. One event with algorithm ID, input IDs, parameter digest and output digest. Register it in `fid-compose`, fold the event on open, and check the form of the stored value. No decision on conformance. Acceptance: AC-1..AC-4 of spec node KRN.CONS.REL.CMD.

## Open questions

- Whether limits are deviations from the nominal or limits of size. The example of AC-2 reads as deviations; `RPT` has to agree.

## Children

_Leaf: none._
