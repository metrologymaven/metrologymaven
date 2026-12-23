# Inputs of the alignment cases

What a solver has to know to answer a case of the suite `ors-aln`. A change of what an input means needs a new `schema`, because the digest of a suite does not cover this file. Numbers are decimal texts with up to 16 digits. Lengths are in m and angles in rad.

**Result.** Every case asks for the transform `x -> R x + t` that moves measured points to nominal ones: `t_x, t_y, t_z` in m, and the rotation vector `r_x, r_y, r_z` in rad (its direction is the axis, its length the angle, from 0 to pi).

**Directions** (normals, axes, held and measured directions) are rounded. A reader has to give them length 1 first.

**Poses in an input** (`start`, `lock_frame`) have a `rotation_vector` and a `translation`, with the same meaning as in the result.

**Start.** Where an input has a `start`, the solution is the one next to it. In `ors-constrained-bestfit-input/v1` the start is also part of the problem.

## `ors-align-input/v1`

`points`, each with `measured`, `nominal` and the directions `held` in which the moved point has to fit. `label` is only a name.

| Command | Condition |
|---|---|
| `align.run_321@1` | the plane through the three points of the group `primary` becomes Z = 0, with its normal (P2 - P1) x (P3 - P1) along +Z (`primary_axis`); the line through the two of `secondary` becomes Y = 0, with its direction, from the first to the second and seen along Z, along +X (`secondary_axis`); the one of `tertiary` gets X = 0 |
| `align.run_321_iterative@1`, `align.run_rps@1`, `align.run_rps_vector@1` | each point fits exactly in its held directions, six in all |
| `align.run_point_pairs@1` | the smallest sum of squared distances of all pairs; `held` has no meaning here |

## `ors-bestfit-input/v1`

`faces`, each with its `shape` and the `points` that were measured on it. Wanted is the smallest sum of squared distances of the moved points from their faces.

| `type` | Surface | Extent |
|---|---|---|
| `plane` | through `centre`, orthogonal to `normal` | a disc with `radius` about `centre` |
| `cylinder` | `radius` away from the axis through `centre` along `axis` | `half_length` to both sides of `centre` |
| `sphere` | `radius` away from `centre` | all of it |
| `polynomial` | `z = c0 x^2 + c1 x y + c2 y^2 + c3 x^3 + c4 x^2 y + c5 x y^2 + c6 y^3` with `coefficients` = `[c0, ..., c6]` | abs(x) and abs(y) up to `half_size` |

The distance is that from the nearest point of the surface, not one along an axis. `rms` is the root of the sum of squares divided by the number of points.

## `ors-featurefit-input/v1`

`pairs` of a `measured` and a `nominal` feature. Wanted is the smallest sum of squares of all residuals, with the measured feature moved. `L` is the `length` of the pair.

| `type` | Residuals | Number |
|---|---|---|
| `point`, `sphere` | the difference of the positions | 3 |
| `vector_point` | the difference of the positions along the nominal `direction` | 1 |
| `plane` | the difference of the positions along the nominal `direction`; `L` times the components of the measured direction in two directions across the nominal one | 3 |
| `circle` | the difference of the positions; the two angle terms of `plane` | 5 |
| `cylinder` | from the nominal position to the nearest point of the measured axis, in two directions across the nominal axis; the two angle terms of `plane` | 4 |

The two directions across are orthogonal to each other and to the nominal direction. Which ones are taken does not change the sum. No measured direction is opposite to the nominal one. `rms` is the root of the sum of squares divided by the number of residuals, and not of pairs.

## `ors-constrained-bestfit-input/v1`

As `ors-bestfit-input/v1`, with a `weight` for each face, a `lock_frame` and the list `locks`. Wanted is the smallest sum of weight times squared distance. A face with weight 0 does not count.

The pose is `F P F^-1 S`, read from right to left: the start `S`, the lock frame `F` (`x -> R x + t` from the lock frame to the nominal frame), and the motion `P` in the lock frame. `P` turns by `rx` about X, then by `ry` about the fixed Y, then by `rz` about the fixed Z, and then shifts by `(tx, ty, tz)`. A parameter in `locks` is 0.

The result has the six parameters as well, as `d_tx` to `d_rz`. A locked one has to be exactly 0. This is the parameter that the solver held, and not one that is computed back from the transform, which would have rounding errors. `rms` is the root of the weighted sum of squares divided by the sum of the weights of all points.
