---
id: KRN.NUM.PRED.EXPAN
title: Error-free transforms, floating-point expansions and exact integer fallback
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
depends_on: [KRN.NUM.ERR, KRN.NUM.FN]
uses_artifacts: []
side_effect: R1
determinism: D0
cli: []
mcp: []
journal: []
updated: 2026-12-15
---

# KRN.NUM.PRED.EXPAN: Error-free transforms, floating-point expansions and exact integer fallback

## Purpose

Provides the shared exact-arithmetic substrate beneath all geometric predicates in `fid-num`: the public `Sign` type, finite-input validation, non-FMA error-free transforms (Knuth 1969, Dekker 1971, Shewchuk 1997), stack-allocated non-overlapping floating-point expansions, coordinate exponent-window guards, and an exact sign-magnitude dyadic integer fallback that handles every finite `f64` input including subnormals, near-`f64::MAX` values and extreme mixed scales.

## Scope

**In:**
- `fid_num::pred` module declaration in `crates/fid-num/src/lib.rs` and public `Sign { Neg, Zero, Pos }` enum (`as_i8`, `negate`)
- Finite-input coordinate validation delegating to live `fid_num::check_finite_slice`, returning `fid_num::NumError::NotANumber { op, index }` or `fid_num::NumError::Infinite { op, index }`
- Non-FMA error-free transforms (`fast_two_sum`, `two_sum`, `two_diff`, overflow-safe Dekker `split`, non-FMA `two_product`, `two_one_sum`, `two_one_diff`, `two_two_sum`, `two_two_diff`)
- Stack-allocated non-overlapping expansion arithmetic (`grow_expansion`, `scale_expansion_zeroelim`, `expansion_sum_zeroelim`, `compress`, `estimate`, `expansion_sign`)
- Safe exponent-window checks for degrees 2, 3, 4 and 5
- Exact sign-magnitude dyadic integer (`m * 2^e` with 32-bit limbs, zero `unsafe`) arithmetic (`from_f64`, `add`, `sub`, `mul`, `sign`, rounded `to_f64_preserving_sign`) for out-of-window, underflowing or overflowing predicates

**Out:**
- `orient2d`, `orient2d_value`, `orient3d` and `plane_side` predicates (`KRN.NUM.PRED.ORIENT`)
- `incircle` and `insphere` predicates (`KRN.NUM.PRED.SPHERE`)
- Cross-target self-test runner and workspace caller migration (`KRN.NUM.PRED.ADOPT`)
- Decimal fixed-point arithmetic (`KRN.NUM.KDEC`)

## Requirements

- **REQ-KRN.NUM.PRED.EXPAN-001** The module shall export `fid_num::pred::Sign` with variants `Neg`, `Zero` and `Pos` plus `Sign::as_i8(self) -> i8` (`-1`, `0`, `+1`) and `Sign::negate(self) -> Sign`, validating all predicate coordinate slices through `fid_num::check_finite_slice` so every NaN returns `fid_num::NumError::NotANumber { op, index }` and every infinity returns `fid_num::NumError::Infinite { op, index }`.
- **REQ-KRN.NUM.PRED.EXPAN-002** Every error-free transform (`fast_two_sum`, `two_sum`, `two_diff`, `split`, `two_product`) shall use only plain IEEE-754 binary64 `+`, `-` and `*` without fused multiply-add, with standalone `split` rescaling operands in `2^996 <= |x| <= 0x7feffffffbffffff` (`1.79769312146845812e+308`) by `2^-28`/`2^28` to produce exact finite `(ahi, alo)` and returning `Err(fid_num::NumError::Infinite { op: "split", index: None })` on the `2^27` top-ULP finite inputs `|x| >= 0x7feffffffc000000` (including `±f64::MAX`, where exact 26-bit round-to-nearest `ahi` would equal `±2^1024`) without ever returning `NaN` or `±inf`.
- **REQ-KRN.NUM.PRED.EXPAN-003** Every expansion operation (`grow_expansion`, `scale_expansion_zeroelim`, `expansion_sum_zeroelim`, `compress`) shall conserve the exact rational sum of its input components and preserve Shewchuk's strongly non-overlapping invariant on every normal-range input without heap allocation, runtime `assert!`/`panic!`, or silent truncation, returning a fallible overflow/capacity signal for direct escalation to `Dyadic` if any bound is exceeded.
- **REQ-KRN.NUM.PRED.EXPAN-004** The module shall provide degree-specific exponent-window guards over all nonzero coordinate magnitudes (`[2^-425, 2^500]` for degree 2, `[2^-265, 2^330]` for degree 3, `[2^-185, 2^245]` for degree 4, and `[2^-135, 2^195]` for degree 5, with exact `±0.0` always permitted) so `d * (e_min - 52) - 54 >= -1008 > -1022` prevents subnormal underflow even under 52-bit subtraction cancellation, escalating any out-of-window input or subnormal/non-finite intermediate directly to exact dyadic integer arithmetic.
- **REQ-KRN.NUM.PRED.EXPAN-005** The exact dyadic integer (`(-1)^neg * m * 2^exp2` in 32-bit limbs) shall represent every finite `f64` from `±2^-1074` (`0x0000000000000001`) to `±f64::MAX` (`0x7fefffffffffffff`) exactly and evaluate exact sums, differences, products and signs across arbitrary mixed scales without overflow, underflow, `unsafe` or unbounded allocation.
- **REQ-KRN.NUM.PRED.EXPAN-006** All code in `fid_num::pred` shall obey KNP-1 and CONSTITUTION §8 (zero runtime crate dependencies, zero `unsafe`, zero FMA or `mul_add`, zero `powi`, zero `f64::min`/`max`, zero `HashMap`/`HashSet`, zero runtime SIMD dispatch, and denied `unwrap`/`expect`/`panic`/`todo`/`unimplemented`/`unreachable` in non-test code).

