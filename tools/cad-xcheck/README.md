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

The same harness (`a6c04a0eb`) was run on 2026-12-22 against the crate sources of two commits. "Before" is `6b2c0c838` for the five source files changed up to `69b11e320` and `69b11e320` for the rest; "after" is `a6c04a0eb`. "Before" exits 1, "after" exits 0. Numbers are wrong answers of ours over queries, with the largest error; closed form decides.

| Check | Tolerance | Before `6b2c0c838` | After `a6c04a0eb` | springrep |
|---|---|---|---|---|
| flat cones and ball ends: distance | 1e-6 mm | 13 of 2160 wrong, 7.07 mm; 635 more refused | 0 of 2160, 7.1e-15 mm | 0 of 2160 |
| flat cones and ball ends: inside or outside, where stated | exact | 20 of 1455 wrong | 0 of 2018 | 0 of 2160 |
| torus with a window: distance | 1e-6 mm | 388 of 388 wrong, 78.4 mm | 0 of 388, 2.3e-14 mm | 0 of 388 |
| units of springrep's STEP files read by our header reader | exact | 22 of 22 files not read | 0 of 22 | |

The fixes are `caa97e871` (units), `5a3fd6f9f` (cones), `44361b122` (torus), `69b11e320` (ball ends), `e022ca066` and `a6c04a0eb` (refusals).

**What this harness did not catch.** The ball-end error of `69b11e320` was found by an independent review, not here. The message of that commit says that the harness gained such ball ends. It did, but too few of their queries lay on the seam, and that version showed no ball-end error on the old code either. Only the crate test `a_ball_end_with_its_own_axis` did. The queries in the seam's half plane came with `a6c04a0eb`.

Findings still open are the entries of `KNOWN` in `src/report.rs`; every run prints their counts.
