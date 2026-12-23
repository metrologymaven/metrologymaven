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
| **Try other places of the part, and fit each a little** before it is compared | Finds the twins of a box, a flange, a row of ribs, and the right place itself when it is one of them | Some seconds for each fit; no search for a scan that lies anywhere |
| Another status for a doubtful fit | Nobody can overlook it | Every place that takes an alignment would refuse it, also where a person knows better |

## Decision

_Proposed, and built like this,_ after two versions were rejected in review (below). A best-fit has version 1.2.0; events of earlier versions are solved as they were.

**After a fit to a whole mesh has settled,** it tries other places with 150 points: turns of 5 degrees all the way round about the directions of the large faces and the main axes of the part, moves along them by a sixtieth of its size, and every way to put the box of the scan into that of the part. The best 8 of each kind are fitted for some steps with 1,000 points and compared.

- **One that fits clearly better** (less than 0.6 of the distances, RMS), **from a start that nobody chose:** the fit goes there, says so, and names the place that it left in `replaced`. A comparison and a report say it before the figures, because a fault of the part can look like none after that.
- **The same from a start that somebody chose,** a person or an agent, by picked points, known elements, numbers, or by taking one of the positions of a search: the fit stays, and asks. Either the start is the wrong way round, or the part is made differently; the answer says where the two places differ most. `stay` false goes there, `stay` true stays always and counts as a choice for the fits below it, as does a search that was told which way is up. Fits below a chosen place count as chosen.
- **One that fits as well** (at most a tenth more): the fit stays, and says in how many other places the part fits.
- A turn about an axis about which every turn fits is no other place: that is a direction that nothing holds.
- On a CAD body, on chosen faces and on chosen points this is not tried yet, and the answer says so (`other_places_not_tried`). A wrong place that fits well, and a wrong value of a lock, do not show there.
- **With locks** the points are also fitted from there without them. Where they settle clearly better beside the place, the lock holds a wrong value.

**Doubts** are a member `doubts` of the event beside the result, each with a code, its figures, a text, and one of two levels that follows from the code. A first version had one level: 45 % of the right fits had a doubt, and whoever reads three of them for nothing stops reading.

- **Warning:** the part probably lies wrong, or nobody can tell, and the text says what to do. Warnings come first, and only they are in `warnings` of a comparison, a frame or a stamp.
- **Note:** true, and by itself no reason to act. One line, under `notes` of the statement and at the end of what a report says of an alignment.

