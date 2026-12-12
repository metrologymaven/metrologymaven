---
id: VIZ.SHELL.DOCK.HOST
title: Window frame, docking, panel host and viewport host
level: 4
parent: VIZ.SHELL.DOCK
kind: task
status: leaf
phase: P1a
size: M
owners: []
claimed_by:
satisfies: [REQ-VIZ.SHELL.DOCK-001, REQ-VIZ.SHELL.DOCK-006]
covers: []
depends_on: [VIZ.SHELL.SPKGPUI, VIZ.RENDER.FRAME.GRAPH, CORE.BUS, CORE.REG.MAN]
uses_artifacts: [PLAT.HW.SUITE.NSTAR]
side_effect: R0
determinism: N
cli: []
mcp: []
journal: []
built_in: [fid-shell]
built_pr: 741
updated: 2026-12-12
---

# VIZ.SHELL.DOCK.HOST: Window frame, docking, panel host and viewport host

## Purpose

The application frame every focused app shares: windows, a docking area (split, tab, float, restore), the panel host API through which VIZ and app panels register by stable panel ID without touching the shell's widget types, the viewport host that shows the renderer's texture, and the rule that the shell's only write path to the engine is the command bus. It also publishes the panel catalogue that app manifests reference.

## Scope

**In:** `fid-shell` crate skeleton on **GPUI** (`Apache-2.0`, D-055) strictly isolated behind `PanelUi` and `ExternalViewportSurface`; dock tree; `PanelHost` trait (register, show, focus, close) with stable `PanelId` strings; viewport host for `VIZ.RENDER.FRAME.GRAPH` textures; the `ShellBus` handle (the only engine handle the shell holds); `panels.json` catalogue export; menu-bar and dialog hosting surfaces used by palette and apps.
**Out:** status bar (`VIZ.SHELL.DOCK.STATBAR`); workflow rail (`VIZ.SHELL.DOCK.RAIL`); layouts and their commands (`VIZ.SHELL.DOCK.LAYOUT`); panel contents (`VIZ.SHELL.TREE`, `VIZ.SHELL.PALETTE`, `VIZ.INBOX`); accessibility tree and widget IDs (`VIZ.SHELL.A11Y.AXTREE`).

## Requirements

- **REQ-VIZ.SHELL.DOCK.HOST-001** The shell crate shall hold no engine handle other than `ShellBus`, which submits registry commands and reads R0 query results, enforced by a CI check that `fid-shell` does not depend on any engine crate's mutation API.
- **REQ-VIZ.SHELL.DOCK.HOST-002** Panels shall register through `PanelHost` with a stable `PanelId` matching `^[a-z][a-z0-9_]*(\.[a-z][a-z0-9_]*)+$`, a title message ID and a render callback over a toolkit-neutral `PanelUi` facade, and registration of a duplicate ID shall fail with `DuplicatePanel`.
- **REQ-VIZ.SHELL.DOCK.HOST-003** The dock shall support split, tab, float (including OS-native secondary windows on multi-monitor setups sharing one `wgpu::Device` and VRAM cache) and close for every panel, and closing the last viewport shall be refused.
- **REQ-VIZ.SHELL.DOCK.HOST-004** The viewport host shall display the renderer texture at the panel's physical pixel size, cache the resolved 3D texture when camera, scene digest and streaming residency are unchanged (decoupling event-driven UI repaints from 3D redraws), and forward pointer and key input to the camera controller and pick resolver.
- **REQ-VIZ.SHELL.DOCK.HOST-005** At build time the shell shall export `panels.json` (format `fid.panels`, version 1) listing every registered panel ID, owning crate and title message ID, sorted by ID.
- **REQ-VIZ.SHELL.DOCK.HOST-006** The shell frame shall support a one-key zero-chrome focus mode (`Tab`/`F11` keeping floating HUD chips visible), a contextual in-viewport selection action strip (`1`–`5` shortcuts bound exclusively to registry commands), and a toggleable read-only visual dependency-graph lens showing live stale propagation (`research/viz-ux-sota/UX-INTERACTION-SPEC.md`).

## Acceptance criteria

- **AC-1** Given the test app with fixture `fixtures/projects/min.fid`, when three demo panels register and the harness splits, tabs, floats (including into a secondary window sharing one GPU device) and re-docks them, then each panel stays registered and the dock tree snapshot equals the expected file.
- **AC-2** (error path) Given a second panel with ID `viz.tree`, then `DuplicatePanel` is returned.
- **AC-3** Given the CI dependency check, then `fid-shell` links only the bus client API of engine crates; given a test crate adding a direct document mutation call, then the check fails naming it.
- **AC-4** Given the build, then `panels.json` validates against `schemas/panels-1.json` and lists the demo panels.
- **AC-5** Given a 1280 × 720 viewport panel at 150 % scale, then the renderer texture is 1920 × 1080 physical pixels, and hovering or scrolling an adjacent UI panel while the camera is idle triggers zero 3D render passes.
- **AC-6** Given focus mode toggled (`F11`) or a contextual selection strip action (`1`–`5`) invoked, then the action submits a registry command through `ShellBus` with no side path, and the visual dependency-graph lens reflects `CORE` dependency edges and stale flags read-only.

