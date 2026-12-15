---
id: KRN.NUM.PRED.ADOPT
title: Cross-target predicate self-test, caller migration and single-owner guard
level: 4
parent: KRN.NUM.PRED
kind: task
status: leaf
phase: P0
size: S
owners: []
claimed_by:
satisfies: [REQ-KRN.NUM.PRED-002, REQ-KRN.NUM.PRED-003]
covers: []
depends_on: [KRN.NUM.PRED.ORIENT, KRN.NUM.PRED.SPHERE]
uses_artifacts: []
side_effect: R1
determinism: D0
cli: []
mcp: []
journal: []
updated: 2026-12-15
---

# KRN.NUM.PRED.ADOPT: Cross-target predicate self-test, caller migration and single-owner guard

## Purpose

Completes `KRN.NUM.PRED` by adding the deterministic cross-target self-test digest generator to `fid_num::pred`, migrating every existing duplicate geometric predicate implementation in the workspace onto `fid_num::pred`, and enforcing single-owner predicate discipline across `KRN.MZ.VOR`, `SCAN.MESHOP.CUT`, `SCAN.MESHOP.REPAIR.DETECT` and `SCAN.POLY.SURF.FAN`.

## Scope

**In:**
- Deterministic `fid_num::pred::selftest` API (`PredId`, `SELFTEST_CASES_PER_PRED`, `selftest_outputs(PredId) -> impl Iterator<Item = u64>`) matching live `fid_num::f::selftest_outputs`, with golden SHA-256 digests verified bit-identical across Linux x86-64, macOS ARM64, Windows x86-64 and `wasm32-wasip1` under `wasmtime`
- KNP-1 zero-FMA audit of `crates/fid-num/src/pred/**` via `fid-knp1-lint`
- Removing duplicate predicate arithmetic in `crates/fid-fit/src/vor/pred.rs` and migrating `KRN.MZ.VOR` (`vor/mod.rs`, `vor/tri.rs`, `xchk::mic`, `mz_flat::caliper`, `mz_flat::problem`, updating `crates/fid-fit/tests/vor.rs`) to `fid_num::pred::{orient2d, orient2d_value, incircle}` with explicit `Result`/`FitError::Num` propagation (never swallowing `Err(NumError)` to `0`)
- Switching `crates/fid-scan-poly/src/fan.rs` (`SCAN.POLY.SURF.FAN`) to `fid_num::pred::{orient2d, incircle}` with explicit `PolyError::Numeric` propagation (never swallowing `Err(NumError)` to `0`) and removing the temporary `fid-fit` dependency from `crates/fid-scan-poly/Cargo.toml`
- Delegating plain-`f64` `orient_f64` and `incircle_f64` in `crates/fid-geo-cad/src/topo/trim/exact.rs` as well as `crates/fid-geo-cad/src/tess/predicates.rs` to `fid_num::pred::{orient2d, incircle}`, keeping ONLY periodic `Shifted` arithmetic inside `exact.rs`
- Workspace hygiene integration test (gated with `#[cfg(not(target_arch = "wasm32"))]` using `fid_testkit::WORKSPACE_ROOT`) asserting that `KRN.MZ.VOR` (`fid-fit`), `SCAN.POLY.SURF.FAN` (`fid-scan-poly`), `SCAN.MESHOP.CUT` and `SCAN.MESHOP.REPAIR.DETECT` (`fid-scan-mesh`), `fid-geo-cad/src/tess/`, and plain-`f64` paths in `exact.rs` contain no local duplicate `orient2d`/`orient3d`/`incircle`/`insphere` implementations

**Out:**
- EFT, expansion and `Dyadic` primitives (`KRN.NUM.PRED.EXPAN`)
- Orientation and sphere predicate implementations (`KRN.NUM.PRED.ORIENT`, `KRN.NUM.PRED.SPHERE`)
- Implementing unbuilt `SCAN.MESHOP.CUT` and `SCAN.MESHOP.REPAIR.DETECT` leaves (they consume `fid_num::pred` directly when built)
- Periodic `Shifted` (`x + k*p`) exact trim arithmetic owned by `GEO.CAD.TOPO.TRIM` (`fid_geo_cad::topo::trim::exact`)

