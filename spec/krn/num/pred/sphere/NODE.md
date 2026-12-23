---
id: KRN.NUM.PRED.SPHERE
title: Adaptive exact in-circle and in-sphere predicates
level: 4
parent: KRN.NUM.PRED
kind: task
status: leaf
phase: P0
size: M
owners: []
claimed_by:
built_in: [fid-num]
satisfies: [REQ-KRN.NUM.PRED-001, REQ-KRN.NUM.PRED-002]
covers: []
depends_on: [KRN.NUM.ERR, KRN.NUM.PRED.EXPAN]
uses_artifacts: []
side_effect: R1
determinism: D0
cli: []
mcp: []
journal: []
updated: 2026-12-15
---

# KRN.NUM.PRED.SPHERE: Adaptive exact in-circle and in-sphere predicates

## Purpose

Implements the degree-4 `incircle` and degree-5 `insphere` adaptive exact geometric predicates in `fid_num::pred`. Both use guarded non-FMA IEEE-754 fast filters with Shewchuk's exact error-bound constants (correcting the 6-ULP underestimate in the legacy `fid-fit` filter), escalate through adaptive floating-point expansions inside the safe exponent window, and fall back to exact dyadic integer arithmetic for subnormal, overflow-scale or extreme mixed-scale coordinates.

## Scope

**In:**
- `fid_num::pred::incircle(a: [f64; 2], b: [f64; 2], c: [f64; 2], d: [f64; 2]) -> Result<Sign, NumError>`
- `fid_num::pred::insphere(a: [f64; 3], b: [f64; 3], c: [f64; 3], d: [f64; 3], e: [f64; 3]) -> Result<Sign, NumError>`
- Re-exporting `incircle` and `insphere` from `fid_num::pred`
- Pinned non-FMA Shewchuk (1997) `ICC_ERRBOUND_{A,B,C}` and `ISP_ERRBOUND_{A,B,C}` constants, Stage-A finiteness and underflow guards, expansion and `Dyadic` escalation, permutation antisymmetry (`24/24` and `120/120`), signed-zero invariance and exact `Fraction` torture fixtures

**Out:**
- Error-free transforms, expansion primitives and `Dyadic` integer substrate (`KRN.NUM.PRED.EXPAN`)
- `orient2d`, `orient2d_value`, `orient3d` and `plane_side` (`KRN.NUM.PRED.ORIENT`)
- Cross-target self-test digest harness and workspace caller migration (`KRN.NUM.PRED.ADOPT`)

## Requirements

- **REQ-KRN.NUM.PRED.SPHERE-001** `incircle(a, b, c, d)` shall return `Ok(Sign)` equal to the exact real sign of the 3x3 lifted determinant `det([[a_x-d_x, a_y-d_y, ||a-d||^2], [b_x-d_x, b_y-d_y, ||b-d||^2], [c_x-d_x, c_y-d_y, ||c-d||^2]])` (`Pos` when `d` lies strictly inside the circumcircle of counter-clockwise `(a, b, c)`, `Zero` when cocircular, `Neg` when strictly outside) for every finite `f64` input.
- **REQ-KRN.NUM.PRED.SPHERE-002** `insphere(a, b, c, d, e)` shall return `Ok(Sign)` equal to the exact real sign of the 4x4 lifted determinant `det([a-e, ||a-e||^2; b-e, ||b-e||^2; c-e, ||c-e||^2; d-e, ||d-e||^2])` (`Pos` when `e` lies strictly inside the circumsphere of positively oriented `(a, b, c, d)` where `orient3d(a, b, c, d) == Pos`, `Zero` when cospherical, `Neg` when strictly outside) for every finite `f64` input.
- **REQ-KRN.NUM.PRED.SPHERE-003** Both predicates shall validate all coordinates through `fid_num::check_finite_slice` so any NaN returns `fid_num::NumError::NotANumber { op, index }` and any infinity returns `fid_num::NumError::Infinite { op, index }` naming the first offending flat coordinate index.
- **REQ-KRN.NUM.PRED.SPHERE-004** Both predicates shall check their tightened safe exponent windows (`[2^-185, 2^245]` for `incircle`, `[2^-135, 2^195]` for `insphere`) before executing Stage A (routing out-of-window coordinates directly to `Dyadic`), apply Shewchuk's exact non-FMA error-bound constants (including `ICC_ERRBOUND_A = 0x3cd4000000000006`, fixing the 6-ULP underestimate `0x3cd4000000000000` in legacy `fid-fit`) with defense-in-depth rejection of any non-finite or nonzero subnormal (`< f64::MIN_POSITIVE`) intermediate product or lift, and escalate through `KRN.NUM.PRED.EXPAN` expansions and `Dyadic` whenever uncertain.
- **REQ-KRN.NUM.PRED.SPHERE-005** `incircle` and `insphere` shall satisfy exact permutation antisymmetry across all 24 and 120 argument permutations respectively, treat `-0.0` identically to `+0.0`, and return bit-identical results across all Tier 1 targets and `wasm32-wasip1`.

