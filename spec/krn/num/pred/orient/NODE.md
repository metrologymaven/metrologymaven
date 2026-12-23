---
id: KRN.NUM.PRED.ORIENT
title: Adaptive exact 2D/3D orientation and plane-side predicates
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

# KRN.NUM.PRED.ORIENT: Adaptive exact 2D/3D orientation and plane-side predicates

## Purpose

Implements the adaptive exact orientation and plane-side geometric predicates in `fid_num::pred`: `orient2d`, `orient2d_value`, `orient3d` and `plane_side`. Each uses a guarded non-FMA IEEE-754 fast filter, escalates through Shewchuk's adaptive floating-point expansions, and falls back to exact dyadic integer arithmetic whenever coordinates risk overflow or underflow, guaranteeing exact signs for every finite `f64` input.

## Scope

**In:**
- `fid_num::pred::orient2d(a: [f64; 2], b: [f64; 2], c: [f64; 2]) -> Result<Sign, NumError>`
- `fid_num::pred::orient2d_value(a: [f64; 2], b: [f64; 2], c: [f64; 2]) -> Result<f64, NumError>` (exact sign matching `orient2d` and at least 8 significant digits when representable, required by `KRN.MZ.VOR`)
- `fid_num::pred::orient3d(a: [f64; 3], b: [f64; 3], c: [f64; 3], d: [f64; 3]) -> Result<Sign, NumError>` with pinned Shewchuk (1997) sign convention
- `fid_num::pred::plane_side(origin: [f64; 3], normal: [f64; 3], point: [f64; 3]) -> Result<Sign, NumError>` (`sign(normal · (point - origin))`, required by `SCAN.MESHOP.CUT.PLANE` and `KRN.CONS.DERIV.SECT.MESH`)
- Pinned non-FMA error-bound constants, Stage-A underflow/overflow guards, permutation antisymmetry and signed-zero invariance tests, and exact `Fraction` torture fixtures

**Out:**
- Error-free transforms, expansion primitives and `Dyadic` integer substrate (`KRN.NUM.PRED.EXPAN`)
- `incircle` and `insphere` predicates (`KRN.NUM.PRED.SPHERE`)
- Cross-target self-test digest harness and workspace caller migration (`KRN.NUM.PRED.ADOPT`)

## Requirements

- **REQ-KRN.NUM.PRED.ORIENT-001** `orient2d(a, b, c)` shall return `Ok(Sign)` equal to the exact real sign of `det([[a_x - c_x, a_y - c_y], [b_x - c_x, b_y - c_y]])` (`+1` for strictly counter-clockwise `(a, b, c)`, `-1` for clockwise, `0` for collinear) for every finite `f64` input, returning `fid_num::NumError::NotANumber { op, index }` or `fid_num::NumError::Infinite { op, index }` for any non-finite coordinate.
- **REQ-KRN.NUM.PRED.ORIENT-002** `orient2d_value(a, b, c)` shall return a finite `f64` whose sign strictly equals `orient2d(a, b, c)` (zero if and only if `Sign::Zero`) and agrees with the exact determinant to at least 8 significant digits whenever the exact determinant lies within normal `f64` range, returning `fid_num::NumError::Infinite` if the exact determinant exceeds `f64::MAX`.
- **REQ-KRN.NUM.PRED.ORIENT-003** `orient3d(a, b, c, d)` shall follow Shewchuk's pinned sign convention returning the exact sign of `det([a - d; b - d; c - d]) = -((b - a) × (c - a)) · (d - a)` (`Pos` when `d` lies strictly below counter-clockwise `(a, b, c)`, e.g. `orient3d([0,0,0], [1,0,0], [0,1,0], [0,0,-1]) == Ok(Sign::Pos)`) for every finite `f64` input.
- **REQ-KRN.NUM.PRED.ORIENT-004** `plane_side(origin, normal, point)` shall return the exact real sign of `normal · (point - origin)` for every finite `f64` input, returning `fid_num::NumError::NotANumber` or `fid_num::NumError::Infinite` for any non-finite input.
- **REQ-KRN.NUM.PRED.ORIENT-005** Every predicate shall check its tightened safe exponent window (`[2^-425, 2^500]` for `orient2d`/`plane_side`, `[2^-265, 2^330]` for `orient3d`) before executing Stage A, reject any non-finite or nonzero subnormal (`< f64::MIN_POSITIVE`) intermediate as defense-in-depth, and escalate through `KRN.NUM.PRED.EXPAN` expansions and the `Dyadic` final tier whenever uncertain or out of window.
- **REQ-KRN.NUM.PRED.ORIENT-006** `orient2d` and `orient3d` shall satisfy exact permutation antisymmetry over all 6 and 24 argument permutations respectively while treating `-0.0` identically to `+0.0` with bit-identical results across all Tier 1 targets and `wasm32-wasip1`.

