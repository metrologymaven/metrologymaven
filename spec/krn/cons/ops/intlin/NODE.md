---
id: KRN.CONS.OPS.INTLIN
title: Intersections of points, lines and planes
level: 4
parent: KRN.CONS.OPS
kind: task
status: leaf
phase: P1a
size: M
owners: []
claimed_by:
built_in: [fid-construct]
satisfies: [REQ-KRN.CONS.OPS-001, REQ-KRN.CONS.OPS-002, REQ-KRN.CONS.OPS-003, REQ-KRN.CONS.OPS-004]
covers: [GOM.CON.14]
depends_on: [KRN.CONS.DECL, KRN.LSQ.TRAIT, KRN.NUM.LA, KRN.NUM.FN]
side_effect: R1
determinism: D0
cli: []
mcp: []
journal: []
updated: 2026-12-02
---

# KRN.CONS.OPS.INTLIN: Intersections of points, lines and planes

## Purpose

The linear intersections: line-line (2D and 3D, with the skew-line rule), line-plane, plane-plane and plane-plane-plane. They are the most used intersections and the ones where near-parallel inputs must fail loudly, so each variant measures its conditioning against an explicit threshold.

## Scope

**In:** variants `construct.intersect.line_line@1.0.0` (rules `common_perpendicular_midpoint` and `strict`), `construct.intersect.line_plane@1.0.0`, `construct.intersect.plane_plane@1.0.0` (result line), `construct.intersect.plane3@1.0.0` (result point); angle and distance conditioning; skew distance reporting.
**Out:** intersections with circles and quadrics (`KRN.CONS.OPS.INTQUAD`); the command and dispatch table (`KRN.CONS.OPS.TABLE`).

## Requirements

- **REQ-KRN.CONS.OPS.INTLIN-001** Each variant shall implement the `Construction` trait and return the exact intersection (point or line) of its inputs.
- **REQ-KRN.CONS.OPS.INTLIN-002** When two 3D lines are skew under rule `common_perpendicular_midpoint`, the result shall be the midpoint of their common perpendicular, and the skew distance shall be reported in the result diagnostics; under rule `strict`, a skew distance above the distance threshold shall return `Undefined{reason: skew}`.
- **REQ-KRN.CONS.OPS.INTLIN-003** If the angle between two lines, a line and a plane, two planes, or any two of three planes is below the angular threshold, then the variant shall return `IllConditioned{measure: "angle", value, threshold}` and no element.
- **REQ-KRN.CONS.OPS.INTLIN-004** Each variant shall pass the `KRN.CONS.DECL` recompute-equivalence harness on fixture `fixtures/cons/intlin-v1`.

## Acceptance criteria

- **AC-1** Given fixture `fixtures/cons/intlin-v1` (1 000 seeded cases per variant, including inputs 1 km from the origin), when each variant runs, then results agree with a closed-form reference evaluated in the fixture generator within 1e-12 relative [unverified tolerance].
- **AC-2** Given two lines with a known 0.3 mm common perpendicular, then the default rule returns its midpoint and reports skew distance 0.3 mm; the `strict` rule with a 1 micrometre threshold returns `Undefined{reason: skew}`.
- **AC-3** (error path) Given planes 1e-10 rad from parallel and a 1e-8 rad threshold, then `plane_plane` returns `IllConditioned{measure: "angle"}`.
- **AC-4** Given the harness, then repeat and replace-then-evaluate are bit-identical on x86-64, ARM64 and wasm32.

## Design

- **Registry command(s):** none; dispatched by `construct.intersect_elements@1` in `KRN.CONS.OPS.TABLE`.
- **Algorithm:** line-line by solving the 2 x 2 normal equations of the closest points; plane-plane direction by cross product, point by the minimum-norm solution of the two plane equations; plane3 by a 3 x 3 solve with `fid_num::la`; angles via `fid_num::f`.
- **Errors:** `IllConditioned`, `Undefined{reason}`, `WrongInputKind`, `Num`.
- **Determinism:** D0.
- **Performance budget:** < 1 microsecond per intersection [unverified until measured].
- **Crate:** `fid-construct` (module `ops_intlin`).

