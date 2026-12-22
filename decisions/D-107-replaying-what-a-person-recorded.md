---
id: D-107
title: Replaying what a person recorded
status: proposed
raised_by: CORE.RPL.EXEC.REPORT (open question)
blocks: []
decide_by:
updated: 2026-12-22
---

# D-107: Replaying what a person recorded

**Status: PROPOSED. Nothing of it is implemented.**

## Question

A replay runs every recorded command again. A project that a person made in the app is the normal case, and its entries say `human`. A replay has no person to ask, and no program may confirm one to itself (`AUTO.SURF.COMPOSE` AC-6). So today it runs those entries as a script. Commands that only a person may run are then refused, and imports name another kind of principal in their events. Both are `NOT_REPLAYABLE`, and the answer for the project is "not everything checked". How can such an entry be computed again without anything that could pass for a person?

## What a replay says, and what it does not

A replay checks the calculation: from the recorded inputs, the recorded command gives the recorded entry. It does not check who made the entry, nor that a person confirmed it. The entry says so, and whoever can write the file can write that. Only a signature can show it (`TRUST.ESIG`).

## Recommendation

1. **A bus of its own.** `fid_bus::replay::ReplayBus` is another type than `Bus`. It has a command table, handlers and a state, and **no journal to append to**: no field, parameter or method of it takes one. It cannot be attached to a port, so no surface can call it.
2. **One operation.** `replay(&VerifiedEntry, &ScratchState) -> Replayed`. The entry has been read from a journal and checked against its hash and commitments; `fid_journal::VerifiedEntry` cannot be made in another way. The bus takes the kind and the identity from it and makes the context of the handler itself. The context is never handed out, and neither is a principal.
3. **The name.** The context says `recorded human`, not `human`: `HandlerCtx::principal` gives the recorded kind, because a handler may put it in an event, and `HandlerCtx::is_replay` is true.
4. **The result is no entry.** `Replayed` holds the events, the outputs, the decisions and the hash that the entry would have. It holds no draft and no salts, and nothing turns it into an `AppendRequest`. The scratch project goes with the replay.
5. **Rights are checked, not granted.** The bus asks the policy what this kind may do with this command. If a person could not have run it that way, or would have had to file a request, the entry is `DIVERGENT`: it cannot have come about as it says. The same holds for every other kind.
6. **What is never run.** W3, S1, A0, X1, I1, D1 and M1, for every kind. For an entry of a person also every command that writes to an approved root. Each is `NOT_REPLAYABLE` with the reason. An import is run, because it reads the recorded copy and nothing outside the scratch project (REQ-CORE.RPL.EXEC.REPORT-012). If the copy is missing or has another digest, the entry says so; the original place is never read.
7. **The report says it.** Next to `signature` and `trusted_head` comes `recorded_by`: the kinds of principal in the replayed entries, with the text that the replay did not check them. No surface shows the outcome without it.

## Who can call it

Rust cannot allow one crate and refuse the others. Two things take the place of that:

- The type gives nothing to a caller who has it: no context, no principal, no entry.
- A test searches the sources of the workspace for the path `fid_bus::replay`. It may stand in `fid-replay` and in the replay module of `fid-compose` only. Any other crate fails it, also one that is added later: the test lists who may use the type and searches all the rest. It has a fixture that it must find.

The list of presence providers and its test stay as they are. `ReplayBus` implements no `HumanPresence`.

## Options

| Option | For | Against |
|---|---|---|
| A. **A bus type that cannot commit** (proposed) | Separated by types. Rights are checked, so an entry that no person could have made is found | A second way through the pipeline, which has to share its stages with `Bus` or the two will drift apart |
| B. A presence provider that says yes on a scratch bus | Little code | It is a program that confirms a person to itself. One mistake in what it is attached to is a forged approval |
| C. Run as a script and put the kind back in the events | Built today for new containers | Has to know every event that names a principal, and cannot run what only a person may |
| D. As today | Nothing new | "Not everything checked" for nearly every project |

## Consequences

- `CORE.BUS.PRIN` REQ-002 and REQ-006 get an exception for this bus: the kind comes from a verified entry, and a replay does not run as `system`.
- The stages of `Bus::run` that both need become functions of their own: resolve, validate, authorise, precondition, handler, effects, and the build of the entry.
- Changes of agents can be replayed in the same way, once `fid-compose` has agent branches.
- An export by a person stays unchecked. It writes nothing into the project, so no later entry depends on it.

## Acceptance

- A project made by a person with containers, an import, a form map and a protected branch replays as `IDENTICAL`, and the report lists `human` under `recorded_by` as not checked.
- An entry with the kind `human` for a command that a person cannot run that way, and an entry of an agent for a human-only command, are `DIVERGENT`.
- An entry of each class in 6 is `NOT_REPLAYABLE` with its reason, and its handler does not run.
- A `compile_fail` test: `ReplayBus` cannot be given to a port, takes no journal, and `Replayed` cannot be appended.
- The source test finds a use of `fid_bus::replay` in another crate.
- `ac6_the_workspace_ships_no_unlisted_presence_provider` passes unchanged.

## Decision

_Open._ Until it is accepted, such entries stay `NOT_REPLAYABLE` and the exit code stays 10.
