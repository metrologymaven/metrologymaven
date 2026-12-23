---
id: VIZ.RENDER.SHADE.REAL.ACCUM
title: Shadows and smooth edges added up over frames
level: 5
parent: VIZ.RENDER.SHADE.REAL
kind: task
status: leaf
phase: P1a
size: M
owners: []
claimed_by:
satisfies: [REQ-VIZ.RENDER.SHADE.REAL-004, REQ-VIZ.RENDER.SHADE.REAL-005, REQ-VIZ.RENDER.SHADE.REAL-006]
covers: []
depends_on: [VIZ.RENDER.SHADE.REAL.LIGHT, VIZ.RENDER.FRAME.TIER]
side_effect: R0
determinism: N
cli: []
mcp: []
journal: []
updated: 2026-12-23
---

# VIZ.RENDER.SHADE.REAL.ACCUM: Shadows and smooth edges added up over frames

## Purpose

Turn hard light into soft light and stepped edges into smooth ones, without a card that traces rays, and stay usable on a weak one.

## Scope

**In:** triangles that stay on the card until the scene changes; one shadow map for each frame from one direction of the studio, read over the cone that the direction stands for; the shadow under a part, when chosen; a shift below one pixel for each frame; the mean of the frames; levels by tier and size.
**Out:** the material (`VIZ.RENDER.SHADE.REAL.LIGHT`); a promise of frames per second on a card that was not measured.

## Requirements

- **REQ-VIZ.RENDER.SHADE.REAL.ACCUM-001** When the scene has the revision of the frame before, the renderer shall not send its triangles to the card again.
- **REQ-VIZ.RENDER.SHADE.REAL.ACCUM-002** When camera, scene, size, clip planes and material are those of the frame before, the renderer shall add one direction and one shift to the mean; otherwise it shall begin again.
- **REQ-VIZ.RENDER.SHADE.REAL.ACCUM-003** The order of directions and shifts shall depend on their number alone.
- **REQ-VIZ.RENDER.SHADE.REAL.ACCUM-004** The first frame alone shall be a whole picture that is near the finished one: lit, with a soft weight on its one shadow, without holes.
- **REQ-VIZ.RENDER.SHADE.REAL.ACCUM-005** IDs and depth shall be taken without a shift.
- **REQ-VIZ.RENDER.SHADE.REAL.ACCUM-006** The renderer shall choose the level from the tier and the number of triangles, and shall name it.

## Acceptance criteria

- **AC-1** Given a scene of the same revision, when a second frame is drawn, then the bytes sent for triangles are 0; with another revision they are not.
- **AC-2** Given 64 frames of a plate over a floor under light from everywhere, then the shade on the floor differs from the calculated share of open sky by at most 0.05 at 9 places.
- **AC-3** Given a picture that is finished, when it is drawn again on the same adapter, then it is the same bytes.
- **AC-4** Given a moved camera or another scene, then nothing of the frames before is left in the picture.
- **AC-5** Given the same scene, view and size, then the IDs of both looks are the same, and their depths are the same to one part in a million of the range.
- **AC-6** Given a software adapter, then the level is the lowest and is named, and a run writes the time per frame for 1, 5 and 12.5 million triangles into a report that names the adapter.
- **AC-7** Given the first frame and the finished picture of the plate over the floor, then no pixel that is wholly in one body differs by more than a quarter of the range.
- **AC-8** Given a part over nothing and the shadow under it chosen, then the background near it is darker, the part has the same bytes, IDs and depth are those without the shadow, and from below there is none; a transparent background stays transparent.

## Design

- **Registry command(s):** none.
- **Data structures:** chunks of triangles on the card by revision; `Progress { done, of, level, sent }`; `Level { Full, Middle, Low }`; the time of the last frame, by which the caller decides whether the part is turned in this look.
- **Algorithm:** directions drawn from the lamps and the sky by a sequence with low discrepancy; orthographic shadow map round the bounding sphere, with an offset along the normal of the triangle; four looks for what stands in the way and four over the width that follows from its distance, turned in every pixel and frame; sum in half or full floats and division by the count.
- **Errors:** where the card has no room for the sums or the triangles, the renderer draws the measuring look and names the reason (`Instead`); the caller says so, or refuses the picture. Nothing of a frame that failed is used again.
- **Determinism:** N across adapters; the same bytes on one adapter.
- **Performance budget:** none is claimed. Numbers are measured and name their adapter.
- **Crate:** `fid-render` (module `shade::real`).

## Test fixtures

Made by the tests: a plate over a floor, waves of 1, 5 and 12.5 million triangles.

## Build prompt

> In crate `fid-render`, extend `shade::real`: keep triangles on the card by scene revision, draw one shadow map and one shifted picture for each frame, add them up in a fixed order, begin again on any change, choose the level by tier and size. IDs and depth without shift. Tests AC-1..AC-8. Rules: CONSTITUTION §8; C2; D-135.

## Open questions

- None.

## Children

_Leaf: none._
