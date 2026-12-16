---
id: KRN.CONS.ELEM.FITC
title: Best fit through feature centres and element points
level: 4
parent: KRN.CONS.ELEM
kind: feature
status: leaf
phase: P1a
size: M
owners: []
claimed_by:
satisfies: [REQ-KRN.CONS.ELEM-002, REQ-KRN.CONS.ELEM-004, REQ-KRN.CONS.ELEM-005]
covers: [PCD.CON.01, PW.CON.04]
depends_on: [KRN.CONS.DECL, KRN.CONS.OPS.CMD, KRN.LSQ.LIN, KRN.LSQ.RND, KRN.MAN.CARD]
side_effect: W2
determinism: D0
cli: [fid construct fit-centres]
mcp: [construct_fit_centres]
journal: [construct.fit_centres@1]
updated: 2026-12-15
built_in: [fid-construct, fid-construct-cmd]
built_pr: 889
---

# KRN.CONS.ELEM.FITC: Best fit through feature centres and element points

## Purpose

Builds a primitive by least-squares fit through the centres of other features: the centres of holes for a bolt circle, the centres of spheres for a plane, several points for a line. It takes one point from each input, calls the matching `KRN.LSQ` fit and carries that fit's result, diagnostics and algorithm ID in the constructed element.

## Scope

**In:**
- One point per feature: the centre of a circle, a sphere, an ellipse, a slot, a rectangle or a torus, a point itself, the apex of a cone or a paraboloid. The command takes points, circles, spheres, ellipses, cones, slots and rectangles; a torus and a paraboloid only the kernel takes, until a project has them as inputs
- The targets circle, line, plane and sphere in space; `construct.fit_centres.ls@1.0.0` and its spec card
- The command `construct.fit_centres@1` over a list of features, and the check of its event when a project is opened

**Out** (and which node owns it instead):
- The fits (`KRN.LSQ.LIN`, `KRN.LSQ.RND`)
- A constructed set as the input (`KRN.CONS.ELEM.SET`, which is not built; see Open questions)
- Targets in a plane of their own: no construction takes such a feature further
- Minimum-zone or envelope fits through centres (later versions)
- Pattern position tolerancing (`GDT`)

## Requirements

- **REQ-KRN.CONS.ELEM.FITC-001** The module shall take one point per input feature in input order, and shall return `WrongInputKind{index}` for a feature without one.
- **REQ-KRN.CONS.ELEM.FITC-002** The module shall fit the requested primitive by calling the corresponding `KRN.LSQ` least-squares fit on the points, and shall return its feature, residuals, diagnostics and algorithm ID.
- **REQ-KRN.CONS.ELEM.FITC-003** If there are fewer points than the fit needs, then the module shall return `InputCount{expected, got}`.
- **REQ-KRN.CONS.ELEM.FITC-004** If the fit itself refuses the points, then the module shall return its error together with the primitive.
- **REQ-KRN.CONS.ELEM.FITC-005** When the command is committed, the system shall journal one `construct.fit_centres@1` event with algorithm ID, input element IDs, parameter digest and output digest.
- **REQ-KRN.CONS.ELEM.FITC-006** If the value of such an event does not have the algorithm, the parameters, the number and the roles of inputs, the redundancy, the statistics or the digests that follow from its feature and its residuals, then the system shall refuse the event.
- **REQ-KRN.CONS.ELEM.FITC-007** If a feature is named twice among the inputs, then the module shall refuse the call.
- **REQ-KRN.CONS.ELEM.FITC-008** The result shall say how many centres there are beyond those that the fit needs.

## Acceptance criteria

- **AC-1** Given fixture `fixtures/cons/fitc-boltcircle-v1` (8 hole circles on a 100 mm pitch circle with seeded 2 micrometre centre noise), when `construct.fit_centres@1` runs with `primitive` `circle3`, then the result equals `fit.circle3.ls` on the 8 centres number by number, carries its algorithm ID, diagnostics and residuals, and feature and residuals agree with an independent solver.
- **AC-2** (error path) Given two circles and `primitive` `circle3`, then the module returns `InputCount{expected: 3, got: 2}` and the command journals nothing; given a plane among the inputs, it returns `WrongInputKind{index}`.
- **AC-3** Given the input circles replaced, when the `KRN.CONS.DECL` harness runs, then recompute equals a fresh construction bit for bit.
- **AC-4** Given a project with a bolt circle, when it is closed and opened again, then the value is the same; and given an event with another algorithm, other parameters, a repeated input or statistics that are not those of its residuals, then it is refused.
- **AC-5** Given exactly as many centres as the fit needs, then the value has the redundancy 0.

