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
depends_on: [KRN.CONS.REL.MATH, KRN.CONS.OPS.CMD, KRN.NUM.KDEC, GEO.FRAME.UNITS]
side_effect: W2
determinism: D0
cli: [fid construct relate-elements]
mcp: [construct_relate_elements]
journal: [construct.relate_elements@1]
updated: 2026-12-15
built_in: [fid-construct-cmd]
built_pr: 888
---

# KRN.CONS.REL.CMD: The relationships as a command

## Purpose

Makes a command of the relationships of `KRN.CONS.REL.MATH`: it finds the two features in the project, computes the value, and puts it into the project together with what it was computed from and, if the user gives them, the nominal and the limits of the deviation that a report will show beside it.

## Scope

**In:**
- `construct.relate_elements@1` with `inputs`, `variant`, `toward`, `angular_threshold`, `name`, and optional `nominal`, `lower_deviation` and `upper_deviation`
- The value as an element of the project, of type `relation.length` or `relation.angle`, and its check when a project is opened

**Out** (and which node owns it instead):
- The numbers (`KRN.CONS.REL.MATH`)
- Whether the value lies within the limits (`UNC`), and how it is shown (`RPT`)
- Computing the value again when a feature changes (`CORE.DEP`)

## Requirements

- **REQ-KRN.CONS.REL.CMD-001** When the command is committed, the system shall journal one `construct.relate_elements@1` event with the algorithm ID, the input element IDs, the parameter digest and the output digest.
- **REQ-KRN.CONS.REL.CMD-002** The stored value shall hold the nominal and each deviation as the text that the caller wrote, number and unit.
- **REQ-KRN.CONS.REL.CMD-003** The command shall not say whether the value lies within the limits.
- **REQ-KRN.CONS.REL.CMD-004** If the nominal or a deviation has no unit, or one that does not fit the quantity of the variant, then the command shall be refused.
- **REQ-KRN.CONS.REL.CMD-005** If the lower deviation is not less than the upper one, then the command shall be refused.
- **REQ-KRN.CONS.REL.CMD-006** If the nominal is one that the variant can never give, then the command shall be refused.
- **REQ-KRN.CONS.REL.CMD-007** If both inputs are the same feature, then the command shall be refused.
- **REQ-KRN.CONS.REL.CMD-008** If a stored value is not one that the command can give for the variant of its algorithm, then the project shall be refused.

## Acceptance criteria

- **AC-1** Given a point and a plane of a project, when `fid construct relate-elements --variant point_plane` runs with `--toward`, then the value is that of a direct call of the kernel, and `project.show_value@1` shows it.
- **AC-2** Given a nominal of `12.500 mm` and deviations of `-0.05 mm` and `+0.05 mm`, then the stored value has these characters, and no member that states a decision.
- **AC-3** (error path) Given two planes 2 degrees apart and `plane_plane_distance`, then the command is refused and the journal stays as it is.
- **AC-4** Given a project with a relationship, when it is closed and opened again, then the value is the same; and given an event whose value has the members, the number range, the inputs, the diagnostics or the parameters of another variant, or an algorithm that is not known, then the check refuses it.

## Design

- **Pattern:** as `KRN.CONS.OPS.CMD`: definition, handler and shape check in an engine crate, with the same lookup of features and the same `toward`. No relationship compares lengths, so there is only the threshold for an angle: 1e-6 rad if omitted, and 1e-3 rad for the distance of two lines, where it is the smallest angle and not the largest. A caller can allow at most 0.1 rad for parallel things. A refusal names the angle that was found beside the one that is allowed.
- **Decimals** (`KRN.NUM.KDEC`) are parsed for the checks of REQ-004 to REQ-006, and stored as text: `target` is null, or `nominal`, `lower_deviation` and `upper_deviation`. Each has its own unit, since `25 mm` with `+5 um` is usual on a drawing. Two deviations with one unit are compared exactly, with two units after rounding once to metres or radians. Equal ones are refused: a band without a width is most often a missing minus sign.
- **The check on opening** goes by the row of the variant: range of the number, roles, diagnostics, threshold, side. It does not compute the number again, because the values of the features are not at hand there. `output_digest` finds a damaged number, but not one that somebody forged together with its digests; that takes a signature (`TRUST`) or a replay (`TRUST.REPLAY`).
- **The same feature twice** would give a clean 0, and a wrong pick would look like a perfect part.
- **The result** of the command leaves out the nominal and the deviations: the caller has just named them, and text that came from a caller is not to be read as the word of the system. `project.show_value@1` shows them.
- **Shapes:** `point_cylinder` is negative inside the bore. A slot or a rectangle counts by its centre. A cylinder, a cone or a slot in the place of a line is refused with the command that makes a line of its axis.
- **Crate:** `fid-construct-cmd`.

## Build prompt

> In crate `fid-construct-cmd`, add `construct.relate_elements@1` (W2, D0; CLI `fid construct relate-elements`, MCP `construct_relate_elements`) after the pattern of the six construction commands: two feature inputs in the order of the row, `variant` from the table of `fid_construct::rel`, `toward` where the row needs it, the angular threshold with a default by variant, and optional `nominal`, `lower_deviation` and `upper_deviation` as decimals with their units, stored as written. One event with algorithm ID, input IDs, parameter digest and output digest. Register it in `fid-compose`, fold the event on open, and check the form of the stored value. No decision on conformance. Acceptance: AC-1..AC-4 of spec node KRN.CONS.REL.CMD.

## Open questions

- None open.
- Decided 2026-12-15: the limits are deviations from the nominal and not limits of size, as on most drawings and in AC-2. Either one may be left out. `RPT` has to say so where it shows them.
- Decided 2026-12-15: an element has one of two types, by what was measured, so that a list of a project tells a length from an angle without its value.
- Maintainer waiver 2026-12-15 (AGENTS rule 1): this page changed in the PR with the code, because it records what the code does.

## Children

_Leaf: none._
