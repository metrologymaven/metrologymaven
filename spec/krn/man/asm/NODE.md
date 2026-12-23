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
updated: 2026-12-17
---

# KRN.MAN.ASM: Kernel assembly and call encodings

## Purpose

Puts the algorithms of the kernel into one table that can be called by ID. The kernel crates offer Rust functions with typed arguments. A call that is recorded, repeated by a verifier or run in the WASM reference artifact consists of bytes. This leaf defines those bytes for point sets and fit parameters and registers the fits, so that the reference artifact computes fits and not only test algorithms.

## Scope

**In:** the crate `fid-kernel` with the table of registered algorithms; the encodings `points@1` and `fit-params@1`; a typed way to make a call; the list of `fid-fit`'s spec cards as data; the table in the reference build of `fid-kernel-wasm`; golden calls of every registered algorithm.
**Out:** fits that need a setting beside the fit parameters, constructions, decisions and uncertainty (a later change registers them, see Open questions); the manifest of a release (`KRN.MAN.MANI`); the encoding of a stored point set (`GEO.TYPES.DIGEST`).

## Requirements

- **REQ-KRN.MAN.ASM-001** The crate shall offer one algorithm table in which every algorithm has its spec card.
- **REQ-KRN.MAN.ASM-002** The output of a registered fit shall equal the canonical encoding of what the fit's function returns for the decoded arguments, bit for bit.
- **REQ-KRN.MAN.ASM-003** If input or parameter bytes are not exactly what the encoder writes for their value, then the call shall return a typed error.
- **REQ-KRN.MAN.ASM-004** If a call has a seed and the algorithm draws no random numbers, then the call shall return `invalid_params` with the reason `seed_not_accepted`.
- **REQ-KRN.MAN.ASM-005** Every spec card of `fid-fit` shall either belong to a registered algorithm or be listed with the reason why its algorithm is not registered.
- **REQ-KRN.MAN.ASM-006** If a call has no seed and the algorithm draws random numbers, then the call shall return `invalid_params` with the reason `seed_required`.
- **REQ-KRN.MAN.ASM-007** If a fit does not take the parameters of a call, then the call shall return `invalid_params` without reading the points.

## Acceptance criteria

- **AC-1** Given the table, then the registered IDs equal the card IDs, and each card file of `fid-fit` is registered or named in the list; a new card file that is neither fails the test.
- **AC-2** Given the golden calls in `fixtures/man/asm`, written by an encoder that shares no code with the crate, then every registered algorithm is called at least once and the answers equal the pinned ones on every platform.
- **AC-3** Given each of those calls, then its output equals the encoded result of a direct call of the function.
- **AC-4** (error path) Given the parameter bytes with any byte replaced, left out or doubled, or cut short, then they are refused or are exactly what the encoder writes for the value that was read; given point bytes with a wrong length, header, `-0.0`, subnormal or non-finite number, then the call is refused with the code of that fault. The same holds for the components of normals, except that a subnormal one is accepted.
- **AC-5** Given the reference build of `fid-kernel-wasm`, then its shim gives the pinned stdout and exit code for the golden calls, and for refused ones the pinned reason.
- **AC-6** Given each registered fit and each set of the three constraints, then parameters that the fit does not take are refused as such even if the points are malformed, and those that it takes are not.
- **AC-7** Given the settings that fits have beside their parameters, then each has the value that the test pins.

## Design

- **Registry command(s):** none.
- **Data structures:** `fid_kernel::table() -> AlgorithmTable`; `fits::FITS`, `fits::call`; `points::{encode, decode}`; `params::{encode, decode}`; `fid_fit::cards::CARDS`. The cards are compiled in from `fid-fit/src/cards.rs`, which a test writes from `cards/` and compares with it: nothing that is compiled may lie outside `src/` (`KRN.MAN.MANI.IMPL`).
- **Algorithm:** decode, call the fit, encode its result.
- **Errors:** those of `KRN.MAN.KCI`; `malformed_points`, `negative_zero`, `allocation_failed` and the codes of the fits as algorithm errors; `malformed_params`, `negative_zero`, `seed_not_accepted`, `seed_required` and the field names of the fit contract as reasons of `invalid_params`.
- **Determinism:** D0.
- **Performance budget:** encoding and decoding are linear in the number of points.
- **Crate:** `fid-kernel` (layer `kernel`).

