---
id: D-108
title: Uncertainty with a program that is not released
status: proposed
raised_by: UNC.PROP.LPU.CMD
blocks: []
decide_by: 2027-01-31
updated: 2026-12-22
interpretation: provisional
---

# D-108: Uncertainty with a program that is not released

**Status: PROPOSED 2026-12-22. Nothing of it is built.**

## Question

An uncertainty model can only be stored, bound and propagated with a kernel that a release manifest names. No released manifest exists, so nobody can try any of it. What may a program do before it is released, and how is its number kept from being taken for a released one?

## Context

`UNC.MODEL.GRAPH.STORE` AC-6 refuses to store a model unless the core digest of the running kernel is that of the release manifest (`kernel_manifest_unset` otherwise). That is right for a number that somebody relies on. Today it also means:

- The commands are tested only with a kernel and a manifest that a test provides.
- The first person who uses an uncertainty budget on a real part would be a user of the first release. Faults that only show on real data, such as units, plans or parts that do not match, would be found by them.

## Proposal

1. **Every build knows its own kernel.** The program computes the digest of its own table of algorithms, their spec cards and their implementation digests at build time, by the same rules as a release manifest. Without a released manifest it works in the state `unreleased` with that digest. The digest comes from the build and never from a file or a parameter.
2. **Models, bindings and propagation work** in that state. Each event and each statement that comes from it holds the digest and the mark `kernel_unreleased`. The mark is a new entry of the closed list in `UNC.UEC.STMT`, so a reader that does not know it refuses the statement. It blocks a release.
3. **The number is never shown without its origin.** Every surface puts "calculated by a version that has not been released" next to it, in the same cell, line or sentence. A surface that cannot do that does not show the number.
4. **There is no decision.** What would be CONFORMS, NONCONFORMS or INDETERMINATE is NOT_DECIDABLE with the reason `kernel_unreleased`. This holds for every uncertainty that an unreleased program evaluated, and stays so when the project is opened by a released one. A declared uncertainty is not affected: no kernel evaluated it.
5. **What it would be is not shown as a verdict.** See below.
6. **Nothing of it leaves the project as a result.** It cannot be released, signed, exported as a verified package, or used as reference data or as a source of another uncertainty. A report can show it only as a draft with the sentence of rule 3.
7. **A released program calculates again.** It never takes over a stored number, also not if both kernels have the same algorithms. Models and bindings stay, and have to pass the checks of the released manifest before they are used. A person who adopted a model adopted its bytes, so that adoption stays.
8. **Nothing turns the mark off:** no setting, variable, command line option, build feature or test hook. A test that needs a released kernel provides a kernel and its manifest, as today, and that path is not reachable from the program.

## "Would conform if the version were released"

This sentence was suggested as the only thing to show. **It is not safe, and this proposal leaves it out.**

- It is read for its second and third word. In a table, a screenshot or a spoken report the condition is lost first.
- It is not true as it stands. A release can change an algorithm, and rule 7 says that the released program calculates again. Nobody knows the outcome before that.
- It makes rule 4 pointless: a person who wants the verdict gets it.

Instead the answer has the numbers that exist, value, limits, U and the rule that would be applied, and the reason `kernel_unreleased`. A person who tries out a budget can compare them. That is what trying it out is for, and no word in the answer can be taken for a verdict.

A test of the decision rules themselves does not need this. It uses a declared uncertainty.

## Options

| Option | For | Against |
|---|---|---|
| A. As proposed | Budgets can be tried on real parts before the first release | A second state that every surface has to show, and a mark that every consumer has to honour |
| B. Leave it as it is | No new state, nothing to misread | Nobody can try uncertainty before the first release, and its first user is a customer. Faults that need real data are found last |
| C. Publish a manifest for each development build | No new state | It says "released" of something that is not, which is the one thing the manifest is there to prevent |
| D. Compute, and do not store anything | Nothing doubtful gets into a project | A model has to be stored and bound before it can be propagated, so the part where faults are likely stays untried |

## Recommendation

Option A. Its cost is mainly rule 3, because each surface has to be checked. If that cannot be done for all of them at once, the state is offered in the command line first, and a surface that does not know the mark refuses the statement (rule 2).

## Open questions

- Rule 1 needs the implementation digests of `KRN.MAN.MANI.IMPL` in an ordinary build. How long that takes, and whether it can be left out with a digest that says so, has not been measured.
- Whether a dirty source tree may use this state. The digest covers it, but nobody else can build the same program. Proposed: yes, because nothing of it leaves the project.
- UNC.MODEL.GRAPH.STORE AC-6 has to be amended if this is accepted: it says that only a released manifest is used.

## Decision

_Open._
