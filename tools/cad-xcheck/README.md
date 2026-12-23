# cad-xcheck

Checks our CAD geometry against [springrep](https://github.com/springcraft-ai/springrep) 2.6.0, a B-rep kernel written by other people. It is a test tool only: its own workspace, its own lock file, never published, never a dependency of a shipped crate ([D-075](../../decisions/D-075-springrep-test-only-geometry-cross-check.md)). CI does not run it.

```sh
cargo run --locked --manifest-path tools/cad-xcheck/Cargo.toml              # about half a minute; --times lists the steps
cargo test --locked --manifest-path tools/cad-xcheck/Cargo.toml             # the reference arithmetic
```

Each kernel is compared with closed form, or with a double-double evaluation of the definition (`src/exact.rs`), not only with the other kernel. Tolerances and their reasons are in `src/report.rs`.

Exit code 0 means that nothing failed except the findings listed in `KNOWN` (`src/report.rs`), and that each of those still fails. When one is fixed the run reports it as stale and exits 1: remove its entry and its tag.

Our STEP writer exports loose geometry, not solids. `src/stepx.rs` therefore adds the topology entities itself around the writer's own points, curves, surfaces and units. When `IO.CAD.STEP.BREP` lands, build bodies from springrep's files in `from_springrep` and compare counts, orientation, seams, poles and mesh volume there.

## Results

Runs of 2026-12-22. The numbers are wrong answers of ours over queries, with the largest error; closed form decides. **"0 wrong" holds for the shapes, placements and points that the harness asks, and for nothing else** (see below).

The harness of `a6c04a0eb`, once with the crate sources of `6b2c0c838` for the five files changed up to `69b11e320` (and `69b11e320` for the rest), once with its own:

| Check | Tolerance | Before `6b2c0c838` | After `a6c04a0eb` | springrep |
|---|---|---|---|---|
| flat cones and ball ends: distance | 1e-6 mm | 13 of 2160 wrong, 7.07 mm; 635 more refused | 0 of 2160, 7.1e-15 mm | 0 of 2160 |
| flat cones and ball ends: inside or outside, where stated | exact | 20 of 1455 wrong | 0 of 2018 | 0 of 2160 |
| torus with a window: distance | 1e-6 mm | 388 of 388 wrong, 78.4 mm | 0 of 388, 2.3e-14 mm | 0 of 388 |
| units of springrep's STEP files read by our header reader | exact | 22 of 22 files not read | 0 of 22 | |

The fixes are `caa97e871` (units), `5a3fd6f9f` (cones), `44361b122` (torus), `69b11e320` (ball ends), `e022ca066` and `a6c04a0eb` (refusals).

The harness of the commit that added this paragraph, with the pole and side rules (`pcurve.rs`, `trim.rs`, `one.rs`) of `a6c04a0eb` and with its own:

| Check | Tolerance | Before `a6c04a0eb` | After | springrep |
|---|---|---|---|---|
| special positions: distance | 1e-6 mm | 65 of 3552 wrong, 34 mm; 267 more refused | 0 of 3552, 2.8e-13 mm | 0 of 3552 |
| special positions: inside or outside, where stated | exact | 42 of 3271 wrong | 0 of 3538 | 0 of 3547 |
| within 1e-5 mm of the boundary: distance (O6) | 1e-6 mm | 13 of 1477 wrong, 8.6e-6 mm | 0 of 1488, 1.7e-12 mm | not asked |
| within 1e-5 mm of the boundary: inside or outside, where stated (O6) | exact | 5 of 199 wrong | 0 of 209 | not asked |

*Special positions* are balls, ball ends, slits and half cones whose edges run through the poles of their surfaces, with angles of exactly 0, 30, 90 and 180 degrees, unplaced and at five placements.

Later corrections, with the counts before them:

| Finding | Before | Commit |
|---|---|---|
| O4: a normal was stated at the pole of a rational surface, where there is none | 3 of 6 | `7c2a1f3a8` |
| O5: validation reported a self-intersecting loop on a sound body | 74 of 90 | `1e51855a3` |
| O7: a torus closed both ways was refused | 398 of 398 distances, 2 of 2 meshes | `9ef0000e2`, `8f9206495` |
| O8: refused beside a corner that is a sphere's pole | 1 query | `51c480ea1` |
| O9: refused beside a trimmed B-spline | 3 of 1201 | `39613d8cf` |
| O10, meshes: a pointed cone was not meshed | 2 of 2 meshes | `8f9206495` |

Still open, all listed in `KNOWN` in `src/report.rs`; every run prints their counts:

| Finding | Count |
|---|---|
| O10: no sign beyond a cone's apex (refused by name) | 10 of 10 signs |
| S1: springrep, nearest point on an ellipse beside its major axis | 12 of 81 |
| S2: springrep, mesh leaves the promised chord | 47 of 321036 |

**What this harness did not catch.** These errors were found by independent reviews, not here.

- The ball-end error of `69b11e320`. The message of that commit says that the harness gained such ball ends. It did, but too few of their queries lay on the seam, and that version showed no ball-end error on the old code either. Only the crate test `a_ball_end_with_its_own_axis` did. The queries in the seam's half plane came with `a6c04a0eb`.
- The seam through a pole in `a6c04a0eb`: most of an unplaced ball leaning by 90 degrees was outside itself, while this harness reported 0 wrong. It had asked such balls only at random angles, which never meet the exact ties that the round angles of real files do. The special positions were added for that reason.
- A seam that runs over a cone's apex or a ball's pole and on down the other side (`7f7e7a2f0`): up to 22 mm off with a wrong sign. The harness has no such part.
- Slits that touch another edge passed validation after `1e51855a3` (`a60d6e49d`): the harness asks validation about sound bodies only.
- Faces 5 to 200 nm wide (`6119309cd`): no part here is that thin.
