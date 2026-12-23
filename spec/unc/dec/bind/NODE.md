---
id: UNC.DEC.BIND
title: Rule binding, change audit and adoption
level: 3
parent: UNC.DEC
kind: feature
status: leaf
phase: P1a
size: M
owners: []
claimed_by:
satisfies: [REQ-UNC.DEC-008, REQ-UNC.DEC-009]
covers: []
depends_on: [UNC.DEC.TYPE, CORE]
side_effect: W2
determinism: D0
cli: [fid decide bind-rule, fid decide change-rule, fid decide adopt-rule, fid decide set-default-rule]
mcp: [decide_bind_rule, decide_change_rule]
journal: [decide.bind_rule@1, decide.change_rule@1, decide.adopt_rule@1, decide.set_default_rule@1]
updated: 2026-11-16
---

# UNC.DEC.BIND: Rule binding, change audit and adoption

## Purpose

The write path for decision rules. Binding a rule to characteristics or a plan is part of the plan; changing a bound rule after results exist creates a conspicuous journal event that marks every affected result "rule changed after measurement", which deters rule shopping. A rule that an agent or a script chose counts like one of a person, and the record names who it was (D-072). Tenant defaults are administrative configuration.

## Scope

**In:**
- `decide.bind_rule@1` (W2): bind a rule to characteristics or as the plan default, only while no results exist under the previous resolution
- `decide.change_rule@1` (W2): change a binding when results exist; mark affected results
- `decide.adopt_rule@1` (W2): record that somebody accepts a binding that an agent or a script made
- `decide.set_default_rule@1` (A0, never on MCP): set the tenant default rule
- The `rule_changed_after_measurement` mark on results and its reason text (untrusted)

**Out:**
- Resolution and evaluation (owned by `UNC.DEC.DEFAULT` and `UNC.DEC.EVAL`)
- Showing the mark on reports (owned by `RPT`)
- Release gating (owned by `TRUST`), which reads whether a decision is releasable

## Requirements

- **REQ-UNC.DEC.BIND-001** When `decide.bind_rule@1` runs on characteristics with no existing results under their current resolution, the system shall store the binding with rule ID and version and commit one journal event.
- **REQ-UNC.DEC.BIND-002** If any affected characteristic has a result, or had one in a stage that was removed, then `decide.bind_rule@1` shall fail with `results_exist_use_change_rule` and commit nothing.
- **REQ-UNC.DEC.BIND-003** When `decide.change_rule@1` runs, the system shall require a reason, store the new binding, mark every existing result under the old resolution, and every one of a removed stage, with `rule_changed_after_measurement` (old rule, new rule, reason, principal, journal time) and commit all of it as one journal event.
- **REQ-UNC.DEC.BIND-004** When an agent or script principal binds or changes a rule, the system shall record which kind of principal it was and its name, show both with every decision under the rule, also for the default of a tenant, and shall treat the binding like one of a person.
- **REQ-UNC.DEC.BIND-005** The commands `decide.adopt_rule@1` and `decide.set_default_rule@1` shall not refuse a caller for being no person, and their events shall name the kind of an agent or a script.
- **REQ-UNC.DEC.BIND-007** When a characteristic has results at a change of its rule, then every later decision on any of its results shall show that change with the earlier rule, the reason and the number of results there were, whatever ID a result has.
- **REQ-UNC.DEC.BIND-006** The `decide.set_default_rule@1` command shall be side-effect class A0 and shall be journaled with the previous and new tenant default.

## Acceptance criteria

- **AC-1** Given `fixtures/unc/dec/bind/plate.fidproj` (three characteristics, no results), when `fid decide bind-rule --chars C-1,C-2 --rule dr:simple-acceptance@1 --json` runs as a human, then both bindings exist and one `decide.bind_rule@1` event is journaled.
- **AC-2** (error path) Given C-1 now has a result, when `bind-rule` runs again on C-1, then it fails with `results_exist_use_change_rule` and the journal head is unchanged.
- **AC-3** (change) Given C-1 and C-2 each with a result, when `fid decide change-rule --chars C-1,C-2 --rule dr:guard-band(r=1)@1 --reason "customer request"` runs, then both results carry `rule_changed_after_measurement` with old and new rule, and exactly one `decide.change_rule@1` event is journaled.
- **AC-4** (error path) Given `change-rule` without `--reason`, then it fails with `reason_required`.
- **AC-5** (agent) Given a rule that an agent or a script bound, then a decision under it is releasable like one of a person and names the kind of its author, and `decide.adopt_rule@1` by the same caller is a record that names it.
- **AC-6** (MCP surface) Given the generated MCP tool list, then it contains `decide_bind_rule`, `decide_change_rule` and `decide_adopt_rule`; `decide_set_default_rule` follows when the bus projects its class.
- **AC-7** (replay) Given the journal from AC-1..3, when replayed in exact mode, then the outcome is `IDENTICAL`.

## Design

