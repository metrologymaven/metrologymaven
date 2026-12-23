---
id: D-111
title: A user recomputes what is outdated
status: accepted
raised_by: CORE.DEP.PROP (AC-2) and CORE.DEP.RECOMP
blocks: []
decide_by:
updated: 2026-12-22
---

# D-111: A user recomputes what is outdated

**Status: ACCEPTED with the changes of the independent reviewer, 2026-12-22. Nothing is built yet.**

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

Option A, with `project.recompute_dependents@1` and no second command. Its leaf has to change first: today the command takes only `scope`, and rules 1 to 3, 5 and 6 need more.

1. **Preview.** The dry run runs the same computations and commits nothing. It lists, in the order of the run, each element with its name, its command, the old and the new value with their digests, the decisions and reports that rest on the old one, and the outcome: recomputed, unchanged, failed with its code, or not run because an input failed. A person sees that list first and starts the run from it. The list has a digest.
2. **The run is the preview.** The run names the head at which the preview was made and the digest of its list. If either is another one now, it is refused with `conflict` and the user looks again.
3. **Scope.** Everything outdated, or named elements. A named element with an outdated input that is not named is refused, and the refusal lists the missing inputs. They are never added silently.
4. **Order.** Inputs before what is made from them; ties by ascending element ID.
5. **What an element is computed with.** Its own recorded command, of the same major, with its recorded parameters and its recorded seed, on the current values of its inputs. A new seed is never drawn. If the kernel or the registry is another one than in the original entry, the preview says "other program version" for that element. A command that this program does not have makes the element `failed`; it is never replaced by another. The element keeps its ID, name and place; its slot in the active stage gets the new value.
6. **Approvals do not carry over.** A decision, an adoption or a confirmation belongs to the digest of the value it was made for. It stays readable, is marked "made with an earlier value" and never covers the new value, although the element keeps its ID. Reports and packages that were issued keep their values.
7. **What cannot be recomputed is said.** Imported data, given points and elements of commands that have no recorded parameters are inputs, not work. Elements of the scan commands are outside at first: they are not marked today.
8. **Failure.** A failed element is `failed` with its code, and what depends on it stays outdated. The others are committed. The answer names the failures first, so a partial success does not look like a whole one.
9. **Who.** The author of the run is whoever starts it; the steps run as `system` on their behalf. An agent may run it on its own branch, like any W2 command, and needs nothing else.
10. **Released results.** A signed or released result is recomputed only on a branch of its own.
11. **`auto` stays refused** until a program that stays open (the app, an MCP server) can run it as a job. That is a question of its own.

## What it needs

- The recorded command and parameters of each element, from its creating entry. Fits and constructions store them in their values; `geo.apply_transform@1` stores the frames.
- `Bus::run_handlers_as_system` (`CORE.BUS.PIPE.STAGE`) with the cancel token of the caller (D-093) and the recorded seed of each step. Today it draws one seed for the whole run.
- An event that replaces the value of an existing element. Today fits and constructions always make a new one.
- Slot state `failed` in the fold of the project state.


## Who builds what

The coordinator decided on 2026-12-22: the part that runs a handler inside a command is built with the replay runner (`CORE.BUS.PIPE.STAGE`), the command around it and the binding of approvals here (`CORE.DEP.RECOMP`). Both sides agreed on this interface.

```rust
// fid-bus. `ExecCaps` holds it, for the commands of a fixed list in fid-bus; None for all others.
pub trait SubRuns {
    fn run(&self, call: &SubCall<'_>, view: &dyn StateView) -> Result<SubOutcome, BusError>;
}
pub struct SubCall<'a> { pub command: &'a CommandId, pub params: &'a CValue, pub seed: u64 }
pub struct SubOutcome { pub events: Vec<Event>, pub result: Option<CValue> }

// fid-journal. The call that an entry records.
RecordedCall::of(store, entry) -> Result<RecordedCall, JournalError>
//  command, params, seed, registry, kernel, whole: bool
```

