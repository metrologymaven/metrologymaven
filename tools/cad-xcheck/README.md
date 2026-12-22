# cad-xcheck

Checks our CAD geometry against [springrep](https://github.com/springcraft-ai/springrep) 2.6.0, a B-rep kernel written by other people. It is a test tool only: its own workspace, its own lock file, never published, never a dependency of a shipped crate ([D-075](../../decisions/D-075-springrep-test-only-geometry-cross-check.md)). CI does not run it.

```sh
cargo run --locked --manifest-path tools/cad-xcheck/Cargo.toml              # about half a minute; --times lists the steps
cargo test --locked --manifest-path tools/cad-xcheck/Cargo.toml             # the reference arithmetic
```

Each kernel is compared with closed form, or with a double-double evaluation of the definition (`src/exact.rs`), not only with the other kernel. Tolerances and their reasons are in `src/report.rs`.

Exit code 0 means that nothing failed except the findings listed in `KNOWN` (`src/report.rs`), and that each of those still fails. When one is fixed the run reports it as stale and exits 1: remove its entry and its tag.

Our STEP writer exports loose geometry, not solids. `src/stepx.rs` therefore adds the topology entities itself around the writer's own points, curves, surfaces and units. When `IO.CAD.STEP.BREP` lands, build bodies from springrep's files in `from_springrep` and compare counts, orientation, seams, poles and mesh volume there.
