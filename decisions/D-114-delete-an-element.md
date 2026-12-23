---
id: D-114
title: What deleting an element means
status: accepted
raised_by: CORE.PRJ.TREE and GEO.FRAME.CMD
blocks: []
decide_by:
updated: 2026-12-22
---

# D-114: What deleting an element means

**Status: ACCEPTED with two additions, 2026-12-22. Built but for the statistics of rule 11 and rule 12; see `CORE.DEP.DELETE`.**

## Question

A user can make elements but cannot take one away. What does deleting do to the element, to its history and to what was made from it?

## Context

- No command deletes an element. `journal.undo@1` takes back the last commands, in their order, so an old mistake cannot be removed alone. Hiding (`project.set_visibility@1`) leaves the element in every list and every calculation.
- `geo.delete_frame@1` refuses while anything uses the frame. An element that is outdated still uses it, so a frame can be blocked by elements that nobody wants and nobody can remove.
- The Record Journal only grows. A released result must stay checkable with everything it was computed from.
- `project.show_dependencies@1` already knows what was made from what.

## Options

| Option | For | Against |
|---|---|---|
| A. **Out of the current state, never out of the history; refused while something current depends on it** (proposed) | Nothing current loses its ground; one undo brings it back; the journal stays whole | The user has to delete from the end of a chain, or name the whole chain |
| B. Delete with everything made from it | One step | A click on a point set takes away an inspection |
| C. Delete and mark what depends on it as outdated | Never refuses | Leaves elements that nothing can compute again |
| D. Erase from the history too | Frees space, removes personal data | Breaks the hash chain and every proof (`REQ-CORE.JRN`); a question for retention, not for this command |

## Recommendation

Option A, as `project.delete_element@1` (W2).

1. **What it does.** The element leaves the tree, the lists, the picture and every new calculation, in all stages. Its values and its entries stay in the journal and in older states. `journal.undo@1` brings it back with its ID, its name and its place.
2. **What blocks it.** Everything current that needs it, **in every stage**, because rule 1 deletes in all of them: elements made from it, results of scan commands, selections on it, stored queries that name it, CAD groups and layers with it as a member, alignments, program steps, bindings of rules and characteristics, and saved views that name it. "Current" is said of the state on this branch. An element that is outdated, failed or not computed does not block by itself, but see rule 4.
3. **The refusal names them.** `precondition/false` with the names and IDs of what depends on it, at most 100 and the total number, so the user knows what to do next.
4. **Several at once.** The command takes a list. What depends only on elements of the same list does not block. An outdated element that depends on a deleted one would keep an input that is gone; therefore it has to be in the list too. The refusal lists it apart, as "outdated, delete with it", and the dry run shows the full list, so that one more step does it.
5. **Never silently more.** The command deletes exactly what was named. The program may offer the longer list; the user sends it.
6. **Signed and released results.** An element that a signed or released record rests on is refused on that branch, whatever its state. Records and reports that were issued do not change.
7. **Frames.** `geo.delete_frame@1` keeps its rule. A frame that is used only by outdated elements becomes free once they are deleted.
8. **The ID is not used again.** A later import that would make the same derived ID brings the element back as a new entry, and the answer says so.
9. **Agents** may do it on their own branch, like any W2 command.
10. **Groups** are deleted only when empty, by the same command and with the same refusal.
11. **Measured and imported results need a reason.** Deleting one takes `reason`, a text by the person or agent who deletes, stored in the entry; without it the command is refused. Every report and every statistic of the same data set says "N results were deleted", and gives the reasons on request. Otherwise deleting would be a quiet way to make a part or a process look good.
12. **Data sets and dashboards are named.** The refusal and the dry run also name the saved data sets and dashboards that contain the element.

Space is not freed. That and the erasing of personal data belong to retention, with other rules and people only.

## What building has to keep in mind

- **Scan results** are computed again from their inputs when a project is opened (`fid-compose`, `scan.rs`), and their edges are made only when somebody asks (`depend.rs`). The check of rule 2 has to include these edges, and opening has to find the values of a deleted input still: they are in the journal, not in the tree.
- **Branches.** Promoting the branch of an agent checks again that the inputs of everything on it still exist on the target. If one was deleted there meanwhile, promoting is refused with the list of rule 3.
- **Frames.** The project keeps the frame of each placed element (`state.placed`) and never forgets one. Deleting has to take the entry out, or rule 7 does not hold, and undo has to bring it back.

## Not verified

- Which of the things in rule 2 can already name an element by its ID in the shipped program. Building begins with that list, and with a failing test for each.
- Whether an import with derived IDs can meet a deleted element today (rule 8).

## Acceptance

- A point set with a fitted plane: deleting the points is refused and names the plane. Deleting both works in one entry, and one undo brings both back with their digests.
- A frame that only outdated elements use: the elements are deleted, then the frame.
- A scan result made from a cloud blocks deleting the cloud. After both are deleted, the project opens again, and an older state shows both.
- An element that is current only in another stage blocks too, and the refusal names the stage.
- An agent's branch with a fit on points that were deleted on the main branch is not promoted.
- After the deletion the journal verifies, and an older state still shows the element and its value.
- A dry run of a refused list names the list that would work. (Built as: the refusal has it, up to 20 IDs, and the read `project.show_uses@1` has all of it, because a dry run on the bus answers with events only.)
- One of fifty imported results: without a reason it is refused; with one it is deleted, and the summary, the capability and the report of the data set say that 1 result was deleted. An undo takes that sentence away again.
- A result in a saved data set and on a dashboard: both are named, in the refusal and in the dry run.

## Decision

Option A with rules 1 to 12. Accepted under D-052 by the coordinating agent, who added rules 11 and 12, 2026-12-22. To update: `CORE.PRJ.TREE`, `GEO.FRAME.CMD`, `RPT.STATS.DSET` and the report nodes.
