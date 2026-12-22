---
id: D-124
title: Running a branch again on another head
status: accepted
raised_by: CORE.RPL.RETGT.REBASE
blocks: []
decide_by: 2026-12-22
updated: 2026-12-22
---

# D-124: Running a branch again on another head

**Status: ACCEPTED 2026-12-22, autonomous under D-052. The engine is built; nothing in the program uses it yet.**

## Question

Somebody approves the work of a branch, but its target has moved on. The commands of the branch then have to run again on the new head, and what they give there becomes new entries. A replay (D-107) compares and gives no draft on purpose. What may come out here, whose name does it carry, and what does the person see who approves it?

## Decision

1. **Two parts.** The engine runs the commands on a scratch copy and returns drafts. It appends nothing and moves no head. The commit stage of the bus writes the drafts, all or none, each with `promoted_from`.
2. **The path.** Run again is what lies between the nearest common ancestor and the source head along the logical parents. The parent of an undo or redo is the state it led to, so a command that was undone is not on that path. Entries on it that change nothing in the project do not run and get no draft: a session header, a confirmation of a person's session, an undo or redo, a new branch, and a request for a promotion, which is on the branch that it asks for. The result lists the last three, because the person has to know that they stay behind.
3. **What is refused as a whole**, before anything runs, with the entry and the reason: a supersession, a promotion, or any command of the journal itself that (2) does not name; a command of a class other than W1 and W2; an entry with a human assertion, which was given for that entry only; and one whose recorded call is not whole (`RecordedCall::whole`). A part of a branch is never run as if it were the branch.
4. **The inputs are the recorded ones**: parameters, seed, clock, random bits and files. So a new element keeps its ID. If that ID is on the target already, the step is a conflict and says so; nothing is overwritten. This is also what a second promotion of a branch meets that was promoted this way before: its first steps are on the target already.
   A command that read the journal itself (`journal_tail`) is a conflict: what it read is not true of the target.
5. **Another result is no conflict.** The same command may give other values on another state. The step then says `DIVERGENT` and holds the digest of the result on the branch and on the target. There is no `EQUIVALENT`: that is for the same calculation on another machine. Here the project is another one, and a small difference has to be seen as well.
6. **The person sees that list first.** Whoever confirms a promotion has to be shown the steps with another result before confirming, and the confirmation has to name the result: `RebaseResult::digest`. Until a surface does so, `CORE.JRN.BR.PROMO` REQ-002 stands and refuses a promotion with such a step.
7. **The target is looked at again** when the drafts are written. If its head is not the one the trial ran on, nothing is written and the trial has to be made again.
8. **Whose name.** A draft names the principal of the source entry, because a handler may put it in an event, and because it is that principal's work. That a person adopted it is in the entry of the promotion. A draft grants nothing: the commit stage takes one only as part of a promotion that a person has confirmed.
9. **What a draft lacks.** Time, salts and sequence come from the commit stage. So does the logical parent: the drafts are in order, the first belongs on the target head and each other on the one before it.

## What this changes in D-107

`RecordedRun` gets an operation that returns a draft, for this use only. The other rules of D-107 stay: it appends nothing, it cannot be attached to a port, and only the replay module of `fid-compose` may name it, which the source test checks.

## Options

| Option | For | Against |
|---|---|---|
| A. **Run again, drafts to the commit stage** (chosen) | The target gets entries that its own state gives and that a replay can check | Takes the time of the commands |
| B. Copy the recorded events to the target | Fast | Values computed from another state would stand there as if they were right |
| C. Draw new IDs | A second promotion would not collide | The same element twice, and later steps that name the old ID fail |
| D. Refuse every step with another result | Simple | A branch could be promoted only where nothing it depends on has changed |

## Consequences

- To promote more work from a branch that was promoted this way before, start a new branch from the target.
- A branch with a step that cannot be replayed cannot be promoted onto a head that has moved.
