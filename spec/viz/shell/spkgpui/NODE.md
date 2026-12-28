---
id: VIZ.SHELL.SPKGPUI
title: Toolkit spike - GPUI shell, zero-copy wgpu viewport and headless a11y gate
level: 3
parent: VIZ.SHELL
kind: task
status: leaf
phase: P1a
size: M
owners: []
claimed_by:
satisfies: [REQ-VIZ.SHELL-003, REQ-VIZ.SHELL-004, REQ-VIZ.SHELL-006, REQ-VIZ.SHELL-007, REQ-VIZ.SHELL-009]
covers: []
depends_on: [VIZ.RENDER.FRAME.GRAPH]
uses_artifacts: [PLAT.HW.SUITE.NSTAR, UX.TOKENS.COLOR, UX.SYSTEM.PKG]
side_effect: R0
determinism: N
cli: []
mcp: []
journal: []
updated: 2026-12-28
---

# VIZ.SHELL.SPKGPUI: Toolkit spike - GPUI shell, zero-copy wgpu viewport and headless a11y gate

## Purpose

The `D-055` gate spike that validates **GPUI** (`Apache-2.0`) as the primary desktop and WebAssembly UI shell framework for `VIZ.SHELL` before implementing `VIZ.SHELL.DOCK.HOST`. It proves—100 % automatically in headless CI with zero manual steps (`D-052`, `D-056`)—that GPUI satisfies Metrology Maven's 3D `wgpu` zero-copy viewport embedding contract (`ExternalViewportSurface`), AccessKit container roles, dense data-table and 10k-tree latency, perceptual readability across themes and scales, and `deny.toml` supply-chain hygiene.

**Retirement provenance (`D-072`):** This throwaway gate spike was completed in PR `#734` (`crates/fid-spike-gpui`, `REPORT-GPUI.md`) and is now archived/retired under `D-072` in favor of the production Rust `1.89` crates `fid-shell`, `fid-desktop-host`, and `fid-desktop` (`D-070`), clearing `built_in:`/`built_pr:` so `crates/fid-spike-gpui` and `RUSTSEC-2026-0192` can be removed cleanly from the workspace.

## Scope