## Requirements

- **REQ-KRN.NUM.PRED.ADOPT-001** `fid_num::pred` shall expose `PredId::{Orient2d, Orient2dValue, Orient3d, PlaneSide, Incircle, Insphere}` (`PredId::ALL`), `SELFTEST_CASES_PER_PRED`, and `selftest_outputs(id: PredId) -> impl Iterator<Item = u64>` producing a deterministic stream of result encodings whose SHA-256 digest is identical on Linux x86-64, macOS ARM64, Windows x86-64 and `wasm32-wasip1` under `wasmtime`.
- **REQ-KRN.NUM.PRED.ADOPT-002** The `fid-fit` crate (`KRN.MZ.VOR`, `KRN.ENV.MIC`, `KRN.MZ.LIN.FLAT`) shall call `fid_num::pred::{orient2d, orient2d_value, incircle}` and propagate `Result`/`FitError::Num(NumError)` explicitly across `vor`, `xchk::mic`, `mz_flat::caliper`, `mz_flat::problem` and `tests/vor.rs` (forbidding mapping `Err(NumError)` to `0` per CONSTITUTION §4), with no local expansion-arithmetic or Shewchuk predicate implementation remaining in `crates/fid-fit/src/vor/`.
- **REQ-KRN.NUM.PRED.ADOPT-003** The `fid-scan-poly` crate (`SCAN.POLY.SURF.FAN`) shall call `fid_num::pred::{orient2d, incircle}` directly while propagating `PolyError::Numeric(NumError)` cleanly (never swallowing `Err(NumError)` to `0`), with `fid-fit` removed from `crates/fid-scan-poly/Cargo.toml`.
- **REQ-KRN.NUM.PRED.ADOPT-004** Both plain-`f64` functions `orient_f64` and `incircle_f64` in `crates/fid-geo-cad/src/topo/trim/exact.rs` and their wrappers in `crates/fid-geo-cad/src/tess/predicates.rs` shall delegate to `fid_num::pred::{orient2d, incircle}`, keeping ONLY periodic `Shifted` arithmetic inside `exact.rs`.
- **REQ-KRN.NUM.PRED.ADOPT-005** A host-gated workspace hygiene test (`#[cfg(not(target_arch = "wasm32"))]`, resolving paths via `fid_testkit::WORKSPACE_ROOT`) shall verify that `crates/fid-fit`, `crates/fid-scan-poly`, `crates/fid-scan-mesh`, `crates/fid-geo-cad/src/tess/` and plain-`f64` paths of `crates/fid-geo-cad/src/topo/trim/exact.rs` define no independent Shewchuk/expansion predicate implementations for `orient2d`, `orient3d`, `incircle` or `insphere`.

## Acceptance criteria

- **AC-1** Given fixture `fixtures/num/pred-selftest-v1` (seeded generator specification and golden SHA-256 per `PredId` across normal, near-degenerate, overflow, subnormal, mixed-scale and non-finite inputs), when `selftest_outputs` runs on x86-64 Linux, ARM64 macOS, x86-64 Windows and `wasm32-wasip1` under `wasmtime`, then every `PredId` digest equals its golden SHA-256 bit for bit.
- **AC-2** Given `crates/fid-num/src/pred/**`, when `fid-knp1-lint` runs, then zero findings are reported (including zero `KNP1-FMA`, `KNP1-POW`, `KNP1-MINMAX`, `KNP1-HASH`, `KNP1-SIMD`, `KNP1-UNSAFE` findings).
- **AC-3** Given the migrated `fid-fit`, `fid-scan-poly` and `fid-geo-cad` crates (including updated `crates/fid-fit/tests/vor.rs` and non-finite propagation checks verifying `Err(NumError)` is never mapped to `0`), when their full acceptance test suites run (`cargo test -p fid-fit -p fid-scan-poly -p fid-geo-cad`), then 100% of tests pass without regression and `crates/fid-scan-poly/Cargo.toml` no longer depends on `fid-fit`.
- **AC-4** Given the single-owner workspace hygiene test in `crates/fid-num/tests/pred_adopt.rs` (gated with `#[cfg(not(target_arch = "wasm32"))]` using `fid_testkit::WORKSPACE_ROOT` so `wasm32-wasip1` test execution passes cleanly), when scanning `crates/fid-fit/src/`, `crates/fid-scan-poly/src/`, `crates/fid-scan-mesh/src/`, `crates/fid-geo-cad/src/tess/` and `crates/fid-geo-cad/src/topo/trim/exact.rs`, then zero local `two_prod`/`expansion_sum`/`ORIENT2D_ERRBOUND`/`CCW_ERRBOUND`/`INCIRCLE_ERRBOUND`/`incircle_filter` plain-`f64` predicate duplicates exist outside `crates/fid-num/src/pred/`.

