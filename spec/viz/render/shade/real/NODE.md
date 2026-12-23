---
id: VIZ.RENDER.SHADE.REAL
title: Realistic look beside the measuring view
level: 4
parent: VIZ.RENDER.SHADE
kind: module
status: split
phase: P1a
size: L
owners: []
claimed_by:
satisfies: [REQ-VIZ.RENDER.SHADE-006, REQ-VIZ.RENDER.SHADE-007, REQ-VIZ.RENDER.SHADE-008]
covers: []
depends_on: [VIZ.RENDER.SHADE.MESH, VIZ.RENDER.SHADE.CLIPR, VIZ.RENDER.FRAME.TIER]
cli: []
mcp: []
journal: []
updated: 2026-12-23
---

# VIZ.RENDER.SHADE.REAL: Realistic look beside the measuring view

## Purpose

Show a part as a thing of metal in a lit room, for people who want to see what they hold in their hands, and for pictures. It is a second look, chosen by a switch (D-135). It shows no measured value by its light, and the measuring view stays the default and unchanged.

## Scope

**In:**
- Material with metalness and roughness, light from a calculated studio, soft shadow and occlusion, smooth edges, tone curve
- Exact colours of a comparison in this look
- Geometry that stays on the graphics card between frames
- The words that a picture in this look has to have

**Out** (and which node owns it instead):
- The measuring view and its display modes (`VIZ.RENDER.SHADE.MESH`)
- Ray queries of the card (`VIZ.RENDER.SHADE.RT`)
- The switch in the window (`VIZ.SHELL.DOCK.WINDOW`)
- Transparent parts and solids whose cut is filled: while one is on show, the measuring view draws and the caller gets the words for it (`VIZ.RENDER.SHADE.OIT`, `VIZ.RENDER.SHADE.CLIPR`)

## Requirements

- **REQ-VIZ.RENDER.SHADE.REAL-001** While the measuring look is chosen, or none is, every picture shall be the same bytes as without this module.
- **REQ-VIZ.RENDER.SHADE.REAL-002** Where a triangle has a colour of a key, a pixel that it covers wholly shall have the marks of the measuring view and exactly its colour, whatever the light; only where the sky is hidden may the colour be darker, in the same hue and by at most half the step to any other colour of its palette.
- **REQ-VIZ.RENDER.SHADE.REAL-003** The renderer shall take the shape from the triangles of the scene alone, and shall say it in the notes of the picture when it averages normals between them.
- **REQ-VIZ.RENDER.SHADE.REAL-004** While camera and scene stand still, the renderer shall add light directions and shifts below one pixel in a fixed order up to a fixed number, and shall say whether it is still refining.
- **REQ-VIZ.RENDER.SHADE.REAL-005** When the adapter is of a lower tier or is a software adapter, the renderer shall take fewer directions and a smaller shadow map by itself, and shall name the level in its statistics.
- **REQ-VIZ.RENDER.SHADE.REAL-006** The IDs of a frame shall be those of the measuring look with the same scene, view and size, and its depth shall be the same to one part in a million of the range.
- **REQ-VIZ.RENDER.SHADE.REAL-007** The notes of a picture in this look shall say that it is the realistic view, that its material is chosen and not measured, and that the colours of a comparison are not changed by light.
- **REQ-VIZ.RENDER.SHADE.REAL-008** Where a comparison is on show, the look shall draw as metal only triangles whose value lies within the limits and the scale of the key, or without limits within the middle band, and the key shall say so; values that were not judged and bodies without a comparison shall never be metal beside it.

## Interfaces

- **Offers:** `Look`, the material, the notes for keys, pictures and manifests, and whether a picture is still refining.
- **Consumes:** the scene and the view state as every other look; the revision of the scene from its owner.

## Decomposition hints

LIGHT (material, lamps, tone, exact colours), ACCUM (geometry on the card, shadow, refinement, levels), PICT (pictures and films that say their look).

## Open questions

- Whether a saved view keeps its look (D-135).

## Children

| ID | Title | Satisfies | Covers |
|---|---|---|---|
| VIZ.RENDER.SHADE.REAL.LIGHT | Metal, lamps, tone curve and unlit measured colours (leaf) | 001 002 003 | none |
| VIZ.RENDER.SHADE.REAL.ACCUM | Shadows and smooth edges added up over frames (leaf) | 004 005 006 | none |
| VIZ.RENDER.SHADE.REAL.PICT | Pictures and films that say their look (leaf) | 007 008 | none |