## Acceptance criteria

- **AC-1** Given fixture `fixtures/num/pred-sphere-v1` (generated offline with Python `fractions.Fraction.from_float`), when `incircle` runs on every torture vector, then it matches exact `Fraction` on every case, including:
  - Catastrophic sign flip: `a=(0x3fba5e353f7ced92, 0x3fca1cac083126ea)`, `b=(0x3fb89374bc6a7efa, 0x3fc9fbe76c8b4396)`, `c=(0x3fb8d4fdf3b645a2, 0x3fc916872b020c4a)`, `d=(0x3fba9fbe76c8b437, 0x3fc9374bc6a7ef9c)` -> `Sign::Neg` (exact `~-2.407412e-37`, naive `f64` gives `+4.14e-25`);
  - Shifted circle false zero: `a=(0x40f86a3000000000, 0x40f86a4000000000)`, `b=(0x40f869c000000000, 0x40f86a3000000000)`, `c=(0x40f869d000000000, 0x40f869c000000000)`, `d=(0x40f86a3ffffffffd, 0x40f869cffffffffc)` -> `Sign::Neg` (exact `-625 * 2^-71`);
  - Clean `2^-27` false zero: `a=(1.0, 0.0)`, `b=(0.0, 1.0)`, `c=(-1.0, 0.0)`, `d=(0x3e40000000000000, -1.0)` -> `Sign::Neg` (exact `-2^-53`);
  - Stage-A subnormal-amplification attacks: `a=(2^500, 0.0)`, `b=(2^-540, 2^-200)`, `c=(0.0, -2^-540)`, `d=(0.0, 0.0)` -> `Sign::Neg` (exact `~-8.271806e-25`); and `a=(2^-538, 0.0)`, `b=(2^510, 2^-400)`, `c=(2^10, 2^-538)`, `d=(0.0, 0.0)` -> `Sign::Neg` (exact `-2^-56 + 2^-918 + 2^-1104 - 2^-1466 - 2^-1876 + 2^-2014`, `~-1.387779e-17`);
  - Degree-4 `2^-240` expansion-underflow attack (bypassing expansions into `Dyadic`): `base4 = 2^-240`, `ulp4 = 2^-292`, `a=(base4 + 2*ulp4, base4)`, `b=(base4 + 2*ulp4, base4 + 2*ulp4)`, `c=(base4, base4 + 2*ulp4)`, `d=(base4 + ulp4, base4 + ulp4)` -> `Sign::Pos` (exact `+2^-1165`);
  - Product overflow (`1e80 = 0x508afcef51f0fb5f`): `a=(1e80, 0.0)`, `b=(0.0, 1e80)`, `c=(-1e80, 0.0)`, `d=(0.0, 0.0)` -> `Sign::Pos`;
  - Subnormal underflow (`2^-1074 = 0x0000000000000001`): `a=(2^-1074, 0.0)`, `b=(0.0, 2^-1074)`, `c=(-2^-1074, 0.0)`, `d=(0.0, 0.0)` -> `Sign::Pos` (exact `+2^-4295`);
  - Extreme mixed scale: `a=(0x5f30000000000000, 0.0)`, `b=(0.0, 0x5f30000000000000)`, `c=(-2^500, 0.0)`, `d=(0x20b0000000000000, -2^500)` -> `Sign::Neg` (exact `-2`).
