---
id: KRN.MAN.ASM
title: Kernel assembly and call encodings
level: 3
parent: KRN.MAN
kind: task
status: leaf
phase: P0
size: M
owners: []
claimed_by:
built_in: [fid-kernel, fid-fit, fid-kernel-wasm]
built_pr: 897
satisfies: [REQ-KRN.MAN-001, REQ-KRN.MAN-003]
covers: []
depends_on: [KRN.MAN.KCI, KRN.MAN.CARD]
side_effect: R0
determinism: D0
cli: []
mcp: []
journal: []
updated: 2026-12-15
---

# KRN.MAN.ASM: Kernel assembly and call encodings

## Purpose

Puts the algorithms of the kernel into one table that can be called by ID. The kernel crates offer Rust functions with typed arguments. A call that is recorded, repeated by a verifier or run in the WASM reference artifact consists of bytes. This leaf defines those bytes for point sets and fit parameters and registers the fits, so that the reference artifact computes fits and not only test algorithms.

## Scope

**In:** the crate `fid-kernel` with the table of registered algorithms; the encodings `points@1` and `fit-params@1`; a typed way to make a call; the list of `fid-fit`'s spec cards as data; the table in the reference build of `fid-kernel-wasm`; golden calls of every registered algorithm.
**Out:** fits with settings beside the fit parameters, constructions, decisions and uncertainty (a later change registers them, see Open questions); running the golden calls through the module in CI (a change to the workflow, kept apart by AGENTS rule 6); the manifest of a release (`KRN.MAN.MANI`); the encoding of a stored point set (`GEO.TYPES.DIGEST`).

## Requirements

- **REQ-KRN.MAN.ASM-001** The crate shall offer one algorithm table in which every algorithm has its spec card.
- **REQ-KRN.MAN.ASM-002** The output of a registered fit shall equal the canonical encoding of what the fit's function returns for the decoded arguments, bit for bit.
- **REQ-KRN.MAN.ASM-003** If input or parameter bytes are not exactly what the encoder writes for their value, then the call shall return a typed error.
- **REQ-KRN.MAN.ASM-004** If a call has a seed and the algorithm draws no random numbers, then the call shall return `invalid_params` with the reason `seed_not_accepted`.
- **REQ-KRN.MAN.ASM-005** Every spec card of `fid-fit` shall either belong to a registered algorithm or be listed with the reason why its algorithm is not registered.

## Acceptance criteria

- **AC-1** Given the table, then the registered IDs equal the card IDs, and each card file of `fid-fit` is registered or named in the list; a new card file that is neither fails the test.
- **AC-2** Given the golden calls in `fixtures/man/asm`, written by an encoder that shares no code with the crate, then every registered algorithm is called at least once and the answers equal the pinned ones on every platform.
- **AC-3** Given each of those calls, then its output equals the encoded result of a direct call of the function.
- **AC-4** (error path) Given the parameter bytes with any byte replaced, left out or doubled, or cut short, then they are refused or are exactly what the encoder writes for the value that was read; given point bytes with a wrong length, header, `-0.0`, subnormal or non-finite number, then the call is refused with the code of that fault.
- **AC-5** Given the reference build of `fid-kernel-wasm`, then its shim gives the pinned stdout and exit code for the golden calls.

## Design

- **Registry command(s):** none.
- **Data structures:** `fid_kernel::table() -> AlgorithmTable`; `fits::FITS`, `fits::call`; `points::{encode, decode}`; `params::{encode, decode}`; `fid_fit::cards::CARDS`. The cards are compiled in from `fid-fit/src/cards.rs`, which a test writes from `cards/` and compares with it: nothing that is compiled may lie outside `src/` (`KRN.MAN.MANI.IMPL`).
- **Algorithm:** decode, call the fit, encode its result.
- **Errors:** those of `KRN.MAN.KCI`; `malformed_points`, `negative_zero`, `allocation_failed` and the codes of the fits as algorithm errors; `malformed_params`, `negative_zero`, `seed_not_accepted` and the field names of the fit contract as reasons of `invalid_params`.
- **Determinism:** D0.
- **Performance budget:** encoding and decoding are linear in the number of points.
- **Crate:** `fid-kernel` (layer `kernel`).

### Pinned choices (every value-affecting choice; changing one changes outputs or verdicts)

- **`points@1`.** Little-endian. `FIDPTS`, the byte 1, a flag byte (0 without normals, 1 with them), the number of points as `u64`, then x, y, z of every point in metres as `f64`, then the components of every normal if there are any. The length has to fit exactly and is checked before anything is allocated. The order of the points is part of the value, because results name points by index.
- **`fit-params@1`.** Canonical JSON (RFC 8785) with the members `constraints`, `nlls`, `schema`, `thresholds` and `weights`. Numbers are the 16 lowercase hexadecimal digits of their bit pattern, as in the result of a fit. `nlls.max_iter` is a decimal string. Members of `constraints` are there only if the constraint is. `weights` is always `uniform`, because no registered fit takes others. The fitting method is not in the parameters; the algorithm ID has it.
- **One encoding per value.** `-0.0` is refused on reading, and the encoders write `+0.0` for it. Two calls that mean the same have the same digests.
- **Nothing is filled in.** All settings are in the bytes, also those that a fit does not use. A default that changes later cannot change what an old call means.
- **Seed.** Cylinder and cone (least squares), circle and cylinder (minimum zone) and the smallest circumscribed cylinder draw random starts and take a seed. Without one they use 0, but the result does not say so: it has no seed, as the call has none.
- **Errors carry a code only.** The index or number that some errors of the fits have is left out, as `KRN.MAN.KCI` asks.

## Test fixtures

`fixtures/man/asm/` (CC-BY-4.0, invented): `calls-v1.txt`, written by `make_fixtures.py` (Python stdlib, exact rational points); `golden-v1.txt`, the same calls with the kernel's answers, in the form that `fid-wasm-check golden` reads. The answers are pins of the crate's own output, so they show that all platforms agree and not that a fit is right. The fits have their own reference data.

## Build prompt

> Create the kernel crate `fid-kernel` (no third-party dependencies, no I/O). Define `points@1` and `fit-params@1` as on this page, each with an encoder and a strict decoder that refuses every other byte string for the same value. Wrap every `fid_fit::contract::Fit` whose settings are all in `FitParams` as a `KernelAlgorithm` and put them with their spec cards into one `AlgorithmTable`. Test that each call by ID gives the bytes of a direct call, that no card is left out silently, and that an independent encoder makes the same calls. Let `fid-kernel-wasm` use the table in its reference build.

## Open questions

- **Not registered yet:** 9 of the 25 fits. Five have settings beside the fit parameters (the two maximum inscribed fits with their trust region, the three tangent planes with the material side), and four return a result type of their own. Each needs an encoding for what `fit-params@1` does not have. The same holds for the cards of `fid-construct`, `fid-kdec` and `fid-kunc`, which have other inputs than points.
- **Running the golden calls through the built module** is the next change: a step in the CI job `wasm32` with `fid-wasm-check golden` and the sealed reference module. Until then the calls run natively on three platforms and through the shim, but not in WebAssembly.
- **The validation harness (`KRN.MAN.VAL.HARN`) has its own toy encoding.** It should send these bytes to the reference artifact.
- **Nothing in the program makes calls by ID yet.** The fit commands call the functions. Once results of record name their call, they should go through `fits::call` and `evaluate`.
- **Maintainer waiver, 2026-12-15** (AGENTS rule 1): the pull request that adds this page also has the code, because the page records the encodings that the code defines.

## Children

_Leaf: none._
