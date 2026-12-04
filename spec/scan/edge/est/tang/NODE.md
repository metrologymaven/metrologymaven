---
id: SCAN.EDGE.EST.TANG
title: Tangency-break edge method
level: 4
parent: SCAN.EDGE.EST
kind: task
status: leaf
phase: P1b
size: M
owners: []
claimed_by:
satisfies: [REQ-SCAN.EDGE.EST-001, REQ-SCAN.EDGE.EST-002, REQ-SCAN.EDGE.EST-003, REQ-SCAN.EDGE.EST-004]
covers: [GOM.SRF.06, PW.CMP.04]
depends_on: [SCAN.EDGE.MESHBND, SCAN.EDGE.NOMEDGE, SCAN.EDGE.EST.EFIX, GEO.INDEX.KDTREE, GEO.INDEX.BVH, KRN.NUM]
side_effect: R1
determinism: D0
cli: []
mcp: []
journal: []
updated: 2026-11-17
---

# SCAN.EDGE.EST.TANG: Tangency-break edge method

## Purpose

D-028 option A as a named `EdgeMethod`: the actual edge at a station is where the measured surface normal, walking outward across the edge in the station plane, first departs from the nominal surface normal by more than a threshold angle. It suits one-sided sheet scans, where no edge face is captured.

## Scope

**In:**
- Method ID `tangency_break` registered in the `extract_edge` method registry
- Clouds (with valid normals) and meshes (face normals) as actual
- Parameters: threshold angle θ, slab half-width w, persistence count k

**Out** (and which node owns it instead):
- The `EdgeMethod` interface and dispatcher (owned by `SCAN.EDGE.MESHBND`)
- Projected silhouette (owned by `SCAN.EDGE.EST.SILH`); default choice (owned by `SCAN.EDGE.EST.DEFS`)

## Requirements

- **REQ-SCAN.EDGE.EST.TANG-001** For each station (p, t, n, b) the method shall collect the actual samples within distance s of p and within the slab |t·(x − p)| ≤ w (default half the station spacing), order them by u = b·(x − p) ascending (ties by lowest index), and use each sample's measured unit normal (cloud normal or mesh face normal).
- **REQ-SCAN.EDGE.EST.TANG-002** The edge point shall be at the first sample i in that order that starts a run of k consecutive samples (default 3) whose angle to n exceeds θ (default 30° [unverified]), placed by linear interpolation in u between sample i − 1 and i on the angle crossing θ, and projected onto the station plane.
- **REQ-SCAN.EDGE.EST.TANG-003** If no such run exists, or fewer than k + 1 samples lie in the slab, then the hit shall be `NO_MATCH`.
- **REQ-SCAN.EDGE.EST.TANG-004** Clouds without valid normals for the slab samples shall have those samples skipped; if a cloud has no normals at all, the method shall fail with `scan.edge.normals_required`.
- **REQ-SCAN.EDGE.EST.TANG-005** Every hit shall record method ID `tangency_break`, version `1.0.0`, θ, w and k, and the method shall be determinism class D0.
- **REQ-SCAN.EDGE.EST.TANG-006** On the EFIX round and chamfer one-sided fixtures with σ = 10 µm, the trim component of the hit shall match the analytic tangency truth within 20 µm [unverified].

## Acceptance criteria

- **AC-1** Given `fixtures/scan/edge/est_round1_onesided` (σ = 0), θ = 30°, k = 3, every station hit lies within 1e-6 m of the EFIX tangency truth.
- **AC-2** Given the σ = 10 µm variant, REQ-006 holds at every station.
- **AC-3** Given a station inside a gap with no data, the hit is `NO_MATCH`.
- **AC-4** (error path) Given a cloud without a normal channel, the method fails with `scan.edge.normals_required`.
- **AC-5** Given 1 and 16 threads, hits are identical.

## Design

- **API** (`fid-scan-edge::est::tang`): `struct TangencyBreak; impl EdgeMethod for TangencyBreak { const ID = "tangency_break"; .. }`; params `{ theta_rad, slab_half_width_m?, persistence: u32 }`.
- **Algorithm:** cloud: k-d tree radius query (GEO.INDEX.KDTREE); mesh: BVH sphere query (GEO.INDEX.BVH) for triangles, sample = triangle centroid clipped to the slab with its face normal; angles by clamped dot and `fid-num` `acos`; no FMA.
- **Errors:** `scan.edge.normals_required`, `scan.edge.bad_parameter`.
- **Determinism:** D0.
- **Crate:** `fid-scan-edge` (kernel tier, KNP-1).

## Test fixtures

EFIX set `est_*_onesided` and `est_*_wrapped` (CC0).

## Build prompt

> In the Rust crate `fid-scan-edge`, module `est::tang`, implement `EdgeMethod` `tangency_break` and add it to the sorted method registry used by `extract_edge`. Per station (p, t, n, b): gather samples within search s of p and |t·(x − p)| ≤ w (cloud points with valid normals via the `fid-geo-index` k-d tree; mesh triangle centroids with face normals via `PrimitiveBvh`), sort by u = b·(x − p) then index, find the first run of k samples with angle(normal, n) > θ, interpolate in u between the previous sample and the run start at angle θ, project to the station plane and return it as `VALID`; otherwise `NO_MATCH`. Record method ID, version 1.0.0, θ, w and k. A cloud with no normals fails `scan.edge.normals_required`. Defaults θ = 30°, w = spacing/2, k = 3.
>
> Constraints: KNP-1 (no FMA, `fid-num` acos, total-order ties, no std HashMap/HashSet), §8. Tests: AC-1..AC-5 on the EFIX fixtures.

