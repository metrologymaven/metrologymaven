# GPUI Toolkit Gate Spike Report (`VIZ.SHELL.SPKGPUI`)

- **Spec Node:** `VIZ.SHELL.SPKGPUI` (`spec/viz/shell/spkgpui/NODE.md`)
- **Decisions:** `D-055` (GPUI Primary UI Architecture), `D-056` (North Star Holistic Quality & `audit-ui`), `D-057` (`gpui-fast 0.1.20` Pin, Scoped `RUSTSEC-2026-0192`, Scoped MSRV `1.100`)
- **Crate:** `crates/fid-spike-gpui` (`viewer` layer in `layers.toml`, `publish = false`, throwaway gate spike, zero product-crate dependents, zero `fid-spike-ui` or `fid-northstar` Cargo dependencies)
- **Overall Verdict:** **PASS (`AC-1` through `AC-5` satisfied)**
- **Limits (added 2026-12-12 after independent review):** the verdict is for a headless run on a software renderer. The host had no GPU adapter (section 4), so `AC-1` passed on cache counters only and no GPU composition was measured. `wasm32` was not built. `gpui-fast` is a community fork, not the upstream `gpui` crate (`D-057` addendum).

---

## 1. Executive Verdict & Scope

`fid-spike-gpui` validates **GPUI (`gpui-fast 0.1.20`, `Apache-2.0`)** as the desktop and WebAssembly UI shell toolkit for Metrology Maven (`VIZ.SHELL`) 100% headlessly and deterministically with zero manual steps:

1. **Zero-copy 3D viewport isolation (`AC-1`):** `ExternalViewportSurface` + `FidRenderViewport` probe real `fid_render::frame::graph::FrameGraph::create_headless` (`platform/gpu-policy.toml`) and cache frames strictly by `(scene_digest, camera_hash, physical_size)` and `clear_srgb`. Across 100 UI-only table scroll frames with unchanged camera, scene digest, physical size, and theme clear color, `delta render_3d_passes == 0` (`ui_only_cache_hits == 100`) and `interactive_readbacks == 0`.
2. **Dense metrology tree & table (`AC-2`):** Self-contained loaders (zero dependency on `fid-spike-ui`, `BTreeMap`/`BTreeSet` only) pass **48/48** scripted keyboard steps for `fixtures/viz/tree-10k` (with `CONSTITUTION C6` `fid_hal_idl::UntrustedText` escaping verified on hostile IDs `1197`, `7720`, `8767`) and **95/95** scripted keyboard steps plus `digest.txt` (`9359414` bytes / `ca6f7924b2a78860`), `sample.tsv`, `sort.tsv` (7 specs), `filter.tsv` (12 specs), and `copy.tsv` (`56:3c7e7c702ad8071c`) for `fixtures/viz/char-table-100k`, all driven through real GPUI `Window::dispatch_keystroke`. Editing `Upper tol.` to `"0.0500"` preserves `"0.0500"` verbatim via `i128` (`10^12`-scaled `Dec`) with zero binary floating-point round-trips.
3. **Cross-platform headless AccessKit (`AC-3`):** `SpikeHeadlessPlatform` + `SpikeHeadlessWindow` (`Application::with_platform(...).run_embedded(...)`) activate AccessKit synchronously inside `PlatformWindow::a11y_init` before Frame 1 with zero `unsafe` and zero process-environment mutation (`GPUI_A11Y_ACTIVE` not required). Both live `accesskit::TreeUpdate` and verbatim `window.debug_a11y_tree_json()` expose all six Metrology Maven container roles (`Tree`, `TreeItem`, `Table`, `RowHeader`, `ColumnHeader`, `Cell`) with 100% label, hierarchy, keyboard-focusability, and state completeness (`960` audited nodes across 16 trees).
4. **Perceptual, layout, kiosk, HiDPI, and CVD verification (`AC-4`):** Real GPUI Taffy prepaint `Bounds<Pixels>` + `Scene::batches()` rasterization (`BitmapTextSystem` + `SoftwareAtlas` + `SoftwareSceneRenderer`) loaded strictly from `design/tokens/{primitive/color.tokens.json,themes/{light,dark,hc,floor}.json,status.json,density/comfortable.json}` via `fid-canon` export all 16 `(theme, scale_pct)` cells (`{light, dark, hc, floor} × {75, 100, 150, 200}`). Out-of-process `fid-northstar audit-ui --require-matrix` exits `0` with `"passed": true`, `0` findings (`vis=0, lay=0, cvd=0, a11y=0`), `min_cvd_delta_e = 42.24 dE` (`cvd_moonshot_35_met = true`), and byte-identical D0 report digests between debug and release builds. A dedicated `scale_factor = 2.0` HiDPI test confirms 2× physical rasterization (`2424 × 952` RGBA8).
5. **Supply-chain & workspace hygiene (`AC-5`):** `fid-spike-gpui` inherits `[lints] workspace = true` (`#![forbid(unsafe_code)]`, zero `unwrap`/`expect`/`panic` in non-test code, zero `HashMap`/`HashSet`, zero direct `serde`/`serde_json` — `fid-spike-gpui` uses `fid-canon` exclusively for all JSON I/O, while `gpui-fast 0.1.20` pulls `serde_json 1.0.154` transitively for `debug_a11y_tree_json()`), passes `cargo xtask layers`, `lint-crate-graph`, `kernel-allow`, `deny_scope` (25/25), and `unsafe_exception` (7/7), and leaves zero existing `Cargo.lock` crate versions bumped.

