---
id: UNC.XFM.PLACE
title: Uncertainty Model of the deviation at one place of a scan
level: 3
parent: UNC.XFM
kind: task
status: leaf
phase: P1b
size: S
owners: []
claimed_by:
satisfies: [REQ-UNC.XFM-002]
covers: []
depends_on: [UNC.MODEL.GRAPH, UNC.MODEL.CONTRIB.LIN]
side_effect: R1
determinism: D0
cli: [fid unc derive-place-model]
mcp: [unc_derive_place_model]
journal: []
updated: 2026-12-22
interpretation: provisional
---

# UNC.XFM.PLACE: Uncertainty Model of the deviation at one place of a scan

## Purpose

`unc.derive_place_model@1` makes the Uncertainty Model of a deviation along the surface normal at one place, such as a comparison point of a scan. A person states how noisy the scan is there and how well the alignment is known. The command works out how a shift and a turn of the part reach this place, which is what people leave out most often: far from the centre of the alignment a small turn is the largest part.

## Scope

**In:** the deviation along the normal at a place that is given with its normal; an alignment uncertainty that somebody states as standard uncertainties of shift and turn about three axes; the noise of the scan at the place.

**Out:** working out the uncertainty of an alignment (`UNC.XFM.TCOV`); a full covariance matrix (`UNC.XFM.APPLY`); reading place and normal from a comparison point (`SCAN.CMP.CPT`, once a project has them); deviations along another direction; the uncertainty of the scanner over its volume (`UNC.XFM.FIELD`).

## Requirements

- **REQ-UNC.XFM.PLACE-001** When the command gets a place with its normal, the noise there and the uncertainty of the alignment, the system shall return a valid Uncertainty Model of the deviation, with one input for the noise and one for each shift and turn that reaches the place.
- **REQ-UNC.XFM.PLACE-002** If the uncertainty of the alignment is not given, then the command shall be refused and shall say that it is not stated, and shall not take it for zero.
- **REQ-UNC.XFM.PLACE-003** If all parts of the alignment uncertainty are zero, or one is negative, or the noise is not greater than zero, then the command shall be refused. If some are zero, then the answer shall name them as stated to be exactly known.
- **REQ-UNC.XFM.PLACE-004** If a turn is so large for the distance from the centre of the alignment that the deviation does not follow it in a straight line, then the command shall be refused.
- **REQ-UNC.XFM.PLACE-005** The answer shall have the part of the noise and the part of the alignment beside the whole, and what the model takes for granted.
- **REQ-UNC.XFM.PLACE-006** The command shall store nothing.

## Acceptance criteria

- **AC-1** Given a place 200 mm beside the centre with the normal upwards, a noise of 10 um, a shift of 5 um along each axis and a turn of 50 urad about each, then the alignment has sqrt(5^2 + 10^2) um and the whole sqrt(10^2 + 5^2 + 10^2) um = 15 um, and after the calls that the answer names `unc.propagate_auto@1` reports it for the measured deviation.
- **AC-2** Given shifts and turns drawn at random for a tilted normal and a place away from the centre, then the spread of 200 000 deviations from a plane through the place agrees with the model within 1 %.
- **AC-3** (error path) Given no alignment uncertainty, then `alignment_not_stated`; given all zero, a negative one, a normal of length zero or a noise of zero, then each is refused with its reason; given one shift of zero, then the answer names it.
- **AC-4** (error path) Given a turn of 20 mrad and a place 200 mm from the centre along the normal, where a turn has no effect of the first order, then `not_linear`.
- **AC-5** Given any call, then the journal has no new entry.

## Design

- **Registry command:** `unc.derive_place_model@1` (R1). Parameters: `name`, `place`, `normal`, `u_noise`, `centre`, `shift`, `turn`, optional `semver`. `place`, `centre` and `shift` are three lengths, `turn` three angles, `normal` three numbers of any length, all along the axes of the frame of the nominal geometry.
- **What the uncertainties mean:** `u_noise` is the standard uncertainty of the deviation at the place from the scan alone, for example the scatter of the points about the local surface; it is not divided by a number of points. `shift` and `turn` are standard uncertainties of the pose about the axes at `centre`, where shift and turn are taken as independent. For a best fit that is about the centre of the points that were aligned.
- **Calculation:** with `n` the unit normal and `q = place - centre`, the deviation changes by `n . s + (q x n) . r` for a small shift `s` and turn `r`.
- **Model:** `unc.op.linear@1.0.0` with `noise` (mapped to the measured value), `shift_x` to `shift_z` with the parts of `n` and `turn_x` to `turn_z` with those of `q x n`. Parts whose factor is only a rounding are left out.
- **Straight line:** a turn `r` moves the place by about `|q| r^2 / 2` besides; that may be a tenth of the whole uncertainty [limit provisional].
- **Result:** `model`, `reference`, `model_digest`, `map`, `u_noise`, `u_alignment`, `u_deviation`, `lever`, `assumptions`, `doubts`, `interpretation`.
- **Errors:** `alignment_not_stated`, `bad_uncertainty`, `bad_normal`, `not_linear`.
- **The form of what is known of a pose** is that of `align.get_alignment@1`: `uncertainty.state` is `not_stated` until a method or a person states one. This command takes the stated numbers and nothing from an alignment itself.
- **Crate:** `fid-unc-fit`, module `place`; the numbers in `fid_kunc::contrib::pair`.

## Test fixtures

Made in the tests. The trials of AC-2 use a fixed seed.

## Build prompt

> In crate `fid-unc-fit` add `unc.derive_place_model@1` as on this page, wired like `unc.derive_circle_model@1`. Tests AC-1 to AC-5, AC-1 on a real project. No panics, no `unwrap`.

## Open questions

- **Neighbouring points of one scan share errors** of the scanner that a scatter does not show. They belong into `u_noise` until `UNC.XFM.FIELD` has them.
- **On a curved surface** a shift along the surface changes the deviation by about `s^2 / (2 radius)`, which is left out.

## Children

_Leaf: none._