## Design

- **Registry command(s):** none; library self-test API in `fid_num::pred` plus caller migration.
- **Data structures:**
  - `pub enum PredId { Orient2d, Orient2dValue, Orient3d, PlaneSide, Incircle, Insphere }` with `pub const ALL: [PredId; 6]` and `pub const fn name(self) -> &'static str`.
  - `pub const SELFTEST_CASES_PER_PRED: usize = 2_000;` (deterministic mix generated via `fid_num::rng::philox4x32_10` or splitmix64 over bit patterns, matching `fid_num::f::selftest_outputs`: normal, near-degenerate, exact zero, overflow-scale, subnormal, mixed-scale, and non-finite inputs).
  - `pub fn selftest_outputs(id: PredId) -> impl Iterator<Item = u64>` encoding `Ok(Sign::Neg|Zero|Pos)` as `0|1|2`, `Ok(f64)` as `val.to_bits()`, and `Err(NotANumber|Infinite)` with stable error tag + index bits (matching `fid_num::f::SELFTEST_ERROR_BITS` discipline).
- **Algorithm:**
  - Migration of `crates/fid-fit/src/vor/pred.rs`: replace the 413-line local expansion engine and re-export `fid_num::pred::{incircle, orient2d, Sign}` (or thin `Result`-returning delegates for `orient2d`, `orient2d_value`, `incircle`), migrating `vor/mod.rs`, `vor/tri.rs`, `xchk::mic`, `mz_flat::caliper`, `mz_flat::problem` and `tests/vor.rs` to propagate `Result`/`FitError::Num(NumError)` cleanly — explicitly forbidding swallowing `Err(NumError)` to `0` (`CONSTITUTION §4`).
  - Migration of `crates/fid-scan-poly/src/fan.rs`: import `fid_num::pred::{incircle, orient2d, Sign}` directly, propagate `Err(NumError)` into `PolyError::Numeric(NumError)` (never mapping errors to `0`), and drop `fid-fit` from `crates/fid-scan-poly/Cargo.toml`.
  - Migration of `crates/fid-geo-cad/src/topo/trim/exact.rs` and `crates/fid-geo-cad/src/tess/predicates.rs`: delegate BOTH plain-`f64` `exact::orient_f64` and `exact::incircle_f64` (removing the duplicate plain-`f64` `filter`/`incircle_filter` copies in `exact.rs` and mapping `Result<Sign, NumError>` to `Option<Ordering>`) as well as `tess/predicates.rs` to `fid_num::pred::{orient2d, incircle}`, keeping ONLY periodic `Shifted` (`x + k*p`) arithmetic inside `exact.rs`.
  - Note on spec-graph layering: this leaf intentionally declares NO `depends_on:` edges to `KRN.MZ.VOR`, `SCAN.*` or `GEO.*` (which all transitively depend on `KRN.NUM`), keeping the spec graph strictly acyclic while migrating those callers in the build PR.
- **Errors:** `fid_num::NumError::{NotANumber, Infinite}` (encoded deterministically inside `selftest_outputs`, and explicitly propagated by migrated callers).
- **Determinism:** D0; deterministic input generator and D0 predicates.
- **Performance budget:** full 6 x 2 000-case self-test completes in < 50 ms on reference hardware [unverified until measured].
- **Crate:** `fid-num` (`src/pred/selftest.rs`) plus thin caller migrations in `fid-fit`, `fid-scan-poly` and `fid-geo-cad`.

