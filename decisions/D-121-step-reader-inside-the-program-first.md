---
id: D-121
title: The STEP reader runs inside the program first
status: accepted
raised_by: IO.CAD.STEP.CMD
blocks: []
decide_by:
updated: 2026-12-22
---

# D-121: The STEP reader runs inside the program first

**Status: ACCEPTED 2026-12-22 by the coordinating session (D-052). It narrows nothing: REQ-IO.CAD-010 stays as it is and stays open.**

## Question

REQ-IO.CAD-010 wants CAD readers in a process of their own, so that a crash or a hang fails one import and not the program. That process (`IO.CAD.WORKER`) does not exist, and without a reader nobody can open a STEP file. May the first `import.cad_step@1` read inside the program?

## Context

- The requirement was written when a foreign kernel in C++ was expected to read the files. By D-024 (option C) the reader is our own Rust. It has no `unsafe`, so a hostile file cannot corrupt the memory of the program. What is left is a panic, a loop without end, too much memory and a deep recursion.
- A process of its own needs a sandbox and limits on each operating system, which are not ready.
- A command that is in use has a contract: its parameters, its answer, its event, its IDs. A later move must not change them.

## Decision

`import.cad_step@1` may read inside the program, on these conditions:

1. **Limits before work.** File size, number of entities, nesting, points and tracked memory are limited by the budget of `IO.REG.LIMITS` and by lower caps that belong to the STEP reader. A limit that is reached ends the import with `limit_exceeded` and names the limit.
2. **A thread of its own** with a stack of a fixed size. The reader has no recursion whose depth the file decides.
3. **A panic is a defect and is still caught:** where the thread unwinds, the import fails with `reader_crashed`. In a build with `panic = "abort"` it ends the program. Fuzzing, not this net, is what is relied on: every entry point of the reader has a fuzz target, and the node says how long it ran and what was found, or that it has not run.
4. **Cancellation** by D-093. The reader looks at the token between entities and faces. A step inside one library call that cannot look is named in the node with its measured duration.
5. **The project is unchanged after every failure.** Nothing is staged before the whole file has been read. Blobs that no entry refers to may stay in the store (D-093, 4).
6. **The answer says where it ran:** `isolation: in_process`. When the worker is there it says `worker`. Nothing else in the parameters, the answer, the event, the IDs or the digests depends on it.
7. **The requirement stays open.** `IO.CAD.WORKER` and REQ-IO.CAD-010 are not marked as built, REQ-IO.CAD.STEP.CMD-002 is marked as open in its node, and `IO.CAD.STEP.CMD` gets no `built_in:` until the worker reads.

The worker then calls the same library function with the same bytes, and the command calls the worker.

## Options

| Option | For | Against |
|---|---|---|
| A. **Inside the program first** (chosen) | A STEP file can be opened now; the rest of the chain can be tested on real parts | A loop that the token does not reach holds one thread; memory is counted by the reader and not enforced by the system |
| B. Wait for the worker | The requirement is met from the first day | Three more nodes on three operating systems before the first body is seen |
| C. A process without a sandbox and limits | A crash is contained | Looks like the requirement and is not |

## Consequences

- Readers that contain foreign native code are not covered by this record and need the worker.
- `IO.CAD.IGES` may use the same way under the same conditions.
