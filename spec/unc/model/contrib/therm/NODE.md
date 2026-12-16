---
id: UNC.MODEL.CONTRIB.THERM
title: Thermal expansion contributor
level: 4
parent: UNC.MODEL.CONTRIB
kind: task
status: leaf
phase: P1a
size: S
owners: []
claimed_by:
satisfies: [REQ-UNC.MODEL.CONTRIB-003, REQ-UNC.MODEL.CONTRIB-005]
covers: []
depends_on: [UNC.MODEL.CONTRIB.CONTRACT, KRN.NUM]
side_effect: R1
determinism: D0
cli: []
mcp: []
journal: []
updated: 2026-12-15
---

# UNC.MODEL.CONTRIB.THERM: Thermal expansion contributor

## Purpose

The thermal contributor `uc:thermal@1.0.0`: the length deviation caused by part and scale temperatures differing from the 20 °C reference temperature (ISO 1), δL = L·(α_p·(t_p − 20 °C) − α_s·(t_s − 20 °C)), with the part temperature, scale temperature and both expansion coefficients as uncertain inputs. It ships as a kernel operator plus two contributor data files: `uc:thermal@1.0.0` for a length read off a scale and `uc:thermal-no-scale@1.0.0` for an instrument without one.

## Scope

**In:** kernel operator `unc.contrib.thermal@1.0.0` (inputs L, α_p, t_p, α_s, t_s; output δL) with analytic partial derivatives; contributor file with parameters and accepted sources (temperature: `certificate | dcc | type_a_dataset`; CTE: `declared | certificate`); valid ranges (t 10 °C to 30 °C, α 0 to 30e-6 /K, L 0 to 10 m) [unverified: default ranges].
**Out:** whether compensation is applied to the value (owned by the evaluating domain); contract and expansion (owned by `UNC.MODEL.CONTRIB.CONTRACT`).

## Requirements

- **REQ-UNC.MODEL.CONTRIB.THERM-001** The operator shall compute δL = L·(α_p·(t_p − T0) − α_s·(t_s − T0)) with T0 = 293.15 K, all quantities in SI units.
- **REQ-UNC.MODEL.CONTRIB.THERM-002** The operator shall provide analytic partial derivatives with respect to every input, agreeing with central differences at 1e-6 relative step to within 1e-8 relative.
- **REQ-UNC.MODEL.CONTRIB.THERM-003** The contributor shall treat part and scale inputs separately, so that a scale-less instrument (α_s = 0, t_s unset) is expressible by declaring the scale inputs absent.
- **REQ-UNC.MODEL.CONTRIB.THERM-004** When the expanded sub-graph is evaluated by LPU with independent inputs, the standard uncertainty of δL shall equal the root-sum-square of sensitivity times input uncertainty within 1e-12 relative.

## Acceptance criteria

- **AC-1** Given L = 0.1 m, α_p = 11.5e-6 /K, t_p = 295.15 K, α_s = 0, then δL = 2.3e-6 m within 1 ulp.
- **AC-2** Given `fixtures/unc/model/contrib/therm_cases.json` (50 seeded cases, seed `0x5448524D`), then values and derivatives match references with exact rational arithmetic (REQ-001, REQ-002).
- **AC-3** Given the AC-1 case with u(t_p) = 0.2 K and u(α_p) = 1e-6 /K, then the LPU result equals √((L·α_p·u_t)² + (L·Δt·u_α)²) within 1e-12 relative.
- **AC-4** (error path) Given t_p = 320 K, then `expand` fails with `out_of_range`.

## Design

