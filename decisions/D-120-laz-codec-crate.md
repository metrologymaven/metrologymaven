---
id: D-120
title: The laz crate as the codec of LAZ files
status: accepted
raised_by: IO.CLOUD.LAS.LAZ
blocks: [IO.CLOUD.LAS.LAZ]
decide_by: before the leaf is built
updated: 2026-12-22
---

# D-120: The laz crate as the codec of LAZ files

**Status: ACCEPTED 2026-12-22 under D-052 (autonomous architecture decisions); an independent agent reviews it with the leaf.**

## Question

Which code decompresses and compresses LAZ point records, given that CONSTITUTION §8 allows `unsafe` only as a named exception and wants no panic on hostile input?

## Context

- LAZ has no written standard: the format is what the program LASzip does. Many scanners and converters write it.
- `laz` 0.14.0 (the project laz-rs) is a port of LASzip to Rust. Licence `Apache-2.0`, on the allowlist of `deny.toml`. It depends on `byteorder` and `num-traits`; its feature `parallel` (rayon) stays off.
- It holds `unsafe` in the arithmetic coder and one table of the models, and `expect` and `assert` in some places.

## Options

| Option | For | Against |
|---|---|---|
| A. Depend on `laz`, behind bounds of our own | Used by other LAS tools, tested against LASzip | `unsafe` and possible panics in a dependency |
| B. Write the codec here | No `unsafe`, no panic | Some thousand lines whose only reference is another program |
| C. Bind LASzip itself (C++) | The reference | Foreign code that is not memory safe, a C++ build |

## Decision

Option A.

1. `fid-io-las` may depend on `laz` `0.14`, without `parallel`. This is a named exception of CONSTITUTION §8 for this one use; project crates stay free of `unsafe`.
2. `fid-io-las` checks the LAZ record, the chunk table and the sizes against the file and the limits before the codec gets a chunk. The codec sees the bytes of one chunk in memory, never the file.
3. A panic inside the codec is caught and refuses the chunk (`malformed{chunk}`).
4. Tests read files that LASzip wrote, compare the records with those LASzip was given, and feed damaged files.

## Consequences

- The exact versions are those in `Cargo.lock`. A new version is a change to review.
- With `panic = "abort"` rule 3 would not hold. No profile of the workspace sets it.