## Design

- **Registry command(s):** none; dock state persistence is part of layouts (`VIZ.SHELL.DOCK.LAYOUT`).
- **Data structures:** `PanelId(String)`; `trait PanelHost { fn register(&mut self, p: PanelDecl) -> Result<(), DockError>; fn show(&mut self, id: &PanelId); fn focus(&mut self, id: &PanelId); fn close(&mut self, id: &PanelId); }`; `PanelDecl { id, title: MessageId, default_area, render: Box<dyn FnMut(&mut PanelUi)> }`; `PanelUi` facade (isolates panel crates from GPUI internals per D-055); `trait ExternalViewportSurface` (isolates 3D `fid-render` and 2D vector canvases from GPUI compositor details); `ShellBus { submit(cmd) -> Envelope, query(cmd) -> Envelope }` with the GUI channel's principal assigned by CORE.BUS; `ViewportCacheState { scene_digest, camera_hash, streaming_epoch }`; `ContextActionStrip` (registry-filtered top-5 actions); `DepGraphLens` (read-only DAG overlay).
- **Algorithm:** GPUI dock tree as a binary split/tab tree supporting OS-native secondary windows backed by one shared GPU context (`ExternalViewportSurface`); viewport host renders 3D only when `ViewportCacheState` is dirty and composites GPUI chrome over the cached texture; contextual action strip and dependency-graph lens query `CORE` manifest/graph read-only (`research/viz-ux-sota/UX-INTERACTION-SPEC.md`).
- **Errors:** `DuplicatePanel`, `UnknownPanel`, `LastViewport`.
- **Determinism:** N (UI).
- **Performance budget:** frame overhead of the dock with 12 panels under 2 ms on the H1 profile [unverified].
- **Crate:** `fid-shell` (module `dock::host`).

## Test fixtures

`fixtures/projects/min.fid`; demo panels and expected dock snapshots, project-authored.

## Build prompt

> Create crate `fid-shell` on GPUI (`Apache-2.0`, per D-055 behind `PanelUi` and `ExternalViewportSurface`) with module `dock::host`: windows and a dock tree (split, tab, float including OS-native multi-monitor tear-off windows sharing one GPU context and VRAM cache, close; last viewport cannot close); `PanelHost` with stable `PanelId`s (dotted lowercase), title message IDs and a toolkit-neutral `PanelUi` facade so panel crates never depend on GPUI widget types; a viewport host (`ExternalViewportSurface`) showing the renderer texture at physical size with dirty-driven texture caching (zero idle 3D redraws during UI-only interaction) and forwarding input; one-key zero-chrome focus mode (`Tab`/`F11` with translucent HUD chips), a contextual selection action strip (`1`–`5` bound exclusively to `ShellBus` registry commands), and a toggleable read-only visual dependency-graph lens (`research/viz-ux-sota/UX-INTERACTION-SPEC.md`); `ShellBus` as the only engine handle (submit registry commands, read R0 results), with a CI check that no engine mutation API is linked; and a build-time `panels.json` export (`fid.panels` v1, schema `schemas/panels-1.json`). Tests AC-1..AC-6 with `fixtures/projects/min.fid`; headless perceptual artifacts are audited out-of-process by the `fid-northstar` CLI (D-056, never linked under `LAYER-TOOL`). Rules: CONSTITUTION §8; C3 (no side doors); gated on `VIZ.SHELL.SPKGPUI` (D-055).

## Open questions

- Gated on `VIZ.SHELL.SPKGPUI` (D-055); `PanelUi` and `ExternalViewportSurface` keep all panel crates and `fid-render` decoupled from upstream GPUI crate transitions.
- **Built in `fid-shell` as a headless, toolkit-neutral model; what is left.** The dock tree, `PanelHost`, `PanelUi`, `ShellBus`, focus mode and the action strip are built and tested (AC-1 as a model without OS windows, AC-2, AC-3, AC-4, AC-6; AC-5 on counters only). `fid-shell` has no GPUI dependency (`D-057` keeps it on the workspace MSRV), so nothing is drawn on screen yet: there is no OS window, event loop or input dispatch, and the viewport host draws no scene. The "on GPUI" part of the scope and AC-5 on a real GPU are not built; they wait for a GPUI adapter crate, which needs its own leaf and decision.

## Children

_Leaf: none._
