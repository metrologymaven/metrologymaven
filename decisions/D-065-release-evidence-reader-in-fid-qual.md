---
id: D-065
title: The release-evidence statement is read and written in fid-qual
status: accepted
raised_by: Review of PR 915 (QUAL.EVID.LAYOUT)
blocks: []
decide_by: 2026-12-16
updated: 2026-12-16
---

# D-065: The release-evidence statement is read and written in fid-qual

**Status: ACCEPTED 2026-12-16, by the maintainer's agent under the standing delegation of such decisions.**

## Question

`QUAL.EVID.LAYOUT` named the tool crate `fid-xtask` for the library that reads and writes the statement of a release's evidence. Which crate should have it?

## Context

- The release workflow writes the statement (`QUAL.EVID.ASSEMBLE`, in `fid-xtask`).
- The installed program reads it: the installation check compares the installed kernel with the statement's `kernel_manifest` member (`QUAL.IQOQ.IQ`).
- No crate may depend on a `tool` crate (`layers.toml`), so the installed program cannot use a library in `fid-xtask`.

## Options

| Option | For | Against |
|---|---|---|
| A. `fid-xtask`, as the page said | No change of the page | The installed program needs a second reader, and two readers can disagree about what is valid |
| B. **`fid-qual`** (accepted) | One reader for both; the crate already holds the other qualification code of the program | The shipped program contains a writer that it does not use |
| C. A new crate | Smallest dependency for each user | One more crate for one file format |

## Decision

1. The types, the reader and the writer are in `fid_qual::evid::layout`. `fid-xtask` uses them.
2. Every Rust program of this project that reads the statement uses this reader. Programs of others have `schemas/qual/evidence-statement-1.schema.json`.
3. Collecting the files, hashing them and deciding whether the evidence is complete stays in `fid-xtask`.

## Consequences

`QUAL.EVID.LAYOUT`, `QUAL.EVID.ASSEMBLE` and `QUAL.VAP.SUPQ` name `fid-qual` for this part.