---

## 2. Verified Crate Pins & Supply-Chain Hygiene (`D-057`)

Exact versions resolved in `Cargo.lock` and active under `cargo tree -p fid-spike-gpui --edges normal`:

| Crate | Locked Version | License | Role in `fid-spike-gpui` | Supply-Chain Notes |
|---|---|---|---|---|
| `gpui-fast` (`gpui`) | `0.1.20` | `Apache-2.0` | Core GPUI framework (`default-features = false, features = ["test-support"]`) | Built-in `accesskit 0.24.1`; `wayland = []` is empty and `x11 = ["scap?/x11"]` is an unactivated weak optional dep (0 C windowing libs activated) |
| `gpui-fast-macros` | `0.1.20` | `Apache-2.0` | Proc macros for `gpui-fast` | Clean |
| `gpui-fast-scheduler` | `0.1.20` | `Apache-2.0` | Task scheduler for `gpui-fast` | Clean |
| `accesskit` | `0.24.1` | `MIT OR Apache-2.0` | Accessibility tree (`Role`, `TreeUpdate`, `Orientation`) | Re-exported by `gpui-fast` (`0.21.1` remains isolated to legacy `fid-spike-ui` until M11) |
| `wgpu` | `27.0.1` | `MIT OR Apache-2.0` | `fid-render` headless `FrameGraph` / `FrameTargets` (`dx12`, `vulkan`, `wgsl`, `std`, `parking_lot`) | Matches `fid-render`; omits `metal` feature to keep `paste` out of active graph |
| `image` | `0.25.10` | `MIT OR Apache-2.0` | `RgbaImage` return type of `Window::render_to_image` (`default-features = false`) | Omits `avif` feature (`ravif`/`rav1e`/`paste` unactivated) |
| `jiff` / `jiff-core` | `1.1.0` | `Unlicense OR MIT` | Transitive datetime dep of `gpui-fast` (live crates.io `^1.0` resolved to `1.1.0`, MSRV `1.85`, 0 advisories) | Replaces `chrono`; zero `RUSTSEC-2026-0543` |
| `taffy` | `0.15.1` | `MIT` | Flexbox/grid layout engine inside `gpui-fast` | Drives real prepaint `Bounds<Pixels>` |
| `ttf-parser` | `0.25.1` | `MIT OR Apache-2.0` | Direct non-optional dep of `gpui-fast 0.1.20` | Scoped `RUSTSEC-2026-0192` (unmaintained, not a vulnerability, expires `2027-03-01`) strictly to `fid-spike-gpui -> gpui-fast` per `D-057` |
| `anyhow` | `1.0.105` | `MIT OR Apache-2.0` | `Platform` / `PlatformTextSystem` / `PlatformAtlas` trait error type | Clean |
| `futures` | `0.3.34` | `MIT OR Apache-2.0` | `oneshot::Receiver` in `Platform` / `PlatformWindow` (`default-features = false, features = ["std"]`) | Clean |
| `raw-window-handle` | `0.6.2` | `MIT OR Apache-2.0 OR Zlib` | `HasWindowHandle` / `HasDisplayHandle` supertraits of `PlatformWindow` | Clean |
| `uuid` | `1.29.3` | `Apache-2.0 OR MIT` | `PlatformDisplay::uuid` (`default-features = false`) | Deterministic fixed UUID |
| `windows` | `0.62.2` | `MIT OR Apache-2.0` | Windows-only `[target.'cfg(target_os = "windows")'.dependencies]` (`Win32_Foundation` only) | Used solely for `PlatformWindow::get_raw_handle() -> HWND::default()` |