### Pinned choices (every value-affecting choice; changing one changes outputs or verdicts)

- **`points@1`.** Little-endian. `FIDPTS`, the byte 1, a flag byte (0 without normals, 1 with them), the number of points as `u64`, then x, y, z of every point in metres as `f64`, then the components of every normal if there are any. The length has to fit exactly and is checked before anything is allocated. The order of the points is part of the value, because results name points by index.
- **`fit-params@1`.** Canonical JSON (RFC 8785) with the members `constraints`, `nlls`, `schema`, `thresholds` and `weights`. Numbers are the 16 lowercase hexadecimal digits of their bit pattern, as in the result of a fit. `nlls.max_iter` is a decimal string. Members of `constraints` are there only if the constraint is. `weights` is always `uniform`, because no registered fit takes others. The fitting method is not in the parameters; the algorithm ID has it.
- **`fit-settings@1`** (2026-12-22), for the 12 fits that need a setting which has no default. Canonical JSON with the members `fit` (a whole `fit-params@1`), `schema` and `settings`: `boundary_tol` and `tr_fraction` of the three inscribed fits; `outward`, `rock_tol` and `side_tol` of the tangent lines and planes; `rock_tol`, `side` (`inner` or `outer`) and `side_tol` of the tangent cylinders. The variant of a tangent fit is in its ID.
- **`optimum`.** The answer of every fit says whether it is proven to be the best one, everywhere or within the region that was searched, or not proven. The rule is that of `fid_fit::proof`, which the fit commands use too: what the certificate leaves open must be at most a ten-thousandth of the spread of the residuals, or 0.1 nm [unverified limits]. A fit without a proof is given with these words; no free tangent cylinder has one.
- **One encoding per value.** `-0.0` is refused on reading, and the encoders write `+0.0` for it. Two calls that mean the same have the same digests.
- **All fit parameters are in the bytes**, also those that a fit does not use. So a default of `FitParams` that changes later cannot change what an old call means. A field that is added to `FitParams` breaks the build of the encoder and the decoder, so it cannot get a default in old bytes; it needs `fit-params@2`.
- **Settings that a call cannot change.** Seven fits have settings that `fit-params@1` does not carry. The version of the algorithm fixes them. `tests/fixed.rs` pins them together with the public constants of the fits, so that a change of one is not overlooked: after the first released manifest it needs a new version of the algorithms that use it.

| Fit | Fixed settings |
|---|---|
| `fit.cone.ls@1.0.0` | no fixed half-angle; refused within 0.1 degrees of a cylinder or of a plane; the apex is reported up to 1 m away; largest condition number 300; largest uncertainty of the axis 1e-3 rad |
| `fit.ellipse.ls@1.0.0` | refused as a circle if the axes differ by at most 1e-3 of the larger one |
| `fit.circle2.mz@1.0.0` | 4 starts; the solver settings |
| `fit.line3.mz@1.0.0` | the points are at least twice as long as they are wide |
| `fit.line2.mz@1.0.0`, `fit.plane.mz@1.0.0`, `fit.cylinder.mz@1.0.0` | the solver settings (100 steps, relative step 1e-12) |

- **Operators of uncertainty models.** `unc.op.linear@1.0.0`, `unc.contrib.thermal@1.0.0` and `unc.contrib.stylus_radius@1.0.0` are registered since 2026-12-22. Their encodings are those of `UNC.PROP.MCM.BLOCK`: canonical JSON parameters of their own, and one little-endian double for each port. They take no seed.
- **Seed.** Cylinder and cone (least squares), circle and cylinder (minimum zone) and the smallest circumscribed cylinder draw random starts. A call of these must have a seed, and a call of another fit must not. The functions use 0 without a seed; a call does not, because the result would not say so.
- **What a fit takes** is asked of the fit: with no points it refuses the parameters, or else that there are no points. One fault of the parameters shows only with points: a fixed direction of `fit.line2.mz@1.0.0` that has no part in the plane.
- **Errors carry a code only.** The index or number that some errors of the fits have is left out, as `KRN.MAN.KCI` asks.