| Doubt | When | Cleared by |
|---|---|---|
| `poor_fit` | More than 2 % of the points lie on a face that looks more than 30 degrees elsewhere than the scan does there, or more than 20 % are further off than 0.2 % of the size of the scan and 6 times its noise | A later best-fit that was checked and lies well, whatever was locked |
| `better_place` | Another place fits clearly better, and a chosen start, a lock or `stay` kept the fit from it. `poor_fit` is not said then: the question explains it | A later best-fit that found its whole place itself and tried other places |
| `moved_to_better_place` (note, but before the figures) | The fit went to a better place than its first one | Nothing: a fit from there begins where the program has put the scan |
| `lock_holds_beside` | Without the locks the points settle beside the place, by 0.2 % of the size with a mean squared distance 1.1 times smaller, or by 0.05 mm and three times the distances with one 4 times smaller | A later best-fit without the lock |
| `lock_not_shown` | Less than 0.2 % of the points hold what a lock holds, and the part has something that would show it: its ends for a shift, a hole or a groove for a turn | A later best-fit without the lock |
| `held_by_lock` (note) | The same for a turn, and the part has nothing that would show it, or it is a CAD body and nobody looked | The same |
| `symmetric_part` (note) | The part fits in other places as well, and the whole reference, not only what was scanned, looks the same in all of them, to 0.1 % of its size | Nothing |
| `fits_another_way` | The same, and the reference does not look the same, or it is an open mesh | Nothing |
| `far_points` | A group of points is further off than 0.5 % of the size and 12 times the noise: a defect, something on the part, or a wrong place | A later best-fit that found its whole place itself |
| `few_directions` (note) | Fewer than 50 of the points show a direction, but at most 2 % are far off and the tries of other places say nothing against it | A later best-fit that was checked |
| `other_places_not_tried` (note) | A CAD body, chosen faces or chosen points, and no search or fit before it tried them for the same scan and reference | A later best-fit or search that did |
| `fit_not_checked` | Fewer than 50 of the points show a direction, or the alignment was calculated again after its data changed | A later best-fit that was checked |
| `not_judged` (note) | A best-fit or a search of an earlier version, which did not look | A later best-fit that found its whole place itself |
| `weakly_held` | The condition number of [ALN.QA.COND](../spec/aln/qa/cond/NODE.md) is above 50; or less than 0.2 % of the points hold the motion that is held worst; or less than 5 % hold a shift, or a turn with a shift, and a place 0.2 % of the size beside fits as well; for a turn also for the points that hold it | A later best-fit that is held without a lock |
| `few_points_hold` (note) | Less than 5 % of the points hold the motion that is held worst: the walls of one groove, the edges of a sheet. No fault, and worth knowing | The same |
| `covers_part` | A search whose scan covers less than 60 % of the reference | Nothing |
| `can_slide` | Less than 5 % of the points hold a shift, and up to 0.1 % of the size beside the place, but more than 0.05 mm and three times the noise, the scan lies about as well. The motion can be a turn together with a shift; there the points that hold it must not lie worse either. It says along what, if it is a shift, and what not to judge there. It gives no figure, because the tries gave 0.3 mm for a panel that had slid by 1.2. From 0.2 % on it is `weakly_held` | A later best-fit that is held without a lock |
| `part_not_scanned` (note) | The scan of a fit to a whole mesh has points on less than 90 % of it. Gaps of 4 % of the size do not count | A later best-fit that found its whole place itself |
| `other_unit` | The sizes of the scan and the reference differ 25.4, 304.8 or 1000 times, or the scan is 10 times larger, to a fourth of that | The same |
| `points_without_answer` | A CAD body has no nearest place for some of the points, and these lie together, or few points hold some motion | The same |
| `faces_not_scanned` | Of faces that were chosen, those that look one way have points on less than half | A later best-fit that found its whole place itself |

- What a scan shows at a point comes from the points around it, and that is not always its face: they reach round an edge, to the back of a sheet, to the next line of the scan. So it is compared with what the feet of the same points show, not with the normal of the face.
- Two places that fit alike are one when no point differs by more than 1 % of the size: a sheet that can slide a little is in no other place. For one that fits clearly better, 0.05 mm or three times the distances are enough.
- On a CAD body a point whose nearest place is known counts in the fit also where no face gives a normal. One without an answer is left out and counted (`n_without_answer`), and more than one in twenty refuse the fit.
- At most 2,000 points are looked at, spread irregularly but always the same ones.
- A doubt goes along to whatever takes its place from the alignment: a child, a frame, a comparison, a report. That does not change when an alignment in between is deleted. A report names comparisons in a poor or worse place before all figures.
- A best-fit to **chosen faces** finds the points that belong to them itself: those that lie nearer to them than to all other faces. It looks again after each fit until they stay the same.
- `converged_above_best` was said in half of all good fits. New runs say it only when the position passed was better by more than 1 %.

## What the review of the first version showed

The first version tried half and quarter turns about the centre of the surface, compared without a fit, and only warned. Its figures here came from seven parts, and the same parts had been used to choose its limits. A reader with other parts found 23 of 270 wrong fits without a word (a flange 60 degrees off, ribs one pitch off) and 49 of 523 right ones called poor (sheets, scans in lines, small parts with noise). All nine cases that they gave are now a test (`doubt_cases.rs`): seven end in the right place, and two, a scan of a piece and a shaft with a lock, say what is doubtful.

## What the review of the second version showed

A second version went to every place that fits clearly better, also from picked points. On parts with one real fault that breaks a symmetry, a groove on the wrong side for example, it left the true place in 35 of 36 and hid the fault: 2.01 mm became 0.10. With `stay` it called 21 of 22 right places "most likely wrong". So whoever chose the start decides, and the answer is a question. It also missed locks that were 2 mm off on parts of more than 200 mm, because 1 % of the size counted as the same place, and had one level of doubts only. A third reader found that a part was said to look the same when only the corners of its holes had been asked, and that a fit which did not look for other places took back what one before it had found.

## Measured

