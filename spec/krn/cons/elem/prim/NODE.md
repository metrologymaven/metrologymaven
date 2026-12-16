---
id: KRN.CONS.ELEM.PRIM
title: Definitional point, line, plane, circle and sphere builds
level: 4
parent: KRN.CONS.ELEM
kind: feature
status: leaf
phase: P1a
size: M
owners: []
claimed_by:
satisfies: [REQ-KRN.CONS.ELEM-001, REQ-KRN.CONS.ELEM-004, REQ-KRN.CONS.ELEM-005]
covers: [GOM.CON.01, GOM.CON.02, GOM.CON.03, GOM.CON.04, GOM.CON.09, PCD.CON.01, PW.CON.04]
depends_on: [KRN.CONS.DECL, KRN.CONS.OPS.CMD, KRN.LSQ.TRAIT, KRN.NUM.LA, KRN.NUM.FN, KRN.MAN.CARD]
side_effect: W2
determinism: D0
cli: [fid construct build-point, fid construct build-line, fid construct build-plane, fid construct build-circle, fid construct build-sphere]
mcp: [construct_build_point, construct_build_line, construct_build_plane, construct_build_circle, construct_build_sphere]
journal: [construct.build_point@1, construct.build_line@1, construct.build_plane@1, construct.build_circle@1, construct.build_sphere@1]
built_in: [fid-construct, fid-construct-cmd]
built_pr: 890
updated: 2026-12-15
---

# KRN.CONS.ELEM.PRIM: Definitional point, line, plane, circle and sphere builds

## Purpose

Builds the basic primitives from other elements by definition, with no fitting: a point at a circle's centre, a line through two points, a plane through three points or through a point normal to a line, a circle through three points, a sphere through four points or from a centre and a radius. These are the everyday "construct" steps of every incumbent.

## Scope

**In:** the variant table below, each a `Construction` with algorithm ID `construct.build_<primitive>.<variant>@1.0.0`, documented input roles and minimum counts; conditioning checks with explicit thresholds; the five registry commands; spec cards.

| Primitive | Variants |
|---|---|
| point | `coords` (from a quantity triple), `centre_of` (circle, sphere, slot, rectangle, ellipse), `apex_of` (cone), `along_axis` (line plus signed distance) |
| line | `two_points`, `axis_of` (cylinder, cone, slot centre line), `point_direction` (point plus a line or plane normal), `normal_through` (plane plus point) |
| plane | `three_points`, `point_normal` (point plus line), `line_point`, `two_lines` (intersecting or parallel) |
| circle | `three_points` (3D), `centre_axis_radius` (point, line, radius) |
| sphere | `four_points`, `centre_radius` |

**The commands offer** 15 of the 16 variants. `along_axis` is in the kernel only: it counts from the stored point of a line, which is the foot of a perpendicular or a centroid and says nothing to a caller. `construct.offset_element@1` moves a point that the caller names.

**Out:** cylinder, cone, slot and rectangle (`KRN.CONS.ELEM.SHAPE`); best fit through many elements (`KRN.CONS.ELEM.FITC`); pairwise operations such as intersections (`KRN.CONS.OPS`).

## Requirements

- **REQ-KRN.CONS.ELEM.PRIM-001** The module shall implement every variant in the table as a `Construction` with its documented input roles, and the result shall be the exact geometric definition (for example the unique circle through three non-collinear points).
- **REQ-KRN.CONS.ELEM.PRIM-002** If inputs are fewer than the variant needs or of the wrong kind, then the build shall return `InputCount` or `WrongInputKind` naming the input index.
- **REQ-KRN.CONS.ELEM.PRIM-003** If inputs are degenerate beyond a `ConstructParams` threshold (coincident points, collinear points for a plane or circle, coplanar points for a sphere, parallel line and normal), then the build shall return `IllConditioned` with the measured distance or angle.
- **REQ-KRN.CONS.ELEM.PRIM-004** Results shall be sign-normalised by the `KRN.LSQ.TRAIT` rules so the same inputs in the same order give bit-identical parameters on x86-64, ARM64 and wasm32.
- **REQ-KRN.CONS.ELEM.PRIM-005** When a command is committed, the system shall journal one `construct.build_<primitive>@1` event with algorithm ID, input element IDs, parameter digest and output digest.
- **REQ-KRN.CONS.ELEM.PRIM-006** If a call names a radius, a coordinate or a threshold that its variant does not read, then the command shall refuse the call and name it.
- **REQ-KRN.CONS.ELEM.PRIM-007** If two lines do not meet, then the refusal shall name the distance at which they pass each other.
- **REQ-KRN.CONS.ELEM.PRIM-008** If a stored value does not have the algorithm, the number and roles of inputs, the thresholds and the lengths of one variant of its command, or if its feature does not have the radius or the coordinates of its parameters, then the project shall be refused.
- **REQ-KRN.CONS.ELEM.PRIM-009** If two lines count as parallel and are less than 0.1 mm apart, then `two_lines` shall refuse the call whatever `distance_threshold` it names.
- **REQ-KRN.CONS.ELEM.PRIM-010** If a call names no `distance_threshold` and the radius of a circle through three points or of a sphere through four is more than 100 times the smallest distance of a point from the line or the plane through the others, then the command shall refuse the call and say about how many times as large an error in a point comes out in the centre.