- **AC-2** Given fixture `fixtures/num/pred-sphere-v1` 3D sphere torture vectors, when `insphere` runs, then on canonical sphere `(1,0,0), (0,1,0), (-1,0,0), (0,0,-1)` it returns `Pos` for `e=(0,0,0)`, `Zero` for `e=(0,0,1)` and `Neg` for `e=(0,0,2)`, and matches exact `Fraction` on every torture vector, including:
  - Catastrophic sign flip: `a=(0x3fba5e353f7ced92, 0x3fca1cac083126ea, 0x3fd3333333333333)`, `b=(0x3fb89374bc6a7efa, 0x3fc9fbe76c8b4396, 0x3fd3333333333333)`, `c=(0x3fb8d4fdf3b645a2, 0x3fc916872b020c4a, 0x3fd3333333333333)`, `d=(0x3fb999999999999a, 0x3fc999999999999a, 0x3fd2e147ae147ae1)`, `e=(0x3fb999999999999b, 0x3fc999999999999a, 0x3fd3851eb851eb85)` -> `Sign::Neg` (exact `~-4.814825e-41`, naive `f64` gives `+1.62e-27`);
  - Catastrophic false zero: `a=(0x4008cccccccccccd, 0x4010cccccccccccd, 0x3fd3333333333333)`, `b=(0xc00f333333333333, 0x400999999999999a, 0x3fd3333333333333)`, `c=(0xc007333333333333, 0xc00e666666666666, 0x3fd3333333333333)`, `d=(0x3fb999999999999a, 0x3fc999999999999a, 0xc012cccccccccccd)`, `e=(0x3fb9999999999996, 0x3fc999999999999a, 0x4015333333333331)` -> `Sign::Pos` (exact `~+4.440892e-12`, naive `f64` gives `0.0`);
  - Clean `2^-27` false zero: `a=(1,0,0)`, `b=(0,1,0)`, `c=(-1,0,0)`, `d=(0,0,-1)`, `e=(0x3e40000000000000, 0.0, 1.0)` -> `Sign::Neg` (exact `-2^-53`);
  - Stage-A subnormal-amplification attacks: `a=(2^500, 0.0, 0.0)`, `b=(2^-540, 2^-300, 0.0)`, `c=(0.0, 2^-540, 2^-300)`, `d=(0.0, 0.0, 2^-10)`, `e=(0.0, 0.0, 0.0)` -> `Sign::Neg` (exact `~-8.077936e-28`); and `a=(2^-538, 0.0, 0.0)`, `b=(2^510, 2^-400, 0.0)`, `c=(2^10, 2^-538, 0.0)`, `d=(0.0, 0.0, -1.0)`, `e=(0.0, 0.0, 0.0)` -> `Sign::Neg` (exact `~-1.387779e-17`);
  - Degree-5 `2^-190` expansion-underflow attack (bypassing expansions into `Dyadic`): `base5 = 2^-190`, `ulp5 = 2^-242`, `a=(base5 + 2*ulp5, base5 + ulp5, base5 + ulp5)`, `b=(base5 + ulp5, base5 + 2*ulp5, base5 + ulp5)`, `c=(base5, base5 + ulp5, base5 + ulp5)`, `d=(base5 + ulp5, base5 + ulp5, base5)`, `e=(base5 + ulp5, base5 + ulp5, base5 + ulp5)` -> `Sign::Pos` (exact `+2^-1209`);
  - Product overflow (`1e65 = 0x4d6e62c4e38ff872`): `a=(1e65,0,0)`, `b=(0,1e65,0)`, `c=(-1e65,0,0)`, `d=(0,0,-1e65)`, `e=(0,0,0)` -> `Sign::Pos`;
  - Subnormal underflow: `a=(2^-1074,0,0)`, `b=(0,2^-1074,0)`, `c=(-2^-1074,0,0)`, `d=(0,0,-2^-1074)`, `e=(0,0,0)` -> `Sign::Pos` (exact `+2^-5369`);
  - Extreme mixed scale: `a=(0x52b0000000000000,0,0)`, `b=(0,0x52b0000000000000,0)`, `c=(-2^300,0,0)`, `d=(0,0,-2^300)`, `e=(0x2d30000000000000, 0.0, 0x52b0000000000000)` -> `Sign::Neg` (exact `-2^301`).
