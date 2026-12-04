---
id: D-055
title: GPUI primary UI architecture with ExternalViewportSurface and PanelUi isolation
status: accepted
raised_by: founder
amends: [D-005, D-044, D-050]
blocks: []
decide_by: 2026-11-30
updated: 2026-11-30
---

# D-055: GPUI primary UI architecture with ExternalViewportSurface and PanelUi isolation

**Status: ACCEPTED 2026-11-30 (provisional until `VIZ.SHELL.SPKGPUI` passes its gates), founder delegated under D-052.** Amends `D-005`, `D-044`, and `D-050`. The ecosystem claims in Context item 3 and Option C are third-party statements not yet verified in this repository; `VIZ.SHELL.SPKGPUI` exists to verify them.

## Question

Should Metrology Maven replace provisional immediate-mode `egui` (`D-005`) with **GPUI** as the primary desktop and WebAssembly UI shell framework for `VIZ.SHELL`, while keeping domain panels isolated behind `PanelUi` and decoupling the 3D `fid-render` viewport (`D-051`) and arbitrary-zoom 2D vector canvases (`D-050`) behind a backend-neutral `ExternalViewportSurface` boundary?

## Context

`D-005` provisionally chose `egui + winit + wgpu`, and `D-050` introduced a hybrid GPU-2D path (`Vello + Parley`) because the `SPKTREE` prototype (`crates/fid-spike-ui/REPORT.md`) and `D-044` surfaced structural limitations of pure immediate-mode `egui`:

1. **Zero-blast-radius inflection point:** Only `crates/fid-spike-ui` depends on `egui` today; `fid-render`, `fid-view`, `fid-overlay`, `fid-inbox`, and `fid-design` are already toolkit-independent, and `VIZ.SHELL.DOCK.HOST` has not yet been built.
2. **Eliminating `D-044` advisory and licence debt:** `egui 0.33` forces four scoped unmaintained-advisory exceptions (`ttf-parser`, `zvariant`, `zbus_names`, `zvariant_derive`) and disables default fonts and clipboard features due to `deny.toml` licence gates.
3. **Rapid late-2026 GPUI convergence:** The GPUI ecosystem (`Apache-2.0`) now ships first-class `accesskit` (`^0.25`) integration [unverified], native OS text shaping (Core Text / DirectWrite / Pango) with tabular numerals and CJK IME, Taffy flexbox/grid layout, virtualised 10⁵-row tables and docking primitives (`gpui-kit` / `gpui-component` 0.12+, `gpui-pre` 0.3.15) [unverified], WebAssembly targets (`gpui-*-web`) [unverified], `objc2-*` macOS bindings without the legacy `metal`/`paste` advisory, and active upstream work breaking `gpui` into a standalone repository alongside backend-neutral zero-copy `wgpu` external texture composition (`zed#60572`, plus unified `wgpu` GPUI ports) [unverified].
4. **Designing for a fast-moving future:** Coupling domain panels or the 3D renderer directly to any single GPUI distribution or snapshot would create churn as upstream standalone `gpui`, `gpui-kit`, and unified `wgpu` backends converge. Isolating GPUI strictly inside `fid-shell` behind `PanelUi` and `ExternalViewportSurface` lets Metrology Maven track the winning upstream GPUI release with one-crate adapter updates.

## Options

| Option | For | Against |
|---|---|---|
| A. Stay on `egui` + `Vello` hybrid (`D-050` as written) | Matches existing throwaway `fid-spike-ui` prototype | Preserves CPU-tessellated immediate-mode chrome, AccessKit `Tree` container gap, `D-044` advisory exceptions, and disabled clipboard/font features |
| B. Hard-couple all UI crates directly to one GPUI fork/snapshot | Fast short-term widget authoring | High churn risk while Zed's standalone `gpui` repo and cross-platform external `wgpu` compositor land; leaks UI toolkit types into domain crates |
| C. **GPUI as primary `VIZ.SHELL` framework behind `PanelUi` + `ExternalViewportSurface`, gated by automated `VIZ.SHELL.SPKGPUI`** (Accepted) | Modern GPU-accelerated (120 fps claimed upstream [unverified]) retained/hybrid UI, native text shaping/CJK IME, built-in `accesskit`, headless UI testing, `Apache-2.0` licensing, clean path to delete `egui` and all 4 `D-044` exceptions, while isolating future GPUI upstream shifts to a single shell crate | Requires verifying zero-copy `wgpu` viewport composition, AccessKit roles, MSRV, and `cargo deny` hygiene in `VIZ.SHELL.SPKGPUI` before building `fid-shell` |