With `crates/fid-align/tests/doubt_rates.rs` on the twenty parts of `fixtures/aln/parts`, 720 scans of each set, made up: whole, from above, a third, a corner, in lines, with a dent, bent, with a hole, with something foreign on them; 800 to 15,000 points, 5 to 50 µm of noise; every fourth with point to point. "Wrong" is a point further from its true place than 1.2 % of the size of the scan and 6 times the noise. **The limits were chosen with set a. Set b was made before and looked at only after they stood.** Nothing was changed after that but the time it takes.

Measured again on 2026-12-23 at 00a9ed830, with warnings and notes told apart. Points of line scans that hung in the air over holes are no longer among the data, so "in lines" cannot be compared with earlier figures.

| | Set a | Set b |
|---|---|---|
| Right | 586 | 613 |
| of these `poor_fit`, a false alarm | 17 | 11 |
| of these with a warning | 160 | 162 |
| Wrong | 66 | 44 |
| **of these without a warning** | **0** | **0** |
| Turned to where the part looks the same | 21 | 22 |
| Not settled, refused, or nothing scanned | 47 | 41 |

All false `poor_fit` have something foreign on the part. Right fits with a warning, by what was scanned:

| Scan | Set a | Set b |
|---|---|---|
| whole | 1 of 74 | 0 of 74 |
| in lines | 1 of 73 | 2 of 73 |
| with a dent | 3 of 74 | 3 of 74 |
| bent | 1 of 73 | 7 of 73 |
| without a hole | 1 of 72 | 4 of 70 |
| a piece of a corner | 27 of 53 | 11 of 60 |
| a third | 17 of 58 | 11 of 65 |
| something foreign on it | 51 of 51 | 58 of 58 |
| from above only | 58 of 58 | 66 of 66 |

The dented and bent ones of set b are all one bent shell, which was 0.22 to 0.30 mm off, so the warning is right. From above no steep wall is seen, and points were up to 6.7 times the noise off instead of 1.9. Of a piece of a corner nearly all warnings are `fits_another_way`: such a piece fits other corners of the part as well.

By the start, for both sets together:

| Start | Right | Wrong |
|---|---|---|
| near: up to 1.5 degrees and 0.4 % of the size | 345 | 9 |
| rough: up to 8 degrees and 4 % | 334 | 14 |
| turned by 45 to 180 degrees about a direction of the part | 247 | 72 |
| any turn | 273 | 58 |

The last two count the places where the part looks the same as wrong.

**New random cases** of a review's generator with parts of its own, seeds 411 to 417, at 98ab05926, on x86-64. It has a limit of its own for "right", and does not count those between right and wrong.

| Cases | Right | of these with a warning | Wrong | of these without one |
|---|---|---|---|---|
| broad | 197 | 50 | 19 | 0 |
| near symmetries | 122 | 41 | 28 | 0 |
| something foreign, or another state of the part | 64 | 33 | 22 | 0 |
| two of these at once | 47 | 29 | 20 | 0 |
| a wrong lock | 4 | 4 | 75 | 0 |
| a real fault on a near symmetry | 35 | 33 | 8 | 0 |
| the search | 25 | 14 | 5 | 0 |

**Fits to chosen faces,** 240 made-up cases: noise of 5 to 50 µm, an error of 0.1 to 0.5 mm on a face that is not chosen, sheets of 1 to 3 mm, a chosen face that was not scanned or only to a fifth, starts of up to 10 mm and 5 degrees. 234 are right and 6 were refused because nothing holds the part. None is wrong. All 21 fits with a face that was not scanned say so, and 7 of 24 with a fifth of it. Another 240 with random faces: 226 right, 14 refused.

**Condition number.** Parts with edges 1.4 to 9, a square rod 60 times as long as it is wide 42, both well held. A stepped shaft whose turn only the facets of its mesh hold: 10 with 16 facets, 41 with 64, 57 with 90, 114 with 180. So the number finds only finer meshes, and the count of the points that hold the motion finds the others.

## What it cannot see

- A wrong place that fits perfectly and is not among the tries: a piece of a part that starts far from its place. `align.run_prealign` searches for that, and also misses some ([ALN.PRE.FIT](../spec/aln/pre/fit/NODE.md)).
- Whether a better place is the right one. A part that differs much from its reference could fit better turned round; that is what `stay` and `replaced` are for. It did not happen in the runs above that started near.
- Whether any limit holds for scans of real parts `[unverified]`: none was available.
