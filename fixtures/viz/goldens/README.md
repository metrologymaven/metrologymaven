# Display reference gate

Run `cargo run -p fid-golden -- check` from the repository root. This explicitly
requires a wgpu software device. The workspace test also verifies the independent
CPU references on platforms without a software device. The CPU reference has
its own crate so `cargo tree -p fid-render-oracle` stays GPU free.

Each row in `paths.toml` selects a scene, shader module and mode. Tolerances
apply independently to the four 8-bit channels. Exclusions are explicit
zero-based row-major indices. IDs must agree exactly outside these pixels.
On failure inspect `target/golden-diffs` for the path report and PNG. Red
marks mismatched IDs, yellow marks colour failures.

To approve an intentional change, update the path description if needed, then run
`cargo run -p fid-golden -- regen --path ID --reason "specific change"`
and commit the changed inputs, PNG and appended changelog entry together.
The log pins PNG bytes, path and mask metadata, and little-endian CPU ID pairs.
The reference images are illustrations from project-authored synthetic data.