## Decision

**Accepted (option C), 2026-11-30, autonomous under founder delegation and D-052; provisional until `VIZ.SHELL.SPKGPUI` passes.** If the spike cannot demonstrate zero-copy viewport composition or the AccessKit roles, this decision is reopened rather than worked around.

1. **GPUI replaces provisional `egui` for `VIZ.SHELL`:** `fid-shell` (`VIZ.SHELL.DOCK.HOST`) targets GPUI (`Apache-2.0`) as its primary desktop and WebAssembly shell framework. `VIZ.SHELL.SPKTABLE` and `VIZ.SHELL.SPKRPT` are no longer prerequisites for `VIZ.SHELL.DOCK` or `VIZ.SHELL.TREE`; `fixtures/viz/tree-10k` and `fixtures/viz/char-table-100k` are reused directly by `VIZ.SHELL.SPKGPUI`, while `fixtures/viz/report-canvas-200` stays with `VIZ.SHELL.SPKVELLO` for arbitrary-zoom GPU-2D print canvas benchmarking.
2. **Strict future-proof isolation boundaries:**
   - **Panel boundary (`PanelUi`):** Every domain panel (`VIZ.SHELL.TREE`, `VIZ.INBOX`, `VIZ.KIOSK`, app panels) renders exclusively through the toolkit-neutral `PanelUi` facade and submits mutations exclusively through `ShellBus` (`CONSTITUTION C3`). No crate outside `fid-shell` (and throwaway spike crates) may depend on any GPUI crate.
   - **GPU surface boundary (`ExternalViewportSurface`):** The 3D `fid-render` visibility-buffer viewport (`D-051`) and arbitrary-zoom print-exact 2D vector canvases (Report Designer, GD&T Feature Control Frames, `D-050`) present textures through a backend-neutral `ExternalViewportSurface` trait inside `fid-shell`. The preferred production path is zero-copy shared-device `wgpu::TextureView` composition; an explicit offscreen capture path supports headless CI pixel verification (`D-056`) without weakening `CONSTITUTION C2` (display-only GPU, zero values of record from GPU).
3. **Automated gate spike (`VIZ.SHELL.SPKGPUI`):** Before `VIZ.SHELL.DOCK.HOST` lands, `VIZ.SHELL.SPKGPUI` verifies four zero-human CI gates:
   - shared-device zero-copy `wgpu` viewport composition (and 0 idle 3D render passes during UI-only interaction);
   - automated headless AccessKit tree assertions (`Tree`, `Table`, `RowHeader`, `ColumnHeader`);
   - clean `cargo deny check` (zero `unknown-git`, zero new advisory ignores, clean `Apache-2.0`/`MIT` allowlist) and an explicit MSRV bump check if needed;
   - headless latency and perceptual readability verification under `D-056` (`PLAT.HW.SUITE.NSTAR`).
4. **Retiring `egui` and `D-044`:** Once `VIZ.SHELL.SPKGPUI` passes and `VIZ.SHELL.DOCK.HOST` builds on GPUI, `egui` dev-dependencies in `fid-spike-ui` and all four `D-044` advisory exceptions in `deny.toml` and `fid-xtask::deny_scope` shall be removed in a dedicated cleanup PR.
5. **Follow-up spec updates:** `spec/CONSTITUTION.md` §2, `spec/viz/shell/NODE.md`, `spec/viz/shell/spkgpui/NODE.md`, `spec/viz/shell/dock/NODE.md`, `spec/viz/shell/dock/host/NODE.md`, `spec/viz/shell/tree/NODE.md`, `spec/viz/shell/tree/eltree/NODE.md`, and `spec/viz/shell/tree/results/NODE.md`.
