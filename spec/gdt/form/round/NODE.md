---
id: GDT.FORM.ROUND
title: Roundness (circularity) with cross-section extraction
level: 3
parent: GDT.FORM
kind: feature
status: leaf
phase: P1a
size: M
owners: []
claimed_by:
satisfies: [REQ-GDT.FORM-001, REQ-GDT.FORM-005]
covers: [GOM.GDT.03, PW.GDT.02]
depends_on: [GDT.FORM.FCORE, GDT.CHAR.SPEC, KRN.LSQ]
side_effect: W2
determinism: D0
cli: [fid check eval-roundness]
mcp: [check_eval_roundness]
journal: [check.eval_roundness@1]
updated: 2026-12-12
built_in: [fid-gps, fid-gdt]
---

# GDT.FORM.ROUND: Roundness (circularity) with cross-section extraction

## Purpose

Evaluates roundness of circular cross-sections: per section, the radial width of the narrowest pair of concentric circles containing the section's points (minimum zone) or the least-squares-referenced radial range. Points come either as explicit 2D sections (typical for tactile scanning) or as a 3D set from which sections are cut perpendicular to a reference axis at the positions and band width the chain names.

## Scope

**In:** `check.eval_roundness@1`; explicit sections; section extraction from 3D points (reference axis from the KRN least-squares cylinder fit named by the chain, section positions, band half-width, projection onto the section plane); per-section form via `GDT.FORM.FCORE` with element `Circle2d`; reporting the worst section and all section values.
**Out:** sections of a cone (its radius changes across the band, which would be reported as roundness); form policy (owned by `GDT.FORM.FCORE`); cylindricity (owned by `GDT.FORM.CYL`); filters (owned by `KRN`).

## Requirements

- **REQ-GDT.FORM.ROUND-001** For each section, the command shall compute roundness through the form core with element `Circle2d` and report section value, reference circle and peak and valley indices.
- **REQ-GDT.FORM.ROUND-002** The characteristic value shall be the maximum section value, and the result shall list every section's position and value.
- **REQ-GDT.FORM.ROUND-003** When sections are extracted from a 3D set, the command shall select points within the chain's band half-width of each section plane, project them onto it along the axis, and record axis, positions and band width. The plane is perpendicular to the fitted axis, through the point where the axis has the section's position as its coordinate along the direction the chain names.
- **REQ-GDT.FORM.ROUND-004** If a section holds fewer points than the row minimum, then the command shall fail with `too_few_points` naming the section.
- **REQ-GDT.FORM.ROUND-006** If the chain names a step, a step parameter, a version or an order of steps that the command does not carry out, then it shall fail with `unsupported_step` and journal nothing. That includes a chain that cuts sections when the sections are given. Given a 3D set and a chain without the cut it carries out, it shall fail with `section_spec_missing` instead. What is left to the record is the same as for flatness (`REQ-GDT.FORM.FLAT-004`).
- **REQ-GDT.FORM.ROUND-007** The measurand of the ResultRecord shall name the point set or the number of sections, the association used and every flag of any section, because the record has no other field for them.
- **REQ-GDT.FORM.ROUND-005** Minimum-zone roundness shall match the synthetic fixtures within 1e-12 m and, when run, the TraCIM Chebyshev 2D circle test within its stated MPE [unverified].

## Acceptance criteria

- **AC-1** Given fixture `fixtures/gdt/form/round_known_mz.json` (three explicit sections with planted lobing giving 0.004, 0.006 and 0.005 mm), when `fid check eval-roundness --json` runs, then the value is 0.006 mm within 1e-12 m and all three section values are listed.
- **AC-2** Given fixture `round_from_cylinder_cloud.json` (seeded 3D points on a cylinder with known per-height lobing) and a chain naming sections at z = 5, 10, 15 mm with band half-width 0.1 mm, then section values match the planted values within 1e-9 m and the result and the journal event list axis, positions and band. The ResultRecord has no field for them.
- **AC-3** (error path) Given a section with 2 points, then `section 1: too_few_points{required=4, given=2}` (code `too_few_points`, sections counted from 0) and nothing journaled.
- **AC-4** (replay) Exact replay of AC-1 gives `IDENTICAL`.
- **AC-6** Given the cloud of AC-2 turned about z, moved across z, or lying along x or y with the chain naming that direction, then the sections are the same ones and their values agree with the planted values within 1e-12 m; turned over, the same sections are at the negative positions. Moving the part along the named direction, or tilting it, moves the sections on the part: positions belong to the point set's frame.
- **AC-7** (error path) Given a 3D set and a chain without a complete cut, then `section_spec_missing`; given an impossible value in it, `section_spec_invalid`; given a fitted axis more than 45° from the named direction, `axis_refused`. Nothing is journaled.
- **AC-5** (optional, external) TraCIM Chebyshev circle data passes within its MPE [unverified].

