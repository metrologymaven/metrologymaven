---
id: D-127
title: How a calculated value of a project gets into a package and is calculated again
status: accepted
raised_by: TRUST.REPLAY.RUN build
blocks: [TRUST.PKG.CONTENT.SELECT]
decide_by: 2027-01-31
updated: 2026-12-22
---

# D-127: How a calculated value of a project gets into a package and is calculated again

## Question

`fid-verify replay` can run the kernel and compare (TRUST.REPLAY.RUN). It assumes three things of a package that no node says, and one of them is wrong for real projects. What does the exporter put into a package, so that the verifier checks "this value in the project is what the kernel calculated", and not only "the kernel can repeat this record"?

## What there is today

Read in the code on 2026-12-22 (`fid-fit-cmd`, `fid-geo-cmd::given`, `fid-compose`, `fid-kernel`), for a fit such as `fit.ls_cylinder@1`:

| What a kernel call needs or gives | Where a project has it |
|---|---|
| Algorithm ID | In the value of its event (`algorithm`, the one that ran). Not in the entry's header: `command.algorithms` has only what the bus itself calculated, such as a conversion of units (corrected on 2026-12-22, after the first real package) |
| Parameters | In the value (`params`, defaults too, as JSON numbers). The kernel takes `fit-params@1`, the same numbers as bit patterns under partly other names |
| Points | In the event of the entry that made the point set, up to 10,000 as JSON numbers. Larger ones, from meshes and scans, are blobs. The kernel takes `points@1` |
| Which points | In the value (`input.element`, `input.digest`). The digest is that of the point set's value, not of `points@1` |
| Seed | In the value (`seed`, null when none is drawn). The header always has one, and there 0 also means none |
| **Output bytes** | **Not kept.** The value has their digest (`output_digest`, over the exact bytes that the kernel gives) and their numbers (`feature`, `residuals`, `stats`) |
| Which kernel | **Not at all.** The app writes the reserved digest "no kernel attested" into every entry |

The event is `FeatureFitted {id, name, parent, stage, digest, value}`; `digest` is that of `value`. The entry's header has a salted commitment to its events. Its `outputs` are the digests of the entities that the commit changed: the new element with its name, parent and slots, and the group lists.

So the replay's assumption that an output digest of the entry is that of the kernel's output bytes is wrong. A sound package from a real project would be called `DIVERGENT`. No exporter exists, so no such package does either.

## Options

| Option | For | Against |
|---|---|---|
| **A. The verifier derives the kernel call from the event in the entry** | Nothing new is stored, and old projects can be exported. The value that is checked is the one the project has | The verifier has to know the form of each event (at first two: `PointSetCreated`, `FeatureFitted`), and a change of the form has to be a new version there too |
| B. The exporter writes the kernel calls into the package | The verifier stays small | The exporter then says what was calculated. A wrong or dishonest one shows a call that can be repeated beside a value that comes from elsewhere: exactly the gap |
| C. The journal keeps the canonical bytes of input and output for each call | Simple to replay, no translation | New storage for every fit (a point set twice, the output about 25 bytes for each point more), a new form of the entry, nothing for old projects |

## Decision

Option A as proposed below. Accepted on 2026-12-22 by the coordinating session under D-052, with these conditions, which win where the proposal says otherwise:

1. **The kernel's name in the entries** is decided by D-128. Until it is there, only the trial option can compare.
2. **Uncertainty and decision.** A record with one is `NOT_REPLAYABLE` in the first step, its values reported one by one. The first lines for a person say that uncertainty and decision were not calculated again: "3 of 3 values identical" must not read as "the decision was checked".
3. **`--kernel <file>`** is for trials. The report says that the project did not name this kernel, the first line and the exit state say so too, and such a run never ends in the result of an attested replay. It is no parameter of the MCP tool.
4. **The element's name** comes from the project. The report says that the calculation does not check it.
5. **A later change of the element.** The segment has to reach to the head of the branch that the package was made from. If it does not, the report says up to which entry it looked: a later value could be hidden otherwise.
6. **Native against WASM** is a hypothesis: for every kernel of the reference set and for 1,000 random point sets for each of the four least-squares fits, both give the same bits, on Linux x86-64 now and on Windows, macOS and ARM in CI later. Until it is measured, a `DIVERGENT` names another processor or build as a possible cause.
7. **The cone's angle** is not in the first list of measurands.
8. **`values.json`** is a file of its own.
9. A person picks "the values of this report", not entry hashes (TRUST.PKG.CONTENT.SELECT).

