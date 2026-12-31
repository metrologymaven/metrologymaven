<div align="center">

<a href="https://metrologymaven.io/guide/workbench/">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="site/assets/logo-dark.svg">
    <source media="(prefers-color-scheme: light)" srcset="site/assets/logo-light.svg">
    <img src="site/assets/logo-light.svg" width="68" height="68" alt="Metrology Maven">
  </picture>
</a>

# Metrology Maven

**Open-source 3D dimensional metrology &amp; scan-to-CAD inspection in Rust &amp; WebGPU.**<br>
Drop a part in your browser or open it on desktop — zero install, 0 bytes of part data uploaded.

[![Live 3D Studio](https://img.shields.io/badge/3D_Studio-Live_WebGPU-befa65?style=flat-square&labelColor=12171e)](https://metrologymaven.io/guide/workbench/)
[![CI](https://img.shields.io/github/actions/workflow/status/metrologymaven/metrologymaven/site.yml?branch=main&label=CI&style=flat-square&labelColor=12171e)](https://github.com/metrologymaven/metrologymaven/actions)
[![License](https://img.shields.io/badge/license-MIT_%2F_Apache--2.0-64e6b0?style=flat-square&labelColor=12171e)](LICENSE.md)
[![Privacy](https://img.shields.io/badge/part_data-0_B_uploaded-78c2ff?style=flat-square&labelColor=12171e)](https://metrologymaven.io/trust/)
[![Engine](https://img.shields.io/badge/engine-Rust_%2B_WASM-f5f7fa?style=flat-square&labelColor=12171e)](crates/)

[Try 3D Studio in Browser](https://metrologymaven.io/guide/workbench/) &nbsp;&middot;&nbsp;
[Quick Start](#quick-start) &nbsp;&middot;&nbsp;
[Native Desktop](#2-native-desktop) &nbsp;&middot;&nbsp;
[What Works Today](#what-works-today) &nbsp;&middot;&nbsp;
[Architecture](#repository-map) &nbsp;&middot;&nbsp;
[Benchmarks](https://metrologymaven.io/benchmarks/)

<br>

<a href="https://metrologymaven.io/guide/workbench/">
  <img src="site/src/og-studio.png" width="960" alt="Metrology Maven 3D Studio running live hardware WebGPU scan-to-CAD inspection locally in the browser">
</a>

<sub>Live hardware WebGPU 3D Studio powered locally by the Rust WASM kernel — click to open the interactive part inspector.</sub>

</div>

> [!NOTE]
> **Pre-release software (`interpretation: provisional`):** Browser WebGPU scan-to-CAD inspection, 44 live Rust/WASM metrology labs, the native desktop viewer (`fid-desktop`), and the deterministic CLI/verifier (`fid`, `fid-verify`, `fid-mcp`) run today. Unreviewed GD&T rules stay visibly labelled `interpretation: provisional` ([D-045](decisions/D-045-provisional-gdt-interpretation.md)); do not use for final production sign-off without independent verification.

---

## Quick Start

### 1. Try in 5 Seconds (Browser — Zero Install)

Open **[metrologymaven.io/guide/workbench/](https://metrologymaven.io/guide/workbench/)** in Chrome, Edge, Firefox, or Safari:

1. **Inspect built-in machined parts immediately** or drag-and-drop your own local `.stl`, `.obj`, `.ply`, `.xyz`, or `.csv` files (up to 64 MiB).
2. **Read instant Go/No-Go deviation heatmaps** — live tolerance gauge, worst-point callout pin, defect stepper, hover readout, and before/after ICP alignment toggle.
3. **Share in 1 click** — copy/download PNG with proof HUD, record a 6-second 360° video, or export a standalone offline interactive 3D HTML report. **Your part files never leave your machine.**

### 2. Native Desktop

Launch the native cross-platform 3D Studio window (`fid-desktop`, Windows / macOS / Linux) with real `D0` CPU Scan-to-CAD alignment, Go/No-Go deviation maps, 4 themes (including 48px glove-ready Shop Floor), 1-click PNG (`S`), and standalone offline interactive 3D HTML reports (`E`):

```bash
# Launch immediately with the built-in Stepped Aerospace Housing comparison
cargo run --release -p fid-desktop

# Compare your own local CAD mesh (.stl/.obj/.ply/.off) against a scan (.xyz/.asc/.pts/.csv/.ply/.las/.e57)
cargo run --release -p fid-desktop -- open path/to/cad.stl path/to/scan.xyz

# View a single local STEP (untrimmed surface preview), STL, OBJ, PLY, E57, LAS, glTF/GLB, OFF, or XYZ/CSV file
cargo run --release -p fid-desktop -- open path/to/part.step
```

Drag-and-drop 1 file to inspect or 2 files (CAD + scan) directly into the window, press `W` to focus the worst defect, `N` to step through out-of-tolerance points, `A` to toggle Before/After alignment, `,`/`.` to tighten or widen tolerance, `S` for PNG, `E` for an offline interactive 3D HTML share, and `H` for all shortcuts.

### 3. CLI, Verifier & MCP Server

```bash
# Run the Rust workspace test suite
cargo test --workspace

# Canonical deterministic JSON digest (fid CLI)
echo '{"b":1,"a":2}' | cargo run -q --bin fid -- canon --digest

# Inspect the local MCP server profile (read-only metrology tools)
cargo run -q -p fid-mcp -- --server core --print-profile

# Build the zero-CDN static site + Field Guide + 3D Studio locally into site/dist/
python site/build.py
```

See **[metrologymaven.io/quickstart/](https://metrologymaven.io/quickstart/)** for full CLI, verifier (`fid-verify`), and WASM build recipes.

---

## What Works Today

| Surface | Capabilities | Privacy & Limits |
|---|---|---|
| **3D Studio (Browser)** | Hardware WebGPU + Canvas2D fallback, scan-to-CAD ICP alignment, Go/No-Go tolerance gauge, hover point probe, 4 themes (Dark, Light, High-Contrast, Shop-Floor Glove), PNG / 360° WebM / offline 3D HTML export, 44 live WASM metrology tools | Runs 100% locally in-browser (`0 B` of part data uploaded); STL/OBJ/PLY/XYZ/CSV up to 64 MiB (`<= 512 KiB` CAD mesh for browser WASM compare) |
| **Native Desktop (`fid-desktop`)** | Cross-platform native OS window (`winit` + `softbuffer` + `fid-render` GPU Studio GGX / OKLab SSAO), `D0` Scan-to-CAD ICP alignment & signed deviation color maps, Go/No-Go gauge, worst-defect focus (`W`/`N`), 4 HiDPI themes (Dark, Light, High-Contrast, Shop-Floor), 1-click PNG (`S`) & offline interactive 3D HTML (`E`) export, drag-and-drop 1 or 2 files | Local STEP (*untrimmed surface preview*), STL, OBJ, PLY, E57, uncompressed LAS, glTF/GLB, OFF, and XYZ/ASC/PTS/CSV up to 64 MiB / 2,000,000 points (`5,000`-point deterministic subset over 5k) |
| **CLI, Verifier & MCP** | `fid`, `fid-verify` (tamper-evident ZIP / DSSE / Ed25519 package checks), `fid-mcp`, `fid-guide-wasm`, `fid-northstar`, AS9102 Form 3 CSV & PDF generation | Deterministic replay & clean-room math oracle checks gated in CI (`tools/factory.py gate`) |

---

## Four Apps, One Open Rust Core

Metrology Maven is an open-source, QIF-native dimensional metrology platform for machine shops, quality labs, and engineers. Four focused apps share one Rust core and one free result verifier (`fid-verify`):

| App | Focus | Status |
|---|---|---|
| **Metrology Maven Inspect** | Scan-to-CAD alignment, color deviation maps, and defect inspection | Pre-release (Browser WebGPU Studio + `fid-desktop` viewer live) |
| **Metrology Maven Report** | FAI (AS9102), PPAP, SPC, and tamper-evident result packages | Pre-release (CLI, WASM labs, PDF/CSV & `fid-verify` live) |
| **Metrology Maven Probe** | Open-standard CMM programming and execution over I++ DME and DMIS | In development (core crates & DMIS/I++ parsers in progress) |
| **Metrology Maven Network** | Multi-instrument laser-tracker and portable metrology networks | Specification ([`spec/`](spec/)) |

The crate and CLI prefix `fid` comes from *fiducial*, a reference mark in metrology ([D-039](decisions/D-039-metrology-maven-name-and-public-home.md)).

---

## Repository Map

This single repository holds the code, web app, specification tree, and verification harness:

| Path | What |
|---|---|
| [`crates/`](crates/) | Rust workspace (`fid`, `fid-desktop`, `fid-verify`, `fid-mcp`, `fid-guide-wasm`, geometry/GD&T/alignment/IO crates) |
| [`site/`](site/) | Static website, Field Guide, and WebGPU 3D Studio (`python site/build.py`) |
| [`spec/`](spec/), [`seeds/`](seeds/), [`decisions/`](decisions/) | Specification tree (`NODE.md` hierarchy), workflow inventories, and architecture decision records |
| [`audit/`](audit/), [`benchmarks/`](benchmarks/), [`fixtures/`](fixtures/) | Clean-room math oracles, factory gate baselines, conformance vectors, and North-Star scoreboard |
| [`generated/`](generated/) | Tree coverage & build reports (`INDEX.md`, `BUILT.md`, `COVERAGE.md`, `DECISIONS.md` — refreshed on `main` per [D-042](decisions/D-042-generated-reports-refreshed-on-main.md)) |
| [`tools/`](tools/) | `factory.py` (anti-hallucination gate), `scope.py` (spec tree validator), `ci_scope.py`, and test suites |

### Key Docs & Verification Gates

- **[AGENTS.md](AGENTS.md)** & **[CONTRIBUTING.md](CONTRIBUTING.md)** — rules for human and autonomous contributors ([D-052](decisions/D-052-autonomous-zero-human-bottlenecks.md)).
- **[spec/CONSTITUTION.md](spec/CONSTITUTION.md)** — cross-cutting determinism, precision, and safety invariants.
- **[VERIFY.md](VERIFY.md)**, **[SECURITY.md](SECURITY.md)**, **[GOVERNANCE.md](GOVERNANCE.md)** — package verification, security reporting, and project governance.

```bash
python tools/factory.py gate         # anti-hallucination reachability, oracle & ratchet gate
python tools/scope.py check          # check spec tree coverage and NODE.md contracts
```

---

## Licence

Code uses **MIT OR Apache-2.0**. Specs and docs use **CC-BY-4.0**. "Metrology Maven" is a trademark of its steward company and is not covered by these licences. See [LICENSE.md](LICENSE.md).
