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
updated: 2026-12-01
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

`fid_num::pred::{orient2d, orient3d, incircle, insphere}` returning `Sign` (`Neg | Zero | Pos`) or `NumError::NonFinite`.

## Decomposition hints

Likely a single leaf (size M), or FILTER + EXACT + TESTS.

## Open questions

- **Resolved at the split (2026-12-01):** clean-room Rust inside `fid-num`, no vendored crate and no new dependency. `KRN.MZ.VOR` and `GEO.CAD.TOPO.TRIM` each already hold a clean-room implementation after the published method, so nothing has to be licensed, and a vendored crate would add an entry to the kernel allowlist for code the tree already has twice.
- `NumError::NonFinite` in Interfaces stands for the two variants `KRN.NUM.ERR` built, `NotANumber` and `Infinite`; the children name them.
- The requirement names four users. A fifth implementation exists in `fid-geo-cad` (`GEO.CAD.TOPO.TRIM`, used by `GEO.CAD.TESS.FACE`), written later; its comparisons of period-shifted values are more than binary64 sign tests. `KRN.NUM.PRED.CHECK` carries it as a reviewed exception, and `KRN.NUM.PRED.MIGR` records what those nodes could adopt.

## Children

The split separates what the predicates share from what each one adds, and building the module from making it the only one. The shared arithmetic comes first (ARITH), so that the two predicate families can be built side by side on it (ORIENT, INCIRC), each with its own filter bounds and reference fixture. REQ-003 has two parts with different homes: removing the existing copy from `fid-fit` (MIGR) and a repository check that keeps a new copy from appearing (CHECK). The decomposition hint's FILTER + EXACT + TESTS was not followed: a filter is a few lines whose error bound belongs with its determinant, and every leaf carries its own tests.

| ID | Title | Satisfies | Covers |
|---|---|---|---|
| KRN.NUM.PRED.ARITH | Error-free transformations and exact sign arithmetic | 001 002 | none |
| KRN.NUM.PRED.ORIENT | Orientation predicates orient2d and orient3d | 001 002 | none |
| KRN.NUM.PRED.INCIRC | In-circle and in-sphere predicates | 001 002 | none |
| KRN.NUM.PRED.MIGR | Migration of the Voronoi predicates to the shared module | 003 | none |
| KRN.NUM.PRED.CHECK | Single-implementation check for exact predicates | 003 | none |
