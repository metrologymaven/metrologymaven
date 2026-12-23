---
id: UNC.INST.MPE.CMM
title: CMM mapping table (ISO 10360-2 and -5)
level: 4
parent: UNC.INST.MPE
kind: feature
status: split
phase: P1a
size: L
owners: []
claimed_by:
satisfies: [REQ-UNC.INST.MPE-001, REQ-UNC.INST.MPE-002, REQ-UNC.INST.MPE-005]
covers: [SA.UNC.01]
depends_on: [UNC.INST.MPE.DERIVE]
cli: []
mcp: []
journal: []
updated: 2026-12-22
---

# UNC.INST.MPE.CMM: CMM mapping table (ISO 10360-2 and -5)

## Purpose

The reviewed `mpe-map/v1` table for bridge, gantry and horizontal-arm CMMs with contact probes: CMM length-measurement and probing error terms, from ISO 10360-2 (length) and ISO 10360-5 (probing) [unverified: current editions]. For each term it records the symbol, the clause, the formula shape, the contributor it maps to, the distribution assumption and the task applicability limits. The project writes it itself and marks it as provisional (D-052); an instrument-metrology expert still has to check it against the text of the standards.

## Scope

**In:**
- The table file(s) `mpe-map/<part>@<semver>` in `mpe-map/v1` format
- Term-to-contributor choices and distribution assumptions with a one-line rationale each (≤ 280 characters, no standards text)
- Task applicability limits per term (which measurement tasks the MPE is a sound basis for)
- Review record with the edition held (D-016)
- From the numbers of a datasheet to an Uncertainty Model of a length or a diameter

**Out:**
- Table format, lint and derivation command (owned by `UNC.INST.MPE.DERIVE`)
- Other instrument classes (owned by the sibling `UNC.INST.MPE` children)
- Profiles that use the table (owned by `UNC.INST.LIB.CURATE`)

## Requirements

- **REQ-UNC.INST.MPE.CMM-001** The table shall map every MPE term of the cited part that a maker datasheet typically states to exactly one contributor, or mark it `not_mapped` with a reason [unverified: typical datasheet term set].
- **REQ-UNC.INST.MPE.CMM-002** Every term shall state its distribution assumption and task applicability, and every row shall cite designator, edition and clause only.
- **REQ-UNC.INST.MPE.CMM-003** The table shall pass the `UNC.INST.MPE.DERIVE` lint and carry review status `reviewed` by an instrument-metrology expert who is not its author, with the edition held recorded, before any profile is derived from it.
- **REQ-UNC.INST.MPE.CMM-004** When a person gives the length error of a datasheet, the system shall make an Uncertainty Model from it that can be bound to a characteristic, marked as provisional.

## Interfaces

- **Offers:** the mapping table for the part(s) named in the title.
- **Consumes:** `mpe-map/v1` format, lint and derivation (UNC.INST.MPE.DERIVE).

## Decomposition hints

One content task per part once an expert author is assigned; a worked example datasheet (invented values) for the derivation tests.

## Open questions

- Term symbols, their formulas and the clause numbers must be checked against the purchased text of the cited part(s) [unverified].
- Whether MPE terms for tasks other than the one the test defines (for example form evaluation from a length MPE) may be used at all, or only with a disclosed applicability flag, needs the expert's judgement.

## Children

| ID | Title | Satisfies | Covers |
|---|---|---|---|
| UNC.INST.MPE.CMM.TABLE | Mapping table for tactile CMMs (leaf) | 001 002 003 | SA.UNC.01 |
| UNC.INST.MPE.CMM.MODEL | Uncertainty Model from the datasheet of a CMM (leaf) | 002 004 | SA.UNC.01 |
