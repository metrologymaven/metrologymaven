---
id: KRN.LSQ.CMD
title: The least-squares fits as commands
level: 3
parent: KRN.LSQ
kind: task
status: leaf
phase: P0
size: M
owners: []
claimed_by:
built_in: [fid-fit-cmd]
built_pr: 882
satisfies: [REQ-KRN.LSQ-010]
covers: []
depends_on: [KRN.LSQ.LIN, KRN.LSQ.RND, GEO.TYPES.GIVEN, AUTO.SURF.COMPOSE]
side_effect: W2
determinism: D0
cli: [fid fit ls-point, fid fit ls-line2, fid fit ls-line3, fid fit ls-plane, fid fit ls-circle2, fid fit ls-circle3, fid fit ls-sphere]
mcp: [fit_ls_point, fit_ls_line2, fit_ls_line3, fit_ls_plane, fit_ls_circle2, fit_ls_circle3, fit_ls_sphere]
journal: [FeatureFitted]
updated: 2026-12-15
---

# KRN.LSQ.CMD: The least-squares fits as commands

## Purpose

`KRN.LSQ.LIN` and `KRN.LSQ.RND` have the fits, and data rows that declare their commands, in a crate that knows neither the bus nor a project. This leaf turns the rows into commands: it finds the points in the project, runs the fit, and puts the feature into the project together with what it was computed from.

## Scope

**In:** the seven commands `fit.ls_point@1`, `fit.ls_line2@1`, `fit.ls_line3@1`, `fit.ls_plane@1`, `fit.ls_circle2@1`, `fit.ls_circle3@1`, `fit.ls_sphere@1`; their registry definitions; the element types `feature.<primitive>`; the event `FeatureFitted`; the stored value of a fitted feature.
**Out:** the fits (`KRN.LSQ.LIN`, `KRN.LSQ.RND`); cylinder, cone and ellipse (`KRN.LSQ.AXIS`, `KRN.LSQ.PLAN2D`); minimum-zone and envelope fits (`KRN.MZ`, `KRN.ENV`); outlier policies (`KRN.OUT`); a new fit of a feature that exists when its points change (`CORE.DEP.RECOMP`); uncertainty (`UNC`).

## Requirements

- **REQ-KRN.LSQ.CMD-001** Each command shall take its ID, algorithm ID, side-effect class and determinism class from the data row of its fit.
- **REQ-KRN.LSQ.CMD-002** A command shall fit the point set that the slot of the element names in the active stage, and shall be refused when that slot has no current value.
- **REQ-KRN.LSQ.CMD-003** When a command is committed, the system shall journal one `FeatureFitted` event that holds the algorithm ID, the parameters and their digest, the element and the digest of its points, the seed, the result and the digest of the exact result.
- **REQ-KRN.LSQ.CMD-004** The command shall create one element of type `feature.<primitive>` whose slot in the active stage is `current` with the digest of the stored value.
- **REQ-KRN.LSQ.CMD-005** If the fit gives no result, then the command shall be refused with the code of the fit error and nothing shall be journaled.
- **REQ-KRN.LSQ.CMD-006** A dry run shall return the event that the call would journal, and journal nothing.
- **REQ-KRN.LSQ.CMD-007** The result of a `line2` or `circle2` shall hold the origin and the two unit vectors of the coordinates that its numbers are in.
- **REQ-KRN.LSQ.CMD-008** If the value of a `FeatureFitted` event does not have the form of the result of a fit, then the event shall be refused, when it is made and on replay.
- **REQ-KRN.LSQ.CMD-009** The result of a `line2` or `circle2` shall hold the smallest and the largest signed distance of the points from the projection plane.
- **REQ-KRN.LSQ.CMD-010** If a call of `fit.ls_line2@1` or `fit.ls_circle2@1` does not name the normal of the projection plane, then it shall be refused.
- **REQ-KRN.LSQ.CMD-011** The result schema of each command shall say what a residual of its fit is, with the meaning of its sign.

## Acceptance criteria

- **AC-1** Given the cases of `fixtures/fit/lin-synth-v1`, when their points are stored in a project, the project is closed and opened again, and the commands run, then every result has the digest of the reference.
- **AC-2** Given the cases of `fixtures/fit/rnd-partial-v1` that need no other parameter, then centre and radius agree with the reference to 1e-9, relative.
- **AC-3** (error path) Given the cases that the reference refuses, then the call fails with the same code and the journal has no new entry.
- **AC-4** Given `--dry-run`, then the event shown has the same feature, statistics and digest of the exact result as the committed call, and the journal has no new entry.
- **AC-5** Given a committed fit, then the feature is there in a later session, and an undo takes it away.
- **AC-6** Given the same call twice, then digest, feature, statistics and diagnostics are the same.
- **AC-7** (error path) Given another active stage, or an element that is no point set, then the call is refused.
- **AC-8** Given the stored value of each of the seven fits, when the result of the kernel is put together from it again, then the digest of its exact encoding is `output_digest`.
- **AC-9** (error path) Given a value with a right digest and a wrong form (a missing residual, another member, a feature of another kind, statistics that are not those of the residuals), then the event is refused.
- **AC-10** Given points on a circle that is tilted against the projection plane, then `off_plane` shows the tilt; and given no normal, then the call is refused.

## Design

