# A project of an older program

`p` was written by `fid` built from commit 578b3aa40, before entries had a replay record (D-076): a point set, a circle fit, a part and an undo, each in a session of its own. Synthetic data, CC-BY-4.0. Git keeps no empty folders; the test adds `blobs/tmp`, `kernels` and `tmp`.

Used by `crates/fid-compose/tests/cli.rs`: the point set, the part and the undo are `IDENTICAL` (the new IDs are taken from the events), the fit is `DIVERGENT`: its numbers are the same, but that program did not write `optimum` yet.
