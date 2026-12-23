---
id: VIZ.RENDER.SHADE.REAL.PICT
title: Pictures and films that say their look
level: 5
parent: VIZ.RENDER.SHADE.REAL
kind: task
status: leaf
phase: P1a
size: S
owners: []
claimed_by:
satisfies: [REQ-VIZ.RENDER.SHADE.REAL-007, REQ-VIZ.RENDER.SHADE.REAL-008]
covers: []
depends_on: [VIZ.RENDER.SHADE.REAL.LIGHT, VIZ.CAPTURE.SHOT, VIZ.CAPTURE.ANIM]
side_effect: R0
determinism: N
cli: []
mcp: []
journal: []
updated: 2026-12-23
---

# VIZ.RENDER.SHADE.REAL.PICT: Pictures and films that say their look

## Purpose

Let a picture or film be made in the realistic look, and let it say so wherever it goes.

## Scope

**In:** the parameter `look` of the picture commands; which triangles of a comparison are metal, and the row of the key for them; the finished light of every picture; words in the picture and in its manifest.
**Out:** the switch in the window (`VIZ.SHELL.DOCK.WINDOW`); which films are published (`OUTR.CONTENT.VIDEO`).

## Requirements

- **REQ-VIZ.RENDER.SHADE.REAL.PICT-001** When a picture command gets no look, it shall make the picture that it made before, byte for byte.
- **REQ-VIZ.RENDER.SHADE.REAL.PICT-002** When a picture is made in the realistic look, its manifest shall name the look, the material, the level and the number of frames added up.
- **REQ-VIZ.RENDER.SHADE.REAL.PICT-003** When a picture is made in the realistic look, the picture itself shall carry the notes of the look.
- **REQ-VIZ.RENDER.SHADE.REAL.PICT-004** If the picture is too small for the notes, then the command shall refuse it and say so.
- **REQ-VIZ.RENDER.SHADE.REAL.PICT-005** Where a comparison is on show and nothing else was chosen, a triangle shall be metal when all its corners have values within the limits, or without limits within the middle band of the key.
- **REQ-VIZ.RENDER.SHADE.REAL.PICT-006** The key shall have the metal in place of the colours of that band, with both ends of the band and the words "shown as metal", and no word that judges the part.

## Acceptance criteria

- **AC-1** Given the goldens of `VIZ.CAPTURE.SHOT`, when they are drawn without a look, then they are the same bytes.
- **AC-2** Given a realistic picture with a comparison, then its manifest has look, material, level and frames, and the notes stand in the picture.
- **AC-3** Given a picture that is too small for the notes, then it is refused with the reason and nothing is journalled.
- **AC-4** Given two runs of a film of 8 frames, then each frame is the same bytes in both.
- **AC-5** Given a comparison with limits and one without, then the metal triangles are those within the limits, and those of the middle band; a triangle with one corner outside, one that was not judged and a body beside it are not metal; the key names the band and holds no word such as good, pass or in tolerance.
- **AC-6** Given the choice of all colours, then no triangle of the comparison is metal.

## Design

- **Registry command(s):** `capture.take_screenshot`, `capture.render_animation` (parameters `look`, `all_colours` and `contact_shadow`).
- **Data structures:** `look`, `material`, `light_level`, `light_frames` in the manifest.
- **Algorithm:** as many frames as the level has before the picture is read back.
- **Errors:** `TooSmall` for the notes.
- **Determinism:** D1 as the commands are.
- **Performance budget:** none is claimed.
- **Crate:** `fid-compose`, `fid-view-defs`.

## Test fixtures

The bracket and the flange of `VIZ.CAPTURE.SHOT`.

## Build prompt

> In `fid-view-defs` and `fid-compose`, add `look` to the picture commands and draw the finished light with the notes of the look in picture and manifest. Draw a comparison with metal within its limits or its middle band, and give the key that row. Tests AC-1..AC-6. Rules: CONSTITUTION §8; D-135.

## Open questions

- None.

## Children

_Leaf: none._