## Test fixtures

`fixtures/cons/intlin-v1`: seeded generator with closed-form references and near-parallel cases, CC-BY-4.0.

## Build prompt

> In crate `fid-construct` (pure Rust, f64, no I/O, no `unsafe`; depends on `fid-num` and `fid-fit` only), add module `ops_intlin` implementing the `Construction` trait for `construct.intersect.line_line@1.0.0` (2D and 3D; rule `common_perpendicular_midpoint` reports the skew distance, rule `strict` returns `Undefined{reason: skew}` above the distance threshold), `construct.intersect.line_plane@1.0.0`, `construct.intersect.plane_plane@1.0.0` and `construct.intersect.plane3@1.0.0`. Return `IllConditioned{measure: "angle", value, threshold}` below the explicit angular threshold. Use small `fid_num::la` solves; no command rows here (dispatch is in `ops_table`). Tests: `fixtures/cons/intlin-v1` closed-form agreement far from origin, skew-line rules, near-parallel planes error, `KRN.CONS.DECL` harness on x86-64/ARM64/wasm32. KNP-1: no FMA, transcendentals via `fid_num::f`, no `f64::min`/`max`, no HashMap/HashSet, no SIMD dispatch; deny `unwrap`/`expect`/`panic`. Acceptance: AC-1..AC-4 of spec node KRN.CONS.OPS.INTLIN.

## Open questions

