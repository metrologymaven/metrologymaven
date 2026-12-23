---
id: UNC.INST.MPE.CMM.TABLE
title: Mapping table for tactile CMMs
level: 5
parent: UNC.INST.MPE.CMM
kind: task
status: leaf
phase: P1a
size: S
owners: []
claimed_by:
satisfies: [REQ-UNC.INST.MPE.CMM-001, REQ-UNC.INST.MPE.CMM-002, REQ-UNC.INST.MPE.CMM-003]
covers: [SA.UNC.01]
depends_on: [UNC.INST.MPE.DERIVE]
side_effect: R0
determinism: D0
cli: []
mcp: []
journal: []
updated: 2026-12-22
interpretation: provisional
---

# UNC.INST.MPE.CMM.TABLE: Mapping table for tactile CMMs

## Purpose

The project's own `mpe-map/v1` table `mpe-map/cmm-tactile@0.1.0`: which terms of a CMM datasheet stand for which contribution, under which assumption and for which tasks. It is a draft: no instrument-metrology expert has reviewed it, and it says so.

## Scope

**In:** the length error E0 of ISO 10360-2:2009 (clause 3.6) and the size and form error of the single-stylus test of ISO 10360-5:2020 (clauses 3.24 and 3.23), for the stylus tip at the ram axis; the reasons why other terms are left out.

**Out:** the derivation (`UNC.INST.MPE.DERIVE`); multi-stylus, articulating-head, scanning and optical terms; E150; other instruments; text of the standards.

## Requirements

- **REQ-UNC.INST.MPE.CMM.TABLE-001** The program shall ship the table so that `unc.derive_instrument_model@1` finds it by its ID.
- **REQ-UNC.INST.MPE.CMM.TABLE-002** Every term shall have its symbol, clause, contributor, distribution and tasks, and the table shall pass the lint of `UNC.INST.MPE.DERIVE`.
- **REQ-UNC.INST.MPE.CMM.TABLE-003** The table shall have the review status `draft` until somebody who is not its author has reviewed it against the standards, so that nothing is stored from it before.

## Acceptance criteria

- **AC-1** Given the shipped program, when `unc.derive_instrument_model@1` runs dry with the table and a datasheet with invented values, then it succeeds and the derived model is marked as one of a draft; without the dry run it is refused with `map_not_reviewed`.
- **AC-2** Given the table, then the lint finds nothing and its terms are those that `UNC.INST.MPE.CMM.MODEL` names in its answer, with the same clauses.

## Design

- **Symbols:** `E0,MPE`, `P_Size.SS,MPE` and `P_Form.SS,MPE` for the longer ones of the standard, which the label grammar does not allow.
- **Assumption:** rectangular within the limit, because a limit says nothing about where the error lies [provisional].
- **Not in the table:** the repeatability limit R0,MPL (ISO 10360-2:2009, 3.7), because the length error contains it and it would count twice.
- **Clauses** were read as numbers from the public previews of both standards on 2026-12-22; the text was not kept.
- **Crate:** `fid-unc-inst`, `data/mpe-map-cmm-tactile.json`; wired in `fid-compose`.

## Test fixtures

Invented values in the tests.

## Build prompt

> Write the table as on this page, ship it with `fid-unc-inst` and give it to the host in `fid-compose`. Tests AC-1 and AC-2.

## Open questions

- A dry run on the bus answers with its events and without the result, so a person cannot see the scratch model of a draft table. `unc.derive_cmm_model@1` is the way to use these terms until the table is reviewed.
- Whether a rectangular assumption is right for E0, which most machines stay well inside, needs an expert.

## Children

_Leaf: none._
