---
id: UNC.ORS.ALN.CONSTR
title: Constrained best-fit cases with known active constraints
level: 4
parent: UNC.ORS.ALN
kind: task
status: leaf
phase: P1a
size: S
owners: []
claimed_by:
satisfies: [REQ-UNC.ORS.ALN-001, REQ-UNC.ORS.ALN-002]
covers: []
depends_on: [UNC.ORS.TRACE, UNC.RDL.GEN]
side_effect: R1
determinism: D0
cli: []
mcp: []
journal: []
built_in: [fid-ors-gen]
updated: 2026-11-17
---

# UNC.ORS.ALN.CONSTR: Constrained best-fit cases with known active constraints

## Purpose

Generates ORS-ALN cases for best-fit with locked degrees of freedom and per-region weights (`align.run_bestfit@1` with the locks and weights of `ALN.BFIT.CONSTR`): the solution is constructed in the reduced parameter space, and residuals are made orthogonal to the reduced Jacobian's range, so the expected constrained optimum and the locked parameters' values are known exactly.

## Scope

**In:** generator `ors_aln::constr`; cases for each lock pattern (one translation, one rotation, translation plane, all rotations) and one weighted-region case; expected transform with locked components exactly equal to their lock values.
**Out:** unconstrained best-fit (owned by `UNC.ORS.ALN.BEST`).

## Requirements

- **REQ-UNC.ORS.ALN.CONSTR-001** The generator shall emit at least one case for each of the four lock patterns and one weighted case, each with an expected transform known by construction in the reduced space.
- **REQ-UNC.ORS.ALN.CONSTR-002** Every case shall state the expected transform with tolerances 1e-8 m and 1e-8 rad, and the locked components shall be expected exactly (tolerance 0).
- **REQ-UNC.ORS.ALN.CONSTR-003** The generator shall be byte-reproducible per seed and its suite shall pass `rdl.check_suite@1`.

## Acceptance criteria

- **AC-1** Given seed `0x414C4E33`, then two runs are identical and the suite check passes.
- **AC-2** Given each case, then the reduced-space gradient at the expected transform is below 1e-20 at 50 digits, and the unconstrained gradient is not (the constraint is active).
- **AC-3** Given the suite, then all five patterns are present.
- **AC-H1** Hypothesis: `ors_aln::constr` achieves agreement between each expected transform and the independent oracle (`fiducial-oracles`, Python and mpmath route) of at most 1e-10 m and 1e-10 rad [unverified], with locked components equal exactly, on suite `ors-aln` at generator version 1.0.0 with seed `0x414C4E33`, measured by `UNC.RDL.GEN.XCHECK` records; falsified if any case exceeds a bound or any locked component differs.
- **AC-H2** Hypothesis: the constrained cases achieve discrimination of at least 95 % [unverified] of seeded faults on the same suite, where the faults are one mutant per fault class (lock ignored, lock applied by projecting the unconstrained optimum afterwards, weights applied without square root, weights ignored, lock on the wrong axis), measured by mutation runs through `UNC.ORS.RUN`; falsified if fewer than 95 % of mutants fail at least one case.

## Design

- **Registry command(s):** none; generator `ors-gen aln-constr`.
- **Algorithm:** null-space construction on the reduced Jacobian; weights applied as square-root factors before projection.
- **Determinism:** D0.
- **Performance budget:** generation under 10 s.
- **Crate:** `fid-ors-gen` (layer app, not shipped), as for `UNC.ORS.ALN.EXACT`. The second solver is `tools/rdl/constr_oracle.py`.

### Pinned at build

- **Cases:** `all_rotations` (rx, ry, rz), `one_rotation` (rz), `one_translation` (tz), `translation_plane` (tx, ty) and `weighted_regions` (weights 4, 1, 0.3 and 0, no lock). Each has three planes and a cylinder, 140 points. The aim of the data sets is `align.run_bestfit.constrained`.
- **Input `ors-constrained-bestfit-input/v1`** (`fixtures/ors/aln/FORMATS.md`): a schema of its own, so that a reader of `ors-bestfit-input/v1` does not pass over the locks. The lock frame is turned against the nominal axes.
- **The locks** are those of `ALN.BFIT.CONSTR`: the motion from the start, seen in the lock frame, as a shift and the turns `Rz Ry Rx`.
- **Expected:** the transform, the six parameters `d_tx` to `d_rz`, and the weighted `rms`. A locked parameter is 0 with the tolerance 0. Of the transform itself no component is locked, because the lock frame is turned.
- **The constraint is active:** the measured points are placed as if the part had moved by 0.2 mm or 0.2 mrad along the locked parameters.
- **Suite:** `ors-aln@0.3.0` has the cases of 0.2.0 unchanged and these five.

## Test fixtures

`fixtures/ors/aln/constr/` (generated, CC-BY-4.0): the suite, the results of the second solver and the faults.

## Build prompt

> In crate `fid-ors-gen`, add generator `ors_aln::constr` (`ors-gen aln-constr`), seeded: cases for lock patterns (one translation, one rotation, translation plane, all rotations) and one weighted-region case for aim `align.run_bestfit@1`, constructed by the null-space method on the reduced (and weighted) Jacobian; check that the unconstrained gradient is non-zero (constraint active). Expected transform tolerances 1e-8 m and 1e-8 rad, locked components exact. `citations: none`, `basis: closed_form_math`. Byte-reproducible; passes `rdl.check_suite@1`. Tests AC-1..AC-3.

## Open questions

- **AC-H1 holds** (2026-12-22, generator 1.0.0, seed `0x414C4E33`): the largest difference from the second solver over the five cases is below 2e-55 m or rad, and the locked parameters are 0 in both. It is a script in this repository without mpmath, because `fiducial-oracles` does not exist. In the rotation matrix every lock is a linear equation, which it adds with a multiplier; the generator leaves the locked parameters out.
- **AC-H2 holds** (2026-12-22): the cases find 6 of 6 mutants, one per fault class of the hypothesis and one with locks along the nominal axes, with the comparison of `UNC.ORS.RUN`. The answers of the mutants were worked out before (`fixtures/ors/aln/make_constr_mutants.py`). "Wrong axis" is not tried where all turns are locked.
- **AC-2:** its second half applies to the four cases with locks; the weighted case has none.
- **Not covered:** weights and locks in one case, weights per point, and overlapping regions.
- **No solver of the product was run on these cases** (see `UNC.ORS.RUN`).

## Children

_Leaf: none._
