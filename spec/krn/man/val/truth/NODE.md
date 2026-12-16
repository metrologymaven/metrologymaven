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
updated: 2026-12-16
---

# KRN.MAN.VAL.TRUTH: Native least-squares fits against generated references

## Purpose

Says on every change how far the least-squares fits of line, plane, circle, sphere, cylinder and cone in space are from the truth. The evidence of a release comes later and from the sealed module (`KRN.MAN.VAL.RUN`); it needs a frozen release of the reference data. This needs neither, so a change that makes a fit worse is seen at once.

## Scope

**In:** the cases of the generators `ls.*` (shapes, partial coverage, caps, aspect ratio, cone angle, noise, outliers); one call of the kernel per case through `evaluate`; deviations of position, radius, direction, half angle and RMS; the limits `rdl-mpe@1` as data; a test for CI and a program that prints a table.
**Out:** evidence for a release, spec cards and the report (`KRN.MAN.VAL.RUN`, `KRN.MAN.VAL.RPT`); the references (`UNC.RDL`); the least-squares fits of points, ellipses and of lines and circles in a plane, and the minimum-zone and circumscribed fits, until a generator has cases for them in this form.

## Requirements

- **REQ-KRN.MAN.VAL.TRUTH-001** The test shall fit at least one case of every generated least-squares family and grid point and fail if a deviation and the test uncertainty of the case are together above the limit.
- **REQ-KRN.MAN.VAL.TRUTH-002** The test shall fail if a fit refuses a case that is not listed, or answers one that is.
- **REQ-KRN.MAN.VAL.TRUTH-003** The test shall name every registered fit that has no reference, so that a new fit without one is noticed.

## Acceptance criteria

- **AC-1** Given one case of every family and grid point at 0.1 m, then every answer of the kernel is within the limits.
- **AC-2** Given the same cases, then exactly the arcs and caps of 5 and 10 degrees are refused, with `insufficient_coverage`.
- **AC-3** Given the table of the kernel, then the fits without a reference are those in the list.
- **AC-4** Given a reference that is wrong by twice a limit, in any output of any shape, then a deviation is above its limit.
- **AC-5** Given an answer of the kernel with the point of an axis or a plane moved 1 mm along it, with the direction of a cone reversed or with its apex on the other side, then a deviation is above its limit.

Hypothesis (AGENTS rule 10), measured with the program and not by the test:

- **AC-H1** Hypothesis: with the seeds 1, 2, 3, 7, 13 and 17 and 10 cases for each family and grid point, at sizes of 0.01, 0.1, 1 and 10 m, every answer of the kernel is within `rdl-mpe@1`. Status: see Open questions.

## Design

- **Registry command(s):** none; CI tool. `fid-fit-truth [--cases n] [--seed n] [--extent m] [--family start] [--limits file]` prints a table and exits with 1 if a deviation is above its limit.
- **Comparison:** everything that the contract of the fits fixes. It puts the point of a plane or an axis at the foot of the centroid, where the reference has it too, so `position` is the distance of these points, or of the centres. A cone has its apex instead of a point: there `position` is the distance of the reference point from the fitted axis, and `radius` is the radius of the fitted cone at that point. The sense of a direction has a meaning for the cone only, from the apex into it. Angles come from the arc tangent of cross and dot product, because an arc cosine has no value between 0 and 1.5e-8 rad.
- **Test uncertainty:** the generator's, which is how far the rounding of the points has moved the optimum from the one they were constructed for. The reference is the optimum of the rounded points, so adding this is on the safe side. It is far below the limits.
- **Limits** are in `crates/fid-fit-truth/limits.toml`, the same for every family.
- **Fit seed:** 1 for the fits that draw random starts.
- **Errors:** a refusal of the points by a fit is an answer. Everything else, such as a missing member or a case that the generator leaves out as ill-posed, is an error of the comparison.
- **Determinism:** D0.
- **Performance budget:** one case of all 64 family points in under a minute in the test build (15 s measured on one computer, 2026-12-15).
- **Crate:** `fid-fit-truth` (tool layer). It links the generator `fid-rdl-gen` as code. For that the generator is in the layer `app`, because nothing may depend on a crate of the layer `tool`. The layer check therefore no longer stops a shipped program from linking the generator.

## Test fixtures

None: the generators make the cases from a seed, and their own tests pin the bytes.

## Build prompt

> In a new tool crate `fid-fit-truth`, generate the cases of all `ls.*` families with `fid-rdl-gen`, fit their points with the kernel through `fid_kci::evaluate`, and compare with the reference as described in Design. Write a program that prints the largest deviation per family and parameter, and tests for AC-1 to AC-5. No `unwrap`, `expect` or `panic` outside of tests. Acceptance: AC-1..AC-5 of spec node KRN.MAN.VAL.TRUTH.

## Open questions

- **AC-H1 does not hold.** Measured 2026-12-16 on Windows, native release build, with the seeds, cases and sizes that it names:

  | Size | Above a limit | Largest deviation of position or radius | Largest deviation of a direction | Refused besides arcs and caps of 5 and 10 degrees |
  |---|---|---|---|---|
  | 0.01 m | none | 2.4e-10 m, cylinder 10 degrees | 1.5e-9 rad, cylinder 10 degrees | every cylinder of 5 degrees, `flagged_fit` |
  | 0.1 m | none | 1.6e-9 m, cylinder 5 degrees | 7.8e-10 rad, cylinder 5 degrees | none |
  | 1 m | none | 8.2e-9 m, cylinder 5 degrees | 8.0e-10 rad, cylinder with 1 % noise | none |
  | 10 m | cylinder 5 degrees, with every seed | 3.7e-8 m, cylinder 5 degrees | 2.5e-10 rad, circle with 1 % noise | none |

  The limit of position and radius is 1e-8 m, so at 1 m the margin is small. At 10 m the other shapes reach 9.1e-9 m, a sphere with 1 % noise, which is 0.1 m there.
- **The cylinder with 5 degrees: the fit stops early.** The points determine the radius well: the rounding of the points moves the optimum by less than 1e-12 m. Each residual is a distance minus the radius, so at 10 m the sum of squares has rounding errors of about 1e-9 of its value, and within those the fit cannot tell a better step from a worse one. It rejects steps, makes them smaller and stops. `fid-fit` has a polishing step for that, which goes by the gradient, but not for a condition above 100, and here it is about 5800. The repair belongs to `KRN.LSQ.AXIS.CYL`.
- **The limits are absolute** and do not grow with the shape [whether `rdl-mpe@1` should is for `UNC.RDL.AST`]. 1e-8 rad at the end of an axis of 10 m are 1e-7 m.
- **The cylinder fit has no limit of coverage**, unlike those of circle and sphere, which refuse less than 20 degrees. At 0.01 m it refuses 5 degrees by another rule. Whether it should have a limit is for `KRN.LSQ.AXIS.CYL`.
- AC-H3 of `KRN.MAN.VAL.RUN` asks that no partial arc or cap fails. The refusals at 5 and 10 degrees do not meet that as it is worded. Either the grid or the wording has to change; a refusal there is what the fits are specified to do.
- The generator itself does not converge for shapes of 1 mm with its default noise of 1 um. Cases of that size need other parameters.
- Maintainer waiver 2026-12-15 (AGENTS rule 1), by the maintainer's agent under the standing delegation of such decisions: this page and its entry in the parent `KRN.MAN.VAL` came in the PR with the code, because they record what the code does and measured.

## Children

_Leaf: none._
