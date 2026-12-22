---
id: D-069
title: Plain words in the panels and identifiers in a details panel
status: proposed
raised_by: VIZ.SHELL.DOCK.WINDOW (review of the first window)
blocks: []
decide_by: before the desktop application is released
updated: 2026-12-22
---

# D-069: Plain words in the panels and identifiers in a details panel

## Question

Where does the application show codes, identifiers and digests, and what does it show in their place?

## Context

The first window put `NOT_EVALUATED` on every row of the element tree, named derived elements by the start of their ID, filled the status bar with digests and "unavailable", and drew the nominal body and the source points over the coloured surface. On a real flange scan the result could not be read. `REQ-VIZ.SHELL.DOCK.STATBAR-001` and `REQ-VIZ.SHELL.TREE.ELTREE-004` ask for part of this.

## Options

| Option | For | Against |
|---|---|---|
| A. Keep every field in place | No spec change | The window cannot be read by a person who does not know the codes |
| B. **Words in the panels, everything else in `viz.details`** | The provenance is complete and in one place; the panels say what a person acts on | A digest is no longer visible at all times |
| C. Leave the codes and digests out | Simplest | Hides provenance |

## Recommendation

Option B.

1. **Words.** An application gives the status words of its message catalogue ("In tolerance", "Out of tolerance"). Codes stay as they are in data, in exports and on the bus.
2. **Status.** A row shows a status chip only where there is a status. An element that carries no decision has none. One that the project reports as failed, not computed or out of date shows which of these it is, and a step of the workflow is done only when every element in it has a result. What a scan command made has no such state on the bus. It counts as out of date when something that it was made from has no current result, or when the alignment that a comparison was evaluated in has changed since; otherwise the tree says nothing about it, the steps count it as made, and the details say that the project does not follow it.
3. **Names.** An element that a command made is called by what it is, and stands below the element that the chain of commands started from. Rows that would read alike are numbered, a group and an element too, never with a number that another row has as its name. Where scans in different groups have one name, the title of a colour key names the groups. These words are labels: a rename starts from the stored name, and the details show it.
4. **Status bar.** A host may show the brief bar: display units, slow graphics, points left out by the detail budget and a recording. It must then offer the full list, with the reason word for each value that is missing, in the panel `viz.details`. That panel stands below the tree and is always seen. For the selected element it shows the ID, the command and the inputs, each with the elements it stands in, and for a deviation, without a further click, the unit, the tolerance, the points without a value, the alignment and the decision, each with what the application cannot tell. These lines come first, and a newly selected element is shown from its top. It also holds the last answer of a command, up to 500 lines; a longer one is not called whole. Points are not left out by any detail budget today, so that mark of the bar cannot appear yet; triangles that face away or lie outside the view are not counted as left out.
5. **Colour maps.** What a coloured surface was made from and compared with is left out of the view until it is asked for, because it would cover the colours. The tree marks it as not shown. A body without a colour map next to one with a map has the neighbour colour of D-094. A test compares it, in 14 samples of the light from the darkest to the brightest, with every colour that the shipped palettes list.

The key of a map names the highest and the lowest deviation, and the points outside the tolerance once there is one. A click turns the view to a direction from which the place is seen and puts a ring on it, because a nearer point can hide a worse one and a spot can lie on the far side. The search runs beside the window and ends when the person turns the view; when other bodies are shown it begins again. When no direction that is tried sees the place, the view stays and says that none was found. The key also says before its colours when the comparison is out of date, and when a doubt about its alignment was recorded; the details give the doubts in words and never a code.

6. **Start.** Without a project the application shows a start screen and nothing else, for a screen reader too: a name for a new project, with or without going on to an import, and the projects that were opened last. The folder is one of those that were approved for this machine, by its approved name; with more than one the person chooses. Where none is approved for projects or for imports, it says who sets that up (today the administrator; D-087 is open). A project opens beside the window, which says so. One that does not open is explained there with its detail, with an offer to open it only to look at it where that can help.

7. **Import.** The first step of the workflow lists the files of a folder that was approved for imports, from `import.list_files@1`, by name, size and date. A file that this version cannot import stays in the list, with the reason and without a button. Folders below it can be opened, and the list always names the folder on show with those that lead to it. Where the name of a file does not tell what it holds, as for a table of values or of points, the person says so in words, and nothing is chosen beforehand. Formats that read alike carry their name as well, and one that this version cannot import is named with the others. When other lines take the place of those on show, the keys act on none of them until the person goes to one, and a click that begins in the first 0.6 seconds after they appear does nothing, because it belongs to the line that stood there. When the answer is not the whole folder, the list says so. The window sees handles only. While the command is missing, the step leads to the search for the import commands.

8. **Results.** The first tab is a list to read: for each result the decision in words, the value with its limits and its uncertainty, and below them why there is no decision and what to do next. What is outside, not decided, out of date or in tolerance with a reservation stands on top and is shown alone at first; a button shows all. A reservation is that others stated it, that it is provisional, that points were left out by hand, which are counted, or that it has no unit or no uncertainty. A result is in tolerance only with a decision that this version knows, a value, a limit, and no text or number that it cannot read; otherwise it is shown as not evaluated, with the cause. Out of tolerance stays out of tolerance when a part is missing. A result that is marked as outdated in any form is shown as out of date and never as what it was. What the project said about a decision that is not shown is marked as that. What cannot be read is said and never taken for missing, and a list that is not whole says so. The calculated uncertainty is shown wherever there is one. When the project changes, the list goes until the results are listed again; while the project cannot be checked, it says that it may be old. The table with every column is the second tab; the list does not fill it. No command gives the results yet.

Not covered: an empty group, which no command lists, so the tree cannot show it; and a units preference. No command gives one yet, so the brief bar has no units and the colour key names its own.

## Decision

_Proposed 2026-12-22 by the authoring agent under D-052._ It takes effect when an independent reviewer accepts it (AGENTS.md rule 8). The coordinating session asked for points 1 to 5 after its review of the first window.
