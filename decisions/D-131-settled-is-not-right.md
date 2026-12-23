---
id: D-131
title: A fit that has settled is not yet in the right place
status: proposed
raised_by: outside review of ALN.BFIT.ICP.CMD and ALN.PRE.GLOBAL.CMD
blocks: [ALN.BFIT.ICP.CMD, ALN.PRE.GLOBAL.CMD]
decide_by: 2027-01-31
updated: 2026-12-23
---

# D-131: A fit that has settled is not yet in the right place

## Question

`ok` says that a fit came to rest at a minimum near its start ([D-092](D-092-point-to-point-best-fit-accuracy.md)). How does the answer say whether that is the right place?

## Context

A review found fits with `ok` that were centimetres off, without a word: scans of a part of the object after a search, a scan half a turn off, a shaft that nothing holds in its turn. The only check was in the search, on the RMS after the worst points were trimmed away, and a best-fit after it lost what the check had found.

"Settled" and "in the right place" are two statements. The status stays what it is, because programs read it and because no figure proves the second. The doubt stands beside it.

## Options

| Option | For | Against |
|---|---|---|
| A limit for the RMS | Simple | A dent, a warp or wear makes a good fit look poor, and a wrong place on a flat part has a small RMS |
| Compare with the noise that the scan shows in itself | No limit to choose | The same: every real deviation of the part is far above the noise |
| **Look at which way the scan faces where it lies,** and at the share of points that are far | A dent hardly turns a face, and a wrong place puts points on faces that look elsewhere | Blind where the part fits perfectly in a wrong place |
| Another status for a doubtful fit | Nobody can overlook it | Every place that takes an alignment would refuse it, also where a person knows better |

## Decision

_Proposed, and built like this._ Doubts are a member `doubts` of the event beside the result, each with a code, its figures and a text that names the next step.

| Doubt | When | What it says to do | Cleared by |
|---|---|---|---|
| `poor_fit` | More than 2 % of the points lie on a face that looks more than 30 degrees elsewhere than the scan does there, or more than 20 % are further off than 0.2 % of the size of the scan. All points count, also those that an outlier rule left out | `fid align run-prealign`, then a best-fit from there | A later best-fit that lies well |
| `fit_not_checked` | Fewer than 50 of the points looked at show a direction: the scan is too thin for its shape. Also after an alignment was calculated again because its data have changed | Check it, or run the method again | A later best-fit that lies well |
| `weakly_held` | The condition number of [ALN.QA.COND](../spec/aln/qa/cond/NODE.md) is above 50 | The lock that holds the motion, by name | A later best-fit that is held |
| `covers_part` | Less than 40 % of the reference has a point of the scan within two voxels of the search | Check it, or give the search a hint | Nothing |

- Up to some 3,000 points are looked at. The direction of the scan in a point comes from its 13 nearest points.
- A doubt goes along to whatever takes its place from the alignment: a child, a frame, a comparison, a report.
- A run whose event has no `doubts` is of an earlier version and is replayed without them.
- `converged_above_best` was said in half of all good fits. New runs say it only when the position passed was better by more than 1 %.

## Measured

Scans made up here, not measured ones: 7 parts (bracket, channel, stair, free-form, box, stepped shaft with its turn locked, plate of 1.5 mm), 3,000 to 30,000 points, 1 to 50 µm of noise. "Wrong" is a point further from its true place than 1.5 % of the size of the part.

**Best-fit from a given place, 1,344 runs.** 55 were refused and 3 did not settle; of the others 995 were right and 291 wrong.

| | Runs | `poor_fit` |
|---|---|---|
| Right: whole, with a dent of 0.3 % or 1 % of the size, a warp of 0.4 %, wear, a hole, one side only, 30 % or a corner of the part | 933 | **0** |
| Right in place, but 5 % of the points belong to something else (a table) | 62 | 62. The fit is pulled off by up to 1.4 % of the size, so this is meant |
| Wrong | 291 | 198; 11 more have `fit_not_checked` |
| Wrong and no doubt | | 82 |

Of those 82, 71 are on the box, the plate and the shaft, which fit perfectly after half a turn or in other places. The other 11 are the channel: half a turn puts a groove 1.2 mm deep on the wrong side, which 3 to 10 % of the points show, no more than a hollow in a warped part. In all of them the answer says that nobody looked for other places (`other_poses.state` is `not_searched`), and names the search.

63 right fits have `fit_not_checked`, all of them on the plate with 3,000 to 8,000 points, which are not close enough together for a sheet of 1.5 mm.

**Search, then best-fit, 210 runs** with 5,000 points, always from the first position of the search, 42 each of whole, with a hole, 30 %, a corner, and with 5 % of foreign points: 11 were refused, 107 right and 92 wrong. **None of the 92 is without a doubt:** 76 have `fits_another_way`, 39 `covers_part`, 29 `poor_fit`, 14 `fit_not_checked`, some several. Of the 39 wrong ones among the scans of a piece every one has `covers_part`. So have 30 of the 34 right ones, because it says what is there and not that the place is wrong. Of the 54 right ones of whole scans and those with a hole none has `poor_fit`.

**Condition number.** Parts with edges 1.4 to 9, a square rod 60 times as long as it is wide 42, both well held. A stepped shaft whose turn only the facets of its mesh hold: 10 with 16 facets, 41 with 64, 57 with 90, 114 with 180, 167 with 256. So the limit of 50 finds a shaft from some 80 facets on. **With fewer it cannot be told from a part that is held,** and its turn is still that of the facets.

## What it cannot see

- A wrong place that fits perfectly. Only the search can show that, and a mark on the part that breaks the symmetry.
- That the search missed the right place. On a piece of a part it often does ([ALN.PRE.FIT](../spec/aln/pre/fit/NODE.md)).
- Whether any limit holds for scans of real parts `[unverified]`: none was available.
