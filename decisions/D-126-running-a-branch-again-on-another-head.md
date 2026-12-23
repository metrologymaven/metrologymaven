---
id: D-126
title: Running a branch again on another head
status: accepted
raised_by: CORE.RPL.RETGT.REBASE
blocks: []
decide_by: 2026-12-22
updated: 2026-12-22
---

# D-126: Running a branch again on another head

**Status: ACCEPTED 2026-12-22, autonomous under D-052. The engine is built; nothing in the program uses it yet.**

## Question

Somebody approves the work of a branch, but its target has moved on. The commands of the branch then have to run again on the new head, and what they give there becomes new entries. A replay (D-107) compares and gives no draft on purpose. What may come out here, whose name does it carry, and what does the person see who approves it?

## Decision

1. **Two parts.** The engine runs the commands on a scratch copy and returns drafts. It appends nothing and moves no head. The commit stage of the bus writes the drafts, all or none, each with `promoted_from`.
2. **The path.** Run again is what lies between the nearest common ancestor and the source head along the logical parents. It is the path of the undo tree (`CORE.JRN.UNDO`): the commands that lead to the state. A command that was undone is not on it. An undo, a session header and the confirmation of a person's session stand for the state before the next command; the bus writes the last two without a logical parent, so the raw parents of the entries are not enough. A new branch and a request for a promotion are commands that change nothing in the project; a request is on the branch that it asks for. They do not run and get no draft, and the result lists them.
3. **What is refused as a whole**, before anything runs, with the entry and the reason: a supersession, a promotion, or any command of the journal itself that (2) does not name; a command of a class other than W1 and W2; an entry with a human assertion, which was given for that entry only; and one whose recorded call is not whole (`RecordedCall::whole`). A part of a branch is never run as if it were the branch.
4. **The inputs are the recorded ones**: parameters, seed, clock, random bits and files. So a new element keeps its ID. If that ID is on the target already, the step is a conflict and says so; nothing is overwritten.
   A command that read the journal itself (`journal_tail`) is a conflict: what it read is not true of the target.
5. **Another result is no conflict.** The same command may give other values on another state. The step then says `DIVERGENT` and holds the digest of the result on the branch and on the target. There is no `EQUIVALENT`: that is for the same calculation on another machine. Here the project is another one, and a small difference has to be seen as well.
6. **The person sees that list first.** Whoever confirms a promotion has to be shown the steps with another result before confirming, and the confirmation has to name the result: `RebaseResult::digest`. Until a surface does so, `CORE.JRN.BR.PROMO` REQ-002 stands and refuses a promotion with such a step.
7. **The target is looked at again** when the drafts are written. If its head is not the one the trial ran on, nothing is written and the trial has to be made again.
8. **Whose name.** A draft names the principal of the source entry, because a handler may put it in an event, and because it is that principal's work. That a person adopted it is in the entry of the promotion. A draft grants nothing: the commit stage takes one only as part of a promotion that a person has confirmed.
9. **What a draft lacks.** Time, salts and sequence come from the commit stage. So does the logical parent: the drafts are in order, the first belongs on the target head and each other on the one before it.

10. **The inputs are compared.** The draft has the replay record of the new run. If it read anything else than recorded, or its record has another context (namespace, policy), that is a conflict, also if the result is the same. If the draft is of another command, for another principal or with other arguments, the program is wrong and there is no result.
   - The result that is compared is everything the entry says of what the command did: events and the stage that each came from, outputs with their values, decisions, the digests that it names as inputs, algorithms and determinism.
   - The first entry of an agent's branch also holds the event with which the bus made that branch. It is nothing that the command did, so it is not compared, and a draft with such an event is refused: the copy on the target makes no branch. (Added 2026-12-23, when the engine first ran on real projects.)
   - An entry can say that its arguments were chosen after a reading (`consumed_r1`, D-031). The reading was one of the branch, and the target may give another. The command runs, the draft keeps the digests of the readings, and the step is marked `used_a_reading`, so that the person is told.
11. **A second promotion.** An agent goes on working on its branch after its first proposal was accepted, so this is the normal case. A command that the target has taken over already does not run again and gives no draft; the result lists it with the entry on the target. For that, an entry that the commit stage writes from a draft says where it comes from: `promoted_from`, the source head, and `promoted_entry`, the source entry (`CORE.JRN.ENTRY` REQ-023).
   - A copy may be copied again, from a trial branch to main. So two entries count as the same work if they lead to the same first entry along `promoted_entry`.
   - Only copies on the target since the common ancestor count. If somebody has undone one there, it is not on the path of the target, and the command runs again as a normal step.
   - If the entry on the target has another command, other arguments or another seed than the one it names, the project is damaged and nothing runs.
   - It does not matter that the copy may have given another result: the person who took it over has seen that.
12. **Undone on one side only.** An undo is a decision of somebody, and a promotion must not reverse it without a word.
   - A command of the branch that was undone on the target, itself or as a copy, runs and is marked `undone_on_target`: the promotion would bring it back.
   - A command that was undone on the branch and that the target still has stays there: a promotion adds and does not undo. The result lists it as `kept`.
   Only undos on the two branches themselves count, not those on others that they were started from.
13. **What the person is shown, in words**: the steps with another result (5), those that were undone on the target (12) or chosen after a reading of the branch (10), what stays behind (2), what is taken over already (11) and what the target keeps (12). `RebaseResult::to_show` says whether there is any of it. Without it the person may just as well think that the target gets what the branch shows.
    - **Both have changed the same element** (added 2026-12-23): a step that writes an element which an entry of the target has written since the ancestor names the last such entry for each element (`over`). Its own result can be the same as on the branch, as with a new name, and what the target had is gone all the same.
14. **Limits.** 10,000 steps, and 256 MiB for all drafts together, since they are in memory until they are written. The steps that were taken over before count as well, because the ancestor does not move: a branch that has given its target 10,000 commands is at its end, and the next work belongs on a new one.

## What this changes in D-107

`RecordedRun` gets an operation that returns a draft, for this use only. The other rules of D-107 stay: it appends nothing, it cannot be attached to a port, and only the replay module of `fid-compose` may name it, which the source test checks.

## Options

| Option | For | Against |
|---|---|---|
| A. **Run again, drafts to the commit stage** (chosen) | The target gets entries that its own state gives and that a replay can check | Takes the time of the commands |
| B. Copy the recorded events to the target | Fast | Values computed from another state would stand there as if they were right |
| C. Draw new IDs | Nothing collides | The same element twice, and later steps that name the old ID fail |
| D. Refuse every step with another result | Simple | A branch could be promoted only where nothing it depends on has changed |

## Consequences

- The `Rebaser` interface of `CORE.JRN.BR.PROMO` returns a list of steps or a text. It has to return the whole result, or its lists do not reach the person.
- Between two promotions the branch does not see what else happens on the target. The common ancestor stays the old one, so each trial looks at the whole branch again; only the new commands run.
- A branch with a step that cannot be replayed cannot be promoted onto a head that has moved.
