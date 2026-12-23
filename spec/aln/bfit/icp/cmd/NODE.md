---
id: ALN.BFIT.ICP.CMD
title: Surface best-fit command and alignment wrapping
level: 4
parent: ALN.BFIT.ICP
kind: feature
status: leaf
phase: P1a
size: S
owners: []
claimed_by:
satisfies: [REQ-ALN.BFIT.ICP-001, REQ-ALN.BFIT.ICP-002, REQ-ALN.BFIT.ICP-007]
covers: [GOM.ALN.02, PW.ALN.02]
depends_on: [ALN.BFIT.ICP.LOOP, ALN.BFIT.LOCAL, ALN.BFIT.CONSTR, ALN.MODEL.ELEM, ALN.QA.REPORT, ALN.QA.HIST]
side_effect: W2
determinism: D0
cli: [fid align run-bestfit]
mcp: [align_run_bestfit]
journal: [align.run_bestfit@1]
updated: 2026-11-17
---

# ALN.BFIT.ICP.CMD: Surface best-fit command and alignment wrapping

## Purpose

The registry command `align.run_bestfit@1` for global and local surface best-fit (GOM and PolyWorks data-to-reference best-fit): resolves measured data, reference and scope, calls `ALN.BFIT.ICP.LOOP`, and wraps the result as an `Alignment` element with every parameter needed for recompute and replay.

## Scope

**In:** parameter validation and unit conversion; element and frame resolution; scope resolution via `ALN.BFIT.LOCAL`; constraint validation via `ALN.BFIT.CONSTR`; solver registration for recompute; alignment creation; dry-run.
**Out:** the iteration (`ALN.BFIT.ICP.LOOP`); feature best-fit (`ALN.BFIT.FEAT.CMD`); residual and diagnostics reads (`ALN.QA`).

## Requirements

- **REQ-ALN.BFIT.ICP.CMD-001** When `align.run_bestfit` commits, the system shall create one alignment whose parameters record scope with its selector and set digests, metric, locks and lock frame, weights digest, outlier policy with its algorithm ID and excluded-set digest, stop criteria and stop reason, and the metric's algorithm ID, and journal one event.
- **REQ-ALN.BFIT.ICP.CMD-002** The `metric` parameter shall be `point_to_plane` (the default, [D-092](../../../../../decisions/D-092-point-to-point-best-fit-accuracy.md)) or `point_to_point`; any other value shall fail with `invalid_metric`.
- **REQ-ALN.BFIT.ICP.CMD-003** If the measured or reference element is missing or of an unsupported kind, then the command shall fail with `element_not_found` or `unsupported_reference`; solver errors shall pass through; in every error case nothing is created or journaled.
- **REQ-ALN.BFIT.ICP.CMD-004** When the solver returns `not_converged`, the command shall create the alignment with that status and reason.
- **REQ-ALN.BFIT.ICP.CMD-005** With `--dry-run`, the command shall run as R1, return the would-be transform, status and residual summary, and journal nothing.
- **REQ-ALN.BFIT.ICP.CMD-006** The command shall register the solver with `ALN.MODEL.ELEM` so that a change to measured data, reference, selection, parameter or parent recomputes the alignment, and the manifest entry shall declare the stop-criteria names, units and defaults.
- **REQ-ALN.BFIT.ICP.CMD-007** When a fit ends, the command shall state in `doubts` and in the event whether the scan lies on its reference as a scan of the part would, whether a group of points is far off, and how well the points hold the part, by the codes and limits of [D-131](../../../../../decisions/D-131-settled-is-not-right.md).
- **REQ-ALN.BFIT.ICP.CMD-009** When a fit to a whole mesh has settled, the command shall try other places of the part, fit the best of them, and, where one fits clearly better, go on from there and name the place left in `replaced`; when somebody chose the start, with a lock, or with `stay`, it shall stay and state `better_place` with both readings and where the two places differ. `stay` false shall go in any case, and the result shall state in `start` whether somebody chose it. Where others fit as well it shall state their number: as `symmetric_part` when the whole reference looks the same in all of them, else as `fits_another_way`.
- **REQ-ALN.BFIT.ICP.CMD-008** Where faces of the reference are chosen and no points are, the command shall fit the points that lie nearer to a chosen face than to every other face of the reference, look them up again after each fit until they are the same as in an earlier round, and state the rounds and whether a chosen face has no points (`faces_not_scanned`); if they still change after 12 rounds, the status shall be `not_converged`. Events of versions before 1.2.0, which took all points, are replayed as they were.
- **REQ-ALN.BFIT.ICP.CMD-010** The command shall give each doubt the level `warning` (the part probably lies wrong, or nobody can tell, and there is something to do) or `note` (true, and by itself no reason to act), and put the warnings first.
- **REQ-ALN.BFIT.ICP.CMD-011** When the points, without the locks, settle clearly better beside the place where a lock holds them, the command shall state `lock_holds_beside` with how far; when no point shows whether the locked value is right, it shall state `held_by_lock`, or `lock_not_shown` where the reference has something that would show it and was not scanned.
- **REQ-ALN.BFIT.ICP.CMD-013** The command shall state how much of a whole mesh was scanned when it is less than 90 % (`part_not_scanned`), whether the sizes differ as two units do (`other_unit`, also in place of what a refusal says), and with a CAD body the points without an answer (`n_without_answer`).
- **REQ-ALN.BFIT.ICP.CMD-012** When other places were not tried, because the reference is a CAD body or faces or points were chosen, the command shall state `other_places_not_tried`, unless a search or a fit before it has tried them for the same scan and reference.