**In:** isolated throwaway spike crate `fid-spike-gpui` (`viewer` layer, never linked by product crates, and **never** depending on `fid-spike-ui` so `deny_scope` remains cleanly isolated) proving:
1. `ExternalViewportSurface` embedding of a `fid-render` `wgpu` viewport texture with dirty-driven caching (zero 3D render passes during idle UI interaction);
2. Virtualised 10⁴-item element tree (`fixtures/viz/tree-10k`) and 10⁵-row × 14-column characteristic table (`fixtures/viz/char-table-100k`) loaded directly from the fixture generators with exact decimal string preservation, frozen columns, tabular numerals, and full keyboard navigation;
3. Automated headless AccessKit assertions (`Tree`, `Table`, `RowHeader`, `ColumnHeader`, role/name/state);
4. Headless rendered RGBA and layout-tree artifact export audited out-of-process by the `fid-northstar` CLI (`D-056`: pixel APCA/WCAG contrast across themes and 75 %–200 % scales, zero clipping/overlap, colorblind separability);
5. `cargo deny check` licence/advisory audit (zero `unknown-git`, zero new advisory ignores outside `D-057`'s scoped `RUSTSEC-2026-0192` `ttf-parser` path via `fid-spike-gpui -> gpui-fast`, zero `RUSTSEC-2026-0370..0372` / `zbus 5` / `oo7` / `chrono` reachability, enforced by `cargo test -p fid-xtask --test deny_scope`) and explicit MSRV report (`rust-version = "1.100"` per `D-057`) written to `crates/fid-spike-gpui/REPORT-GPUI.md`.
**Out:** production docking shell (`VIZ.SHELL.DOCK.HOST`), production panels (`VIZ.SHELL.TREE`, `VIZ.INBOX`), 200-block print report canvas (`VIZ.SHELL.SPKVELLO`, `fixtures/viz/report-canvas-200`), retiring `fid-spike-ui` / `D-044` (performed in a dedicated follow-up cleanup PR after this spike passes).

## Requirements

- **REQ-VIZ.SHELL.SPKGPUI-001** When the spike embeds a `fid-render` `wgpu` viewport via `ExternalViewportSurface` and receives UI-only scroll or filter events while camera and scene digest stay unchanged, the spike shall execute zero 3D render passes and zero per-frame GPU-to-CPU readbacks on the interactive presentation path.
- **REQ-VIZ.SHELL.SPKGPUI-002** When the spike loads `fixtures/viz/tree-10k` and `fixtures/viz/char-table-100k`, the spike shall support keyboard-only navigation, sorting, filtering, and exact decimal cell editing without binary floating-point round trips, recording p95 frame time and deterministic layout/operation counters against the 16.6 ms stretch / 33 ms floor budget [unverified].
- **REQ-VIZ.SHELL.SPKGPUI-003** When the headless accessibility test inspects the GPUI widget tree, the spike shall expose AccessKit `Tree`, `Table`, `RowHeader`, and `ColumnHeader` container roles with non-empty accessible names and states across all tested platforms.
- **REQ-VIZ.SHELL.SPKGPUI-004** When the spike exports headless RGBA frames and layout trees across `light`, `dark`, `high-contrast`, and `shop-floor` themes at 75 %–200 % scale, the exported artifacts shall pass out-of-process `fid-northstar` (`D-056`) pixel contrast, zero-clipping, zero-overlap, and colorblind-separability checks.
- **REQ-VIZ.SHELL.SPKGPUI-005** When audited with `cargo deny check` across all targets and features and `cargo test -p fid-xtask --test deny_scope`, the spike shall pass with zero `unknown-git` sources, zero licence violations, zero `RUSTSEC-2026-0370..0372` / `zbus 5` / `oo7` / `chrono` reachability, and zero advisory ignores outside `D-057`'s scoped `RUSTSEC-2026-0192` (`ttf-parser`, unmaintained, expires `2027-03-01`) while publishing `REPORT-GPUI.md` with crate versions, MSRV (`1.100` per `D-057`), backend matrix (Linux/macOS/Windows/WASM), and pass/fail verdicts per criterion.

## Acceptance criteria

- **AC-1** Given a `fid-render` offscreen viewport mounted through `ExternalViewportSurface`, when 100 UI-only table scroll frames run with unchanged camera and scene digest, then `render_3d_passes == 0` and interactive presentation performs zero GPU-to-CPU readbacks.
- **AC-2** Given `fixtures/viz/tree-10k` and `fixtures/viz/char-table-100k`, when the scripted keyboard sequence executes headlessly, then every operation succeeds without pointer input and editing a cell to `"0.0500"` preserves `"0.0500"` verbatim.
- **AC-3** Given the headless GPUI test context, when the AccessKit tree snapshot is dumped, then `Tree`, `Table`, `RowHeader`, and `ColumnHeader` roles are present with valid names and states.
- **AC-4** Given headless RGBA and layout-tree artifacts exported at 75 %, 100 %, 150 %, and 200 % scale across all four themes, when audited out-of-process by the `fid-northstar` CLI, then contrast, clipping, overlap, and CVD invariants report zero findings.
- **AC-5** Given `cargo deny check` across all targets and features, then zero licence or advisory violations appear outside scoped `D-044`/`D-057` entries (zero `zvariant`/`zbus_names`/`zvariant_derive`/`chrono` reachability from `fid-spike-gpui`; `RUSTSEC-2026-0192` `ttf-parser` reachable only via `fid-spike-gpui -> gpui-fast`), `cargo test -p fid-xtask --test deny_scope` passes, and `REPORT-GPUI.md` documents the verified crate pin and MSRV (`1.100` per `D-057`).

## Design

- **Registry command(s):** none (throwaway toolkit gate spike).
- **Data structures:** `trait ExternalViewportSurface` (shared-device `wgpu::TextureView` presentation + explicit offscreen capture handle for headless testing); `PanelUi` prototype facade; self-contained fixture loaders reading `fixtures/viz/tree-10k` and `fixtures/viz/char-table-100k` directly (zero Cargo dependency on `fid-spike-ui` so `deny_scope` is never violated); headless benchmark + AccessKit dump + RGBA/layout artifact exporter.
- **Algorithm:** evaluate latest crates.io `Apache-2.0` GPUI line (`gpui-fast` / `gpui-pre` / `gpui-kit` / standalone `gpui` as published, pinning `gpui-fast 0.1.20` per `D-057`) with `accesskit`; cache 3D viewport texture keyed by `(scene_digest, camera_hash, physical_size)`; run headless GPUI `TestAppContext` / `HeadlessAppContext` for keyboard, AccessKit, layout, and pixel artifact export; invoke `fid-northstar` out-of-process as a CLI binary on those artifacts (never linked in `Cargo.toml` under `LAYER-TOOL`); emit `REPORT-GPUI.md`.
- **Errors:** typed `GpuiSpikeError` (`NoAdapter`, `SurfaceMismatch`, `A11yMissingRole`, `PerceptualViolation`).
- **Determinism:** N (wall-clock timings observed); AccessKit snapshot, decimal preservation, and layout/perceptual invariants are D0/D1 deterministic.
- **Performance budget:** 10k tree and 100k table p95 < 16.6 ms stretch (< 33 ms floor); idle UI scroll = 0 3D passes [unverified].
- **Crate:** `fid-spike-gpui` (`viewer` layer; throwaway gate spike, never linked by product crates).

## Test fixtures

`fixtures/viz/tree-10k`, `fixtures/viz/char-table-100k`, and `design/tokens` (all project-authored, in-repo).

## Build prompt

> Create throwaway crate `fid-spike-gpui` (`viewer` layer in `layers.toml`, `rust-version = "1.100"` per `D-057`, never linked by product crates, and **never** depending on `fid-spike-ui` or any `tool`-layer crate such as `fid-northstar`) implementing `D-055`'s and `D-057`'s automated GPUI gate spike on `gpui-fast 0.1.20`: define the toolkit-neutral `ExternalViewportSurface` and `PanelUi` prototype traits, mount a `fid-render` `wgpu` viewport with dirty-driven texture caching (zero 3D passes during UI-only scroll/filter), implement self-contained loaders and virtualised views for the 10k-item element tree (`fixtures/viz/tree-10k`) and 100k-row × 14-column characteristic table (`fixtures/viz/char-table-100k`) with exact decimal string preservation and full keyboard control, assert headless AccessKit container roles (`Tree`, `Table`, `RowHeader`, `ColumnHeader`), export headless RGBA frames and layout trees audited out-of-process by the `fid-northstar` CLI across all four themes and 75 %–200 % scales, verify `cargo deny check` and `cargo test -p fid-xtask --test deny_scope` cleanly (zero `unknown-git`, zero `zbus 5`/`oo7`/`chrono` reachability, zero advisory ignores outside `D-057`'s scoped `RUSTSEC-2026-0192` via `fid-spike-gpui -> gpui-fast`), and publish `crates/fid-spike-gpui/REPORT-GPUI.md`. Rules: CONSTITUTION §8 (`#![forbid(unsafe_code)]`, `[lints] workspace = true`, no `unwrap`/`expect`/`panic` in non-test code), C2 (GPU display-only), C6 (`UntrustedText`).

## Open questions

- Track convergence between `gpui-fast` / `gpui-pre` / `gpui-kit` (crates.io `Apache-2.0`, built-in `accesskit`) and Zed's standalone `gpui` crates.io publish + upstream `ExternalCompositor` (`zed#60572`); keep `ExternalViewportSurface` thin so switching crate pins touches only `fid-shell`.
- **What the spike did not show.** It ran on a custom headless platform with a software renderer and a bitmap text system. The host of the reported run had no GPU adapter, so AC-1 passed on the cache counters only: no frame was composited on a GPU, and "zero-copy" is a design property of `ExternalViewportSurface`, not a measured result. `wasm32` was not built. `gpui-fast` is a community fork with a single crates.io owner, not the upstream `gpui` crate (`D-057` addendum).

## Children

_Leaf: none._
