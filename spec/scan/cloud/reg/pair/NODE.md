---
id: SCAN.CLOUD.REG.PAIR
title: Pairwise scan registration command
level: 4
parent: SCAN.CLOUD.REG
kind: feature
status: leaf
phase: P1b
size: M
owners: []
claimed_by:
built_in: [fid-scan-cloud, fid-scan-cmd]
satisfies: [REQ-SCAN.CLOUD.REG-001, REQ-SCAN.CLOUD.REG-002, REQ-SCAN.CLOUD.REG-003, REQ-SCAN.CLOUD.REG-005, REQ-SCAN.CLOUD.REG-007, REQ-SCAN.CLOUD.REG-008]
covers: [PW.PCL.05]
depends_on: [SCAN.CLOUD.REG.CTGT, SCAN.CLOUD.REG.RREP, ALN.BFIT.ICP.LOOP, ALN.BFIT.STOP, ALN.MODEL.ELEM, GEO.FRAME.XFORM]
side_effect: W2
determinism: D0
cli: [fid cloud register-pair]
mcp: [cloud_register_pair]
journal: [cloud.register_pair@1]
updated: 2026-11-17
---

# SCAN.CLOUD.REG.PAIR: Pairwise scan registration command

## Purpose

Registers one moving scan to one fixed scan by calling ALN's best-fit loop with the fixed scan as an oriented-cloud reference, then writes the registered version and a one-pair report. It defines no solver of its own: the iteration, metrics, locks and stopping rules are ALN's.

## Scope

**In:**
- `cloud.register_pair@1`: moving cloud, fixed cloud, initial pose (explicit rigid transform, an alignment element from `ALN.PRE`, or identity), metric, maximum correspondence distance, sample cap, overlap distance, stop criteria
- Call of `bestfit` with `OrientedCloudTarget` as reference
- Overlap fraction after registration, residual statistics and the report

**Out** (and which node owns it instead):
- The solver (owned by `ALN.BFIT.ICP.LOOP`); coarse initial pose (owned by `ALN.PRE`)
- N-scan simultaneous adjustment (owned by `SCAN.CLOUD.REG.GLOBAL`)
- Report type and version writer (owned by `SCAN.CLOUD.REG.RREP`)

## Requirements

- **REQ-SCAN.CLOUD.REG.PAIR-001** When `cloud.register_pair@1` runs, the system shall call ALN's `bestfit` with the stride-sampled moving points, an `OrientedCloudTarget` of the fixed scan, the stated metric, stop criteria and maximum correspondence distance, starting from the stated initial pose; if that distance is above the overlap distance, it shall call `bestfit` once more from the pose found, with the overlap distance as the limit, and report the second run.
- **REQ-SCAN.CLOUD.REG.PAIR-002** The result shall record the solver's algorithm ID, status and stop reason, and the report shall hold the pair's overlap fraction at overlap distance d and the RMS and maximum absolute point-to-plane residual in metres at the final pose.
- **REQ-SCAN.CLOUD.REG.PAIR-003** When the solver returns status `converged`, the command shall write registered versions of both scans through `write_registered`: the moving scan at its pose and the fixed scan with identical coordinates, so that both carry the marker of one group.
- **REQ-SCAN.CLOUD.REG.PAIR-004** If the solver returns `not_converged`, then the command shall create no element unless the parameter `accept_not_converged` is true, and shall return the report in either case.
- **REQ-SCAN.CLOUD.REG.PAIR-005** If the two scans are in different frames and no initial pose maps between them, then the command shall fail with `geo.frame.mismatch` and create no element.
- **REQ-SCAN.CLOUD.REG.PAIR-006** On fixture `two_scans_relief` with noise σ = 10 µm and a start within 2 mm and 2°, the recovered relative pose shall lie within 5 µm and 2e-5 rad of the true pose [unverified].
- **REQ-SCAN.CLOUD.REG.PAIR-007** The command shall be determinism class D0, inheriting ALN's D0 declaration.
- **REQ-SCAN.CLOUD.REG.PAIR-008** The result shall state the predicted standard deviation in metres of the point of the moving scan that the pose places worst, and shall warn `weak_pose` when it exceeds the RMS residual or cannot be computed. The warnings, the condition number and this uncertainty shall be kept with both registered versions, and merging and meshing registered scans shall repeat the warnings.

