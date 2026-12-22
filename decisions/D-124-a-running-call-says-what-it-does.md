---
id: D-124
title: A running call says what it does
status: accepted
raised_by: IO.RES.TRANS
blocks: []
decide_by: 2027-01-31
updated: 2026-12-22
---

# D-124: A running call says what it does

**Status: ACCEPTED 2026-12-22** (coordinating session, under D-052).

## Question

A first import or a first query of a large catalog takes many seconds, and the program says nothing until it is over. How does a person at a terminal, a client over MCP, a client of the running app and later the window see what a running command does?

How a call is stopped is not a part of this question. D-093 answers it: the caller hands a `CancelFlag` to the call, and the bus and the handler look at it.

## Context

- `CORE.JOB` has progress for commands that the bus runs as jobs. No shipped command is one: the bus of the program runs a command inside the call.
- `AUTO.SURF.JOBS` has the event `Progress { job, fraction, stage }` and hands it to its subscriber. The in-process transport never sends one, because it knows only the beginning and the end of a call.
- `fid mcp` writes progress notifications with a fraction and a total of 1.
- `AUTO.CLI.JOB` specifies a line on the terminal.

## Options

| Option | For | Against |
|---|---|---|
| A. Mark slow commands as jobs of `CORE.JOB` | Has progress and time limits | Whether a command is slow depends on the data; every caller would have to wait for a job and fetch its result, though nothing outlives the call |
| B. The caller hands a sink to the call, as it hands the flag of D-093, and the handler tells it each step | One way for each surface and each command; no thread in the bus; nothing changes for a handler that says nothing | The surface needs a thread that shows the steps while the call runs |
| C. Each surface measures and prints for itself | Nothing to build in the bus | Several ways, and none of them knows what the command does |

## Decision

**Option B.**

1. **One sink for one call**, beside the flag and passed in the same place:

   ```rust
   /// Hears what a running call does. Called from the thread of the handler; it must not wait for anything.
   pub trait StepSink: Send + Sync {
       /// `what` in words of the user and without numbers: "Reading results".
       fn step(&self, what: &str, done: u64, total: Option<u64>);
   }
   ```

   `HandlerCtx::step` calls it, and does nothing if there is none. A step returns nothing, so a result cannot depend on who listens.
2. **A step is words and counts.** The words are fixed text of the program, never text of a file. If the whole is not known, `total` is absent. Nobody works out a percentage from a guess.
3. **The same sentence on every surface**, made in one place: `Reading results: 12,000 of 100,000`, or `Reading results: 12,000` without a total.
4. **Who hears it.** The in-process transport gives out, before a send, a handle for the next submit (`Clone + Send + Sync`) with the cancel flag of D-093 and the last step. Each submit begins with a fresh one. A send returns only when the call is over, so whoever shows or stops a call holds the handle in another thread. The transport of the host and every wrapper pass it on. Between processes and for jobs, the event of `AUTO.SURF.JOBS` carries the step: its `fraction` becomes optional, and its `stage` is the sentence as text. Both show the same sentence.
5. **Terminal** (`AUTO.CLI.JOB`). After 2 seconds, on standard error, one line that is written over. If standard error is no terminal, or with `--json`, nothing at all. A command that says nothing shows `Still working (30 s)`. The line is gone before the answer is printed.
6. **MCP.** A client that gave a progress token gets the sentence as `message`. Its number `progress` has to rise with each notification, so it counts them, and there is no `total`. One is sent when the sentence has changed, at most once per second, and none after the answer. This holds for clients of every revision.
7. **The bus says one step itself:** `Saving`, when the handler has returned and the entry is written. It does not mean that it is too late to stop; that is decided under the commit lock (D-093 point 3).
8. **A job** says its steps in the same form. Its fraction is `done` of `total` if there is a total. For a call that ends with its caller, D-093 and this decision fulfil REQ-CORE-010 without a job.

## Consequences

- New leaf `CORE.BUS.WATCH` with `REQ-CORE.BUS-017`. `AUTO.CLI.JOB` changes: plain lines in a pipe are dropped, because a script takes them for errors.
- These nodes are built, so their text changes together with the code and by their owners: `CORE.BUS.API` (the operation of D-093 also takes the sink), `CORE.BUS.PIPE.HANDLER` (the context), `CORE.BUS.PORT`, `AUTO.SURF.INPROC` (the handle of point 4, and the detail of `cancelled`, which its envelope drops today, so that a command can say what stays), `AUTO.SURF.JOBS` (the event), `AUTO.CLI.OUT` (with `--json`, standard output stays empty if the program is ended at once), `AUTO.CTRL.WIRE` and `AUTO.CTRL.CLIENT` (an optional fraction), `AUTO.MCP.SESS` (the count in place of the fraction).
- The leaf is built after `call_cancellable` of D-093 is on the base.
- The commands that take long tell their steps one by one, each in its own node: first the imports of results, `stats import-history`, the first query of the catalog and the exports of a report. Until then they show the seconds.
