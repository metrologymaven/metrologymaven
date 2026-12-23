---
id: D-135
title: A second, realistic look of the 3D view
status: accepted
raised_by: owner
blocks: []
decide_by:
updated: 2026-12-23
---

# D-135: A second, realistic look of the 3D view

## Question

The owner found the picture of the part too plain and wants a view with the look of real metal: light from surroundings, soft shadows, smooth edges. Such a picture can mislead where colours stand for measured values, and where a surface looks better than it was measured. How does it come into the program without that?

## Decision

Decided on 2026-12-23. The owner asked for the look; rules 1, 2, 3 and 5 were given with the task, the rest are choices of the build under D-052.

A second look, chosen by a switch. The measuring view stays the default and does not change by a single pixel.

1. **A measured colour is never lit.** A surface that has the colours of a comparison is drawn in the colours of the key: no light, no shadow, no tone curve. Its shape is seen by its outline and by the lit parts around it. **One exception:** where the sky is hidden, as in a hole, the colour is a little darker, because a coloured bore otherwise looks like a disc that closes it; no line could help, since no edge is seen in a deep bore. The darkening keeps the hue and is never more than half the step to any other colour of the palette (CIEDE2000, with full colour vision and for each kind of dichromacy), which a test proves for every pair; the key says "a little darker in hollows". On open surfaces the colour is that of the key to the byte. A lit variant was tried on 2026-12-23: blue and orange visibly leave the key. It is not offered.
   With a comparison on show the look begins with **metal within a band**: a triangle whose value lies within the tolerance limits and the scale of the key, or where none are given within the middle band of the key, is drawn as metal, and every other one in the exact colour of the key, with a sharp edge between them. The key has the metal at that band with the words "within ... to ...: shown as metal". Metal then says where a value lies. It is no verdict: a picture shows none, and without limits there is nothing to judge by. All colours is the other choice. A value that was not judged keeps the chequer of the measuring view, and a body without a comparison its dark red; neither is ever metal beside a comparison.
2. **Nothing is added to the surface.** No normal map, no texture, no scratches, no rounding that the data does not have. By default every triangle has its own normal. Where normals are averaged between triangles, the picture says so.
3. **Every picture says which look it has**: in its manifest always, and in the picture itself when the look is the realistic one, because a picture is passed on without its manifest.
4. **The material is a choice of the picture and says nothing about the part.** The picture says that too: a scan does not know what the part is made of.
5. **The light is calculated by the program**: a studio of a few soft lamps and a sky, given by a formula in the shader. No image, no material and no light is loaded, and no dependency is added.
6. **It draws, and nothing more** (C2). IDs and depth come from the same pass rules as in the measuring view, so that picking gives the same answer in both. No value is read from a lit colour.
7. **No floor, and a shadow only by choice.** What is under the part is not in the data. A faint shadow on the background may be chosen for pictures, which then say "shadow below the part added". Where nobody chooses, a part alone has it and a comparison does not, because nothing is added beside values (decided 2026-12-23). There is none from below, over a transparent background, or where a part is cut.
8. **It gets better while it stands still, and is right from the first frame.** The first frame has one light direction with shadow; each further frame adds one direction and a shift below one pixel, up to a fixed number. Each direction stands for a narrow cone, so that the finished shadow has no steps. The order is fixed, so a finished picture can be drawn again. A weak or software adapter takes fewer. Where a frame would hold a person up, the measuring view draws by itself while the part is turned, and the window says so.

## Why this way of light

Known alternatives: ambient occlusion from the depth buffer (fast, but it darkens what is not shaded and misses what is outside the picture), and ray queries of the card (VIZ.RENDER.SHADE.RT, D-051: only on some cards). Shadow maps from many directions, added up over frames, need nothing but rasterisation, use the real geometry and end in the right soft shadow and the right occlusion for the light that is described. The price is that a moving picture has harder shadows than a still one.

## What it does not decide

- Whether the look is kept with a saved view. Today it is a state of the window and an argument of a picture.
- Real materials with measured optical data.
