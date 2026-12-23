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
- **REQ-VIZ.RENDER.SHADE.REAL.PICT-005** Where a comparison is on show and nothing else was chosen, a triangle shall be metal when all its corners have values within the limits and the scale of the key, or without limits within the middle band of the key.
- **REQ-VIZ.RENDER.SHADE.REAL.PICT-006** The key shall have the metal in place of the colours of that band, with both ends of the band and the words "shown as metal", and no word that judges the part.
- **REQ-VIZ.RENDER.SHADE.REAL.PICT-007** If the realistic look cannot draw a view that was asked for, then the command shall refuse it, name the reason and name the measuring look, so that no picture has the words or the key of a look that it does not have.
- **REQ-VIZ.RENDER.SHADE.REAL.PICT-008** The notes shall say only what is in the picture: metal only of an element with triangles, a shadow under the part or darker hollows only where there can be one.
- **REQ-VIZ.RENDER.SHADE.REAL.PICT-009** Where the shadow below the part is not chosen, a realistic picture shall have it for a part alone and shall not have it where deviations are shown.

## Acceptance criteria

- **AC-1** Given the goldens of `VIZ.CAPTURE.SHOT`, when they are drawn without a look, then they are the same bytes.
- **AC-2** Given a realistic picture with a comparison, then its manifest has look, material, level and frames, and the notes stand in the picture.
- **AC-3** Given a picture that is too small for the notes, then it is refused with the reason and nothing is journalled.
- **AC-4** Given two runs of a film of 8 frames, then each frame is the same bytes in both.
- **AC-5** Given a comparison with limits and one without, then the metal triangles are those within the limits, and those of the middle band; a triangle with one corner outside, one that was not judged and a body beside it are not metal; the key names the band and holds no word such as good, pass or in tolerance.
- **AC-6** Given the choice of all colours, then no triangle of the comparison is metal.
- **AC-7** Given a view with a transparent part, or a film with one such view, when the realistic look is asked for, then the command is refused with the reason, also in a dry run, and nothing is journalled.
- **AC-8** Given a comparison of a point cloud, then neither key nor notes name metal or hollows. Given a shadow asked for and a view from below, then the notes do not name it.
- **AC-9** Given a part alone and no choice of the shadow, then the picture has it and says so; given a comparison and no choice, then it has none; given a choice, then the choice counts in both.

## Design

- **Registry command(s):** `capture.take_screenshot`, `capture.render_animation` (parameters `look`, `all_colours` and `contact_shadow`).
- **Data structures:** `look`, `material`, `light_level`, `light_directions` in the manifest.
- **Algorithm:** as many frames as the level has before the picture is read back.
- **Errors:** too small for the notes; `NotRealistic` where the look cannot draw the view or the card has no room.
- **Determinism:** D1 as the commands are.
- **Performance budget:** none is claimed.
- **Crate:** `fid-compose`, `fid-view-defs`.

## Test fixtures

The bracket and the flange of `VIZ.CAPTURE.SHOT`.

## Build prompt

> In `fid-view-defs` and `fid-compose`, add `look` to the picture commands and draw the finished light with the notes of the look in picture and manifest. Draw a comparison with metal within its limits or its middle band, and give the key that row. Tests AC-1..AC-9. Rules: CONSTITUTION §8; D-135.

## Open questions

- None.

## Children

_Leaf: none._