- **AC-3** Given representative non-degenerate and cocircular/cospherical inputs, when evaluated across all 24 permutations of `incircle` and all 120 permutations of `insphere`, then every permutation satisfies `sign(perm) == parity(perm) * base_sign`; replacing any `+0.0` with `-0.0` produces identical results.
- **AC-4** (error path) Given NaN or `±inf` in any coordinate of `a..d` (`incircle`) or `a..e` (`insphere`), when called, then it returns `fid_num::NumError::NotANumber { op, index: Some(i) }` or `fid_num::NumError::Infinite { op, index: Some(i) }` for the first offending flat coordinate index.
- **AC-5** Given a unit test verifying the pinned filter constants by bit pattern, then `ICC_ERRBOUND_A.to_bits() == 0x3cd4_0000_0000_0006` (and all 6 `ICC`/`ISP` bounds equal their pinned hex words), and `fid-knp1-lint` reports zero findings.

## Design

- **Registry command(s):** none; library functions re-exported at `fid_num::pred::{incircle, insphere}`.
- **Data structures:** pinned non-FMA IEEE-754 error-bound constants (derived for `EPS = 2^-53 = 0x3ca0000000000000` per Shewchuk 1997):
  - `ICC_ERRBOUND_A = (10 + 96*eps)*eps = 1.11022302462515772e-15` (`0x3cd4000000000006`) — explicitly correcting the 6-ULP underestimate (`0x3cd4000000000000`) in legacy `crates/fid-fit/src/vor/pred.rs`
  - `ICC_ERRBOUND_B = (4 + 48*eps)*eps = 4.44089209850063208e-16` (`0x3cc0000000000006`)
  - `ICC_ERRBOUND_C = (44 + 576*eps)*eps^2 = 5.42341872339446404e-31` (`0x39a6000000000009`)
  - `ISP_ERRBOUND_A = (16 + 224*eps)*eps = 1.77635683940025323e-15` (`0x3ce0000000000007`)
  - `ISP_ERRBOUND_B = (5 + 72*eps)*eps = 5.55111512312579158e-16` (`0x3cc4000000000009`)
  - `ISP_ERRBOUND_C = (71 + 1408*eps)*eps^2 = 8.75142566729561898e-31` (`0x39b1c0000000000b`)
- **Algorithm:**
  - Validate finite inputs via `fid_num::check_finite_slice` (flat coordinate order).
  - Pre-Stage-A safe-window gate: check that all nonzero coordinate magnitudes lie within the tightened degree-4 (`[2^-185, 2^245]` for `incircle`) or degree-5 (`[2^-135, 2^195]` for `insphere`) safe exponent window from `KRN.NUM.PRED.EXPAN`; if any nonzero coordinate falls outside, bypass Stage A and floating-point expansions completely and evaluate directly in `Dyadic` (eliminating all Stage-A subnormal-amplification false signs and expansion underflows).
  - Stage A fast filter (executed only inside the safe window): compute lifted permanent and determinant in plain non-FMA `f64`; accept fast sign ONLY when all intermediates are finite, no nonzero intermediate product, lift or sub-minor is subnormal (`< f64::MIN_POSITIVE`, defense-in-depth), `permanent >= FILTER_MIN` (`2^-960`) and `det.abs() > ERRBOUND_A * permanent`.
  - Stage B/C/D adaptive expansion (Shewchuk 1997): inside the tightened degree-4 (`[2^-185, 2^245]`) or degree-5 (`[2^-135, 2^195]`) exponent window, execute Shewchuk's adaptive expansion stages using `KRN.NUM.PRED.EXPAN`.
  - Final exact `Dyadic` tier: whenever any nonzero coordinate lies outside the safe window (including uniformly huge/tiny coordinates and mixed scales like `2^500` & `2^-500`) or any expansion intermediate trips a capacity/subnormal/overflow signal, evaluate the exact lifted determinant via `Dyadic` cofactor expansion (`KRN.NUM.PRED.EXPAN`).