## Acceptance criteria

- **AC-1** Given fixture `fixtures/num/pred-expan-v1` (seeded EFT and expansion cases verified by an offline Python `fractions.Fraction` oracle), when `two_sum`, `fast_two_sum`, `two_diff`, `split`, `two_product`, `grow_expansion`, `scale_expansion_zeroelim`, `expansion_sum_zeroelim` and `compress` run, then every output matches exact rational conservation (`sum(out) == exact`) and non-overlapping bit-span invariants, including `compress([2^-100, 1.0, 2^60] + [2^-53 - 2^-100, -2^60]) == [2^-53, 1.0]` (exact rational sum `9007199254740993 / 9007199254740992`).
- **AC-2** Given the Dekker split boundary values `0x7e3ffffffbffffff` (`1.33938574900363245e+300`, last unrescaled finite `SPLITTER * x`), `0x7e3ffffffc000000` (`1.33938574900363260e+300`, first naive overflow), and `0x7feffffffbffffff` (`1.79769312146845812e+308`, last rescaled finite exact split), when `split` runs, then both outputs are finite, non-overlapping and sum exactly to the input; given `0x7feffffffc000000` (`1.79769312146845832e+308`) and `±f64::MAX` (`0x7fefffffffffffff`), `split` returns `Err(fid_num::NumError::Infinite { op: "split", index: None })` with zero `NaN` or `±inf` returned (while full predicates route `±f64::MAX` directly to `Dyadic` with exact signs).
- **AC-3** Given the subnormal product pair `a = 0x1ff0000000000001` (`2^-512 * (1 + 2^-52)`) and `b = 0x1ff0000002000001` (`2^-512 * (1 + 2^-27 + 2^-52)`), where unguarded `two_product` loses exactness (`9007199288295425 * 2^-1128` residual error), when routed through the degree-2 exponent guard into the dyadic integer tier, then `Dyadic::from_f64(a) * Dyadic::from_f64(b)` matches the exact rational product bit for bit.
- **AC-4** Given extreme mixed-scale dyadic expressions spanning `2^1000` and `2^-1074` (`0x7e70000000000000` and `0x0000000000000001`) and `2^500` and `2^-500` (`0x5f30000000000000` and `0x20b0000000000000`), plus degree-3/4/5 cancellation-underflow probes at `2^-320`, `2^-240`, and `2^-190` (alongside exact `±0.0` coordinates), when checked by the exponent-window guards and evaluated in `Dyadic`, then `2^-320`/`2^-240`/`2^-190` escalate directly to `Dyadic` (while exact `±0.0` is permitted within every window) and every `Dyadic` sign and exact binary mantissa/exponent matches the `fractions.Fraction` oracle with `-0.0` treated identically to `+0.0`.
- **AC-5** (error path) Given coordinate slices containing quiet NaN, signalling NaN, `+inf` and `-inf` at every index, when finite validation runs, then it returns `fid_num::NumError::NotANumber { op, index: Some(i) }` or `fid_num::NumError::Infinite { op, index: Some(i) }` naming the first offending index.
- **AC-6** Given the full `fixtures/num/pred-expan-v1` suite run on Linux x86-64, macOS ARM64, Windows x86-64 and `wasm32-wasip1` under `wasmtime`, then the output digest is identical across all targets and `fid-knp1-lint` reports zero findings.

