---
id: D-109
title: Which step of a program wrote an entry
status: accepted
raised_by: AUTO.RUN.CMP build
blocks: []
decide_by: 2026-12-22
updated: 2026-12-22
---

# D-109: Which step of a program wrote an entry

## Question

`program.compare_runs@1` compares two runs step by step (REQ-AUTO.RUN.CMP-001). It pairs what the runs did by step ID and iteration path, but an entry says neither. How does a run say it, so that no entry without a step gets another hash, and no existing journal has to be rewritten?

What there is today: the runner puts a `ProgramStepRef` with the program and the step beside each call. It is only there to route a call to the right stream, it has no iteration path, and the project's host does not pass it on to the bus: a `BusCall` has no field for it. The idempotency key of the step is a digest of both, from which neither can be read.

## Options

| Option | For | Against |
|---|---|---|
| A. An entry header of schema version 3 with `command.program_step` | The entry says it itself, from the moment it is committed, also in a run whose process died. Every reader of the journal sees it | A new header version in every reader and in the independent verifier. Older builds refuse a journal that holds one |
| **B. The run's outcome lists its steps** | No change to the journal. It also has room for the results of steps that write no entry | A run that was cut off has no outcome and so no list |
| C. Derive it by running the program's control flow again beside the entries | Nothing is stored | Needs the results of R0 and R1 steps, which the journal does not have, wherever a condition depends on one |

## Decision

B. A stays described for the case that other readers of the journal need the step.

### B. `project.finalise_run@1` carries the steps

1. The event of `project.finalise_run@1` gets a member `steps`: one row for each step that the runner handed to its bus, in that order. A step that a gate or its arguments stopped before has none.

   ```text
   {"iteration_path": [2], "step": "<step_id>", "entry": "sha256:.." | null, "result": "sha256:.." | null}
   ```

   `entry` is the hash of the entry the step wrote. A step that writes none has the digest of its canonical `result` instead. A step that failed is the last row and has no `result`. It has an `entry` if it was refused after its command had written one, as a step that wrote into a stage of another run.
2. The handler checks the rows against the branch before it accepts them: every command entry of the branch between `RunStarted` and the outcome is in exactly one row, apart from the operator's answers; the rows are in the order of the entries; and the command of the entry is that of the step in the program version the run names. No step may be there twice with the same turn. So every entry of the run is in the list once, beside a step that can have written it. The rest is what the runner saw and has no witness: which of two steps with the same command wrote an entry, the turn, whether a row of a step that wrote none is missing or was added, and the digest of a result.
3. An outcome without `steps`, as older builds wrote it, still reads. Comparing such a run answers `NOT_REPLAYABLE` and names the missing list (REQ-004). So does a run that has no outcome because its process died; the answer says that this run was cut off before it said what its steps did, and suggests running the part again.
4. No header changes, so no hash of any entry does. A long run makes one long event: the entry holds the list twice, as the parameter and in the event, which is about 3.2 MiB for 10,000 steps and 6.5 MiB for 20,000, of the 8 MiB of a payload. A list has at most 20,000 rows, and fewer if the turns are long. A longer run, or one whose list the handler refuses, still gets its outcome, with the reason in `steps_missing` instead of a list; it cannot be compared. The answers of `program.run@1` and of a batch say so too, as a warning, and so does whatever shows such a run or reports on it. An outcome has either the list or the reason, never both and never neither.
5. The handler refuses, each with its own message: a list without a step that wrote an entry, one with an entry twice, one with an entry of another run or branch, and a row whose entry was written by another command than the step holds. Each case has a test.

### A. If an entry has to say it itself

Follow the rule that REQ-CORE.JRN.ENTRY-015 set for version 2: a header is written in the lowest version that can hold what it records.

1. A command header may hold `program_step: {"iteration_path": [..], "step": "<step_id>"}`. A header that has it is version 3. The program and its version are not repeated: the branch `run/<run_id>` begins with them.
2. A header without it is written exactly as today, version 1 or 2, byte for byte. Its hash is therefore the same, which the golden entries of `CORE.JRN.ENTRY` show without a change.
3. Only the runner in the process may set it, for a call on the run's own branch. No port, client or channel has a field for it, and the bus refuses it on any other branch, or an agent could pass its own commands off as steps of a released program.
4. A reader that knows only versions 1 and 2 refuses version 3, as it refuses any unknown version. The independent verifier learns it in the same change.

## What the comparison needs besides

Knowing the step is one of three things that AUTO.RUN.CMP needs. The other two are rules for `CORE.RPL`, which REQ-AUTO.RUN.CMP-001 requires to be the only place that classifies. Both sides mean the following by them.

**Rule 1: identities that a run made itself.** Every run makes elements with new IDs, so the outputs of two runs on one part never have equal digests.

- An identity is *made by the run* if it first appears in an event of an entry of the run's branch, as D-080 finds it (`meta.recorded_elements`), or if it is the ID of the run or of its stage.
- Before two values are compared, each such identity is replaced by where it was made: `{step, iteration_path, event, path}`, the step and its turn, the number of the event in the entry, and the place in its body. The run and its stage are replaced by the words `run` and `stage`.
- An identity that was there before the run is not replaced. If it differs, the values differ.
- A digest of a value that holds replaced identities is taken again from the replaced value. It is not compared as it stands.
- An identity whose place cannot be found is a difference (`identity_without_a_place`), never an equality.

**Rule 2: the time of an import.** An import records when it ran.

- For each command and major version there is a list of the fields that hold the time of its run, and only those are left out. A value that is missing in one run and there in the other is a difference, also in such a field.
- A command that is not on the list has no such field. If its values differ in nothing but a time, they are reported as different. So a forgotten command is noticed and never taken for equal.
- A time that says something about the part, such as when it was measured, is on no list.

## Consequences

- AUTO.RUN.CMP can be built once `CORE.RPL` has the two rules. Nothing of it is built yet.
- With B, a run that is still going, or whose process died, cannot be compared or shown step by step from the journal. If the kiosk or a report needs that, A is the way, and B's rows then only add the results without an entry.
