---
id: KRN.CONS.REL
title: Live relationships
level: 3
parent: KRN.CONS
kind: feature
status: split
phase: P1a
size: L
owners: []
claimed_by:
satisfies: [REQ-KRN.CONS-008, REQ-KRN.CONS-009, REQ-KRN.CONS-010]
covers: [SA.REL.02, SA.REL.03]
depends_on: [KRN.CONS.DECL, KRN.NUM.KDEC, KRN.NUM.FN, KRN.LSQ.TRAIT, KRN.MAN.CARD]
side_effect: W2
determinism: D0
cli: [fid construct relate-elements]
mcp: [construct_relate_elements]
journal: [construct.relate_elements@1]
updated: 2026-12-15
---

# KRN.CONS.REL: Live relationships

## Purpose

Point-to-object and object-to-object relationships (distance, angle, deviation along a direction) as constructions whose output is a value. Because they are constructions, they can be computed again when either element changes, which is how SpatialAnalyzer-style live relationships behave. They can carry an optional nominal and tolerance for reporting, without making a conformance decision.

## Scope

**In:**
- Lengths and angles between two features, each a `Construction` with algorithm ID `construct.relate.<variant>@1.0.0` and a quantity kind
- Signs with a meaning: outside of a cylinder or a sphere, or the side that the caller names
- Optional nominal value and tolerance limits held as exact decimals (`KRN.NUM.KDEC`) with unit, carried unchanged to `RPT` and `UNC`
- The registry command `construct.relate_elements@1` and spec cards

**Out** (and which node owns it instead):
- Conformance decisions on relationship tolerances (`UNC`) and their presentation (`RPT`)
- Point-to-mesh and point-to-CAD distances (`GEO.DIST`, `SCAN`)
- Legacy dimensions of GD&T and size (`GDT`)
- When to compute a relationship again (`CORE.DEP`)

## Requirements

- **REQ-KRN.CONS.REL-001** The module shall compute each relationship in its published variant table as a `Construction` whose output is a value with quantity kind (length or plane angle) and SI unit (m or rad).
- **REQ-KRN.CONS.REL-002** When either input element changes, recomputing the relationship shall give the same value bit for bit as computing it fresh.
- **REQ-KRN.CONS.REL-003** A relationship shall carry an optional nominal and tolerance limits as exact decimals with unit, and shall never convert them to f64 or make a conformance decision.
- **REQ-KRN.CONS.REL-004** If a relationship is undefined for the given kinds (for example the angle between a point and a plane) or its inputs are degenerate (for example the distance between planes that are not parallel), then it shall return a typed error that names the reason, and no value.
- **REQ-KRN.CONS.REL-005** When the command is committed, the system shall journal one `construct.relate_elements@1` event with algorithm ID, input element IDs, parameter digest and output digest.
- **REQ-KRN.CONS.REL-006** Angles shall be reported in [0, pi/2], between lines and planes without a sense.
- **REQ-KRN.CONS.REL-007** The module shall publish its variant table (variant, input kinds, output kind, sign convention) as data with a digest, for `AUTO` docs and `VIZ` menus.

## Open questions

- Phase: P1a per the concept baseline; SpatialAnalyzer users need relationships by P3 at the latest [unverified].
- Relationships to meshes and CAD surfaces (point-to-surface) are a `SCAN` or `GEO.DIST` concern today; if users expect them as live relationships, a later variant can call the `GEO.DIST` libraries (L0) the way `KRN.CONS.DERIV.SPT` does.
- Angles with a sense, in [0, pi]: an earlier version had an option `directed` that took the sense from the stored directions. It was dropped on 2026-12-15, because the sign of a stored direction is noise for a feature that lies square to an axis (REQ-KRN.LSQ.TRAIT-007). Such an angle needs a sense that the caller names for each of the two.

## Split rationale

Split on 2026-12-15 along the layers, as for `KRN.CONS.OPS`: the mathematics is kernel code that knows no project and no bus, and the command is engine code. Each is one PR.

- MATH: the variants, their table and cards, in `fid-construct`;
- CMD: the command, the value as an element of the project, the event, and the nominal with its limits, which only pass through.

Alternative considered: one leaf for both, as it was. Rejected: the numbers of the first can be reviewed against references without the second.

## Children

| ID | Title | Satisfies | Covers |
|---|---|---|---|
| KRN.CONS.REL.MATH | Lengths and angles between two features | 001 002 004 006 007 | SA.REL.02, SA.REL.03 |
| KRN.CONS.REL.CMD | The relationships as a command | 003 005 | none |