- **REQ-SCAN.CLOUD.REG.PAIR-009** A point of the moving scan whose nearest point of the fixed scan lies on the border of that scan, or lies more than 1.2 times [unverified: a choice of this program] the distance between points there beside it along the face, shall take no part in the pose or in the residuals, and the report shall count such points as `rejected`.

## Acceptance criteria

- **AC-1** Given fixture `two_scans_relief` (two scans of one part whose surface fixes all six motions, seed 71, σ = 10 µm), when `fid cloud register-pair --moving <s1> --fixed <s0> --metric point_to_plane --json` runs, then the pose error meets REQ-006, registered versions of both scans are created with the marker of one group, and the inputs are unchanged. Given `fixtures/scan/reg/three_scans_known` without noise and with `--max-corr-distance 3mm --overlap-distance 1mm`, the pose comes back within 1e-9 m and rad.
- **AC-2** Given the same run, the report lists overlap in [0.3, 0.4] (fixture design value 0.35), RMS within 2σ of the noise level, and the ALN algorithm ID `align.bestfit.point_to_plane@1.0.0`.
- **AC-3** Given `--max-iterations 1` from a 5° start, then status is `not_converged`, no element is created, and the report is returned.
- **AC-4** (error path) Given scans in two unrelated frames and no initial pose, the command fails with `geo.frame.mismatch` and journals nothing.
- **AC-5** (replay) Given the journal of AC-1, replay in exact mode gives `IDENTICAL`.
- **AC-6** Given `three_scans_known`, the result warns `weak_pose`, also with the default distances; merging the two versions and meshing them repeats the warning. Given `two_scans_relief`, there is no warning.

## Design

- **Registry command:** `cloud.register_pair@1`, W2, D0. Params: `moving`, `fixed` (cloud handles), `initial` (`identity` | `transform` 4×4 | `alignment` handle), `metric` (`point_to_plane` default | `point_to_point`), `max_corr_distance` (m), `max_samples` (default 200 000), `overlap_distance` (m, default 3 × median point spacing of the fixed scan, recorded), `stop` (`StopCriteria` from ALN.BFIT.STOP), `dof_locks?`, `accept_not_converged` (default false). Result: report digest, new version handle or none.
- **Algorithm:** resolve the initial pose (alignment transform read through ALN.MODEL.ELEM); build `OrientedCloudTarget(fixed)`; sample moving points by `stride_sample`; `bestfit(sample, &target, params, start)`; compute overlap and residual statistics on the sample at the final pose; build the report; `write_registered`.
- **Errors:** `geo.frame.mismatch`, `scan.cloud.no_normals`, ALN errors passed through (`insufficient_correspondences`, `nan_in_iteration`).
- **Determinism:** D0.
- **Performance budget:** two 10⁷-point scans, 200 000 samples, under 10 s [unverified].
- **Crate:** `fid-scan-cloud`.

## Test fixtures

`fixtures/scan/reg/three_scans_known` (shared), CC0; `two_scans_relief`, generated from its closed-form surface and seed by the test, with the attainable pose uncertainty computed by `fixtures/scan/reg/two_scans_relief.py`.

## Build prompt