- **Registry command(s):** none; kernel operator `unc.contrib.thermal@1.0.0` and data files `uc:thermal@1.0.0` and `uc:thermal-no-scale@1.0.0`.
- **Algorithm:** closed-form expression and derivatives, fixed evaluation order, no FMA. Terms of first order only: a coefficient that changes with temperature, gradients and bending are not modelled, and L is not distinguished from the length at 20 °C. With the two expansions a and b, that leaves out (a − b)·b·L or (a − b)·a·L, depending on which of the two L is: at most 1.8e-7·L within the ranges, at most 5e-10·L for a steel part 2 K off.
- **Near 20 °C a linear budget is too small.** The derivative with respect to α vanishes at 20 °C, while L·u(α)·u(t) remains for each body. Steel of (11.5 ± 1)e-6 /K at 20 ± 0.5 °C: 0.4 % too low. An alloy of (1.2 ± 1)e-6 /K: 23 % too low. A scale of (0 ± 0.1)e-6 /K at ± 1 K: zero instead of 1e-7·L. `UNC.PROP.MCM` has the term, and `UNC.PROP.VALID` finds the difference. The operator's card and module say so.
- **Accuracy:** absolute error at most 4.0001·2⁻⁵³·L·(|α_p·(t_p − T0)| + |α_s·(t_s − T0)|). T0 is the double nearest to 293.15.
- **Sub-graph:** the operator node takes the length as its parameter and α_p, t_p (and α_s, t_s) as input ports in that order; two inputs mean no scale. The length is exact there: its own uncertainty enters the budget through its own contributors, and through δL it would add at most 6e-4·u(L). The derivative with respect to L is still computed (REQ-002).
- **Absent scale (REQ-003):** the caller declares it (`ThermalInputs::scale` is `None`) and the expansion uses `uc:thermal-no-scale@1.0.0`. A `contributor/v1` template is fixed, so this is a data file of its own; every sub-graph names the file and digest it came from. A source given for an absent scale is refused.
- **No assumed spread:** `expand` refuses a thermal sub-graph unless the caller gave each temperature and coefficient a distribution, centred on the parameter's value (1e-12 relative). In any file with this operator, each port is fed by the input node of its own name. The spreads in the data files are placeholders and never reach a sub-graph.
- **Errors:** `out_of_range` (from expansion), `bad_params` (no distribution, or centred elsewhere), `schema_invalid` (a contributor file that uses the operator in another way), `invalid_input` (non-finite, a length below zero, a temperature at or below 0 K, a wrong number of inputs or unit), `numeric` (overflow).
- **Determinism:** D0.
- **Performance budget:** trivial.
- **Crate:** `fid-kunc` (module `contrib`), data file shipped with `fid-unc`.

## Test fixtures

`fixtures/unc/model/contrib/therm_cases.json` (CC-BY-4.0), written by `make_therm_cases.py`: exact rational arithmetic from the Python standard library instead of mpmath, since every formula here is a polynomial.

## Build prompt

> In crate `fid-kunc`, module `contrib` (kernel; KNP-1; no panic or `unwrap`), add operator `unc.contrib.thermal@1.0.0`: δL = L·(α_p·(t_p − 293.15 K) − α_s·(t_s − 293.15 K)) with analytic partials, registered in the kernel manifest. Ship contributor file `uc:thermal@1.0.0` (contract `contributor/v1`): parameters L, α_p, t_p, α_s, t_s with SI units, ranges t 283.15..303.15 K, α 0..30e-6 /K, L 0..10 m, accepted sources (temperature: certificate, dcc, type_a_dataset; CTE: declared, certificate); scale inputs optional. Tests AC-1..AC-4 with `fixtures/unc/model/contrib/therm_cases.json`.

## Open questions

- Default valid ranges are project choices and should be reviewed [unverified]. Some materials have a coefficient below zero; the operator takes it, the shipped ranges do not.
- Part and scale temperatures read with one thermometer share its error. The sub-graph takes all inputs as independent, which overstates the uncertainty when both coefficients are positive. A correlation between contributor inputs cannot be given to `expand` yet (owned by UNC.MODEL.CONTRIB.CONTRACT).
- Build status (partial, PR #892): code in `fid-kunc` (`contrib::thermal`) and `fid-unc` (`contrib::thermal`, two data files). AC-1, AC-2 and AC-4 are met and tested. `built_in` is not set for two reasons. The LPU engine does not exist (`UNC.PROP.LPU.COMB`), so REQ-004 and AC-3 are tested by combining the registered Jacobian of the expanded sub-graph with the input uncertainties in the test. And `contributor/v1` attaches sources to input nodes only, so the source of the length is checked and then not recorded, as for the parameters of UNC.MODEL.CONTRIB.STYLUS.
- REQ-004 asks for the first-order budget, which leaves out L·u(α)·u(t) near 20 °C (see Design). Open: whether the sub-graph should carry that term itself, so that a linear budget is right there too, or whether a thermal budget near 20 °C has to be checked by `UNC.PROP.VALID` before it counts [needs an uncertainty expert].
- A `contributor/v1` file has no place to say that its spreads are placeholders. `README.md` of the fixtures and the module say it; a field for it is up to UNC.MODEL.CONTRIB.CONTRACT.
- Units: the model's unit codes gained `si:K` and `si:K-1` with this leaf (see UNC.MODEL.GRAPH.SCHEMA).

## Children

_Leaf: none._