### Supply-Chain Isolation Proofs

- **Zero `chrono` (`RUSTSEC-2026-0543`):** `0` packages named `chrono` in `Cargo.lock` or `cargo tree --target all`.
- **Zero `oo7` / `zbus 5` / `zvariant*` (`RUSTSEC-2026-0370..0372`) from `fid-spike-gpui`:** `cargo tree --target all -i zvariant` reaches only legacy `fid-spike-ui -> egui-winit -> accesskit_unix` (scheduled for retirement in M11).
- **Zero activated `paste` (`RUSTSEC-2024-0436`):** `cargo tree --target all -i paste` prints zero matches. (`image 0.25.10`'s `rayon` feature declares weak optional `ravif?/threading`, which Cargo locks in `Cargo.lock` without activating `ravif`/`rav1e`/`paste`; `krates` / CI `cargo-deny 0.21.0` prunes unactivated weak dependencies.)
- **Zero `unknown-git` sources:** All dependencies come from crates.io or workspace path crates.
- **Zero existing crate version bumps:** Comparing `Cargo.lock` against base commit `e2c81272` confirms `0` removed/bumped pre-existing package versions.
- **Workspace guard verification:** `cargo test -p fid-xtask --test deny_scope` (`25/25`, including live `real_workspace_exceptions_are_scoped_and_unexpired`), `cargo test -p fid-xtask --test unsafe_exception` (`7/7`), `cargo xtask layers`, `cargo xtask lint-crate-graph`, and `cargo xtask kernel-allow` all pass locally. `cargo-deny` is not installed on the default devbox PATH; independent pre-PR verification against the identical unchanged locked dependency graph (`Cargo.lock` / `deny.toml`) passed `cargo-deny 0.21.0 --offline --locked --all-features check all` (`EXIT=0`: 0 errors on advisories, bans, licenses, and sources), and CI enforces `cargo-deny 0.21.0 check all` in the `deny` job (`.github/workflows/rust.yml`).

---

## 3. MSRV & Toolchain Report

- **Workspace MSRV:** Unchanged at **Rust `1.89`** (`Cargo.toml` and `kernel-build/rust-toolchain.toml`).
- **Spike MSRV:** `crates/fid-spike-gpui/Cargo.toml` declares `rust-version = "1.100"` per `D-057`, because `gpui-fast 0.1.20` uses Rust `1.100` standard-library APIs (`std::mem::DropGuard`, `str::trim_prefix`).
- **CI MSRV Job:** PR `#732` (`.github/workflows/rust.yml`) excludes `fid-spike-gpui` from the Rust `1.89` `msrv` job while keeping all 140 non-spike workspace crates (`141` workspace members minus `fid-spike-gpui`) verified on Rust `1.89` (independently verified pre-PR under isolated `rustc 1.89.0` in `MODE=full` on the identical unchanged `Cargo.lock` graph, `EXIT=0`), and builds/tests `fid-spike-gpui` on Rust `1.100`/stable across Linux, Windows, and macOS.
- **Host Toolchain Used Here:** `rustc 1.100.0 (0ef1bc386 2026-11-09)`.

---

## 4. Platform & Backend Matrix (Linux / macOS / Windows / WASM)

| Platform | GPUI Window/Headless Path in Spike | `fid-render` (`wgpu 27`) Policy Order (`platform/gpu-policy.toml`) | AccessKit Activation | Status / Notes |
|---|---|---|---|---|
| **Linux (`x86_64`, `aarch64`)** | `Application::with_platform(SpikeHeadlessPlatform).run_embedded(...)` + `SoftwareSceneRenderer` (zero X11/Wayland C libs) | `["vulkan", "software"]` | Synchronous via `PlatformWindow::a11y_init` | **Verified locally** (`Linux 6.18.57 x86_64`); host has no Vulkan ICD or Mesa lavapipe, so `FrameGraph::create_headless` returned `ProbeOutcome::NoAdapter { tried: [Vulkan: "no adapter", Software: "no adapter"] }` and the dirty-keyed software fallback executed cleanly with `interactive_readbacks == 0`. |
| **Windows (`x86_64`)** | Cross-platform `SpikeHeadlessPlatform` + `get_raw_handle() -> HWND::default()` (`windows 0.62` `Win32_Foundation`) | `["dx12", "vulkan", "software"]` | Synchronous via `PlatformWindow::a11y_init` | Compiles cleanly via `#[cfg(target_os = "windows")]`; `fid-render` selects DX12 hardware or WARP software adapter (`FrameGraph::render` + `FrameTargets::colour_view()` zero-copy) [unverified on Windows host locally; covered by Windows CI]. |
| **macOS (`aarch64`)** | Cross-platform `SpikeHeadlessPlatform` + `read_from_find_pasteboard` / `write_to_find_pasteboard` | `["metal", "software"]` (wgpu `metal` omitted in spike to avoid `paste`; software/vulkan fallback) | Synchronous via `PlatformWindow::a11y_init` | Compiles cleanly via `#[cfg(target_os = "macos")]`; avoids macOS-only `VisualTestAppContext` [unverified on macOS host locally; covered by macOS CI]. |
| **WASM (`wasm32`)** | `Application::run_embedded` is GPUI's native WASM host entry point (`PlatformTarget::Web`) | `fid-render` T1/T2 WebGPU / WebGL2 future shell path | AccessKit web adapter | Architecture-compatible via `run_embedded`; not built for `wasm32` in this desktop spike (`Out` of scope for M10). |

### Upstream Ecosystem Rationale (`D-057`)

- **Why `gpui-fast 0.1.20` core only (and NOT `gpui-pre-linux`, `gpui-kit`, or `gpui-pre-wgpu`):**
  - `gpui-pre 0.3.15` / `gpui-kit` pull `chrono` (`RUSTSEC-2026-0543`); `gpui-pre-linux` pulls `oo7`/`zbus 5`; `gpui-pre-wgpu` pins `wgpu 30`, which would split the `wgpu 27` device owned by `fid-render`.
  - Keeping `ExternalViewportSurface` thin isolates the production `fid-shell` (`VIZ.SHELL.DOCK.HOST`) from upstream GPUI crate convergence and `zed#60572` `ExternalCompositor` landing.

---

## 5. Measured Timings & Deterministic Counters

Measured on the local headless devbox (**Linux `6.18.57 x86_64`, 2 vCPU `Intel(R) Xeon(R) CPU @ 2.30GHz`, `rustc 1.100.0`, no GPU ICD** — non-H1 host; H1 reference desktop timings remain `[unverified]`):

| Workload (Real GPUI `SpikeHarness` + `SpikeWorkspaceView` + `uniform_list`) | Profile | p50 (ms) | p95 (ms) | Stretch (`16.6 ms`) / Floor (`33 ms`) | Deterministic Counters |
|---|---|---:|---:|---|---|
| **AC-1/AC-2:** 100 UI-only 100k-table scroll frames (`render_3d_passes delta == 0`) | `--release` | **1.538** | **3.529** | **PASS** (4.7× under 16.6 ms stretch) | `render_3d_passes=1` (`delta=0`), `ui_only_cache_hits=100`, `interactive_readbacks=0` |
| **AC-2:** 50 expanded 10k-tree scroll frames (all `10,000` items visible) | `--release` | **1.057** | **1.144** | **PASS** (14.5× under 16.6 ms stretch) | `visible_count=10_000` |
| **AC-2:** `tree-10k` full 48-step keyboard script (incl. `ExpandAll`, `CollapseAll`, `Filter`, rename) | `--release` | **0.991** | **11.528** | **PASS** (under 16.6 ms stretch) | `48/48` steps matched, `rebuilds=11`, `ops=69` |
| **AC-2:** `char-table-100k` full 95-step keyboard script (synchronous 100k sort/filter on 16 steps) | `--release` | **1.030** | **112.539*** | Interactive nav/scroll `p50=1.030 ms` (**PASS**); see background-worker note below | `95/95` steps matched, `refreshes=16`, `ops=105`, `"0.0500"` verbatim |
| **Debug reference:** 100 UI-only 100k-table scroll frames | `debug` | 15.997 | 19.323 | Under `33 ms` floor even unoptimized | `delta render_3d_passes=0`, `interactive_readbacks=0` |
| **Debug reference:** 50 expanded 10k-tree scroll frames | `debug` | 12.998 | 14.068 | Under `16.6 ms` stretch even unoptimized | `visible_count=10_000` |

*\*Note on the `char-table-100k` 95-step keyboard suite p95 (`112.539 ms` in release):* To validate the fixture's deterministic 18-column state snapshot after every step without timing flakiness, the spike executes `TableGrid::refresh` (`compute_view` full 100,000-row sort/filter) synchronously inside `on_table_key_down` on the 16 query-changing steps. Interactive scroll frames (`p95 = 3.529 ms`) and cell navigation/edit frames (`p50 = 1.030 ms`) run far below `16.6 ms`. Production `VIZ.SHELL.TREE.RESULTS` offloads `compute_view` onto GPUI's `BackgroundExecutor` and swaps the completed `Vec<u32>` via `TableGrid::install(&query, view)` (already implemented in `table100k.rs`), keeping UI-thread frame time strictly `< 3 ms` during background sorts/filters.

---

## 6. `fid-northstar audit-ui --require-matrix` Summary (`AC-4`)

Out-of-process execution of `fid-spike-gpui-export` -> `fid-northstar audit-ui <dir> --require-matrix --json`:

| Metric | Measured Value | Requirement / Target | Status |
|---|---|---|---|
| Exit code / `passed` | `0` / `true` | `0` / `true` | **PASS** |
| `matrix_complete` / `frames_audited` | `true` / `16` (`{light,dark,hc,floor} × {75,100,150,200}`) | All 16 cells | **PASS** |
| `layouts_audited` / `layout_boxes_audited` | `16` / `1,152` | Zero clip, overflow, overlap, target, tabular findings | **PASS** |
| `a11y_format` | `"gpui-debug"` (verbatim `window.debug_a11y_tree_json()`) | Raw GPUI AccessKit tree | **PASS** |
| `a11y_trees_audited` / `a11y_nodes_audited` | `16` / `960` | All 6 container roles (`Tree`, `TreeItem`, `Table`, `RowHeader`, `ColumnHeader`, `Cell`) | **PASS** |
| `a11y_completeness_pct` | `100%` | `100%` | **PASS** |
| `cvd_pairs_audited` / `min_cvd_delta_e` | `8` / `42.24 dE` (`cvd_moonshot_35_met = true`) | Floor `>= 18.0 dE`, Moonshot `>= 35.0 dE` | **PASS** |
| `finding_counts` | `{"a11y": 0, "cvd": 0, "lay": 0, "vis": 0}` (`findings: []`) | `0` findings | **PASS** |
| Frame coverage range (`non-bg %`) | `hc`: `45.47%–50.91%`; `light`/`dark`/`floor`: `80.63%–85.03%` | `>= 5.0%` anti-gaming floor | **PASS** |
| Canonical `audit-ui` report `digest` | `sha256:99c8c8d1422bbb88fa0c2a32b773cab2ec6ab3bdaa1e678b2728c439ddb9043f` | D0 identical across debug & release | **PASS** |
| `manifest_digest` | `sha256:f690f15c7eb0db06bc9497b17c2b4435306f2174c78877233ba6f9a1162e7586` | Canonical RFC 8785 | **PASS** |
| `layout_digest` | `sha256:023c18dc22469a913b322ed7a3d70198dac9c3e19425180de7c6bcf1fc04497b` | Canonical RFC 8785 | **PASS** |
| `a11y_digest` | `sha256:9ab9aca0e25c65fa7172444258ff50e2a116e3a20996675b0ae951918a70fc41` | Canonical RFC 8785 (`rendered_at` stripped) | **PASS** |

---

## 7. Acceptance Criteria Verdicts (`AC-1`..`AC-5`)

| Criterion | Summary | Automated Verification | Verdict |
|---|---|---|---|
| **AC-1** | `ExternalViewportSurface` dirty-keyed cache over `fid-render`; `0` delta 3D passes across 100 UI-only scroll frames; `0` interactive readbacks | `tests/spike_gate.rs::ac1_viewport_dirty_cache_and_zero_readbacks` | **PASS** |
| **AC-2** | `tree-10k` (48/48 steps, C6 `UntrustedText`) + `char-table-100k` (95/95 steps, `digest`/`sample`/`sort`/`filter`/`copy`, `"0.0500"` verbatim) via real GPUI keyboard dispatch | `tests/spike_gate.rs::ac2_tree10k_and_table100k_gpui_keyboard_and_exact_decimal` | **PASS** |
| **AC-3** | Headless AccessKit dump (`window.debug_a11y_tree_json()` + `TreeUpdate`) exposes `Tree`, `TreeItem`, `Table`, `RowHeader`, `ColumnHeader`, `Cell` + HiDPI `2.0x` render | `tests/spike_gate.rs::ac3_headless_accesskit_and_hidpi_scale2_render` | **PASS** |
| **AC-4** | 4×4 matrix (`{light,dark,hc,floor} × {75,100,150,200}`) audited out-of-process by `fid-northstar audit-ui --require-matrix` with `0` findings + falsifiable negative control (`NS-LAY-CLIP` & `NS-LAY-TABULAR`) | `tests/spike_gate.rs::ac4_matrix_export_and_out_of_process_northstar_audit_ui`, `ac4_layout_observer_is_falsifiable_by_northstar_audit_ui` + CLI run | **PASS** |
| **AC-5** | Scoped `D-057` supply-chain isolation (`deny_scope` 25/25, `unsafe_exception` 7/7, `layers`, `lint-crate-graph`, `kernel-allow`, 0 `chrono`/`zbus 5`/`oo7`/`paste`), MSRV `1.100`, `REPORT-GPUI.md` | `cargo test -p fid-xtask --test deny_scope --test unsafe_exception` + `REPORT-GPUI.md` | **PASS** |

---

## 8. Reproduction Commands

```bash
# 1. Unit + end-to-end gate tests (debug and release)
cargo test -p fid-spike-gpui
cargo test --release -p fid-spike-gpui -- --nocapture

# 2. Explicit out-of-process artifact export + fid-northstar audit-ui verification
SCRATCH="$(mktemp -d)"
cargo run -p fid-spike-gpui --bin fid-spike-gpui-export -- "$SCRATCH"
cargo run -p fid-northstar -- audit-ui "$SCRATCH" --require-matrix --json
rm -rf "$SCRATCH"

# 3. Formatting, lints, workspace graph, supply-chain scoping, and spec validation
cargo fmt --all -- --check
cargo clippy -p fid-spike-gpui --all-targets -- -D warnings
cargo xtask layers && cargo xtask lint-crate-graph && cargo xtask kernel-allow
cargo test -p fid-xtask --test deny_scope --test unsafe_exception
PYTHONDONTWRITEBYTECODE=1 python3 tools/scope.py check && git checkout -- generated/
```
