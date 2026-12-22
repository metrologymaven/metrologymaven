---
id: UNC.MODEL.CONTRIB.FEAT
title: Uncertainty Model from a fitted circle of the project
level: 4
parent: UNC.MODEL.CONTRIB
kind: task
status: leaf
phase: P1a
size: M
built_in: [fid-unc-fit, fid-kunc]
owners: []
claimed_by:
satisfies: [REQ-UNC.MODEL.CONTRIB-002]
covers: []
depends_on: [UNC.MODEL.GRAPH, UNC.MODEL.CONTRIB.LIN, UNC.MODEL.CONTRIB.CIRC, KRN.LSQ.CMD, GEO.TYPES.GIVEN]
side_effect: R1
determinism: D0
cli: [fid unc derive-circle-model]
mcp: [unc_derive_circle_model]
journal: []
updated: 2026-12-22
interpretation: provisional
---

# UNC.MODEL.CONTRIB.FEAT: Uncertainty Model from a fitted circle of the project

## Purpose

`unc.derive_circle_model@1` makes the Uncertainty Model of the diameter of a least-squares circle from the points that the project fitted it to. A person names the circle and gives the standard uncertainty of one point. The number and the arrangement of the points come from the project, so nobody types a direction or works out how the error of a point reaches the diameter.

## Scope

**In:** least-squares circles, in a plane (`fit.ls_circle2@1`) and in space (`fit.ls_circle3@1`), with any number of points; one uncertainty for every point; a part of it that all points share.

**Out:** storing the model (`unc.create_model@1`) and connecting it to a characteristic (`unc.bind_model@1`); minimum-zone, circumscribed and inscribed circles, for which `unc.op.fit_circle@1.0.0` exists; roundness; cylinder and sphere; other contributions such as temperature.

## Requirements

- **REQ-UNC.MODEL.CONTRIB.FEAT-001** When the command gets a least-squares circle of the active stage and the standard uncertainty of a point, the system shall return a valid Uncertainty Model of the diameter, made from the points that the circle was fitted to.
- **REQ-UNC.MODEL.CONTRIB.FEAT-002** If the uncertainty of a point is missing or is not greater than zero, then the command shall be refused, and no value shall be suggested in its place.
- **REQ-UNC.MODEL.CONTRIB.FEAT-003** The answer shall say that the errors of the points are taken as independent, or which part they share if one was given.
- **REQ-UNC.MODEL.CONTRIB.FEAT-004** When a shared part is given, the model shall have it as an input of its own that changes the diameter by twice its value.
- **REQ-UNC.MODEL.CONTRIB.FEAT-005** If the element is no least-squares circle, or was fitted with a fixed radius, with weights or with points left out, then the command shall be refused with the reason.
- **REQ-UNC.MODEL.CONTRIB.FEAT-006** If the points scatter more about the circle than the given uncertainty explains, then the answer shall say so, for the distances along the radius and for those from the plane of the circle.
- **REQ-UNC.MODEL.CONTRIB.FEAT-008** If the uncertainty is so large for the size and the arc that the diameter does not follow the points in a straight line, then the command shall be refused.
- **REQ-UNC.MODEL.CONTRIB.FEAT-007** The command shall store nothing.

## Acceptance criteria

