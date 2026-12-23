---
id: KRN.CONS.OPS.CMD
title: The construction operations as commands
level: 4
parent: KRN.CONS.OPS
kind: task
status: leaf
phase: P1a
size: M
owners: []
claimed_by:
built_in: [fid-construct-cmd]
built_pr: 886
satisfies: [REQ-KRN.CONS.OPS-002, REQ-KRN.CONS.OPS-005]
covers: []
depends_on: [KRN.CONS.OPS.TABLE, KRN.LSQ.CMD, AUTO.SURF.COMPOSE]
side_effect: W2
determinism: D0
cli: [fid construct intersect-elements, fid construct project-element, fid construct offset-element, fid construct midpoint-elements, fid construct symmetry-elements, fid construct bisect-elements]
mcp: [construct_intersect_elements, construct_project_element, construct_offset_element, construct_midpoint_elements, construct_symmetry_elements, construct_bisect_elements]
journal: [construct.intersect_elements@1, construct.project_element@1, construct.offset_element@1, construct.midpoint_elements@1, construct.symmetry_elements@1, construct.bisect_elements@1]
updated: 2026-12-23
---

# KRN.CONS.OPS.CMD: The construction operations as commands

## Purpose

`KRN.CONS.OPS.TABLE` has the six operations, the table of what goes together, and data rows that declare the commands, in a crate that knows neither the bus nor a project. This leaf turns the rows into commands: it finds the features in the project, runs the operation, and puts the new feature into the project together with what it was computed from.

## Scope

**In:** the six commands; their registry definitions; their events; the stored value of a constructed feature; the element type `feature.ellipse`, which no fit makes.
**Out:** the operations and the table (`KRN.CONS.OPS.TABLE` and its siblings); constructions from many elements (`KRN.CONS.ELEM`); values between elements, such as a distance or an angle as a result of its own (`KRN.CONS.REL`); a new construction when an input changes (`CORE.DEP.RECOMP`); uncertainty (`UNC`).

## Requirements

- **REQ-KRN.CONS.OPS.CMD-001** Each command shall take its ID, algorithm IDs, side-effect class and determinism class from its data row, and its named parameters and their choices from the support table.
- **REQ-KRN.CONS.OPS.CMD-002** A command shall take as inputs features in space whose slot in the active stage has a current value, and shall refuse any other element.
- **REQ-KRN.CONS.OPS.CMD-003** When a command is committed, the system shall journal one event with the ID of the command as its type, that holds the algorithm ID, the inputs with the digests of their values in the order in which the algorithm took them, the parameters and their digest, the result and the digest of the exact result.
- **REQ-KRN.CONS.OPS.CMD-004** The command shall create one element of type `feature.<primitive>` whose slot in the active stage is `current` with the digest of the stored value.
- **REQ-KRN.CONS.OPS.CMD-005** If the operation gives no result, then the command shall be refused with the reason and, where the kernel measured one, the angle or distance, and nothing shall be journaled.
- **REQ-KRN.CONS.OPS.CMD-006** If the value of such an event does not have the form of the result of its operation, then the event shall be refused, when it is made and on replay.
- **REQ-KRN.CONS.OPS.CMD-007** When a call names no threshold, the command shall use 1e-9 m, and 1e-6 rad where the angle is the largest that counts as parallel (symmetry) or 1e-3 rad where it is the smallest from a case without a result (the others) and, for a plane and a cylinder or a circle on a plane, the largest tilt that gives a circle, and shall store them like thresholds that were named.
- **REQ-KRN.CONS.OPS.CMD-008** A dry run shall return the event that the call would journal, and journal nothing.
- **REQ-KRN.CONS.OPS.CMD-009** If the sign of a stored direction would decide where the new feature lies and the call does not name a side with `toward`, then the command shall be refused.
- **REQ-KRN.CONS.OPS.CMD-010** If two features are within 0.01 rad of square to each other, then the command shall halve an angle between them only along a direction that the call names with `toward`.
- **REQ-KRN.CONS.OPS.CMD-011** If an operation has a result that nothing in the call tells apart from another one, then the command shall refuse the call and say why.

## Acceptance criteria

