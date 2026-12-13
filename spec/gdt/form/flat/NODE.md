---
id: GDT.FORM.FLAT
title: Flatness
level: 3
parent: GDT.FORM
kind: feature
status: leaf
phase: P1a
size: S
owners: []
claimed_by:
satisfies: [REQ-GDT.FORM-001, REQ-GDT.FORM-005]
covers: [GOM.GDT.01, PW.GDT.02]
depends_on: [GDT.FORM.FCORE, GDT.CHAR.SPEC, GDT.CHAR.RECORD, KRN.MZ.LIN.FLAT]
side_effect: W2
determinism: D0
cli: [fid check eval-flatness]
mcp: [check_eval_flatness]
journal: [check.eval_flatness@1]
updated: 2026-12-12
---

# GDT.FORM.FLAT: Flatness

## Purpose

Evaluates flatness of a planar surface from measured points: the width of the narrowest pair of parallel planes containing the points under minimum zone, or the least-squares-referenced residual range where the row or KRN availability says so. It is the first rung of the P1a scope ladder.

## Scope

**In:** `check.eval_flatness@1`; plane element through `GDT.FORM.FCORE`; optional filtration and resampling only if the chain names them (KRN filters).
**Out:** the core policy and payload (owned by `GDT.FORM.FCORE`); filters (owned by `KRN`); flatness of a derived median plane at MMC (not in P1a; would be added with `GDT.ZONE.MATL`).

## Requirements

- **REQ-GDT.FORM.FLAT-001** The command shall evaluate flatness from a point set through the form core with element `Plane` and report value, reference plane and peak and valley indices.
- **REQ-GDT.FORM.FLAT-002** If the resolved chain names a filtration or resampling operator, then the command shall apply it with the chain's parameters before association and record its algorithm ID; otherwise it shall apply none.
- **REQ-GDT.FORM.FLAT-004** If the chain names a step, a step parameter, a version or an order of steps that the command does not carry out, then it shall fail with `unsupported_step` and journal nothing, so that a recorded chain is the chain that was run. Two things are left to the record: a chain may leave out every step but the association, and when no minimum zone is available a least-squares fit runs, which the algorithm field and the flag `conservative_upper_bound` say (AC-4).
- **REQ-GDT.FORM.FLAT-005** The measurand of the ResultRecord shall name the point set, the association used and every flag, because the record has no other field for them.
- **REQ-GDT.FORM.FLAT-003** Minimum-zone flatness shall match the expected widths of the synthetic fixtures within 1e-12 m and, when run, the TraCIM Chebyshev plane test within its stated MPE [unverified].

## Acceptance criteria

- **AC-1** Given fixture `fixtures/gdt/form/flat_known_mz.json` (seed `0xf1a7`, case `plate`: 500 points with four planted contacts giving width 0.008 mm), when `fid check eval-flatness --run <run> --char <id> --points <handle> --json` runs, then value = 0.008 mm within 1e-12 m and the peak and valley indices are among the planted contacts on their faces. The other cases (10 nm to 50 µm wide, the triangle on either face, 1 km from the origin) match to the same tolerance.
- **AC-2** (error path) Given 3 points, whatever minimum the row names, then the command fails with `too_few_points` and journals nothing.
- **AC-3** (error path) Given a characteristic with no governing spec, then `governing_spec_missing` and nothing journaled.
- **AC-4** Given a KRN stub with MZ unavailable, then the result and the record's measurand carry `conservative_upper_bound`.
- **AC-5** (replay) Exact replay of AC-1 gives `IDENTICAL`.
- **AC-7** (error path) Given a chain with a filtration step, or with another partition, extraction or evaluation algorithm than the ones carried out, then the command fails with `unsupported_step`.
- **AC-6** (optional, external) The TraCIM Chebyshev plane data set passes within its MPE [unverified: access and licence of the data].

## Design

- **Registry command(s):** `check.eval_flatness@1`, W2, dry-run R1. Params: `run`, `char`, `points` (a stored point set), `variant?`, `dry_run?`. Result: `fid.check-form-result/1` with the `FormPayload`; commit writes the ResultRecord.
- **Data structures:** none beyond `FormPayload`. Point sets are those of `GDT.DIM.LINEAR`, so a set has one digest whichever check reads it.
- **Algorithm:** gate → resolve → check every chain step against the list of algorithm IDs carried out → `evaluate_form(Plane, …)` with `KRN.MZ.LIN.FLAT`, which reports `local_optimum_only` when it cannot prove the zone is the narrowest → builder. The command layer in `fid-gdt::form` is written to be shared by the other form checks.
- **Errors:** pass-through from the gate, resolver and form core.
- **Determinism:** D0.
- **Performance budget:** 1 M points < 500 ms including MZ [unverified].
- **Crate:** evaluation in `fid-gps`, command in `fid-gdt`.

## Test fixtures

`make_flat_fixture.py` writes seeded synthetic planes with planted contacts (CC0) and proves in exact arithmetic that no narrower zone holds the contacts; TraCIM data used only through the PTB service and never committed [unverified].

## Partial build (not marked built)

The evaluation, the command, its journal event and its replay are built. Open before this node counts as built:

- No filtration or resampling step is carried out; a chain that names one is refused (`REQ-004`). `REQ-002` is therefore half met.
- The command has no `CommandDef` in a registry list, so the CLI and MCP do not offer it yet. This is the same for the other `check.*` commands.
- The steps carried out are the whole feature, all its points, a free minimum-zone or least-squares plane, and peak to valley, under the synthetic table's IDs and the IDs of our own fits. A real table needs its IDs added to that list.
- Minimum zone is refused (`fit_refused{solver}`) above 9,994 points, because the solver orders at most 20,000 rows, and takes about 5 s at 9,000 points in a release build. Scan data needs a fit on a growing subset. Least squares has no such limit.
- A few small regular grids are refused with `fit_refused{solver}`, for example a flat 10 x 10 grid with one of 8 of its points raised by 1 µm. The solver stops; no wrong value is given.
- No tolerance is compared: the record's decision is empty until the UNC decision is bound.
- The TraCIM data (AC-6) has not been run, and the 1 M-point budget cannot be met before the limit above is lifted.

## Build prompt

> In crate `fid-gps` (kernel), implement `check.eval_flatness@1` (W2, dry-run R1; CLI `fid check eval-flatness`; MCP `check_eval_flatness`; one journal event). Pipeline: governing-spec gate, `gdt.resolve_chain@1`, optional filtration/resampling only if the chain names it (record its algorithm ID), then `form::evaluate_form(FormElement::Plane, points, chain, krn)`, then the ResultRecord builder from `fid-gdt` with `evaluation_basis: POINTS`, DMT row ID and digests. Tests per the acceptance criteria (seeded synthetic fixture with planted extremes; error paths journal nothing; exact replay IDENTICAL). Constraints: CONSTITUTION §8 (no `unwrap`/`expect`/`panic`/`unsafe`; all input hostile) and KNP-1 (no FMA, transcendentals only through `fid-num`, fixed-order reductions, no std `HashMap`/`HashSet`, total-order min/max, NaN is an error).

## Open questions

- None.

## Children

_Leaf: none._
