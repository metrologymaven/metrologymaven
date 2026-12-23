---
id: UNC.MODEL.CONTRIB.PAIR
title: Uncertainty Model of a distance or an angle between two features of the project
level: 4
parent: UNC.MODEL.CONTRIB
kind: task
status: leaf
phase: P1a
size: M
owners: []
claimed_by:
satisfies: [REQ-UNC.MODEL.CONTRIB-002]
covers: []
depends_on: [UNC.MODEL.GRAPH, UNC.MODEL.CONTRIB.LIN, KRN.LSQ.CMD, GEO.TYPES.GIVEN]
side_effect: R1
determinism: D0
cli: [fid unc derive-distance-model, fid unc derive-angle-model]
mcp: [unc_derive_distance_model, unc_derive_angle_model]
journal: []
updated: 2026-12-22
interpretation: provisional
---

# UNC.MODEL.CONTRIB.PAIR: Uncertainty Model of a distance or an angle between two features of the project

## Purpose

`unc.derive_distance_model@1` and `unc.derive_angle_model@1` make the Uncertainty Model of the distance or the angle between two fitted features. A person names the features and states how well each is known and how their errors are linked. How this reaches the distance or the angle, such as the lever between the points of a plane and the place where it is used, comes from the project.

## Scope

**In:** the distance between two points in space (a fitted point, the centre of a circle or a sphere), from such a point to a least-squares plane, and from the centre of the points of one least-squares plane to another one; the angle between the directions of planes, lines and cylinders; one stated correlation.

**Out:** storing and connecting the model (`unc.create_model@1`, `unc.bind_model@1`); how well a feature is known, worked out from its points (`UNC.PROP.LPU.IMPL`); distances from lines and axes; projected distances and components along an axis; a distance near zero and directions near parallel, which need random trials over the geometry (`UNC.PROP.LPU.TCONS`); a full covariance matrix for each feature.

## Requirements

- **REQ-UNC.MODEL.CONTRIB.PAIR-001** When a command gets two features of the active stage with their standard uncertainties and their correlation, the system shall return a valid Uncertainty Model of the distance or the angle between them.
- **REQ-UNC.MODEL.CONTRIB.PAIR-002** If the correlation of the two features is not given, then the command shall be refused, shall say what it depends on, and shall suggest no value.
- **REQ-UNC.MODEL.CONTRIB.PAIR-003** If a plane is used away from the centre of its points and the uncertainty of its direction is not given, then the command shall be refused and shall name the lever.
- **REQ-UNC.MODEL.CONTRIB.PAIR-004** If the distance is so small, or the directions so nearly parallel, that the result does not follow the features in a straight line, then the command shall be refused.
- **REQ-UNC.MODEL.CONTRIB.PAIR-005** If a standard uncertainty is missing or not greater than zero, or the correlation is not between -1 and 1, then the command shall be refused.
- **REQ-UNC.MODEL.CONTRIB.PAIR-006** The answer shall have the distance or the angle that it was made for, and shall say what the model takes for granted.
- **REQ-UNC.MODEL.CONTRIB.PAIR-007** If both features were fitted to the same points and the correlation is given as zero, then the answer shall say that this contradicts itself.
- **REQ-UNC.MODEL.CONTRIB.PAIR-009** If two planes are more than 0.01 rad from parallel, then their distance shall be refused; otherwise the answer shall say at which place the distance is; if it changes by more than its standard uncertainty over 10 mm, or over the way between the two planes where that is longer, then the answer shall say so, and `fid` shall print it on a line of its own.
- **REQ-UNC.MODEL.CONTRIB.PAIR-010** The centre of a circle that was fitted in a plane shall be at the height of its points, whatever plane the fit was given; if the points lie at heights so different that the distance depends on where along its axis the circle is, then the command shall be refused.
- **REQ-UNC.MODEL.CONTRIB.PAIR-008** The commands shall store nothing.

## Acceptance criteria