- **AC-1** Given the cases of `fixtures/cons/ops-table-v1` whose inputs are features in space, without the 4 that cut a cone and the 2 that cut a cylinder along its axis (28 of 37), then algorithm, feature, order of the inputs, diagnostics and digest of the exact result are those of a direct call of the kernel.
- **AC-2** Given a floor, a ramp with the slope of a 3-4-5 triangle, a point, a circle and a sphere, all fitted to points, then the results of the six commands are those worked out by hand, to 1e-12 m.
- **AC-3** (error path) Given a pair that the table does not have, parallel planes, or an element that is no feature in space, then the call is refused and the journal has no new entry.
- **AC-4** Given `--dry-run`, then the event shown has the same result as the committed call, and the journal has no new entry.
- **AC-5** Given a committed construction, then the feature is there in a later session, can be an input itself, and an undo takes it away.
- **AC-6** Given the same call twice, then digest, feature and diagnostics are the same.
- **AC-7** (error path) Given a value with a right digest and a wrong form (another operation, a missing member, too many inputs, parameters that do not give their digest), then the event is refused.
- **AC-8** Given a floor at z = 0 and `toward` up, then an offset of 5 mm lies at z = 5 mm, whichever way the stored normal points; and given no `toward`, then the call is refused.
- **AC-9** Given two planes that are square to 1e-4 rad either way, then a call with `branch` is refused, and `toward` into the corner gives the plane through the corner for both.
- **AC-10** Given the event of AC-1 as JSON, when it is read again, then the digest of the exact result is computed anew from the stored numbers and agrees, also for a coordinate of -0.0.
- **AC-11** Given a bore of 10 mm and a line 2 mm beside its axis, then `first` and `second` are where the line goes in and comes out on the way along `toward`, whichever way the stored line points. A plane square to the bore cuts a circle, and one with the slope of a 3-4-5 triangle an ellipse with half axes of 6.25 mm and 5 mm.
- **AC-12** (error path) Given a plane within `angular_threshold` of parallel to the axis of a cylinder, or any cut of a cone, then the call is refused and says so. The same holds for a plane that is more than 1e-3 rad from square to a cylinder while `angular_threshold` would make a circle of the cut, and for a circle that is projected onto a plane more than 1e-3 rad from parallel to it.

## Design

- **Parameters:** `inputs`, a list of features, and `name`; as options `parent`, `id`, `angular_threshold` and `distance_threshold`; and the named parameters of the operation: `branch` (which of two results), `rule` (lines that do not meet), `allow_intersecting`, `distance`, `variant` (along the axis or by the radius), and `toward` (which side is meant). The description of `inputs` lists the kinds that go together, taken from the table, without those that no element has yet.
- **Default thresholds:** the kernel asks for them, and `COMMON_PARAMS` marks them as required. A person at a terminal has no good answer, so the commands have defaults. Near a case without a result, noise in the inputs grows by one over the angle: at 1e-3 rad, 1 um in a plane moves the line in which it meets another by about 1 mm, and at 1e-6 rad by 1 m. So 1e-3 rad is the smallest angle unless the call names a smaller one. 1e-9 m is far below what a machine can measure. The defaults keep out results that are worthless for any part. A threshold that suits the uncertainty of the inputs has to be named.
- **Symmetry is the other way round:** there the thresholds are limits that the features may not exceed. Two fitted planes are hardly ever parallel to 1e-6 rad, so a call has to say how far apart is still parallel, or set `allow_intersecting`. The schema says so. The same holds for the intersection of two circles, whose planes have to be one: there the two thresholds are the largest angle and the largest distance between the planes. A refusal names the angle between the features and the limit.
- **Features in a plane** (`line2`, `circle2`) are refused. Their numbers are coordinates in a plane of their own, `frame` in their value. The kernel compares such numbers as they are, which is right for two features with one plane and silently wrong for any others.
- **The same element twice** is refused, as in the other commands: it is a wrong pick that would look like a result. Two elements in the same place are taken.
- **Order of the inputs:** the kernel may swap them. `inputs` in the value has its order, each with the role that it had, and `swapped` says whether that is another order than in the call.
- **Side:** the sign of a stored direction carries no meaning. The kernel decides it from the components (REQ-KRN.LSQ.TRAIT-007), so for some directions noise decides which way it points, and one part measured twice could have an offset of 5 mm on opposite sides. So the caller names the side with a direction, `toward`: `distance` is positive toward it, and the first branch is the one that comes first on the way. It is required wherever a stored direction would decide, and refused where none does. A projection lies in the same place from both sides, so there it is an option: with it the value has a `signed_distance`, without it a `distance` that has no sign. A direction within 0.1 rad of square to the stored one names no side and is refused.
- **Bisectors:** two lines or planes have two, and `branch` names one by its angle. Near square, noise decides which angle is the acute one, so there the call has to name a direction along which the bisector runs. It may do so always, instead of `branch`. A direction that lies about equally near to both is refused. A symmetry with `allow_intersecting` is the acute bisector, and is refused near square.
- **Cylinders and cones:** a line and a cylinder have two points, which `toward` orders as for a sphere. A plane across a cylinder gives a circle, if it is square to the axis within `angular_threshold`, or else an ellipse. The kernel has one threshold for this limit and for the smallest angle from parallel. A caller who raises it for the second must not get a circle from a slanted cut, so the command refuses a circle from more than 1e-3 rad off square, where the long half axis is 0.5 ppm longer than the radius, and names the threshold that gives the ellipse. `diagnostics.angle_to_normal` has the angle for the circle and for the ellipse. Around 1e-3 rad, noise decides between the two; their numbers are then the same to 0.5 ppm, but a command that takes only one of the kinds will see the difference. The projection of a circle onto a plane has the same two limits in the kernel and the same refusal. A plane along the axis gives two lines. The kernel orders them by stored directions, and no direction along the cylinder tells them apart, so the command refuses (REQ-011). The two cuts of a cone are in the table and wait: a line meets a cone twice, and the table does not say yet which stored direction orders the points; and a plane nearly square to a cone gives a circle around the axis, whose centre is off by up to 50 um at 1e-3 rad, 50 mm below the apex of a cone of 90 degrees.
- **Offset of a line:** it moves by `distance` along the second feature, so at a slant it comes to lie nearer than that. A line that would move along itself is refused.
- **Value:** `{algorithm, diagnostics, feature, inputs, output_digest, params, params_digest, reversed, swapped}`. `params` has `toward` and the named values as the call gave them. `reversed` says that the stored direction points the other way, so that the kernel got the other sign of `distance` or the other `branch`, or the signed distance of a projection got the other sign. A choice is stored by its name, not by the number that the kernel has for it. `feature` has the form that a fitted feature has (`fid_fit_cmd::shape`), and the value has the same kind, so `project.show_value@1` shows both.
- **Result:** the value without the parameters, with `element` and `digest`.
- **Digests:** as in `KRN.LSQ.CMD`: `digest` is that of the stored value. `output_digest` is that of the canonical bytes of the kernel, which keep every bit. `params_digest` is that of `params` as it stands in the value, so that it can be checked without the kernel; the digest in `fid_construct::ConstructParams` is another one.
- **Event:** its type is the ID of the command, as REQ-KRN.CONS.OPS-005 has it. The stage stands in the event and in the slot of the element.
- **A doubt goes on** (2026-12-23, all commands of this crate that take features). An input whose fit is `not proven to be the best one` has these words in the member `optimum` of its entry in `inputs`; an input that was made from such a feature says `made from a feature that is not proven to be the best one`. No other input has the member, so a value without a doubt is as before. The words are those at the time of the call; `shape::doubt(value)` reads them from the value of any feature, fitted or constructed, for a report or a GD&T result. The result of the command has a line for each such input in `warnings`, which `fid` shows as `warning: ...`. Two kinds of fits count as no doubt although their own `optimum` says `not proven`: least squares, where a circle or a cylinder never has a proof, and one that is proven to a hundredth of its form [unverified limit].
- **Check of the value** (module `shape`): the exact members, an algorithm of this operation, a feature in space with the right numbers, one to three inputs, known diagnostics with possible numbers, the digest of the parameters, and the digest of the exact result, made again from the stored feature (`ConstructedElement::restored`). It does not construct again and does not ask the table, because a later version of an algorithm must not make a project unreadable. A forger who computes the digests too can still write other numbers; a replay (`TRUST.REPLAY.RUN`) finds those.
- **Errors:** `validation/schema` for a pair that is not in the table and for a parameter that is missing, wrong or of no use to the algorithm; `validation/bad_reference` for an element that is no feature; `precondition/false` for features that have no such result, with the gap where the kernel gives one; `internal/handler_failed` for a failure of the computation itself.
- **Crate:** `fid-construct-cmd` (layer engine). It uses `fid-fit-cmd` for the form of a feature and for the schemas of its numbers.

