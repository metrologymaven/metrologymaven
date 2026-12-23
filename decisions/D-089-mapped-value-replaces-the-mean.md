---
id: D-089
title: How a mapped measured value enters propagation
status: accepted
raised_by: UNC.MODEL.BIND
blocks: [UNC.PROP.LPU.CMD, UNC.PROP.MCM.CMD, UNC.PROP.SELECT]
decide_by: 2027-01-31
updated: 2026-12-22
interpretation: provisional
---

# D-089: How a mapped measured value enters propagation

**Status: ACCEPTED 2026-12-22 after an independent agent review (D-052). `interpretation: provisional`: no uncertainty expert has reviewed it.**

## Question

An input of an uncertainty model declares a distribution, with a mean and a standard uncertainty. A binding maps a measured value `v` to that input. What does `v` change, and what if `v` has an uncertainty of its own?

## Context

UNC.MODEL.BIND stores the map and nothing evaluates it yet. The answer changes every propagated number. JCGM 100 (4.1.4, 4.1.5) evaluates a model at the best estimates of its inputs and gives each estimate one standard uncertainty. It does not say how a stored model is to be reused for another measured value, so the rules below are a reading of it, not a quotation.

## Decision

Let an input declare a distribution with mean `m` and standard uncertainty `u`.

1. **The value replaces the mean.** The stored model stays unchanged. Each input has one estimate: `v`, as the binary64 nearest to the stored decimal, or `m` if it is not mapped. Everything that is evaluated at the estimates uses these: linear propagation, its derivatives and the nonlinearity check. The kind, width, degrees of freedom and `u` of the distribution and the correlations stay as declared. A Monte Carlo draw `x` of a mapped input becomes `v + (x - m)`, in this order; an unmapped draw stays `x`. The Monte Carlo inputs digest and the statement hold the estimates bit for bit.
   - **`u` has to describe `v` as it was obtained.** If `u` is that of a mean of `n` readings and `v` is one reading, `u` is too small by the square root of `n`, and a bad part can be accepted. A characteristic with several results is refused (`result_ambiguous`) unless the call names one. Nothing averages or picks silently.
   - **`v` must not already have a correction that the model applies,** such as one for temperature. Where the source of `v` says which corrections it has, propagation is refused if the model applies one of them again. Where it does not say, and the model has an operator that corrects the value, the result is flagged `corrections_unknown` and cannot be released. A model that corrects nothing gets no flag. An operator that this program does not know to correct nothing counts as one that corrects.
2. **Relative only if declared.** `u` scales with the value only if the model declares the uncertainty of that input as relative. `uncertainty-model/v1` has no member for that, so today every `u` is absolute. Nothing guesses. When a later schema has it, a relative uncertainty at `v = 0` is refused, because no distribution here has a standard uncertainty of zero.
3. **An uncertainty that comes with the value is never dropped or added silently.** Propagation is refused (`value_uncertainty_unresolved`, naming input and characteristic) if the mapped value has an uncertainty and the model does not say what to do with it. `uncertainty-model/v1` cannot say it, so today that is every such case.
   - It has one if its result carries an uncertainty statement of any class above UEC-0, or an uncertainty that was imported or declared.
   - **Without a known uncertainty** (no statement, or UEC-0) the value enters with only the `u` of the model. The result marks that input `value_uncertainty_unknown`, the statement made from it says so too, and it cannot be released. Otherwise a characteristic that is evaluated before the one it uses would get a number that looks normal, and be refused if it is evaluated after it.
   - There is one exception: the characteristic being evaluated itself (`value`). What it has is an uncertainty of the output, not of an input, whether propagation attached it, or it was declared or imported. The new statement takes its place, and the result shows the replaced one. Otherwise a declaration would block propagation for good, because no command withdraws one.
4. **One value goes to one input.** If two inputs of a model would get the value of the same characteristic, the binding is refused (`value_used_twice`). Propagation refuses it as well, for bindings that were stored before this rule. As two independent inputs it would be counted as two measurements. One input can feed several operators instead.
5. **Nothing is cut off.** A moved distribution can reach below zero for a quantity that cannot be negative. It is used as it is, because cutting it off would be another distribution, which the model has to declare. The `quantity_kind` of the input says which quantities those are: the non-negative kinds of `est-policy@1` (form, runout, position deviation). For them the result is flagged `reaches_below_zero` if a bounded distribution has a lower end below zero, or if `v` is less than 3 times `u` for one without an end [the factor is that of UNC.PROP.SELECT, unverified]. This flag does not block a release. With it, a Monte Carlo run with any failed trial is refused, because leaving trials out would cut the distribution off after all.
   - **A bounded distribution with an end at exactly zero cannot be mapped** (`one_sided_distribution_mapped`, at binding and at propagation). Such a one, on `[0, c]`, describes an effect that goes in one direction only. Its mean, for example `c / 2`, is part of what it says. Moving it to `v` would drop that mean, and a part that is biased by it could be accepted. The one-sided effect stays an input of its own, mapped to `model`, and the value goes to another input.
   - Other physical bounds cannot be recognised, because a model does not say why a distribution ends where it does.
