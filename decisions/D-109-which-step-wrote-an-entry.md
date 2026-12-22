---
id: D-109
title: Which step of a program wrote an entry
status: proposed
raised_by: AUTO.RUN.CMP build
blocks: [AUTO.RUN.CMP]
decide_by: 2027-01-15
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

## Decision (proposed: B; A if other readers need it)

### B. `project.finalise_run@1` carries the steps

1. The event of `project.finalise_run@1` gets a member `steps`: one row for each step that the run sent, in the order they were sent.

   ```text
   {"iteration_path": [2], "step": "<step_id>", "entry": "sha256:.." | null, "result": "sha256:.." | null}
   ```

   `entry` is the hash of the entry the step wrote. A step that writes none has the digest of its canonical `result` instead. A step that failed is the last row and has no `result`. It has an `entry` if it was refused after its command had written one, as a step that wrote into a stage of another run.
2. The handler checks the rows against the branch before it accepts them: every command entry of the branch between `RunStarted` and the outcome is in exactly one row, apart from the operator's answers; the rows are in the order of the entries; and the command of the entry is that of the step in the program version the run names. So the list cannot claim anything about an entry that the journal does not bear out. The digest of a result has no such witness: it is what the runner saw.
3. An outcome without `steps`, as older builds wrote it, still reads. Comparing such a run answers `NOT_REPLAYABLE` and names the missing list (REQ-004), and so does a run that has no outcome.
4. No header changes, so no hash of any entry does. A long run makes one long event: 10,000 steps are about 2 MB, within the 8 MiB of a payload.

### A. If an entry has to say it itself

Follow the rule that REQ-CORE.JRN.ENTRY-015 set for version 2: a header is written in the lowest version that can hold what it records.

1. A command header may hold `program_step: {"iteration_path": [..], "step": "<step_id>"}`. A header that has it is version 3. The program and its version are not repeated: the branch `run/<run_id>` begins with them.
2. A header without it is written exactly as today, version 1 or 2, byte for byte. Its hash is therefore the same, which the golden entries of `CORE.JRN.ENTRY` show without a change.
3. Only the runner in the process may set it, for a call on the run's own branch. No port, client or channel has a field for it, and the bus refuses it on any other branch, or an agent could pass its own commands off as steps of a released program.
4. A reader that knows only versions 1 and 2 refuses version 3, as it refuses any unknown version. The independent verifier learns it in the same change.

## What the comparison needs besides

Knowing the step is one of three things that AUTO.RUN.CMP lacks. The other two are not the journal's:

- **Identities.** Every run makes elements with new IDs, so the outputs of two runs on the same part never have equal digests. The comparison replaces each identity that the run itself made by the step and the place where it was made, as D-080 already finds them (`meta.recorded_elements`: step, event, path). Two runs of one program then name the same thing alike.
- **Times.** An import records when it ran. The comparison leaves out the time of an import, by a list of fields for each command that has one. A command that is not on the list and differs is reported as different, never as equal.

Both belong into the classification rules of `CORE.RPL`, which REQ-AUTO.RUN.CMP-001 requires to be the only ones.

## Consequences

- With B, AUTO.RUN.CMP can be built once `CORE.RPL` takes such a replacement and such a list. Nothing of B, A or the comparison is built.
- With B, a run that is still going, or whose process died, cannot be compared or shown step by step from the journal. If the kiosk or a report needs that, A is the way, and B's rows then only add the results without an entry.
