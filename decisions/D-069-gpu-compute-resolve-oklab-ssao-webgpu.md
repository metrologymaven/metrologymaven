---
id: D-069
title: GPU compute-resolve point splatting, hue-preserving OKLab SSAO, studio GGX shading, and WebGPU workbench parity
status: accepted
raised_by: Wave 3 graphics architecture (VIZ.RENDER.LOD, VIZ.RENDER.SHADE, OUTR.DOCS.GUIDE.SITE)
blocks: []
decide_by: 2026-12-24
updated: 2026-12-24
---

# D-069: GPU compute-resolve point splatting, hue-preserving OKLab SSAO, studio GGX shading, and WebGPU workbench parity

## Question

How should Metrology Maven advance its GPU rendering pipeline (`fid-render`) and static interactive browser workbench (`site/`, under `OUTR.DOCS.GUIDE.SITE`) to 2028+ interactive performance and visual depth perception while preserving strict `C1`/`C2` separation, `fid-shlint` manifest enforcement, `fid-render-oracle` golden-path coverage, cross-adapter compatibility (including software and WebGPU adapters without 64-bit atomics), and CPU oracle verification (`REQ-VIZ.RENDER-011`)?

## Context

In [VIZ.RENDER](../spec/viz/render/NODE.md), `fid-render` already separates deterministic CPU identity projection (`scene`) from GPU presentation passes (`headless`, `lod`, `shade`), and already provides three `PointRasterPath` tiers (`Compute64` with optional `subgroup64` shader dispatch when `Features::SUBGROUP` is available, `TwoPass32`, and `Sprites`), Hi-Z meshlet culling (`shaders/meshlets.wgsl`), four OIT modes (`peel`, `weighted`, `gather`/`k_resolve`, `stochastic`), and OKLab lightness-only Eye-Dome Lighting (`shaders/edl.wgsl`).

Four concrete bottlenecks and capability gaps remain:

1. **Redundant `6N` vertex re-projection in compute point rasterization:** After `compute64`, `subgroup64`, or `TwoPass32` (`depths` + `indices`) resolves the exact winning `(depth, ~index)` per pixel into `winners`, `lod/raster/gpu.rs` still issues an instanced `draw(0..6, 0..N)` call that projects every point a second time in the vertex shader only to discard occluded losers. For `10^7` points, that launches `6 * 10^7` vertex invocations even when only `W * H` pixels can win. In addition, `lod/raster/gpu.rs` and `lod/raster/mod.rs` currently recompile WGSL shader modules and recreate pipelines, scratch textures, visibility buffers, and `FrameTargets` on every `render_points` invocation.
2. **Per-frame meshlet cluster rebuild and serial indirect dispatch:** `headless/pass/culling.rs` recomputes CPU meshlet bounding spheres and normal cones on every frame and loops `draw_indexed_indirect` per meshlet even on adapters capable of `MULTI_DRAW_INDIRECT`.
3. **Lack of screen-space cavity occlusion and metallic microfacet shading for CAD/scan inspection:** `surface.wgsl` provides basic Lambertian fill (`0.35 + 0.65 * max(0., n.z)`), wireframe, simple reflection, zebra, and curvature modes, without depth-derived cavity shading (SSAO) or physically-based microfacet specular response (GGX) for subtle machined surface defects. Standard RGB-multiplicative SSAO darkens saturation and distorts perceptual deviation colourmaps.
4. **Browser workbench 3D viewport ceiling:** The static browser sandbox/workbench in `site/` (under `OUTR.DOCS.GUIDE.SITE` / `OUTR.SITE` — currently 2D SVG Field Guide labs on `main`, extended with Canvas2D 3D viewports in the live-workbench branch) runs both rendering and WASM kernel evaluations on the main UI thread, limiting interactive point counts and UI responsiveness during heavy computations.

## Options

| Option | For | Against |
|---|---|---|
| Keep existing `6N` instanced point draw and main-thread 2D/Canvas2D web workbench | Zero new shaders or pipelines | Leaves 10x–100x point-cloud throughput and GPU-accelerated browser rendering unrealized |
| Require 64-bit GPU atomics (`SHADER_INT64_ATOMIC_MIN_MAX`) and WebGPU exclusively | Single shader path | Breaks WebGPU core (which lacks 64-bit storage atomics), software adapters, and browsers without WebGPU |
| Fullscreen 3-vertex compute-resolve over both `Compute64` and `TwoPass32` visibility buffers + cached GPU resources + hue-preserving OKLab SSAO & GGX + WebGPU workbench with graceful fallback | 10x–100x fewer vertex invocations on all compute tiers; preserves exact deviation hues; zero breakage on software/legacy browsers; 100% `C1`/`C2`/`fid-shlint` compliant | Adds dedicated WGSL entry points/modules that must be manifested in `shaders/manifest.toml`, covered in `fixtures/viz/goldens/paths.toml`, and verified against CPU oracles |

## Decision

Under [D-052](D-052-autonomous-zero-human-bottlenecks.md), adopt the third option on 2026-12-24 across three focused implementation PRs:

### 1. Single-pass compute-resolve point splatting & cached LOD/meshlet GPU resources (`VIZ.RENDER.LOD`, `VIZ.RENDER.SHADE`)