6. **Sizes in operators are not moved.** An operator can hold a nominal size as a parameter. A length of the model that reaches a product, directly or through other operators, is one as well. `unc.contrib.thermal@1.0.0` holds the length, so a model made for 25 mm gives the thermal term of 25 mm for a part of 500 mm, 20 times too small. This does not depend on the map: with every input mapped to `model` the term is just as wrong. The model does not say to what the size belongs, so it cannot be compared. If a model has an operator that holds a size, the result names operator and size, is flagged `operator_size_fixed`, and cannot be released. An operator that this program does not know to hold none counts as holding one. A product with a length in it that is an input mapped to `model`, with a mean other than zero, is the same case and is flagged as well, whatever its distribution is. A measured length that goes into the same product takes nothing away from that: in `(L + d) alpha dT` with a measured deviation `d` it is `L` that makes the size *(until 2026-12-23 `d` cancelled the mark)*. A small `L` gets no exception, because a fixed length that is added to the measured value as well is held back by `value_differs` anyway. A product of one length alone is a factor and no size. A number in another unit counts as a length once a sum turns it into metres, such as 25 with the factor 0.001. A fixed length of the machine is marked too, such as the arm of a stylus in arm x tilt, because the model does not say whose length it is: write the arm as the factor of a sum, in m/rad. **The mark finds these ways of writing a size. It is no proof that a model follows the size of the part.** A size that somebody multiplied into the factor of a sum, such as 2.9e-7 m/K for the expansion of 25 mm, looks like a drift of the instrument, which has no size; there the answer has an `advice` and no mark. A measured deviation that a model takes for the whole length has an `advice` as well, if the file has a nominal value of more than twice the size, or without one a lower limit below zero; otherwise it is not found. This lasts until a model can tie a parameter to an input. A versioned table says which operators hold a size and which correct the value (rule 1).
7. **Correlation is asked for.** If inputs get the values of different characteristics and no correlation group joins these inputs, the result is flagged `correlation_not_declared` and cannot be released. Two characteristics of one measurement often share errors, and leaving that out can make `u` too small. A model that means "not correlated" says so with a group whose coefficients are zero.
8. **The result shows it.** For each mapped input it has `v`, `m`, `u` and the digest of the result that `v` comes from.

An input that is mapped to `model` keeps its distribution unchanged.

### Added after the review of the first command (2026-12-22)

The review ran `unc.propagate_lpu@1` on projects and found two cases that the rules above let pass. Both additions only refuse or mark more.

9. **The value of another characteristic is of the same measurement.** A stage of a project is one measured part, or one repetition. The value comes from the stage of the result that is evaluated, whichever stage is active, and is refused if that stage has none. Before, it came from the active stage, so a value of one part could be combined with that of another. In the implicit stage nobody has said for which part a file is; values of different files, or with different part labels, are marked `part_unclear`.
10. **A model whose value is not the measured one is held back.** If the output of the model at the estimates is not equal to the measured value, bit for bit, the result is flagged `value_differs` and cannot be released. Rule 1 looks at operators, but a plain sum corrects a value as well, as soon as an input that nobody measured has a mean other than zero. A model that does not use the value at all is found too. So is one that calculates a characteristic from others, where the two differ by rounding or more. What the reported value is in these cases is for `UNC.PROP.SELECT` to say.

## Why not something else

| Alternative | Why not |
|---|---|
| Scale `u` with `v / m` by default | It invents a relative uncertainty that nobody declared, and fails near zero |
| Use the uncertainty of the value and drop that of the model | It loses whatever the model declares beyond it, such as the instrument |
| Add both in quadrature | It counts twice what is in both, and nothing says whether something is |
| Refuse always unless `v` is close to `m` | It needs a limit that no source gives, and with `m = 0`, which is common, every value would be refused |

## What a model author has to know

- `m` is only a placeholder once an input is mapped. A known bias written as a shifted mean is lost, so a correction has to be an input of its own.
- An absolute `u` is used at any size. A model that was made for 25 mm gives the same `u` at 500 mm. An uncertainty that grows with length needs an operator that takes the length as an input. No such operator is shipped yet. The result shows `v - m`, and rule 6 holds back the release only where an operator holds a size.
- Two characteristics fitted to the same points are correlated. The model has to declare that in a correlation group. Rule 7 flags it if it does not.

## Open questions

- Is refusing by rule 3 too strict for a value with a calibration certificate, whose uncertainty is just the one that is needed? A schema with a declared rule (`replace` or `combine`) would settle it.
- A model should declare the range of values it was made for. With that, and a parameter that is tied to an input, rule 6 can become a refusal of exactly the wrong cases.
- `value_uncertainty_unknown` holds back every model that uses the value of another characteristic without an uncertainty. A schema in which the model says that its `u` covers the value would lift that.

## Consequences

- **The table of operators has to exist before any of the three commands is built:** which ones hold a size and which correct the value.
- **A statement has to name the binding it was made under before any of the three commands is built.** Until then people have to answer for every map that the model ever had for the characteristic (`UNC.DEC.DEFAULT`). One wrong map of a script then holds back the release until a person chooses that same map, which is safe but no good way out.
- `unc.bind_model@1` refuses `value_used_twice` and `one_sided_distribution_mapped`. The three commands get the other refusals and the fields of rule 8 when they are built.
- The marks and flags of rules 1, 3, 5, 6 and 7 need a place in the uncertainty statement, which has none for them. That is a change of its format, to be made with the first of the three commands.
- What a characteristic uses can still be evaluated later. Then the same call gives a marked number before and a refusal after. Neither can be released, so the order of the calls does not decide that.
- No stored model and no digest changes.