## Design

- **Registry command(s):** none; internal library foundation module `fid_num::pred` (`pred::expan`, `pred::bigint` crate-private helpers; `Sign` public).
- **Data structures:**
  - `pub enum Sign { Neg, Zero, Pos }` (`#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]`), with `as_i8(self) -> i8` and `negate(self) -> Sign`.
  - `pub(crate) struct Expansion<const CAP: usize> { buf: [f64; CAP], len: usize }` with fallible capacity/overflow status (`Option` / `Result`) that escalates directly to `Dyadic` if a fixed Shewchuk buffer bound or subnormal/overflow invariant is ever tripped (zero runtime `assert!`/`panic!` and zero silent dropping).
  - `pub(crate) struct Dyadic { neg: bool, limbs: Vec<u32>, exp2: i32 }` representing `(-1)^neg * (sum_k limbs[k] * 2^(32*k)) * 2^exp2`, normalised with no trailing zero limbs and canonical zero `(neg: false, limbs: [], exp2: 0)`. All operations use fallible `Vec::try_reserve_exact` or fixed worst-case stack bounds for determinants up to degree 5.
- **Algorithm:**
  - EFTs follow Knuth (1969, Theorem B) for `two_sum`, Dekker (1971) for `fast_two_sum` and `split` (`SPLITTER = 134_217_729.0`), and Shewchuk (1997, *Adaptive Precision Floating-Point Arithmetic and Fast Robust Geometric Predicates*, Discrete & Computational Geometry 18(3), pp. 305–363) for non-FMA `two_product`, `grow_expansion`, `scale_expansion_zeroelim`, `expansion_sum_zeroelim`, `compress` and `estimate`.
  - Safe Dekker `split(a) -> Result<(f64, f64), NumError>`: for `|a| < 2^996` (`f64::from_bits(0x7e30_0000_0000_0000)`), run standard Dekker splitting; for `2^996 <= |a| <= 0x7feffffffbffffff`, split `a * 2^-28` and scale `(ahi, alo)` back by `2^28` (exact binary scaling, zero rounding error); for `|a| >= 0x7feffffffc000000` (the `2^27` top-ULP finite inputs including `±f64::MAX`, where exact 26-bit round-to-nearest `ahi` would equal `±2^1024 = ±inf`), return `Err(NumError::Infinite { op: "split", index: None })`. Because every predicate's safe expansion window has upper bound `<= 2^500 << 2^996`, all predicates route large coordinates including `±f64::MAX` directly to `Dyadic` and stay 100% exact.
  - Exponent window check: inspect raw IEEE-754 biased exponent `(bits >> 52) & 0x7ff` over all **nonzero** coordinates (`min_{x != 0} |x| >= 2^{e_min}` and `max |x| <= 2^{e_max}`, always permitting exact `±0.0`) against the tightened degree-`d` safe windows (`[2^-425, 2^500]` deg 2, `[2^-265, 2^330]` deg 3, `[2^-185, 2^245]` deg 4, `[2^-135, 2^195]` deg 5). These satisfy `d * (e_min - 52) - 54 >= -1008 > -1022`, keeping every intermediate and `two_product` residual strictly normal even under 52-bit subtraction cancellation; as defense-in-depth, any subnormal (`0 < |x| < f64::MIN_POSITIVE`) or non-finite expansion intermediate also escalates directly to `Dyadic`.
  - `Dyadic::from_f64(x)`: exact bit extraction of sign, 53-bit significand (normal `1 << 52 | frac`, `exp2 = biased - 1075`; subnormal `frac`, `exp2 = -1074`; `±0.0` -> zero). `add`/`sub` aligns exponents via exact bit shift; `mul` performs schoolbook `u32 -> u64` limb multiplication; `sign` inspects `limbs.is_empty()` and `neg`.
- **Errors:** `fid_num::NumError::NotANumber { op, index }` and `fid_num::NumError::Infinite { op, index }` via live `fid_num::check_finite_slice` (note: `KRN.NUM.ERR` defines separate `NotANumber` and `Infinite` variants rather than a combined non-finite variant).
- **Determinism:** D0; pure non-FMA IEEE-754 binary64 arithmetic and exact integer limb operations with fixed iteration order.
- **Performance budget:** `two_product` + `two_sum` < 5 ns; normal-range `compress` < 40 ns; `Dyadic` 4x4 fallback < 2 microseconds [unverified until measured].
- **Crate:** `fid-num` (zero runtime dependencies, `rust-version = "1.89"`, layer `"num"`).