**What the bus does**

- It runs the handler of exactly this command and major as `system` on behalf of the caller, with the given seed. It commits nothing.
- It makes the checks of every call: parameters, preconditions, effects, the schema of the result. Preconditions are judged against `view`.
- It asks the cancel token of the caller before each run. Cancelled is `BusError::Cancelled`; every other error is that of the inner command, unchanged.
- It runs only commands of a second fixed list, at first the fits, the constructions and `geo.apply_transform@1`. A handler that reads the journal or the store and not the view would miss the values that lie over it, without any error. So each command on the list has a test that its result follows an overlaid view.
- It refuses every class but W1 and W2, a file effect, a prepared file, a command that runs others itself, and arguments that the journal did not keep whole, such as `file:<name>` (D-110).
- It writes the readings of the inner handler (random bits for IDs, the clock) into the replay record of the outer entry, in the order of the runs. An inner command that nobody has audited for this gives the outer entry its gap. It works the same in a dry run and in a replay.

**`RecordedCall::of`** checks the hash and the commitments of the entry. `whole` is false if a path was shortened, if the arguments were kept in another form, or if the entry has another gap. An entry whose payload is gone is an error.

**What the command does**

- The scope, the order, the preview with its digest, and the refusal if the head or the digest is another one. The order follows from the journal alone, because a replay needs the same one.
- `view`: the state at the head, with the values that were recomputed so far laid over it.
- It takes only the value from the event of the inner command, which makes a new element, and puts it under the old ID in an event of its own. The inner event is not journaled. So no crate of the fits or constructions changes, and nothing has to be built there.
- An element whose recorded call is not whole is `failed` and says so. If `registry` or `kernel` is another one than now, the preview says "other program version".
- The slot state `failed`, the marks after the run, undo, and what became of approvals.

## How approvals are bound today

An agent read the code on 2026-12-22; nothing was run for it.

- **Bound to the digest of the value:** adopting an alignment, a form map and an uncertainty model. A new value has no approval.
- **No approval names an element of the tree** (point set, fit, construction, transform). So the first scope of this decision has none to lose.
- **A decision is not stored.** `decide.evaluate_rule@1` computes it at each call from the value that is there. A new value gets a new decision, and nothing carries over. Rule 6 holds for decisions once one is stored or issued; the reports and packages that do that are not in the shipped program yet.
- **For the characteristic and not for a value**, on purpose: the choice of a decision rule and a declared uncertainty. They hold for later values too. Rule 6 does not mean them.
- **By ID, and wrong when alignments come into scope:** `alignment_state` of a scan result is that of the alignment as it is now and does not compare the digest it was made with; an alignment that a person made still counts as made by a person after a recompute, although nobody saw the new one. Both need a failing test before alignments are recomputed.
- **By ID, and wrong today:** the mark `rule_changed_after_measurement` of `decide.change_rule@1`. A file that is imported again with another column can give the same result ID in another stage, and the mark of the first then stands at the second. It warns too much and releases nothing. It belongs to `UNC.DEC.BIND`.

## Acceptance

- Points moved to a frame and back, a plane fitted to them and an intersection with it: after the frame moves, the preview lists the four in order, and the run makes all four current in one entry with their old IDs. One undo makes them outdated again.
- With the frame back at its old place, a second run gives digests equal to the first ones.
- One element that fails leaves the elements that do not depend on it recomputed, and says so first.
- A change between preview and run, and a list with another digest, end in `conflict` and commit nothing.
- An approval that was given to the old value does not hold for the new one, and the answer of the run names it.
- A command with a random seed gives the same digest again on the same inputs.

## Decision

Option A with the rules above. Accepted under D-052 after the review of an independent agent, 2026-12-22. To update: `CORE.DEP.RECOMP` and `CORE.DEP.PROP`.