## Acceptance criteria

- **AC-1** Given fixture `fixtures/num/pred-orient-v1` (generated offline with Python `fractions.Fraction.from_float`), when `orient2d` runs on every torture vector, then it returns the exact sign on every case, including:
  - Catastrophic sign flip: `a=(0x3fe0000000000010, 0x3fe0000000000010)`, `b=(0x4028000000000000, 0x4028000000000001)`, `c=(0x4038000000000000, 0x4038000000000001)` -> `Sign::Neg` (exact `-281474976710657 * 2^-98`);
  - Wilkinson false zero: `a=(0x3ff0000000000001, 0x3ff0000000000002)`, `b=(0x3ff0000000000002, 0x3ff0000000000003)`, `c=(0.0, 0.0)` -> `Sign::Neg` (exact `-2^-104`);
  - Large-offset false zero: `a=(1.0, 1.0)`, `b=(0x3ff0000000000001, 0x3ff0000000000002)`, `c=(0x4340000000000000, 0x4340000000000000)` -> `Sign::Neg` (exact `-9007199254740991 * 2^-52`);
  - Dekker split overflow: `a=(0x7e40000000000000, 0.0)`, `b=(0x7e40000000000001, 0x7e40000000000000)`, `c=(0.0, 0x7e40000000000000)` -> `Sign::Pos` (exact `+4503599627370497 * 2^1942`);
  - Product overflow (`1e155 = 0x601dd55745cbb7ed`): `a=(1e155, 0.0)`, `b=(1e155, 1e155)`, `c=(0.0, 1e155)` -> `Sign::Pos`;
  - Subnormal underflow (`2^-1074 = 0x0000000000000001`): `a=(0.0, 0.0)`, `b=(2^-1074, 0.0)`, `c=(0.0, 2^-1074)` -> `Sign::Pos` (exact `+2^-2148`);
  - Extreme mixed scale: `a=(0.0, 0.0)`, `b=(0x7e70000000000000, 0x0000000000000001)`, `c=(0x7e70000000000000, 0.0)` -> `Sign::Neg` (exact `-2^-74`).
