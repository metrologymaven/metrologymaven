---
id: D-090
title: How a kernel manifest covers the kernel inside fid
status: accepted
raised_by: trial run of KRN.MAN.MANI.GEN for the release pipeline
blocks: [KRN.MAN.MANI.GEN, ECO.REL.PKG]
decide_by: 2027-01-05
updated: 2026-12-22
---

# D-090: How a kernel manifest covers the kernel inside `fid`

## Question

People run the kernel as part of the program `fid`. How does `fid` say which kernel it contains, and how does the kernel manifest check and record it?

## Context

[KRN.MAN.MANI.GEN](../spec/krn/man/mani/gen/NODE.md) works in two stages. Stage `core` computes the digest of the manifest core and writes it into a generated constant. Stage `finish` hashes each artifact, asks it for that digest with the query `kernel.manifest.core_digest@1.0.0`, and writes the manifest. Read on 2026-12-22, three things keep `fid` out of this:

1. The constant is in `fid-kernel-wasm`. `fid_kernel::table()`, which any other program would use, has no core digest, so the query answers `manifest_core_digest_unset`.
2. `finish` starts an artifact with a fixed command and speaks the call protocol of `fid-kernel-wasm` to it. `fid` has no mode that speaks it.
3. The tree has no generator configuration, no list of registrations and no `native_gate` policy file for the real kernel. They exist for the toy kernel only.

Without an identity a result from `fid` cannot name the kernel that computed it. The nodes that record a kernel digest beside a result (full uncertainty propagation among them) then have to refuse or say that it is unknown.

The commands of `fid` call the crates of the kernel directly and not through the table. So an answer of the table shows which sources were compiled in, and not that a command went through the table.

## Options

| Option | For | Against |
|---|---|---|
| A: `fid` is an artifact of the manifest, with a mode that speaks the call protocol | One check for every artifact; the file that is hashed is the file that answers | A new entry point in `fid`; the hash has to be taken after signing |
| B: the manifest lists only `fid-kernel-wasm` and the native kernel runner, and `fid` names a manifest that it was released with | No change in `fid` | Nothing checks that `fid` was built from those sources: a wrong pairing is not noticed |
| C: `fid` reports the core digest, and no manifest hashes `fid` | Small | The digest says which sources; no record ties it to the program that people have |

## Recommendation

Option A, in this form.

1. **One constant.** The generated file moves to `crates/fid-kernel/src/manifest_core_digest.rs`, and `fid_kernel::table()` attaches the digest. `fid-kernel-wasm` and `fid` both get it from there. Stage `core` already refuses a constant that an implementation closure reads (`constant_in_closure`). The algorithms are registered from their own crates and not from `fid-kernel`, so the closures stay free of it.
2. **The mode.** `fid kernel-call` reads one call set from standard input, evaluates it on `fid_kernel::table()` and writes the result table, in the encoding that `fid-kernel-wasm` has. It opens no project, reads no file and no environment, and is not a registry command: it changes nothing and has no place in a journal. It is listed in the help as a tool for release checks.
3. **The artifact.** The artifact list gets the role `host`. Its command is derived like the others: the file, then `kernel-call`. A command that is not one of the derived ones stays impossible. `finish` hashes the file that it starts.
4. **Every platform.** `finish` starts the signed file of each platform that a release has, so it runs where that file runs: on a machine of that platform, one after another, or on each with the parts put together at the end. A file that `finish` cannot start is not in the manifest, and a release that has it fails.
5. **Order in a release.** `core`, build, sign, `finish`, publish. Signing changes the file, so a hash taken before it names a program that nobody has. The manifest is published beside the package and not inside it; the program holds only the core digest, so nothing is circular. No step notices sources that change between `core` and the build: the program holds the digest that `core` wrote, whatever it was built from. A release therefore runs both from one clean checkout, and a program is tied to its sources only by building it again from them.
6. **What a result records.** The core digest from the table. A build whose constant is `None` (every build outside a release) records that the kernel is unreleased, in words and not as a digest of zeros or of the sources. A digest of the sources may stand beside the words, under a name that says it is no release (D-108). A reader that needs a released kernel refuses it. The answer of a kernel call says it too: its member `kernel` is the core digest or the word `unreleased`. What compares the answers of two releases, or of two builds, leaves that member out (`fid-xart`).
7. **Calls outside the table.** An algorithm that a command of `fid` uses and that the table lacks is not covered by the manifest. A test compares the algorithm IDs of the registry definitions whose module is `fit` with those of the table, and names each difference with its reason. A new difference fails it.
8. **Inputs of stage `core` for the real kernel**, committed as files that are reviewed like code: the generator configuration; the registrations, written by a test from the table of `fid-kernel` and not by hand; `native_gate` with the value `measured-only`, which only the steering group changes.

What this does not do: it freezes no reference data. Stage `core` on the real tree still stops with `missing_source` until a person has frozen a release of reference data (REQ-UNC.RDL.FREEZE-004). No manifest is generated or committed before that.

## Consequences if accepted

- `KRN.MAN.MANI.GEN`: role `host`, the derived command and the place of the constant; a test in which a `fid` with another core digest is refused with `core_digest_mismatch`.
- `KRN.MAN.ASM`: the table attaches the constant; the comparison of point 7.
- `ECO.REL.PKG` and its children: the order of point 5.
- The nodes that record a kernel digest: point 6 for a build without one.

## Decision

**Option A as recommended**, accepted 2026-12-22 after the review of an independent agent ([D-052](D-052-autonomous-zero-human-bottlenecks.md)), which added point 4.

**Done 2026-12-22, points 1, 2, 3, 6, 7 and 8:** the constant and the identity in `fid-kernel`, `fid kernel-call`, the role `host`, the comparison of algorithm IDs, and the inputs of stage `core`. **Open:** points 4 and 5, which are steps of a release (`ECO.REL.PKG`), and the results that should record the identity.
