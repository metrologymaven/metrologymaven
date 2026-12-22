---
id: D-085
title: Free directions of element alignment come from the nominal features
status: accepted
raised_by: ALN.DATUM.ELEM.LEVELS implementation on claude/mm-align
blocks: [ALN.DATUM.ELEM.LEVELS, ALN.DATUM.ELEM.CMD]
decide_by: 2027-01-31
updated: 2026-12-22
---

# D-085: Free directions of element alignment come from the nominal features

## Question

Which features give the directions in which a lower priority may still move the part: the measured ones, as REQ-ALN.DATUM.ELEM.LEVELS-002 says, or the nominal ones?

## Context

[ALN.DATUM.ELEM.LEVELS](../spec/aln/datum/elem/levels/NODE.md) aligns features priority by priority. REQ-002 takes the free subspace at the higher-level **measured** features in their solved positions. REQ-003 demands that a lower level changes no deviation component of a higher one by more than 1e-12. The degrees of freedom are counted with a relative rank tolerance of 1e-9 ([ALN.DATUM.DOF](../spec/aln/datum/dof/NODE.md)).

For exact data both choices are the same. Real parts differ in two ways:

1. **The count.** A cylinder that was measured 1 µrad off the normal of its plane shares no rotation with that plane. Counted on measured directions, plane and cylinder together leave 0 degrees of freedom; counted on nominal ones they leave 1, the turn about the axis. With 0 a point at priority 3 could not turn the part, and no result would say why.
2. **The invariance.** Deviations are measured against the nominal features. Let two planes at priority 1 be 0.1 mrad off square. The best fit leaves each of them tilted by about 0.05 mrad. Moving the part 1 mm along the measured line of intersection changes the distance to a nominal plane by up to 1 mm × 0.05 mrad = 50 nm, 5e4 times what REQ-003 allows. Moving it along the nominal line changes neither distance nor tilt.

## Options

| Option | For | Against |
|---|---|---|
| Measured directions, as written | Follows REQ-002 literally | Locks lower levels by noise; breaks REQ-003 on parts with errors |
| Measured directions with a tolerance matched to noise | Keeps REQ-002 | Needs a noise estimate that no input states; still breaks REQ-003 |
| Nominal directions | The count is that of the drawing; REQ-003 holds for translations and for the objective of the level | Departs from REQ-002; a free turn carries a residual tilt round, see below |

## The error made by nominal directions

A free **translation** changes no component. A free **turn** by φ about the nominal axis takes the residuals of the higher level round with it: the tilt of a direction and the lateral offset of an axis or a centre. Their lengths, and with them the objective, stay. Their two components change by at most `2 r sin(φ/2)`, where r is the offset, or `δ L` for a residual tilt δ and a length scale L. With δ = 0.05 mrad, L = 50 mm and φ = 1° that is 44 nm. It grows with the turn: at φ = 180° it is `2 r`, here 5 µm. This happens only when a level that leaves a turn free has a residual tilt, for instance two features about one axis that disagree. A single plane has no residual, so AC-2 is not affected.

## Nominals that a file has rounded

The same rank tolerance applies to the nominals. A STEP file that writes directions with 7 decimals can leave an axis 1e-7 rad off the normal of its plane. That is above 1e-9, so it counts as a different direction and holds the turn that a lower priority should have. The run warns with `near_rank_threshold` when a decision falls within a factor of 1000 of the tolerance. The tolerance itself is not changed here.

## Decision

Accepted on 2026-12-22 after the review of the coordinating session, with the two sections above added.

Adopt nominal directions, and restate REQ-002 as "evaluated at the higher-level nominal features" and REQ-003 as "the deviation components, or for a free turn the lengths of the angular and of the lateral deviation". The code on `claude/mm-align` does this; the test `a_part_with_errors_keeps_what_the_higher_level_reached` checks the count and the invariance on the numbers above. The restated requirements are in the node. Both leaves stay without `built_in` until they are reviewed against them. The rank tolerance and the length scales remain provisional (D-045).
