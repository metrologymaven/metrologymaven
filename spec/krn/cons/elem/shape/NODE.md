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
depends_on: [KRN.CONS.DECL, KRN.CONS.OPS.CMD, KRN.LSQ.TRAIT, KRN.NUM.LA, KRN.NUM.FN, KRN.MAN.CARD]
side_effect: W2
determinism: D0
cli: [fid construct build-cylinder, fid construct build-cone, fid construct build-slot, fid construct build-rectangle]
mcp: [construct_build_cylinder, construct_build_cone, construct_build_slot, construct_build_rectangle]
journal: [construct.build_cylinder@1, construct.build_cone@1, construct.build_slot@1, construct.build_rectangle@1]
built_in: [fid-construct, fid-construct-cmd]
built_pr: 892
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

**The commands offer** seven of the nine variants. `circle_length` is in the kernel only: a cylinder has no ends here, so the length would do nothing. `centre_line_sizes` is in the kernel only: it puts the centre at the stored point of a line, which a caller cannot know.

The other commands take the four shapes as inputs, as `KRN.CONS.OPS.CMD`, `KRN.CONS.REL.CMD`, `KRN.CONS.ELEM.PRIM` and `KRN.CONS.ELEM.FITC` say.

**Out:** point, line, plane, circle and sphere (`KRN.CONS.ELEM.PRIM`); fitted versions (`KRN.LSQ.AXIS`, `KRN.LSQ.PLAN2D`); best fit through centres (`KRN.CONS.ELEM.FITC`).

## Requirements

- **REQ-KRN.CONS.ELEM.SHAPE-001** The module shall implement every variant in the table as a `Construction` with documented input roles, giving the exact geometric definition.
- **REQ-KRN.CONS.ELEM.SHAPE-002** If inputs required to be coaxial, coplanar, parallel, orthogonal or of equal radius differ beyond the matching `ConstructParams` threshold, then the build shall return `Mismatch` with the measured angle, distance or radius difference.
- **REQ-KRN.CONS.ELEM.SHAPE-003** If inputs are fewer than the variant needs or of the wrong kind, then the build shall return `InputCount` or `WrongInputKind`.
- **REQ-KRN.CONS.ELEM.SHAPE-004** Where a variant averages two nearly equal inputs (for example two equal-radius circles), it shall use the arithmetic mean in input order and record the measured difference in the result diagnostics.
- **REQ-KRN.CONS.ELEM.SHAPE-005** When a command is committed, the system shall journal one `construct.build_<primitive>@1` event with algorithm ID, input element IDs, parameter digest and output digest.
- **REQ-KRN.CONS.ELEM.SHAPE-006** Where a variant takes lines, the place of their stored points on them shall not change the result beyond rounding.
- **REQ-KRN.CONS.ELEM.SHAPE-007** When a cone is built from an axis, an apex and a half-angle, the command shall take the side to which it opens as a direction from the caller.
- **REQ-KRN.CONS.ELEM.SHAPE-008** If the inputs of a slot or of a cone through two circles are so close that noise decides its direction or its apex, then the command shall refuse them.
- **REQ-KRN.CONS.ELEM.SHAPE-009** If a stored value does not have the algorithm, the number of inputs, the thresholds, the sizes, the side and the measured differences of one variant of its command, then the project shall be refused.
- **REQ-KRN.CONS.ELEM.SHAPE-010** If inputs differ by more than a call allows, then the refusal shall name thresholds with which the next call succeeds.

## Acceptance criteria

- **AC-1** Given fixture `fixtures/cons/shape-defs-v1` (300 seeded cases per variant with closed-form expected results), when each `fid construct build-<primitive> --variant <v> --json` runs, then parameters agree within 1e-12 relative [unverified tolerance].
- **AC-2** Given two circles whose axes differ by 1e-3 rad with an angular threshold of 1e-6 rad, when `build-cylinder --variant two_circles` runs, then it returns `Mismatch{what: "parallel", value: 1e-3}` and journals nothing.
- **AC-3** Given a cone `two_circles` with equal radii, then it returns `IllConditioned{measure: "distance", value: 0}` (a cylinder, not a cone).
- **AC-6** Given four lines around a rectangle of 40 mm by 20 mm, two of them 4 mrad from parallel, when their stored points are moved along them by metres, then sizes, centre and direction stay the same within 1e-11 m.
- **AC-4** Given each variant, when the `KRN.CONS.DECL` harness runs, then repeat and replace-then-evaluate are bit-identical, and digests match on x86-64, ARM64 and wasm32.
- **AC-5** Given a committed case, when replayed in exact mode, then the outcome is `IDENTICAL`.
- **AC-7** Given a project with two holes whose radii differ by 1 um, when `build-slot --variant two_circles` runs without a threshold, then the refusal says 1e-6 m and nothing is journalled; with that threshold the slot is made, and its value has the difference.
- **AC-8** Given a project, when a cylinder, two cones, a slot and a rectangle are built, then each is there in a later session as a feature of its kind with the numbers worked out by hand.

