---
id: D-081
title: One Run entity per run and a synchronous program.run
status: accepted
raised_by: AUTO.RUN.EXEC.CMD build
blocks: []
decide_by: 2026-12-22
updated: 2026-12-22
---

# D-081: One Run entity per run and a synchronous program.run

## Question

1. Which command writes a program run's Run entity, and which writes its outcome?
2. How does `program.run@1` send the many commands of a program, when a bus handler returns events and cannot call other commands?
3. What does `program.run@1` return while no job scheduler serves CLI commands across processes?

## Context

[AUTO.RUN.EXEC.BRANCH](../spec/auto/run/exec/branch/NODE.md) wrote the run record with `project.create_run@1`, whose built form takes a Run container under a Plan and has no place for the record. The run ledger of AUTO.RUN.BIND admits a run only from a `program.run@1` entry carrying `RunStarted`. Two commands would then state the same run, and could disagree.

## Options

| Option | For | Against |
|---|---|---|
| Widen `project.create_run@1` and keep `program.run@1` beside it | Matches the node text | Two entries claim one run; a container command gains fields it does not own |
| **`program.run@1` is the Run entity; `project.finalise_run@1` closes it** | One origin-checked entry per run; the ledger already reads it | `RunBus` needs one more call (`start_run`) |
| Run the steps inside the handler | One bus call | Handlers are pure; the steps would escape the gate, the policy and the journal |

## Decision

1. The first entry of `run/<run_id>` is `program.run@1` with `RunStarted`, which holds the whole run record. `project.finalise_run@1` adds `RunFinished` with the outcome, once, from the run's own principal on the run's own branch. Both effects are reserved for these commands.
2. The host's caller port runs the program: a dry run of `program.run@1` on the caller's branch, then the run branch, then `program.run@1` on it, then each step, then the outcome. Every call goes out on the caller's own channel, so the bus judges each step under the caller's principal. No step gains authority from being in a program.
3. `program.run@1` returns when the run ends, with `{run_id, branch, outcome, ...}` and no job ID. The job form stays an open criterion of AUTO.RUN.EXEC.CMD.

## Consequences

- A run that loses its process stays `pending` with the steps it committed. Nothing resumes it.
- Moving to a job later changes when the result arrives, not what is journaled.
- Agents have no run branch of their own yet, so an agent's run is refused at setup.
- `fid program run` exits 0 only when the run's outcome is `succeeded`, 5 when it was cancelled and 4 otherwise, although the call itself committed. `run-batch` and `resume-batch` exit 0 only when every entry succeeded.
- A trial without `program_digest` runs the open draft if there is one; any other run takes the newest released version. The result names the version and digest that ran.
