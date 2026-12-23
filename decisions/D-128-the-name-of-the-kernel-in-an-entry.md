---
id: D-128
title: How an entry names the kernel that calculated it
status: accepted
raised_by: D-127
blocks: []
decide_by: 2027-01-31
updated: 2026-12-22
---

# D-128: How an entry names the kernel that calculated it

**Status: ACCEPTED 2026-12-22 by the coordinating session (D-052), with one change: the member of point 3 becomes part of the next header version that the owner of the entry format defines, and not a version of its own. The number 3 is taken by `replay_commit`. Only point 7 is begun.**

## Question

Every entry of the app records "no kernel attested", so no value of a real project can be calculated again (D-127, section 5). Which digest does an entry record, who puts it there, and how does everybody see that a build is not a release?

## Proposal

**1. Which digest.** The digest of the manifest core, as in D-090, point 6. The program cannot hold the digest of the whole manifest, because that manifest holds the hash of the program. The verifier finds the manifest by it, and there the hash of the WASM module.

**2. Where it comes from.**

- *Release:* the constant that `fid-manifest-gen core` writes (D-090). It needs reference data that a person froze.
- *Any other build:* a **development core**, made by the build script of `fid-kernel-dev`, a crate beside the kernel (a crate of the kernel may have none, and `layers.toml` lets none depend on it), from the bytes of the kernel's crates, `Cargo.lock` and the committed files in `kernel-build/`. It holds no target, path, time or compiler flags, so one commit gives the same digest on every machine, and `fid` and the WASM module agree. It names the sources and does not prove which compiler built them. `claude/mm-unc` has most of this in `fid-compose`; it moves there without its target and flags.

**3. How everybody sees it.** A digest does not show what it names, so the entry says it. A header that names a development kernel has schema version 6 (agreed with `CORE.JRN.ENTRY`, which defines and builds it) and the member `manifests.kernel_state: "development"`. All other headers keep their form. A reader that does not know that version refuses the entry. In the code `KernelAttestation` gets the value `Development(digest)`, and `attested_kernel()` gives nothing for it. So every reader of today stays strict. Surfaces that show the kernel say "calculated by a version that has not been released".

**4. Who puts it in.** The bus, when it builds the entry. The composition gives it the digest, the state and the algorithm IDs of the table. If the command declares an algorithm of the table, the entry names the kernel, otherwise the reserved digest. No command can set it. It means that this kernel was linked in and the command may use it; which algorithm ran stands in the value. The fit algorithms outside the table (`fid-fit-cmd/tests/kernel_table.rs`; the 12 inscribed and tangent ones are in it since 2026-12-22, the nominal curve, polyline and spline are not) get no name until the table has them. A test fails if a value names an algorithm that its command does not declare.

**5. Verify and replay.**

| Entry | `fid-verify` | Replay of a project |
|---|---|---|
| Old, no kernel | `NOT_REPLAYABLE`, sentence 1 of D-127. No name is ever added | `attested` false |
| Development | `NOT_REPLAYABLE`. With `--kernel <file>` it calculates and compares, says that the version is not released, and never reports a verified package | `attested` false |
| Release | As in D-127 | `attested` true if the digests are equal |

The replay asks only entries whose command declares an algorithm of the table. Without one, `attested` is false.

**6. Uncertainty.** Nothing gets looser. `kernel_manifest_unset` asks the table for the core digest of a release. The development digest is never attached to that table, so the answer stays. The state of D-108 keeps its mark and its limits. A test holds both.

**7. Same bits.** H-1: the WASM module, the native kernel and the fit commands give the same output bytes for 100 % of the reference calls. The first two are tested already, each against `golden-v1.txt`. Since 2026-12-22 the calls cover every algorithm of the table, and the same points and settings go through the fit commands. Not yet: 10,000 points. One differing byte falsifies H-1. A pass holds for the calls and platforms that were run.

## Options that were left out

| Option | Why not |
|---|---|
| The entry names a development kernel by its digest only | A reader sees no difference to a release |
| No name for development builds | Honest, but the way from a project to the verifier stays untried until the first release |
| Each command reports its kernel | One that forgets it, or says something else, is not noticed |

## Order of work

First the development core, after `claude/mm-unc` is in the base; then the header version and its readers, the bus, and H-1. The verifier is for `claude/mm-agentio`: its reader of the journal segment accepts schema version 1 only and needs the later ones.

## What is not certain

- Entries of development builds cannot be read by older builds. Before the first release that seems acceptable.
- Whether macOS and Windows give the same bits. Neither has been run.