## Test fixtures

`fixtures/man/asm/` (CC-BY-4.0, invented): `calls-v1.txt`, written by `make_fixtures.py` (Python stdlib, exact rational points); `golden-v1.txt`, the same calls with the kernel's answers, in the form that `fid-wasm-check golden` reads. The answers are pins of the crate's own output, so they show that all platforms agree and not that a fit is right. The fits have their own reference data.

## Build prompt

> Create the kernel crate `fid-kernel` (no third-party dependencies, no I/O). Define `points@1` and `fit-params@1` as on this page, each with an encoder and a strict decoder that refuses every other byte string for the same value. Wrap every `fid_fit::contract::Fit` whose settings are all in `FitParams` as a `KernelAlgorithm` and put them with their spec cards into one `AlgorithmTable`. Test that each call by ID gives the bytes of a direct call, that no card is left out silently, and that an independent encoder makes the same calls. Let `fid-kernel-wasm` use the table in its reference build.

## Open questions

- **Not registered yet:** the nominal curve, the polyline and the spline, the two cylinders whose axis is held, and the four cross-checks in the plane or space with a result type of their own. Each needs an encoding for what `fit-params@1` and `fit-settings@1` do not have. The same holds for the cards of `fid-construct` and `fid-kdec`, which have other inputs than points, and for 10 of the 13 cards of `fid-kunc`, which work on models and samples.
- **Large point sets.** The crate takes up to 2^24 points. A call to the reference artifact may have 64 MiB, which is about 1.3 million points, and its limit of fuel can stop a large fit earlier. So there are results that the artifact cannot repeat.
- **`depends_on` does not name `KRN.LSQ.TRAIT`,** whose parameters and results the encodings carry. That page depends on `KRN.MAN`, so the spec tree would have a cycle.
- **Nothing tells a caller that a fit is missing.** A call of one of them gets `unknown_algorithm`, like a misspelled ID.
- **The golden calls also run in WebAssembly** since 2026-12-16 (#902): the CI job `wasm32` sends them through the sealed reference module on Linux x86-64 and compares exit code and stdout to the byte. The same file is checked natively on three platforms. So the module gives the same result bits for the 18 calls that have a result, and the same code and reason for the 4 that are refused. Other hosts of the module are not covered.
- **The validation harness sends these bytes.** `crates/fid-val/src/call.rs` writes `points@1` and `fit-params@1` from this page, and the CI job `wasm32` puts the reference data to the sealed module with them (`scripts/val-chain-ci.sh`). Its toy artifact for the fixtures of `KRN.MAN.VAL.RUN` still has algorithms of its own.
- **Nothing in the program makes calls by ID yet.** The fit commands call the functions. Once results of record name their call, they should go through `fits::call` and `evaluate`.
- **Maintainer waiver, 2026-12-15** (AGENTS rule 1): the pull request that adds this page also has the code, because the page records the encodings that the code defines. The waiver covers the pages of `KRN.MAN` and `KRN.MAN.WASM` too, where the same pull request corrects what they say about the table and the errors.
- **Which kernel (D-090).** `table()` attaches the core digest of a release build, and `identity()` gives it or says that the kernel is unreleased. The fit commands of `fid` call the functions and not the table; `crates/fid-fit-cmd/tests/kernel_table.rs` names the 3 algorithms of commands that the table lacks, and `tests/value.rs` there compares each command with the kernel to the byte. No result records the identity yet.
- **The name of an unreleased kernel (D-128, 2026-12-23).** `development_core()` of the crate `fid-kernel-dev` gives one digest of what the kernel is made of: every file of `fid-kernel` and of the crates it depends on, without tests, benches and examples, and `Cargo.toml`, `Cargo.lock` and `kernel-build/`. The `build.rs` of that crate makes it; it is beside the kernel, because a kernel crate may have no build script (`KRN.MAN.MANI.IMPL`). No target, path, time or compiler flag is in it, so a commit has one such name on every machine; it does not prove which compiler built the program. The table never holds it, so whoever asks for a released kernel still gets none. No journal entry has it yet: that waits for header version 6 (`CORE.JRN.ENTRY`).

## Children

_Leaf: none._
