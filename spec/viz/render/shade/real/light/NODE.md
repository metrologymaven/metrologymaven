---
id: VIZ.RENDER.SHADE.REAL.LIGHT
title: Metal, lamps, tone curve and unlit measured colours
level: 5
parent: VIZ.RENDER.SHADE.REAL
kind: task
status: leaf
phase: P1a
size: M
owners: []
claimed_by:
satisfies: [REQ-VIZ.RENDER.SHADE.REAL-001, REQ-VIZ.RENDER.SHADE.REAL-002, REQ-VIZ.RENDER.SHADE.REAL-003]
covers: []
depends_on: [VIZ.RENDER.SHADE.MESH, VIZ.RENDER.SHADE.CLIPR]
side_effect: R0
determinism: N
cli: []
mcp: []
journal: []
updated: 2026-12-23
---

# VIZ.RENDER.SHADE.REAL.LIGHT: Metal, lamps, tone curve and unlit measured colours

## Purpose

Give an uncoloured part the look of metal under soft lamps, and leave a coloured one as the key has it.

## Scope

**In:** one material per picture with base colour, metalness and roughness; reflection and diffuse light from a studio given by a formula; tone curve for lit pixels only; the marks of the measuring view (hatched, chequered, crossed lines) on coloured ones; normals of the triangles, or averaged ones when asked; clip planes; points of a cloud in their own colour.
**Out:** shadows and refinement (`VIZ.RENDER.SHADE.REAL.ACCUM`); transparent parts and filled cuts, which the measuring view draws.

## Requirements

- **REQ-VIZ.RENDER.SHADE.REAL.LIGHT-001** The realistic look shall have a shader of its own; the shader of the measuring look shall not change.
- **REQ-VIZ.RENDER.SHADE.REAL.LIGHT-002** A pixel wholly inside a triangle with a colour of a key shall have the bytes that the measuring look gives it, in every material and under every lamp, where the sky over it is open.
- **REQ-VIZ.RENDER.SHADE.REAL.LIGHT-003** The light that a material sends back shall not be more than what it receives.
- **REQ-VIZ.RENDER.SHADE.REAL.LIGHT-004** The picture shall use one normal for each triangle, unless averaged normals are asked for.
- **REQ-VIZ.RENDER.SHADE.REAL.LIGHT-005** Where the sky is hidden, a colour of a palette shall become darker by at most half the least step to any other colour of it, under full colour vision and under protanopia, deuteranopia and tritanopia; a colour of no palette shall not.
- **REQ-VIZ.RENDER.SHADE.REAL.LIGHT-006** No face shall be at the end of the scale under the lamps of the look.

## Acceptance criteria

- **AC-1** Given a scene in the measuring look, when it is drawn before and after a picture in the realistic look, then both are the same bytes as the goldens of `VIZ.RENDER.SHADE.MESH`.
- **AC-2** Given a coloured part with hatched, chequered and crossed triangles, when both looks draw it, then every pixel whose neighbours have the same ID and colour is the same in both.
- **AC-3** Given a white material without loss under light of 1 from everywhere, when a sphere is drawn, then no pixel is above 1.02 or below 0.93 before the tone curve, at five roughnesses for metal and for a matt material; and the white cube is the calculated tone (code 198) of the golden `real-white-cube`.
- **AC-4** Given two triangles at 20 degrees, when drawn without averaged normals, then each has one colour under light from everywhere that depends on the direction only, and a step lies between them; with averaged normals there is no step and the notes say so.
- **AC-5** Given a clip plane, then nothing in front of it is drawn. Given a solid whose cut is filled, or a transparent part, then the picture is that of the measuring look and the renderer says why.
- **AC-6** Given each colour of each stepped palette and every share of darkening up to its limit, then the difference (CIEDE2000) to its own colour is at most half of that to any other one, for the four kinds of vision.
- **AC-7** Given a coloured plane with a well, then the open plane has the bytes of the colour, the well is darker and within the limit.
- **AC-8** Given a sphere at three roughnesses, then no channel is above code 250.

## Design

- **Registry command(s):** none.
- **Data structures:** `Material { base: Rgb, metal: f32, rough: f32 }`, `Look { Measuring, Realistic }`, `Instead { Transparent, Cut, Room }`.
- **Algorithm:** GGX distribution with height-correlated masking and the Schlick approximation; lamps as spherical Gaussians, widened by the roughness, so that no image is needed; compensation for light that is lost between microfacets.
- **Errors:** those of `VIZ.RENDER.SHADE.MESH`.
- **Determinism:** N, display only.
- **Performance budget:** measured, see `VIZ.RENDER.SHADE.REAL.ACCUM`.
- **Crate:** `fid-render` (module `shade::real`).

## Test fixtures

`fixtures/viz/golden-cube`; spheres and pairs of triangles made by the tests.

## Build prompt

> In crate `fid-render`, add module `shade::real` with a shader of its own: metal and roughness, a studio of lamps given by a formula, tone curve for lit pixels only, and unlit colours of a key byte for byte as in the measuring look. No image, no dependency, no change of `surface.wgsl`. Tests AC-1..AC-8. Rules: CONSTITUTION §8; C2; D-135.

## Open questions

- None.

## Children

_Leaf: none._
