---
id: KRN.CONS.ELEM.SHAPE
title: Definitional cylinder, cone, slot and rectangle builds
level: 4
parent: KRN.CONS.ELEM
kind: feature
status: leaf
phase: P1a
size: M
owners: []
claimed_by:
satisfies: [REQ-KRN.CONS.ELEM-001, REQ-KRN.CONS.ELEM-004, REQ-KRN.CONS.ELEM-005]
covers: [GOM.CON.05, GOM.CON.06, GOM.CON.07, GOM.CON.08, PCD.CON.01, PW.CON.04]
depends_on: [KRN.CONS.DECL, KRN.LSQ.TRAIT, KRN.NUM.LA, KRN.NUM.FN, KRN.MAN.CARD]
side_effect: W2
determinism: D0
cli: [fid construct build-cylinder, fid construct build-cone, fid construct build-slot, fid construct build-rectangle]
mcp: [construct_build_cylinder, construct_build_cone, construct_build_slot, construct_build_rectangle]
journal: [construct.build_cylinder@1, construct.build_cone@1, construct.build_slot@1, construct.build_rectangle@1]
built_in: [fid-construct]
updated: 2026-12-15
---

# KRN.CONS.ELEM.SHAPE: Definitional cylinder, cone, slot and rectangle builds

## Purpose

Builds compound and axial primitives from other elements by definition: a cylinder from an axis and a radius or from a circle and a length, a cone from two coaxial circles or from an axis, an apex and a half-angle, a slot from two equal circles, and a rectangle from two pairs of parallel lines or from a centre, direction and sizes.

## Scope

**In:** the variant table below, each a `Construction` with algorithm ID `construct.build_<primitive>.<variant>@1.0.0`; coaxiality, parallelism and equal-radius checks with explicit thresholds; the four registry commands; spec cards.

| Primitive | Variants |
|---|---|
| cylinder | `axis_radius` (line plus radius), `circle_length` (circle plus signed length along its normal), `two_circles` (coaxial, equal radius) |
| cone | `two_circles` (coaxial, different radii), `axis_apex_angle` (line, point on it, half-angle) |
| slot | `two_circles` (equal radius, coplanar), `centre_line_sizes` (line in a plane plus length and width) |
| rectangle | `two_line_pairs` (two pairs of parallel coplanar lines, pairs orthogonal), `centre_dir_sizes` (point, line in a plane, length and width) |

**Out:** point, line, plane, circle and sphere (`KRN.CONS.ELEM.PRIM`); fitted versions (`KRN.LSQ.AXIS`, `KRN.LSQ.PLAN2D`); best fit through centres (`KRN.CONS.ELEM.FITC`).

## Requirements

- **REQ-KRN.CONS.ELEM.SHAPE-001** The module shall implement every variant in the table as a `Construction` with documented input roles, giving the exact geometric definition.
- **REQ-KRN.CONS.ELEM.SHAPE-002** If inputs required to be coaxial, coplanar, parallel, orthogonal or of equal radius differ beyond the matching `ConstructParams` threshold, then the build shall return `Mismatch` with the measured angle, distance or radius difference.
- **REQ-KRN.CONS.ELEM.SHAPE-003** If inputs are fewer than the variant needs or of the wrong kind, then the build shall return `InputCount` or `WrongInputKind`.
- **REQ-KRN.CONS.ELEM.SHAPE-004** Where a variant averages two nearly equal inputs (for example two equal-radius circles), it shall use the arithmetic mean in input order and record the measured difference in the result diagnostics.
- **REQ-KRN.CONS.ELEM.SHAPE-005** When a command is committed, the system shall journal one `construct.build_<primitive>@1` event with algorithm ID, input element IDs, parameter digest and output digest.

- **REQ-KRN.CONS.ELEM.SHAPE-006** The size, place and direction of a shape shall not depend, beyond rounding, on where the stored point of an input line lies on it. `slot.centre_line_sizes` is excepted (see Open questions); a cylinder keeps the stored point of its axis as the point of its own.
- **REQ-KRN.CONS.ELEM.SHAPE-007** If two circles have the same centre, then the build shall return `Undefined`, also when they differ in other ways.

## Acceptance criteria

- **AC-1** Given fixture `fixtures/cons/shape-defs-v1` (300 seeded cases per variant with closed-form expected results), when each `fid construct build-<primitive> --variant <v> --json` runs, then parameters agree within 1e-12 relative [unverified tolerance].
- **AC-2** Given two circles whose axes differ by 1e-3 rad with an angular threshold of 1e-6 rad, when `build-cylinder --variant two_circles` runs, then it returns `Mismatch{what: "parallel", value: 1e-3}` and journals nothing.
- **AC-3** Given a cone `two_circles` with equal radii, then it returns `IllConditioned{measure: "distance", value: 0}` (a cylinder, not a cone).
- **AC-4** Given each variant, when the `KRN.CONS.DECL` harness runs, then repeat and replace-then-evaluate are bit-identical, and digests match on x86-64, ARM64 and wasm32.
- **AC-5** Given a committed case, when replayed in exact mode, then the outcome is `IDENTICAL`.
- **AC-6** Given four lines around a rectangle of 40 mm by 20 mm, two of them 4 mrad from parallel, when their stored points are moved along them by metres, then sizes, centre and direction stay the same within 1e-11 m.
- **AC-7** Given a square from two pairs of lines, when the pairs are named in the other order, then centre, direction and sizes stay the same within 1e-11 m.

