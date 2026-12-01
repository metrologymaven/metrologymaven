---
id: KRN.NUM.PRED.ARITH
title: Error-free transformations and exact sign arithmetic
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
depends_on: [KRN.NUM.ERR]
uses_artifacts: []
side_effect: R1
determinism: D0
cli: []
mcp: []
journal: []
updated: 2026-12-01
---

# KRN.NUM.PRED.ARITH: Error-free transformations and exact sign arithmetic

## Purpose

The arithmetic every exact predicate is built from, kept in one place so that orientation and in-circle/in-sphere share it: the `Sign` type, the finiteness guard, the error-free sum, difference and product of two binary64 values without a fused multiply-add, fixed-capacity expansions (sums of binary64 components whose exact value is the result), and an exact integer evaluator for the inputs on which expansions are not valid (products that would overflow or lose bits to underflow). The predicates of `KRN.NUM.PRED.ORIENT` and `KRN.NUM.PRED.INCIRC` add only their determinants and filters.

## Scope

**In:** `Sign` (`Neg | Zero | Pos`); the guard that turns a NaN or infinite coordinate into `NumError`; `two_sum`, `two_diff`, `two_prod`; fixed-capacity expansion sum, scale by a binary64, and sign; the magnitude window inside which products are error-free, as a published check; the exact integer type that holds any finite binary64 and the sum of degree-5 products of differences of such values; the tier a predicate reports for diagnostics (`Tier`).
**Out:** the determinants, floating-point filters and error bounds of the predicates (`KRN.NUM.PRED.ORIENT`, `KRN.NUM.PRED.INCIRC`); the decimal big integer of `KRN.NUM.KDEC`, which stays private to it; the numeric error type itself (`KRN.NUM.ERR`); moving the existing callers (`KRN.NUM.PRED.MIGR`).

## Requirements

- **REQ-KRN.NUM.PRED.ARITH-001** `two_sum` and `two_diff` shall return a pair `(x, y)` in which `x` is the correctly rounded sum or difference of their two finite arguments and `x + y` equals the exact sum or difference, whenever `x` is finite.
- **REQ-KRN.NUM.PRED.ARITH-002** `two_prod` shall return a pair `(x, y)` in which `x` is the correctly rounded product and `x + y` equals the exact product, for every pair of arguments inside the product window, using only binary64 addition, subtraction and multiplication.
- **REQ-KRN.NUM.PRED.ARITH-003** The module shall publish the product window as a function of the predicate degree (2 to 5), such that for inputs it accepts no product of that many input differences overflows or has a nonzero bit below `2^-1074`.
- **REQ-KRN.NUM.PRED.ARITH-004** The expansion sum, the expansion scaled by a binary64, and the sign of an expansion shall equal the exact mathematical result for every operand whose components lie inside the product window, within fixed capacities and without heap allocation.
- **REQ-KRN.NUM.PRED.ARITH-005** The exact integer type shall represent every finite binary64 value without rounding.
- **REQ-KRN.NUM.PRED.ARITH-006** The exact integer type shall add, subtract, multiply and take the sign without rounding or overflow for every sum of at most 24 products of at most 5 differences of finite binary64 values.
- **REQ-KRN.NUM.PRED.ARITH-007** If a coordinate handed to the finiteness guard is a NaN or an infinity, then the guard shall return `NumError::NotANumber` or `NumError::Infinite` naming the index of the first such coordinate in argument order.
- **REQ-KRN.NUM.PRED.ARITH-008** The module shall contain no fused multiply-add, no transcendental function, no `unsafe` and no panic path.
- **REQ-KRN.NUM.PRED.ARITH-009** The result of every function of the module shall depend only on the bit patterns of its arguments.

## Acceptance criteria

- **AC-1** Given fixture `fixtures/num/pred/arith-v1` section `eft` (at least 2 000 seeded pairs: random, cancelling, exact halfway, sums that round to a subnormal, magnitudes up to the edges of the product window), when `two_sum`, `two_diff` and `two_prod` run, then both returned components equal the fixture's bit patterns, which the generator derives from the exact rational result.
- **AC-2** Given section `expansion` (at least 1 000 seeded cases of sums, scalings and their signs, with zero components and full cancellation), when the expansion operations run, then the exact value of each result (the sum of its components as rationals) and its sign equal the fixture's.
- **AC-3** Given section `integer` (at least 1 000 seeded sums of products of differences whose operands include `±0`, subnormals, `±f64::MAX` and mixed magnitudes), when the exact integer evaluator runs, then every sign equals the fixture's.
- **AC-4** Given section `window` (operands just inside and just outside the window of each degree), when the window check runs, then it accepts exactly the cases the fixture marks, and `two_prod` is exact on every accepted pair.
- **AC-5** (error path) Given coordinate lists holding a NaN at index 3 and `+inf` at index 0, when the guard runs, then it returns `NotANumber { index: 3 }` and `Infinite { index: 0 }`, and nothing panics.
- **AC-6** Given AC-1 to AC-4, when the tests run on x86-64, ARM64 and wasm32 under wasmtime, then they pass on each, and the KNP-1 lint reports no finding in the module.

