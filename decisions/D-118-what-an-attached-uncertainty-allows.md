---
id: D-118
title: What an attached uncertainty allows
status: accepted
raised_by: UNC.PROP.SELECT
blocks: []
decide_by: 2027-01-31
updated: 2026-12-22
interpretation: provisional
---

# D-118: What an attached uncertainty allows

**Status: ACCEPTED 2026-12-22 by the coordinating session (D-052). Built. `interpretation: provisional`: no uncertainty expert has reviewed it.**

## Question

`unc.propagate_commit@1` attaches a calculated uncertainty to a result. Which uncertainty counts if there are several, and what may a decision do with one?

## Decision

1. **Who stated an uncertainty does not matter, and is always shown (D-072).** What a script or an agent attaches or declares counts like what a person does. A calculated uncertainty goes before a declared one, except one of a program that is not released (D-108); within each kind the last one counts. Nothing is overwritten without a word: the answer shows the largest of all others there were (`replaced`), whether declared, attached or claimed by the results file, also one attached to the same measurement in another stage, where the same file was imported again, even if that stage was removed, and one that was passed over (`calculated_not_used`, `declared_not_used`), each with its author and what the author is. The largest and not the last one, because a second small one would otherwise hide what the first one replaced. It is taken from the history and not from what a statement names as superseded, so journals from before D-072 show it too. If the standard uncertainty in force is less than half of one of these, the answer warns and a decision has the flag `uncertainty_much_smaller` [factor provisional]. That blocks nothing. *(Until 2026-12-22 a proposal of a script gave way to a person. The owner decided otherwise in D-072.)*
2. **A guard band after a Monte Carlo run** uses the distance from the value to the farther end of the 95 % interval as U, with the flag `u_from_interval`.
3. **A probability from a normal distribution that nobody compared with trials releases nothing.** It is shown with the flag `normal_assumed`. `unc.compare_methods@1` is the comparison.
4. **The choice of the method looks at the shapes of the inputs** (`not_normal`): if they, or the curvature of the model, can move an end of the 95 % interval by more than half the tolerance of the comparison, the Monte Carlo method is used at once. The shift of the mean by many small curved terms counts too, for up to `sqrt(n r / 2)` standard uncertainties with n inputs and the relative change r of the variance. One rule covers a dominant input that is not normal, several of them together, an output that leans, and a curved model.

## Why

1. A script can change a decision that rests on a person's statement: in a test a declared U of 5 um gave NONCONFORMS, and the 0.9 um that a script attached turned that into CONFORMS. This is accepted in D-072. What it needs is that nobody misses it, so the earlier value, both authors and the warning are in the answer.
2. A Monte Carlo result has an interval and no U, because no coverage factor belongs to it. Before this rule such a result made the decision fail with an error, and took away a U that had worked. The farther end is never too narrow for the interval, and too wide for a lopsided one.
3. A straight line says nothing about the shape. With one rectangular input and the value half a width inside the limit, the normal distribution gave p = 0.81 where 0.75 is true. For a limit on p of 0.95 a rectangle errs on the safe side; for a lower one it does not.
4. The comparison fails for one large rectangle, whose interval is 1.645 u wide on each side and not 1.96 u. "One input has most of the variance" is not enough: two equal rectangles fail too (1.90 u), and so do a rectangle and a t distribution whose excess cancels. So the skewness and the excess of all inputs are added up without letting them cancel.

   **U = 2 u can also be too small.** On the longer side of an output that leans it is: a right triangle ends 2.157 u from its mean, and a curved model at the limit of `linear_adequate` 2.231 u from the value. That limit is about the variance and says nothing about the ends.

   **Long tails count more.** At 95 % a t distribution with 5 degrees of freedom differs from the normal one by 0.03 u, and the comparison can pass. A "0.999" of the normal one is 0.9948 there. So a longer tail is judged at the 99.9 % quantile.

## Consequences

- **Older journals change their meaning with rule 1.** Where a script's statement stood beside a person's, the last calculated one counts now. An exact replay of such an entry reports `Divergent`, because the recorded answer says that the person's counts; the project still opens. That is accepted before a first release. The report of the replay gives no reason of its own, so this is the place that names it.
- A typing error that was corrected (1 mm instead of 1 um) leaves the sentence for good. It blocks nothing.
- A comparison under an earlier rule (`unc-select@1`) was easier to pass and counts as none for rule 3.
- An uncertainty of a program that is not released follows D-108 first.
- The comparison uses k of the normal distribution also if an input has degrees of freedom, because rule 3 takes it as leave to use a normal distribution. That leave is only given with a statement of linear propagation, so never to a model that rule 4 sends to Monte Carlo.
- **Gap:** the Monte Carlo engine cannot draw correlated inputs that are not normal. For such a model there is only linear propagation. Its statement has the mark `shape_not_checked`, which blocks a release under every rule, and the answer says in a sentence which inputs they are and that the limits rest on a normal distribution that nothing has checked. A comparison, or a model for which a straight line is not good enough, ends with `no_trials`. The mark is there however little such inputs contribute.
- Rule 4 is a first-order estimate and only chooses. It gives 0.08 u for one rectangle, where 0.31 u is true [unverified for other shapes].
