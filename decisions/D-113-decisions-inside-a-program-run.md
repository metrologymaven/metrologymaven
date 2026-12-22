---
id: D-113
title: How a program run decides on the part it measured
status: accepted
raised_by: AUTO.RUN.EXEC review
blocks: []
decide_by: 2026-12-22
updated: 2026-12-22
---

# D-113: How a program run decides on the part it measured

## Question

A program measures a part and can export its results, but it cannot say whether the part conforms: `decide.evaluate_rule`, `decide.explain_decision`, `unc.show_statement` and `unc.explain_result` are for no program ([D-099](D-099-one-stage-per-program-run.md), 9). How does a run name the characteristic it decides on, so that the decision is always about the part of this run?

## Context

- The `result` of these commands is free text: a characteristic `C01`, a result ID, or either with its plan, `<plan>/<id>`. The bus sees no reference in it, so none of the guards of [D-080](D-080-recorded-elements-and-draft-import.md) looks at it.
- A **characteristic** means its one result in the active stage. In a run that is the run's own stage, so `C01` is right, and it is refused if the run has not measured it.
- A **result ID** is made from the file, the characteristic and the part label. One that only one stage has is found in whichever stage that is. A recorded program that names one would decide on the recorded part in every run and say `CONFORMS`.
- One text may be both. Nothing keeps a file of another program from calling a characteristic as a result of the project is called, so looking at the text cannot tell them apart.
- **What is said about the characteristic and not about the part** stays with the plan: its limits, its rule, its declared uncertainty, its model. The run's branch starts from the head of the working branch, so what was said later does not change a run that is going on.
- In a project without containers all runs count to the first plan. There, several files for one characteristic make its part unclear, since nobody has said which file is which part. A run has said it.

## Options

| Option | For | Against |
|---|---|---|
| A. The runner puts the plan before the ID | No new parameter | `<plan>/<id>` still means a result ID as well as a characteristic. The plan says which drawing, not which part |
| B. Follow the result ID like an element: a link to the import step that made it | Uses what D-080 has | The ID holds the digest of the file, so every run has others; the program would have to say "the result for C01 of step 3", which is option C in more words |
| **C. A form of the commands that takes a characteristic and a stage, and no result ID** | The command itself guarantees it, for a person at the command line too. The check needs one line in the table of D-099 | A new parameter in four commands |
| D. The run decides on everything it measured when it ends, without a step | Nothing to forget | A program could not branch on an outcome, and a program that only collects data would decide too |

## Decision: C

### Naming the characteristic

1. The four commands take, instead of `result`, the pair `characteristic` and `stage`. Exactly one of the two forms is given. Both `characteristic` and `stage` are required in the new form, so nobody gets a stage without saying so.
2. `characteristic` is an ID, with or without its plan, and is never looked up among the result IDs. `stage` is a stage as in the other commands, or `active`.
3. The answer is about the one result of the characteristic **in that stage**. No other stage is looked at, not even to explain a refusal. There are two refusals: `not_measured` if the stage has no result of it, and `result_ambiguous` if it has several.
4. If the characteristic has a plan, it must be the plan of the stage, or the call is refused (`in_other_plan`).
5. Whether the part is unclear is asked of the files **in that stage** only.
6. The answer says what it is about: the ID of the stage that was looked at (`stage`), the ID of the result (`result`) and the digest of its payload (`result_digest`). On the command line `active` may mean another stage in the next call, so an answer without these could not be read later.

### In a program

7. The four commands move from "No" in the table of D-099 to "with `characteristic` and `stage: active` only". `program.check@1` reports `not_stage_bound` for `result`, and a run does not send it. A recorded step with `result` is not translated: the conversion refuses it and says which form to use, since only a person knows whether the recorded text meant the characteristic.
8. `decide.evaluate_rule` with `rule` decides under a rule that does not apply (`what_if`). A program may not give it (`not_stage_bound`): a report of a run must not show a decision under a rule nobody bound.
9. `decide.bind_rule`, `change_rule`, `set_default_rule` and the adoptions stay out of programs. Rules are a matter of the plan and are set before the run. A run whose rule is missing gets `NOT_DECIDABLE` or the refusal the command has today, never a rule of its own choice.
10. `unc.declare_uncertainty` and `unc.bind_model` stay allowed, with the warning of D-099, 15. What they say counts for the characteristic on the run's branch.

### What a run may claim

11. `CONFORMS` for a characteristic is an outcome of the command and is not made here. The run passes it on as it is, with its flags and the mark `provisional`.
12. A run says nothing about the **part** by itself. If a result or a report shows one line for the part, it is computed from all characteristics of the plan of the run's stage, and it may say that the part conforms only if every one of them was decided in this run, each with `CONFORMS`. A characteristic that was not measured, not decided or skipped by a condition is listed by name, and the line then says `INCOMPLETE`. In a project without containers nobody has said what belongs to the part, so there is no such line.
13. The four commands write no entry. So that the decision can be read later, the run's outcome holds it: the row of the step ([D-109](D-109-which-step-wrote-an-entry.md), B) has its digest, and for these commands the whole result. It keeps the stage, the result and the digest that the answer names. Until that is built, a program can branch on an outcome and export the results, but the journal does not hold what was decided. A report must then not claim it.

### Tests that must hold

| Case | Answer |
|---|---|
| The recorded part is good, the run's part is bad, same characteristic | `NONCONFORMS` |
| The program names a result ID of the recorded part | Refused by the check and by the run |
| A characteristic of the run's file has the text of a result ID of the recorded part | The run's result |
| The run did not measure the characteristic, another stage did | `not_measured` |
| Two plans have `C01`; the run's stage belongs to the second | The second; with the first plan's ID, `in_other_plan` |
| Two runs in a project without containers | Each decides on its own file; no part is unclear |
| The active stage is changed between two calls with `active` | Each answer names its own stage and result |
| One characteristic of five is skipped by a condition | No line says that the part conforms |

## Consequences

- One new form in four commands of `fid-dec` and `fid-unc`, and a lookup by stage in the results of the project (`decisions.rs`). The outcomes, the rules and the names of the commands do not change.
- While the decisions are being rebuilt so that `CONFORMS` needs a complete proof, only this naming is agreed. Nothing of it is built yet.
- Results that this program evaluates itself (`GDT`) are not stored in a project yet. When they are, they have a stage like the others, and the same form reaches them.
- Recorded programs that name a result ID have to be edited once.
