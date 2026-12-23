---
id: GDT.FORM.STRAIGHT.DERIVED
title: Straightness of a derived median line with optional MMC
level: 4
parent: GDT.FORM.STRAIGHT
kind: task
status: leaf
phase: P1a
size: M
owners: []
claimed_by:
satisfies: [REQ-GDT.FORM.STRAIGHT-002, REQ-GDT.FORM.STRAIGHT-003, REQ-GDT.FORM.STRAIGHT-004]
covers: [GOM.GDT.02]
depends_on: [GDT.LOC.DERIV.TYPES, GDT.ZONE.MATL, KRN.MZ, KRN.LSQ]
side_effect: R1
determinism: D3
cli: []
mcp: []
journal: []
updated: 2026-12-13
built_in: [fid-gps]
---

# GDT.FORM.STRAIGHT.DERIVED: Straightness of a derived median line with optional MMC

## Purpose

Given the derived median line of a cylindrical feature of size (produced by `derive()` with the reduction operator the chain names), reports straightness as the diameter of the smallest cylindrical zone containing it: the minimum-zone 3D line fit's zone diameter, or a least-squares-referenced value flagged as a conservative upper bound while minimum zone is unavailable. With MMC, stated and bonus tolerance come from the material-condition engine. How the median line is derived is not this leaf's concern; it consumes a `DerivedElement::MedianLine`.

## Scope

**In:** calling `derive()` for the median line; zone diameter = 2 × maximum distance of the median-line points to the associated 3D line, with the association named by the chain (minimum zone via `KRN.MZ`, or least squares via `KRN.LSQ`); the conservative fallback policy consistent with `GDT.FORM.FCORE`; MMC through `GDT.ZONE.MATL` (stated tolerance, bonus); payload `{value, reference_line, extreme_index, stated, bonus?, flags}`.
**Out:** median-line derivation (owned by `GDT.LOC.DERIV.MLINE`); bonus and actual size (owned by `GDT.ZONE.MATL` and `GDT.DIM.SIZEASME`); the command (owned by `GDT.FORM.STRAIGHT.CMD`).

## Requirements

- **REQ-GDT.FORM.STRAIGHT.DERIVED-001** The function shall obtain the median line through `derive()` with the chain's reduction operator and report the diameter of the smallest cylindrical zone containing it, computed as twice the maximum distance of its points to the associated 3D line and recomputed from the fit's active set.
- **REQ-GDT.FORM.STRAIGHT.DERIVED-002** While KRN reports minimum zone unavailable for 3D lines, the value shall be computed against the least-squares 3D line and carry `conservative_upper_bound`.
- **REQ-GDT.FORM.STRAIGHT.DERIVED-003** When the characteristic carries MMC, the function shall obtain stated and bonus tolerance from the material-condition engine and report them as separate fields.
- **REQ-GDT.FORM.STRAIGHT.DERIVED-004** If derivation fails, then the function shall pass `derivation_failed{reason}` through and produce no value.
- **REQ-GDT.FORM.STRAIGHT.DERIVED-005** For synthetic median lines with planted deviation, values shall match within 1e-12 m.

## Acceptance criteria

- **AC-1** Given fixture `fixtures/gdt/form/median_line_bowed.json` (20 points of a median line on a circular bow with planted zone diameter 0.010 mm, which a stub derivation returns) and a chain naming minimum zone, when evaluated, then value = 0.010 mm within 1e-12 m and the extreme index is the planted point.
- **AC-2** Given a KRN stub with MZ unavailable for 3D lines, then the value is the LS-referenced diameter (>= 0.010 mm) with `conservative_upper_bound`.
- **AC-3** Given an MMC characteristic of a pin 0.004 mm below its maximum material size, then the payload has stated 0.010 mm and bonus 0.004 mm as separate fields.
- **AC-4** (error path) Given a `derive()` stub failing with `too_few_sections`, then `derivation_failed{reason: too_few_sections}` and no value.

## Design

