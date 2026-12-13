---
id: GDT.DIM.SCALAR
title: Scalar property and min/max checks
level: 3
parent: GDT.DIM
kind: feature
status: leaf
phase: P1a
size: M
owners: []
claimed_by:
satisfies: [REQ-GDT.DIM-001, REQ-GDT.DIM-002, REQ-GDT.DIM-007]
covers: [GOM.DIM.06, GOM.DIM.08]
depends_on: [GDT.CHAR.SPEC, GDT.CHAR.RECORD, GDT.RES.RESOLVE, KRN.LSQ]
side_effect: W2
determinism: D0
cli: [fid check eval-scalar, fid check eval-minmax]
mcp: [check_eval_scalar, check_eval_minmax]
journal: [check.eval_scalar@1, check.eval_minmax@1]
updated: 2026-12-12
---

# GDT.DIM.SCALAR: Scalar property and min/max checks

## Purpose

Checks a single numeric property of an element (for example a fitted feature's length, cone half-angle or slot width) against its tolerance, and checks the minimum, maximum or range over a set of values or deviations. These are generic checks that let users tolerance anything the model exposes as a number.

## Scope

**In:** a typed, closed **property registry** listing each element property, its quantity kind (length, angle, dimensionless) and source; scalar check on one property; min, max and range over a set of values (properties of several elements, or a deviation set from `GDT.DIM.PTDEV` or SCAN); ResultRecord.
**Out:** diameters and radii (owned by `GDT.DIM.RADIAL`, which fits them from points); section-derived values (owned by `GDT.DIM.SECT`); computing deviations (owned by `GDT.DIM.PTDEV` and `SCAN`); fitting (owned by `KRN`).

## Requirements

- **REQ-GDT.DIM.SCALAR-001** The scalar check shall accept only properties listed in the property registry and shall fail with `unknown_property` otherwise.
- **REQ-GDT.DIM.SCALAR-002** Both checks shall require the unit the characteristic's tolerance is written in, shall refuse a unit of another quantity kind than the value (`quantity_kind_mismatch`), and shall report the value in SI and, through one journaled conversion, in that unit.
- **REQ-GDT.DIM.SCALAR-003** The min/max check shall report min, max and range over the set and the index of the element or point that attains each, choosing the lowest index on ties; zeros of either sign are equal.
- **REQ-GDT.DIM.SCALAR-004** If the value set is empty, or a value is NaN or infinite, then the command shall fail with `empty_value_set`, `nan_value` or `non_finite` and emit no ResultRecord.
- **REQ-GDT.DIM.SCALAR-005** Values on the analytic fixtures shall match within 1e-12 of the value's SI unit [unverified].
- **REQ-GDT.DIM.SCALAR-006** An element with an impossible value (not finite, a size that is not positive, a cone half-angle outside (0, pi/2), a slot wider than its overall length) shall be refused with `invalid_element`, `nan_value` or `non_finite`.
- **REQ-GDT.DIM.SCALAR-007** Each element and value set shall name the digest of the evaluation it came from, and each value set whether it was evaluated from points or features; the result, the journal event and the ResultRecord shall hold both, and the input digest shall cover them.
- **REQ-GDT.DIM.SCALAR-008** If the resolved chain does not end in the evaluation the check runs, gives that step parameters, or holds another evaluation, then the check shall fail with `unsupported_step` and journal nothing. The steps before it describe how the element or the values were made; the check does not run them and takes them from the source.

## Acceptance criteria

- **AC-1** Given fixture `fixtures/gdt/dim/scalar_props.json` (a cylinder of length 40 mm, a cone of half-angle 15 degrees), when `fid check eval-scalar --property cylinder.length --unit mm --json` and `--property cone.half_angle --unit deg` run, then values match within 1e-12 m and 1e-12 rad.
- **AC-2** (error path) Given `--property cylinder.colour`, then the command fails with `unknown_property` and journals nothing.
- **AC-3** (error path) Given a length tolerance on `cone.half_angle`, then it fails with `quantity_kind_mismatch`.
- **AC-4** Given fixture `minmax_set.json` (1 000 seeded deviations with two equal minima and two equal maxima), when `fid check eval-minmax --json` runs, then min, max and range match the fixture and each index is the lower of the two.
- **AC-5** (error path) Given an empty set, then `empty_value_set`.
- **AC-6** (replay) Exact replay of AC-1 and AC-4 gives `IDENTICAL`.
- **AC-7** Given every registered property in every unit of its quantity kind (`scalar_props.json`), then the value in that unit matches within 4 units in the last place.
- **AC-8** Given value sets that differ only in basis or source, then their digests differ and the result names the basis and source used.
- **AC-9** (error path) Given a chain whose last step is another evaluation, has parameters, or is missing, or that has a second evaluation, then `unsupported_step`.

## Design

- **Registry command(s):** `check.eval_scalar@1` and `check.eval_minmax@1`; W2, dry-run R1. Params: `char`, `element` and `property` (scalar), or `values: ValueSetRef` and `statistic: min | max | range` (min/max), and `authored_unit: m | mm | um | in | rad | deg | 1`, all required. Result: the element and property, or the value set and statistic; the SI value, the authored unit and the value in it; `attained_at`; basis, input digest and source digest.
- **Data structures:** `PropertyRegistry`: a static sorted table `(element_kind, property) -> (quantity_kind, accessor)`; adding a property is a reviewed code change. Registered: `cone.apex_angle`, `cone.half_angle`, `cone.length`, `cylinder.length`, `line.length`, `slot.length`, `slot.width`. Cone and cylinder length is the distance between the end planes along the axis; line length is the distance between its end points; slot length is overall, including rounded ends; slot width is between the parallel sides. The apex angle is derived from the half-angle, so the two cannot disagree.
- **Algorithm:** gate → resolve → registry lookup → read value, or one fixed-order pass with total-order min/max over the set → builder.
- **Errors:** `unknown_property`, `unknown_unit`, `quantity_kind_mismatch`, `invalid_element`, `empty_value_set`, `nan_value`, `non_finite`, `element_missing`, `value_set_missing`, `unsupported_step`, pass-through gate and resolver errors.
- **Determinism:** D0.
- **Performance budget:** min/max over 10 M values < 50 ms [unverified].
- **Crate:** `fid-gps` (registry and values), `fid-gdt` (commands, record, event, replay).

## Test fixtures

Synthetic features and a seeded value set written by `fixtures/gdt/dim/make_scalar.py` (expected values at 50 digits); CC0.

## Partial build (PR #772, not marked built)

The registry, both checks, the result record, event and exact replay are built. Open before this node counts as built:

- **Values are supplied by the caller.** There is no feature model, so nothing here measures a length or an angle. The caller names the source evaluation's digest, and the check records it without verifying it.
- The commands are not in the engine's registry list, so the CLI and MCP do not offer them.
- The unit is a parameter, because characteristics do not yet carry their tolerance unit. Nothing compares the value with a tolerance.
- `plane.area` has no entry, because there is no area quantity kind. Point coordinates have none either: REQ-GDT.DIM-003 requires a named frame, which an element cannot name yet.
- The published reference cases of REQ-GDT.DIM-007 and the performance budget are not tested.
- The DMT rows are synthetic, for tests only.

## Build prompt

> In crate `fid-gps` (kernel), implement a static property registry `(element_kind, property) -> (quantity_kind, accessor)` and the commands `check.eval_scalar@1` and `check.eval_minmax@1` (W2, dry-run R1; CLI `fid check eval-scalar`, `fid check eval-minmax`; MCP `check_eval_scalar`, `check_eval_minmax`; one journal event each). Gate on the governing spec and resolve the chain first. Scalar: reject unknown properties (`unknown_property`) and quantity-kind mismatches (`quantity_kind_mismatch`). Min/max: one fixed-order pass with total-order min/max, report the attaining index (lowest on ties), fail on empty sets (`empty_value_set`) and NaN (`nan_value`). Build the ResultRecord with `fid-gdt`'s builder. Tests: acceptance criteria above. Constraints: CONSTITUTION §8 (no `unwrap`/`expect`/`panic`/`unsafe`; all input hostile) and KNP-1 (no FMA, transcendentals only through `fid-num`, fixed-order reductions, no std `HashMap`/`HashSet`, total-order min/max, NaN is an error).

## Open questions

- None.

## Children

_Leaf: none._
