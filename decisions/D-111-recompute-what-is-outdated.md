---
id: D-111
title: A user recomputes what is outdated
status: proposed
raised_by: CORE.DEP.PROP (AC-2) and CORE.DEP.RECOMP
blocks: []
decide_by:
updated: 2026-12-22
---

# D-111: A user recomputes what is outdated

**Status: PROPOSED. Text only; nothing is built.**

## Question

When a frame moves, the project marks every element made from it as outdated. Nothing in the shipped program computes them again. Who starts that, and how does the user see beforehand what it will do?

## Context

- `project.show_dependencies@1` and the outdated marks work in the shipped program. The edges come from the events of fits, constructions and transforms.
- `CORE.DEP.RECOMP` already defines `project.recompute_dependents@1`: the order, isolated failures, one journal entry, cancellation. Its logic is in `fid-dep` and has no handler on the bus.
- `project.set_recompute_mode@1` refuses `auto`, because nothing recomputes by itself.
- Today a user can only repeat each command by hand. Some repeats make a new element, so everything made from the old one stays outdated.

## Options

| Option | For | Against |
|---|---|---|
| A. **A command that a user starts, with a preview** (proposed) | Nothing of record changes without somebody asking; one entry, one undo; uses the command that exists | The user has to think of it |
| B. Automatic after every change (`auto`) | Nothing stays outdated for long | A long computation after a small move; values of record change unasked; needs jobs that outlive the command |
| C. Only a list; the user repeats the commands | Nothing to build | New IDs, broken chains, mistakes in the order |

## Recommendation

Option A, with `project.recompute_dependents@1` as it is specified and no second command.

1. **Preview.** The dry run runs the same computations and commits nothing. It lists, in the order of the run, each element with its name, its command, the old and the new digest, and the outcome: recomputed, unchanged, failed with its code, or not run because an input failed. A person sees that list first and starts the run from it.
2. **The run is the preview.** The run names the head at which the preview was made. If the project has changed since, it is refused with `conflict` and the user looks again.
3. **Scope.** Everything outdated, or named elements. A named element with an outdated input that is not named is refused, and the refusal lists the missing inputs. They are never added silently.
4. **Order.** Inputs before what is made from them; ties by ascending element ID.
5. **What an element is computed with.** Its own recorded command and parameters on the current values of its inputs. The element keeps its ID, name and place; its slot in the active stage gets the new value.
6. **What cannot be recomputed is said.** Imported data, given points and elements of commands that have no recorded parameters are inputs, not work. Elements of the scan commands are outside at first: they are not marked today.
7. **Failure.** A failed element is `failed` with its code, and what depends on it stays outdated. The others are committed. The answer names the failures first, so a partial success does not look like a whole one.
8. **Agents.** An agent may run it on its own branch, like any W2 command.
9. **`auto` stays refused** until a program that stays open (the app, an MCP server) can run it as a job. That is a question of its own.

## What it needs

- The recorded command and parameters of each element, from its creating entry. Fits and constructions store them in their values; `geo.apply_transform@1` stores the frames.
- `Bus::run_handlers_as_system` (`CORE.BUS.PIPE.STAGE`) with the cancel token of the caller (D-093).
- A handler result that replaces the value of an existing element. Today fits and constructions always make a new one. **This is the largest part**, and it touches the crates of fits and constructions.
- Slot state `failed` in the fold of the project state.

## To be settled before building

- D-093 plans the token for handlers run inside another command. Whether recompute is built there or here is for the coordinator to say.
- Whether a signed or released result may be recomputed on a protected branch. Proposed: no, only on a branch of its own.

## Acceptance

- Points moved to a frame and back, a plane fitted to them and an intersection with it: after the frame moves, the preview lists the four in order, and the run makes all four current in one entry with their old IDs. One undo makes them outdated again.
- With the frame back at its old place, a second run gives digests equal to the first ones.
- One element that fails leaves the elements that do not depend on it recomputed, and says so first.
- A change between preview and run ends in `conflict` and commits nothing.

## Decision

_Open._
