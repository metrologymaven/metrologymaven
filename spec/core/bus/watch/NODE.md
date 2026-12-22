---
id: CORE.BUS.WATCH
title: Steps of a running call
level: 3
parent: CORE.BUS
kind: task
status: leaf
phase: P0
size: S
owners: []
claimed_by:
satisfies: [REQ-CORE.BUS-017]
covers: []
depends_on: [CORE.BUS.API, CORE.BUS.PIPE, CORE.BUS.PORT]
side_effect: R0
determinism: N
cli: []
mcp: []
journal: []
updated: 2026-12-22
---

# CORE.BUS.WATCH: Steps of a running call

## Purpose

The one way in which a surface hears what a call does while it runs in the same process (D-124). The caller hands a sink to the call beside the cancel flag of D-093. The handler tells it each step. The terminal, MCP and the window show the same sentence.

## Scope

**In:** the trait of the sink; the step and its sentence; the way from the port to the context of the handler; the step that the bus says itself.

**Out:** stopping a call (D-093); the line on the terminal (`AUTO.CLI.JOB`); the event (`AUTO.SURF.JOBS`, `AUTO.SURF.INPROC`); notifications (`AUTO.MCP.SESS`); which command says what (the node of each command); work that outlives a call (`CORE.JOB`).

## Requirements

- **REQ-CORE.BUS.WATCH-001** When a handler tells a step, the bus shall hand its words, its count and, if there is one, its total to the sink of that call and to no other.
- **REQ-CORE.BUS.WATCH-002** If a call has no sink, then telling a step shall do nothing.
- **REQ-CORE.BUS.WATCH-003** The system shall make the sentence of a step in one place, from the words and the counts with a comma between thousands, and without a percentage.
- **REQ-CORE.BUS.WATCH-004** The events and the result of a call shall be the same with and without a sink.
- **REQ-CORE.BUS.WATCH-005** When the handler of a call that writes has returned, the bus shall tell the step `Saving` before it writes the entry.
- **REQ-CORE.BUS.WATCH-006** If a sink panics, then the call shall go on without it.
- **REQ-CORE.BUS.WATCH-007** Every port that hands a call on to another one shall hand on its sink.

## Acceptance criteria

- **AC-1** Given two ports with a sink each and a test handler that tells 0, 1 and 2 of 3, when both run at the same time, then each sink has exactly the three steps of its own call, in order.
- **AC-2** Given the counts (12000 of 100000), (12000 without a total) and (0 of 0) with the words `Reading results`, then the sentences are `Reading results: 12,000 of 100,000`, `Reading results: 12,000` and `Reading results: 0 of 0`.
- **AC-3** Given fixed sources of IDs, time and seed, when a command that tells steps runs with and without a sink, then the events and the results of both are byte-identical. (The salts of an entry are random and are not compared.)
- **AC-4** Given a W2 test command and a journal double that records when `append` begins, then `Saving` is told before; given an R0 command and a dry run, then it is not told.
- **AC-5** (error path) Given a sink that panics at the first step, then the call ends with its real result, and the sink is not called again.
- **AC-6** Given the transport of the composed host, when a test command tells a step, then the event of `AUTO.SURF.JOBS` arrives with the sentence while the command still runs.

## Design

- **Registry command(s):** none.
- **Interface** in `fid-bus-api`: `trait StepSink: Send + Sync { fn step(&self, what: &str, done: u64, total: Option<u64>); }` and `fn sentence(what: &str, done: u64, total: Option<u64>) -> String`. `BusPort::call_cancellable` of D-093 takes `steps: Option<Arc<dyn StepSink>>` beside the flag; `call` passes none. There is no default that drops it.
- **Bus:** the sink goes with the channel of the call, as the token does. `HandlerCtx::step(what, done, total)` calls it; the context stays `Clone` and `Debug`. After the first panic of a sink it is not called any more.
- **What a sink owes:** it takes no lock that is held while something is written or drawn. It keeps the last step and returns; whoever shows it looks from another thread.
- **What a handler owes:** no pause, no number in the words, and no step for each row: one for each block of rows, file or table. It then looks at the cancel token (D-093 point 4).
- **Service crates** that do not link the bus take `&mut dyn FnMut(u64, Option<u64>) -> bool`, which says whether to go on. The composition connects it to the context.
- **Errors:** none of its own.
- **Determinism:** N for the steps; the result keeps the class of its command.
- **Performance budget:** a step without a sink costs less than 100 ns [unverified until measured].
- **Crates:** `fid-bus-api`, `fid-bus`.

## Test fixtures

Probe commands of the bus tests, a journal double, and sinks that record or panic.

## Build prompt

> In crate `fid-bus-api` add `trait StepSink` and `sentence` as in the Design, and give `BusPort::call_cancellable` (D-093) the parameter `steps: Option<Arc<dyn StepSink>>`; `call` passes `None`. In `fid-bus` carry the sink with the channel of the call into `HandlerCtx` and offer `HandlerCtx::step(what, done, total)`, which does nothing without a sink and stops calling one that panicked. Tell `Saving` between the handler and the write of the entry, for calls that write and are no dry run. Every port that wraps another one hands the sink on. In `fid-surface` the in-process transport turns a step into `BusEvent::Progress` with the sentence as `stage` and no fraction if there is no total. Write AC-1 to AC-6 as tests first. Constraints: no panic, no `unsafe`, no `unwrap`/`expect` (CONSTITUTION §8); a result must not depend on the sink. Spec: `spec/core/bus/watch/NODE.md`, decision D-124.

## Open questions

- `AUTO.SURF.INPROC` runs a call inside `send`, so whoever wants the events has to take them from another thread, or give the transport a sink of its own before the send. The owner of that node decides how.
- A handler inside one long SQL statement cannot tell a step. SQLite has a progress callback; the store decides whether to offer it with the first query of the catalog.

## Children

_Leaf: none._