- **AC-2** Given the same `orient2d` fixture cases whose exact determinant is finite in `f64` plus the near-threshold fast-path attack triple `a=(0x3ff0000004af4374, 0x3ff0000002000001)`, `b=(0x3ff0000014000001, 0x3ff0000016af4374)`, `c=(0x3ca0000000000000, 0x3ca0000000000000)` (where `|det|/detsum = 1.0001e-8` would suffer `3.1729e-8` relative error under a `1e-8` guard), when `orient2d_value` runs with its `1e-7 * detsum` guard (certified worst-case fast-path relative error `<= 3.331e-9 < 1e-8`), then its sign matches `orient2d`, its relative error against exact `Fraction` is `<= 1e-8` on all normal-range cases, and on the product-overflow case (`~1e310`) it returns `Err(fid_num::NumError::Infinite { op: "pred.orient2d_value", index: None })`.
- **AC-3** Given fixture `fixtures/num/pred-orient-v1` 3D torture vectors, when `orient3d` runs, then it satisfies the pinned sign convention `orient3d([0,0,0], [1,0,0], [0,1,0], [0,0,-1]) == Ok(Sign::Pos)` and matches exact `Fraction` on every torture vector, including:
  - Full-3D catastrophic cancellation: `a=(0x3fdfffffffffffe0, 0x3fe0000000000000, 0x3fdfffffffffffe0)`, `b=(0x4028000000000000, 0x4028000000000001, 0x4027ffffffffffff)`, `c=(0x4028000000000000, 0x402a000000000000, 0x4026000000000000)`, `d=(0x4038000000000000, 0x4038000000000001, 0x4037ffffffffffff)` -> `Sign::Neg` (exact `-1688849860263933 * 2^-96`);
  - Catastrophic false zero: `a=(1.0, 1.0, 0.0)`, `b=(2.0, 1.0, 1.0)`, `c=(3.0, 2.0, 0x3ff888a86397f0a6)`, `d=(0x4030000000000000, 0x4030004000000000, 0x4020000000000000)` -> `Sign::Neg` (exact `-37805 * 2^-61`);
  - Wilkinson false zero: `a=(0x3ff0000000000001, 0x3ff0000000000002, 0.0)`, `b=(0x3ff0000000000002, 0x3ff0000000000003, 0.0)`, `c=(0.0, 0.0, 1.0)`, `d=(0.0, 0.0, 0.0)` -> `Sign::Neg` (exact `-2^-104`);
  - Stage-A subnormal-amplification attacks: `a=(2^-300, 0.0, -2^1000)`, `b=(2^-540, 2^-300, 0.0)`, `c=(0.0, 2^-540, 2^-300)`, `d=(0.0, 0.0, 0.0)` -> `Sign::Neg` (exact `~-8.271806e-25`); and `a=(2^-538, 0.0, 0.0)`, `b=(0.0, 2^-400, 2^1020)`, `c=(0.0, 2^-538, 2^20)`, `d=(0.0, 0.0, 0.0)` -> `Sign::Neg` (exact `-2^-56 + 2^-918`);
  - Degree-3 `2^-320` expansion-underflow attacks (bypassing expansions into `Dyadic`): `d=(2^-320, 2^-320, 2^-320)` with `+2^-372` steps along `x`, `y`, `z` -> `Sign::Pos` (exact `+2^-1116`); and `d=(0.0, 0.0, 0.0)`, `a=(0x2bf0000002c18f47, 0x2bf00000006da3f6, 0x2bf0000001efba66)`, `b=(0x2bf0000002c18fa2, 0x2bf00000006da441, 0x2bf0000001efba10)`, `c=(0x2bf0000002c19004, 0x2bf00000006da493, 0x2bf0000001efb9c1)` -> `Sign::Pos` (exact `+46847935127 / 2^1116`);
  - Product overflow (`1e105 = 0x55bbe7abd3781eca`): `a=(0,0,0)`, `b=(1e105,0,0)`, `c=(0,1e105,0)`, `d=(0,0,-1e105)` -> `Sign::Pos`;
  - Subnormal underflow: `a=(0,0,0)`, `b=(2^-1074,0,0)`, `c=(0,2^-1074,0)`, `d=(0,0,-2^-1074)` -> `Sign::Pos` (exact `+2^-3222`);
  - Extreme mixed scale: `a=(0,0,0)`, `b=(0x7e70000000000000,0,0)`, `c=(0,0x7e70000000000000,0)`, `d=(0,0,-2^-1074)` -> `Sign::Pos` (exact `+2^926`).
- **AC-4** Given the cancellation vector `origin=(0.0, 0.0, 0.0)`, `normal=(0x3ff0000000000001, 0xbff0000000000002, 0.0)`, `point=(0x3ff0000000000003, 0x3ff0000000000002, 0.0)` (naive `f64` dot = `0.0`, exact `-2^-104`), plus overflow (`1e200`), subnormal (`2^-1074`) and mixed-scale (`2^1000`, `2^-1074`) plane-side vectors, when `plane_side` runs, then every sign equals exact `Fraction`.
- **AC-5** Given representative non-degenerate and degenerate inputs, when evaluated across all 6 permutations of `orient2d` and all 24 permutations of `orient3d`, then every permutation satisfies `sign(perm) == parity(perm) * base_sign`; replacing any `+0.0` with `-0.0` produces identical results; and passing NaN or `±inf` in any coordinate returns `NotANumber` or `Infinite` with the first offending flat coordinate index.

## Design

