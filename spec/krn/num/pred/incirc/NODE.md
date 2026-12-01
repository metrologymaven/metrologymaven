---
id: KRN.NUM.PRED.INCIRC
title: In-circle and in-sphere predicates
level: 4
parent: KRN.NUM.PRED
kind: task
status: leaf
phase: P0
size: M
owners: []
claimed_by:
satisfies: [REQ-KRN.NUM.PRED-001, REQ-KRN.NUM.PRED-002]
covers: []
depends_on: [KRN.NUM.PRED.ARITH, KRN.NUM.ERR]
uses_artifacts: []
side_effect: R1
determinism: D0
cli: []
mcp: []
journal: []
updated: 2026-12-01
---

# KRN.NUM.PRED.INCIRC: In-circle and in-sphere predicates

## Purpose

The exact tests of whether a point lies inside, on or outside the circle through three points or the sphere through four. Delaunay triangulation, Voronoi-based maximum inscribed and minimum zone fits, and meshing rest on them; their determinants are of degree 4 and 5 in the coordinates, where rounding decides wrongly far more often than for orientation. As for orientation, a filter answers when the rounded determinant is provably far from zero and exact arithmetic answers otherwise.

## Scope

**In:** `incircle` and `insphere` with their filters, their exact evaluation through `KRN.NUM.PRED.ARITH`, their diagnostic variants reporting the deciding tier, and their reference fixture.
**Out:** the shared arithmetic and the finiteness guard (`KRN.NUM.PRED.ARITH`); orientation (`KRN.NUM.PRED.ORIENT`); symbolic perturbation and other tie-breaking of cocircular or cospherical inputs, which belongs to the caller (`SCAN.POLY.SURF.FAN` has its own); weighted (power) variants.

## Requirements

- **REQ-KRN.NUM.PRED.INCIRC-001** `incircle(a, b, c, d)` shall return, for every finite input, the exact sign of the determinant whose rows are `(px - dx, py - dy, (px - dx)^2 + (py - dy)^2)` for `p` = `a`, `b`, `c`, which for counter-clockwise `a`, `b`, `c` is `Pos` exactly when `d` lies strictly inside their circle and `Zero` exactly when the four points are cocircular or `a`, `b`, `c` are collinear with `d` on their line.
- **REQ-KRN.NUM.PRED.INCIRC-002** `insphere(a, b, c, d, e)` shall return, for every finite input, the exact sign of the determinant whose rows are `(p - e, |p - e|^2)` for `p` = `a`, `b`, `c`, `d`.
- **REQ-KRN.NUM.PRED.INCIRC-003** When a predicate answers from its floating-point filter, the returned sign shall equal the exact sign.
- **REQ-KRN.NUM.PRED.INCIRC-004** A predicate's floating-point filter shall answer only when the magnitude of the rounded determinant exceeds the error bound derived in the Design and no intermediate value overflowed or underflowed.
- **REQ-KRN.NUM.PRED.INCIRC-005** If any coordinate is a NaN or an infinity, then the predicate shall return the `NumError` of `KRN.NUM.PRED.ARITH`'s guard for the first such coordinate in argument order, and no sign.
- **REQ-KRN.NUM.PRED.INCIRC-006** Exchanging two of the points that define the circle or sphere shall negate the returned sign.
- **REQ-KRN.NUM.PRED.INCIRC-007** If the query point equals one of the points that define the circle or sphere, then the predicate shall return `Zero`.
- **REQ-KRN.NUM.PRED.INCIRC-008** The returned sign shall depend only on the numerical values of the coordinates, with `-0.0` equal to `+0.0`.
- **REQ-KRN.NUM.PRED.INCIRC-009** The returned sign shall be identical on x86-64, ARM64 and wasm32.

## Acceptance criteria

- **AC-1** Given fixture `fixtures/num/pred/incirc-v1` (at least 20 000 seeded cases per predicate in the families random, exactly cocircular or cospherical, those moved by -2 to +2 units in the last place of one coordinate, far from the origin, subnormal, near `f64::MAX` and mixed magnitudes), when `incircle` and `insphere` run, then every sign equals the fixture's, which the generator computes in exact rational arithmetic.
- **AC-2** Given the same fixture, then at least 500 cases per predicate are ones whose determinant evaluated in plain binary64 has a wrong or zero sign (counted by the generator), and the predicates answer all of them correctly.
- **AC-3** Given the diagnostic variants on the same fixture, then every case decided by the `Filter` tier agrees with the fixture, every tier decides at least one case, and at least 90 % of the random family is decided by the filter [unverified threshold].
- **AC-4** Given each fixture case with two defining points exchanged, then the sign is negated; given each case with the query point replaced by a copy of a defining point, then the sign is `Zero`.
- **AC-5** Given the counter-clockwise triangle `(0,0)`, `(1,0)`, `(0,1)`, then `incircle` is `Pos` for `(0.25, 0.25)`, `Neg` for `(2, 2)` and `Zero` for `(1, 1)`; given the points `(0,0,0)`, `(0,1,0)`, `(1,0,0)`, `(0,0,1)` in that order, then `insphere` is `Pos` for `(0.25, 0.25, 0.25)`, `Neg` for `(5, 5, 5)` and `Zero` for `(1, 1, 0)`.
- **AC-6** (error path) Given a NaN in the last coordinate of `insphere` and `+inf` in the third coordinate of `incircle`, then the results are `NotANumber { index: 14 }` and `Infinite { index: 2 }`.
- **AC-7** Given AC-1 to AC-6, when the tests run on x86-64, ARM64 and wasm32 under wasmtime, then they pass on each with the same pinned digest of the sign sequence, and the KNP-1 lint reports no finding.

