---
id: UNC.PROP.STACK
title: Tolerance stack by worst case, root sum of squares and trials
level: 3
parent: UNC.PROP
kind: task
status: leaf
phase: P1b
size: M
owners: []
claimed_by:
satisfies: [REQ-UNC.PROP-010]
covers: []
depends_on: [UNC.MODEL.DIST]
side_effect: R1
determinism: D0
cli: [fid unc compute-stack]
mcp: [unc_compute_stack]
journal: []
updated: 2026-12-23
interpretation: provisional
---

# UNC.PROP.STACK: Tolerance stack by worst case, root sum of squares and trials

## Purpose

`unc.compute_stack@1` adds up a chain of dimensions with their tolerances, such as the gap that is left between parts, and shows the three usual answers side by side: what can happen at worst, the root sum of squares, and random trials. It says what each of them assumes, because they differ by a factor of two and more and people pick the one they like.

## Scope

**In:** a chain of lengths that are added or subtracted, each with a nominal value and two deviations; a normal or a rectangular distribution for each; limits of the sum and how often it lies outside them; which dimension matters most.

**Out:** geometric tolerances and three-dimensional chains; correlated dimensions; angles; a chain from the features or the plan of a project; cost and allocation of tolerances; storing anything.

## Requirements

- **REQ-UNC.PROP.STACK-001** When the command gets a chain, the system shall return the nominal sum, the middle, and the lowest and highest value by worst case, by root sum of squares and by trials.
- **REQ-UNC.PROP.STACK-002** The answer shall say what each method assumes, and that only the worst case holds without an assumption about the production.
- **REQ-UNC.PROP.STACK-003** When limits are given, the system shall return for each method whether its range is within them, and the fraction of the trials outside; if no trial or every trial is outside, then the answer shall give the bound that the number of trials allows, and not a certainty.
- **REQ-UNC.PROP.STACK-007** If a limit is so close to an end of the trials that another seed could say otherwise, then the answer shall say that and no verdict.
- **REQ-UNC.PROP.STACK-004** The answer shall have the part of each dimension in the worst case and in the variance.
- **REQ-UNC.PROP.STACK-005** If a line of the chain cannot be read, a lower deviation is above the upper one, or a name occurs twice, then the command shall be refused with the number of the line.
- **REQ-UNC.PROP.STACK-006** The same call shall give the same answer, and the command shall store nothing and shall stop when it is cancelled.

## Acceptance criteria

- **AC-1** Given `+ housing 50 +0.2 -0; - ring 20 +-0.1; - shaft 29.5 +-0.1` in mm, then the nominal is 0.5, the middle 0.6, the worst case 0.3 to 0.9 and the root sum of squares 0.6 +- 0.1 sqrt(3).
- **AC-2** Given normal dimensions with three standard deviations to the tolerance, then the range of the trials for 99.73 % agrees with the root sum of squares within 2 %; given one rectangular dimension alone, then its range is 99.73 % of the tolerance and not the whole.
- **AC-3** Given limits that a sum of normal dimensions exceeds in 2.275 % of the cases on one side, then the trials find it within four standard errors; given limits far away, then the answer has the bound 3 / trials and no zero.
- **AC-6** Given limits that are the ends of the worst case, in every unit, then the worst case is within them; given the end of the root sum of squares as the limit, then the trials give no verdict; given tolerances of 20 um in m, then the table shows them.
- **AC-4** (error path) Given a decimal comma, a missing tolerance, `+0.1 +0.2`, a name twice, more than 50 dimensions or limits in the wrong order, then each is refused, with the line where there is one.
- **AC-5** Given the same call twice, then the answers are the same to the last bit; given another seed, then the trials differ.

## Design

- **Registry command:** `unc.compute_stack@1` (R1). Parameters: `chain`, `unit` (`mm`, `um`, `m`, `in`), optional `lower`, `upper` (texts in `unit`), `distribution` (`normal`, the default, or `rectangular`), `trials` (10 000 to 1 000 000, by default 100 000) and `seed` (by default 1).
- **A line** is `<+ or -> <name> <nominal> <deviations> [normal|rectangular]`, the name starting with a letter and without a sign for a product, `/` or `=`, so that `1 500` is no name and nominal and `2*a` no name for twice a dimension; the two deviations can stand in either order if zero is not outside them, and with a stroke between them; lines being separated by `;` or a new line. The deviations are `+-T` or two signed numbers, the larger first. A word at the end goes before `distribution`.
- **Assumptions:** normal means that the middle of the tolerance is the mean and its half width three standard deviations; parts outside are not sorted out. All dimensions are independent.
- **Root sum of squares:** the middle plus and minus the root of the sum of the squared half widths, whatever the distributions are.
- **Limits** that are met up to the rounding of binary numbers are met.
- **Table:** enough decimals for three digits of the smallest tolerance and for every digit of the call, with the limits above the ranges, and one more where what is beyond a limit would look like it.
- **Number in a refusal:** that of the line if the chain has several lines, as in a file, and else that of the dimension.
- **Trials:** the range between the 0.135 % and the 99.865 % point of the sums, by order statistics.
- **Result:** numbers in metres, and `printout`, a table in the unit of the call, which `fid` prints (`UNC.UEC.BUDGET`).
- **Errors:** `bad_line{number}`, `name_twice`, `too_many`, `bad_limits`.
- **Crate:** `fid-kunc`, module `stack`, for the numbers; `fid-unc-fit`, module `stack`, for the command.

## Test fixtures

Made in the tests.

## Build prompt

> Implement `unc.compute_stack@1` as on this page: the numbers in `fid-kunc`, the command in `fid-unc-fit`. Tests AC-1 to AC-5. No panics, no `unwrap`.

## Open questions

- A chain should be able to take its dimensions from the plan of a project, and measured values with their uncertainties.

## Children

_Leaf: none._
