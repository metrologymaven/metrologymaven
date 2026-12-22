---
id: D-068
title: First shipped window host uses winit and wgpu behind PanelUi
status: proposed
raised_by: VIZ.SHELL.DOCK.HOST (open question; no node owns the OS window)
amends: [D-055, D-057]
blocks: [VIZ.SHELL.DOCK.PAINT, VIZ.SHELL.DOCK.WINDOW]
decide_by: before the desktop crate is merged
updated: 2026-12-22
---

# D-068: First shipped window host uses winit and wgpu behind PanelUi

## Question

`fid-shell` is a headless model: nothing opens an OS window. Which node owns the window and the desktop executable, and which toolkit hosts the first one that ships?

## Context

- `VIZ.SHELL.DOCK.HOST` is built as a model and says the on-screen part "needs its own leaf and decision". `ECO.APPS.INSPECT` owns a manifest and an entry point under 60 lines that must "start the shell"; there is no shell to start.
- D-055 chose GPUI, provisional on evidence of zero-copy viewport composition, and says to reopen the decision if that is missing. `VIZ.SHELL.SPKGPUI` did not measure it (CONSTITUTION §2).
- D-057 forbids any shipped crate from reaching `ttf-parser`, and its addendum asks for a decision before a product crate uses a GPUI fork.

Checked on 2026-12-22 on Linux, from the published crates and the crate `fid-desktop` on this branch:

| Point | GPUI (`gpui` + `gpui_platform` 0.3.0, the upstream crates) | `winit` 0.30 + `wgpu` 27 + `accesskit_winit` 0.34 + `softbuffer` 0.4 + `swash` 0.2 |
|---|---|---|
| Rust version | No MSRV promise ("latest stable"); the `msrv` job builds every crate except `fid-spike-gpui` on 1.89 | `cargo +1.89 check -p fid-desktop --all-targets` passes |
| `ttf-parser` | Reached directly and through `cosmic-text` | Not in the graph |
| `cargo deny check` with this repository's `deny.toml` | Licences fail: `cbindgen`, `dwrote` and `option-ext` are `MPL-2.0` | Passes |
| Sharing `fid-render`'s `wgpu` 27 texture | Renders with `wgpu` 31 (Linux), Metal or Direct3D 11; no external-texture entry point found in its public API except a macOS video surface | Same `wgpu` device, so the texture is sampled directly |
| Resolved packages, all targets | 580 | 259 |

## Options

| Option | For | Against |
|---|---|---|
| A. GPUI adapter crate now | Follows D-055 as written; mature text, layout and input | Needs a CI change, a wider `ttf-parser` exception, three MPL-2.0 licence exceptions and a copy of every 3D frame through the CPU |
| B. Wait for GPUI to clear those points | No throwaway work | No usable application, with no date |
| C. **Small host on `winit` + `wgpu` 27 that draws `PanelUi` nodes** | Inside every existing gate; one shared device; the same painter runs headless in tests | We own layout, text drawing and input; no complex-script shaping or IME at first |

## Recommendation

Option C, as the first host and not as the final toolkit.

1. A new crate `fid-desktop` (layer `app`) holds the painter (`VIZ.SHELL.DOCK.PAINT`) and the window, compositor and executable (`VIZ.SHELL.DOCK.WINDOW`). It is a composition root beside `fid-compose`: it hands the shell a `BusPort` and nothing else.
2. `fid-shell` and every panel crate stay free of toolkit types. `PanelUi`, `UiNode` and `DockHost` remain the only boundary, so a GPUI adapter can replace the host without touching a panel.
3. GPUI stays the D-055 target. Reopen when its graph passes `deny.toml`, the CI toolchain allows its Rust version, and a `wgpu` texture can be shown without a CPU copy.
4. No new advisory or licence exception is granted. D-057's scope is unchanged.
5. The host states its limits: Latin, Greek and symbol text from the project's own report fonts; no IME; no screen-reader bridge on Linux, because `accesskit_unix` brings in `zbus`; and on macOS a CPU-drawn viewport, because `fid-render` compiles no Metal backend.

## Decision

_Proposed 2026-12-22 by the authoring agent under D-052._ It takes effect when an independent reviewer accepts it (AGENTS.md rule 8). The code that uses it is on the same branch so that it can be judged by running it. If it is rejected, `fid-desktop` is removed and no other crate changes.

Follow-up on acceptance: `spec/CONSTITUTION.md` §2 (UI toolkit entry).