## Design

- **Registry command(s):** `check.eval_roundness@1`, W2, dry-run R1. Params: `run`, `char`, `points` (one stored 3D point set) or `sections` (1 to 256 stored point sets, one per section, in order), `variant?`, `dry_run?`. Result: `fid.check-form-result/1` with the position and `FormPayload` of every section. The event holds the position and value of every section and the digest of the full result, because the full result of many sections is longer than an event may be.
- **Characteristic:** `circularity` in the ASME rows, `roundness` in the ISO rows.
- **Given sections:** a point set whose points have x and y in the section plane and one common z, which is the section's position.
- **The cut** is the chain's extraction step `syn.extract.sections@0.1.0`. Its parameters are all required: `along` (`x`, `y` or `z`), `axis_fit` (`fit.cylinder.ls`, at version 1.0.0 for this version of the step), `band_half_width`, `count` (1 to 256), `first` and `spacing` (positions are `first`, `first + spacing`, …). Bands may overlap, and then share points. The row minimum `min_points` is optional and counts per section.
- **Algorithm:** gate → resolve → check every chain step as for flatness → (cut: least-squares cylinder, points within the band in index order, projection) → count every section → per section `evaluate_form(Circle2d, …)` → max over sections (lowest section index on ties) → builder.
- **Errors:** `too_few_points` and other form-core errors with the section's number, `section_spec_missing` (3D input but the chain does not say how to cut it), `section_spec_invalid`, `axis_refused`, `section_not_planar` (given points without one common z), `section_count`, `unsupported_step`, pass-through errors.
- **Determinism:** D0.
- **Performance budget:** 100 sections × 3 600 points < 300 ms. Not met: about 7 s in a release build on a busy machine, given or cut from one cloud, nearly all of it in the minimum-zone fits.
- **Crate:** evaluation in `fid-gps`, command in `fid-gdt`.

## Test fixtures

`make_round_fixtures.py` writes seeded synthetic sections and a tilted cylinder cloud (CC0) with planted contacts, four per section, whose angles alternate between the outer and the inner circle; that is what makes the planted zone the narrowest. TraCIM data through the service only.

## Partial build (not marked built)

The evaluation, the command, its journal event and its replay are built. Open before this node counts as built:

- The command has no `CommandDef` in a registry list, so the CLI and MCP do not offer it yet. This is the same for the other `check.*` commands.
- No filter is carried out; a chain that names one is refused.
- The steps carried out are the synthetic table's and our own fits'. A real table needs its IDs added to that list. No row of the synthetic table cuts sections, so a 3D set needs a variant that does; the tests add one.
- Sections are evenly spaced, and are cut from a cylinder only.
- The ResultRecord names the circle fit. The cylinder fit, the axis, the positions and the band are in the result and in the journal event the record points to.
- No tolerance is compared: the record's decision is empty until the UNC decision is bound.
- The TraCIM data (AC-5) has not been run, and the performance budget is not met.

## Build prompt

> In crate `fid-gps` (kernel), implement `check.eval_roundness@1` (W2, dry-run R1; CLI `fid check eval-roundness`; MCP `check_eval_roundness`; one journal event). Accept explicit 2D sections or a 3D point set; for 3D input take the section spec (axis fit, positions, band half-width) from the resolved chain (`section_spec_missing` if absent), fit the reference axis with the named KRN least-squares fit, select points within the band of each section plane in index order and project them. For each section call `form::evaluate_form(FormElement::Circle2d, …)`; the characteristic value is the maximum section value (lowest section index on ties); list every section's position and value. Fail `too_few_points{section}` per section. Build the ResultRecord with `fid-gdt`'s builder. Tests per the acceptance criteria. Constraints: CONSTITUTION §8 (no `unwrap`/`expect`/`panic`/`unsafe`; all input hostile) and KNP-1 (no FMA, transcendentals only through `fid-num`, fixed-order reductions, no std `HashMap`/`HashSet`, total-order min/max, NaN is an error).

## Open questions

- Default section count and band width when the drawing is silent are DMT content (D-009); the fixtures use explicit values.

## Children

_Leaf: none._