## Design

- **Registry command:** `construct.fit_centres@1`, W2 (dry-run R1). Params: `inputs` (2 to 4096 features with a current value in the active stage), `primitive`, `name`, and optional `id` and `parent`. It runs the fit with its default parameters, which the value lists.
- **Value:** the members of `KRN.CONS.OPS.CMD` (`algorithm`, `feature`, `inputs`, `params`, `params_digest`, `output_digest`), `fit` for the algorithm ID of the fit inside, and `residuals`, `stats` and `diagnostics` as `KRN.LSQ` fits to points have them. There is one residual per input, in the order of the call, so that the hole that is off can be named.
- **Redundancy:** with three holes a circle goes through every centre, and residuals of 1e-17 m look like a perfect pattern. `redundancy`, the number of centres beyond those that are needed, says that they mean nothing. `rms` and `std_dev` have the divisor n, as in every fit here, so with few centres they are smaller than the scatter.
- **Depth:** the target circle lies in space, so the height of a centre counts in the fit and in its residual. Eight holes measured at depths between -2 mm and +3 mm give residuals of 2 mm, although every hole is in its place. The registry tells callers to project such centres onto one plane first.
- **Order:** another order of the same features gives the same feature up to rounding (3e-13 m for five holes on an arc of 80 degrees), and so another `output_digest`.
- **The check on opening** computes the statistics again from the residuals and compares algorithm and parameters with those of the target. The feature and the residuals are not computed again, because the values of the inputs are not at hand there: whether they belong together a replay tells.
- **Algorithm:** copy the points into a contiguous buffer, build a `PointsView`, call the fit. The result is taken over as it is and not made canonical a second time, which could change a last bit. Only the sign of a zero is dropped, because JSON does not keep it.
- **Errors:** `WrongInputKind`, `InputCount`, `InvalidDecl`, `Fit{primitive, code}` with the error of the fit beside it. What the fit itself refuses (centres on one line or in one plane, too short an arc, no convergence) is a fault of the state, with the exit code of a precondition; too few features and features without a centre are a fault of the call.
- **Weights:** the command has no parameter for them, so a call that names them is refused as unknown. A fit through centres counts each centre alike, also when one hole has a hundred points and another has four.
- **Determinism:** D0.
- **Performance budget:** that of the fit inside.
- **Crates:** `fid-construct` (module `elem_fitc`), `fid-construct-cmd` (module `centres`).

## Test fixtures

`fixtures/cons/fitc-boltcircle-v1`: hole pattern and expected circle from `fixtures/cons/make_fitc_fixtures.py`, which solves the fit on its own in 50-digit decimals. CC-BY-4.0.

## Build prompt

> In crate `fid-construct` (pure Rust, f64, no I/O, no `unsafe`), add module `elem_fitc` implementing the `Construction` trait for `construct.fit_centres.ls@1.0.0`. Take one point per input feature in order (centre, point, apex), else `WrongInputKind{index}`; refuse a feature that is there twice; call the fit of `fid-fit` for `circle3`, `line3`, `plane` or `sphere` on these points and return its result, diagnostics and algorithm ID. Add the registry data row `construct.fit_centres@1` (W2, D0) and a spec card. In crate `fid-construct-cmd`, add the command (CLI `fid construct fit-centres`; MCP `construct_fit_centres`) after the pattern of `KRN.CONS.OPS.CMD`, with one event, its check on replay, and the residuals beside the feature. Tests: `fixtures/cons/fitc-boltcircle-v1` against its expected circle and against the direct fit, input-count, wrong-kind and collinear errors, recompute harness, forged events, and a project that is opened again. Acceptance: AC-1..AC-4 of spec node KRN.CONS.ELEM.FITC.

## Open questions

- A residual of a circle in two parts, in its plane and out of it, would name the hole that is off also when the depths differ. It belongs to the fit in `KRN.LSQ.RND`.
- Weighting centres by their uncertainty is a `UNC` question and needs weighted fits in `KRN.LSQ.TRAIT`.
- A constructed set as the input waits for `KRN.CONS.ELEM.SET`. The earlier criterion, that a set gives the same output digest as its members in a list, belongs there, because this algorithm reads nothing but the features and their order.
- Decided 2026-12-15: `primitive` has the names that features have everywhere in a project (`circle3`, `line3`), and not `circle3d`.
- Decided 2026-12-15: the earlier requirement of an error `weights_unsupported` was dropped. The command does not offer weights, and every parameter that a command does not know is refused.
- Maintainer waiver 2026-12-15 (AGENTS rule 1): this page changed in the PR with the code, because it records what the code does.

## Children

_Leaf: none._