## Design

- **Registry command(s):** `construct.build_cylinder@1`, `construct.build_cone@1`, `construct.build_slot@1`, `construct.build_rectangle@1`; W2 (dry-run R1). Params: `variant`, ordered input element handles, sizes with quantity kind and unit, thresholds. Result: `FittedFeature` of the primitive plus diagnostics.
- **Algorithm:** closed forms; cone half-angle by `fid_num::f::atan2` of radius difference over axial distance; rectangle from the four places where the lines of the pairs pass each other, seen along the normal of both mean directions: the centre is the mean of the corners, and the direction shares the deviation from square between the pairs, so that neither comes first. Each size is how far two opposite sides reach along the direction or across it, as the mean of both. For lines that are not square this is neither the length of a side nor the distance between two lines, but lies between them (at 0.1 rad, 40 mm long: 40.15 mm, where the side has 40.20 mm and the lines are 40.00 mm apart; at 1 mrad the three agree within 0.1 um). A square has no longer side: its direction is the one whose first components are larger. For a near square, noise decides which side is the length.
- **What decides where inputs differ:** the axis through two circles goes through both centres, because centres further apart than their own uncertainty say more than normals; the normals only have to agree with it. Between two holes of a slot the normal is the mean of both. A plane decides over a line or a centre that belongs in it, and an apex over the axis line.
- **What is measured:** `parallel` is the angle between two directions. `offset` is the distance between the two features across their common line or plane: for four lines, between the highest and the lowest at a corner. `axis` is the angle between the line through the centres of two circles and the mean of their normals: where circles are close together, a small offset tilts it a lot, so it has the angular threshold too.
- **Limits:** an angular threshold above 0.1 rad is refused (`InvalidParams`), before the inputs are looked at, wherever a variant compares directions.
- **Errors:** `InputCount`, `WrongInputKind`, `InvalidParams`, `Undefined` (two circles with one centre, a rectangle without area), `Mismatch` (inputs that should agree), `IllConditioned` (too small a distance), `Num`.
- **Determinism:** D0.
- **Performance budget:** < 5 microseconds per build [unverified until measured].
- **Crate:** `fid-construct` (module `elem_shape`).

## Test fixtures

`fixtures/cons/shape-defs-v1`: seeded generator with closed-form expectations and threshold-edge cases, CC-BY-4.0.

## Build prompt

> In crate `fid-construct` (pure Rust, f64, no I/O, no `unsafe`; depends on `fid-num` and `fid-fit` only), add module `elem_shape` implementing the `Construction` trait for cylinder (`axis_radius`, `circle_length`, `two_circles`), cone (`two_circles`, `axis_apex_angle`), slot (`two_circles`, `centre_line_sizes`) and rectangle (`two_line_pairs`, `centre_dir_sizes`), algorithm IDs `construct.build_<primitive>.<variant>@1.0.0`. Check coaxiality, coplanarity, parallelism, orthogonality and radius equality against explicit `ConstructParams` thresholds, returning `Mismatch{what, value, threshold}`, and `IllConditioned{measure, value, threshold}` for distances that are too small; average nearly equal inputs by arithmetic mean in input order and record the difference. Add registry data rows `construct.build_cylinder@1`, `construct.build_cone@1`, `construct.build_slot@1`, `construct.build_rectangle@1` (W2, dry-run R1, D0; CLI `fid construct build-<primitive>`; MCP `construct_build_<primitive>`; one journal event each with algorithm ID, input element IDs, parameter digest, output digest) and spec cards. Tests: `fixtures/cons/shape-defs-v1`, coaxiality and equal-radius errors, input-count errors, recompute harness, cross-target digests on x86-64/ARM64/wasm32, exact replay IDENTICAL. KNP-1: no FMA, transcendentals via `fid_num::f`, no `f64::min`/`max`, no HashMap/HashSet, no SIMD dispatch; deny `unwrap`/`expect`/`panic`. Acceptance: AC-1..AC-7 of spec node KRN.CONS.ELEM.SHAPE.

## Open questions

- Whether `cylinder.circle_length` takes the length along the circle normal or along the opposite direction by default; this leaf requires the sign explicitly.

- `slot.centre_line_sizes` puts the centre at the stored point of its line, which a caller cannot know. A command should not offer it; REQ-006 does not hold for it. A variant with a centre point, as the rectangle has, would be the way.
- The algorithm IDs keep `1.0.0` after the correction of 2026-12-15 (`rectangle.two_line_pairs` used the stored points of its lines): no manifest lists them as released (D-046 rule 2), and no command made these features yet, so no project can hold a result.
- Maintainer waiver 2026-12-15 (AGENTS rule 1): this page changed in the PR with the code, because it records what the code does.

## Children

_Leaf: none._
