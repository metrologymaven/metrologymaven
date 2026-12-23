---
id: D-075
title: Springrep as a test-only geometry cross-check
status: accepted
raised_by: owner approval to test springrep as an independent check
blocks: []
decide_by: 2026-12-22
updated: 2026-12-22
---

# D-075: Springrep as a test-only geometry cross-check

## Question

May the project use the third-party B-rep kernel springrep to check its own CAD geometry, and in what role?

## Context

The CAD crates (`fid-geo-nurbs`, `fid-geo-cad`, `fid-geo-dist`, `fid-io-step`, `fid-io-cad-export`) are tested against closed forms and oracles written by the same project. A misreading shared by the code and its oracle, for example of a STEP convention, would pass those tests. A kernel written by other people reads the same files and evaluates the same surfaces without sharing our assumptions.

[springrep](https://github.com/springcraft-ai/springrep) 2.6.0 is a pure-Rust B-rep kernel under `MIT OR Apache-2.0`, first published about five weeks before this decision. Facts checked in the published crate on 2026-12-22:

- the archive's SHA-256 is `0f6535ed4557cf2c8b8e462f786154efd3215631bab12da844f1252c1d4e2c0d`, as the crates.io index states;
- it has no dependencies and no features;
- its library (`src/`) forbids `unsafe` code, and none is present there; three integration tests in the archive (`tests/bspline_eval.rs`, `tests/draw_outline_allocations.rs`, `tests/mesh_allocs.rs`) use it to count allocations, and we never build them;
- its build script reads its own `src` directory, hashes it and sets one compile-time variable. It uses no network, writes no file and starts no program.

## Options

| Option | For | Against |
|---|---|---|
| Do not use it | No third-party code to watch | Shared misreadings stay invisible |
| Use it as a development dependency in the workspace | Runs with the ordinary tests | Enters the root lock file, the licence and layer gates, and every contributor's build |
| Use it in a standalone test-only harness | Independent evidence with nothing added to the workspace | Not run by CI, so somebody has to run it |
| Use it as a kernel of record | Offers solid modelling we do not have | Not possible, for the reasons below |

## Decision

Accepted on 2026-12-22 under [D-052](D-052-autonomous-zero-human-bottlenecks.md), after the owner approved testing springrep as an independent check. The third option is adopted.

1. **Role.** springrep is used only by `tools/cad-xcheck`, a package with its own `[workspace]` table and its own `Cargo.lock`. It never becomes a dependency of the root workspace or of any crate we ship, and no crate may depend on `cad-xcheck`.
2. **Pin.** The requirement is `=2.6.0` and the lock file is committed. A new version is a new review: archive checksum, manifest, the whole build script, and a search for `unsafe`.
3. **Judging.** Closed form decides wherever it exists. Elsewhere a higher-precision evaluation of the definition decides. Agreement between the two kernels is not proof, and neither is presumed right when they differ. Tolerances are fixed before results are seen.
4. **Not evidence of record.** A result from springrep never becomes a reported value, a golden file, a pinned digest or a conformance claim.

**Why it cannot be a kernel of record.** springrep calls the platform's floating-point functions (`sin`, `cos`, `atan2` and others), whose last digits may differ between systems. Our kernel graph requires bit-identical results ([CONSTITUTION](../spec/CONSTITUTION.md)). Its linear tolerance is 1e-7 mm by its own declaration. The project is also weeks old and publishes new versions every few days, so its long-term behaviour and maintenance are unknown.

**How to drop it.** Delete `tools/cad-xcheck` and mark this record superseded. Nothing else refers to it. Reasons to do so include a licence change, a withdrawn release, a build script that does more than hash its sources, or an in-house or better-established independent oracle that covers the same checks.