## Design

- **Registry command(s):** `construct.build_cylinder@1`, `construct.build_cone@1`, `construct.build_slot@1`, `construct.build_rectangle@1`; W2 (dry-run R1). Params: `variant`, ordered input element handles, sizes with quantity kind and unit, thresholds. Result: `FittedFeature` of the primitive plus diagnostics.
- **The commands** are rows of the table `BUILDS` of `KRN.CONS.ELEM.PRIM`, with the same checks, schemas and event. What they have beside: the thresholds say how far inputs may differ (1e-6 rad and 1e-9 m if omitted), and the value has `diagnostics` with the differences that were measured.
- **Fitted features never agree within 1e-9 m.** So a refusal has every difference that stands in the way, and a caller needs one more call and not three. The defaults stay strict: what is close enough is for the caller to say. A difference that is smaller than another one in the same unit can be missing from the list, since allowing that one allows it too.
- **The side of a cone.** The sign of a stored direction follows from its first component that is not 0, so noise can decide it. The caller gives `toward`, at least 0.1 rad away from square to the axis, and the kernel's parameter `flip` is worked out from it.
- **What noise decides** is refused: a slot whose centres are less than 0.1 mm apart, where 1 um turns it by 0.01 rad, and a cone through two circles with a half-angle below 1e-3 rad, whose apex is more than a thousand radii away. Such circles are those of a cylinder. A caller who names the half-angle may name a small one.
- **Sizes:** the length of a slot is the distance between the centres of its ends. The length of a rectangle is its longer side.
- **Algorithm:** closed forms; cone half-angle by `fid_num::f::atan2` of radius difference over axial distance; rectangle from the four places where the lines of the pairs pass each other, seen along the normal of both mean directions: the centre is the mean of the corners, each size the mean of two opposite sides, and the direction shares the deviation from square between the pairs, so that neither comes first.
- **Limits:** inputs may differ by at most 0.1 rad from parallel or square, whatever the caller allows.
- **Errors:** `InputCount`, `WrongInputKind`, `Mismatch` (inputs that should agree), `IllConditioned` (too small a distance), `Num`.
- **Determinism:** D0.
- **Performance budget:** < 5 microseconds per build [unverified until measured].
- **Crates:** `fid-construct` (module `elem_shape`) for the mathematics, `fid-construct-cmd` (modules `build` and `shapes`) for the commands.

## Test fixtures

`fixtures/cons/shape-defs-v1`: seeded generator with closed-form expectations and threshold-edge cases, CC-BY-4.0.

## Build prompt

> In crate `fid-construct` (pure Rust, f64, no I/O, no `unsafe`; depends on `fid-num` and `fid-fit` only), add module `elem_shape` implementing the `Construction` trait for cylinder (`axis_radius`, `circle_length`, `two_circles`), cone (`two_circles`, `axis_apex_angle`), slot (`two_circles`, `centre_line_sizes`) and rectangle (`two_line_pairs`, `centre_dir_sizes`), algorithm IDs `construct.build_<primitive>.<variant>@1.0.0`. Check coaxiality, coplanarity, parallelism, orthogonality and radius equality against explicit `ConstructParams` thresholds, returning `IllConditioned{measure, value, threshold}`; average nearly equal inputs by arithmetic mean in input order and record the difference. Add registry data rows `construct.build_cylinder@1`, `construct.build_cone@1`, `construct.build_slot@1`, `construct.build_rectangle@1` (W2, dry-run R1, D0; CLI `fid construct build-<primitive>`; MCP `construct_build_<primitive>`; one journal event each with algorithm ID, input element IDs, parameter digest, output digest) and spec cards. Tests: `fixtures/cons/shape-defs-v1`, coaxiality and equal-radius errors, input-count errors, recompute harness, cross-target digests on x86-64/ARM64/wasm32, exact replay IDENTICAL. KNP-1: no FMA, transcendentals via `fid_num::f`, no `f64::min`/`max`, no HashMap/HashSet, no SIMD dispatch; deny `unwrap`/`expect`/`panic`. Acceptance: AC-1..AC-5 of spec node KRN.CONS.ELEM.SHAPE.

## Open questions

- Whether `cylinder.circle_length` takes the length along the circle normal or along the opposite direction by default; this leaf requires the sign explicitly.

- `slot.centre_line_sizes` puts the centre at the stored point of its line, which a caller cannot know. The command does not offer it; REQ-006 does not hold for it. A variant with a centre point, as the rectangle has, would be the way.
- The algorithm IDs keep `1.0.0` after the correction of 2026-12-15 (`rectangle.two_line_pairs` used the stored points of its lines): no command made these features yet, so no project can hold a result.
- AC-5 waits for the replay of a project (`TRUST.REPLAY.RUN`). The tests show that the same call gives the same value, bit for bit.
- Maintainer waiver 2026-12-15 (AGENTS rule 1): this page changed in the PR with the code, because it records what the code does.

## Children

_Leaf: none._
