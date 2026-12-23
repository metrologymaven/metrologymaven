---
id: D-068
title: First shipped window host uses winit and wgpu behind PanelUi
status: accepted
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
| Sharing `fid-render`'s `wgpu` 27 texture | Renders with `wgpu` 31 (Linux), Metal or Direct3D 11; no external-texture entry point found in its public API except a video surface: `SurfaceSource` in `crates/gpui/src/elements/surface.rs` has one variant, a `CVPixelBuffer`, on macOS and iOS only | Same `wgpu` device, so the texture is sampled directly |
| Third-party packages, all targets (`cargo tree -e normal,build --target all`) | Not counted this way; an earlier count of the resolved graph gave 580 | 302 |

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
3. **This reopens and amends D-055** for the first shipped host. GPUI stays the D-055 target after it.
4. No new advisory or licence exception is granted. D-057's scope is unchanged.
5. **What this drops from D-055.** D-055 has the toolkit show the 3D view through `ExternalViewportSurface`. This host does not use that boundary: it draws the panels itself and samples the `fid-render` texture on the same device, under them. The type stays in `fid-shell` for a toolkit that composes external surfaces.
6. **What brings GPUI back:** an external texture shown without a CPU copy on Windows, macOS and Linux; no `ttf-parser` in its graph; licences that pass `deny.toml` as it is; and an agreed Rust version.
7. The host states its limits: Latin, Greek and symbol text from the project's own report fonts; no IME; no screen-reader bridge on Linux, because `accesskit_unix` brings in `zbus`; and on macOS a CPU-drawn viewport, because `fid-render` compiles no Metal backend: `wgpu` 27 with `metal` pulls in `paste`, and `cargo deny` then fails on RUSTSEC-2024-0436 (checked 2026-12-22 with the unmaintained scope that CI's 0.21.0 uses). Of the accessibility actions, only those the window carries out are offered. It has no clipboard. Commands run beside the window with the elapsed time and a cancel, but handlers report no progress, and most scan commands stop only between their steps: binning and chunk jobs look for a cancel while they work, the others finish the step they are in. One command runs at a time. Windows and macOS were never built or run, no screen reader has read it, and no real graphics card has drawn it.

## Decision

_Proposed 2026-12-22 by the authoring agent under D-052._ _Accepted 2026-12-22 by the independent review of commit 3b4fdd04a_, which the coordinating session reported, on condition of two text corrections made here: point 5, and the sentence that said no other crate changes. The owner has not commented; D-052 lets the work go on. That review rejected the code of the same commit, which is a separate question. If this is reversed later, `fid-desktop` is removed. The other crates keep the API they gained for it: `fid-bus` (the canceller of a port), `fid-compose` (host port, display frames with colours and hidden entities), `fid-render` (drawing on a given device) and `fid-shell` (element tree, rows, palette scope), `fid-overlay` (`cmap::shade`, the one rule for the colours of a deviation) and `fid-view-state` (the paint of samples without data).

Follow-up on acceptance: `spec/CONSTITUTION.md` §2 (UI toolkit entry).
