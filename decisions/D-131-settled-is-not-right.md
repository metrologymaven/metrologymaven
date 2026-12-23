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
| `poor_fit` | More than 2 % of the points lie on a face that looks more than 30 degrees elsewhere than the scan does there, or more than 20 % are further off than 0.2 % of the size of the scan. Points that an outlier rule or a largest distance left out count, too. Where the fit was to some faces only, the points nearest to other faces do not | The search, or picked points, then a best-fit from there. When the search says it: another candidate, a hint, picked points | A later best-fit that was checked and lies well, whatever was locked |
| `fit_not_checked` | Fewer than 50 of the points looked at show a direction: the scan is too thin for its shape. Also after an alignment was calculated again because its data have changed | Check it, or run the method again | The same |
| `weakly_held` | The condition number of [ALN.QA.COND](../spec/aln/qa/cond/NODE.md) is above 50. Or less than 5 % of the points hold a shift, and 0.2 % of the size of the scan beside the place the mean squared distance is less than 10 % larger | The lock that holds the motion, by name, in a fit that does not start from this one | A later best-fit that is held without a lock. With one, the weak place was taken over |
| `fits_another_way` | Best-fit of a whole mesh: after half a turn or a quarter about one of the main axes of the part, 300 of the points lie on it with a distance (RMS) at most 10 % larger. Not for an axis about which every turn fits when a turn is locked or weakly held, as on a shaft. On a CAD body this is not tried | Picked points, or something that tells the places apart. Where the start was picked or known, that has decided it | Nothing |
| `covers_part` | Less than 40 % of the reference has a point of the scan within two voxels of the search | Check it, or give the search a hint | Nothing |

- At most 2,000 points are looked at, spread irregularly but always the same ones: every n-th point can hit the same face each time. The direction of the scan in a point comes from its nearest points, 13 of them, or up to 120 where a scan in lines has the next line further away.
- A point of a narrow face seems to look where the broad face beside it does. So it counts only when most of the points around it lie on faces that look elsewhere, too.
- A doubt goes along to whatever takes its place from the alignment: a child, a frame, a comparison, a report. That does not change when an alignment in between is deleted.
- A run whose event has no `doubts` is of an earlier version and is replayed without them.
- `converged_above_best` was said in half of all good fits. New runs say it only when the position passed was better by more than 1 %.

## Measured

Scans made up here, not measured ones: 7 parts (bracket, channel, stair, free-form, box, stepped shaft with its turn locked, plate of 1.5 mm), 3,000 to 30,000 points, 1 to 50 µm of noise. "Wrong" is a point further from its true place than 1.5 % of the size of the part.

**Best-fit from a given place, 1,344 runs.** 55 were refused and 3 did not settle; of the others 994 were right and 292 wrong. All of it can be repeated with `crates/fid-align/tests/doubt_rates.rs`.

| | Runs | `poor_fit` | `fits_another_way` | `weakly_held` | `fit_not_checked` |
|---|---|---|---|---|---|
| Right: whole, with a dent of 0.3 % or a bump of 1 % of the size, a warp of 0.4 %, wear, a hole, one side only, 30 % or a corner of the part | 756 | **0** | 216, all of box and plate | 24 | 49 |
| Right in place, but 5 % of the points belong to something else (a table). The fit is pulled off by up to 1.4 % of the size, so this is meant | 61 | 59 | 2 | 2 | 2 |
| Right although it started further away | 177 | **0** | 51, all of box and plate | 0 | 17 |
| Wrong | 292 | 198 | 67 | 6 | 12 |
| Wrong and no doubt at all | 27 | | | | |

Of those 27, 26 are the shaft, whose turn about its axis was locked because it has no meaning: only that turn is off. The last is a third of the channel plate, which fits perfectly at the other end. Before the try of half a turn there were 82: the box and the plate, which fit perfectly in several places, and the channel plate, whose groove, 1.2 mm deep, is on the wrong side after half a turn, which only 3 to 10 % of the points show.

The 24 weak ones are the thin plate with a warp or a bump that is larger than the distance tried beside the place. The unchecked ones are nearly all the same plate with 3,000 to 8,000 points, which are not close enough together for a sheet of 1.5 mm.

**Dents and bumps** of -0.6 to +0.6 mm, 4 to 12 mm in radius, on a block with a step, 3,000 and 12,000 points, both metrics: all 72 fits end `ok` without a doubt.

**Thin plates** of 1.4 to 1.8 mm, 600 to 6,000 points from above or from all sides, starts up to 1.5 mm off sideways: all 108 fits to a mesh are right to 40 µm. The case of two scans of such a plate that settled 0.3 to 0.6 mm off sideways is one of scan to scan and was not repeated here.

**Search, then best-fit, 210 runs** with 5,000 points, always from the first position of the search, 42 each of whole, with a hole, 30 %, a corner, and with 5 % of foreign points: 11 were refused, 113 right and 86 wrong. **None of the 86 is without a doubt:** 72 have `fits_another_way`, 39 `covers_part`, 24 `poor_fit`, 13 `fit_not_checked`, some several. Of the 39 wrong ones among the scans of a piece every one has `covers_part`. So have 30 of the 34 right ones, because it says what is there and not that the place is wrong. Of the 54 right ones of whole scans and those with a hole none has `poor_fit`.

**Condition number.** Parts with edges 1.4 to 9, a square rod 60 times as long as it is wide 42, both well held. A stepped shaft whose turn only the facets of its mesh hold: 10 with 16 facets, 41 with 64, 57 with 90, 114 with 180, 167 with 256. So the limit of 50 finds a shaft from some 80 facets on. **With fewer it cannot be told from a part that is held,** and its turn is still that of the facets.

## What it cannot see

- A wrong place that fits perfectly. Only the search can show that, and a mark on the part that breaks the symmetry.
- That the search missed the right place. On a piece of a part it often does ([ALN.PRE.FIT](../spec/aln/pre/fit/NODE.md)).
- Whether any limit holds for scans of real parts `[unverified]`: none was available.