## Acceptance criteria

- **AC-1** Given project fixture `fixtures/aln/bfit/icp/bracket.fidproj` (mesh reference and a cloud offset by a known transform), when `fid align run-bestfit --measured cloud --reference mesh --scope global --metric point_to_plane --json` runs, then one alignment is created whose transform matches the known one within 1e-9 m and 1e-9 rad, and one journal event is written.
- **AC-2** Given `--scope local` with a measured selection and a reference patch selection, then the recorded selector and set digests equal those returned by `ALN.BFIT.LOCAL`.
- **AC-3** (error path) Given `--metric point_to_line`, then the command fails with `invalid_metric` and journals nothing.
- **AC-4** Given `--dry-run`, then no element and no journal event are created.
- **AC-5** (replay) Exact replay of the AC-1 journal gives `IDENTICAL`.
- **AC-6** Given an agent principal over MCP, then the alignment is created on the agent branch and `custody` names the agent.
- **AC-7** Given a scan half a turn off, then the fit ends in the right place with `moved_to_better_place` and the first place in `replaced`; with `stay` it stays there with `better_place`. Given a part whose groove is on the wrong side and a start that somebody chose, then the fit stays, its largest distance shows the fault, and `better_place` names the groove; from an open start it goes, and the stamp has `moved_to_better_place`. Given the nine cases of the review of 2026-12-23, then each ends in the right place or has a doubt.
- **AC-8** Given a whole scan and only the faces that look up, to one end and to one side as the reference, 0.3 to 3 mm off, then the fit ends within 2 µm of the true place, on a mesh and on a CAD body.
- **AC-9** Given a part and a lock on x, y or z that holds a value wrong by 0.7 % of its size, then the first doubt is the warning `lock_holds_beside`, and with the right value there is none, also where the part has a dent. Given a block that looks the same after half a turn, then that is the note `symmetric_part`; given a scan of one corner of it, which fits on other corners, or of a sheet without the place of its hole, the warning `fits_another_way`. Given a fit that stays in a worse place, then a fit to chosen faces with it as its parent still has `better_place`.

## Design