## Test fixtures

`fixtures/num/pred-selftest-v1`: deterministic seed table and golden SHA-256 digests per `PredId`, computed offline and checked with `fid_testkit::Sha256Hasher`, CC-BY-4.0.

## Build prompt

> In crate `fid-num` (`crates/fid-num/src/pred/selftest.rs` and re-exports in `src/pred/mod.rs`; pure Rust, `edition = "2021"`, `rust-version = "1.89"`, zero runtime dependencies, `#![forbid(unsafe_code)]`, `[lints] workspace = true`) plus caller migrations in `crates/fid-fit`, `crates/fid-scan-poly` and `crates/fid-geo-cad`:
> 1. Add `pub enum PredId { Orient2d, Orient2dValue, Orient3d, PlaneSide, Incircle, Insphere }` (`PredId::ALL`, `PredId::name`), `pub const SELFTEST_CASES_PER_PRED: usize = 2_000`, and `pub fn selftest_outputs(id: PredId) -> impl Iterator<Item = u64>` covering normal, near-degenerate, exact-zero, overflow, subnormal, mixed-scale and non-finite cases with golden SHA-256 digests in `fixtures/num/pred-selftest-v1` (checked via `fid_testkit::Sha256Hasher`).
> 2. Replace the duplicate 413-line Shewchuk implementation in `crates/fid-fit/src/vor/pred.rs` with `fid_num::pred::{orient2d, orient2d_value, incircle}` and update `vor/mod.rs`, `vor/tri.rs`, `xchk::mic`, `mz_flat::caliper`, `mz_flat::problem` and `tests/vor.rs` to propagate `Result`/`FitError::Num(NumError)` explicitly — NEVER swallowing `Err(NumError)` to `0` (`CONSTITUTION §4`, zero `unwrap`/`expect`/`panic` in non-test code).
> 3. Switch `crates/fid-scan-poly/src/fan.rs` from `fid_fit::vor::{incircle, orient2d}` to `fid_num::pred::{incircle, orient2d}`, propagate `PolyError::Numeric(NumError)` cleanly (never swallowing errors to `0`), and remove `fid-fit` from `crates/fid-scan-poly/Cargo.toml`.
> 4. Delegate BOTH plain-`f64` `orient_f64` and `incircle_f64` in `crates/fid-geo-cad/src/topo/trim/exact.rs` (removing duplicate plain-`f64` `filter`/`incircle_filter` copies) and wrappers in `crates/fid-geo-cad/src/tess/predicates.rs` to `fid_num::pred::{orient2d, incircle}`, keeping ONLY periodic `Shifted` arithmetic in `exact.rs`.
> 5. Add tests in `crates/fid-num/tests/pred_adopt.rs` checking golden digests on x86-64/ARM64/wasm32-wasip1, KNP-1 lint cleanliness (`fid-knp1-lint`), and a host-gated (`#[cfg(not(target_arch = "wasm32"))]`) single-owner workspace guard resolved via `fid_testkit::WORKSPACE_ROOT` scanning `fid-fit`, `fid-scan-poly`, `fid-scan-mesh`, `fid-geo-cad/src/tess/` and plain-`f64` paths of `exact.rs` for duplicate `two_prod`/`expansion_sum`/`ORIENT2D_ERRBOUND`/`CCW_ERRBOUND`/`INCIRCLE_ERRBOUND`/`incircle_filter` code.
> Constraints (KNP-1 & CONSTITUTION §8): zero FMA/`mul_add`, zero `powi`, zero `f64::min`/`max`, zero `HashMap`/`HashSet`, zero runtime SIMD dispatch, zero `unsafe`, zero I/O; deny `unwrap`/`expect`/`panic`/`todo`/`unimplemented`/`unreachable`. Verify `cargo test -p fid-num -p fid-fit -p fid-scan-poly -p fid-geo-cad`, `cargo clippy -- -D warnings`, `cargo fmt --check`, `fid-knp1-lint`, and `python3 tools/scope.py check`. Acceptance: AC-1..AC-4 of spec node `KRN.NUM.PRED.ADOPT`.

## Open questions

- None.

## Children

_Leaf: none._
