---
id: D-139
title: The laz crate as the codec of LAZ files
status: accepted
raised_by: IO.CLOUD.LAS.LAZ
blocks: [IO.CLOUD.LAS.LAZ]
decide_by: before the leaf is built
updated: 2026-12-23
---

# D-139: The laz crate as the codec of LAZ files

**Status: ACCEPTED 2026-12-22 under D-052 (autonomous architecture decisions); an independent agent reviews it with the leaf.**

## Question

Which code decompresses and compresses LAZ point records, given that CONSTITUTION §8 allows `unsafe` only as a named exception and wants no panic on hostile input?

## Context

- LAZ has no written standard: the format is what the program LASzip does. Many scanners and converters write it.
- `laz` 0.14.0 (the project laz-rs) is a port of LASzip to Rust. Licence `Apache-2.0`, on the allowlist of `deny.toml`. It depends on `byteorder` and `num-traits`; its feature `parallel` (rayon) stays off.
- It uses `unsafe` for speed, not for foreign code: raw pointers into the output buffer of the arithmetic coder (writing only), and reads and writes without a check of the index in the tables of the models, in the packing of records and in the memory of the last points. In the places that were read, those tables have a size that the point format fixes, not the file, and the index is a masked or fixed number; not every place was read. It also has `expect` and `assert` in some places.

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

## What holds back a hostile file

- **Memory.** The codec gets one chunk. Its bytes and the records it must give are charged to the budget of `IO.REG.LIMITS` before either is reserved, so a chunk that says it holds billions of points is `limit_exceeded`.
- **Endless chunks.** The number of chunks must fit the number of points in the header, the chunks must lie one after another within the point data and hold together exactly those points. The codec is asked for that number of records and stops there, or at the end of the bytes of the chunk. It is never asked to go on until it says that it is done.
- **What is left.** An error in the `unsafe` code of the crate that a prepared file reaches would not be caught by rule 3. Against that stand only the fuzz target `las_read` and the tests with damaged files: six files of LASzip cut at 101 places each, with a chunk table that is wrong or elsewhere, with counts up to 2^64-1 and with random bytes in place of the table, the points or all, and 10,000 random changes. Each was an answer, and the process that read them all took 8.3 MB at most; the crate has not been run under Miri here [unverified].

## Consequences

- The exact versions are those in `Cargo.lock`. A new version is a change to review.
- With `panic = "abort"` rule 3 would not hold. No profile of the workspace sets it.