- **Registry command:** `align.run_bestfit@1` (W2; dry-run R1). Params: `measured: ElementId`, `reference: ElementId` (mesh or CAD body), `scope: global | local { measured: [Selector], reference: [Selector] }`, `metric`, `dof_locks`, `lock_frame?`, `weights?: WeightSpec`, `outlier_rule?: OutlierPolicy`, `stop_criteria?`, `max_corr_distance?: Length`, `parent?`. Result: `{ alignment, status, stop_reason, rms, max_abs, n_used, n_excluded }`.
- **Data structures:** none new.
- **Algorithm:** validate; convert units once (journaled); resolve scope; validate constraints; take parent composed pose as start; call `bestfit`; wrap through `ALN.MODEL.ELEM`.
- **Errors:** `invalid_metric`, `element_not_found`, `unsupported_reference`, scope, constraint and solver errors passed through.
- **Determinism:** D0.
- **Performance budget:** command overhead under 20 ms beyond the solve for 1 M points [unverified until measured].
- **Crate:** `fid-align` (command layer; provisional name).

## Test fixtures

`bracket.fidproj` built from an `ALN.BFIT.BENCH` case (seeded, CC0).

## Build prompt

> In crate `fid-align` (command layer), register `align.run_bestfit@1` (W2, dry-run R1; CLI `fid align run-bestfit`; MCP `align_run_bestfit`; journal `align.run_bestfit@1`). Params: measured, reference (mesh or CAD body), scope (`global` or `local` with selectors), metric (`point_to_point|point_to_plane`, else `invalid_metric`), dof_locks, lock_frame, weights, outlier_rule, stop_criteria, max_corr_distance, parent. Convert authored lengths once to metres (journaled). Resolve scope with `resolve_scope` (ALN.BFIT.LOCAL), constraints with `validate` (ALN.BFIT.CONSTR), call `bestfit` (ALN.BFIT.ICP.LOOP) from the parent's composed pose, and wrap with the alignment element API (ALN.MODEL.ELEM), registering the solver for recompute. Record scope digests, metric, locks, weights digest, outlier policy and excluded digest, stop criteria and reason, algorithm ID. Create the alignment on `not_converged`. On error create and journal nothing. Declare stop criteria in the manifest. Tests: AC-1..AC-6. Constraints: CONSTITUTION §3 naming, §4 units, §8 (no `unwrap`/`expect`/`panic`/`unsafe`).

## Open questions

- **Known limits, for users** ([D-131](../../../../../decisions/D-131-settled-is-not-right.md)): (1) Other places are tried on a whole mesh only. With a CAD body or chosen faces as the reference a part can lie turned round, with a shallow groove on the wrong side for example, and the answer says only that nobody looked. (2) A scan of a piece that starts far from its place can fit perfectly in a wrong one. Name picked points, or run `fid align run-prealign`, and look at the colours of the comparison.
- **2026-12-23, a fault that a search hides:** a search takes the place that fits best, and on a part with a real fault that breaks a near symmetry that can be the turned one. The fit after it then finds nothing better and has no doubt; the other poses are in the statement only. The same for a start that happens to lie turned. What would help: name another place that differs at a few points only, and where ("the two places differ at x 43 to 48"), also when it fits worse.
- **2026-12-23, something that is missing on the part:** the doubts look from the scan to the reference. A rib that the part does not have shows only as `part_not_scanned`, "not scanned, or missing on the part", and when it is less than a tenth of the surface not at all. A comparison from the reference to the scan would name it.
- **2026-12-23, a scan that covers more than an open mesh:** the points of what the mesh does not have lie nearest to its border or to the back of its faces, and pull on the fit. Measured on a made-up scan of a whole block with a step against an open mesh of five of its faces: 21 mm off, and 13 µm with a largest distance of 0.5 mm, both `poor_fit`. For chosen faces of a whole part REQ-008 cures it: 0.5 µm where it was 20 mm, and 15 µm with that distance without a doubt. An open mesh has nothing that says which points belong to no face of it. Until that is solved, name the points with `--measured-selection`.
- **2026-12-23, `can_slide` where good points hold the shift:** for a shift the scan is judged as a whole, so a sheet that a few good points at its rim hold has the warning although it lies right to some 0.002 mm. For a turn with a shift the points that hold it are asked too. Next: the same for a shift, and then the two tests of plates in `crates/fid-align/tests/doubts.rs` expect a note. Condition: a few outliers (dirt, a burr, an edge of clutter) that only seem to hold the shift must not turn the warning into a note, and no wrong fit may lose its warning.

## Children

_Leaf: none._