## Design

- **Registry command(s):** none; `fid_num::pred::{incircle, insphere}` returning `Result<Sign, NumError>`, and `incircle_traced`, `insphere_traced` returning `Result<(Sign, Tier), NumError>`.
- **Data structures:** points as `[f64; 2]` and `[f64; 3]`; `Sign` and `Tier` from `KRN.NUM.PRED.ARITH`.
- **Algorithm:** guard all coordinates; evaluate the determinant in binary64 together with its permanent; accept the sign when `|det| > B * permanent` and the window check of the predicate's degree (4 or 5) accepts the inputs. `B` is the bound of Shewchuk (1997), "Adaptive Precision Floating-Point Arithmetic and Fast Robust Geometric Predicates", section 4: `(10 + 96 eps) eps` for `incircle` and `(16 + 224 eps) eps` for `insphere`, `eps = 2^-53`; the build repeats the derivation in the module documentation. Otherwise, inside the window, expand the determinant along its lifted column into expansions of the error-free products and take the sign of their sum; outside the window, evaluate it with `ExactInt`. Expansion capacities are fixed at compile time from the degree; adaptive intermediate stages are an optimisation the build may add, as long as REQ-003 and REQ-004 hold for every stage that answers.
- **Errors:** `NumError::NotANumber`, `NumError::Infinite`.
- **Determinism:** D0.
- **Performance budget:** a filter-decided `incircle` under 30 ns and `insphere` under 80 ns on reference hardware [unverified until measured].
- **Crate:** `fid-num` (module `pred::incirc`).

## Test fixtures

`fixtures/num/pred/incirc-v1`, written by a committed stdlib-only Python generator with a fixed seed. Signs come from exact rational determinants (`fractions.Fraction`); the cocircular and cospherical families are built from rational points on circles and spheres with integer centre and squared radius (Pythagorean constructions scaled by powers of two) so that they are exact in binary64, then moved by whole units in the last place. The generator also counts the cases on which a plain binary64 determinant is wrong. CC-BY-4.0.

## Build prompt

> In crate `fid-num`, module `pred`, add `incircle(a, b, c, d)` over `[f64; 2]` and `insphere(a, b, c, d, e)` over `[f64; 3]` returning `Result<Sign, NumError>`, plus `_traced` variants returning the deciding `Tier`. `incircle` is the exact sign of the determinant with rows `(px - dx, py - dy, (px - dx)^2 + (py - dy)^2)` for `p` = `a`, `b`, `c` (`Pos` when `d` is strictly inside the circle of counter-clockwise `a`, `b`, `c`); `insphere` the exact sign of the determinant with rows `(p - e, |p - e|^2)` for `p` = `a`, `b`, `c`, `d`. Guard non-finite input first. Filter: accept the binary64 sign when `|det| > B * permanent` with `B = (10 + 96 eps) eps` (circle) or `(16 + 224 eps) eps` (sphere), `eps = 2^-53`, and the degree's product window accepts the inputs; derive the bound in the module docs. Otherwise evaluate exactly with the expansions of `pred::arith` inside the window and with `ExactInt` outside it. No `mul_add`, no `unsafe`, no panic. Write `fixtures/num/pred/incirc-v1` with a stdlib-only Python generator using exact rationals (families: random, exactly cocircular/cospherical, those moved by whole ulps, far from origin, subnormal, near MAX, mixed) and test AC-1..AC-7 of spec node KRN.NUM.PRED.INCIRC, with a pinned digest of the sign sequence. KNP-1 applies.

## Open questions

- The sign of `insphere` follows the determinant as written; it is `Pos` for a point inside the sphere when `orient3d(a, b, c, d)` of `KRN.NUM.PRED.ORIENT` is `Pos`, and negated otherwise (the two fixed cases of AC-5 were checked in exact arithmetic when this leaf was written).
- The filter share of AC-3 depends on the fixture's random family; the threshold stays [unverified] until the fixture exists.

## Children

_Leaf: none._