## Test fixtures

`fixtures/cons/ops-table-v1`, which belongs to `KRN.CONS.OPS.TABLE`.

## Build prompt

> Create crate `fid-construct-cmd` (layer engine) with the handlers and definitions of the six construction commands. Read command ID, algorithm IDs and classes from `fid_construct::ops_table::command_rows()` and the named parameters from `SUPPORT`. Find each input through its slot in the active stage, refuse features in a plane, run `ops_table::construct_toward`, and emit one event of the type of the command's ID with the value described in the design. Register the events and the type `feature.ellipse` with the element tree in `fid-compose`, and keep the values by digest. Map errors to bus errors as in the design. Tests: AC-1, AC-7 and AC-8 in `fid-construct-cmd`; AC-2..AC-6 in `fid-compose` on a real project. Constraints: CONSTITUTION C1, C3, §8.

## Open questions

- **Maintainer waiver of AGENTS rule 1, 2026-12-15:** this page and its code are one change, because the page records what the code does and nothing else depends on it yet.
- AC-5 of `KRN.CONS.OPS.TABLE` asks for a replay in exact mode. AC-6 here shows that an operation repeats itself. The replay itself needs `TRUST.REPLAY.RUN`.
- A constructed feature does not follow its inputs: nothing marks it outdated when they change. The value names the inputs with their digests, so it can be found out. No command changes a feature yet.
- The limit of 0.01 rad from square is fixed (`MIN_FROM_SQUARE`). It suits parts of some millimetres with noise of some micrometres. Once inputs carry an uncertainty, the limit should come from that.
- Two features in the same plane could be taken once the commands compare their `frame`.
- The cuts of a cone (REQ-011). For the line, `toward` would have to order the points as for a cylinder. For the plane, the algorithm should say how far its circle is from the ellipse.
- A plane along a cylinder: a direction across the axis, in the plane, would name one of the two lines.
- The angle between two planes and the distance of a point from a plane stand in `diagnostics` of a construction. A command that gives them without a new element belongs to `KRN.CONS.REL`.

## Children

_Leaf: none._
