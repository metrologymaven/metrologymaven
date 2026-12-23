---
id: UNC.INST.MPE.CMM.MODEL
title: Uncertainty Model from the datasheet of a CMM
level: 5
parent: UNC.INST.MPE.CMM
kind: task
status: leaf
phase: P1a
size: M
owners: []
claimed_by:
satisfies: [REQ-UNC.INST.MPE.CMM-002, REQ-UNC.INST.MPE.CMM-004]
covers: [SA.UNC.01]
depends_on: [UNC.MODEL.GRAPH, UNC.MODEL.CONTRIB.LIN, UNC.MODEL.CONTRIB.PROD]
side_effect: R1
determinism: D0
cli: [fid unc derive-cmm-model]
mcp: [unc_derive_cmm_model]
journal: []
updated: 2026-12-22
interpretation: provisional
---

# UNC.INST.MPE.CMM.MODEL: Uncertainty Model from the datasheet of a CMM

## Purpose

`unc.derive_cmm_model@1` turns the numbers that everybody has, `1.5 + L/333` um from the datasheet of the CMM, into an Uncertainty Model of a length or a diameter. It is the first model that a person without a budget of their own can make. It is a claim of the maker taken at its word, so it is never better than UEC-1.

## Scope

**In:** the length error E0 as `A`, `A + L/K`, `A + B L/K` or `A + C L`, in either order, with its unit um or mm and with L in mm, also with a name in front; the size error of the single-stylus test for diameters; the repeatability that the caller has seen on the part.

**Out:** form and position, for which a length error says too little; temperature and expansion of the part (`UNC.MODEL.CONTRIB.THERM`); stylus offsets, extensions, probe changes and articulating heads; other instruments; storing and connecting the model.

## Requirements

- **REQ-UNC.INST.MPE.CMM.MODEL-001** When the command gets the length error of a datasheet, the task and a repeatability, the system shall return a valid Uncertainty Model in which the length error grows with the measured value.
- **REQ-UNC.INST.MPE.CMM.MODEL-002** If the text of the length error is not one of the forms with numbers greater than zero, then the command shall be refused, shall say what is wrong with it, and shall show a form that is right.
- **REQ-UNC.INST.MPE.CMM.MODEL-008** If the text of the length error has no unit, or two different ones, then the command shall be refused with an example, and no unit shall be assumed.
- **REQ-UNC.INST.MPE.CMM.MODEL-009** Every answer shall say in millimetres and without an exponent what the length error is at 100 mm, and at 1000 mm if it grows, and the repeatability, and shall raise a doubt if length error, size error or growth is smaller than all but the best machines have, or if repeatability or size error is larger than such a machine has.
- **REQ-UNC.INST.MPE.CMM.MODEL-003** If the task is a diameter and the size error is not given, or it is a length and the size error is given, then the command shall be refused.
- **REQ-UNC.INST.MPE.CMM.MODEL-004** If the repeatability is missing or not greater than zero, then the command shall be refused, and no value shall be suggested.
- **REQ-UNC.INST.MPE.CMM.MODEL-005** The answer shall name each term with its clause and assumption, what is not in the model, and shall show the limit and the standard uncertainty for a length that the caller names.
- **REQ-UNC.INST.MPE.CMM.MODEL-007** If a measured value is negative, or less than half of a nominal one that the file states, or its lower limit is negative without a nominal one and without the value lying more than ten times farther out than the limits, then an evaluation with a length error that grows shall be refused, because the value is then no length and the length error would shrink with it; a length error without growth takes every value. Every evaluation with one that grows shall say that it takes the value for the whole length, because a deviation without a nominal value or a negative limit cannot be told from a short length.
- **REQ-UNC.INST.MPE.CMM.MODEL-006** The command shall store nothing.

## Acceptance criteria

