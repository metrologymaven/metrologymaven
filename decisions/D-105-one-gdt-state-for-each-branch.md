---
id: D-105
title: One GD&T state for each branch and changes by programs that everybody sees
status: proposed
raised_by: Review of the GDT commands on the bus
blocks: []
decide_by: 2026-12-22
updated: 2026-12-22
---

# D-105: One GD&T state for each branch and changes by programs that everybody sees

## Question

Who sees a tolerance, a datum or a result that a program changed, and what happens to a result when something that it was made from has changed since?

## Context

- `fid-gdt` had two layers inside each branch of the journal. A person read and wrote the lower one. Agents and scripts wrote an upper one, which persons did not see.
- `fid` in a terminal counts as a script. A person who changed a tolerance there did not find the change in the app, and two people got different answers for the same part.
- The journal has its own branches, and the session of an agent writes to one of them (`agent/<client>/<n>`). So the upper layer did not protect anybody from an agent. It only hid the edits of scripts.
- The layer had one more use: the profile of rules that a program published could not be selected before a person adopted it.
- A second result for the same characteristic and run was refused with `duplicate_result`. After a change of the tolerance a person had to make a new run.

## Options

| Option | For | Against |
|---|---|---|
| Keep the layer and show a hint | Nothing changes for old projects | Two people still get two answers |
| One state, without a word about programs | Simple | A program can widen a tolerance and nobody notices |
| One state, and every change of a program is named wherever the characteristic or its result is read | One answer, and a person sees what to look at | Longer results |

## Decision

The third option.

1. **One state.** The state of a branch is the same for everybody who reads it. What keeps an agent apart is its branch of the journal.
2. **Adoption stays.** A profile that a program published cannot be selected before it is adopted. Anybody may adopt it ([D-072](D-072-who-counts-as-a-person.md)).
3. **Changes are named.** `gdt.list_characteristics@1`, every check and `check.decide_result@1` give `changes` and `notice`. For each field, `changes` has the last old and new value, who changed it, when, and the value that a person gave last. All of it is read from the journal.
4. **Who did it.** A change says "changed by a script" or "changed by the assistant NAME", with the name that the assistant gives itself. Values that no person gave come first. This is information and holds nothing up. A wider tolerance comes before all others. "Wider" compares with what a person gave last and not with the step before, so two small steps do not hide a large one. Back at the value of the person, the change is not among them any more.
5. **One result for each run, stage and characteristic.** A stage is one piece ([D-099](D-099-one-stage-per-program-run.md)), so the check of the next piece leaves the result and the decisions of this one as they are. A check writes the digest of everything that it depends on: tolerance, datums, governing spec, rules, points, parameters, stage and program version.
   - The digest is the same: the check calculates again, compares, adds no result, and says who had the result made and when. If the outcome differs, that is an error to report (`result_not_reproduced`).
   - The digest differs: the check adds a new result that supersedes the old one of the same stage. The old one stays in the journal. Where a NONCONFORMS gave way to another outcome, the report says so on its first page.
   - A datum is measured again on every piece. A definition that differs only in the measured feature needs no `replace` where the old feature was not measured in the active stage, and it outdates no result of another piece. Another direction, type or label does.
   - A program run has one stage and replaces no result (`second_measurement_in_run`).
   - Results that an earlier version recorded name their stage in the event, and each counts for its own piece from now on, in the catalog too.
6. **Decisions.** A decision reads the limits as they are now and says when they changed after the check. If anything else changed that the value depends on, it is refused until the check runs again.
7. **Old projects.** An event with `branch: agent` stays readable and counts from now on. The list says once, at the top, how many of them there are. If a program had used an imported ID that a person used in another plan, that of the person counts, and the list names the ID.

## Consequences

- The members `branch` stay. New events have `working` there, except for a profile that a program published.
- Text of the specification that this replaces: `GDT.CHAR.RECORD` REQ-006, "Branches (pinned)" and "Voiding"; `GDT.CHAR.SPEC` "Branches" and "Gate"; `GDT.CHAR.MODEL.CMDS` "State" and its open question on the overlay; `GDT.CHAR.DPROF` REQ-006, AC-6, "Uniqueness" and "Branches".
- Tests that expected two layers now expect one:
  - `crates/fid-gdt/tests`: `char_cmds.rs` (step counts and `a_person_and_an_agent_have_one_state`, with the steps in `fixtures/gdt/model/cmds`), `datum.rs` (AC-5 and `a_person_and_an_agent_have_the_same_datums`, with the event in `fixtures/gdt/drf`), `spec.rs` (DPROF AC-6, `a_person_and_an_agent_have_the_same_characteristics`, `the_gate_is_the_same_for_everybody`), `dprof.rs` (`a_repoint_by_an_agent_holds_for_everybody_and_needs_an_adopted_profile`), `resolve.rs` (`a_profile_of_an_agent_is_chosen_only_after_adoption_and_then_holds_for_everybody`), `record.rs` (AC-9, stages, `agent_records_are_there_for_everybody`, `agent_then_person_is_a_duplicate_too`), `interp.rs`, `dim_radial.rs`, `dim_scalar.rs` and `drf_build.rs` (one test each).
  - `crates/fid-report/tests/balloon_char.rs` (`a_person_and_an_agent_work_on_one_state`) and `crates/fid-report-out/tests/balloon_pack.rs` (`the_pack_has_what_an_agent_made`).
- New tests: `crates/fid-compose/tests/gdt/one_state.rs` on the bus, and the reading of old projects in `crates/fid-compose/src/gdt/state.rs`.
- `ResultStore` still refuses a second record with `duplicate_result`. The project does not use it to keep results.

## Limits

- No command deletes a characteristic. When its creation is undone it is gone from the lists, without a note.
- The bus writes an entry for every call of a W2 command, so a repeated check adds an entry without a result.
- `gdt.get_result@1` gives the stored record only, without the changes.
- The program has no way yet to give an agent a client name, so the bus refuses every write of an agent (`agent_write_forbidden`). That nothing of an agent reaches a person rests on this until then.
- The program version is that of the package. Two builds of the same version count as the same program.
- The commands for balloons in `fid-report` read their events by the same rule but are not part of a project yet.
