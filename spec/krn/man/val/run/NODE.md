---
id: KRN.MAN.VAL.RUN
title: Case-to-call mapping and pass criteria as data
level: 4
parent: KRN.MAN.VAL
kind: task
status: leaf
phase: P0
size: M
owners: []
claimed_by:
satisfies: [REQ-KRN.MAN.VAL-001, REQ-KRN.MAN.VAL-002]
covers: []
depends_on: [KRN.MAN.XART, KRN.MAN.KCI]
uses_artifacts: [UNC.RDL.FREEZE, UNC.RDL.FORMAT, KRN.MAN.WASM]
side_effect: R1
determinism: D0
cli: []
mcp: []
journal: []
built_in: [fid-val]
built_pr: 513
updated: 2026-12-16
---

# KRN.MAN.VAL.RUN: Case-to-call mapping and pass criteria as data

## Purpose

The core of the validation harness. For each case of the frozen PTB TraCIM and NIST reference sets it builds the kernel call for the matching least-squares or minimum-zone algorithm, runs it through the WASM reference artifact, compares the outputs with the reference results under the set's pass criteria (held as versioned data, never as code constants), and records per-case outcomes and the worst deviation per parameter.

## Scope

**In:** the mapping table (reference set, primitive, case type) to (algorithm ID, parameters) as versioned data; parameter comparison rules per primitive (sign and direction normalisation, axis-point comparison by distance between lines, radius, form value); pass criteria per reference set as data (`criteria/<set>-<version>.toml`, for example 1/10 of the TraCIM default MPE as the internal limit [unverified]); the run loop through the `KRN.MAN.XART` artifact runner; the `RunResults` table (per case: pass, fail with deviations, not run with reason).
**Out:** the report, its digest and card evidence (`KRN.MAN.VAL.RPT`); cross-check solvers (`KRN.MAN.VAL.CROSS`); the datasets (`UNC.RDL`); the algorithms (`KRN.LSQ`, `KRN.MZ`).

## Requirements

- **REQ-KRN.MAN.VAL.RUN-001** For every case in the frozen RDL release whose primitive maps to a registered least-squares or minimum-zone algorithm, the harness shall run that algorithm through the WASM reference artifact and record its outcome.
- **REQ-KRN.MAN.VAL.RUN-002** Pass criteria shall be read from versioned data files per reference set; CI shall fail if a criteria file is missing for a set in the release, and no criterion value shall appear as a source constant.
- **REQ-KRN.MAN.VAL.RUN-003** For each (algorithm, primitive) the harness shall record cases passed, failed and not run (with a typed reason such as `no_mapping` or `kernel_error{code}`), and the worst absolute deviation per parameter.
- **REQ-KRN.MAN.VAL.RUN-004** Comparison shall normalise parameter representations (direction sign, axis point along the axis) before measuring deviations, by the rules in the mapping data.
- **REQ-KRN.MAN.VAL.RUN-005** For the same release, artifact and criteria, the `RunResults` canonical encoding shall be byte-identical across runs and hosts.

## Acceptance criteria

