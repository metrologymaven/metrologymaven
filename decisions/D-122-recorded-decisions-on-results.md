---
id: D-122
title: Decisions on results are recorded by a command of their own
status: proposed
raised_by: Work on gdt.list_results and the report of a scan comparison
blocks: []
decide_by: 2026-12-22
updated: 2026-12-22
---

# D-122: Decisions on results are recorded by a command of their own

## Question

Where does a list or a report take the decision on a result from?

## Context

- A check records a value and no decision: `NOT_DECIDABLE` with the reason `u_missing`. That is right, because nobody has stated an uncertainty or a rule by then.
- `check.decide_result@1` decides and stores nothing. So a list showed `NOT_DECIDABLE` for every result, also after somebody had got `CONFORMS`, and `u_missing` reads like a fault.
- A list that decides by itself would need an uncertainty and a rule that nobody gave it.

## Options

| Option | For | Against |
|---|---|---|
| The check takes the rule and the uncertainty | One call | A new uncertainty needs a new check, and the record of the value changes with it |
| `check.decide_result@1` stores its answer | No new command | Nothing can be tried any more without a trace in the project |
| A second command that decides in the same way and stores | A trial stays a trial, and the value stays as it is | Two commands |

## Decision

The third option: `check.record_decision@1` (W2).

1. **No verdict from the caller.** The command takes the parameters of `check.decide_result@1`, runs the check again on the state it ran on, and decides with the same code. It has no parameter for an outcome.
2. **What is stored:** the whole answer (rule, limits, outcome and reason, uncertainty with its coverage factor and source, error of a point with its source, what was stated and by whom), who asked, the digest of the result, the method and the version of the kernel. The entry of the journal has the time and the program. An error of a point without its source (`point_error_basis`) is refused.
3. **Bound to one result.** A decision names the digest of its result. It never moves to another one.
   - The result was superseded or voided, or the characteristic, its datums or the rules changed since: the list shows `STALE` and why.
   - The tolerance was changed after the check: nothing is recorded until the check has run again (`result_out_of_date`). The trial still answers, with a notice.
4. **None is overwritten.** The latest one on the result counts. Each row lists every decision on that characteristic in that run, those on earlier results too.
   - The mark `decided_before` says that another one had other terms or another outcome.
   - The mark `rule_changed_after_measurement` says that the same result was decided with another rule before. It is the mark that `UNC.DEC.BIND` gives when a bound rule changes.
   - The same decision by the same kind of caller twice is one.
5. **Whoever records it, it counts.** Each decision names who did: a person, a script, or an assistant with the name that it gives itself ([D-072](D-072-who-counts-as-a-person.md)). An earlier draft of this decision kept what an agent records as a proposal; the owner decided otherwise.
6. **Without a decision** the list shows `NOT_EVALUATED` with `not_decided_yet`.
7. **The trial stays.** `check.decide_result@1` stores nothing, says so, and names the command that does.
8. **Undo** takes a decision back like any other change; the one before counts again. Recording the same decision twice adds none, but the call is a step of its own for undo.
9. **What it rests on goes with it.** The decision, its row in the list and the decision commands of `fid-dec` name in `judged_on` each thing that the program cannot check, a sentence each. The plain output of `fid` prints them on lines of their own.

## Consequences

- `gdt.list_results@1` and the function behind it (`fid_compose::gdt::project_results`) are where a report reads a decision.
- The record of a result does not change, and `gdt.get_result@1` still shows its outcome, `NOT_DECIDABLE`.
- The catalog shows that outcome too and has no column for a decision that comes later. An entry on whose result a decision is stored gets the tag "a decision was stored, see the project", so it can be found. `RPT.CATALOG.STORE.SCHEMA` adds the column for the decision in force.
- A program that shows rows and does not know one of their marks still shows the number, and says that it has a note that this version does not know.

## Limits

- The rule is the one that the caller names. A rule bound with `decide.bind_rule@1` is not compared with it, because those commands know imported results only. When the project has bound rules, the answer says that they were not compared.
- An undone decision is gone from the list. It stays in the journal, and `journal` commands show it. The tag in the catalog stays too.
- An agent writes on a branch of its own by default, so its decisions are in the list of that branch until it is promoted.
