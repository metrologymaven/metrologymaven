---
id: UNC.MODEL.CONTRIB.LIN
title: Weighted sum of a budget
level: 4
parent: UNC.MODEL.CONTRIB
kind: task
status: leaf
phase: P1a
size: S
owners: []
claimed_by:
built_in: [fid-kunc]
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

# UNC.MODEL.CONTRIB.LIN: Weighted sum of a budget

## Purpose

The operator `unc.op.linear@1.0.0`, `y = c_1 x_1 + ... + c_n x_n`. It joins a measured value and the deviations of the contributors into the quantity that is reported. Without it a model could only pass one input to its output, so no budget could be calculated.

## Scope

**In:** the operator with units, derivatives, spec card and reference values; the three shipped operators as algorithms for the kernel table; the table `unc-operators@1` that says which operators hold a size and which correct the value (D-089).

**Out:** products (`UNC.MODEL.CONTRIB.PROD`) and other functions of inputs; correlation between inputs, which only the model declares (`UNC.MODEL.GRAPH`); the registration in the kernel table (`KRN.MAN.ASM`).

## Requirements

- **REQ-UNC.MODEL.CONTRIB.LIN-001** The operator shall return the sum of the products of 1 to 64 factors and values within 2.001 * 2^-53 times the sum of the sizes of the products.
- **REQ-UNC.MODEL.CONTRIB.LIN-002** If there is not exactly one value for each term, then the operator shall fail with `input_count` and shall not read a missing value as zero.
- **REQ-UNC.MODEL.CONTRIB.LIN-003** If a factor is zero or not finite, a port name is there twice, or a unit is not known, then the parameters shall be refused with the reason.
- **REQ-UNC.MODEL.CONTRIB.LIN-004** If the ports of a node differ from the terms in name, order or unit, or its output is not in the unit of the result, then a propagation shall be refused with `operator_ports` before anything is evaluated.
- **REQ-UNC.MODEL.CONTRIB.LIN-005** The table of operators shall say for each shipped operator whether it holds a size and whether it corrects the value, and an operator that is not in it shall count as doing both.

## Acceptance criteria

- **AC-1** Given `fixtures/unc/model/contrib/linear_cases.json` (68 cases with exact sums from rational arithmetic, among them sums that cancel), then every value is within the bound of REQ-001.
- **AC-2** (error path) Given one value too few, one too many, an empty one or two for one term, then the call fails with `input_count`.
- **AC-3** (error path) Given a node whose ports are in another order, have another unit, take two edges or have another output, then it does not fit.
- **AC-4** Given the shipped sample points, then the derivatives are the factors and agree with central differences.
- **AC-5** Given the kernel table, then the calls of the three operators in `fixtures/man/asm/` give the answers worked out in Python, to the bit.

## Design

- **Registry command(s):** none.
- **Parameters:** `{"terms":[{"factor","port","unit"}..],"unit"}`. A factor carries the unit of the result over that of its term, so a temperature in K enters a length with a factor in m/K. The units are written down, because values reach an operator without one.
- **Ports:** one edge for each port. With several edges at one port their order would be that of the IDs of the sources, and a factor could reach the wrong value.
- **Table `unc-operators@1`:** `unc.contrib.thermal@1.0.0` holds a size (the length) and corrects the value; `unc.contrib.stylus_radius@1.0.0` and `unc.op.linear@1.0.0` do neither.
- **Errors:** `term_count`, `factor_zero`, `factor_not_finite`, `port_name`, `unit`, `input_count`, `not_finite`, `numeric`, and the codes of malformed parameters.
- **Determinism:** D0; the products rounded once, added by `fid_num::red::dot`.
- **Crate:** `fid-kunc`, modules `contrib::linear` and `contrib::operators`.

## Test fixtures

`fixtures/unc/model/contrib/linear_cases.json` (project-authored, CC-BY-4.0), written by `make_linear_cases.py` without the crate.

## Build prompt

> In crate `fid-kunc`, implement `unc.op.linear@1.0.0` as on this page with its spec card and its derivative for `UNC.PROP.LPU.TAN`, wrap it and the two contributor operators as `KernelAlgorithm`, and add the table `unc-operators@1`. Check the ports of nodes with these operators where a model is bound to the kernel (`UNC.PROP.MCM.BLOCK`). Tests AC-1 to AC-5. No panics, no `unwrap`, KNP-1.

## Open questions

- **The factors are fixed numbers.** A sensitivity that depends on the size of the part, such as an expansion per kelvin, holds for one size only. The table says that the operator holds no size, because it cannot know what a factor stands for. A model author has to use `unc.contrib.thermal@1.0.0` or a product with the measured length (`UNC.MODEL.CONTRIB.PROD`), or make a model for each size. Where a factor turns another unit into metres, the `advice` of the answer says so. No mark holds the result back, because such a factor can be a true sensitivity of the instrument.

## Children

_Leaf: none._
