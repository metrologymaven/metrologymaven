---
id: UNC.MODEL.CONTRIB.CIRC
title: Circle fit as an operator of a budget
level: 4
parent: UNC.MODEL.CONTRIB
kind: task
status: leaf
phase: P1a
size: M
built_in: [fid-kunc]
owners: []
claimed_by:
satisfies: [REQ-UNC.MODEL.CONTRIB-002]
covers: []
depends_on: [UNC.MODEL.GRAPH, UNC.PROP.LPU.TAN, KRN.NUM]
side_effect: R1
determinism: D0
cli: []
mcp: []
journal: []
updated: 2026-12-22
interpretation: provisional
---

# UNC.MODEL.CONTRIB.CIRC: Circle fit as an operator of a budget

## Purpose

The operator `unc.op.fit_circle@1.0.0`: how much the diameter or the roundness of a fitted circle changes if its points move along their radii. A budget adds this change to the measured value. So the arrangement of the points and the fitting method are in the model, and the error of a single point can be stated instead of a guess for the whole fit.

## Scope

**In:** least squares, minimum zone, minimum circumscribed and maximum inscribed circle; the change of the diameter and the roundness; units, spec card, reference values; the derivatives of the least-squares diameter.

**Out:** the fit of a measured circle (`KRN.LSQ`, `KRN.MZ`, `KRN.ENV`); preparing a model from a circle of a project; cylinder and sphere.

## Requirements

- **REQ-UNC.MODEL.CONTRIB.CIRC-001** The operator shall take 3 to 64 directions as parameters and one radial deviation for each, positive outwards, and return the change of the diameter, or the roundness of a least-squares or minimum-zone circle, in metres.
- **REQ-UNC.MODEL.CONTRIB.CIRC-002** The operator shall use the circle to first order in the deviations, so that the result does not depend on the size.
- **REQ-UNC.MODEL.CONTRIB.CIRC-003** The operator shall return derivatives for the least-squares diameter only, and `no_derivative` for every other output, which is not smooth.
- **REQ-UNC.MODEL.CONTRIB.CIRC-004** If the directions leave a gap of half a circle or more with a circumscribed or inscribed circle, or do not determine the circle, then the parameters shall be refused with the reason.
- **REQ-UNC.MODEL.CONTRIB.CIRC-006** If the roundness of a circumscribed or inscribed circle is asked for, or a minimum-zone circle with neighbouring points less than 0.01 rad apart, then the parameters shall be refused, because the deviations alone do not decide the result.
- **REQ-UNC.MODEL.CONTRIB.CIRC-005** If the search for a minimum does not end, then the operator shall fail with `no_convergence` and give no number.

## Acceptance criteria

- **AC-1** Given `fixtures/unc/model/contrib/circle_cases.json` (exact rational arithmetic, the minima found by trying every vertex, even and uneven arrangements), then every value agrees within 1e-12 of the largest deviation.
- **AC-2** Given n evenly spread points, then each derivative of the least-squares diameter is 2/n, so that independent errors u give 2 u / sqrt(n).
- **AC-3** Given the same deviation at every point, then every diameter changes by twice that and every roundness that the operator gives is zero.
- **AC-4** (error path) Given points on less than half a circle with `mc` or `mi`, two directions, three with `mz`, a direction that is no unit vector or one value too few, then each is refused with its reason.
- **AC-6** Given any order of the points, then every result is the same within 1e-12 of the largest deviation, also for evenly spread points where two opposite ones carry the circle; the roundness with `mc` or `mi` is refused with `no_roundness` and close neighbours with `mz` with `too_close`.
- **AC-5** Given a model with a minimum-zone roundness, then `unc.propagate_auto@1` selects the Monte Carlo method with the reason `no_derivative` and discloses the bias of a value at zero; given the least-squares diameter, then linear propagation.

## Design

- **Registry command(s):** none.
- **Parameters:** `{"directions":[[x,y]..],"method":"ls|mz|mc|mi","output":"diameter|roundness"}`; the parts of a unit vector as 16 hex digits.
- **First order:** a circle moved by (a, b) and larger by r passes a point in the direction (x, y) at `a x + b y + r` further out. What is left out is about `d^2 / R`, 1e-10 m for 1 um on a radius of 10 mm.
- **Least squares:** the normal equations of three unknowns.
- **The others** are linear programs: the smallest largest distance. They are solved by exchanging one point of the active set at a time, the point farthest out first (the dual simplex method), which ends in a few steps.
- **What the first order cannot decide:** if two opposite points carry a circumscribed or inscribed circle, its centre can move across them without a change of the first order. The diameter stays the same, but the roundness depends on where the centre is, and `b^2 / (2 R)` decides that. With points that are nearly opposite the size decides as well. The same holds for the diameter of a minimum zone that two points at nearly the same place decide. So these are refused. The limit of 0.01 rad keeps the first order `0.01 b` far above `b^2 / (2 R)` for deviations up to a thousandth of the radius [provisional].
- **Short arcs:** the normal equations lose digits. The derivatives of the least-squares diameter are good to about 1e-7 relative on an arc of 1 degree, 3e-4 at 0.3 degrees, and `undetermined` below.
- **Table `unc-operators@1`:** it holds no size and corrects nothing by itself.
- **Errors:** `point_count`, `direction`, `no_roundness`, `too_close`, `gap`, `undetermined`, `method`, `output`, `input_count`, `not_finite`, `no_convergence`, `numeric`.
- **Crate:** `fid-kunc`, module `contrib::circle`.

## Test fixtures

`fixtures/unc/model/contrib/circle_cases.json` (project-authored, CC-BY-4.0), written by `make_circle_cases.py` without the crate.

## Build prompt

> In crate `fid-kunc`, implement `unc.op.fit_circle@1.0.0` as on this page with its spec card, its derivative for the least-squares diameter and its entry in `unc-operators@1`. Tests AC-1 to AC-5. No panics, no `unwrap`, KNP-1.

## Open questions

- **The errors of the points count as independent** if a model gives each an input of its own. Points close together often share a part of their error. A model states that part with one more input that is added to every point, or with a correlation group.
- **Roundness of a real part.** At the estimates the deviations are zero, so the operator starts from a perfect circle. The roundness of a measured profile and the errors of its points do not add up like that; it needs the measured deviations as estimates, which an imported result does not have.

## Children

_Leaf: none._