- **Registry command(s):** `decide.bind_rule@1` (W2; `chars: Vec<EntityId> | plan_default`, `rule: RuleRef`), `decide.change_rule@1` (W2; same plus `reason: UntrustedString(≤2000)`), `decide.adopt_rule@1` (W2; `binding_id`), `decide.set_default_rule@1` (A0; `rule: RuleRef`).
- **Data structures:** `RuleBinding { binding_id (UUIDv7), target, rule, provenance { author_kind, adopted_by } }`; `RuleChangeMark { old_rule, new_rule, reason, principal, at }` stored on results.
- **Algorithm:** validate rule against the catalog; query results under the target's current resolution in stable ID order; build all marks; commit atomically through the bus.
- **Errors:** `rule_not_found`, `char_not_found`, `results_exist_use_change_rule`, `reason_required`.
- **Determinism:** D0.
- **Performance budget:** change-rule marking 10,000 results in under 200 ms excluding fsync [unverified until measured].
- **Crate:** `fid-dec`.

## Test fixtures

`fixtures/unc/dec/bind/plate.fidproj`: synthetic project from a test helper (CC-BY-4.0).

## Build prompt

> In crate `fid-dec`, implement four registry commands, each journaled with command ID and result digest: `decide.bind_rule@1` (W2; CLI `fid decide bind-rule`; MCP `decide_bind_rule`), `decide.change_rule@1` (W2; `fid decide change-rule`; `decide_change_rule`), `decide.adopt_rule@1` (W2 with registry flag `human_only`; CLI only) and `decide.set_default_rule@1` (side-effect class A0; never on MCP; CLI only).
> bind_rule: validate the rule against the `fid-kdec` catalog; fail `results_exist_use_change_rule` if any target already has a result; else store `RuleBinding` and commit one event. change_rule: require an untrusted `reason` (≤ 2,000 chars, else `reason_required`); store the new binding and mark every existing result under the old resolution with `rule_changed_after_measurement {old_rule, new_rule, reason, principal, at}` in one atomic commit. Agent principals: bindings are `agent_proposal`, not releasable until a human adopts (CONSTITUTION C5); adopt and set_default reject agents with `principal_not_human`. set_default_rule journals previous and new tenant defaults.
> Tests with `fixtures/unc/dec/bind/plate.fidproj`: bind; bind refused once results exist; change marks both results in one event; missing reason; agent proposal then human adoption; generated MCP list excludes adopt and set-default; exact replay IDENTICAL. Support `--json` and `--dry-run`. No panics, no `unwrap`.

## Open questions

- **D-072 (2026-12-22):** no command here waits for a person. Where the Build prompt says otherwise, this page goes before it. The class A0 of `decide.set_default_rule@1` is still closed to agents and scripts by the bus policy (`CORE.BUS.POL.CLASS`), which changes in its own session; the handler refuses nobody.
- **A removed stage (2026-12-22):** its results are decided no more, but the data stays in the project and the file can be imported again. So a change of the rule needs its reason then as well, and marks them. A result that an undo took back before the change is not known to the project at that head and leaves no trace.
- Classing `decide.set_default_rule@1` as A0 (admin configuration) follows CONSTITUTION §3; if the steering group prefers W3, only the class changes.
- **Replay cannot tell whether a change marked every result.** A `decide.change_rule@1` or `decide.set_default_rule@1` entry lists the results it marked, but nothing in it says which results existed at that head, so an entry with a mark left out replays as `IDENTICAL`. Recording, for each affected characteristic, the number of its results and a SHA-256 over their sorted project-wide IDs at the parent head would make it checkable, if replay also gets the project state at that head.
- **The host does not see who wrote an entry.** The rules are rebuilt from the committed events, and the state view gives neither the principal kind nor the branch of an entry. `fid_dec::replay` compares them; the host cannot until the view carries them.
- A mark names the measurements that were stored under the result ID at the change (2026-12-22): the digest of the ID, which holds the file, the characteristic and the part, with the value and its unit. Importing the file again, with another name for the source, at another time or with other limits, keeps the mark. A mark can be lost in three ways, because a result then has another ID: a file that was changed by one byte; the same file with a column map that gives it a part label; and results that were exported with `export.results_aqdef@1` and imported again. The change stands at the characteristic as well (REQ-UNC.DEC.BIND-007), with the flag `rule_changed_after_results`, so no way of importing hides it. That does not hold back a release, because parts that are measured under the new rule have it too. The date of the change is not shown: the state view gives none. A report does not show it yet. For a changed file `unc.explain_result@1` then names the file that the same value of the characteristic is stored from as well (`same_value_from`). The same file imported with another column gives the same ID with another value; that one was not there, so it has no mark. A mark of an earlier event has no digests and stands at every result with its ID.
- The binding, the plan default and the marks go by `<plan>/<characteristic>`, because characteristic IDs are local to a plan. This leaf's text says only `EntityId`.
- **Characteristics of GD&T (2026-12-23).** The commands of this leaf know the characteristics that came with an import, and not yet those made with `gdt.create_characteristic@1`: binding a rule to one of those is `char_not_found`. The default of a plan or of the project does reach them: `check.decide_result@1` and `check.record_decision@1` use it where the call names no rule.

## Children

_Leaf: none._
