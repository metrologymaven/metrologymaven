---
id: KRN.NUM.PRED
title: Exact geometric predicates
level: 3
parent: KRN.NUM
kind: module
status: split
phase: P0
size: L
owners: []
claimed_by:
satisfies: [REQ-KRN.NUM-013]
covers: []
depends_on: [KRN.NUM.ERR, KRN.NUM.FN]
uses_artifacts: []
cli: []
mcp: []
journal: []
updated: 2026-12-15
---

# KRN.NUM.PRED: Exact geometric predicates

## Purpose

One shared, deterministic implementation of exact-sign geometric predicates for the kernel and every L0 geometry user: 2D/3D orientation, and in-circle/in-sphere. Each uses a fast f64 filter with an exact (expansion-arithmetic) fallback, no fused multiply-add, and KNP-1 throughout. Added by D-035 because SCAN.MESHOP.CUT, SCAN.MESHOP.REPAIR.DETECT, SCAN.POLY.SURF.FAN and KRN.MZ.VOR all needed it and none owned it.

## Scope

**In:**
- orient2d, orient3d, incircle, insphere on f64 coordinates
- Filter + exact fallback with a documented error-bound derivation
- Determinism and cross-target bit-identity tests
- Migration of the existing predicate code inside KRN.MZ.VOR into this module

**Out:**
- Mesh algorithms that use the predicates (SCAN, GEO)
- Robust intersection construction beyond sign tests (users decide)

## Requirements

- **REQ-KRN.NUM.PRED-001** Each predicate shall return the exact sign of its determinant for every finite f64 input, and shall return a typed error for non-finite input.
- **REQ-KRN.NUM.PRED-002** The predicates shall compile and run without fused multiply-add on every Tier 1 target and the WASM reference artifact, with bit-identical results.
- **REQ-KRN.NUM.PRED-003** KRN.MZ.VOR, SCAN.MESHOP.CUT, SCAN.MESHOP.REPAIR.DETECT and SCAN.POLY.SURF.FAN shall use this module and no other predicate implementation.

## Interfaces

`fid_num::pred::{Sign, orient2d, orient2d_value, orient3d, plane_side, incircle, insphere}` returning `Result<Sign, NumError>` (with `Sign::{Neg, Zero, Pos}`) or `Result<f64, NumError>` for `orient2d_value`, using live `fid_num::NumError::NotANumber { op, index }` and `fid_num::NumError::Infinite { op, index }` from `KRN.NUM.ERR`.

## Decomposition hints

Likely a single leaf (size M), or FILTER + EXACT + TESTS.

## Open questions

- Resolved at split (D-040, D-052): implement in clean-room pure Rust inside `fid-num` from published Shewchuk (1997), Knuth (1969) and Dekker (1971) mathematics plus an exact dyadic sign-magnitude big-integer final tier. This adds zero third-party dependencies and requires no vendoring exception, matching the empty `kernel-allowlist.toml` and `ECO.RULES.SPDX`. Also aligned error types with live `KRN.NUM.ERR`: `fid_num::NumError` distinguishes `NotANumber { op, index }` and `Infinite { op, index }` rather than a combined non-finite variant.

## Children

| ID | Title | Satisfies | Covers |
|---|---|---|---|
| `KRN.NUM.PRED.EXPAN` | Error-free transforms, floating-point expansions and exact integer fallback | REQ-KRN.NUM.PRED-001, REQ-KRN.NUM.PRED-002 | — |
| `KRN.NUM.PRED.ORIENT` | Adaptive exact 2D/3D orientation and plane-side predicates | REQ-KRN.NUM.PRED-001, REQ-KRN.NUM.PRED-002 | — |
| `KRN.NUM.PRED.SPHERE` | Adaptive exact in-circle and in-sphere predicates | REQ-KRN.NUM.PRED-001, REQ-KRN.NUM.PRED-002 | — |
| `KRN.NUM.PRED.ADOPT` | Cross-target predicate self-test, caller migration and single-owner guard | REQ-KRN.NUM.PRED-002, REQ-KRN.NUM.PRED-003 | — |
