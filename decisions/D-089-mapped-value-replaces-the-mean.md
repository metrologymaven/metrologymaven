---
id: D-089
title: How a mapped measured value enters propagation
status: proposed
raised_by: UNC.MODEL.BIND
blocks: []
decide_by: 2027-01-31
updated: 2026-12-22
interpretation: provisional
---

# D-089: How a mapped measured value enters propagation

**Status: PROPOSED 2026-12-22. `interpretation: provisional`. UNC.PROP.LPU.CMD, UNC.PROP.MCM.CMD and UNC.PROP.SELECT rely on it only after an independent review.**

## Question

An input of an uncertainty model declares a distribution, with a mean and a standard uncertainty. A binding maps a measured value `v` to that input. What does `v` change, and what if `v` has an uncertainty of its own?

## Context

UNC.MODEL.BIND stores the map and nothing evaluates it yet. The answer changes every propagated number. JCGM 100 (4.1.4, 4.1.5) evaluates a model at the best estimates of its inputs and gives each estimate one standard uncertainty. It does not say how a stored model is to be reused for another measured value, so the rules below are a reading of it, not a quotation.

## Decision (proposed)

Let an input declare a distribution with mean `m` and standard uncertainty `u`.

1. **The value replaces the mean.** The estimate of the input is exactly `v`. The distribution is moved by `v - m`: its kind, width, degrees of freedom and `u` stay as declared. A Monte Carlo draw `x` of the declared distribution becomes `v + (x - m)`. Correlations stay as declared.
2. **Relative only if declared.** `u` scales with the value only if the model declares the uncertainty of that input as relative. `uncertainty-model/v1` has no member for that, so today every `u` is absolute. Nothing guesses. When a later schema has it, a relative uncertainty at `v = 0` is refused, because no distribution here has a standard uncertainty of zero.
3. **An uncertainty that comes with the value is never dropped or added silently.** Propagation is refused (`value_uncertainty_unresolved`, naming input and characteristic) if the mapped value has an uncertainty and the model does not say what to do with it. `uncertainty-model/v1` cannot say it, so today that is every such case.
   - It has one if its result carries an uncertainty statement of any class above UEC-0, or an uncertainty that was imported or declared.
   - There is one exception. A statement that propagation itself attached to the characteristic being evaluated is the previous output, not an input. It is left out, and a new one takes its place.
4. **One value goes to one input.** If two inputs of a model would get the value of the same characteristic, propagation is refused (`value_used_twice`). As two independent inputs it would be counted as two measurements. One input can feed several operators instead.
5. **The result shows it.** For each mapped input it has `v`, `m`, `u` and the digest of the result that `v` comes from.

An input that is mapped to `model` keeps its distribution unchanged.

## Why not something else

| Alternative | Why not |
|---|---|
| Scale `u` with `v / m` by default | It invents a relative uncertainty that nobody declared, and fails near zero |
| Use the uncertainty of the value and drop that of the model | It loses whatever the model declares beyond it, such as the instrument |
| Add both in quadrature | It counts twice what is in both, and nothing says whether something is |
| Refuse unless `v` is close to `m` | It needs a limit that no source gives |

## What a model author has to know

- `m` is only a placeholder once an input is mapped. A known bias written as a shifted mean is lost, so a correction has to be an input of its own.
- An absolute `u` is used at any size. A model that was made for 25 mm gives the same `u` at 500 mm. An uncertainty that grows with length needs an operator for it. Rule 5 makes a large `v - m` visible, and nothing refuses it.
- Two characteristics fitted to the same points are correlated. The model has to declare that in a correlation group. Nothing detects it yet.

## Open questions

- Is refusing by rule 3 too strict for a value with a calibration certificate, whose uncertainty is just the one that is needed? A schema with a declared rule (`replace` or `combine`) would settle it.
- Should a model declare the range of values it was made for?

## Consequences

- The three commands get the two refusals and the fields of rule 5 when they are built.
- No stored model and no digest changes.
