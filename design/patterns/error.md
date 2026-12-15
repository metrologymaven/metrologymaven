```toml
# UX.PATTERN.ERROR. Licence CC-BY-4.0.
format = "pattern-spec@1"
id = "pat.error"
title = "Explain a blocked step or an unresolved result"
trigger = "A command fails, an input is unresolved or a result needs an explanation."
states = ["blocked", "inspecting", "reviewing", "submitting", "refused", "resolved"]
commands = [
  "decide.bind_rule@1", "decide.set_default_rule@1", "decide.change_rule@1",
  "decide.explain_decision@1", "decide.evaluate_rule@1",
  "unc.bind_instrument_model@1", "unc.list_profile@1", "unc.bind_model@1",
  "unc.propagate_auto@1", "unc.declare_uncertainty@1",
]
cancel = [
  "Escape closes Why? or requests close of the fix dialog. Confirm before discarding a draft.",
  "Return focus to the invoking control. Keep the recorded result and reason available.",
]
failure = [
  "Preserve the original cause and the draft. Show the new code and cause beside the refused command.",
  "Focus the affected field or error summary. Offer each applicable fix again with its current availability.",
]

[[steps]]
n = 1
actor = "system"
components = ["comp.value", "comp.panel", "comp.toast"]
input = "Identify the affected item, state the cause and display the reason code and all catalogue links."

[[steps]]
n = 2
actor = "human"
components = ["comp.value", "comp.why"]
input = "Optionally open Why? to inspect the recorded inputs and decision, then return to the result."

[[steps]]
n = 3
actor = "human"
components = ["comp.panel", "comp.dialog"]
input = "Choose a permitted command link. Review its target and scope, supply missing fields and confirm."

[[steps]]
n = 4
actor = "system"
components = ["comp.dialog", "comp.panel"]
input = "Check the current principal and command preconditions on submission. Report success or refusal."

[[steps]]
n = 5
actor = "human"
components = ["comp.panel", "comp.value"]
input = "After a successful fix, choose whether to evaluate the result again or leave the earlier decision in view."

[[keyboard]]
step = 2
keys = "Tab to Why?, Enter or Space to open, Tab through the evidence, Escape to close."

[[keyboard]]
step = 3
keys = "Tab to a command link, Enter to review, Tab or Shift+Tab through fields, Enter on the named action."

[[keyboard]]
step = 5
keys = "Tab to Evaluate again and press Enter, or move on with Tab."

[[journeys]]
map = "per-04"
steps = [7, 8]
```

# Explain a blocked step or an unresolved result

Keep the explanation beside the affected field, step or value. Name the item
and run, say what prevented progress in one sentence, then give the exact,
selectable `reason_code`. Follow it with the actions the person can take.
A background failure also goes to [Notifications](../components/toast.md).
Keep errors and required actions visible until dismissed. Dismissing the
notice leaves the original entry and its unresolved state intact.

## Show the recorded outcome

Use the [status palette](../tokens/status.json) and [value display](../components/value.md).
Keep the formatted Actual, its unit and provenance whenever available.
A command failure alone says nothing about conformance.

| Recorded outcome | Glyph and visible text | What the inspector can check |
| --- | --- | --- |
| `NOT_DECIDABLE` | `state.not-decidable` **Not decidable** [Why?](../components/why.md) | Which required input or rule was missing and how to supply it |
| `INDETERMINATE` | `state.indeterminate` **Indeterminate** [Why?](../components/why.md) | Which rule ran and how the evidence led to this outcome |

Never leave either outcome blank or convert it to pass or fail. Render the
glyph with its localised label and announce that label once. Keep the **Why?**
link visible on every such outcome. The shared **Why?** button opens the
same evidence panel at the recorded revision. For a decision, use
`decide.explain_decision@1` with the result ID. Keep the original explanation
accessible if the person later changes the plan.

## Offer every fix

Look up the qualified reason in the FLOW catalogue. For each fix, in order,
render the localised `label_key` and the versioned `command` as one link.
A single activation opens that command for review from the affected item.
Keep the same links beside the reason in **Why?**. Substitute the supplied
context into typed `args` fields, preserving lists. Render names and reason
details as text. Never execute text from a diagnostic.

Check permissions, surface availability and known preconditions for each
link separately. Keep unavailable links in reading and Tab order, expose
them as disabled, block activation, and associate each with a visible reason.
Recheck on submit. A missing target requires the person to restore the
selection or reopen the source. Never substitute another characteristic.

### Missing decision rule

In step 8 of `per-04` an inspector can leave the result undecided. This
synthetic example uses the two fixes in the
[review fixture](../../fixtures/ux/pattern/error/fix-catalogue.json).

> **Bore B17 · Run 18**
>
> `state.not-decidable` **Not decidable** [Why?](../components/why.md)
>
> No decision rule applies to this bore. The measured value is still available.
>
> `decide.rule_missing`
>
> 1. [Bind a rule to this characteristic · `decide.bind_rule@1`](#bind-rule)
> 2. [Set the tenant default rule · `decide.set_default_rule@1`](#set-default-rule)

#### Bind rule

`fix.decide.rule_missing.bind_rule` supplies `{"chars":["${characteristic_id}"]}`.
Show B17 as the target and ask for a versioned rule. If a result already
exists under the current resolution, disable this link with **A result
already exists. Change the rule and record the reason.** The same remedy
applies if the command returns `results_exist_use_change_rule` during review.
Offer the separate `decide.change_rule@1` action when permitted, disclose
which results will be marked and require the change reason. Never switch
commands silently. Keep an agent's binding labelled as a proposal pending
human adoption.

#### Set default rule

`fix.decide.rule_missing.set_default_rule` supplies `{}`. It carries no
characteristic selection. Explain the effect on the whole tenant and
require a versioned rule. This administrative action is CLI only. In
the workspace show the disabled link with **Only a human administrator
can set the tenant default in the CLI.** Never proxy it through an agent.

### Missing instrument model

At step 7, `unc.instrument_missing` means the instrument model needed for
uncertainty is missing. Show the `state.not-evaluated` glyph and **not
evaluated** for UEC-0. Never fill in zero. Link both **Bind instrument
model** (`unc.bind_instrument_model@1`) and **List profiles**
(`unc.list_profile@1`). Keep the list available to anyone permitted to
inspect profiles even when binding is disabled.

## Finish or return

Keep the draft while submitting and prevent duplicate submissions. On
refusal, focus the first affected field or the error summary and keep the
original reason visible. If the catalogue is unavailable, report that
failure and provide a way to reload the source. For the decision above,
**Reload explanation** runs `decide.explain_decision@1`. Use only recovery
commands known to the source. Flag a missing catalogue entry for repair.

After a confirmed change, **Evaluate again** runs `decide.evaluate_rule@1`
for the selected result. Only the returned decision determines the new
display. A remaining blocker gets its own cause and links. Escape follows
the [dialog](../components/dialog.md) draft rules. Restore focus to the
invoking control or, if the row is gone, to the containing list.