- **Parameters:** `element` and `name`, and as options `parent` and `id`; `direction` for the lines and the plane; `plane_normal`, which is required, and `plane_point` for `line2` and `circle2`; `radius` for the circles and the sphere. Thresholds and solver limits have the defaults of the algorithm. They stand in the stored value. A given length or component is at most 1e6 in size.
- **Sign of a given direction:** it does not count. The kernel decides the sign from the components (REQ-KRN.LSQ.TRAIT-007), so that a fit and the same fit with the opposite normal have the same bits. Residuals, `frame` and `off_plane` follow the direction of the result, and the schemas say so.
- **Poor fits:** the command does not judge a fit. A fixed radius far from the data, or a plane that does not suit the points, gives a result whose `rms` and `off_plane` show it. A limit for `off_plane` would be wrong: the points on the wall of a deep hole are far from the plane by intention.
- **Result:** `{element, digest, algorithm, feature, stats, diagnostics, output_digest}`, for a fit in a plane also `frame` and `off_plane`. The residuals and the parameters are in the stored value only, because there is a residual for each point.
- **Frame:** the numbers of a `line2` and a `circle2` are coordinates in the projection plane. `frame: {origin, u, v}` stands in the value and in the result, so that `[a, b]` can be placed in space as `origin + a u + b v`.
- **Two digests:** `digest` is that of the stored value, whose numbers are JSON. `output_digest` is that of `fid_fit::contract::encode`, which keeps every bit of each number and is what the fixtures and a replay compare. JSON has no -0, which is the only difference between the two.
- **Check of the value** (module `shape`): the exact members, the number of coordinates for each kind, one residual for each point, the largest and the smallest residual, and the digest of the parameters. It does not fit again, because a later version of an algorithm must not make a project unreadable. So a forger who keeps the form can still write other numbers; `output_digest` and a replay (`TRUST.REPLAY.RUN`) find those.
- **Stage:** it stands in the event and in the slot of the element, not in the value.
- **Event:** the entry of the journal names the command `fit.ls_<primitive>@1`, which is what REQ-KRN.LSQ-010 calls the event of the fit. Inside it stands one domain event, whose type is the same for all fits, because the element tree reads them all in the same way.
- **Errors:** `validation/schema` for a parameter out of range, `validation/bad_reference` for an element that is no point set, `precondition/false` for points that do not determine the feature, `internal/handler_failed` for a failure of the computation itself, each with the code of `FitError` in the text.
- **Crate:** `fid-fit-cmd` (layer engine). `fid-geo-cmd` module `valued` has what point sets and features share: an element that comes with its value in one event.

## Test fixtures

`fixtures/fit/lin-synth-v1` and `fixtures/fit/rnd-partial-v1`, which belong to the fit leaves.

## Build prompt

> Create crate `fid-fit-cmd` (layer engine) with the handlers and definitions of the seven least-squares commands. Read command ID, algorithm ID and classes from `fid_fit::ls_lin::command_rows()` and `fid_fit::ls_rnd::command_rows()`. Find the point set through the slot of the element in the active stage, run the fit through the trait `Fit`, and emit one `FeatureFitted` event with the value described in the design. Register the element types and the event with the element tree in `fid-compose`, and keep the values by digest. Map fit errors to bus errors as in the design. Tests: AC-1..AC-7 and AC-10 in `fid-compose`, with the fixtures of the fit leaves; AC-8..AC-10 in `fid-fit-cmd`. Constraints: CONSTITUTION C1, C3, §8.

## Open questions

- **Maintainer waiver of AGENTS rule 1, 2026-12-15:** this page and its code are one change, because the page records what the code does and nothing else depends on it yet.
- AC-5 of `KRN.LSQ.LIN` and AC-6 of `KRN.LSQ.RND` ask for a replay in exact mode. AC-6 here shows that the fit repeats itself. The replay itself needs `TRUST.REPLAY.RUN`.
- `fid_fit::ls_lin::off_plane` is new in the kernel crate, next to `projection_frame`, because every number comes from the kernel (CONSTITUTION C1).
- On the command line a number without a unit needs the unit `1`: `--plane-normal "0 1"`. Whether `fid` should take `0` there is a question for `AUTO.CLI`.
- A feature does not follow its points: nothing marks it outdated when they change. No command changes a point set yet.
- The list `command.algorithms` in the header of an entry has only what the bus itself applied (unit conversions). The algorithm of the fit stands in the event. Whether the bus should add the algorithms of the command's definition is a question for `CORE.JRN.ENTRY`.
- **The height of a plane, and older values (2026-12-23).** Until this date a call with `plane_normal` and without `plane_point` took the plane through the origin, and the centre of an ellipse, a slot or a rectangle lay there, wherever the points were; `export.cad_step@1` did the same with a circle and a line. Now that plane is at the height of the points, half way between the lowest and the highest along the normal; the algorithms of the kernel and their versions are the same and get that point as a parameter, which the value records. A named `plane_point` is kept. A plane more than the form (at least 10 um [unverified limit]) from all points, and points spread along the normal by more than that, are said in `warnings`. A value has the member `rules` since then. One without it is older and is read as it was recorded; `warnings` of `project.show_value@1` and the inputs of constructions say so where its plane went through the origin away from its points, and for a cylinder of up to 200 points without a held axis, for which nobody looked for others.

## Children

_Leaf: none._
