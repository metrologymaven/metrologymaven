---
id: UNC.MODEL.CONTRIB.PROD
title: Product and quotient of a budget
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

# UNC.MODEL.CONTRIB.PROD: Product and quotient of a budget

## Purpose

The operator `unc.op.product@1.0.0`, `y = f x_1^p_1 ... x_n^p_n` with whole powers. With `UNC.MODEL.CONTRIB.LIN` it writes the usual models that are no sum: a length times an expansion times a temperature, a ratio of two lengths, a square. Without it no curved model exists, and the hypotheses of `UNC.PROP.SELECT` and `UNC.PROP.LPU` cannot be tried on one.

## Scope

**In:** the operator with units, derivatives, spec card and reference values, and its entry in the table `unc-operators@1`.

**Out:** roots, broken powers and other functions; the registration in the kernel table (`KRN.MAN.ASM`), which takes every shipped operator.

## Requirements

- **REQ-UNC.MODEL.CONTRIB.PROD-001** The operator shall return the product of a factor and 1 to 16 values with whole powers from -4 to 4 other than zero, with a relative error of at most 1.01 * 2^-53 for each multiplication and division, whose number is the sum of the sizes of the powers.
- **REQ-UNC.MODEL.CONTRIB.PROD-002** If a value with a negative power is zero, then the operator shall fail with `division_by_zero`.
- **REQ-UNC.MODEL.CONTRIB.PROD-003** If a partial product overflows, or is zero or subnormal although no value is zero, then the operator shall fail with `numeric`.
- **REQ-UNC.MODEL.CONTRIB.PROD-004** If the metres and kelvins of the terms with their powers do not give those of the result, then the parameters shall be refused with `dimension`.
- **REQ-UNC.MODEL.CONTRIB.PROD-005** If the ports of a node differ from the terms in name, order or unit, or its output is not in the unit of the result, then a propagation shall be refused with `operator_ports` before anything is evaluated.

## Acceptance criteria

- **AC-1** Given `fixtures/unc/model/contrib/product_cases.json` (values and derivatives from rational arithmetic), then every value and every derivative is within its bound.
- **AC-2** (error path) Given a zero under the line, an overflow, an underflow, one value too few or a value that is no number, then each fails with its code and none gives a number.
- **AC-3** (error path) Given parameters with a power of 0, 5 or 1.5, a factor of zero, a port twice or units that do not go together, then they are refused with the reason.
- **AC-4** Given the shipped sample points, then the derivatives agree with central differences.
- **AC-5** Given a model `y = a b` with a relative uncertainty that is not small, then `unc.propagate_auto@1` selects the Monte Carlo method, and with a small one linear propagation, and the uncertainty agrees with the closed form `(a u_b)^2 + (b u_a)^2 + (u_a u_b)^2`.

## Design

- **Registry command(s):** none.
- **Parameters:** `{"factor","terms":[{"port","power","unit"}..],"unit"}`; the factor as 16 hex digits, a power as a decimal text. The factor has no unit.
- **Order:** the values above the line in the order of the terms onto the factor, those below it onto 1, then one division.
- **Units:** a radian counts as 1, because a length is a radius times an angle. Metres and kelvins have to come out.
- **Derivative:** `p_i f x_i^(p_i - 1)` times the others, worked out by the same rules.
- **Table `unc-operators@1`:** it holds no size and corrects no value by itself, like the sum; whether the whole model does is seen at its value (`value_differs`).
- **Errors:** `term_count`, `power`, `factor_zero`, `factor_not_finite`, `port_name`, `unit`, `dimension`, `input_count`, `not_finite`, `division_by_zero`, `numeric`, and the codes of malformed parameters.
- **Determinism:** D0; KNP-1.
- **Crate:** `fid-kunc`, module `contrib::product`.

## Test fixtures

`fixtures/unc/model/contrib/product_cases.json` (project-authored, CC-BY-4.0), written by `make_product_cases.py` without the crate.

## Build prompt

> In crate `fid-kunc`, implement `unc.op.product@1.0.0` as on this page with its spec card and its derivative for `UNC.PROP.LPU.TAN`, and add it to the table `unc-operators@1`. Tests AC-1 to AC-5. No panics, no `unwrap`, KNP-1.

## Open questions

- A factor with a unit would hide a size or a constant. It has none, so a constant with a unit is an input with a distribution, which may be a very narrow one [a fixed input does not exist].

## Children

_Leaf: none._
