---
id: SCAN.EDGE.EST.SILH
title: Projected-silhouette edge method
level: 4
parent: SCAN.EDGE.EST
kind: task
status: leaf
phase: P1b
size: S
owners: []
claimed_by:
built_in: [fid-scan-edge]
built_pr: 697
satisfies: [REQ-SCAN.EDGE.EST-001, REQ-SCAN.EDGE.EST-002, REQ-SCAN.EDGE.EST-003, REQ-SCAN.EDGE.EST-004]
covers: [GOM.SRF.06, PW.CMP.04]
depends_on: [SCAN.EDGE.MESHBND, SCAN.EDGE.NOMEDGE, SCAN.EDGE.EST.EFIX, GEO.INDEX.KDTREE, GEO.INDEX.BVH]
side_effect: R1
determinism: D0
cli: []
mcp: []
journal: []
updated: 2026-11-17
---

# SCAN.EDGE.EST.SILH: Projected-silhouette edge method

## Purpose

D-028 option C as a named `EdgeMethod`: the actual edge at a station is the outermost measured point in the nominal tangent plane, perpendicular to the nominal edge, which is what a gauge or caliper sees. It needs no thresholds and includes burrs by design; it needs wrap-around data to be meaningful.

## Scope

**In:**
- Method ID `projected_silhouette` registered in the `extract_edge` registry
- Clouds and meshes as actual
- Parameter: slab half-width w (clouds); meshes are cut exactly by the station plane

**Out** (and which node owns it instead):
- Interface and dispatcher (owned by `SCAN.EDGE.MESHBND`)
- Tangency break (owned by `SCAN.EDGE.EST.TANG`); default choice (owned by `SCAN.EDGE.EST.DEFS`)

## Requirements

- **REQ-SCAN.EDGE.EST.SILH-001** For a mesh actual, the method shall intersect the station plane t·(x − p) = 0 with the triangles within distance s of p and return the intersection point with the largest u = b·(x − p) (ties by lowest triangle index, then lowest u-order endpoint).
- **REQ-SCAN.EDGE.EST.SILH-002** For a cloud actual, the method shall return the sample within distance s of p and within |t·(x − p)| ≤ w with the largest u, projected onto the station plane (ties by lowest index).
- **REQ-SCAN.EDGE.EST.SILH-003** If no triangle or sample qualifies, then the hit shall be `NO_MATCH`.
- **REQ-SCAN.EDGE.EST.SILH-004** Every hit shall record method ID `projected_silhouette`, version `1.0.0` and w, and the method shall be determinism class D0.
- **REQ-SCAN.EDGE.EST.SILH-005** On EFIX wrapped fixtures, the trim component shall match the silhouette truth within 1e-9 m for noise-free meshes and within 3σ for noisy clouds [unverified].

## Acceptance criteria

- **AC-1** Given `fixtures/scan/edge/est_round1_wrapped` mesh (σ = 0), every hit matches the EFIX silhouette truth within 1e-9 m.
- **AC-2** Given `est_burr02_wrapped`, the hit includes the burr (trim larger than the round fixture by the burr width ± 1e-9 m).
- **AC-3** Given the noisy cloud variant (σ = 10 µm), REQ-005 holds.
- **AC-4** Given a station with no data, the hit is `NO_MATCH`; given 1 and 16 threads, hits are identical.

## Design

- **API** (`fid-scan-edge::est::silh`): `struct ProjectedSilhouette; impl EdgeMethod for ProjectedSilhouette { const ID = "projected_silhouette"; .. }`; params `{ slab_half_width_m? }`.
- **Algorithm:** mesh: BVH sphere query, triangle–plane intersection segments computed from signed vertex distances without FMA; cloud: k-d tree radius query and slab filter; maximum u with total-order ties.
- **Errors:** `scan.edge.bad_parameter`.
- **Determinism:** D0.
- **Crate:** `fid-scan-edge` (kernel tier, KNP-1).

## Test fixtures

EFIX `est_*_wrapped` set (CC0).

## Build prompt

> In the Rust crate `fid-scan-edge`, module `est::silh`, implement `EdgeMethod` `projected_silhouette` and register it. Per station (p, t, n, b): for meshes, intersect triangles within s of p (`PrimitiveBvh` sphere query) with the plane t·(x − p) = 0 and take the intersection point with largest u = b·(x − p); for clouds, take the point within s and slab |t·(x − p)| ≤ w (default spacing/2) with the largest u, projected to the plane; ties by lowest index; none → `NO_MATCH`. Record method ID, version 1.0.0 and w. Constraints: KNP-1 (no FMA, total-order max), §8. Tests: AC-1..AC-4 on EFIX fixtures.

## Open questions

- **Built (2026-11-28, `fid-scan-edge` module `est::silh`).** Choices made where the text left room, for review:
  - **Default slab half-width.** The Design gives `slab_half_width_m` a default of "spacing/2", but a `GEO.TYPES` point cloud carries no sample spacing, so the build refuses a cloud without `w` (`scan.edge.bad_parameter`, fault `missing`) instead of guessing one. Proposal: define the spacing the default derives from (a cloud attribute, or a stated nearest-neighbour statistic), then make `w` optional again.
  - **"Within distance s".** REQ-001 selects "the triangles within distance s of p" and returns the cut point with the largest u. The build keeps only the part of each triangle's cut that lies within s (decided exactly), clipping a cut segment where it leaves the search sphere, so that every hit lies within the search distance as REQ-SCAN.EDGE.EST-001 asks. A hit whose point is such a clip point is flagged `search_limited`, because the silhouette may then lie beyond s. Proposal: say this in REQ-001.
  - **Tie order inside a triangle.** "Then lowest u-order endpoint" is read as the first cut point in a fixed per-triangle order: corner 0, edge 0-1, corner 1, edge 1-2, corner 2, edge 2-0. For a triangle that lies in the plane, its edges are taken in order 0-1, 1-2, 2-0. Tie counts are reported. Proposal: state the order in REQ-001.
  - **w on meshes.** REQ-004 says every hit records w, but meshes are cut exactly (Scope). The build refuses `w` on a mesh (`scan.edge.unsupported_param`) and records the slab width as absent (`None`) on mesh hits. Proposal: REQ-004 "and w for cloud actuals".
  - **REQ-005 / AC-3 tolerance.** It holds at the EFIX fixtures' own four stations on all four wrapped noisy clouds (largest 2.24 sigma). But a silhouette is the maximum over the slab's samples, so its outward bias grows with the number of samples: on a denser 22-station set, 1 of 88 hits lies 3.24 sigma out (`est_chamfer05_wrapped`, two sample rows in the slab). Proposal: state the noisy-cloud tolerance as a quantile of the maximum of the slab's sample count, or keep 3 sigma only at the fixture stations [unverified].
  - **Work budget.** At most 65 536 candidates per station (`MAX_SILHOUETTE_CANDIDATES_PER_STATION`), a provisional engineering bound [unverified], per station so it does not depend on how the caller splits the input. This is above the free-boundary method's 4096 because a station sees a 2D set of triangles or samples. Clip points are found by at most 80 bisection steps.
  - **Error code naming.** This leaf's spec names `scan.edge.bad_parameter` (a method's own parameter missing or out of range), and the build uses it as written. `SCAN.EDGE.MESHBND` already has the near-duplicate `scan.edge.bad_param` (malformed, reserved, non-finite, duplicate or too many named parameters). Question for the spec owner: keep both codes, or merge them into one?

## Children

_Leaf: none._