- Incumbent skew-line rules differ [unverified]; a third rule (closest point on the first line) can be added as a minor version if users ask.
- Build notes for `fid_construct::ops_intlin` (2026-12-01, revised 2026-12-02 after independent review). The bullets below record every build-time choice and deviation from the Design, and what is still open.
- Rule parameter: `rule` is a named count of `ConstructParams` (0 `common_perpendicular_midpoint`, 1 `strict`). When it is absent the default applies, because AC-2 speaks of "the default rule"; any other value or quantity kind is `InvalidParams`. Under `strict`, a skew distance at or below the distance threshold returns the same midpoint. The wire name and encoding are pinned by bytes the fixture generator writes itself (`pins.tsv`, keys `params.rule_*`, `params_digest.rule_*` and `decl.line_line.rule_*`).
- Order of refusals: exact tests first (`Undefined`: `parallel`, or `coincident` for the same line or plane given twice), then the angle (`IllConditioned`), then the skew rule (`Undefined(skew)`). `KRN.CONS.DECL` pins `Undefined` for inputs that are exactly degenerate, whatever the threshold, although REQ-003 read alone would make them `IllConditioned`. Nearly parallel skew lines report the angle, not the skew; exactly parallel lines are `parallel` under rule `strict` too.
- Exact tests, and where they are not exact (changed after review). Each exact test is made twice: on the directions and normals as supplied, each first scaled by a power of two so that the products stay in range whatever its length (the exponent rule of `fid_num::red::norm2`, repeated in this module because `fid-num` keeps those helpers private), and on the unit vectors. The first build tested the unit vectors only. Those are rounded separately, so exactly parallel inputs whose vectors differ in length (directions (1, 3, 0) and (7, 21, 0), for example) were reported `IllConditioned`, or gave an element about 1e16 m away under a zero threshold (found by the review). Now every exactly parallel pair (two lines, two planes, two of three planes) is `Undefined`, whatever the lengths (one exception, a vector whose components span more than a factor 2^1022, is in the last bullet). The test on the unit vectors stays because the result is computed from them: an input within about 1e-16 rad of degenerate whose unit vectors come out exactly parallel, perpendicular or coplanar is `Undefined` too, since its result could only be formed by dividing by zero (test `inputs_whose_unit_vectors_are_exactly_degenerate_are_undefined`). **Open:** the other exact tests are sums of rounded products: the dot product of a line direction and a plane normal, the triple product of three normals, and the `coincident` test, which also uses the rounded difference of two points. They are exact where those products and sums are exact in binary64 (components that are small integers, for example) and not otherwise. An exactly degenerate input outside that set can pass unnoticed: its measured angle is then about 1e-16 rad, so it is `IllConditioned` under any practical threshold, but under a zero threshold an element far from the inputs can be returned. (Of the 500 seeded triples of exactly coplanar normals with 50-bit significands in test `seeded_full_width_parallel_inputs_are_undefined`, 228 are reported `Undefined` and 272 `IllConditioned` at 1e-8 rad; the test prints the split and asserts only that each is refused.) In the other direction, such a sum can be exactly zero for an input that is not degenerate: three planes whose normals are 4.4e-18 rad from coplanar are `Undefined` in test `req001_three_plane_solve_has_no_hidden_rank_tolerance`. Deciding every binary64 input exactly needs exact predicates (`KRN.NUM.PRED`, status open). When that node is built this module should use it; that adds a `depends_on` entry, which is a spec change.
- Three planes: after the three pairwise angles (checked in the order 12, 13, 23; the first one below the threshold is the reported value), the variant also checks the smallest angle between the line of two planes and the third plane, `asin(min(|det| / max sij, 1))`. Three planes with nearly coplanar normals have no stable common point although no two of them are nearly parallel. **Open (spec):** REQ-003 names only the pairwise angles and REQ-001 asks for the intersection, so for such planes the requirement text and the built behaviour differ: 25 rows of `near_parallel.tsv` (24 of group `plane3_prism`, one of `plane3_pair`) are refused although no two of their planes are within the threshold. The check is the conditioning measure of the solve and stays; a spec PR should name this angle in REQ-003. The `Condition` carries only the measure `angle`, so a caller cannot tell which of the four angles was reported; the algorithm card in `KRN.CONS.OPS.TABLE` should say that it is the first one below the threshold in check order.
- Three perpendicular planes: the quotient `|det| / max sij` is then 1 to rounding and can round to one unit in the last place above 1, where the arcsine has no value, so it is limited to 1 (33 of the 400 cases of `plane3_perp.tsv` need this in the generator's model). The arcsine of a quotient next to 1 turns one unit in its last place into about 1.5e-8 rad, so the reported angle of nearly perpendicular planes can be a few 1e-8 rad below the exact one: 2.6e-8 rad at most in that file, where 116 of the 400 measured angles are more than 1e-12 rad from the exact one; the measured angles of the other files are asserted within 1e-12 rad. Small angles, which are what the threshold decides, are not affected.
- 2D lines: two `Line2` inputs are lines in the plane z = 0 of their frame and give the point `(x, y, +0.0)`, because the feature model has no 2D point. Mixing a 2D and a 3D line is `WrongInputKind`. This module is the first in `fid-construct` to take 2D primitives, and so the first to return a 2D result as a 3D point; `KRN.CONS.OPS.TABLE` or a decision should confirm the convention so that `KRN.CONS.OPS.INTQUAD` and `KRN.CONS.OPS.PROJ` follow it.
- Diagnostics: `ConstructedElement` has no diagnostics slot, so each variant offers `evaluate_with_diagnostics`, which returns `IntersectDiagnostics { angle_rad, skew_distance_m }` beside the element (as `KRN.CONS.ELEM.SHAPE` did). The trait method returns the element only.
- Algorithm details the Design leaves open: line-line solves the 2 x 2 normal equations in closed form with the determinant written as `|u1 x u2|^2`, because `1 - (u1 . u2)^2` loses accuracy at small angles. The plane-plane point is the minimum-norm solution (the point of the line nearest the origin), computed from the first plane's point. Plane3 solves for the offset from the first plane's point with `fid_num::la::lstsq` under a relative tolerance of zero, so no hidden threshold decides rank: at a zero angular threshold, planes that are degenerate to rounding are still solved (fixture `plane3_flat.tsv`), and only a factor that is exactly singular in binary64 is refused, as `Undefined(parallel)`. That refusal follows the angle checks, so the same planes are `IllConditioned` under any threshold above their measured angle (below 1e-15 rad in that fixture): apart from `skew` under rule `strict`, it is the only `Undefined` outcome that depends on a threshold. `lstsq` refuses offsets of subnormal size (`Num`). An intermediate value that overflows is `Num` even where the exact result is representable (two lines that meet beyond half of `f64::MAX`: the sum of the two closest points overflows before it is halved).
- **Open (spec): `depends_on` omits `KRN.NUM.RED`.** The module calls `fid_num::red::norm2` for the norms of its cross products, as `KRN.CONS.AUTO.PAIR` does, which lists `KRN.NUM.RED`. A build may not edit this frontmatter, so a spec PR must add `KRN.NUM.RED` to `depends_on` (AGENTS.md, Dependencies). `KRN.NUM.RED` is built, in the same crate as the listed `KRN.NUM.LA`, which depends on it.
- AC-1 metric: `|result - reference| <= 1e-12 * max(1 m, |reference point|)`, absolute for unit directions. The references are exact rational arithmetic on the binary64 inputs. The seeded condition angles of the 1 000-case files are at least about 1.1 degrees; the generator reports a worst error of 0.5 % of the tolerance. `plane3_perp.tsv` adds 400 triples of mutually perpendicular planes in general position, with the same point tolerance; their measured angle is asserted to be at most pi/2 and not more than 1e-7 rad below it.
- AC-4: the digests of the harness outcomes come from an independent IEEE-754 model in the fixture generator, and one test asserts them. The test has no target-specific code (the fixtures are compiled in), so every target compares against the same pins. Measured angles are outside these pins because the model has no arctangent, except near-parallel values below 2^-27 rad. **Run for this build (2026-12-02, test file `ops_intlin`, 24 tests passed each time, one x86-64 Linux machine):** x86-64 in debug and in release, and `wasm32-wasip1` under the WASI of Node 22. **Not run:** ARM64 (no ARM64 host or emulator on that machine) and the wasmtime runner that CI pins (not installed there). The ARM64 leg of AC-4 is therefore first demonstrated by the CI job `test (macos-latest)` (aarch64 per `platform/support-matrix.toml`) and the wasm32 leg under the pinned runner by the CI job `wasm32`; the pull request must not merge unless both pass.
- Performance, **open (Design):** the budget is less than 1 microsecond per intersection. Measured with the ignored benchmark `design_budget_one_microsecond_per_intersection` (`cargo test --release -p fid-construct --test ops_intlin -- --ignored design_budget --nocapture`; four runs on one shared 4-CPU x86-64 machine with a load average near 4, 2026-12-02 [unverified elsewhere]): 0.17 to 0.26 microseconds per evaluation for line-line (3D and 2D), line-plane and plane-plane, and 4.0 to 5.0 microseconds for plane3, four to five times the budget. `fid_num::la::lstsq` on a 3 x 3 alone took 3.6 microseconds in a separate run on the same machine; it allocates and runs its condition estimator on every call [the review attributes most of that time to the estimator; not re-measured here]. The benchmark asserts the budget for the first three variants and prints the plane3 time. Meeting the budget for plane3 needs a diagnostics-free small solve in `KRN.NUM.LA`, or a closed form here (the Design asks for a `fid_num::la` solve, and the plane3 pins would change), or a larger budget for plane3. Each is outside a build's lane and needs a decision or a spec PR; until then the Design line stands as written and plane3 does not meet it.
- Not covered by a test: allocation failure inside the solve, the internal `solution_length` guard and the all-zero branch of the scaling helper (the contract refuses a zero direction first); a direction or normal with a component more than 2^1022 times smaller than its largest, which the scaling by a power of two can round, so that the exact tests on the vectors as supplied are then not exact; the element an exactly degenerate input with inexact products can give under a zero threshold (the limit described above); ARM64, as said under AC-4. Added by the final gate (2026-12-02), found with two mutants that pass every test: the operation label of the numeric error of `plane_plane` (its overflow case is compared by error code only, while the label `construct.intersect.plane_plane` is reachable), and the finiteness check of the skew distance (no case has a skew distance that overflows).

## Children

_Leaf: none._