## Proposal

**A.** B's calls may be there as a hint for people, and are never evidence.

### 1. What a package holds of a value

`results/values.json`, one row for each calculated value that a record or the person selected:

```text
{"id": "<element>", "stage": "<stage>", "entry": "sha256:<entry hash>", "digest": "sha256:<of the value>"}
```

Nothing of the calculation stands here, only where it is. The journal segment has the entries, those of the inputs too; TRUST.PKG.CONTENT.JSEG has to begin at the earliest input and not at the earliest result. A ResultRecord gets a member `values` that names the rows it rests on.

### 2. What the verifier checks, in this order

1. The entry is in the segment, its hash is right, and its events fulfil the commitment in the header. (The chain check then ties it to the checkpoints and signatures.)
2. The entry has one `FeatureFitted` event for this element and stage, and its value has the digest of the row. If a later entry of the segment changes the element's value, the row is stale: `DIVERGENT`, "the project has another value since".
3. From the value and the event of the point set it makes the kernel call. The digest of the point set's value has to be `input.digest`.
4. The kernel runs. The SHA-256 of its output bytes has to be `output_digest`, and the numbers read from the output have to be those in `feature`, `residuals` and `stats`, by their bits.

If all hold, the value in the project is what the kernel calculated from these points: `IDENTICAL`. If 4 fails: `DIVERGENT`. The entity digests in `outputs` are not used: they also cover the element's name and place, which are no result.

### 3. What a ResultRecord then says

A record is `IDENTICAL` only if every number in it was calculated again. Three things are not the kernel's: how a measurand follows from a feature (a diameter is twice a radius), the uncertainty, and the decision. In the first step the verifier knows one list of measurands (`radius`, `diameter`, and the angle of a cone), each with its exact formula. A record with an uncertainty or a decision is `NOT_REPLAYABLE`, with the values behind it reported one by one. The form `verify-result@1` of today stays for kernels that give whole results; none does.

### 4. What is `NOT_REPLAYABLE`, in words for a person

| Case | Sentence |
|---|---|
| The entry names no kernel | "The project does not say which version of the calculation program made this value." |
| A step that is no kernel call, such as an import or a filter, made the input | None: the points are taken as they are, and the report says so |
| An outlier policy, a bound for an axis, a slot with options, a tangent plane | "This value comes from several calculations or settings that the kernel does not offer as one call." |
| A scan comparison or a mesh operation | "This kind of result cannot be calculated again by this program yet." |
| The input was erased or is not in the package | "The points of this value are not in the package." |
| An event in a newer form | "This value was written by a newer version than this program knows." |

A chain, such as a distance between two fitted axes, is each value by itself: a row for each, every input being the value of a row before. So the plan of TRUST.REPLAY.SELECT stays, with the element in place of the output digest.

### 5. The kernel's name

Without it no value can be replayed honestly. The app is linked with the native kernel; the entry names the manifest that also lists the WASM module (KRN.MAN.MANI). A build that has no manifest goes on writing "no kernel attested", and its values are `NOT_REPLAYABLE` with the first sentence. As an exception for trying it out, `fid-verify replay --kernel <file>` could run a module that the person names; the report then says that the project did not name it.

### 6. Size

A point in JSON takes about 58 bytes against 24 in `points@1`; 10,000 points are 0.6 MB, compressed in the package. Nothing is stored twice. For scans the blob goes into the package once.

## The smallest first case

A real project from the command line: `project create-project`, `geo create-point-set`, `fit ls-cylinder`, then an export of that one value, `fid-verify <package> --replay`. Its algorithm `fit.cylinder.ls@1.0.0` is in the kernel. Needed:

1. the kernel manifest in the app's entries, or `--kernel` for the trial;
2. the two events in the verifier, with the translation of the parameters, checked against `fid-fit-cmd` by fixtures that the app wrote;
3. an exporter for `results/values.json` with a segment that includes the inputs;
4. in TRUST.REPLAY: rows in place of output digests.

Adversarial tests: the value changed in the event (2 finds it), the value and its digest changed with the commitment made anew (4 finds it), another point set, the row of another element, a later change of the element left out by the row.

## Until this is decided

The replay keeps its assumption for the packages of its fixtures only. `OUTPUT_CHANGED` must not be read as a finding about a real project; there is no way to make such a package yet.

## What is not known

- Whether the native build and the WASM module give the same bits for every fit. For the 27 reference calls they do, on Linux x86-64.
