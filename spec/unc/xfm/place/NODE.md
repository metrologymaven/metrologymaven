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
updated: 2026-12-23
interpretation: provisional
---

# UNC.XFM.PLACE: Uncertainty Model of the deviation at one place of a scan

## Purpose

`unc.derive_place_model@1` makes the Uncertainty Model of a deviation along the surface normal at one place of a scan, such as a comparison point. A person states how noisy the scan is there and how well the steps are known that placed it. The command works out how a shift and a turn reach this place, which is what people leave out most often: far from the centre of the alignment a small turn is the largest part.

## Scope

**In:** the deviation along the normal at a place that is given with its normal; the stated uncertainty of the alignment and of one registration before it, as standard uncertainties of shift and turn about three axes, each at a centre of its own; the noise of the scan at the place; the errors of the scanner over its volume and of the surface, if somebody states them.

**Out:** working out the uncertainty of an alignment (`UNC.XFM.TCOV`); taking anything from the residuals of a fit; a full covariance matrix (`UNC.XFM.APPLY`); all points of a comparison at once; a verdict for a whole colour map, whose points share errors; deviations along another direction; more than one registration.

## Requirements

- **REQ-UNC.XFM.PLACE-001** When the command gets a place with its normal, the noise there and the uncertainty of the alignment, the system shall return a valid Uncertainty Model of the deviation, with one input for the noise and one for each shift and turn that reaches the place.
- **REQ-UNC.XFM.PLACE-002** If the noise or the uncertainty of the alignment is not given, or it is not said whether there was a registration, then the command shall be refused, shall not take it for zero, and shall say where a person finds the numbers with an example that can be typed.
- **REQ-UNC.XFM.PLACE-003** If all parts of the uncertainty of a step are zero, one is negative, a length is above 10 mm or a turn above 2 degrees, the noise is not greater than zero, or no stated part of a step reaches the place, then the command shall be refused. If some are zero, then the answer shall name them as stated to be exactly known.
- **REQ-UNC.XFM.PLACE-004** If a turn is so large for the distance from its centre that the deviation does not follow it in a straight line, all steps together, then the command shall be refused.
- **REQ-UNC.XFM.PLACE-005** The answer shall have the part of each error beside the whole, what the model takes for granted, shall name the errors of scanner and surface as not in the model if they were not stated, shall name the place with its normal, scan, alignment and the centre of each step with its distance from the place, shall say that shift and turn from fewer than ten repetitions make the uncertainty too small, and shall say that a part of a step below 0.1 um is what placing the same scans again gives.
- **REQ-UNC.XFM.PLACE-006** The command shall store nothing.
- **REQ-UNC.XFM.PLACE-007** The model shall be made for one named scan and one named alignment, and every evaluation with it shall say that it is out of date after a new scan or a new alignment, and so shall the answers that attach, explain or decide with an uncertainty from it.
- **REQ-UNC.XFM.PLACE-008** If the model would be bound to several characteristics, or to another one than before, then the binding shall be refused, because a turn counts more the farther a place is from the centre.
- **REQ-UNC.XFM.PLACE-009** The uncertainty of a place shall lead to no verdict under any decision rule and to no probability or risk, whether the program is released or not and whatever other uncertainty is declared or attached, if an uncertainty of this result was ever calculated for a place, or if none was calculated for this result and a model for a place was ever bound to the characteristic or took its value (D-130, which comes with the scan nodes).

## Acceptance criteria

- **AC-1** Given a place 200 mm beside the centre with the normal upwards, a noise of 10 um, a shift of 5 um along each axis and a turn of 50 urad about each, then the alignment has sqrt(5^2 + 10^2) um and the whole 15 um, and after the calls that the answer names `unc.propagate_auto@1` reports it for the measured deviation, with the advice of REQ-007; given a registration, a scanner and a surface as well, then all add up in squares.
- **AC-2** Given a registration and an alignment that shift and turn the part at random as whole rotations, for a tilted normal and a place away from both centres, then the spread of 10 000 deviations agrees with the model within 3 %, and the interval of two standard uncertainties holds the true deviation in 95.45 % of them within four standard deviations of the count.
- **AC-3** (error path) Given no noise, no shift, no turn, or nothing about a registration, then `noise_not_stated`, `alignment_not_stated` or `registration_not_stated` with an example; given values for a registration that is `none`, then `registration_unclear`; given all zero, a negative one, a length above 10 mm, a normal of length zero or a noise of zero, then each is refused with its reason.
- **AC-4** (error path) Given a turn of 20 mrad and a place 200 mm from the centre along the normal, where a turn has no effect of the first order, then `not_linear`, also for the registration.
- **AC-6** (error path) Given an alignment that is stated as exact in the shift along the normal and in the turns that reach the place, then `does_not_reach`; given two steps that are each at 72 % of the limit of the second order, then `not_linear`.
- **AC-7** Given a model for one place, then binding it to two characteristics or to a second one later is `one_place_only`; given it attached in a program that is released, then `decide.evaluate_rule@1` is `NOT_DECIDABLE` with `sampled_only` under simple acceptance, the default of ISO 14253-1 and a guard band, also after a declaration, and the answers say what the number belongs to.
- **AC-8** Given a place whose uncertainty was never attached and a declared one, a second scan of it, or another model that is bound and attached afterwards, then no rule gives a verdict; given a result with an attached evaluation of a probe, then it is decided, whatever is bound before or after it; given the model of a probe bound after a scan that was not attached, then the scan stays undecided.
- **AC-5** Given any call, then the journal has no new entry; given another scan, another alignment, another place or other steps with the same numbers in the model, then the model has another digest.

