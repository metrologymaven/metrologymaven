---
id: D-108
title: Uncertainty with a program that is not released
status: accepted
raised_by: UNC.PROP.LPU.CMD
blocks: []
decide_by: 2027-01-31
updated: 2026-12-22
interpretation: provisional
---

# D-108: Uncertainty with a program that is not released

**Status: ACCEPTED 2026-12-22 by the coordinating session (D-052), option A, in the command line first. Rules 1, 2, 4, 5, 7 and 8 are built for the command line (2026-12-22); see the consequences for 3 and 6. It can be taken back until the first release. `interpretation: provisional`.**

## Question

An uncertainty model can only be stored, bound and propagated with a kernel that a release manifest names. No released manifest exists, so nobody can try any of it. What may a program do before it is released, and how is its number kept from being taken for a released one?

## Context

`UNC.MODEL.GRAPH.STORE` AC-6 refuses to store a model unless the core digest of the running kernel is that of the release manifest (`kernel_manifest_unset` otherwise). That is right for a number that somebody relies on. Today it also means:

- The commands are tested only with a kernel and a manifest that a test provides.
- The first person who uses an uncertainty budget on a real part would be a user of the first release. Faults that only show on real data, such as units, plans or parts that do not match, would be found by them.

## Decision

1. **Every build knows its own kernel.** The program has a digest of its own table of algorithms, their spec cards and the sources of the kernel, made at build time. Without a released manifest it works in the state `unreleased` with that digest. The digest comes from the build and never from a file or a parameter.
2. **Models, bindings and propagation work** in that state. What is calculated or checked in it holds the digest and the mark `kernel_unreleased`: the event of a stored model, every result and every statement. The mark is a new entry of the closed list in `UNC.UEC.STMT`, so a reader that does not know it refuses the statement. It says so in a sentence that a person can act on: the statement has a mark that this version does not know, so it cannot tell whether the uncertainty may be used, and a newer version can. An unknown value of an enumeration is not a message. The mark blocks a release.
3. **The number is never shown without its origin.** Every surface puts "calculated by a version that has not been released" next to it, in the same cell, line or sentence. A surface that cannot do that does not show the number.
4. **There is no decision.** What would be CONFORMS, NONCONFORMS or INDETERMINATE is NOT_DECIDABLE with the reason `kernel_unreleased`. This holds for every uncertainty that an unreleased program evaluated, and stays so when the project is opened by a released one. A declared uncertainty is not affected: no kernel evaluated it.
5. **What it would be is not shown as a verdict.** See below.
6. **Nothing of it leaves the project as a result.** It cannot be released, signed, exported as a verified package, or used as reference data or as a source of another uncertainty. A report can show it only as a draft, with the number and the sentence of rule 3 in the same cell. An export to CSV, a spreadsheet or QIF has the mark in a column or element of its own, or leaves the value out.
7. **A released program calculates again.** It never takes over a stored number, also not if both kernels have the same algorithms. Models and bindings stay, and have to pass the checks of the released manifest before they are used. A person who adopted a model adopted its bytes, so that adoption stays.
8. **Nothing turns the mark off:** no setting, variable, command line option, build feature or test hook. A test that needs a released kernel provides a kernel and its manifest, as today, and that path is not reachable from the program.

## "Would conform if the version were released"

This sentence was suggested as the only thing to show. **It is not safe, and is left out.**

- It is read for its second and third word. In a table, a screenshot or a spoken report the condition is lost first.
- It is not true as it stands. A release can change an algorithm, and rule 7 says that the released program calculates again. Nobody knows the outcome before that.
- It makes rule 4 pointless: a person who wants the verdict gets it.

Instead the answer has the numbers that exist, value, limits, U and the rule that would be applied, and the reason `kernel_unreleased`. A person who tries out a budget can compare them. That is what trying it out is for, and no word in the answer can be taken for a verdict.

A test of the decision rules themselves does not need this. It uses a declared uncertainty.

## Options

| Option | For | Against |
|---|---|---|
| A. As decided | Budgets can be tried on real parts before the first release | A second state that every surface has to show, and a mark that every consumer has to honour |
| B. Leave it as it is | No new state, nothing to misread | Nobody can try uncertainty before the first release, and its first user is a customer. Faults that need real data are found last |
| C. Publish a manifest for each development build | No new state | It says "released" of something that is not, which is the one thing the manifest is there to prevent |
| D. Compute, and do not store anything | Nothing doubtful gets into a project | A model has to be stored and bound before it can be propagated, so the part where faults are likely stays untried |

## Why A

Its cost is mainly rule 3, because each surface has to be checked. If that cannot be done for all of them at once, the state is offered in the command line first, and a surface that does not know the mark refuses the statement (rule 2).

## Open questions

- Whether a dirty source tree may use this state. The digest covers it, but nobody else can build the same program. For now yes, because nothing of it leaves the project.

## Consequences