- **Registry command(s):** none (kernel function called by `GDT.FORM.STRAIGHT.CMD`).
- **Function:** `evaluate_derived_line(request, chain, registry, krn, tolerance)`.
- **Data structures:** `Tolerance { stated_m, material? }` with `Material { condition, kind, mmc_size_m, lmc_size_m, actual }`; `DerivedLinePayload { form, reduction, derivation_flags, median_line, stated_m, bonus? }`, where `form` is the form core's payload with element `Line3d` (its value is the diameter, its peak the extreme point) and `bonus` the material condition as given with the `BonusRecord` of `GDT.ZONE.MATL.BONUS`.
- **Algorithm:** check the chain's steps; bonus; `derive()`; `evaluate_form(Line3d, ...)` on the median line with `fit.line3.mz` or `fit.line3.ls` as the chain names. For `Line3d` the form core's value is the diameter of the fit's zone, or twice the largest distance from the least-squares line.
- **Errors:** those of `derive()` (`derivation_failed{reason}`, `UNSUPPORTED{alg}`, `no_reduction_in_chain`, `non_finite_input`), of the form core (`unsupported_step`, `association_unknown`, `too_few_points`, `fit_refused`) and of the bonus (`bad_material_input`, `actual_size_undefined`); `not_a_cylinder{kind}`; `not_a_median_line{kind}`. A median line of fewer than three points gives `too_few_points`, whatever `min_points` the chain has, because two points are always straight. A chain with two reductions gives `unsupported_step`, because the steps are checked before the derivation.
- **Determinism:** D3 (iterative fits and actual-size envelope fits). A minimum-zone diameter that is not proven to within 1 % of the least one carries `local_optimum_only`. One about the least-squares line, when the chain names it, can be larger than the least and has no flag for that. How close unflagged diameters were in tests is stated in `KRN.MZ.LIN.LINE3`. The proven lower bound itself is not in the payload.
- **Performance budget:** dominated by fits [unverified].
- **Crate:** `fid-gps` (module `form::straightness::derived`).

## Test fixtures

`make_median_line_fixture.py` writes the bow (CC0). Its docstring proves that no thinner cylinder holds it.

## Partial build (not marked built)

The evaluation is built. Open before this node counts as built:

- No derivation of a median line is registered: `GDT.LOC.DERIV.MLINE` is not built. Until it is, every chain that names one ends with `UNSUPPORTED{alg}`, and the tests use a stub that takes the mean of every four points.
- Nothing calls it yet: the command is `GDT.FORM.STRAIGHT.CMD`.
- `fit.line3.mz` refuses a median line whose length is less than twice the largest distance of its points from the line, that is, one about as wide as it is long.
- The steps carried out are the whole feature, all its points, the registered derivation, a free minimum-zone or least-squares line, and the zone's diameter, under the synthetic table's IDs, the IDs of our own fits, and `syn.eval.zone_diameter@0.1.0`, a placeholder of this leaf that the synthetic table does not have. A real table needs its IDs added to that list.

## Build prompt

> In crate `fid-gps` (kernel), module `form::straightness::derived`, implement `evaluate_derived_line(request, chain, registry, krn, tolerance)`. Call `loc::derive::derive()` with the chain's reduction operator to get a `MedianLine`; associate a 3D line with the KRN fit the chain names; value = 2 x max distance of median-line points to that line (index order, total-order max, recomputed from the active set); while KRN reports MZ unavailable for 3D lines use the least-squares line and set `conservative_upper_bound`. With MMC, call the material-condition engine and report stated and bonus tolerance separately. Pass derivation failures through. Tests per acceptance criteria with stubs. Constraints: CONSTITUTION §8, KNP-1 (no FMA, `fid-num` transcendentals, fixed-order reductions, no std `HashMap`/`HashSet`, NaN is an error).

## Open questions

- Runs end to end only once `GDT.LOC.DERIV.MLINE` (median-line definition, DMT content) exists; the tests use a stub until then.
- **Order of the steps (maintainer decision, 2026-12-13).** The reduction comes before the association. The association is the line fitted to the median line. Fits that the derivation needs, such as a circle in every section, are its own and belong in its parameters.
- **Who checks which parameter (maintainer decision, 2026-12-13).** The reduction step's parameters are for the registered derivation to check. `actual_size_def`, `actual_size` and `bonus_cap` are accepted only with a material condition, because only the bonus reads them, and each may be given once in the chain, because the bonus would otherwise take the last one it meets.
- **Flags (maintainer decision, 2026-12-13).** The result's flags are those of the fit, of the derivation and of the bonus together: a value is no better than what it rests on.
- `GDT.FORM.FCORE` REQ-003 and REQ-004 define the form value as max − min of the signed residuals. For `Line3d` the residuals are distances from a line, and the value is twice the largest one, which is the diameter that REQ-001 here asks for. The wording of the form core needs that case.

## Children

_Leaf: none._
