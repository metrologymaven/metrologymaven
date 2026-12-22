---
id: D-095
title: Ball thickness beside a sharp edge is marked and kept out of the headline
status: accepted
raised_by: review of SCAN.THK.SPHERE at d0706a470
blocks: []
decide_by: 2026-12-22
updated: 2026-12-22
---

# D-095: Ball thickness beside a sharp edge is marked and kept out of the headline

## Question

The inscribed-ball method measures the largest ball that touches the surface at a point. Beside a sharp edge that ball rests on the neighbouring face, and its diameter falls to zero toward the edge. How is this shown to a user who reads the minimum as the thinnest wall?

## Context

At a distance `d` from the edge of a plate the value is `2d` as soon as that is below the wall thickness. This is what [SCAN.THK.SPHERE](../spec/scan/thk/sphere/NODE.md) REQ-001 defines, and it is right. But the minimum over a whole part is then a property of its edges, and every part with an edge has points below any lower limit.

## Options

| Option | For | Against |
|---|---|---|
| Give these points no value | Simple | Withholds a value that the definition gives |
| Mark points whose ball rests on a face joined to the point's own face by a sharp edge | Follows the topology | A tapered wall ends in a sharp edge between its two sides, so its true thickness would be marked; a cloud has no topology |
| Mark points whose ball rests on a side: the direction from its centre to the contact is less than 110 degrees from that of the point | Depends on two directions only, so it is the same for every mesh size and for clouds; opposite sides of a wall are about 180 degrees apart, and a taper of up to 70 degrees still counts as a wall | The limit is a convention |

## Decision

Under [D-052](D-052-autonomous-zero-human-bottlenecks.md) and the coordinator's instruction of 2026-12-22, the third option.

- A point is `edge_limited` when the last contact of its ball lies less than 110 degrees (a right angle plus 20 degrees) from the point's own outward normal, seen from the centre of the ball. On a smooth surface that direction is the outward normal of the contact. On an edge that points into the material, such as the tip of a notch, it says whether the ball is held from across or from beside, so a thin wall under a notch stays in the headline. The point keeps its value and its status `VALID`.
- Points at which only the mesh limits the ball stay `NO_MATCH`: on the edge itself, and where a ball on a side is no larger than the local mesh pitch.
- The headline statistics (minimum, maximum, mean, and the counts below, within and above limits) leave the marked points out. The number of marked points and the minimum with them are given separately.
- A colour map shows the marked points as a class of their own, not in the colour of their value.
- The mark is part of the field and of its digest. The ray and material methods mark nothing.

The limit of 110 degrees is `[unverified]` with users.
