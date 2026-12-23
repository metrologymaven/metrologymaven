---
id: GDT.FORM.CYL
title: Cylindricity
level: 3
parent: GDT.FORM
kind: feature
status: leaf
phase: P1a
size: S
owners: []
claimed_by:
satisfies: [REQ-GDT.FORM-001, REQ-GDT.FORM-005]
covers: [GOM.GDT.04, PW.GDT.02]
depends_on: [GDT.FORM.FCORE, GDT.CHAR.SPEC]
side_effect: W2
determinism: D0
cli: [fid check eval-cylindricity]
mcp: [check_eval_cylindricity]
journal: [check.eval_cylindricity@1]
updated: 2026-12-13
---

# GDT.FORM.CYL: Cylindricity

## Purpose

Evaluates cylindricity from points on a cylindrical surface: the radial width of the narrowest pair of coaxial cylinders containing the points (minimum zone), or the least-squares-referenced radial range where the row or KRN availability says so. The minimum-zone cylinder is non-convex, so the `local_optimum_only` flag matters here more than for flatness.

## Scope

**In:** `check.eval_cylindricity@1`; cylinder element through `GDT.FORM.FCORE`. A filter is not carried out yet (see Partial build).
**Out:** form policy (owned by `GDT.FORM.FCORE`); roundness (owned by `GDT.FORM.ROUND`); straightness of the derived median line (owned by `GDT.FORM.STRAIGHT`).

## Requirements

- **REQ-GDT.FORM.CYL-001** The command shall evaluate cylindricity through the form core with element `Cylinder` and report value, reference axis and radius, and peak and valley indices.
- **REQ-GDT.FORM.CYL-002** If the KRN minimum-zone cylinder fit reports `local_optimum_only` (its width is not proven to within 1 % of the least one, or to within the fit's rounding limit of 2e-12 of the part's size), then the result and the record's measurand shall carry `local_optimum_only`.
- **REQ-GDT.FORM.CYL-003** Minimum-zone cylindricity shall match the synthetic fixtures within 1e-12 m and, when run, the TraCIM Chebyshev cylinder test within its stated MPE [unverified].
- **REQ-GDT.FORM.CYL-004** If the resolved chain names a step, parameter or order that the command does not carry out, then the command shall fail with `unsupported_step{alg}` and journal nothing. Two things are left to the record, as for flatness: a chain may leave out every step but the association, and when no minimum zone is available a least-squares fit runs, which the algorithm field and the flag `conservative_upper_bound` say.
- **REQ-GDT.FORM.CYL-005** If a least-squares fit marks its axis as suspect, then the command shall fail with `fit_refused{suspect_axis}` and journal nothing.
- **REQ-GDT.FORM.CYL-006** If a least-squares cylinder is the reference, at most 64 points are given, and the minimum-zone cylinder has a smaller sum of squares, then the result shall carry `local_optimum_only`.

## Acceptance criteria

- **AC-1** Given fixture `fixtures/gdt/form/cyl_known_mz.json` (seed `0xc71d`, case `shaft`: 2 000 points on a cylinder r = 10 mm with six planted contacts giving width 0.005 mm), when `fid check eval-cylindricity --run <run> --char <id> --points <handle> --json` runs, then value = 0.005 mm within 1e-12 m and the peak and valley indices are among the planted contacts. Case `half_shell` (half the circumference) matches to the same tolerance.
- **AC-2** Given a KRN stub returning `local_optimum_only`, then the result and the record's measurand carry the flag.
- **AC-3** (error path) Given 5 points, whatever minimum the row names, then `too_few_points` and nothing journaled. A cylinder has five parameters, so most sets of five points lie on one exactly and leave nothing to measure.
- **AC-4** (replay) Exact replay of AC-1 gives `IDENTICAL`.
- **AC-6** (error path) Given a chain with a filtration step, or with another partition, extraction, association or evaluation algorithm than the ones carried out, then `unsupported_step`.
- **AC-5** (optional, external) TraCIM Chebyshev cylinder data passes within its MPE [unverified].

## Design

- **Registry command(s):** `check.eval_cylindricity@1`, W2, dry-run R1. Params: `run`, `char`, `points` (a stored point set), `variant?`, `dry_run?`. Result: `fid.check-form-result/1` with the `FormPayload`; commit writes the ResultRecord.
- **Data structures:** none new.
- **Algorithm:** gate → resolve → check every chain step as for flatness → `evaluate_form(Cylinder, …)` with `KRN.MZ.RND.CYL` or `KRN.LSQ.AXIS.CYL` → builder. The command layer is the one of the other form checks (`fid-gdt::form`).
- **Errors:** pass-through.
- **Determinism:** D0.
- **Performance budget:** 100 000 points < 1 s including MZ (the fit alone took 0.35 to 0.6 s; symmetric and noisy parts can take up to 14 s, see `KRN.MZ.RND.CYL`).
- **Crate:** evaluation in `fid-gps`, command in `fid-gdt`.

