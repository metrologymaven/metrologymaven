---
id: KRN.NUM.PRED.MIGR
title: Migration of the Voronoi predicates to the shared module
level: 4
parent: KRN.NUM.PRED
kind: task
status: leaf
phase: P0
size: S
owners: []
claimed_by:
satisfies: [REQ-KRN.NUM.PRED-003]
covers: []
depends_on: [KRN.NUM.PRED.ORIENT, KRN.NUM.PRED.INCIRC]
uses_artifacts: [KRN.MZ.VOR]
side_effect: R1
determinism: D0
cli: []
mcp: []
journal: []
updated: 2026-12-01
---

# KRN.NUM.PRED.MIGR: Migration of the Voronoi predicates to the shared module

## Purpose

`KRN.MZ.VOR` was built before the shared module existed and carries its own exact `orient2d` and `incircle` with their expansion arithmetic in `fid-fit`; `SCAN.POLY.SURF.FAN` calls that copy. This leaf removes the copy: the Voronoi code calls `fid_num::pred`, and what `fid-fit` still exports under the old names is a thin call into it. Because both implementations are exact, no value of record changes.

## Scope

**In:** replacing the predicate implementation of `fid-fit` module `vor` by calls to `fid_num::pred`; deleting its expansion arithmetic; keeping the exported `fid_fit::vor::{orient2d, incircle}` as wrappers with their present signatures; showing that every pinned result of `KRN.MZ.VOR` and of its callers is unchanged.
**Out:** the predicates themselves (`KRN.NUM.PRED.ORIENT`, `KRN.NUM.PRED.INCIRC`); the check that no second implementation remains or returns (`KRN.NUM.PRED.CHECK`); changing `SCAN.POLY.SURF.FAN` to import `fid_num::pred` directly (that node's own change; the wrappers keep it working); the exact comparisons of `GEO.CAD.TOPO.TRIM` on period-shifted values, which are not plain binary64 predicates.

## Requirements

- **REQ-KRN.NUM.PRED.MIGR-001** The `vor` module of `fid-fit` shall obtain every orientation and in-circle sign from `fid_num::pred`.
- **REQ-KRN.NUM.PRED.MIGR-002** The `vor` module of `fid-fit` shall contain no error-free transformation, expansion or filter of its own.
- **REQ-KRN.NUM.PRED.MIGR-003** The functions `fid_fit::vor::orient2d` and `fid_fit::vor::incircle` shall keep their signatures and return, for every finite input, the same value as before the migration.
- **REQ-KRN.NUM.PRED.MIGR-004** When the test suites of `KRN.MZ.VOR` and `SCAN.POLY.SURF.FAN` run after the migration, every pinned digest and expected value shall be unchanged.
- **REQ-KRN.NUM.PRED.MIGR-005** If a wrapper receives a non-finite coordinate, then it shall return what the function returned for that input before the migration.
- **REQ-KRN.NUM.PRED.MIGR-006** The module documentation shall state the value the wrappers return for a non-finite coordinate.

## Acceptance criteria

- **AC-1** Given the unchanged test files `crates/fid-fit/tests/vor.rs` and the tests of `fid-scan-poly`, when they run after the migration, then all pass without any edit to an expected value or digest.
- **AC-2** Given fixtures `fixtures/num/pred/orient-v1` and `fixtures/num/pred/incirc-v1`, when the wrappers run on every 2D case, then their results equal the fixture signs as `-1`, `0`, `1`.
- **AC-3** Given the source of `crates/fid-fit/src/vor/`, then it contains no splitter constant, no `two_sum`, `two_prod` or expansion function, and its only predicate code is the two wrappers.
- **AC-4** (error path) Given a NaN coordinate, when a wrapper runs, then it returns the documented value and does not panic.

## Design

- **Registry command(s):** none.
- **Data structures:** none new. The wrappers map `Sign` to the `i8` they return today.
- **Algorithm:** replace the body of `orient2d` and `incircle` in `fid_fit::vor::pred` by calls to `fid_num::pred::{orient2d, incircle}`; remove `orient2d_exact`, `incircle_exact` and the arithmetic helpers, or keep the `_exact` names as the same wrappers if a test of `KRN.MZ.VOR` calls them. Record the behaviour on non-finite input found in the existing code before removing it, and reproduce it.
- **Errors:** none new.
- **Determinism:** D0. Both the old and the new implementation return the exact sign, so results are bit-identical.
- **Performance budget:** no slower than before on the `KRN.MZ.VOR` fixtures by more than 10 % [unverified until measured].
- **Crate:** `fid-fit` (module `vor`).

## Test fixtures

The existing fixtures of `KRN.MZ.VOR` and `SCAN.POLY.SURF.FAN`, unchanged, and the two predicate fixtures of the sibling leaves. No new fixture.

## Build prompt

> In crate `fid-fit`, module `vor`, replace the bodies of the exact predicates in `vor/pred.rs` by calls to `fid_num::pred::{orient2d, incircle}` and delete the module's own error-free transformations, expansions and filters. Keep `fid_fit::vor::{orient2d, incircle}` (and any `_exact` name a test uses) with their present signatures as thin wrappers returning `-1`, `0`, `1`; first note what the old code returned for non-finite input and return the same, documented. Do not edit any expected value: `crates/fid-fit/tests/vor.rs` and the `fid-scan-poly` tests must pass unchanged. Add a test that runs the wrappers over the 2D cases of `fixtures/num/pred/orient-v1` and `fixtures/num/pred/incirc-v1`. Acceptance: AC-1..AC-4 of spec node KRN.NUM.PRED.MIGR. KNP-1 applies.

## Open questions

- `KRN.MZ.VOR` is named under `uses_artifacts`, not `depends_on`: this leaf changes that node's module and is accepted against its unchanged test suite and fixtures, but a code edge from a child of `KRN.NUM` to `KRN.MZ.VOR` would close a cycle (`KRN.MZ.VOR` reaches `KRN.NUM` through `KRN.LSQ.TRAIT`). The code edge that exists runs the other way: `fid-fit` calls `fid-num`.
- `SCAN.POLY.SURF.FAN` imports the predicates from `fid-fit`. With the wrappers it uses the shared implementation; importing `fid_num::pred` directly, and then removing the wrappers, is a change for that node.
- `GEO.CAD.TOPO.TRIM` and `GEO.CAD.TESS.FACE` (crate `fid-geo-cad`, module `topo::trim::exact`) hold a third exact implementation, written after the parent's requirement named its four users. Its plain binary64 `orient` and `incircle` could call `fid_num::pred`; its comparisons of period-shifted values cannot. `KRN.NUM.PRED.CHECK` lists it as a reviewed exception until those nodes decide.

## Children

_Leaf: none._