- When `PointRasterPath` is `Compute64` (including its `subgroup64` entry point) or `TwoPass32` and point rendering is in single-pixel non-oriented mode (`!style.oriented && style.size_px <= 1.0`), resolve the visibility buffer `winners` in a single **3-vertex fullscreen pass** (`O(W * H)` fragment invocations instead of `6 * N` instanced vertex invocations). The fragment shader reads the winning `(depth_bits, ~winner_idx)` for each pixel, rejects empty cells (`depth_bits == 0`), writes `@builtin(frag_depth)` under the existing reversed-Z `Greater` test, shades `packed[winner]` identically to `points.wgsl` across `Material::Rgb`, `Material::Stepped`, and `Material::Continuous` (including `excluded`, `isolate`, and `hatch` flags), and emits `(colour, id)`.
- Preserve strict `C2` binding isolation: `Material::Stepped` resolve entry points bind only `packed_bins`, `winners`, `u`, and `palette` (never a scalar `display_values` buffer). Where adapter fragment storage-buffer count or size limits cannot accommodate the `Material::Rgb` or `Material::Continuous` storage buffer, automatically fall back to the instanced visibility-culled quad pass (`splats`, `stepped_visible`, `continuous_visible`).
- Keep instanced visibility-culled quads for oriented surfels (`style.oriented == true`) and multi-pixel splats (`style.size_px > 1.0`), and keep `PointRasterPath::Sprites` for adapters without compute support.
- Introduce a per-`Renderer` `PointPassCache` reusing compiled WGSL modules (`points.wgsl`, `compute64.wgsl`, `subgroup64.wgsl`, `edl.wgsl`, and any compute-resolve shader), compute/render pipelines, `cells` visibility buffer, `Rgba16Float` linear colour scratch target, and `FrameTargets` across frames.
- Cache CPU meshlet cluster bounds (`Cluster` slices) in `fid-render` keyed by full batch-affecting inputs (`mesh.digest()`, `mesh.exaggeration`, `render_id`, `absolute_f32_control`, and batch chunk splits). Opt into `wgpu::Features::MULTI_DRAW_INDIRECT` in `WgpuSource::request` when the adapter exposes it, dispatching `multi_draw_indexed_indirect` when supported and falling back to per-meshlet `draw_indexed_indirect` otherwise.

### 2. Hue-preserving OKLab SSAO & Studio GGX inspection shading (`VIZ.RENDER.SHADE`)

- Add an optional screen-space hemispherical ambient occlusion post-pass (`shaders/ssao.wgsl`) operating on the reversed-Z depth buffer, source linear colour target, and camera/SSAO uniforms with a deterministic low-discrepancy sample kernel. Following the same perceptual-invariance rule as `shaders/edl.wgsl`, SSAO modulates **only OKLab lightness `L`** in linear RGB space (equal subtraction from cube-rooted LMS cone responses `L', M', S'`). Out-of-gamut pixels MUST NOT use component-wise RGB channel clamping (which shifts hue and chroma on saturated LUT colours); instead, out-of-gamut pixels either revert to the unshaded linear colour `c` (matching `shaders/edl.wgsl`) or cap `ΔL` along the constant-hue ray so hue drift stays below `1°` (`VIZ.RENDER.LOD.ATTR`).
- Add an optional physically-based Studio GGX microfacet shading pass/mode (Schlick Fresnel, GGX normal distribution, Smith height-correlated visibility, three-point studio key/rim/fill lighting in linear RGB) for visual inspection of machined metallic and ceramic CAD surfaces, while keeping all existing `MeshDisplayMode` variants and `fid-render-oracle` golden baselines unchanged.

### 3. Native WebGPU browser workbench with Web Worker WASM offload (`OUTR.DOCS.GUIDE.SITE` / `OUTR.SITE`, `site/`)

- This decision applies strictly to the interactive educational/demo browser workbench in `site/` (`OUTR.DOCS.GUIDE.SITE` / `OUTR.SITE`). It is explicitly distinct from the read-only Rust/WASM production viewer specified in `VIZ.WEB` (`fid-viewer-lite`), which remains bound by `REQ-VIZ.WEB-001..003` (shared `fid-render` crate, zero metrology kernel linked, `WebGPU -> WebGL2 -> T3 stills` fallback chain).
- Upgrade the `site/` browser workbench with a native WebGPU 3D inspection viewport supporting reversed-Z depth, GPU-rendered point clouds and deviation meshes, interactive orbit/pan/zoom, and live backend capability reporting (`WebGPU` with automatic `Canvas2D` fallback when `navigator.gpu` or adapter creation is unavailable).
- Offload compute-heavy `fid-guide-wasm` kernel evaluations in the workbench to a **same-origin** static Web Worker `.js` file served under `/guide/` (complying with `site/worker.js` CSP `script-src 'self' 'wasm-unsafe-eval'`, never `blob:` URLs), with clean main-thread fallback when Workers are unavailable.

### 4. Non-negotiable `C1` / `C2` / `fid-shlint` / oracle invariants

- Every WGSL file under `crates/fid-render/shaders/` MUST be registered with exact group/binding/name parity in `crates/fid-render/shaders/manifest.toml`, pass `fid-shlint` (static WGSL front-end parsing via `naga::front::wgsl` plus binding/pass/readback/toolkit linting) with zero errors, and have a corresponding `[[path]]` entry in `fixtures/viz/goldens/paths.toml` so `fid-render-oracle::gate::registry` / `fid-golden` maintains 1:1 coverage.
- All GPU compute passes, SSAO, GGX shading, and WebGPU viewports are strictly presentation-only (determinism class `N` for pixels). No shader or GPU buffer may compute, alter, or read back a value of record, GD&T result, conformance decision, uncertainty, or deviation colour bin (`CONSTITUTION C1/C2`, `REQ-VIZ.RENDER-006`).
- Every new GPU pass MUST include deterministic CPU-reference verification tests (`REQ-VIZ.RENDER-011`) and WGSL validation (`naga::valid` / `wgpu` pipeline tests where an adapter is present) so CI catches shader and parity regressions even on headless machines without a hardware GPU adapter.
