<picture>
  <source media="(prefers-color-scheme: dark)" srcset="site/assets/logo-dark.svg">
  <source media="(prefers-color-scheme: light)" srcset="site/assets/logo-light.svg">
  <img src="site/assets/logo-light.svg" width="56" height="56" alt="Metrology Maven">
</picture>

# Metrology Maven

**Free, open-source 3D part inspection in Rust and WebGPU.** Drop a part in your browser or open it on desktop. Zero install. Your part data never leaves your machine.

[![Metrology Maven 3D Studio](site/src/og-studio.png)](https://metrologymaven.io/guide/workbench/)

Click the screenshot above to open the live WebGPU 3D Studio right now.

> **Pre-release (`interpretation: provisional`).** The browser 3D Studio, 44 WASM labs, the native desktop app (`fid-desktop`), and the CLI/verifier (`fid`, `fid-verify`, `fid-mcp`) all run today. Unreviewed GD&T rules stay marked `interpretation: provisional` ([D-045](decisions/D-045-provisional-gdt-interpretation.md)). Do not use this tool for final sign-off without your own check.

---

## Quick Start

### 1. Browser Studio (Zero Install)

Open the [live WebGPU 3D Studio](https://metrologymaven.io/guide/workbench/) in any modern browser.

1. Pick a built-in part, or drop your own `.stl`, `.obj`, `.ply`, `.xyz`, or `.csv` file (up to 64 MiB).
2. Read the Go/No-Go pass/fail card, color map, worst point pin, and Before/After fit right away.
3. Share your result in one click. Copy a PNG, record a 360° video, or save an offline 3D HTML file. Your files stay on your PC.

### 2. Native Desktop

Run the native 3D Studio app (`fid-desktop`) on Windows, macOS, or Linux. Compare scans to CAD, view color maps, and switch across 4 themes (including Shop Floor). Save a PNG (`S`) or an offline 3D HTML report (`E`) in one click.

```bash
# Open the built-in housing demo
cargo run --release -p fid-desktop

# Compare a local CAD mesh (.stl/.obj/.ply/.off) and scan (.xyz/.asc/.pts/.csv/.ply/.las/.e57)
cargo run --release -p fid-desktop -- open path/to/cad.stl path/to/scan.xyz

# View one local STEP (untrimmed surface preview), STL, OBJ, PLY, E57, LAS, glTF/GLB, OFF, or XYZ/CSV file
cargo run --release -p fid-desktop -- open path/to/part.step
```

Drop 1 file to view, or drop 2 files (CAD and scan) to compare. Press `W` to jump to the worst point, `N` for the next out-of-spec point, and `A` for Before/After. Press `,` or `.` to set the limit, `S` for a PNG, `E` for an offline 3D HTML share, and `H` for help.

### 3. CLI, Verifier, and MCP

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

See the [Quick Start guide](https://metrologymaven.io/quickstart/) for full CLI, verifier (`fid-verify`), and WASM recipes.

---

## What Works Today

| Surface | Capabilities | Privacy & Limits |
|---|---|---|
| **3D Studio (Browser)** | Hardware WebGPU + Canvas2D fallback, scan-to-CAD ICP alignment, Go/No-Go tolerance gauge, hover point probe, 4 themes (Dark, Light, High-Contrast, Shop-Floor Glove), PNG / 360° WebM / offline 3D HTML export, 44 live WASM metrology tools | Runs 100% locally in-browser (`0 B` of part data uploaded); STL/OBJ/PLY/XYZ/CSV up to 64 MiB (`<= 512 KiB` CAD mesh for browser WASM compare) |
| **Native Desktop (`fid-desktop`)** | Native GPU 3D Studio (`winit` + `fid-render`), scan-to-CAD fit & color maps, Go/No-Go gauge, worst-point jump (`W`/`N`), 4 HiDPI themes, 1-click PNG (`S`) & offline 3D HTML (`E`), drag-and-drop 1 or 2 files | Local STEP (*untrimmed preview*), STL, OBJ, PLY, E57, uncompressed LAS, glTF/GLB, OFF, and XYZ/ASC/PTS/CSV up to 64 MiB / 2,000,000 points (`5,000`-point deterministic subset for scan-to-CAD compare) |
| **CLI, Verifier & MCP** | `fid`, `fid-verify` (tamper-evident ZIP / DSSE / Ed25519 package checks), `fid-mcp`, `fid-guide-wasm`, `fid-northstar`, AS9102 Form 3 CSV & PDF generation | Deterministic replay & clean-room math oracle checks gated in CI (`tools/factory.py gate`) |

---

## Four Apps, One Open Rust Core

Metrology Maven is an open-source 3D inspection suite for machine shops, quality labs, and engineers. Four focused apps share one Rust core and one free verifier (`fid-verify`).

| App | Focus | Status |
|---|---|---|
| **Metrology Maven Inspect** | Scan-to-CAD alignment, color deviation maps, and defect inspection | Pre-release (Browser WebGPU Studio + `fid-desktop` viewer live) |
| **Metrology Maven Report** | FAI (AS9102), PPAP, SPC, and tamper-evident result packages | Pre-release (CLI, WASM labs, PDF/CSV & `fid-verify` live) |
| **Metrology Maven Probe** | Open-standard CMM programming and execution over I++ DME and DMIS | In development (core crates & DMIS/I++ parsers in progress) |
| **Metrology Maven Network** | Multi-instrument laser-tracker and portable metrology networks | Specification ([`spec/`](spec/)) |

The crate and CLI prefix `fid` comes from *fiducial*, a target mark in part checks ([D-039](decisions/D-039-metrology-maven-name-and-public-home.md)).

---

## Repository Map

One repo holds the Rust core, web app, spec tree, and tests.

| Path | What |
|---|---|
| [`crates/`](crates/) | Rust workspace (`fid`, `fid-desktop`, `fid-verify`, `fid-mcp`, `fid-guide-wasm`, geometry/GD&T/alignment/IO crates) |
| [`site/`](site/) | Static website, Field Guide, and WebGPU 3D Studio (`python site/build.py`) |
| [`spec/`](spec/), [`seeds/`](seeds/), [`decisions/`](decisions/) | Specification tree (`NODE.md` hierarchy), workflow inventories, and architecture decision records |
| [`audit/`](audit/), [`benchmarks/`](benchmarks/), [`fixtures/`](fixtures/) | Clean-room math oracles, factory gate baselines, conformance vectors, and North-Star scoreboard |
| [`generated/`](generated/) | Tree coverage & build reports (`INDEX.md`, `BUILT.md`, `COVERAGE.md`, `DECISIONS.md` — refreshed on `main` per [D-042](decisions/D-042-generated-reports-refreshed-on-main.md)) |
| [`tools/`](tools/) | `factory.py` (anti-hallucination gate), `scope.py` (spec tree validator), `ci_scope.py`, and test suites |

### Key Docs & Verification Gates

- **[AGENTS.md](AGENTS.md)** and **[CONTRIBUTING.md](CONTRIBUTING.md)** set the rules for human and AI builders ([D-052](decisions/D-052-autonomous-zero-human-bottlenecks.md)).
- **[spec/CONSTITUTION.md](spec/CONSTITUTION.md)** defines the math, safety, and replay rules.
- **[VERIFY.md](VERIFY.md)**, **[SECURITY.md](SECURITY.md)**, and **[GOVERNANCE.md](GOVERNANCE.md)** cover checks, security reports, and project rules.

```bash
python tools/factory.py gate         # anti-hallucination reachability, oracle & ratchet gate
python tools/scope.py check          # check spec tree coverage and NODE.md contracts
```

---

## Licence

Code uses **MIT OR Apache-2.0**. Specs and docs use **CC-BY-4.0**. "Metrology Maven" is a trademark of its steward firm and is not covered by these licences. See [LICENSE.md](LICENSE.md).
