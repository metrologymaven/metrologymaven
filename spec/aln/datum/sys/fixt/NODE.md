---
id: ALN.DATUM.SYS.FIXT
title: Datum-system alignment fixtures with known transforms
level: 4
parent: ALN.DATUM.SYS
kind: task
status: leaf
phase: P1a
size: S
owners: []
claimed_by:
built_in: [fid-align-solve]
built_pr: 692
satisfies: [REQ-ALN.DATUM.SYS-005]
covers: []
depends_on: [GEO.TYPES.POINTS, KRN.NUM]
side_effect: R1
determinism: D2
cli: []
mcp: []
journal: []
updated: 2026-11-17
---

# ALN.DATUM.SYS.FIXT: Datum-system alignment fixtures with known transforms

## Purpose

A seeded generator and the published fixture set for datum-system alignment: synthetic parts with datum features (planes, bores, shafts), sampled measured points moved by a known transform, noise-free and noisy variants, and expected results. BUILD and CMD test against it; `ALN.DATUM.ISO` reads the same format for ISO cases.

## Scope

**In:** the fixture format `DatumAlignFixture` v1 (JSON plus point files); the generator; the published P1a cases; expected transforms and free-DoF lists.
**Out:** DMT rows and their expected interpretations (`GDT.RES`); ORS-DRF reference cases (`UNC.ORS`); ISO cases (`ALN.DATUM.ISO`).

## Requirements

- **REQ-ALN.DATUM.SYS.FIXT-001** The generator shall produce, from one seed, at least the cases `block_abc` (three perpendicular planes), `plate_bore` (plane then perpendicular bore), `shaft_face` (cylinder then end face) and `block_abc_noisy`, byte-identical on every platform.
- **REQ-ALN.DATUM.SYS.FIXT-002** Each case shall carry the nominal datum features, measured points per datum feature (at least 200 per feature), the known transform (rotation up to 5 degrees, translation up to 10 mm), the expected free DoF and a noise level (0, or Gaussian with stated standard deviation and seed).
- **REQ-ALN.DATUM.SYS.FIXT-003** Noise-free points shall lie on the transformed nominal surfaces within 1e-12 m.
- **REQ-ALN.DATUM.SYS.FIXT-004** The fixture format shall be versioned (`DatumAlignFixture` v1), documented in the fixture directory, and include the corpus digest.

## Acceptance criteria

- **AC-1** Given seed 1, when the generator runs twice on two platforms, then the outputs are byte-identical and the corpus digest matches.
- **AC-2** Given each noise-free case, then every point's distance to its transformed nominal surface is at most 1e-12 m.
- **AC-3** Given the fixture files, when parsed against the v1 schema, then all cases validate.

## Design

- **Registry command(s):** none; a test-data generator in the implementation repository.
- **Data structures:** `DatumAlignFixture { version: 1, case, nominal_datums: [NominalDatumFeature], measured: [{ label, points }], true_transform, expected_free_dof, noise: { sigma_m, seed }, corpus_digest }`.
- **Algorithm:** analytic surfaces sampled on deterministic grids with seeded jitter (KRN.NUM counter-based RNG); transform applied with GEO.FRAME types; noise along the surface normal.
- **Errors:** `invalid_seed`, `write_failed`.
- **Determinism:** D2 (seeded).
- **Performance budget:** whole set in under 5 s [unverified until measured].
- **Crate:** `fid-align-solve` test utilities (`tests/datum_fixtures/`); provisional.

## Test fixtures

This leaf produces them: `fixtures/aln/datum/sys/`, CC0.

## Build prompt

> In the `fid-align-solve` test utilities (`tests/datum_fixtures/`), write a seeded generator for datum-system alignment fixtures in a versioned JSON format `DatumAlignFixture` v1: cases `block_abc`, `plate_bore`, `shaft_face`, `block_abc_noisy`, each with nominal datum features, at least 200 measured points per feature moved by a known transform (rotation up to 5 degrees, translation up to 10 mm), expected free DoF, noise spec and a corpus digest. Use the kernel's counter-based RNG; output must be byte-identical across platforms. Noise-free points must lie within 1e-12 m of the transformed nominal surfaces. Document the format in the fixture directory. Tests: AC-1..AC-3. Constraints: CONSTITUTION §8 (no `unwrap`/`expect`/`panic`/`unsafe`), KNP-1 arithmetic.

## Open questions

- Fixtures are geometric only; which simulator a DMT row names does not change noise-free results, so no standards interpretation is embedded here.
- **Build notes (fid-align-solve test utilities, `tests/datum_fixtures/`).** The corpus is in `fixtures/aln/datum/sys/fixt/` (a subdirectory, because `ALN.DATUM.SYS.GATE`'s fixtures already sit in `fixtures/aln/datum/sys/`), documented in its `README.md`, with the independent reference `make_datum_fixtures.py` and its `truths.txt`. Choices made where the spec is silent: real numbers are written as IEEE-754 bit patterns (16 hex digits), so they are exact on every platform; the stored `true_transform` maps nominal to measured (`m = R p + t`), so the alignment `ALN.DATUM.SYS.BUILD` recovers (`T = F_nominal F_measured^-1`) is its inverse; the corpus seed 0 is refused (`invalid_seed`) because `noise.seed` 0 means no noise, and seeds above 2^53 - 1 are refused because a JSON integer cannot carry them exactly; the reader also refuses unknown keys, unsupported versions, a BOM, control bytes and unreferenced files.
- **Noise seed (proposal, no REQ change made).** REQ-001 says "from one seed" and REQ-002 gives each case a noise seed; `ALN.DATUM.SYS.BUILD` AC-4 names `block_abc_noisy` with seed 17. The build takes transforms and jitter from the corpus seed (1) and the noise from the stated per-case noise seed (17); `block_abc_noisy` reuses `block_abc`'s points and transform, so it differs from it by the noise alone (sigma 2 um, chosen here). Suggest REQ-001 say so explicitly.
- **`measured` holds simulated points (proposal).** The Design's field name `measured` is kept for v1, but every entry carries `"source":"simulated"`, every point file header says `simulated` and every case `"data":"synthetic"` (D-045). Suggest naming the field `simulated_measurement` in a future version.
- **Bore in `plate_bore`.** Datum B is an internal cylinder. `GDT.DRF.BUILD` currently refuses internal cylinders (`unsupported_datum_type_p1a`, its simulator `KRN.ENV.MIC.CYL` is unbuilt), so `ALN.DATUM.SYS.BUILD` AC-2 and AC-3 on this case wait on that simulator, not on these fixtures.
- **Performance budget** (whole set in under 5 s) stays `[unverified]`: the whole set is about 2,700 points and is not benchmarked here.

## Children

_Leaf: none._
