---
id: KRN.CONS.OPS.PROJ
title: Projections onto planes and lines
level: 4
parent: KRN.CONS.OPS
kind: task
status: leaf
phase: P1a
size: S
owners: []
claimed_by:
built_in: [fid-construct]
satisfies: [REQ-KRN.CONS.OPS-001, REQ-KRN.CONS.OPS-002, REQ-KRN.CONS.OPS-004]
covers: [GOM.CON.15]
depends_on: [KRN.CONS.DECL, KRN.LSQ.TRAIT, KRN.NUM.FN]
side_effect: R1
determinism: D0
cli: []
mcp: []
journal: []
updated: 2026-12-02
---

# KRN.CONS.OPS.PROJ: Projections onto planes and lines

## Purpose

Orthogonal projections of a point, line or circle onto a plane, and of a point onto a line. Projecting a circle onto a plane that is not parallel to it gives an ellipse, so the module says which result type it returns and fails on the degenerate cases (a line perpendicular to the plane projects to a point).

## Scope

**In:** variants `construct.project.point_plane@1.0.0`, `point_line@1.0.0`, `line_plane@1.0.0` (line, or `Undefined{reason: projects_to_point}` when perpendicular within threshold), `circle_plane@1.0.0` (circle when parallel within threshold, ellipse otherwise, `IllConditioned` when edge-on); signed projection distance in diagnostics.
**Out:** projection onto meshes and CAD surfaces (`GEO.DIST`, used by `KRN.CONS.DERIV.SPT`); command and dispatch (`KRN.CONS.OPS.TABLE`).

## Requirements

- **REQ-KRN.CONS.OPS.PROJ-001** Each variant shall implement the `Construction` trait, return the orthogonal projection, and report the signed distance from input to target in the diagnostics.
- **REQ-KRN.CONS.OPS.PROJ-002** If a line is perpendicular to the target plane within the angular threshold, then `line_plane` shall return `Undefined{reason: projects_to_point}`.
- **REQ-KRN.CONS.OPS.PROJ-003** When a circle's plane is parallel to the target within the angular threshold, `circle_plane` shall return a circle; otherwise it shall return an ellipse, and if the circle plane is perpendicular to the target within the threshold, it shall return `IllConditioned{measure: "angle"}`.
- **REQ-KRN.CONS.OPS.PROJ-004** Each variant shall pass the `KRN.CONS.DECL` recompute-equivalence harness on fixture `fixtures/cons/proj-v1`.

## Acceptance criteria

- **AC-1** Given fixture `fixtures/cons/proj-v1` (1 000 seeded cases per variant), when each variant runs, then results agree with closed-form references within 1e-12 relative [unverified tolerance].
- **AC-2** Given a 10 mm circle tilted 60 degrees to the plane, then the projection is an ellipse with semi-axes 10 mm and 5 mm.
- **AC-3** (error path) Given a line 1e-10 rad from the plane normal with a 1e-8 rad threshold, then `line_plane` returns `Undefined{reason: projects_to_point}`.
- **AC-4** Given the harness, then repeat and replace-then-evaluate are bit-identical on x86-64, ARM64 and wasm32.

## Design

- **Registry command(s):** none; dispatched by `construct.project_element@1` in `KRN.CONS.OPS.TABLE`.
- **Algorithm:** closed-form projections; ellipse from the projected circle frame.
- **Errors:** `Undefined`, `IllConditioned`, `WrongInputKind`, `Num`.
- **Determinism:** D0.
- **Performance budget:** < 1 microsecond per projection [unverified until measured].
- **Crate:** `fid-construct` (module `ops_proj`).

## Test fixtures

`fixtures/cons/proj-v1`: seeded generator with closed-form references and degenerate cases, CC-BY-4.0.

## Build prompt