- **AC-1** Given `1.5 + L/333 um`, a length and a repeatability of 0.2 um, then for a measured 300 mm the limit is 2.401 um, and after the calls that the answer names `unc.propagate_auto@1` gives a standard uncertainty of sqrt((2.401/sqrt(3))^2 + 0.2^2) um within 1 %; for a measured 30 mm of another result with the same model it follows the shorter length.
- **AC-2** Given a diameter with a size error of 1.9 um, then that is a second rectangular part.
- **AC-3** Given `1.5+3L/1000 um`, `1,5 + L/333 um`, `1.5 um`, `1.5 um + L/333` and ` 1.5 + L/333  um `, then each is read or refused as REQ-002 says, also in brackets and with a sign for both sides; a decimal comma and a blank inside a number are refused and not read as another number.
- **AC-4** (error path) Given a size error for a length, none for a diameter, no repeatability or an unknown task, then each is refused, and the journal has no new entry.
- **AC-5** Given the answer, then its terms and clauses are those of `mpe-map/cmm-tactile@0.1.0`.
- **AC-7** Given a measured -300 mm, or a deviation of 4 um with the limits -5 um and 5 um, then `value_negative`; given a repeatability or a size error above 1 mm, then `bad_uncertainty`.
- **AC-9** Given `0.2 + L/50000`, then it is refused because the unit is missing; given `0.02 + L/50000 mm`, then the answer says 0.022 mm at 100 mm and has no doubt; given `0.2 + L/50000 um`, then it has one.
- **AC-8** Given `0.0015 + L/333000 um`, then it is refused with a hint at mm, and with mm behind it it is 1.5 um; given a limit for a stylus offset of 150 mm, or two limits in one, then the refusal says so.
- **AC-6** Given the model bound to a result, then no mark holds back a release for a size that is fixed, because none is.

## Design

- **Registry command:** `unc.derive_cmm_model@1` (R1). Parameters: `name`, `e0` (text), `task` (`length` or `diameter`), `u_repeat`, optional `p_size`, `at` (a length to show the numbers for), `source` (the datasheet, at most 200 characters) and `semver`.
- **Model:** `y = v + e (a + v/d) [+ s p]` with `v` the indication, normal with `u_repeat` and mapped to the measured value; `e` the length error as a part of its limit, rectangular from -1 to 1; `s` the same of the size error `p`. `e v/d` is an `unc.op.product@1.0.0`, the sum an `unc.op.linear@1.0.0`. So one model serves every length, and nothing in it is made for one size.
- **Slips in the unit:** a constant part below 0.1 um or above 1 mm, a growth above 100 um for each metre, and a repeatability or size error above 1 mm are refused; a length error below 0.3 um at 100 mm, a growth below 0.1 um for each metre, a size error below 0.2 um, and a repeatability or size error above 0.05 mm raise a doubt [limits unverified]. The result of an evaluation has an advice if its expanded uncertainty of a length is below 0.1 um or below a ten-millionth of the length, whatever way its numbers came in [limits unverified]; it says that this is right for gauge blocks, roughness and lasers.
- **Double counting:** E0 contains errors of probing and a repeatability already. Adding the size error for a diameter and the repeatability on the part is on the safe side, and the answer says so [provisional].
- **Method:** a rectangle that is the largest part makes `unc.propagate_auto@1` use random trials, which is right here.
- **Result:** `model`, `reference`, `model_digest`, `map`, `terms`, `doubts`, `limit` and `u` at `at`, `assumptions`, `interpretation`.
- **Errors:** `bad_e0`, `bad_uncertainty`, `size_error_needed`, `size_error_not_for_a_length`.
- **Crate:** `fid-unc-fit`, module `cmm`.

## Test fixtures

Invented datasheet values in the tests.

## Build prompt

> In crate `fid-unc-fit` add `unc.derive_cmm_model@1` as on this page, wired like `unc.derive_circle_model@1`. Tests AC-1 to AC-6, on a real project where one is needed. No panics, no `unwrap`.

## Open questions

- **A model that was shown for one length** can be used for any other one, and nothing remarks on it. That is right for a length error that grows, and the shown numbers are then those of another length.
- **Refusals without a next step:** `value_differs`, `shape_not_checked`, `not_parallel` and `near_zero` name the fault and not what to do.
- A CMM is checked at its rated conditions. A workshop that is warmer than the datasheet allows has larger errors, and the model cannot know it.
- Whether a diameter from many points deserves the whole size error needs an expert.

## Children

_Leaf: none._