## Acceptance criteria

- **AC-1** Given fixture `fixtures/cons/prim-defs-v1` (500 seeded cases per variant with closed-form expected results), when each `fid construct build-<primitive> --variant <v> --json` runs, then parameters agree with the expected values within 1e-12 relative [unverified tolerance].
- **AC-2** Given three points 1e-13 m from collinear and a threshold of 1e-9 m, when `build-plane --variant three_points` runs, then the kernel returns `IllConditioned` with the measure `distance`, the value and the threshold, and the command refuses the call, says the distance and journals nothing.
- **AC-3** Given `build-sphere --variant four_points` with three inputs, then the kernel returns `InputCount{expected: 4, got: 3}`, and the command refuses the call as one that needs four inputs.
- **AC-4** Given each variant, when the `KRN.CONS.DECL` harness runs, then repeat and replace-then-evaluate are bit-identical, and digests match on x86-64, ARM64 and wasm32.
- **AC-5** Given a committed case, when replayed in exact mode, then the outcome is `IDENTICAL`.
- **AC-6** Given a project with fitted features, when a circle is built around the centre of a fitted circle and square to a line that was itself built, then it has the numbers worked out by hand, is there in a later session, and an undo takes the last element away.
- **AC-7** (error path) Given two lines that pass each other at 2 um, when `build-plane --variant two_lines` runs without a threshold, then the refusal says 2 um; with a threshold of 10 um the plane is made.
- **AC-8** (error path) Given two parallel lines 2 nm apart, when `build-plane --variant two_lines` runs, then it is refused with the distance.
- **AC-9** (error path) Given three points 100 mm apart of which the middle one lies 0.101 mm beside the line through the others, when `build-circle --variant three_points` runs without a threshold, then it is refused, with the radius of 12.4 m in the text; with a threshold of 0.1 mm the circle is made.
- **AC-10** Given a cylinder, a cone, a slot and a rectangle, then `apex_of`, `axis_of` and `centre_of` give their points and lines, and a cylinder in the place of a line is refused with `axis_of` named.

## Design

