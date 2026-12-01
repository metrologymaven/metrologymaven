---
id: KRN.NUM.PRED.ORIENT
title: Orientation predicates orient2d and orient3d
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

# KRN.NUM.PRED.ORIENT: Orientation predicates orient2d and orient3d

## Purpose

The exact side-of-line and side-of-plane tests on binary64 coordinates. Triangulation, mesh cutting, self-intersection detection and Voronoi-based fits branch on these signs; a sign taken from a rounded determinant makes them build inconsistent topology or loop. Each predicate answers from a floating-point filter when the rounded determinant is provably far enough from zero, and from exact arithmetic otherwise, so the answer is the mathematical one for every finite input.

## Scope

**In:** `orient2d` and `orient3d` with their filters, their exact evaluation through `KRN.NUM.PRED.ARITH`, their diagnostic variants reporting the deciding tier, and their reference fixture.
**Out:** the shared arithmetic and the finiteness guard (`KRN.NUM.PRED.ARITH`); in-circle and in-sphere (`KRN.NUM.PRED.INCIRC`); predicates on values that are not plain binary64, such as the period-shifted comparisons of `GEO.CAD.TOPO.TRIM`; constructing intersection points (the callers).

## Requirements

- **REQ-KRN.NUM.PRED.ORIENT-001** `orient2d(a, b, c)` shall return the exact sign of `(ax - cx)(by - cy) - (ay - cy)(bx - cx)` for every finite input, which is `Pos` exactly when `a`, `b`, `c` are in counter-clockwise order.
- **REQ-KRN.NUM.PRED.ORIENT-002** `orient3d(a, b, c, d)` shall return the exact sign of the determinant whose rows are `a - d`, `b - d` and `c - d` for every finite input.
- **REQ-KRN.NUM.PRED.ORIENT-003** When a predicate answers from its floating-point filter, the returned sign shall equal the exact sign.
- **REQ-KRN.NUM.PRED.ORIENT-004** A predicate's floating-point filter shall answer only when the magnitude of the rounded determinant exceeds the error bound derived in the Design and no intermediate value overflowed or underflowed.
- **REQ-KRN.NUM.PRED.ORIENT-005** If any coordinate is a NaN or an infinity, then the predicate shall return the `NumError` of `KRN.NUM.PRED.ARITH`'s guard for the first such coordinate in argument order, and no sign.
- **REQ-KRN.NUM.PRED.ORIENT-006** Exchanging two points shall negate the returned sign.
- **REQ-KRN.NUM.PRED.ORIENT-007** If two of the points are equal, then the predicate shall return `Zero`.
- **REQ-KRN.NUM.PRED.ORIENT-008** The returned sign shall depend only on the numerical values of the coordinates, with `-0.0` equal to `+0.0`.
- **REQ-KRN.NUM.PRED.ORIENT-009** The returned sign shall be identical on x86-64, ARM64 and wasm32.

## Acceptance criteria

- **AC-1** Given fixture `fixtures/num/pred/orient-v1` (at least 20 000 seeded cases per predicate in the families random, exactly degenerate, degenerate moved by -2 to +2 units in the last place of one coordinate, far from the origin, subnormal, near `f64::MAX` and mixed magnitudes), when `orient2d` and `orient3d` run, then every sign equals the fixture's, which the generator computes in exact rational arithmetic.
- **AC-2** Given the same fixture, then at least 500 cases per predicate are ones whose determinant evaluated in plain binary64 has a wrong or zero sign (counted by the generator), and the predicates answer all of them correctly.
- **AC-3** Given the diagnostic variants on the same fixture, then every case decided by the `Filter` tier agrees with the fixture, every tier decides at least one case, and at least 95 % of the random family is decided by the filter [unverified threshold].
- **AC-4** Given each fixture case with two of its points exchanged, then the sign is negated; given each case with one point replaced by a copy of another, then the sign is `Zero`.
- **AC-5** (error path) Given a NaN in the fifth coordinate of `orient3d` and `-inf` in the first coordinate of `orient2d`, then the results are `NotANumber { index: 4 }` and `Infinite { index: 0 }`.
- **AC-6** Given AC-1 to AC-5, when the tests run on x86-64, ARM64 and wasm32 under wasmtime, then they pass on each with the same pinned digest of the sign sequence, and the KNP-1 lint reports no finding.