## Design

- **Registry command(s):** none; module `fid_num::pred::arith` (items the predicates need are `pub(crate)`; `Sign` and `Tier` are public from `fid_num::pred`).
- **Data structures:** `enum Sign { Neg, Zero, Pos }` with `negate`, `as_i8` and a conversion to `core::cmp::Ordering`; `enum Tier { Filter, Expansion, Integer }`; `Expansion<const CAP: usize>` (components in increasing magnitude, a length, no heap); `ExactInt` (sign and magnitude in fixed 32-bit limbs with a shared binary exponent, sized for REQ-006).
- **Algorithm:** `two_sum` by Knuth's six-operation branch-free form; `two_diff` likewise; `two_prod` by Veltkamp splitting with the constant `2^27 + 1` and Dekker's product, never `mul_add`; expansion sum and scale with zero elimination after Shewchuk (1997), "Adaptive Precision Floating-Point Arithmetic and Fast Robust Geometric Predicates", sections 2.4 to 2.8; the sign of an expansion is the sign of its largest component. The window of degree `d` accepts an input set when every nonzero magnitude lies in `[2^lo(d), 2^hi(d)]`; the build derives `lo` and `hi` from the splitting bound (`|a| < 2^996`), the overflow bound of a `d`-fold product and the underflow bound of its lowest bit, states the derivation in the module documentation, and the `window` fixture pins the edges. `ExactInt` writes each binary64 as `m * 2^e` with an integer `m` below `2^53`, aligns operands on the least exponent and uses schoolbook multiplication.
- **Errors:** `NumError::NotANumber`, `NumError::Infinite` (from `KRN.NUM.ERR`, with `op` naming the predicate). No other error: capacities are sized so that no accepted operand overflows them, and a capacity overflow is a `NumError::Domain`, never a truncation.
- **Determinism:** D0. Only `+`, `-`, `*` and comparisons on binary64 and integer arithmetic.
- **Performance budget:** `two_prod` under 10 ns and a degree-5 `ExactInt` sign under 20 µs on reference hardware [unverified until measured].
- **Crate:** `fid-num` (module `pred::arith`).

## Test fixtures

`fixtures/num/pred/arith-v1`, written by a committed stdlib-only Python generator with a fixed seed: every expected value comes from exact rational arithmetic (`fractions.Fraction` over `float.as_integer_ratio`) and correct rounding by `Fraction` comparison, never from running the Rust code. CC-BY-4.0.

## Build prompt

> In crate `fid-num`, add module `pred` with submodule `arith`. Provide `Sign { Neg, Zero, Pos }`, `Tier { Filter, Expansion, Integer }`, a finiteness guard returning `NumError::NotANumber` / `Infinite` with the first offending coordinate index, `two_sum`, `two_diff`, `two_prod` (Veltkamp split with `2^27 + 1`, Dekker product, no `mul_add`), a fixed-capacity `Expansion<CAP>` with exact sum, scale-by-f64 and sign (zero elimination), a published product window per predicate degree 2..=5 with its derivation in the module docs, and an `ExactInt` (sign-magnitude, 32-bit limbs, shared binary exponent) that holds any finite f64 and evaluates signs of sums of up to 24 products of up to 5 differences exactly. No heap in the expansion path, no `unsafe`, no panic, no transcendental. Write `fixtures/num/pred/arith-v1` with a stdlib-only Python generator using exact rationals (sections `eft`, `expansion`, `integer`, `window`) and test AC-1..AC-6 of spec node KRN.NUM.PRED.ARITH. KNP-1: no FMA, no `f64::min`/`max`, no HashMap/HashSet, no SIMD dispatch, no I/O; deny `unwrap`/`expect`/`panic`.

## Open questions

- Whether `ExactInt` should share limbs with the private big integer of `KRN.NUM.KDEC` is left to a later refactoring: the two have different shapes (binary exponent against decimal) and `KRN.NUM.KDEC` keeps its integer private.
- The window edges are derived at build time and pinned by the fixture; the values are not stated here because a wrong edge in a specification is worse than none.

## Children

_Leaf: none._