> In crate `fid-construct` (pure Rust, f64, no I/O, no `unsafe`; depends on `fid-num` and `fid-fit` only), add module `ops_proj` implementing the `Construction` trait for `construct.project.point_plane@1.0.0`, `point_line@1.0.0`, `line_plane@1.0.0` and `circle_plane@1.0.0`, with the signed distance in diagnostics, `Undefined{reason: projects_to_point}` for a perpendicular line, circle-or-ellipse output by the parallel threshold and `IllConditioned{measure: "angle"}` for an edge-on circle. No command rows here. Tests: `fixtures/cons/proj-v1`, tilted-circle ellipse, perpendicular-line case, `KRN.CONS.DECL` harness on x86-64/ARM64/wasm32. KNP-1: no FMA, transcendentals via `fid_num::f`, no `f64::min`/`max`, no HashMap/HashSet; deny `unwrap`/`expect`/`panic`. Acceptance: AC-1..AC-4 of spec node KRN.CONS.OPS.PROJ.

## Open questions

Build notes, 2026-12-01 (`fid-construct`, module `ops_proj`), revised 2026-12-02 after the independent review.

Deviations from the text above:

- **REQ-001, `point_line`.** The reported distance is the distance from the point to the line and is never negative: a line in space has no sides, so there is nothing to sign. A spec fix should word REQ-001 as signed for the plane targets and non-negative for the line target.
- **REQ-003, edge-on.** The test goes through the contract's `Condition::check`, which is strict: the angle left before edge-on must be below the threshold, and one equal to it passes ("within" excludes the boundary here, while the perpendicular line and the parallel circle include it). A circle whose computed `|m . n|` is exactly zero is inside the band of every positive threshold and is `IllConditioned` with value 0, like the rest of the band. REQ-003 is followed there, not the contract's rule that a construction tests `Undefined` first (`contract/error.rs`), under which that circle would be `Undefined` whatever the threshold; so the class of its error depends on the threshold. With a zero threshold the contract cannot build an `IllConditioned`, and the same circle is `Undefined{reason: zero_length}` (no ellipse with `b = 0` exists). `construct.build_cone.two_circles` (`KRN.CONS.ELEM.SHAPE`) treats equal radii the same way.
- **Design, errors.** Besides `projects_to_point`, `Undefined` carries `zero_length` for the edge-on case above. Under a threshold below 2^-1022 rad, a tilt so small that the projected direction or the major axis cannot be normalised (length below 2^-1022) is refused the same way (`projects_to_point` for the line, `zero_length` for the circle).
- **`projects_to_point` and the contract.** The reason was added to `UndefinedReason` of `KRN.CONS.DECL` (an additive change to its wire strings; the pinned list in `tests/contract.rs` grew by one). REQ-002 decides it against the threshold, whereas the contract's documentation reserved `Undefined` for exact tests; the leaf's wording was followed, as `KRN.CONS.OPS.MID` does for `parallel`. The review fix added a section to that documentation (`contract/error.rs`, "As practised") that lists where the constructions of the crate depart from its default rules. No decision record reconciles `Undefined` and `IllConditioned` for threshold bands across `KRN.CONS.DECL`, `KRN.CONS.OPS.MID`, `KRN.CONS.ELEM.PRIM` and this leaf; one is still owed (a decision file is outside a build's lane).
- **REQ-KRN.CONS.OPS-002, measured angle.** `Undefined` has only a reason, so a line refused within the threshold (AC-3's line) reaches the caller without its measured angle. The parent requirement, which this leaf lists under `satisfies`, asks for `Undefined` or `IllConditioned` "with the measured angle or distance", and REQ-KRN.CONS-002 for "the condition value"; only the edge-on circle's `IllConditioned` carries its angle. Closing this needs a value on `Undefined` in the contract or a spec fix, and neither is in a build's lane. REQ-002, REQ-003 and AC-3 of this leaf do not ask for the angle.
- **Thresholds below the rounding of the directions.** Both angles are measured between the normalised directions, and normalising rounds a direction by up to 2^-53 rad (1.1e-16). Directions that are exactly parallel or exactly perpendicular as supplied, but do not normalise to matching bits (a line direction `(7, 21, 21)` on a plane normal `(1, 3, 3)`), therefore measure up to a few 1e-16 rad apart: at most 3.5 x 2^-53 = 3.9e-16 rad by a first-order bound on the rounding of the two normalisations and of the cross or dot product, and at most 1.8e-16 rad over 400 000 exactly degenerate pairs run through the generator's copy of the arithmetic, of which 54 to 64 % measured a non-zero angle. So an angular threshold below that, zero included, does not single out the exact cases; the first build's note and module documentation, which said that a zero threshold refuses only the exact case, were wrong. Below the rounding, such a line comes back as a line whose direction is rounding noise within the plane, such a circle as an ellipse within a few units in the last place of the circle with a noise axis, and an exactly edge-on circle of general orientation as an ellipse whose minor semi-axis is `r` times that rounding. The foot, the normal and the major semi-axis are right in each case, and the direction lies in the target plane. From 1e-15 rad up every exactly degenerate input is inside its band, so the usual thresholds are not affected. Recognising the exact cases under any threshold needs tests on the directions as supplied, in exact arithmetic: in binary64 the cross product of exactly parallel supplied directions is exactly zero (barring overflow), but so is that of some directions less than 1e-16 rad apart, and the dot product of exactly perpendicular ones is not zero in general. Exact predicates are the business of `KRN.NUM.PRED` (open); nothing of the kind was written here. Test: `thresholds_below_the_rounding_of_the_directions_do_not_single_out_exact_cases`.
- **`depends_on`.** The module calls `fid_num::red::norm2` directly (every length), so the leaf uses `KRN.NUM.RED`, which its `depends_on` does not list; it reaches that node only through `KRN.LSQ.TRAIT`. `KRN.CONS.AUTO.PAIR`, which calls the same function, lists it. The frontmatter is outside a build's lane: a spec fix should add `KRN.NUM.RED`.
- **AC-1.** "1e-12 relative" is taken relative to the case scale (the largest input coordinate or radius) for positions and distances, absolutely for unit directions, and relative to their own value for radii and semi-axes. The first build put a floor of 1 m under the case scale; the review fix removed it from the tests and from the generator's own check (149 of the 4 000 cases have every position and radius below 1 m).
- **AC-4.** After the review fix the tests ran on x86-64 Linux and on wasm32-wasip1 under Node's WASI (not the CI's wasmtime). ARM64 has not been run, by the build, by the review or by the fix: no ARM64 machine or emulator was at hand. That leg of AC-4 is demonstrated only once the macOS job of the pull request (`test-macos` in `.github/workflows/rust.yml`, on `macos-latest`; that this runner is ARM64 is [unverified]) has passed on these pins, and must not be taken as shown before then. Every output bit of the 4 000 fixture cases, and digests of the outputs after each input replacement, are pinned, so CI asserts the same bits on each platform it runs. The pins come from a binary64 repetition of the module's pinned arithmetic in the generator, not from running the crate.
- **Size.** The module has about 265 lines of code, above the ~200 of size S (four variants at about 45 lines of contract code each).
- **Performance budget.** No benchmark; an ad-hoc release run of the first build gave about 0.07 to 0.33 microseconds per projection [unverified]. The review fix added two cross products to the ellipse path, and nothing was measured again.

Choices where the text left room:

- **Diagnostics.** The contract's `evaluate` returns only the element, so each variant also has `evaluate_with_diagnostics`, which returns `ProjectionDiagnostics { signed_distance_m }` with it (the pattern of `elem_shape`). The distance is measured from the input's locating point (the point, the line's point, the circle's centre) to the target plane and is positive on the side of the plane's sign-normalised normal (REQ-KRN.LSQ.TRAIT-007). It therefore does not depend on the sign of the supplied normal, and it changes sign where that rule is discontinuous. A distance or a coordinate of zero is `+0.0`, also for inputs written with `-0.0`.
- **Thresholds.** Angles are `atan2(|a x b|, |a . b|)` in [0, pi/2]; the angle itself is what is compared with the threshold and reported, not its sine or tangent. "Within the angular threshold" is inclusive (`<=`) for the perpendicular line and for the parallel circle. The parallel test comes first, so above pi/4, where the parallel and edge-on bands overlap, the result is a circle. The point variants read no threshold.
- **Results.** Line: through the foot of the input line's point, direction `n x (u x n)` normalised (`n` the plane normal, `u` the line direction). Circle, when parallel within the threshold: centre at the foot of the centre, the plane's normal, the input radius; the foreshortening of at most `r threshold^2 / 2` is ignored. Ellipse: major axis along `n x ((m x n) x n)` normalised (`m` the circle normal), `a = r`, `b = r |m . n|` with `|m . n|` limited to 1. `m x n` is the direction common to both planes; the first build normalised it as computed, and the rounding of that cross product, which is large beside it when the planes are nearly parallel, put the axis out of the target plane: by 7.8e-10 for the review's planes 2.7e-8 rad apart, by up to 1.9e-10 over the ellipses of `degenerate.tsv` (threshold 1e-8 rad), and by 0.18 (10 degrees) under a zero threshold for planes parallel to rounding. The outer products, as for the line, leave that rounding no component along the normal: at most 1.7e-16 over the ellipses of the 1 000-case file, those of `degenerate.tsv` and 4 400 random orientations at tilts from 1e-15 to 1 (the generator's copy of the arithmetic, measured against the supplied normal in exact arithmetic). Within the plane the axis stays conditioned by 1 / tilt (an error of about `1e-16 / tilt` rad): under a threshold that lets through a tilt of the order of that rounding, the axis is rounding noise within the plane. The review fix removed only the part along the normal.
- **Inputs.** Kinds are strict (`point`, `line3`, `circle3`, `plane`): a feature centre is not taken for a point, which is the kind normalisation of `KRN.CONS.OPS.TABLE`. Roles are the halves of the variant name, in input order (`point`/`plane`, `point`/`line`, `line`/`plane`, `circle`/`plane`). When both inputs have the wrong kind, the first is the one reported.
- **Fixture.** The references are exact rational closed forms with 80-digit square roots (`fixtures/cons/make_proj_fixtures.py`); the worst difference over the 4 000 cases is 2.2e-15, which the generator prints. Coordinates span 1 mm to 1 km. The cases stay 0.02 rad away from the degenerate angles (those are in `degenerate.tsv`, where a computed direction is compared with a tolerance scaled by its conditioning), and a case whose computed direction has a first component below 1e-3 is redrawn, because the sign rule is discontinuous there. That guard is far wider than the discontinuity, and it was kept, because narrowing it redraws the fixture. The independent review probed the excluded region with the crate and reported no defect: over 1 320 line and circle cases with the exact first component between 1e-17 and 1e-3, no sign flip and at most 9.1e-16 from the exact sign-ruled direction where that component is 4e-16 or more, and below that 22 results that are the negative of the exact direction, which is the same line or axis [unverified here: the review's figures, not repeated in the fix]. The review fix changed the pins of the ellipse axes (the three axis columns of 612 rows of `circle_plane.pins.tsv`, by at most 38 units in the last place, and the three `circle_plane` digests in `pins.txt`) and no reference.
- **Not reached, so not tested.** The arm for another primitive in the three input readers, with the helper that builds its error (`Inputs::feature` has already refused every other kind), and the `Num` arm of `unit_or` (no direction that reaches it has a component or a length that is not finite); both are defensive. So are the checks on the point-to-line distance and on the minor semi-axis, which cannot change a value (a length from `fid_num::red::norm2` is finite and not a negative zero; `r |m . n|` lies in `[+0, r]`).
- **Numeric errors.** An intermediate or a result that is not finite is `Num`, also where the exact result would be representable (a difference of coordinates overflows once one of them exceeds about 9e307 m). The error names the variant (`construct.project.<variant>`), with one exception: a distance from a point to a line that is beyond the binary64 range where the foot is not comes from `fid_num::red::norm2` and carries that operation's name (`red.norm2`).
- **Not in this leaf.** Spec cards and command rows for `construct.project_element@1` (`KRN.CONS.OPS.TABLE`).

## Children

_Leaf: none._