- **AC-1** Given fixture `fixtures/man/val-toy-v1` (a toy RDL release of 12 synthetic cases for plane and circle, criteria files and a toy kernel artifact), when the harness runs, then `RunResults` equals the expected file, including one deliberately failing case with its deviation.
- **AC-2** Given the same fixture with a direction-flipped reference plane, then the case still passes (normalisation applied).
- **AC-3** (error path) Given a release with a set that has no criteria file, then the run fails with `MissingCriteria{set}`.
- **AC-4** Given two runs on Windows, Linux and macOS runners, then the `RunResults` encodings are byte-identical.
- **AC-5** Given fixture `fixtures/man/val-kernel-v1`, when the harness runs, then every call is one that is pinned for the kernel, its pinned answer is compared in every parameter, and a reference that is changed in any of them fails; when a rule is taken out of the mapping table, then the run stops.
- **AC-6** Given the release candidate `fixtures/rdl/gen/make/release` and the tables in `crates/fid-val/rdl`, when the harness runs, then every record is a case with the points and reference values of the record, a kernel that gives the reference as its answer passes all of them, and a reference that is off by twice its limit fails with that deviation. A point that is moved along its axis or in its plane does not deviate, nor does a direction that is turned round, except that of a cone.
- **AC-7** (error path) Given the same release with a record or a list of points that is missing or changed, or a release with data that the harness does not know, then the run stops with `ReleaseInvalid` and names the data set. A case of a family that the mapping table has only for another shape stops it with `MappingInvalid`. A file that has the cases in it and the name of a frozen release, or a digest that is not that of its cases, is refused.
- **AC-H1** Hypothesis: the kernel least-squares fits (`KRN.LSQ`; line, plane, circle, sphere, cylinder, cone) run through the WASM reference artifact achieve |d| + U_d ≤ the internal MPE table `rdl-mpe@1` (0.01 µm position and radius, 0.01 µrad orientation, 0.001 µm form [unverified]) for every output on 100% of the cases of the project null-space generator families `ls.line`, `ls.plane`, `ls.circle`, `ls.sphere`, `ls.cylinder` and `ls.cone` (`UNC.RDL.GEN.LSNULL`, generator version as recorded in each record's generator record) contained in the frozen RDL release named in the kernel manifest (`rdl-release-<semver>`, identified by its `rdl_suite_digest`), measured by the harness `RunResults` counts and worst deviation per parameter; falsified if any such case is `failed` or `not_run`.
- **AC-H2** Hypothesis: the same fits achieve |d| + U_d ≤ `rdl-mpe@1` on 100% of the NIST Algorithm Testing System least-squares cases imported by `UNC.RDL.EXT.NIST` and the PTB softgauge cases imported by `UNC.RDL.EXT.PTBSG`, at the source-file digests recorded in the frozen release (publisher dataset versions [unverified]; files not yet inspected), measured as in AC-H1; falsified if any mapped case fails.
- **AC-H3** Hypothesis: the least-squares fits keep the same pass rate (100%) under ill-conditioned sampling, on the generator families `ls.circle.partial`, `ls.cylinder.partial`, `ls.sphere.cap`, `ls.cylinder.aspect`, `ls.cone.angle` (`UNC.RDL.GEN.GEOM`) and `ls.circle.outlier` (`UNC.RDL.GEN.STRESS`) in the frozen release, with `rdl-mpe@1` limits unchanged [unverified that these limits are reachable for the smallest angular coverage], measured as in AC-H1 and reported per family; falsified if any case fails or the harness needs a looser criteria file for these families.
- **AC-H4** Hypothesis: the kernel minimum-zone fits (`KRN.MZ`; plane, circle, cylinder, sphere) achieve |d| + U_d ≤ 0.001 µm [unverified] on the zone width, and pass the position and orientation limits of `rdl-mpe@1`, on 100% of the `mz.plane`, `mz.circle`, `mz.cylinder` and `mz.sphere` cases (`UNC.RDL.GEN.MZEQ`) in the frozen release, measured by the harness worst form-value deviation; falsified if any case fails.
- **AC-H5** Hypothesis: the harness detects 100% of seeded faults and raises 0 false alarms: on a project-made copy of the frozen release's tier G cases in which one reference output per case in a seeded random half is shifted by 2 × its `rdl-mpe@1` limit, `RunResults` marks every shifted case `failed` and every unshifted case `passed`, measured by comparing the failed set with the seeded shift list; falsified if any shifted case passes or any unshifted case fails.

## Design

- **Registry command(s):** none; CI tool.
- **Data structures:** `Mapping { set, primitive, case_type, algorithm, params, seed, output, compare_rules, not_compared }`; `Criteria { set, version, per_parameter_limits }`; `RunResults` sorted by (algorithm, set, case ID).
- **Algorithm:** load release and records via the RDL record format (bounded readers), map, run through the `fid-xart` runner, normalise, compare, aggregate with fixed-order loops.
- **The call:** the one that the kernel artifact reads (`KRN.MAN.WASM`, Stdin): the algorithm, the points as `points@1` and the parameters (`KRN.MAN.ASM`), each as hexadecimal digits, and the seed of an algorithm that draws random numbers. The mapping table has the parameters as canonical JSON, which is sent as it is, and the seed. So a run of the harness and a direct call of the kernel are the same call. The harness writes the bytes itself and links no crate of a fit.
- **The answer:** the output has to repeat the algorithm, the seed and the digests of points and parameters, and its own digest has to be right. Otherwise the run stops with `RunnerError`, and no case is counted. An answer that the algorithm failed is a case that was not run, with the reason, as `kernel_error{algorithm_failed/too_few_points}`. Any other kernel error, such as `invalid_params` or `unknown_algorithm`, is a fault of the table or the artifact and stops the run. The table names for each compared value where it is in the output, such as `feature.p`.
- **Nothing is left out silently.** Every value of a reference needs a rule, or the mapping names it under `not_compared`. A value without either, a rule without a value, a mapping without rules and a case that is there twice stop the run before the first call. So does a key in the mapping table or the criteria that the harness does not know.
- **Cones:** the kernel answers with apex, direction and half angle, and reference data give a point on the axis and the radius there. The rule `cone_radius` takes the radius of the fitted cone at the reference point. It is negative on the other side of the apex. A rule `direction` has to say if the sense counts; for a cone it does.
- **Angle between two directions:** the arc tangent of the length of their cross product and their dot product. The smallest value above zero of an arc cosine is 1.5e-8 rad, which is more than the limit of 1e-8 rad, and the rounding of the dot product moves it by several such steps: a direction compared with itself could fail, and a real deviation could read as zero.
- **Reading a release:** the release file of `UNC.RDL.FREEZE.SET` with `records/` and `inputs/` next to it. Each record and each list of points has to have the digest that names it. A record of the generator becomes a case: its family is the reference set, with the version of the family, and its aim gives shape and kind of fit. `dir_x`, `dir_y` and `dir_z` become one direction, with the root of the sum of squares of their uncertainties. Records of another tier or source have no reference set yet and stop the run, so that no part of a release is left out silently. The bits of a value have to be those of its decimal, rounded. For tests of the harness there is a second format that has the cases in it, `val-release/v1`. It cannot have the name of a frozen release.
- **Tables for the generated families:** `crates/fid-val/rdl` has the mapping table and one file of criteria for each of the 17 least-squares families, written by `make_tables.py`. The script reads the limits `rdl-mpe@1` from the page of `UNC.RDL.AST`. The values that say how far the reference is from the shape a case was made around (`*_shift`, `*_shift_angle`) are no results of a fit and are named as not compared.
- **Errors:** `MissingCriteria{set}`, `MappingInvalid`, `ReleaseInvalid`, `RunnerError`.
- **Determinism:** D0 (the artifact is D0; aggregation order fixed).
- **Performance budget:** full P0 reference release < 10 minutes on CI [unverified until measured].
- **Crate:** `fid-val` (CI tool; outside the kernel graph; may do file I/O).

## Test fixtures

`fixtures/man/val-toy-v1`: synthetic toy release, criteria and expected results, CC-BY-4.0. The toy program reads and answers calls as the kernel does.

`fixtures/man/val-kernel-v1`: seven cases whose calls are, to the byte, calls of `fixtures/man/asm/golden-v1.txt`, where the kernel's answers are pinned. Line, plane, circle, sphere, cylinder and cone are compared, and two points for a plane are refused. The references are the shapes the points were made for and not least-squares results, so the limits are wide and passing says nothing about accuracy.

`fixtures/rdl/gen/make/release` (`UNC.RDL.GEN.MAKE`): a release candidate with 11 cases from seven families.

Real TraCIM and NIST data are read from the RDL release at CI time and never committed (terms [unverified]).

## Build prompt

> Create the CI tool crate `fid-val` (outside the kernel graph; file I/O allowed; no `unsafe`) with module `run`: load the frozen RDL release and its records (RDL record format, bounded readers), map each case by versioned mapping data to (algorithm ID, parameters), run it through the `fid-xart` artifact runner on the WASM reference artifact, normalise representations (direction sign, axis point) and compare with reference results under per-set criteria files `criteria/<set>-<version>.toml` (no criteria in source; missing file -> `MissingCriteria{set}`). Record per (algorithm, primitive) passed, failed and not-run counts with reasons and the worst deviation per parameter, as canonical JSON `RunResults` sorted by (algorithm, set, case ID). Tests: `fixtures/man/val-toy-v1` expected results incl. one failing case, flipped-direction normalisation, missing-criteria error, byte-identical results on Windows/Linux/macOS. Deny `unwrap`/`expect`/`panic`; no HashMap/HashSet in result ordering. Acceptance: AC-1..AC-7 of spec node KRN.MAN.VAL.RUN.

## Open questions

- The internal limit of 1/10 of the TraCIM default MPE is [unverified] until PTB's published test conditions are read; it lives only in the criteria data files.
- Maintainer waiver 2026-12-15 (AGENTS rule 1): the sentence on angles in Design came in the PR that corrected the code.
- Maintainer waiver 2026-12-16 (AGENTS rule 1), by the maintainer's agent under the standing delegation of such decisions: the points on call, answer and cones in Design came in the PR with the code. So did AC-6, AC-7 and the points on releases and tables.
- The hypotheses AC-H1 to AC-H5 are not measured yet: that needs a frozen release of the reference data (`UNC.RDL.FREEZE`) and the WASM module. A trial on 2026-12-16 had neither: a candidate with seed 1 and ten cases at each of the 64 grid points of the 17 families, 640 in all, each confirmed by the Python oracles (`UNC.RDL.GEN.MAKE`), and the kernel as a native program on Windows. 600 passed and none failed. 40 were not run: the arcs and caps of 5 and 10 degrees, which the circle and the sphere refuse with `insufficient_coverage`: the default parameters ask for 20 degrees (`min_coverage`). With these parameters AC-H3 would be falsified as it is worded, and other parameters would be a change of the hypothesis. To run it again: `fid-rdl-make draft --seed 1 --cases 10`, `tools/rdl/cross_check.py`, `fid-rdl-make candidate` and `fid-val run` with the tables in `crates/fid-val/rdl`. Largest deviations at the generators' default size of 0.1 m:

  | Shape | Position | Radius | Direction or angle |
  |---|---|---|---|
  | line, plane | 1.4e-17 m | | 1.8e-16 rad |
  | circle | 1.9e-11 m | 1.8e-11 m | 1.7e-10 rad |
  | sphere | 5.3e-11 m | 3.9e-12 m | |
  | cylinder | 1.1e-9 m, arc of 5 degrees | 1.1e-9 m, the same case | 7.8e-10 rad, the same case |
  | cone | 5.7e-14 m | 1.5e-15 m | 1.4e-13 rad |

  The limits are 1e-8 m and 1e-8 rad, so the worst case uses 11 % of them. The oracles are the project's own and follow the same spec pages as the generator, so this is a check of the kernel and no certification.

## Children

_Leaf: none._