- **Registry command(s):** none; library functions re-exported at `fid_num::pred::{orient2d, orient2d_value, orient3d, plane_side}`.
- **Data structures:** pinned non-FMA IEEE-754 error-bound constants (derived for `EPS = 2^-53 = 0x3ca0000000000000` per Shewchuk 1997):
  - `RESULT_ERRBOUND = (3 + 8*eps)*eps = 3.33066907387547061e-16` (`0x3cb8000000000002`)
  - `CCW_ERRBOUND_A = (3 + 16*eps)*eps = 3.33066907387547159e-16` (`0x3cb8000000000004`)
  - `CCW_ERRBOUND_B = (2 + 12*eps)*eps = 2.22044604925031456e-16` (`0x3cb0000000000003`)
  - `CCW_ERRBOUND_C = (9 + 64*eps)*eps^2 = 1.10933564796704873e-31` (`0x3982000000000004`)
  - `O3D_ERRBOUND_A = (7 + 56*eps)*eps = 7.77156117237610269e-16` (`0x3ccc000000000007`)
  - `O3D_ERRBOUND_B = (3 + 28*eps)*eps = 3.33066907387547307e-16` (`0x3cb8000000000007`)
  - `O3D_ERRBOUND_C = (26 + 288*eps)*eps^2 = 3.20474742746036440e-31` (`0x399a000000000009`)
  - `PLANE_SIDE_ERRBOUND_A = (4 + 32*eps)*eps = 4.44089209850063011e-16` (`0x3cc0000000000004`, strictly exceeding the exact a posteriori bound `(4*eps + 4*eps^2 + eps^3)*(1 + eps)^3`)
- **Algorithm:**
  - Validate finite inputs via `fid_num::check_finite_slice` (flat coordinate order `[a0, a1, b0, b1, ...]`).
  - Pre-Stage-A safe-window gate: check that all nonzero coordinate magnitudes lie within the tightened degree-2 (`[2^-425, 2^500]` for `orient2d`/`plane_side`) or degree-3 (`[2^-265, 2^330]` for `orient3d`) safe exponent window from `KRN.NUM.PRED.EXPAN`; if any nonzero coordinate lies outside the window, bypass Stage A and floating-point expansions completely and evaluate directly in `Dyadic` (eliminating all subnormal-amplification false signs in Stage A and underflow in expansions).
  - Stage A fast filter (executed only inside the safe window): evaluate floating-point determinant and permanent `detsum`/`permanent`. Accept fast sign ONLY when all intermediates are finite, no nonzero intermediate product or sub-minor is subnormal (`< f64::MIN_POSITIVE`, defense-in-depth), `detsum >= FILTER_MIN` (`2^-960`), and `det.abs() > ERRBOUND_A * detsum`.
  - Stage B/C/D adaptive expansion (Shewchuk 1997): inside the safe degree-2 (`[2^-425, 2^500]`) or degree-3 (`[2^-265, 2^330]`) window, run Shewchuk's adaptive B/C/D expansion stages (or exact expansion sum of `two_product` terms for `plane_side`).
  - Final exact `Dyadic` tier: whenever coordinates fall outside the safe exponent window or any expansion stage encounters a capacity/subnormal/overflow signal, evaluate the exact determinant or dot product in `Dyadic` (`KRN.NUM.PRED.EXPAN`).
  - `orient2d_value`: inside `[2^-425, 2^500]`, fast-path returns `det` only when all intermediates are finite and non-subnormal, `detsum >= FILTER_MIN`, and `det.abs() > 1e-7 * detsum` (certified worst-case relative error `<= (3 + 16*eps)*eps / 1e-7 = 3.331e-9 < 1e-8`); otherwise compresses the exact expansion (or evaluates in `Dyadic` when out of window), returning `NumError::Infinite` if exact magnitude exceeds `f64::MAX` and rounding nonzero underflowing magnitudes to `±f64::from_bits(1)` so `orient2d_value == 0.0` iff `orient2d == Sign::Zero`.
- **Errors:** `fid_num::NumError::NotANumber { op, index }` and `fid_num::NumError::Infinite { op, index }`.
- **Determinism:** D0; non-FMA IEEE-754 binary64 and exact integer arithmetic only.
- **Performance budget:** Stage-A fast-path `orient2d` < 10 ns, `orient3d` < 25 ns, `plane_side` < 12 ns on reference hardware [unverified until measured].
- **Crate:** `fid-num` (module `pred::orient`, re-exported from `fid_num::pred`).

