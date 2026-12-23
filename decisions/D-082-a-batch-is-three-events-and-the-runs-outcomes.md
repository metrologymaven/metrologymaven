---
id: D-082
title: A batch is three events and its runs' own outcomes
status: accepted
raised_by: AUTO.RUN.BATCH build
blocks: []
decide_by: 2026-12-22
updated: 2026-12-22
---

# D-082: A batch is three events and its runs' own outcomes

## Question

Where is the state of a batch kept, so that a batch cut off with its process can be resumed and never says something its runs do not?

## Options

| Option | For | Against |
|---|---|---|
| Journal every state change of every entry | The record reads directly | A process that dies leaves `running` for ever; a state can contradict the run |
| **Journal only which run an entry has; read the outcome from the run** | One source for an outcome; an interruption is visible | Reading a batch reads the project's runs |

## Decision

1. `program.run_batch@1` writes `BatchStarted`: the program version, every binding and the stop rule, after every binding was prepared. `project.record_batch_run@1` writes `BatchRunRecorded` before an entry's run starts, or with the refusal if it could not start. `program.resume_batch@1` writes `BatchResumed`. The three effects are reserved for these commands.
2. No event says how an entry ended. Its state follows from the outcome on `run/<run_id>`. A run without an outcome is `running`, also when its process is gone. Resuming runs such an entry again as a new run.
3. The host issues the commands as for one run ([D-081](D-081-one-run-entity-and-a-synchronous-program-run.md)), so `program.run@1` stays the only command that starts a run, and the call returns when the batch has ended.
4. `program.resume_batch@1` without a batch ID takes the newest batch with an entry left to run, because the caller of an interrupted batch never saw its ID. A batch whose open entries all could not start did answer its caller, so it comes after every other.
5. Every entry may have the serial of its part ([D-099](D-099-one-stage-per-program-run.md), 11): `serial` of a listed binding, or the column `{serial}` of the table. The column has the name of the placeholder it fills. No parameter can have that name, so a parameter called `serial` keeps its own column. `BatchStarted` keeps the serials, `program.run@1` gets them, also after a resume, and the result shows them in every entry and, once an entry has one, in a column `serial` of the results table.
6. Before the first run, the files that the rows will write are compared with one another as well as with the disk. Two rows with one file, also through a link or with names that differ only in capitals, refuse the batch with `output_unusable`. The same serial twice is allowed if `{run}` keeps the files apart.
7. `BatchStarted` keeps the digest of every file of a part. A row whose file holds something else when its turn comes, for example after a resume, does not run: its entry fails with `input_changed`, because another part would be measured under the old row and serial. So does one whose start is refused after its check, because a file was replaced, went or appeared in between. A resume tries it again and runs it once the file is back. Rows that measure one file, or files with the same content, are allowed, but the result lists them in `warnings` (`same_file`, `same_content`). A batch that an older build started has no digests and is not checked.
8. `program.show_batch@1` gives the same result as the end of a batch, at any time, and `program.list_runs@1` lists the runs of the project with the batch and row of each. Both only read the journal. In a project that is open for writing, a run without an outcome is `failed` with the reason `interrupted`, since no other process can be running it. In one that is open for reading it is `running`, with the reason `no_outcome_yet`. `program.show_batch@1` says the same of such an entry, with the reason, and a resume runs it again.

## Consequences

- An entry whose start was refused is `failed` with its reason and has no run. A resume tries it again, because the reason may be gone.
- Batches run one after the other in the caller's process. The CORE job form and `fid job cancel-job` wait for a job scheduler that serves `fid` processes.
- An entry that was cut off after it wrote a file named by its serial writes it again: a resume first gives the file of the cut-off run another name ([D-125](D-125-the-report-of-a-program-run.md), 11). If a file of that name is there that this run did not write, or that somebody changed since, the entry is refused with `output_unusable` and the others run, or the batch stops there with `stop_on_failure`. Once the file is moved, another resume runs it.