- **Registry command(s):** `construct.build_point@1`, `construct.build_line@1`, `construct.build_plane@1`, `construct.build_circle@1`, `construct.build_sphere@1`; W2 (dry-run R1). Params: `variant`, ordered input element handles, numeric parameters with quantity kind and unit (radius, distance), thresholds. Result: `FittedFeature` of the primitive.
- **Thresholds of a call that names none.** 0.1 mm for a distance that decides a direction (two points, or a point beside the line or plane through the others): 1 um of noise then turns the result by about 0.01 rad. The 1e-9 m of the other construction commands would let noise alone decide.
- **A centre is worse off than a direction.** An error in the points comes out in the centre of a circle or a sphere one to three times r / h as large, where h is the smallest distance of a point from the line or the plane through the others (20 000 random cases each). Three points on a line of 100 mm, the middle one 0.1 mm beside it, give a radius of 12 m that moves by 0.12 m for 1 um. So a call that names no threshold needs h of at least r / 100, where 1 um becomes up to about 0.2 mm. A caller who names the threshold names h.
- **Two lines.** For `two_lines` the distance is the largest one at which two lines may pass each other, 1e-9 m, and 1e-3 rad is the largest angle that counts as parallel. Between parallel lines the distance decides how the plane lies, so there it has a limit of its own, 0.1 mm, which a call can raise and not lower; `line_point` with a threshold of its own is there for lines that are closer. A threshold that a variant does not read is refused in a call and null in the value.
- **The commands** follow `KRN.CONS.OPS.CMD`: one table `BUILDS` with kinds, named lengths and thresholds for each variant, from which the checks, the schemas and the texts come. The inputs are features with a current value in the active stage. A feature in the place of a point or a line is refused with the variant that makes one of it, such as the centre of a circle, the apex of a cone or the axis of a cylinder: which one is meant is for the caller to say.
- **The check on opening** goes by the row of the variant. The radius and the coordinates of the call have to be those of the feature, and the inputs have the roles of the variant, each element once. Otherwise the feature is not computed again, because the values of the inputs are not at hand there; a value that was forged together with its digests takes a signature or a replay to find.
- **The sign of a direction** follows the rule of `KRN.LSQ.TRAIT`, so it says neither which point came first nor which side is outside, and noise can turn it round. The texts of the commands say so; commands for which the side matters ask for it.
- **Algorithm:** closed forms; circle through three points by the perpendicular-bisector solve with `fid_num::la` (3 x 3), sphere through four points by a 3 x 3 linear solve; collinearity and coplanarity measured as distances: the height of the triangle over its longest side, and of the tetrahedron over its largest face.
- **Errors:** `InputCount`, `WrongInputKind`, `IllConditioned`, `Num`.
- **Determinism:** D0.
- **Performance budget:** < 2 microseconds per build [unverified until measured].
- **Crates:** `fid-construct` (module `elem_prim`) for the mathematics, `fid-construct-cmd` (module `build`) for the commands.

## Test fixtures

`fixtures/cons/prim-defs-v1`: seeded generator with closed-form expectations and near-degenerate cases, CC-BY-4.0.

## Build prompt

> In crate `fid-construct` (pure Rust, f64, no I/O, no `unsafe`; depends on `fid-num` and `fid-fit` only), add module `elem_prim` implementing the `Construction` trait for every variant of point (`coords`, `centre_of`, `apex_of`, `along_axis`), line (`two_points`, `axis_of`, `point_direction`, `normal_through`), plane (`three_points`, `point_normal`, `line_point`, `two_lines`), circle (`three_points`, `centre_axis_radius`) and sphere (`four_points`, `centre_radius`), with algorithm IDs `construct.build_<primitive>.<variant>@1.0.0`. Use closed forms and `fid_num::la` small solves; return `InputCount`, `WrongInputKind` or `IllConditioned{measure, value, threshold}` with explicit thresholds from `ConstructParams`; sign-normalise results as in `fid-fit`. Add registry data rows `construct.build_point@1`, `construct.build_line@1`, `construct.build_plane@1`, `construct.build_circle@1`, `construct.build_sphere@1` (W2, dry-run R1, D0; CLI `fid construct build-<primitive>`; MCP `construct_build_<primitive>`; one journal event each with algorithm ID, input element IDs, parameter digest, output digest) and spec cards. Tests: `fixtures/cons/prim-defs-v1` closed-form agreement, near-collinear plane error, input-count error, recompute harness and cross-target digests on x86-64/ARM64/wasm32, exact replay IDENTICAL. KNP-1: no FMA, transcendentals via `fid_num::f`, no `f64::min`/`max`, no HashMap/HashSet, no SIMD dispatch; deny `unwrap`/`expect`/`panic`. Acceptance: AC-1..AC-5 of spec node KRN.CONS.ELEM.PRIM.

## Open questions

- Incumbents offer more variants (for example a point as the projection of one point onto another element) [unverified]; projections belong to `KRN.CONS.OPS`, and further variants are added by minor algorithm versions.
- AC-5 waits for the replay of a project (`TRUST.REPLAY.RUN`). The tests show that the same call gives the same value, bit for bit.
- A threshold from the uncertainty of the points would be better than a fixed distance or a fixed ratio. It needs the covariance of the features.
- The result does not say how far an error in the inputs is magnified when a caller names the threshold. That belongs to the propagation of uncertainty.
- Maintainer waiver 2026-12-15 (AGENTS rule 1): this page changed in the PR with the code, because it records what the code does.

## Children

_Leaf: none._
