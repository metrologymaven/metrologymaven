---
id: D-071
title: Draft GD&T rules ship with the program and a person adopts them
status: accepted
raised_by: Wiring of GDT commands into the workspace registry
blocks: []
decide_by: 2026-12-22
updated: 2026-12-22
---

# D-071: Draft GD&T rules ship with the program and a person adopts them

## Question

Every GD&T and dimensional check needs a DMT table and a defaults profile. The repository has the evaluators but ships neither, so no check can run. Which rules does the program use, and who chooses them?

## Context

- [D-045](D-045-provisional-interpretation-of-gdt-rules.md) rule 4 says a revision that an agent wrote and no person re-proposed is a `draft`, and a draft is never evaluated.
- [D-052](D-052-autonomous-zero-human-bottlenecks.md) section 3 keeps the label `interpretation: provisional` and removes the wait for an expert.
- [CONSTITUTION §3.2](../spec/CONSTITUTION.md) lets agents write and evaluate rules when every result shows that nobody reviewed them.
- A record is made only when each rule it used has a digest, so the rules of a project must not change when the program is updated.

## Options

| Option | For | Against |
|---|---|---|
| Evaluate with the shipped rules at once | Nothing to do before the first check | An unreviewed draft becomes the rule of a project and nobody chose it |
| Ship no rules | Nobody can mistake a draft for a rule | No check can run |
| Ship the draft and let a person adopt it for a project | A person reads and chooses, and the choice is in the journal | One more step before the first check |

## Decision

Under [D-052](D-052-autonomous-zero-human-bottlenecks.md), the third option.

1. `dmt/drafts/` holds one DMT table and one defaults profile, written by an agent from clause numbers and mathematics. They hold no standards text.
2. `gdt.show_rules@1` (R0) shows them: the characteristics, the clauses, the variants, what each row does not cover, and the digest of the table.
3. `gdt.adopt_rules@1` (W2, human only) takes that digest and puts the bytes of both files into the journal of the project. From then on the project uses those bytes and not the ones in the program.
4. `gdt.set_plan_spec@1` (W2, human only) gives a plan its governing spec. The characteristics made in the plan afterwards take it.
5. Adoption is not expert sign-off. No rule gets a status by it, every result stays `interpretation: provisional`, and a review still goes through `GDT.RES.ROWFLOW`.
6. Without adopted rules, the checks fail with `rules_not_adopted`.
7. `check.decide_result@1` (R1) compares a result with the limits of its characteristic, under a decision rule and an expanded uncertainty that the caller states. It writes nothing. Its uncertainty is declared, so its answer is always marked as claimed. The recorded result stays `NOT_DECIDABLE` until `decide.bind_rule@1` and `unc.declare_uncertainty@1` exist.
8. In the journal of a project, a GD&T event is `{context, event}`: the event of `fid-gdt` as it is, and for a check the parameters and the stage it ran with. `gdt.get_result@1` runs the check again and refuses a result it cannot reproduce.

## Consequences

- The command line acts as a program unless a person confirms who they are, and the shipped binary has no way to confirm it yet (`PRESENCE_PROVIDERS` is empty). Until it has one, only a host with its own provider can adopt rules.
- If the project decides that an agent-written draft may be evaluated without adoption, only point 3 changes.

## Amended by the owner's decision D-072

[D-072](D-072-who-counts-as-a-person.md) ended every step that only a person could take. For the rules this means:

- `gdt.adopt_rules@1` and `gdt.set_plan_spec@1` are for a person, a script or an agent alike. Points 3 and 4 above no longer say "human only", and the first consequence is settled: the shipped program adopts rules on every system.
- A project never gets rules that nobody chose for it. They are chosen by the digest that `gdt.show_rules@1` prints, or, since 2026-12-23, with `accept_rules` in `gdt.set_plan_spec@1`. That one command gives a plan its standard and the project the shipped draft rules, if it has none yet; it writes the same `gdt.adopt_rules@1` event, and its answer says in `rules_accepted_by` who accepted them. Without `accept_rules` it is refused as before, and the refusal names it.
- `gdt.show_rules@1`, each check, each row of `gdt.list_results@1` and each recorded decision say in `rules_accepted_by` who accepted the rules: "a person", "a script" or "the assistant NAME". An assistant gives its name itself and nobody checks it.
- Accepting is not reviewing. Every result stays `interpretation: provisional`, and this holds nothing up. The sign-off by experts in `GDT.RES.ROWFLOW` stays a signature of a person.
- What a caller states about a measurement (`one_setup`, `separate_faces`) anybody may state too. The result says who did, and that the program cannot check it.
