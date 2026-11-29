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
built_in: [fid-scan-edge]
built_pr: 700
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
- **Built (2026-11-28, `fid-scan-edge` module `est::tang`).** Choices made where the text left room, for review:
  - **Default slab half-width.** REQ-001 defaults w to half the station spacing, but `extract_edge` receives a slice of stations, which carries no spacing (deriving it from neighbouring stations would make a hit depend on how the caller splits the stations). As in `SCAN.EDGE.EST.SILH`, a missing w is refused (`scan.edge.bad_parameter`, fault `missing`), and `default_slab_half_width(&NominalStations)` returns spacing / 2 for the caller that placed the stations (`SCAN.EDGE.EDEV`). θ and k default inside the method. Proposal: say in REQ-001 that the caller supplies the default w.
  - **Recorded parameters.** REQ-005 asks every hit to record θ, w and k. The hit's parameters therefore include the defaults the method applied. This needed a small additive change to the `SCAN.EDGE.MESHBND` interface: a default trait method `EdgeMethod::recorded_params`, which the other two methods leave unchanged.
  - **Mesh samples.** The Design's "triangle centroid clipped to the slab" is read as follows: a triangle is a sample when its centroid lies within s and within the slab. Its normal is the face normal of the rounded cross product. A triangle whose cross product rounds to zero has no normal; it is skipped and counted (`no_normal`). A mesh in which no triangle has a face normal fails with `scan.edge.normals_required`. Non-manifold meshes are refused, as in SILH. Meshes with misoriented adjacent pairs are also refused, with the new code `scan.edge.misoriented_actual`, because a flipped face normal would read as a 180° break.
  - **REQ-004 skip.** A `GEO.TYPES` cloud has either no normal channel or a finite, unit-length (within 1e-9) normal for every sample (REQ-GEO.TYPES.POINTS-004), so the per-sample skip never applies to clouds. Normals are divided by their length before the angle is taken. A sample whose angle equals θ does not exceed it.
  - **Run at the first sample.** If the first run starts at the innermost usable sample, there is no sample i − 1 to interpolate from, so REQ-002 cannot place the point. The hit is `NO_MATCH` with reason `break_at_first_sample`. Proposal: add this case to REQ-003.
  - **AC-1 is exercised on the cloud.** AC-1 holds on `est_round1_onesided` as a cloud: every hit is within 1e-6 m, since the method interpolates on the arc's chords. The same fixture as a mesh cannot meet 1e-6 m by construction: its samples are centroids a third of a profile interval apart, with chord normals. Its hit is the hand-derived point (5 P10 + 12 P11 + P12) / 18, 4.54 µm outside the truth in u, and the test pins that point within 1e-9 m. Proposal: AC-1 should name the cloud.
  - **REQ-006 / AC-2 is exercised on clouds** (round and chamfer one-sided, σ = 10 µm, the fixtures' four stations), where every trim component is within 20 µm [unverified tolerance]. The margin on the chamfer is small. In the noise-free chamfer cloud the chamfer's start carries the bisector normal (22.5°), so the break lands one third into the first chamfer interval, 11.1 µm out (hand-derived, tested). The noisy chamfer hits lie 10 to 16 µm out (tested). Noisy meshes are not claimed: EFIX moves the vertices and not the normals, so the face normals of 50 µm cells tilt by large angles. Proposal: REQ-006 should say "clouds", and state a margin rule before the 20 µm tolerance is relied on.
  - **Ties count as consecutive.** Samples of one profile column in different rows of the slab have the same u and are adjacent in the order, so k counts samples, not distinct u positions. A single crease sample per row (the one-sided sharp edge's crease at 45°) therefore forms a run of k across rows, and the break lands e − 16.7 µm on `est_sharp_onesided` (tested). Hits report how many samples tie in u with each of the two interpolated samples. Question for the spec owner: should k count distinct u values instead?
  - **Work budget.** At most 65 536 candidates per station (`MAX_TANGENCY_CANDIDATES_PER_STATION`), the same as SILH's, a provisional engineering bound [unverified]. It is per station, so it does not depend on how the caller splits the input. Persistence k is an integer in 1 to 65 536.
  - **Untested paths.** The following are unreachable for inputs that `GEO.TYPES` and the index accept, so they are not tested: `scan.edge.non_finite`, `scan.edge.inconsistent` and `scan.edge.allocation_failed` in this module, and the comparator fallback in the sort, which is guarded by an explicit finiteness check.

## Children

_Leaf: none._