> In the Rust crate `fid-scan-cloud`, register `cloud.register_pair@1` (W2, D0; CLI `fid cloud register-pair --moving <h> --fixed <h> [--initial identity|<4x4>|--alignment <h>] [--metric point_to_plane|point_to_point] [--max-corr-distance M] [--max-samples N] [--overlap-distance M] [--max-iterations N] [--accept-not-converged] [--json]`, MCP `cloud_register_pair`). Resolve the start pose; build `OrientedCloudTarget` of the fixed scan (module `reg::target`); stride-sample the moving scan; call `fid_align_solve::bestfit(measured, reference, params, start, cancel)` from ALN.BFIT.ICP.LOOP; compute overlap (`overlap_fraction`) and point-to-plane RMS and max residual at the final pose; build `RegistrationReport` (module `reg::report`) recording ALN's algorithm ID, status and stop reason; when converged (or `accept_not_converged`), call `write_registered` for both scans. Frame mismatch without an initial pose fails `geo.frame.mismatch` and creates nothing.
>
> Constraints: CONSTITUTION §3 (generated CLI/MCP, `--json`), §8 (no panic/unwrap/unsafe), KNP-1; inputs never modified. Tests: AC-1..AC-5.

## Open questions

- If ALN later offers a general data-to-data alignment command, this command may become a thin wrapper over it (parent question).
- As built: ALN could only align to a mesh or CAD faces. `Reference::Oriented` with the trait `OrientedReference` was added to `fid-align-solve` for the cloud target.
- As built: the start pose is `rotation` (nine numbers by row) with `translation` in metres, or `alignment`; the stop criteria offered are `max_iterations`, `translation_tol` and `rotation_tol`. The default correspondence limit is 5 mm, as in global registration, but at least the overlap distance. A run that looks further than the overlap distance only finds the start of the reported run; it need not converge. Both scans need normals, for the overlap in both directions.
- As built: tests `crates/fid-scan-cmd/tests/pair.rs`. On `two_scans_relief` with the default settings the worst of twenty noise seeds was 1.6 µm at the point farthest off and 1.6e-5 rad, so the 2e-5 rad of REQ-006 is about twice the usual error, not a wide margin; the design allows standard deviations of 0.2 µm and 3e-6, 6e-6 and 7e-6 rad about x, y and z.
- As built: a weak pose is also said in words (`weakness`) with the direction and the place where the moving scan is held worst; the words go with both versions and into every later `registration_warnings`. A motion that the first, wider run found hardly fixed stays among the warnings; what that run says of its iterations is apart in `first_run_warnings`. A comparison point on such data is `NOT_DECIDABLE` (SCAN.CMP.CPT).
- As built: on `three_scans_known`, whose surface is shallow and quadratic, a shift is made up for by a tilt: with 10 µm noise the standard deviation of the in-plane position is above 0.3 m. ALN does not warn (condition number 1.3e6, unverified default threshold 1e8), so the command reports `condition_number` and warns `weak_pose` by a measure of its own (the limit of one RMS residual is [unverified]). With the default distances the pose on this fixture is 22 mm off, although it converges: its points are 4 mm apart, so the overlap distance is 12 mm.
- As built: `pose_uncertainty_at_least`, the leverage times the RMS residual, is a lower bound and no uncertainty: in good registrations the largest error of a point was 3 to 9 times as large, because the residuals of neighbouring points are not independent. When `max_samples` leaves points out and those used that face one direction count for fewer than 100, the result warns `few_points_hold` and names the direction; the number 100 is [unverified].
- As built: a point of the moving scan just outside the fixed one found the border of it as its counterpart and pulled on the pose. Such pairs are left out now (`Covered` in `reg/pair.rs`, `reg/border.rs`): a point lies on the border when the mean of its 13 nearest neighbours is more than 0.9 of the local point distance away from it; on a sharp edge between two scanned faces it is 0.6. The overlap run is also made straight from the start, and the pose that fits all points better is kept, because the coarse run can lead away from a good start. Two scans of 60 mm by 30 mm with 0.3 mm between points that share 20 to 80 % of their area, with 5 to 50 um of noise, from the truth and from 1 mm and a degree beside it, four seeds each: the point farthest off was at most 2.8 times the stated `pose_uncertainty_at_least` from its place on flat and curved parts (3 before) and at most 5.5 times on plates of 1 mm (15 before), there with `weak_pose` at 20 % overlap. To end with the set of points frozen was tried and changed nothing.
- As built: the command returns the moving version first and the fixed one second. The performance budget was not measured.

## Children

_Leaf: none._