- **How the digest of rule 1 is made.** By the build script of `fid-compose`: one digest over every file of `fid-kernel` and of each crate it depends on by a path, without tests, benches and examples, and over `fid-unc`, which decides which trials of a Monte Carlo run count and when it ends. It stands for the implementation of every algorithm, so a change of any kernel source changes all of them. The name of the manifest says that: `fid-kernel-unreleased-one-source-digest`. The implementation digests of `KRN.MAN.MANI.IMPL` would have said which algorithm changed, and would have been fast enough: 1.5 to 1.7 seconds for all crates of the layers `num` and `kernel` in a debug build. But the tool that makes them, `fid-manifest-gen`, is in the layer above the program, and the layer rules forbid building with it. It also needs `git`, which a source archive does not have.
- **This is not the core digest of a release (D-090),** and it does not become a second one. D-090 has one constant in `fid-kernel`, written by the release step `core`. A build outside a release has none, so there is nothing to be equal to. The program asks its kernel for that constant. If there is one, the program was built for a release: the digest of this decision is not used, and without the manifest of the release the program refuses. Only if there is none does it use its own. So no program has both.
- **D-090, point 6,** says that a build outside a release records "that the kernel is unreleased, in words and not as a digest of zeros or of the sources". This decision records the words (the mark and the sentence) and a digest of the sources beside them, under the name of an unreleased manifest. The digest tells two development builds apart; it stands for no release, and a reader that needs one goes by the mark. Settled on 2026-12-22 by the coordinating session: both are recorded, and D-090 gets a sentence that allows it.
- **What this digest does not notice:** a source that changes between the build script and the compiler, and settings of the compiler beyond its version, the target, the optimisation level and the flags. The workspace manifest is part of the digest, because every crate inherits from it. A dependency that the build script cannot read, in whatever way it is written, stops the build, and a test compares its list of crates with that of cargo. D-090 has the same limit between its step `core` and the build. Nor does it say that a command went through the table of the kernel; the two propagation commands do.
- `UNC.MODEL.GRAPH.STORE` AC-6 allows this state.
- The mark `kernel_unreleased` is in the list of `UNC.UEC.STMT`, and an unknown mark is refused with the sentence of rule 2.
- **The digest is in the statement** as `kernel_manifest` (`UNC.UEC.STMT`), beside the mark. If the mark of a statement of the running build was taken out, the project refuses the statement. For another build nobody can tell, because its digest is not known.
- The decision kernel itself (`fid-kdec`) gives the reason `kernel_unreleased`, before the rule looks at a number and also for a rule that needs no uncertainty. There is no risk either.
- **Rules 3 and 6, how far they are.** The commands that calculate, decide and explain have the sentence in the member `notice`, also beside an uncertainty that a result has already. `unc.show_statement@1` returns the stored document as it is, which has the mark and not the sentence. The member `notice` is what `fid` prints in the same line as the numbers. A report refuses to format such an uncertainty (`kernel_unreleased`), because its cell has no place for the sentence yet. QIF export has the mark in an element of its own, and leaves the native fields empty for every statement that cannot be released, because a program that does not know the extension would read the bare numbers. The result record of GD&T (`fid-gdt`) takes the marks over (`uncertainty.marks`); its readers, the viewer, the shell and the reports, do not show them yet, and no command makes such a record from an evaluated statement yet. Since `unc.propagate_commit@1` (`UNC.PROP.SELECT`, 2026-12-22) a stored statement can have the mark. A decision, an explanation and the propagation commands show it with the sentence. The exports of result files do not take an attached uncertainty over at all. The desktop app does not show one either and has not been looked at further: whoever adds it has to follow rule 3.
- **Reference data, self-tests and reference suites** do not use the manifest of the build. The self-test (`rdl.run_selftest@1`) and the suites (`rdl.run_suite@1`) do run in a program that is not released, with its kernel, as they did before this decision. Their record then names no kernel, and says in words, in the member `kernel_note`, that no released version was tested; a missing digest is no statement for a person. A record that names a kernel does not have the member. A release of reference data is frozen by a person and not by a calculation (`UNC.RDL.FREEZE`).
- **What is in which event.** The event that stores a model has the digest and the mark. A binding and an adoption calculate nothing, so they have neither; they name the model by its digest, and the answer of `unc.bind_model@1` has the mark of the stored model. The mark of `unc.create_model@1` and `unc.validate_model@1` is that of the program that runs. If the model was stored already, `unc.show_model@1` says by which kind of program.
- **A declaration goes before an uncertainty with this mark.** Otherwise a trial would block the way that rule 4 leaves open. Every answer with the declared one says that a calculated one exists and was not used, with both values, the mark and the sentence (`calculated_not_used`), so that nobody can take the smaller one unnoticed. A decision has a flag of the same name. **A declared one that is not larger** than the calculated one cannot be released (`declared_not_above_calculated`): typing the number in would otherwise turn the missing decision of rule 4 into a verdict. Both U and the standard uncertainty have to be larger, and after a Monte Carlo run the farther end of the interval stands for U. The answer that suggests a declaration says that it needs another source and has to name it. This holds for a calculated uncertainty that is attached to the result; one that was only looked at leaves no trace. A report has to show it too; that is not built, and until then a report refuses such an uncertainty.