## Open questions

- D-028 asks for confirmation with at least two sheet-metal users; the default θ = 30° is a placeholder until then [unverified].
- **Partial build (2026-11-28, `fid-scan-edge` module `est::tang`, PR #700; `built_in` not set).** AC-1, AC-3, AC-4 and AC-5 are met and tested. AC-2 / REQ-006 is met on clouds and **not met on meshes**: see the open item below. Choices made where the text left room, for review:
  - **Open: REQ-006 / AC-2 on noisy meshes.** The noisy one-sided round and chamfer meshes (σ = 10 µm) miss the 20 µm trim tolerance at all 8 fixture stations, by 64 µm to 1.45 mm (tested as observed, no hit refused). EFIX moves the vertices along their normals, so the face normals of the 50 µm cells carry the noise as tilts, and runs of k noisy top-face triangles above 30° then break the edge early. Meeting REQ-006 on meshes needs a method change that the spec does not state yet, for example normals averaged over a stated neighbourhood, a larger k, or a minimum run length in u. Until then the leaf stays partial.
  - **Design deviation: mesh samples.** The Design names "triangle centroid clipped to the slab". The build instead samples the midpoint of each triangle's cut with the station plane, which is the same exact cut `SCAN.EDGE.EST.SILH` uses, with the triangle's face normal. A triangle lying in the plane gives its centroid. A triangle that misses the plane, or only touches it at a corner, gives no sample. Centroids lie a third of a profile interval off the station plane's profile, so by construction they cannot meet AC-1's 1e-6 m on the EFIX mesh. The cut midpoints meet it, and that is tested. The slab still filters mesh samples, but since they lie on the plane it only bounds the rounding of the cut. A triangle whose cross product rounds to zero has no normal; it is skipped and counted (`no_normal`). A mesh in which no triangle has a face normal fails with `scan.edge.normals_required`. Non-manifold meshes are refused, as in SILH. Meshes with misoriented adjacent pairs are also refused, with the new code `scan.edge.misoriented_actual`, because a flipped face normal would read as a 180° break. Proposal: state the cut-midpoint sample in the Design.
  - **Design deviation: angle.** The Design names a clamped dot product with `acos`. The build computes the angle as `fid_num::f::atan2(|m × n|, m · n)`, which is well conditioned at every angle (`acos` is not, near 0 and π) and does not depend on the normal's length. A sample whose angle equals θ does not exceed it.
  - **Ties and persistence.** Samples with exactly equal u are ordered canonically, by their coordinates and then by their normal's components. Only samples that are identical in all of these fall back to index order, and such samples are the same point with the same normal. The hit therefore does not depend on the order of the input; a permutation test covers clouds and meshes. Tied samples still count as consecutive samples, since REQ-002 counts "consecutive samples". In a dense slab this weakens persistence, because one profile column of k tied samples, from k rows, can satisfy k by itself. For example, the one-sided sharp edge's crease column (45°) forms the run, and the break lands at e − 16.7 µm on `est_sharp_onesided` (tested). Proposal (spec change): count k over distinct u values, or require the run to span a stated length in u.
  - **Default slab half-width.** REQ-001 defaults w to half the station spacing, but `extract_edge` receives a slice of stations, which carries no spacing. Deriving it from neighbouring stations would make a hit depend on how the caller splits the stations. As in SILH, a missing w is refused (`scan.edge.bad_parameter`, fault `missing`), and `default_slab_half_width(&NominalStations)` returns spacing / 2 for the caller that placed the stations (`SCAN.EDGE.EDEV`). θ and k default inside the method. Proposal: say in REQ-001 that the caller supplies the default w.
  - **Recorded parameters.** REQ-005 asks every hit to record θ, w and k, so the hit's parameters include the defaults the method applied. This needed a small additive change to the `SCAN.EDGE.MESHBND` interface: a default trait method `EdgeMethod::recorded_params`, which the other methods leave unchanged.
  - **REQ-004 skip.** A `GEO.TYPES` cloud has either no normal channel or a finite, unit-length (within 1e-9) normal for every sample (REQ-GEO.TYPES.POINTS-004), so the per-sample skip never applies to clouds.
  - **Run at the first sample.** If the first run starts at the innermost usable sample, there is no sample i − 1 to interpolate from, so REQ-002 cannot place the point. The hit is `NO_MATCH` with reason `break_at_first_sample`. Proposal: add this case to REQ-003.
  - **Margin of the noisy chamfer cloud.** REQ-006 holds on the noisy one-sided round and chamfer clouds at the fixtures' four stations [unverified tolerance]. The chamfer margin is thin: in the noise-free chamfer cloud the chamfer's start carries the bisector normal (22.5°), so the break lands one third into the first chamfer interval, 11.1 µm out in u (hand-derived, tested). The noisy chamfer hits lie 10 to 16 µm out against the 20 µm tolerance (tested). Proposal: state a margin rule before the tolerance is relied on.
  - **Work budget.** At most 65 536 candidates per station (`MAX_TANGENCY_CANDIDATES_PER_STATION`), the same as SILH's, a provisional engineering bound [unverified]. It is per station, so it does not depend on how the caller splits the input. Persistence k is an integer in 1 to 65 536.
  - **Untested paths.** The following are unreachable for inputs that `GEO.TYPES` and the index accept, so they are not tested: `scan.edge.non_finite`, `scan.edge.inconsistent` and `scan.edge.allocation_failed` in this module, and the sort comparator's fallback, which is guarded by an explicit finiteness check.

## Children

_Leaf: none._
