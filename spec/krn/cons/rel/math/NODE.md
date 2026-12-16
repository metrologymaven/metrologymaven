---
id: KRN.CONS.REL.MATH
title: Lengths and angles between two features
level: 4
parent: KRN.CONS.REL
kind: task
status: leaf
phase: P1a
size: S
owners: []
claimed_by:
built_in: [fid-construct]
built_pr: 887
satisfies: [REQ-KRN.CONS.REL-001, REQ-KRN.CONS.REL-002, REQ-KRN.CONS.REL-004, REQ-KRN.CONS.REL-006, REQ-KRN.CONS.REL-007]
covers: [SA.REL.02, SA.REL.03]
depends_on: [KRN.CONS.DECL, KRN.CONS.OPS.TABLE, KRN.NUM.FN, KRN.LSQ.TRAIT, KRN.MAN.CARD]
side_effect: R0
determinism: D0
cli: []
mcp: []
journal: []
updated: 2026-12-15
---

# KRN.CONS.REL.MATH: Lengths and angles between two features

## Purpose

How far is this hole from that face, and how far are these two planes from square? This leaf has the numbers: fourteen relationships between two features, each with one value, a sign that means something, and a refusal where there is no such value.

## Scope

**In:**
- The variants below as `Construction`s, with algorithm ID `construct.relate.<variant>@1.0.0`, quantity kind and SI unit
- The table as data with a digest, and a spec card for each variant

| Variant | First, second | Value |
|---|---|---|
| `point_point`, `centre_centre` | two points; two features with a centre | distance |
| `deviation_along` | two features with a centre | how much further the first lies toward a direction of the caller |
| `point_line` | point, line | distance |
| `point_plane` | point, plane | distance, positive on the side that the caller names |
| `point_circle` | point, circle | distance from the curve; beside it the part in the plane (`radial`, positive outside) and out of it (`axial`) |
| `point_cylinder`, `point_sphere` | point, cylinder or sphere | distance from the surface, positive outside |
| `line_line_angle`, `line_plane_angle`, `plane_plane_angle` | as named | acute angle |
| `line_line_distance` | two lines | length of the common perpendicular |
| `line_plane_distance`, `plane_plane_distance` | as named, parallel | distance |

Features with a centre are the point itself, circle, sphere, torus, slot, rectangle and ellipse.

**Out** (and which node owns it instead):
- The command, its event, and nominal and limits (`KRN.CONS.REL.CMD`)
- Parallelism, perpendicularity and position with a tolerance zone (`GDT`)

## Requirements

- **REQ-KRN.CONS.REL.MATH-001** Each variant of the table shall give the value that its row names, with the quantity kind and the sign of its row.
- **REQ-KRN.CONS.REL.MATH-002** The sign of a stored direction shall not change any value.
- **REQ-KRN.CONS.REL.MATH-003** If a value has two sides and the caller does not name the positive one, then the variant shall return `MissingParam`.
- **REQ-KRN.CONS.REL.MATH-004** If a line and a plane, or two planes, are inclined to each other by more than the angular threshold, then their distance shall be `Undefined{reason: not_parallel}`.
- **REQ-KRN.CONS.REL.MATH-005** The module shall publish its table as canonical JSON with a digest.
- **REQ-KRN.CONS.REL.MATH-006** If two lines are at an angle below the angular threshold and not exactly parallel, then their distance shall be `IllConditioned` with that angle.

## Acceptance criteria

- **AC-1** Given 500 seeded cases for each variant with references of 60 digits, features within 4 m of each other and half of them 1.7 km from the origin, then every value agrees within 1e-12 m or rad.
- **AC-2** Given the same cases with every stored direction turned round, then each value is the same bit for bit; given the direction of the caller turned round, then the value has the other sign.
- **AC-3** Given a circle of radius 3 and a point on its axis 4 away from the plane, then the distance is 5 with `radial` -3 and `axial` 4; and a point inside a cylinder or a sphere has a negative distance.
- **AC-4** (error path) Given a point and a plane for `line_plane_angle`, then the result is `WrongInputKind{index: 0}`; given two planes 2 degrees apart for `plane_plane_distance`, `Undefined{reason: not_parallel}`; given two lines 0.5 mrad apart and a threshold of 1 mrad, `IllConditioned{measure: angle}`.
- **AC-5** Given each fixture case, when an input is replaced, then computing it again gives what a fresh evaluation gives, and the digest over all outputs is the same on x86-64, ARM64 and wasm32.

## Design

- **One algorithm, one value.** A construction has one output, so the angle and the distance of two lines are two variants.
- **Sign.** The sign of a stored direction is noise for a feature that lies square to an axis (see `KRN.CONS.OPS.CMD`). So a signed value needs a direction of the caller, `toward`, as the named values `toward_x`, `toward_y` and `toward_z`. For a plane it has to be at least 0.1 rad away from square to the normal.
- **Parallel planes.** Real planes are never exactly parallel, and then their distance depends on where it is taken. Within the threshold the value is the distance of the reference point of the first feature from the second, and the diagnostics give that point and the inclination. With an inclination `t`, the distance at a place `w` away from it differs by up to `w * sin(t)`.
- **Nearly parallel lines.** Their shortest distance lies where they cross, perhaps far outside the part, so it is refused. Exactly parallel lines have the same distance everywhere. For two axes that should be parallel, take the distance of a point of one from the other.
- **Named values that do nothing are refused**, as they would change the digest of the parameters and nothing else.
- **Crate:** `fid-construct`, module `rel`.

## Test fixtures

`fixtures/cons/rel-v1`: 500 cases for each variant from `fixtures/cons/make_rel_fixtures.py`, which uses other formulas than the program (feet of perpendiculars and half angles, in 60 digits). CC-BY-4.0.

## Build prompt

> In crate `fid-construct`, add module `rel`: the table `RELATIONS` with a row for each of the fourteen variants of spec node KRN.CONS.REL.MATH, the construction `Relate` that evaluates a row, `toward_params`, and the table as canonical JSON with a digest. Angles by `atan2(|a x b|, |a . b|)`. No value may depend on the sign of a stored direction. Add the reason `not_parallel` to `UndefinedReason`, a spec card for each variant, and the fixture generator with references of 60 digits. KNP-1: no FMA, transcendentals via `fid_num::f`, no `f64::min`/`max`, no HashMap/HashSet; no `unwrap`/`expect`/`panic`. Acceptance: AC-1..AC-5.

## Open questions

- A distance between two real planes over the area that both cover would not depend on a reference point. It needs the extent of the features, which a fitted feature does not have.

## Children

_Leaf: none._