## Test fixtures

`fixtures/num/pred-orient-v1`: generated by a committed offline Python script using `fractions.Fraction.from_float` containing all hex torture vectors from AC-1..AC-4 (including Stage-A subnormal-amplification attacks, `2^-320` underflow vectors, and `orient2d_value` near-threshold attacks) plus 2 000 seeded near-collinear, near-coplanar, permutation and extreme-scale cases, CC-BY-4.0.

## Build prompt

> In crate `fid-num` (`crates/fid-num/src/pred/orient.rs` and re-exports in `src/pred/mod.rs`; pure Rust, `edition = "2021"`, `rust-version = "1.89"`, zero runtime dependencies, `#![forbid(unsafe_code)]`, `[lints] workspace = true`), implement adaptive exact `orient2d`, `orient2d_value`, `orient3d` and `plane_side` on top of `KRN.NUM.PRED.EXPAN`:
> 1. Pin Shewchuk (1997) sign conventions explicitly (`orient2d`: positive CCW `(a,b,c)`; `orient3d`: positive when `d` lies strictly below CCW `(a,b,c)`, i.e. `det([a-d; b-d; c-d])`, `orient3d([0,0,0],[1,0,0],[0,1,0],[0,0,-1]) == Ok(Sign::Pos)`; `plane_side`: exact sign of `normal · (point - origin)`).
> 2. Pin exact non-FMA constants using `f64::from_bits`: `RESULT_ERRBOUND = 0x3cb8000000000002`, `CCW_ERRBOUND_A = 0x3cb8000000000004`, `CCW_ERRBOUND_B = 0x3cb0000000000003`, `CCW_ERRBOUND_C = 0x3982000000000004`, `O3D_ERRBOUND_A = 0x3ccc000000000007`, `O3D_ERRBOUND_B = 0x3cb8000000000007`, `O3D_ERRBOUND_C = 0x399a000000000009`, `PLANE_SIDE_ERRBOUND_A = 0x3cc0000000000004`.
> 3. Validate all inputs via `fid_num::check_finite_slice`, gate Stage A BEFORE execution using the tightened degree-2 (`[2^-425, 2^500]`) and degree-3 (`[2^-265, 2^330]`) safe exponent windows (routing out-of-window inputs directly to `Dyadic`), reject any non-finite or nonzero subnormal (`< f64::MIN_POSITIVE`) intermediate in Stage A as defense-in-depth, and escalate through Shewchuk expansion stages B/C/D inside the window.
> 4. Implement `orient2d_value` using the `det.abs() > 1e-7 * detsum` fast-path guard (certified worst-case relative error `<= 3.331e-9 < 1e-8`), returning exact sign matching `orient2d` and `>= 8` significant digits when representable, returning `NumError::Infinite` on exact `> f64::MAX` overflow and preserving nonzero sign on subnormal underflow.
> 5. Add fixture generator + tests in `fixtures/num/pred-orient-v1` and `crates/fid-num/tests/pred_orient.rs` covering AC-1..AC-5 (every hex torture vector including Stage-A subnormal-amplification attacks, `2^-320` underflow attacks, `orient2d_value` `0x3ff0000004af4374` attack, all 6/24 permutations, `-0.0 == +0.0`, NaN/Inf error indices, and cross-target bit identity).
> Constraints (KNP-1 & CONSTITUTION §8): zero FMA/`mul_add`, zero `powi`, zero `f64::min`/`max`, zero `HashMap`/`HashSet`, zero runtime SIMD dispatch, zero `unsafe`, zero I/O; deny `unwrap`/`expect`/`panic`/`todo`/`unimplemented`/`unreachable`. Verify `cargo test -p fid-num`, `cargo clippy -p fid-num -- -D warnings`, `cargo fmt --check`, `fid-knp1-lint`, and `python3 tools/scope.py check`. Acceptance: AC-1..AC-5 of spec node `KRN.NUM.PRED.ORIENT`.

## Open questions

- None.

## Children

_Leaf: none._
