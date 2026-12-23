---
id: D-107
title: Replaying what a person recorded
status: accepted
raised_by: CORE.RPL.EXEC.REPORT (open question)
blocks: []
decide_by: 2026-12-22
updated: 2026-12-22
---

# D-107: Replaying what a person recorded

**Status: ACCEPTED 2026-12-22, autonomous under D-052.**

## Question

A replay runs every recorded command again. A project that a person made in the app is the normal case, and its entries say `human`. A replay has no person to ask, and no program may confirm one to itself (`AUTO.SURF.COMPOSE` AC-6). So today it runs those entries as a script. Commands that only a person may run are then refused, and imports name another kind of principal in their events. Both are `NOT_REPLAYABLE`, and the answer for the project is "not everything checked". How can such an entry be computed again without anything that could pass for a person?

## What a replay says, and what it does not

A replay checks the calculation: from the recorded inputs, the recorded command gives the recorded entry. It does not check who made the entry, nor that a person confirmed it. The entry says so, and whoever can write the file can write that. Only a signature can show it (`TRUST.ESIG`).

## Decision

1. **A type of its own.** `fid_bus::recorded_run::RecordedRun` is another type than `Bus` (and than `fid_replay::ReplayBus`, the interface of the replay loop). It takes no journal and no permit for a network, and keeps none that a caller could reach. It cannot be attached to a port, so no surface can call it.
2. **Two operations**, for a recorded command and for a recorded undo or redo. Each takes a `fid_journal::VerifiedEntry`: a header with its canonical hash and a payload that opens its commitments. Its fields are private. It comes from a journal that was read or from `VerifiedEntry::check`, which makes the same checks: schema and hash of the header, commitments, and the form of events and replay record. It proves that the parts belong together, not that anybody did what it says.
3. **The context.** The command, its parameters, the kind and the identity come from the entry. The handler gets a context with the recorded kind, because it may put it in an event. Only the handlers of the shipped composition run, and only those that have been audited (D-076, 9). The run returns no context and no principal. A handler gets both, as on every bus, and whoever makes a run chooses its handlers; that gives nobody more than a session table and a channel of his own already do.
4. **The result is no entry.** The caller gets the events, the outputs, the decisions and the names of the parts of the header in which the entry would differ. It gets no draft and no salts. (D-126 makes one exception, for running a branch again on another head.) Files that a command has prepared are discarded, never placed. The scratch project goes with the replay.
5. **Rights are checked, not granted.** The policy is asked whether this kind may run this command. If not, or if it could only have filed a request, the entry cannot have come about as it says: `DIVERGENT`. That holds only if the entry was made under the same rules: it names the registry of this program, and the context of its replay record holds the same digest of the policy matrix (`policy`), which the registry does not cover. Under other rules the entry is `NOT_REPLAYABLE`, so that a later change of rules accuses nobody. Rules that are neither in the registry nor in the matrix, such as that only a person may give a path of the computer, are not named by any entry. If one of them refuses the command, the entry is `NOT_REPLAYABLE` too.
6. **What is never run.** Every class but W1 and W2, for every kind. For an entry of a person also every command that writes to an approved root. Each is `NOT_REPLAYABLE` with the reason. `journal.protect_branch@1` is W3, so a project with a protected branch is "not everything checked", with that entry named.
7. **Files.** An import is run, because it gets the recorded copy. Every file that is not recorded is refused before it is looked at, for a person too, who could otherwise name any path of the computer. If the copy is missing or has another digest, the entry says so.
8. **The report says it.** `recorded_by` lists the kinds of principal in the replayed entries. For a person it adds: "The file says a person made these entries. This was not checked. IDENTICAL confirms the calculation, not an approval." No surface shows the outcome without it.

## What this protects against, and what not

It keeps our own program from passing a replay off as a person by mistake: the type can commit nothing, and nothing that comes out of it can be committed as it is. It does **not** stop an agent or a program that has these crates. `Journal::append` accepts a draft that says `human` from whoever calls it, with or without this type. A journal that somebody made up without a signature can therefore replay as `IDENTICAL`, if its calculations are right.

## Who can use it

Rust cannot allow one crate and refuse the others. The type gives nothing usable to a caller who has it, and a test searches the sources of the workspace for its name. Only the replay module of `fid-compose` may use it. Any other file fails the test, also in a crate that is added later, and also with a renamed or grouped import, because the module and the types have names that occur nowhere else. The test has examples that it must find.

The list of presence providers and its test stay as they are. `RecordedRun` implements no `HumanPresence`.

## Options

| Option | For | Against |
|---|---|---|
| A. **A bus type that cannot commit** (chosen) | Separated by types. Rights are checked, so an entry that no person could have made is found | A second way through the pipeline, which has to share its stages with `Bus` or the two will drift apart |
| B. A presence provider that says yes on a scratch bus | Little code | It is a program that confirms a person to itself. One mistake in what it is attached to is a forged approval |
| C. Run as a script and put the kind back in the events | Built today for new containers | Has to know every event that names a principal, and cannot run what only a person may |
| D. As today | Nothing new | "Not everything checked" for nearly every project |

## Consequences

- The stages of a commit are those of `Bus`: `RecordedRun` has one inside, over a journal that keeps the finished entry and appends nothing. So the two cannot drift apart.
- `CORE.BUS.PRIN` REQ-006 gets an exception: a replay does not run as `system`, but with the kind that the entry names.
- The rule that put the kind of a person back into the event of a new container is not needed any more.
- Changes of an agent are replayed in the same way, on the agent branch that the entry names, whose state they then see. What an agent wrote on another branch with the permission of a person (`agent_coedited`) is `NOT_REPLAYABLE`: the permission named its session, and a replay has another.
- An export by a person stays unchecked. It writes nothing into the project, so no later entry depends on it.

## Acceptance

- A project that a person made, with containers, an import and a form map, replays as `IDENTICAL`, and the report has the text of 8. With a protected branch the aggregate is `NOT_REPLAYABLE` and names `journal.protect_branch@1`.
- An entry of a script for a command that only a person may run is `DIVERGENT` under the registry of this program and `NOT_REPLAYABLE` under another one. Its handler does not run.
- An entry of W3 and an export of a person are `NOT_REPLAYABLE` with their reason, and their handlers do not run.
- A replay for a person opens no file of the computer that the entry names.
- A `compile_fail` test: a `RecordedRun` cannot be given to a port.
- The source test finds a use of the type in another crate, also a renamed and a grouped one.
- `ac6_the_workspace_ships_no_unlisted_presence_provider` passes unchanged.