## Test fixtures

`make_cyl_fixture.py` writes seeded synthetic cylinders with six planted contacts (CC0), with the method of `fixtures/fit/make_mz_cyl_fixtures.py`, which proves in exact arithmetic that the planted zone is a strict local minimum. TraCIM through the service only.

## Partial build (not marked built)

The evaluation, the command, its journal event and its replay are built. Open before this node counts as built:

- The command has no `CommandDef` in a registry list, so the CLI and MCP do not offer it yet. This is the same for the other `check.*` commands.
- No filter is carried out; a chain that names one is refused.
- The steps carried out are the whole feature, all its points, a free minimum-zone or least-squares cylinder, and peak to valley, under the synthetic table's IDs and the IDs of our own fits. A real table needs its IDs added to that list.
- The fit's proven lower bound of the width is not in the result, only the flag that says whether it is within 1 %.
- A part whose form deviation is above about a tenth of its size can be refused, because the least-squares cylinder the fit starts from is.
- No tolerance is compared: the record's decision is empty until the UNC decision is bound.
- The TraCIM data (AC-5) has not been run.

## Least squares with few points

Until 2026-12-13 `KRN.LSQ.AXIS.CYL` often ended at a wrong cylinder with few points or with points on two rings, and did not notice. It now searches 52 directions, which its node measures. That is no proof either, so the check of REQ-006 stays. Of sets that the fit got millimetres wrong, it marked 65 of 65 scattered ones (before the search) and 43 of 44 of 6 to 9 points on two rings (with an earlier search of 16 directions). It takes about 0.2 s. A mark that is missing proves nothing, and more than 64 points are not checked.

## Build prompt

> In crate `fid-gps` (kernel), implement `check.eval_cylindricity@1` (W2, dry-run R1; CLI `fid check eval-cylindricity`; MCP `check_eval_cylindricity`; one journal event). Pipeline: governing-spec gate, resolve chain, refuse steps not carried out, `form::evaluate_form(FormElement::Cylinder, …)`, ResultRecord builder with `evaluation_basis: POINTS`. Propagate `local_optimum_only` from the KRN minimum-zone cylinder fit. Tests per the acceptance criteria. Constraints: CONSTITUTION §8 (no `unwrap`/`expect`/`panic`/`unsafe`; all input hostile) and KNP-1 (no FMA, transcendentals only through `fid-num`, fixed-order reductions, no std `HashMap`/`HashSet`, total-order min/max, NaN is an error).

## Open questions

- **A direction (2026-12-23).** Points at a few places can lie on several cylinders; the check then refuses with `fit_refused{axis_ambiguous}` and the sentence of the kernel, which names them. The optional `near` (`[x, y, z]`, on the command line `--near 0,0,1`), the normal of a plane, an axis or the nominal direction, says which one is meant. It is recorded in the event only where the call has it, so older events replay as before. References to a plane or an axis of the project wait for the connection of this command to the project.
- **What connecting the checks to the project needs (2026-12-23, proposal).** An inspector has datum A and no vector. `check.eval_diameter`, `check.eval_radius` and `check.eval_cylindricity` run in `fid-gdt` on stores of their own (`RadialFeatures`, `LinearStore`, `SpecState`, `DprofState`, `ResultStore`); the composition (`AUTO.SURF.COMPOSE`) does not register them, so no project holds a result of them. Needed are: (a) handlers on the bus that read the points from the element tree and put the event and the record into the project, with the specs, the defaults profiles and the DMT table as project state; (b) a parameter `near_element` beside `near`, the ID of a plane or an axis of the project, one of the two and not both: the direction is the normal of a plane, a circle, an ellipse, a slot or a rectangle and the axis of a line, a cylinder or a cone, and any other kind is refused by its name; (c) a datum label such as `A`, which stands for the element that the datum reference frame of the characteristic names, once `GDT.DRF.BUILD` is connected; (d) the event records the element, the digest of its value and the direction that was read, so that a replay needs no search, and the result becomes outdated when that element changes; (e) an element that is itself in doubt (`rules`, `not proven`) passes its words on, as constructions do. (b) and the reading of the direction are small; (a) is the work and is shared with the other checks of `GDT.FORM` and `GDT.DIM`.

## Children

_Leaf: none._