## Test fixtures

`fixtures/num/pred-expan-v1`: generated by a committed offline Python script using `fractions.Fraction.from_float`, covering EFT identities, Dekker split boundaries (`0x7e3ffffffbffffff`, `0x7e3ffffffc000000`, `0x7feffffffbffffff`, `0x7feffffffc000000`, `±f64::MAX`), subnormal `two_product` failure (`0x1ff0000000000001`, `0x1ff0000002000001`), degree-3/4/5 escalation probes (`2^-320`, `2^-240`, `2^-190`), compression conservation, and extreme mixed-scale dyadic evaluations, CC-BY-4.0.

## Build prompt

> In crate `fid-num` (`crates/fid-num/src/lib.rs`, `src/pred/mod.rs`, `src/pred/expan.rs`, `src/pred/bigint.rs`; pure Rust, `edition = "2021"`, `rust-version = "1.89"`, zero runtime dependencies, `#![forbid(unsafe_code)]`, `[lints] workspace = true`), add `pub mod pred;` and implement the exact-arithmetic substrate for `KRN.NUM.PRED`:
> 1. Export `pub enum Sign { Neg, Zero, Pos }` with `pub const fn as_i8(self) -> i8` and `pub const fn negate(self) -> Sign`.
> 2. Validate coordinate slices via live `fid_num::check_finite_slice(op, coords)` so NaN returns `fid_num::NumError::NotANumber { op, index }` and infinity returns `fid_num::NumError::Infinite { op, index }`.
> 3. Implement clean-room non-FMA EFTs (`fast_two_sum`, `two_sum`, `two_diff`, overflow-safe Dekker `split` rescaling `2^996 <= |x| <= 0x7feffffffbffffff` by `2^-28`/`2^28` and returning `Err(NumError::Infinite { op: "split", index: None })` for `|x| >= 0x7feffffffc000000`, non-FMA `two_product`, `two_one_sum`, `two_one_diff`, `two_two_sum`, `two_two_diff`) and stack-allocated `Expansion<const CAP: usize>` operations (`grow_expansion`, `scale_expansion_zeroelim`, `expansion_sum_zeroelim`, `compress`, `estimate`, `expansion_sign`) using fallible escalation to `Dyadic` on capacity/subnormal/overflow limits (zero runtime `assert!`/`panic!`, zero silent truncation).
> 4. Implement tightened degree-2/3/4/5 nonzero-coordinate exponent-window checks (`[2^-425, 2^500]`, `[2^-265, 2^330]`, `[2^-185, 2^245]`, `[2^-135, 2^195]`, permitting exact `±0.0`) with defense-in-depth escalation to `Dyadic` if any intermediate is subnormal or non-finite.
> 5. Implement `pub(crate) struct Dyadic` (`(-1)^neg * m * 2^exp2` in 32-bit limbs, zero `unsafe`, fallible `Vec::try_reserve_exact`) with exact `from_f64`, `add`, `sub`, `mul`, `sign` and `to_f64_preserving_sign`, treating `-0.0` identically to `+0.0`.
> 6. Add fixture generator + tests under `fixtures/num/pred-expan-v1` and `crates/fid-num/tests/pred_expan.rs` checking AC-1..AC-6, including Dekker `0x7e3ffffffbffffff`/`0x7e3ffffffc000000`/`0x7feffffffbffffff`/`0x7feffffffc000000`/`±f64::MAX`, subnormal `0x1ff0000000000001`/`0x1ff0000002000001`, degree-3/4/5 escalation probes (`2^-320`, `2^-240`, `2^-190`), compression `9007199254740993/9007199254740992`, and extreme mixed-scale `Dyadic` tests (`2^1000`/`2^-1074`, `2^500`/`2^-500`).
> Constraints (KNP-1 & CONSTITUTION §8): zero FMA/`mul_add`, zero `powi`, zero `f64::min`/`max` (use `fid_num::f::{total_cmp, total_min, total_max}`), zero `HashMap`/`HashSet`, zero runtime SIMD dispatch, zero `unsafe`, zero I/O; deny `unwrap`/`expect`/`panic`/`todo`/`unimplemented`/`unreachable` in non-test code. Verify `cargo test -p fid-num`, `cargo clippy -p fid-num -- -D warnings`, `cargo fmt --check`, `fid-knp1-lint`, and `python3 tools/scope.py check`. Acceptance: AC-1..AC-6 of spec node `KRN.NUM.PRED.EXPAN`.

## Open questions

- None.

## Children

_Leaf: none._
