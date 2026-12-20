# Off-screen inspection frames

The input is a CPU `fid_view_state::draw::Scene` with f64 positions in metres,
linear RGB colours and pairs of render ID and primitive index. A closed solid
can also carry its allocated `ClipCap` ID. The `fid_view::draw` and
`fid_view::state` modules re-export these types for command handlers.

* Call `headless::render_projected` with a projected scene graph and its CPU
  geometry to resolve entity and cap IDs from the graph. The manifest uses the
  graph digest. For already resolved geometry, `headless::render_offscreen`
  hashes the input geometry and display attributes directly.
* Use `headless::Renderer` for consecutive frames. It reuses the device, frame
  targets and mesh feature cache. `recover::Display` owns a renderer and retries
  after a device-loss notification using the retained CPU input. Its
  `render_info` reports recovery counts even after all tiers have failed.
* Images are row-major RGBA8 sRGB. The optional ID readback is row-major
  `[u32; 2]`. Row zero is at the top. The manifest hashes just the packed
  colour bytes, without GPU row padding. Neither these images nor display
  caps or exaggerated geometry supply values of record.

Report frames default to eight peeled depth layers. Interactive T0 frames use
bounded K-buffer storage with weighted blending for overflow pixels. Other
tiers and frames exceeding the storage binding limit use weighted blending.
The ID target independently tracks the closest fragment with opacity at
least 0.1. CPU picks use the original f64 vertices.

## Reproduction

Run `cargo run -p fid-golden -- check` to require the software adapter and
compare every registered path with the independent CPU rasterizer. The
[reference gate](../../fixtures/viz/goldens/README.md) documents diagnostics
and the regeneration command. Run `cargo test -p fid-golden --test display
-- --nocapture --test-threads=1` to include the two 120-frame precision runs.

On a registered reference machine run
`cargo test --release -p fid-golden --test display reference_10m_meshlets -- --ignored --nocapture`
for the 10M-triangle case. The reported duration includes host preparation,
upload, culling, shading and readback. Record the adapter and machine ID with
the result. Hardware throughput and recovery budgets remain unverified until
measured on their designated reference profiles.