- **AC-1** Given two spheres 50 mm apart with 1 um and 2 um and the correlation 0, then the distance has u = sqrt(5) um; with 0.5 it has sqrt(3) um; and after the calls that the answer names, `unc.propagate_auto@1` reports the same with the measured value.
- **AC-2** Given a point 30 mm beside the centre of the points of a plane whose direction has 10 urad, then the distance has the input `tilt` with 0.3 um; without the uncertainty of the direction the call is refused with `direction_unknown` and the 30 mm; a point above the centre needs none.
- **AC-3** Given planes and lines under known angles, then the angle is the one between them (between a line and a plane the one from the plane), and u = sqrt(t1^2 + t2^2 - 2 r t1 t2).
- **AC-4** Given positions and directions drawn at random with the stated uncertainties and correlation around a tilted arrangement, then the spread of 200 000 distances and angles, worked out by vector algebra in the test, agrees with u of the model within 1 %.
- **AC-5** (error path) Given a distance below 10 u, or directions within 10 u of parallel, then `near_zero` or `near_parallel`; at 11 u the model is made, and the trials of AC-4 still agree within 2 %.
- **AC-6** (error path) Given no correlation, then `correlation_unknown`; given 1, -1, 1.5, an uncertainty of zero, the same feature twice, a line for a distance, a sphere for an angle, or a plane that is not a least-squares one, then each is refused with its reason, and the journal has no new entry.
- **AC-8** Given a correlation of 0.999 and 10 um for each of two points 50 um apart, then `near_zero`, although the uncertainty along the line is 0.45 um; given 0.9 at the limit and errors across the line that are not correlated, then the trials of AC-4 agree within 2 %.
- **AC-9** Given a point over the centre of a plane and a tilt whose second order is too large, then `not_linear`; given two planes 0.02 rad apart, then `not_parallel`; given 1 mrad and 1 um, then the doubt of REQ-009.
- **AC-10** Given a circle fitted in a plane through the origin to points at a height of 100 mm, then its distance to a plane at 20 mm is 80 mm, and to a plane across, whose centre is at 0, it has a lever of 100 mm; given points at 100 and 101 mm, then the first is refused with `depth_unknown` and the distance to a circle beside it is not.
- **AC-11** Given the models of a point beside a plane and of an angle with a correlation, stored and bound, then `unc.propagate_auto@1` reports the uncertainty that the command showed, for the angle also with a value in degrees.
- **AC-7** Given two planes fitted to the same points element and the correlation 0, then the answer has the doubt of REQ-007.

## Design

- **Registry commands:** `unc.derive_distance_model@1` with `first`, `second`, `name`, `u_first`, `u_second`, `correlation`, optional `tilt` (of the plane) and `semver`; `unc.derive_angle_model@1` with `first`, `second`, `name`, `tilt_first`, `tilt_second`, `correlation`, optional `semver`. Both R1.
- **What the uncertainties mean:** for a point, the standard uncertainty of its position in any one direction; for a plane, that of its height at the centre of its points; for a direction, that of its tilt in any one plane through it. The correlation is that of the two errors along the line between the features, or of the two tilts in the plane of the angle.
- **Result:** `model`, `reference`, `model_digest`, `map`, `distance` or `angle`, `lever` for a plane, `u_distance` or `u_angle`, `assumptions`, `doubts`, `interpretation`.
- **Distance:** to first order `d` changes by the error of the second feature less that of the first, both along the line between them. A plane tilted by `t` moves by `lever t` at the foot of the point; the lever is the distance from there to the centre of the points of the plane. In a least-squares plane the height at the centre and the tilt have no common error if the errors of the points are independent and alike; that is taken for granted and said. The plane may be the first or the second feature; with two planes it is the second. A tilt that is given without a plane is refused.
- **Angle:** between the directions as lines, 0 to 90 degrees; from a plane it is the complement. To first order only the tilts in the plane of the two directions count.
- **Model:** `unc.op.linear@1.0.0` with the inputs `first` (mapped to the measured value), `second` with the factor -1, `tilt` with the lever as factor, and a correlation group of the first two if the correlation is not 0.
- **Straight line:** the errors across the line between two points make their distance longer by about `w^2 / d`, where `w` is their size without the correlation, because that is only stated along the line. So `d` has to be at least `10 u` and `10 w^2 / u`. For directions it is the same with the angle. A tilt `t` of a plane shortens the distance by `d t^2`, which may be a tenth of u as well, or the call is refused with `not_linear` [limits provisional].
- **90 degrees:** an angle between two planes or two lines passes through 90 degrees and is not folded back; that is said if it is closer than 10 u. Between a line and a plane the same place is an angle of zero, so the call is refused.
- **Errors:** `correlation_unknown`, `bad_correlation`, `bad_uncertainty`, `direction_unknown`, `same_feature`, `unsupported_pair`, `not_least_squares`, `near_zero`, `near_parallel`, `not_parallel`, `not_linear`.
- **Crate:** `fid-unc-fit`, module `pair`; the numbers in `fid_kunc::contrib::pair`.

## Test fixtures

Made in the tests. The trials of AC-4 use a fixed seed.

## Build prompt

> In crate `fid-kunc` add `contrib::pair` (distances, levers, angles and their limits) and in `fid-unc-fit` the two commands as on this page, wired like `unc.derive_circle_model@1`. Tests AC-1 to AC-7, on a real project where one is needed. No panics, no `unwrap`.

## Open questions

- **Where the correlation comes from.** Two features measured in one setup share errors of the machine and of the frame, two in different setups do not. Until a node works it out, a person states it.
- **One number for a position.** A circle is known better in its plane than across it. The caller has to give the uncertainty along the line to the other feature then.

## Children

_Leaf: none._