- **Errors:** `fid_num::NumError::NotANumber { op, index }` and `fid_num::NumError::Infinite { op, index }`.
- **Determinism:** D0; non-FMA IEEE-754 binary64 and exact integer arithmetic only.
- **Performance budget:** Stage-A fast-path `incircle` < 25 ns, `insphere` < 60 ns on reference hardware [unverified until measured].
- **Crate:** `fid-num` (module `pred::sphere`, re-exported from `fid_num::pred`).

## Test fixtures

`fixtures/num/pred-sphere-v1`: generated by a committed offline Python script using `fractions.Fraction.from_float` containing every hex torture vector in AC-1 and AC-2 (including Stage-A subnormal-amplification attacks and `2^-240`/`2^-190` underflow vectors) plus 2 000 seeded near-cocircular, near-cospherical, permutation and extreme-scale cases, CC-BY-4.0.

## Build prompt

> In crate `fid-num` (`crates/fid-num/src/pred/sphere.rs` and re-exports in `src/pred/mod.rs`; pure Rust, `edition = "2021"`, `rust-version = "1.89"`, zero runtime dependencies, `#![forbid(unsafe_code)]`, `[lints] workspace = true`), implement adaptive exact `incircle` and `insphere` on top of `KRN.NUM.PRED.EXPAN`:
> 1. Pin Shewchuk (1997) sign conventions (`incircle`: positive strictly inside CCW `(a,b,c)`; `insphere`: positive strictly inside positively oriented `(a,b,c,d)` with `orient3d(a,b,c,d) == Pos`).
> 2. Pin exact non-FMA error-bound constants via `f64::from_bits`: `ICC_ERRBOUND_A = 0x3cd4000000000006` (fixing legacy `fid-fit`'s 6-ULP underestimate), `ICC_ERRBOUND_B = 0x3cc0000000000006`, `ICC_ERRBOUND_C = 0x39a6000000000009`, `ISP_ERRBOUND_A = 0x3ce0000000000007`, `ISP_ERRBOUND_B = 0x3cc4000000000009`, `ISP_ERRBOUND_C = 0x39b1c0000000000b`.
> 3. Validate all inputs via `fid_num::check_finite_slice`, gate Stage A BEFORE execution using the tightened degree-4 (`[2^-185, 2^245]`) and degree-5 (`[2^-135, 2^195]`) safe exponent windows (routing out-of-window inputs directly to `Dyadic`), reject any non-finite or nonzero subnormal (`< f64::MIN_POSITIVE`) intermediate product/lift in Stage A as defense-in-depth, and escalate through Shewchuk adaptive expansion stages B/C/D inside the window.
> 4. Add fixture generator + tests in `fixtures/num/pred-sphere-v1` and `crates/fid-num/tests/pred_sphere.rs` covering AC-1..AC-5 (every hex torture vector including Stage-A subnormal-amplification attacks, `2^-240`/`2^-190` underflow vectors, `2^500`/`2^-500` and `2^300`/`2^-300` mixed scale, all 24/120 permutations, `-0.0 == +0.0`, NaN/Inf indices, and exact bit-pattern verification of all 6 error-bound constants).
> Constraints (KNP-1 & CONSTITUTION §8): zero FMA/`mul_add`, zero `powi`, zero `f64::min`/`max`, zero `HashMap`/`HashSet`, zero runtime SIMD dispatch, zero `unsafe`, zero I/O; deny `unwrap`/`expect`/`panic`/`todo`/`unimplemented`/`unreachable`. Verify `cargo test -p fid-num`, `cargo clippy -p fid-num -- -D warnings`, `cargo fmt --check`, `fid-knp1-lint`, and `python3 tools/scope.py check`. Acceptance: AC-1..AC-5 of spec node `KRN.NUM.PRED.SPHERE`.

## Open questions

- **Built (2026-12-22).** `fid-num` module `pred::sphere`. AC-1 to AC-4 and the constants of AC-5 have tests in `tests/pred_sphere.rs`; that the lint finds nothing in `src/pred` is a test of `fid-knp1-lint` (`the_predicates_are_clean`).

## Children

_Leaf: none._
