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
updated: 2026-11-17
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

Build notes, 2026-12-01 (`fid-construct`, module `ops_proj`), for review.

Deviations from the text above:

- **REQ-001, `point_line`.** The reported distance is the distance from the point to the line and is never negative: a line in space has no sides, so there is nothing to sign.
- **REQ-003, edge-on.** The test goes through the contract's `Condition::check`, which is strict: the angle left before edge-on must be below the threshold, and one equal to it passes ("within" excludes the boundary here, while the perpendicular line and the parallel circle include it). With a zero threshold the contract cannot build an `IllConditioned`, so an exactly edge-on circle is `Undefined{reason: zero_length}` (no ellipse with `b = 0` exists); with a positive threshold it is `IllConditioned` with value 0.
- **Design, errors.** Besides `projects_to_point`, `Undefined` carries `zero_length` for the edge-on case above. Under a zero threshold a tilt so small that the projected direction or the major axis cannot be normalised (length below 2^-1022) is refused the same way (`projects_to_point` for the line, `zero_length` for the circle).
- **`projects_to_point` and the contract.** The reason was added to `UndefinedReason` of `KRN.CONS.DECL` (an additive change to its wire strings; the pinned list in `tests/contract.rs` grew by one). REQ-002 decides it against the threshold, whereas the contract's documentation reserves `Undefined` for exact tests; the leaf's wording was followed, as `KRN.CONS.OPS.MID` does for `parallel`. With a zero threshold only the exact case is refused.
- **AC-1.** "1e-12 relative" is taken relative to the case scale (the largest input coordinate or radius, at least 1 m) for positions and distances, absolutely for unit directions, and relative to their own value for radii and semi-axes.
- **AC-4.** At build time the tests ran on x86-64 Linux and on wasm32-wasip1; ARM64 was not run. Every output bit of the 4 000 fixture cases, and digests of the outputs after each input replacement, are pinned, so CI asserts the same bits on each platform it runs. The pins come from a binary64 repetition of the module's pinned arithmetic in the generator, not from running the crate.
- **Size.** The module has about 265 lines of code, above the ~200 of size S (four variants at about 45 lines of contract code each).
- **Performance budget.** No benchmark; an ad-hoc release run gave about 0.07 to 0.33 microseconds per projection [unverified].

Choices where the text left room:

- **Diagnostics.** The contract's `evaluate` returns only the element, so each variant also has `evaluate_with_diagnostics`, which returns `ProjectionDiagnostics { signed_distance_m }` with it (the pattern of `elem_shape`). The distance is measured from the input's locating point (the point, the line's point, the circle's centre) to the target plane and is positive on the side of the plane's sign-normalised normal (REQ-KRN.LSQ.TRAIT-007). It therefore does not depend on the sign of the supplied normal, and it changes sign where that rule is discontinuous.
- **Thresholds.** Angles are `atan2(|a x b|, |a . b|)` in [0, pi/2]. "Within the angular threshold" is inclusive (`<=`) for the perpendicular line and for the parallel circle. The parallel test comes first, so above pi/4, where the parallel and edge-on bands overlap, the result is a circle. The point variants read no threshold.
- **Results.** Line: through the foot of the input line's point, direction `n x (u x n)` normalised (`n` the plane normal, `u` the line direction). Circle, when parallel within the threshold: centre at the foot of the centre, the plane's normal, the input radius; the foreshortening of at most `r threshold^2 / 2` is ignored. Ellipse: major axis along `m x n` (`m` the circle normal; the direction common to both planes), `a = r`, `b = r |m . n|`.
- **Inputs.** Kinds are strict (`point`, `line3`, `circle3`, `plane`): a feature centre is not taken for a point, which is the kind normalisation of `KRN.CONS.OPS.TABLE`. Roles are the halves of the variant name, in input order (`point`/`plane`, `point`/`line`, `line`/`plane`, `circle`/`plane`).
- **Fixture.** The references are exact rational closed forms with 80-digit square roots (`fixtures/cons/make_proj_fixtures.py`); the worst difference over the 4 000 cases is 2.2e-15, which the generator prints. Coordinates span 1 mm to 1 km. The cases stay 0.02 rad away from the degenerate angles (those are in `degenerate.tsv`, where a computed direction is compared with a tolerance scaled by its conditioning), and a case whose computed direction has a first component below 1e-3 is redrawn, because the sign rule is discontinuous there.
- **Not in this leaf.** Spec cards and command rows for `construct.project_element@1` (`KRN.CONS.OPS.TABLE`).

## Children

_Leaf: none._
