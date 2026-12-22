---
id: UNC.ORS.ALN.EXACT
title: Exact-solution cases for 3-2-1, RPS and point-pair alignments
level: 4
parent: UNC.ORS.ALN
kind: task
status: leaf
phase: P1a
size: M
owners: []
claimed_by:
satisfies: [REQ-UNC.ORS.ALN-001, REQ-UNC.ORS.ALN-002, REQ-UNC.ORS.ALN-003]
covers: []
depends_on: [UNC.ORS.TRACE, UNC.RDL.GEN]
side_effect: R1
determinism: D0
cli: []
mcp: []
journal: []
built_in: [fid-ors-gen]
updated: 2026-12-22
---

# UNC.ORS.ALN.EXACT: Exact-solution cases for 3-2-1, RPS and point-pair alignments

## Purpose

Generates the ORS-ALN cases whose alignment has an exact solution: classic 3-2-1 (`align.run_321@1`), iterative 3-2-1 (`align.run_321_iterative@1`), RPS with direction locks (`align.run_rps@1`), sheet-metal vector RPS (`align.run_rps_vector@1`) and rigid point-pair (`align.run_point_pairs@1`). Each case starts from a chosen true transform, applies its inverse to nominal points to make measured points, and states the true transform as the expected result.

## Scope

**In:** a seeded generator `aln_exact` that writes `ors-case/v1` records into suite `ors-aln`; per method at least 3 cases (generic pose, near-identity pose, large rotation of 170°), and for the four methods with locked directions one more whose points are off in the free directions; tags `xfm_reference` on point-pair and 3-2-1 cases; expected transform as translation (m) plus rotation vector (rad) with tolerances 1e-9 m and 1e-9 rad.
**Out:** best-fit and constrained cases (owned by `UNC.ORS.ALN.BEST`, `UNC.ORS.ALN.CONSTR`); running (owned by `UNC.ORS.RUN`); case format (owned by `UNC.ORS.TRACE`).

## Requirements

- **REQ-UNC.ORS.ALN.EXACT-001** For each of the five aims in Purpose, the generator shall emit at least 3 cases whose expected transform equals the transform used in construction.
- **REQ-UNC.ORS.ALN.EXACT-002** Every case shall state the expected transform as translation in m and rotation vector in rad with tolerances 1e-9 m and 1e-9 rad, `dialect: none`, `citations: none` and `basis: closed_form_math`.
- **REQ-UNC.ORS.ALN.EXACT-003** Every 3-2-1 and point-pair case shall carry the tag `xfm_reference`.
- **REQ-UNC.ORS.ALN.EXACT-004** Given the same generator version and seed, the generator shall produce byte-identical case files, and every generated suite shall pass `rdl.check_suite@1` with zero findings.

## Acceptance criteria

- **AC-1** Given seed `0x414C4E31`, when the generator runs twice, then the case files are byte-identical and the checker of `rdl.check_suite@1` reports zero findings.
- **AC-2** Given the generated suite, then it contains ≥ 3 cases per aim and every 3-2-1 and point-pair case is tagged `xfm_reference`.
- **AC-3** Given each case, when its measured points are transformed by the expected transform with the 50-digit reference script, then they coincide with the nominal points within 1e-12 m; in a case tagged `unlocked_offset`, along the directions in which each point is held.
- **AC-H1** Hypothesis: `ors_aln::exact` achieves agreement between each expected transform and the independent oracle (`fiducial-oracles`, Python and mpmath route) of at most 1e-12 m and 1e-12 rad on suite `ors-aln` generated at generator version 1.0.0 with seed `0x414C4E31`, measured by the `UNC.RDL.GEN.XCHECK` record of every case; falsified if any case exceeds either bound or has cross-check `pending`.
- **AC-H2** Hypothesis: the exact cases achieve discrimination of at least 95 % [unverified] of seeded faults on the same suite, where the faults are one mutant of the 50-digit reference script per aim and fault class (rotation-vector sign flip, transposed rotation matrix, wrong 3-2-1 datum order, swapped point-pair correspondence, degree and radian mix-up, ignored RPS direction lock), measured by running the suite through `UNC.ORS.RUN` against each mutant; falsified if fewer than 95 % of (aim, fault) mutants fail at least one case.

## Design

