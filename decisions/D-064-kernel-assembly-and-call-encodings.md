---
id: D-064
title: One assembly crate joins the kernel algorithms, with its own encodings for points and fit parameters
status: accepted
raised_by: KRN.MAN.WASM (no algorithm in the reference artifact)
blocks: []
decide_by: 2026-12-15
updated: 2026-12-15
---

# D-064: One assembly crate joins the kernel algorithms, with its own encodings for points and fit parameters

**Status: ACCEPTED 2026-12-15, autonomous under founder delegation and D-052.**

## Question

The kernel has a call interface (`KRN.MAN.KCI`), spec cards and a WebAssembly reference artifact, but no algorithm can be called through them: the reference build registers none. Where are the algorithms registered, and what bytes do their calls have?

## Context

- `fid-fit` has 25 fits with spec cards. 16 of them take only a point set, `FitParams` and a seed.
- A result has a canonical encoding (`fid_fit::contract::encode`). Parameters and points have none.
- Stored point sets have an encoding in `fid-geo` (`GEO.TYPES.DIGEST`). It has the frame, the measured channels and masks, and `fid-geo` is not a kernel crate.
- The page of `KRN.MAN.WASM` expects a crate `fid-kernel`, "filled by generated registration code".

## Options

| Option | For | Against |
|---|---|---|
| A. Each kernel crate registers its own algorithms and defines its own bytes | No new crate | Every crate needs the call interface, and the encodings of the same point set can differ |
| B. Use the encoding of stored point sets | One encoding of points | A kernel crate would need `fid-geo`, and calls that compute the same would have different digests because of data the fit does not see |
| C. **A kernel crate `fid-kernel` with a list written by hand and encodings for what a fit takes** (Accepted) | One place to look; the fit crates stay as they are; a call has exactly what determines its result | A second layout of points; the list can miss an algorithm |
| D. Like C, with generated code | Cannot miss an algorithm | A generator to write and check for a list of 16 lines |

## Decision

1. `fid-kernel` (layer `kernel`) holds the table and the encodings `points@1` and `fit-params@1`, as the page of `KRN.MAN.ASM` gives them.
2. The list is written by hand. In place of a generator, a test compares it with the card files: an algorithm with a card is registered or is named with a reason.
3. An encoding has one form per value. Everything else is refused, `-0.0` included.
4. All settings of a fit are in the parameters, and none is filled in. Constants that are not in `FitParams` belong to the algorithm's version.
5. A seed for an algorithm without random numbers is refused and not ignored.
6. A changed encoding gets a new version number in its first bytes or its `schema` member. The old one stays readable as long as a released manifest has algorithms that take it. No manifest is released yet, so until the first release these two may still change (compare D-046).

## Consequences

- The reference artifact answers calls of 16 fits. Its digest changes with every change of a fit.
- Whoever makes a call converts a stored point set into `points@1`, in metres. The link between the two is the caller's to record.
- The fits that are left out need an encoding for their further settings before they can be in the table.