## Design

- **Registry command:** `unc.derive_place_model@1` (R1). Parameters: `name`, `scan`, `alignment` (names or IDs), `place`, `normal`, `u_noise`, `centre`, `shift`, `turn`, `registration` (`none` or `stated`), with `registration_centre`, `registration_shift` and `registration_turn`, optional `u_scanner`, `u_surface` and `semver`. Places, centres and shifts are three lengths, turns three angles, `normal` three numbers of any length, all along the axes of the frame of the nominal geometry.
- **What the uncertainties mean:** all are standard uncertainties. `u_noise` is that of the deviation at the place from the scan alone, for example the scatter of the points about the local surface; it is not divided by a number of points. An error limit of a datasheet is divided by the root of 3 first, which is the caller's to do. Shift and turn are those of the pose about the axes at the centre, where they are taken as independent. For a best fit that is about the centre of the points that were aligned.
- **Calculation:** with `n` the unit normal and `q = place - centre`, the deviation changes by `n . s + (q x n) . r` for a small shift `s` and turn `r`; the steps add up in squares.
- **Model:** `unc.op.linear@1.0.0` with `noise` (mapped to the measured value), `scanner`, `surface`, `shift_x` to `turn_z` and `registration_shift_x` to `registration_turn_z`. Parts whose factor is only a rounding are left out. The kinds `pose_shift` and `pose_turn` are what an evaluation recognises for REQ-007. The names of scan and alignment are in the digest of the source.
- **Best fits to surfaces** link shift and turn. For three faces of a box the reader's trials gave a part of the alignment up to 26 % larger than this model; the answer says so. A full covariance needs `UNC.XFM.TCOV`.
- **Several registrations** one after the other are added in squares by the caller first.
- **Straight line:** a turn `r` moves the place by about `|q| r^2 / 2` besides; that may be a tenth of the whole uncertainty [limit provisional].
- **Decision:** none. A statement from a model with an input of these kinds has the mark `sampled_only` (`UNC.UEC.STMT`), which holds back a release and which `UNC.DEC.EVAL` answers with `NOT_DECIDABLE(sampled_only)`, before the reason `kernel_unreleased`. It goes before a declared uncertainty. An evaluation that is attached to a result says what that result is of, and later bindings change nothing about it. For a result without one, `UNC.DEC` asks the whole history of the bindings and not the last one, which may be for the next result. So a characteristic can be measured with a probe and scanned in any order. A result with a certificate only is held back once the characteristic had a model for a place, until it is evaluated with the model of its own measurement.
- **Result:** `model`, `reference`, `model_digest`, `map`, `u_noise`, `u_scanner`, `u_surface`, `u_registration`, `u_alignment`, `u_deviation`, `lever`, `registration_lever`, `assumptions`, `doubts`, `interpretation`.
- **Errors:** `noise_not_stated`, `alignment_not_stated`, `registration_not_stated`, `registration_unclear`, `bad_uncertainty`, `bad_normal`, `centre_not_stated`, `does_not_reach`, `not_linear`.
- **Crate:** `fid-unc-fit`, module `place`; the numbers in `fid_kunc::contrib::pair`.

## Test fixtures

Made in the tests, with a fixed seed.

## Build prompt

> In crate `fid-unc-fit` add `unc.derive_place_model@1` as on this page, wired like `unc.derive_circle_model@1`. Tests AC-1 to AC-8, AC-1 on a real project. No panics, no `unwrap`.

## Open questions

- **The project cannot tell that a model bound by hand is out of date,** because the result of a file does not say which scan and alignment it is of. So every evaluation says it (REQ-007). A command that states the uncertainty for the points of one stored comparison can compare the digests and refuse.
- **Few repetitions** make the interval too narrow: with a coverage factor of 2 it holds 82 % for 3, 88 % for 5 and 92 % for 10 repetitions (Student distribution). The answer says so. Asking for their number and using a t distribution would be better.
- **A number that somebody declares without a place model** is not known to be of a scan, so a decision follows from it as for any other result of a file.
- **A scan that somebody evaluates and attaches with the model of a probe,** without its place model ever having been attached, counts as measured with the probe. The project knows only what it is told; the warning says not to do it, and so does the one beside the decision about a result of a characteristic that was scanned as well.
- **A new version of a model for the same place** can be bound to another characteristic; its advice names the place only as one place.
- **A value calculated from the value of a place** is another characteristic. With a declared uncertainty it is decided like any other.
- **No fix is listed** for a result that is held back because nothing says what it is of: the way out is wrong for a scan, so it stands in the warning with that condition and not in `fixes`, where a program could take it.
- **Neighbouring points of one scan share errors** of the scanner that a scatter does not show. They belong into `u_scanner`.
- **On a curved surface** a shift along the surface changes the deviation by about `s^2 / (2 radius)`, which is left out.

## Children

_Leaf: none._