## Design

- **Registry command(s):** none; `fid_num::pred::{orient2d, orient3d}` returning `Result<Sign, NumError>`, and `orient2d_traced`, `orient3d_traced` returning `Result<(Sign, Tier), NumError>`.
- **Data structures:** points as `[f64; 2]` and `[f64; 3]`; `Sign` and `Tier` from `KRN.NUM.PRED.ARITH`.
- **Algorithm:** guard all coordinates; evaluate the determinant in binary64 together with the sum of the magnitudes of its products (its permanent); accept the sign when `|det| > B * permanent` and the window check of the predicate's degree (2 or 3) accepts the inputs. `B` is the bound of Shewchuk (1997), "Adaptive Precision Floating-Point Arithmetic and Fast Robust Geometric Predicates", section 4: `(3 + 16 eps) eps` for `orient2d` and `(7 + 56 eps) eps` for `orient3d`, `eps = 2^-53`; the build repeats the derivation in the module documentation and the fixture's worst cases probe it. Otherwise, inside the window, evaluate the determinant exactly as an expansion of the error-free products of the coordinate differences and take its sign; outside the window, evaluate it with `ExactInt`. Adaptive intermediate stages are an optimisation the build may add, as long as REQ-003 and REQ-004 hold for every stage that answers.
- **Errors:** `NumError::NotANumber`, `NumError::Infinite`.
- **Determinism:** D0.
- **Performance budget:** a filter-decided `orient2d` under 10 ns and `orient3d` under 25 ns on reference hardware [unverified until measured].
- **Crate:** `fid-num` (module `pred::orient`).

## Test fixtures

`fixtures/num/pred/orient-v1`, written by a committed stdlib-only Python generator with a fixed seed. Signs come from exact rational determinants (`fractions.Fraction`); the degenerate families are built from small integers and dyadic scalings so that collinear and coplanar inputs are exact, then moved by whole units in the last place. The generator also counts the cases on which a plain binary64 determinant is wrong. CC-BY-4.0.

## Build prompt

> In crate `fid-num`, module `pred`, add `orient2d(a, b, c)` and `orient3d(a, b, c, d)` over `[f64; 2]` / `[f64; 3]` returning `Result<Sign, NumError>`, plus `_traced` variants returning the deciding `Tier`. `orient2d` is the exact sign of `(ax - cx)(by - cy) - (ay - cy)(bx - cx)` (`Pos` for counter-clockwise); `orient3d` the exact sign of the determinant with rows `a - d`, `b - d`, `c - d`. Guard non-finite input first. Filter: accept the binary64 sign when `|det| > B * permanent` with `B = (3 + 16 eps) eps` (2D) or `(7 + 56 eps) eps` (3D), `eps = 2^-53`, and the degree's product window accepts the inputs; derive the bound in the module docs. Otherwise evaluate exactly with the expansions of `pred::arith` inside the window and with `ExactInt` outside it. No `mul_add`, no `unsafe`, no panic. Write `fixtures/num/pred/orient-v1` with a stdlib-only Python generator using exact rationals (families: random, exactly degenerate, degenerate moved by whole ulps, far from origin, subnormal, near MAX, mixed) and test AC-1..AC-6 of spec node KRN.NUM.PRED.ORIENT, with a pinned digest of the sign sequence. KNP-1 applies.

## Open questions

- The sign convention of `orient3d` is the determinant's as written. For the points `(0,0,0)`, `(1,0,0)`, `(0,1,0)` it is `Pos` for `d = (0,0,-1)` and `Neg` for `d = (0,0,1)` (checked in exact arithmetic when this leaf was written). Callers that want "above the plane" as positive negate it.
- The filter share of AC-3 depends on the fixture's random family; the threshold stays [unverified] until the fixture exists.

## Children

_Leaf: none._