- **Registry command(s):** none. Three steps, as in `UNC.RDL.GEN.MAKE`: `ors-gen aln-exact draft --out <dir>`, `tools/rdl/align_oracle.py <dir> --out <file>`, `ors-gen aln-exact suite --oracle <file> --out <dir>`.
- **Algorithm:** draw transform from seed; for 3-2-1 build plane, line and point features with exact contact points; for RPS build points with declared lock directions; for point pairs use ≥ 4 non-coplanar pairs; round coordinates to 16 significant digits and recompute the expected transform for the rounded data at 50 digits through `UNC.RDL.GEN`.
- **Input `ors-align-input/v1`:** `{command, points, schema, transform, unit}`, with `primary_axis` and `secondary_axis` for the 3-2-1 frame and `start` for the iterative commands. A point has `label`, `measured`, `nominal`, `held` (the unit directions in which it is held) and, for 3-2-1, `group`. All numbers are decimals of 16 digits. `transform` is `measured_to_nominal`.
- **What a 3-2-1 frame is:** the plane through the three primary points becomes Z = 0, its normal by the order of the points along +Z. The line through the secondary points becomes Y = 0, its direction seen along Z along +X. The tertiary point gets X = 0.
- **Start:** points that are held in one direction only can fit in more than one pose. So the iterative commands get a start: the chosen transform, turned by up to 5 degrees about the origin of the nominal frame and shifted by up to 5 mm. The points are then up to about 45 mm from their place, and the translation differs by as much. The expected transform is the solution next to it.
- **`unlocked_offset`:** the measured points are up to 1 mm off in the free directions. A solver that ignores locks passes every other case, because all their points coincide.
- **Independent solver:** `align_oracle.py`, decimal numbers of 130 digits, standard library only. It builds the 3-2-1 frame with cross products, takes point pairs from the eigenvector of a 4 by 4 matrix, and solves held points by Newton steps on the matrix from the start in the input. The generator uses Gauss-Newton steps from the chosen transform for all. The suite needs an agreement to 1e-50.
- **Expected value and its uncertainty:** the solution for the rounded points, in 256-bit numbers. The uncertainty is its distance from the chosen transform plus the rounding to binary64.
- **Errors:** generator failures abort the build; no partial suite is written.
- **Determinism:** D0.
- **Performance budget:** generation under 10 s.
- **Crate:** `fid-ors-gen` (layer app, not shipped). Not `fid-ors`, which is in the layer services and cannot use the 256-bit arithmetic of `fid-rdl-gen` (app). No solver of the product is linked.

## Test fixtures

`fixtures/ors/aln/exact/`: the generated suite and the results of the independent solver (project-authored, CC-BY-4.0); no standards text.

## Build prompt

> In crate `fid-ors-gen`, add generator `ors_aln::exact` (binary `ors-gen aln-exact`), seeded, writing `ors-case/v1` records into suite `ors-aln`. For aims `align.run_321@1`, `align.run_321_iterative@1`, `align.run_rps@1`, `align.run_rps_vector@1`, `align.run_point_pairs@1`, emit ≥ 3 cases each (generic, near-identity, 170° rotation): choose a true transform, build nominal features or points, apply the inverse to get measured inputs, round to 16 significant digits, recompute the expected transform at 50 digits via the `fid-rdl` generator utilities. Expected: translation (m) and rotation vector (rad), tolerances 1e-9 m and 1e-9 rad; `dialect: none`, `citations: none`, `basis: closed_form_math`; tag `xfm_reference` on 3-2-1 and point-pair cases. Byte-identical output per seed; suite must pass `rdl.check_suite@1`. Tests AC-1..AC-3. Link no product crate (Tooling layer). No panic or `unwrap`.

## Open questions

- **AC-H1 holds** (2026-12-22, generator 1.0.0, seed `0x414C4E31`): the largest difference from the independent solver over the 19 cases is 5e-55 m or rad. It is a script in this repository without mpmath, because `fiducial-oracles` does not exist.
- **AC-H2 holds** (2026-12-22): with the comparison and verdicts of `UNC.ORS.RUN`, the cases find 24 of 24 mutants. The answers of the mutants were worked out before and given to the runner, not to a command (`crates/fid-ors-gen/tests/run_exact.rs`, answers from `fixtures/ors/aln/make_mutants.py`). Five mutants are found by one of their four cases only. "Ignored lock" is a solver that takes every point as held in all directions; only the `unlocked_offset` cases find it.
- **The solvers of the product** (`fid-align-solve`) were tried once by hand on 18 of the 19 cases, all but `run_321.unlocked_offset`, and agree to 2e-15. That is no test, and says nothing about the commands around them.
- **For `UNC.ORS.RUN`:** the command is in the input, because the aim of a data set (`align.run_321.exact`) has no version. The review status of every case is `draft`.
- These cases alone are `ors-aln@0.1.0`. `BEST` adds its own to them in 0.2.0. `fid` has no suite installed, so `fid rdl check-suite` finds none; the test calls the checker. No case cites a decision-table row, so its digest is that of a table without rows.

## Children

_Leaf: none._