- **AC-1** Given a circle fitted to 8 evenly spread points and `u_point` 1 um, then the model gives the diameter u = 2 um / sqrt(8) with the measured value as its input, and after `unc.create_model@1` and `unc.bind_model@1` with the returned text and map, `unc.propagate_auto@1` reports that number.
- **AC-2** Given an uneven arrangement in a tilted plane, then the factor from a point to the diameter equals the one found by moving each point by 10 nm and fitting again with `fit.circle3.ls` and `fit.circle2.ls`: within 1e-6 relative for points on a circle, and within 1e-4 with a form of 0.3 um on a radius of 10 mm, because what is left out is of the order of the residuals over the radius.
- **AC-3** Given `u_common` 0.5 um besides, then u = sqrt((factor u_point)^2 + (2 u_common)^2), and the answer names the shared part instead of calling the points independent.
- **AC-4** (error path) Given no `u_point`, zero, a negative one, a minimum-zone circle, a plane, a circle through the centres of others, a fixed radius or a fit with points left out, then each is refused with its reason and the journal has no new entry.
- **AC-5** Given points that scatter by 10 um and `u_point` 1 um, then the answer says that the points scatter more than that; given 10 um, then it does not.
- **AC-7** Given 5 points on an arc of 31 degrees and 10 mm radius, then `u_point` 0.1 mm is refused with `not_linear` and 1 um is not.
- **AC-8** Given 8 points 1 mm above and below the plane in turn and `u_point` 1 um, then the answer says that they lie out of the plane.
- **AC-6** Given 200 points, then the command works, because the model has one input for the points and not one for each.

## Design

- **Registry command(s):** `unc.derive_circle_model@1` (R1). Parameters: `element`, `name`, `u_point`, optional `u_common` and `semver` (1.0.0 if left out). Lengths carry their unit as in the `fit` commands.
- **Result:** `model` (the text for `unc.create_model@1`), `reference`, `model_digest`, `map` (for `unc.bind_model@1`), `points`, `factor`, `largest_gap`, `scatter`, `out_of_plane`, `u_diameter`, `assumptions`, `doubts`.
- **Factor:** to first order, a least-squares diameter is the sum of `2 w_i d_i` over the radial errors `d_i` of the points (`unc.op.fit_circle@1.0.0`). With independent errors of one standard uncertainty u it has `2 u sqrt(w_1^2 + ... + w_n^2)`. To this order it holds for any distribution of the errors, and the sum is close to normal for more than a few points. A shared error `c` changes the diameter by `2 c`, because the weights add up to 1.
- **Model:** `unc.op.linear@1.0.0` with the input `points` (normal, mapped to the measured value, factor 1) and, if given, `common` (normal, factor 2).
- **Which points:** those of the point set whose digest the fitted feature has, also if the element of the points has another value by now.
- **Scatter:** the root of the sum of the squared radial residuals over `n - 3`. With `v = n - 3` it is more than `u_point` explains if it is larger than `u_point (1 + 1.64 / sqrt(2 v))`, about the 95 % point [approximation, provisional]. With 3 points there is none.
- **Out of the plane:** the root of the sum of the squared distances from the plane over `n - 3`, judged by the same limit.
- **Straight line:** refused if `u_diameter` is more than 0.05 of the diameter, or if `u_point^2 / R`, about the shift of the mean that the straight line leaves out, is more than 0.1 `u_diameter` [limits provisional].
- **Source of the inputs:** `declared`, by the caller, with the digest of what the model was made from.
- **Errors:** `not_a_circle`, `not_least_squares`, `fixed_radius`, `weighted`, `points_left_out`, `bad_uncertainty`, `undetermined`, `not_linear`.
- **Crate:** `fid-unc-fit`, engine; the numbers come from `fid_kunc::contrib::circle`.

## Test fixtures

Points made in the tests. The reference of AC-2 is the fit itself.

## Build prompt

> In a new crate `fid-unc-fit` (engine), implement `unc.derive_circle_model@1` as on this page, over the features of `fid-fit-cmd` and the point sets of `fid-geo-cmd`, and wire it in `fid-registry-build` and `fid-compose`. Tests AC-1 to AC-6 on a real project. No panics, no `unwrap`.

## Open questions

- **The form of the part is not in the model.** Points on a part that is not round scatter for that reason as well. A least-squares diameter from more or other points would then be another one. `UNC.MODEL.CONTRIB.SAMPLE` is for that; until then the scatter is only reported.
- **One uncertainty for all points.** Probing directions with different errors need one input for each point and `unc.op.fit_circle@1.0.0`.

## Children

_Leaf: none._
