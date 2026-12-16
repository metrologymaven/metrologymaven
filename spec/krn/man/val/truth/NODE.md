---
id: KRN.MAN.VAL.TRUTH
title: Native least-squares fits against generated references
level: 4
parent: KRN.MAN.VAL
kind: task
status: leaf
built_in: [fid-fit-truth]
built_pr: 900
phase: P0
size: S
owners: []
claimed_by:
satisfies: [REQ-KRN.MAN.VAL-006]
covers: []
depends_on: [KRN.MAN.ASM, KRN.MAN.KCI]
uses_artifacts: [UNC.RDL.GEN.LSNULL, UNC.RDL.GEN.GEOM, UNC.RDL.GEN.STRESS]
side_effect: R0
determinism: D0
cli: []
mcp: []
journal: []
updated: 2026-12-15
---

# KRN.MAN.VAL.TRUTH: Native least-squares fits against generated references

## Purpose

Says on every change how far the kernel's least-squares fits are from the truth. The evidence of a release comes later and from the sealed module (`KRN.MAN.VAL.RUN`); it needs a frozen release of the reference data. This needs neither, so a change that makes a fit worse is seen at once.

## Scope

**In:** the cases of the generators `ls.*` (shapes, partial coverage, caps, aspect ratio, cone angle, noise, outliers); one call of the kernel per case through `evaluate`; deviations of position, radius, direction, half angle and RMS; the limits `rdl-mpe@1` as data; a test for CI and a program that prints a table.
**Out:** evidence for a release, spec cards and the report (`KRN.MAN.VAL.RUN`, `KRN.MAN.VAL.RPT`); the references (`UNC.RDL`); minimum-zone and circumscribed fits, until a generator has cases for them in this form.

## Requirements

- **REQ-KRN.MAN.VAL.TRUTH-001** The test shall fit at least one case of every generated least-squares family and grid point and fail if a deviation and the test uncertainty of the reference are together above the limit.
- **REQ-KRN.MAN.VAL.TRUTH-002** The test shall fail if a fit refuses a case that is not listed, or answers one that is.
- **REQ-KRN.MAN.VAL.TRUTH-003** The test shall name every registered fit that has no reference, so that a new fit without one is noticed.

## Acceptance criteria

- **AC-1** Given one case of every family and grid point at 0.1 m, then every answer of the kernel is within the limits.
- **AC-2** Given the same cases, then exactly the arcs and caps of 5 and 10 degrees are refused, with `insufficient_coverage`.
- **AC-3** Given the table of the kernel, then the fits without a reference are those in the list.
- **AC-4** Given a reference that is wrong by twice a limit, in any output of any shape, then a deviation is above its limit.

## Design

- **Registry command(s):** none; CI tool. `fid-fit-truth [--cases n] [--seed n] [--extent m] [--family start]` prints a table and exits with 1 if a deviation is above its limit.
- **Comparison:** what has no meaning for the shape is taken out: the sense of a direction, and where on its axis or plane a point lies. So `position` is the distance of centres, or of the reference point from the fitted axis or plane. For a cone, whose reference point is on the axis beside the points, `radius` is the radius there. Angles come from the arc tangent of cross and dot product, because an arc cosine cannot tell angles below about 1e-8 from zero.
- **Limits** are in `crates/fid-fit-truth/limits.toml`, the same for every family.
- **Fit seed:** 1 for the fits that draw random starts.
- **Errors:** a refusal of the points by a fit is an answer. Everything else, such as a missing member, is an error of the comparison.
- **Determinism:** D0.
- **Performance budget:** one case of all 64 family points in under a minute in the test build (15 s measured on one computer, 2026-12-15).
- **Crate:** `fid-fit-truth` (tool layer).

## Test fixtures

None: the generators make the cases from a seed, and their own tests pin the bytes.

## Build prompt

> In a new tool crate `fid-fit-truth`, generate the cases of all `ls.*` families with `fid-rdl-gen`, fit their points with the kernel through `fid_kci::evaluate`, and compare with the reference as described in Design. Write a program that prints the largest deviation per family and parameter, and tests for AC-1 to AC-4. No `unwrap`, `expect` or `panic` outside of tests. Acceptance: AC-1..AC-4 of spec node KRN.MAN.VAL.TRUTH.

## Open questions

- **Measured 2026-12-15** on Windows, native release build. At 0.1 m and below, every case that was answered is within the limits, with up to 20 cases for a family point. The largest deviations were 8.4e-10 m and 5.9e-10 rad, both for a cylinder of which only 5 degrees are covered.
- **At 10 m** one family is above the limits: the cylinder with 5 degrees of coverage, with 3.7e-8 m in position and radius where 1e-8 m is allowed. The RMS agrees to 1e-15 m, so the fit has found the minimum as far as doubles show it: the problem itself is that ill-conditioned. The limit is absolute and does not grow with the shape [whether `rdl-mpe@1` should is for `UNC.RDL.AST`].
- **The cylinder fit has no limit of coverage**, unlike those of circle and sphere, which refuse less than 20 degrees. Whether it should have one is for `KRN.LSQ.AXIS.CYL`.
- AC-H3 of `KRN.MAN.VAL.RUN` asks that no partial arc or cap fails. The refusals at 5 and 10 degrees do not meet that as it is worded. Either the grid or the wording has to change; a refusal there is what the fits are specified to do.
- The generator itself does not converge for shapes of 1 mm with its default noise of 1 um. Cases of that size need other parameters.
- Maintainer waiver 2026-12-15 (AGENTS rule 1): this page and its entry in the parent `KRN.MAN.VAL` came in the PR with the code, because they record what the code does and measured.

## Children

_Leaf: none._
