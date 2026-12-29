---
id: D-073
title: Wildfire-v1 product wedge, AI-direct-to-consumer anti-hallucination factory, windowed GUI unblock, and stale orphan retirement
status: accepted
raised_by: founder strategic reset (2026-12-28)
amends: [D-052, D-068, D-070, D-072]
blocks: []
decide_by: 2026-12-28
updated: 2026-12-28
---

# D-073: Wildfire-v1 product wedge, AI-direct-to-consumer anti-hallucination factory, windowed GUI unblock, and stale orphan retirement

**Status: ACCEPTED 2026-12-28, founder.** Amends `D-052`, `D-068`, `D-070`, and `D-072`.

## Question

After reaching 172 workspace crates and ~1.40 million lines of Rust under autonomous `D-052` build waves, a deterministic workspace audit revealed four structural drift failures:

1. **Paper coverage vs. executable reality:** `generated/COVERAGE.md` reports 410/423 seed rows mapped to spec nodes, yet only 54/396 in-scope competitor seeds (13.6%) are reachable from `fid-desktop` or CLI/Slice/Verify binaries, and 0/28 `journeys.md` workflows execute end-to-end in a desktop GUI.
2. **Stale and off-wedge orphan crates:** 26 product library crates (61.3k prod LOC) are not transitively linked by any shipping binary—including the retired throwaway spike `fid-spike-ui` (6.9k total LOC), explicitly out-of-scope CT crates `fid-ct-voxel` + `fid-io-ct` (`GOM.CT.*` in `seeds/out-of-scope.md`), and frozen-phase hardware crates `fid-hal-ipp-dme` + `fid-hal-telemetry`—while non-shipping `tool`-layer scaffolding grew to 157.7k prod LOC (17.8% of workspace prod LOC).
3. **Headless desktop paralysis (`D-070` / `D-072`):** Treating zero `cargo-deny` unmaintained advisories (`ttf-parser`, non-security) as an absolute veto over the thin UI windowing layer left `fid-desktop` as a headless CLI/REPL/PNG renderer with zero interactive native OS window and zero live browser WebGPU app.
4. **AI-agent direct-to-consumer safety gap (`D-052`):** Because the founder does not manually review PRs or manually QA builds, self-graded synthetic unit tests and autonomous scope-expansion decisions create an echo-chamber risk where code compiles cleanly while breaking on real user parts or drifting away from consumer needs.

How should Metrology Maven reset priorities, enforce anti-hallucination verification for AI-agent direct-to-consumer shipping, unblock a real interactive native desktop + browser WebGPU app, and retire dead/stale/saved-for-later code?

## Options

| Option | For | Against |
|---|---|---|
| A. Continue horizontal `D-052` leaf expansion across all 28 domains with headless-only `fid-desktop` | Zero disruption to existing waves | Sustains orphan sprawl, keeps consumer app unlaunchable without a window, and leaves AI self-grading unchecked |
| **B. Adopt `wildfire-v1` consumer wedge governed by `factory.toml` + `tools/factory.py`, require machine receipts + locked real-world oracles for `L4+`, confine zero-unmaintained-advisory purity to the kernel/verifier boundary to unblock a native window + WebGPU browser app, and delete dead/off-wedge orphan crates outright** (Accepted) | Eliminates invisible/stale code immediately; focuses 100% of effort on a shippable, shareable cross-platform + browser metrology tool; makes hallucinated readiness claims fail closed in CI; keeps zero-advisory strictness on every math/verifier crate | Requires retiring 5 unwired crates now (preserved in git history) and freezing non-wedge domains until `wildfire-v1` exits |

## Decision

**Accepted (Option B), 2026-12-28, founder.** Amends `D-052`, `D-068`, `D-070`, and `D-072` with five binding rules:

1. **Human-owned `factory.toml` charter and `wildfire-v1` priority sequence:**
   - `factory.toml` is the binding product-direction charter enforced by `tools/factory.py gate` in CI. Autonomous builder PRs cannot modify `factory.toml`, `spec/CONSTITUTION.md`, `seeds/out-of-scope.md`, `benchmarks/baseline.json`, `audit/baseline.json`, or `audit/oracles/manifest.json` without explicit founder authorization (`FACT-IMMUTABLE-TAMPER`).
   - Engineering priority follows `W1-M0` through `W1-M5` strictly in order:
     - `W1-M0`: Anti-Hallucination Factory & immutable real-world oracle fixtures.
     - `W1-M1`: Live interactive native OS desktop window (Windows/macOS/Linux) + zero-install browser WebGPU/WASM app.
     - `W1-M2`: 1-click 4K screenshot, MP4/GIF video capture, self-contained interactive 3D HTML deviation report, and 1-click anonymized broken-file / adapter-request packager.
     - `W1-M3`: Bulletproof real-world STEP AP242+PMI / IGES / STL / PLY / OBJ / E57 / LAS ingest, CAD + No-CAD quick alignments, and 5M+ point GPU scale.
     - `W1-M4`: Glass-box ASME Y14.5 / ISO 1101 GD&T (datum shift, SIM, "Why?" raw-point math proof), color maps, 2D cross-sections, wall thickness, and thermal/shrinkage scaling.
     - `W1-M5`: Dual-mode reporting (instant shop-floor + PDF/HTML/AS9102/QIF 3.0/AQDEF 6.0), human-in-the-loop AI 2D PDF ballooning, multi-piece SPC, and 100% GUI/CLI/Python/MCP parity.
   - Non-wedge domains (`OUTR`, `CMM`, `LVM`, `SURF`, `I18N`, `CAL`, `IND`, `ENT`) are frozen in `factory.toml` (`FACT-FROZEN-DOMAIN`) until `wildfire-v1` exits, and non-shipping `tool`-layer production LOC is capped monotonically (`FACT-TOOLING-BLOAT`).

2. **AI-Agent Direct-to-Consumer anti-hallucination guarantees (amends `D-052`):**
   - Autonomous agents remain authorized to implement code within active `wildfire-v1` domains, **but autonomous self-acceptance of strategic scope expansions, new domains, UI windowing changes, CAD kernel changes, licensing changes, or oracle relaxations is revoked** (`factory.toml` `[immutability]`).
   - No L2 subsystem may claim `L4` (shipping end-to-end) or `L5` (industrial oracle verified) without: (a) transitive reachability from an active shipping binary, (b) an independent `reviewer_model` distinct from `author_model`, and (c) a tamper-evident machine-executed receipt in `audit/receipts/` generated by `tools/factory.py verify-card` matching the live `source_tree_sha` and live `evidence_paths` digests.
   - Releases promote along `dev -> canary -> beta -> stable` only after passing clean-environment black-box consumer smoke checks, locked real-world oracle checks (`audit/oracles/manifest.json`), and perceptual/visual inspection of actual rendered outputs (`prompts/audit-release.md`).

3. **Unblock interactive native desktop window + browser WebGPU app (amends `D-070`, `D-072`):**
   - Zero-advisory supply-chain strictness (`0` `cargo-deny` ignores, zero `unsafe`, Rust `1.89` MSRV) remains **absolute and non-negotiable** across the deterministic calculation, geometry, format, and verification layers (`num`, `kernel`, `model`, `engine`, `services`, `fid-pkg`, `fid-verify`).
   - To ship an interactive native OS window immediately for `W1-M1` (Windows/macOS/Linux + WebGPU/WASM), a thin, strictly isolated `app`-layer windowed host (e.g., `winit` + `wgpu` + native UI shell over `fid-desktop-host` and `fid-shell`, obeying `C1`: GPU strictly presentation-only, zero values of record computed outside deterministic CPU) may declare narrowly scoped, time-bounded `deny.toml` ignore entries **solely for non-security `unmaintained` transitive UI/windowing crates** (never security CVEs, never reaching `num`/`kernel`/`fid-pkg`/`fid-verify`, strictly audited by `fid-xtask::deny_scope`).

4. **Zero-orphan policy and outright retirement of stale/off-wedge crates (amends `D-068`):**
   - Zero new unwired product library crates are permitted (`FACT-NEW-ORPHAN`).
   - All dead, superseded, out-of-scope, or saved-for-later unwired crates shall be deleted outright rather than kept stale in the workspace (history remains preserved in git). As Wave 1 cleanup, the following five zero-caller orphan crates are authorized for immediate deletion in a dedicated cleanup PR alongside `layers.toml` and `Cargo.lock` updates and `factory.toml` / `audit/baseline.json` ratchet tightening:
     1. `fid-spike-ui` (superseded `egui` throwaway spike; `VIZ.SHELL.SPKTREE` clears `built_in:`/`built_pr:` in this PR following the `D-072` precedent),
     2. `fid-ct-voxel` and `fid-io-ct` (explicitly excluded `GOM.CT.*` in `seeds/out-of-scope.md`, zero spec nodes, zero callers),
     3. `fid-hal-ipp-dme` and `fid-hal-telemetry` (frozen CMM / factory-telemetry phase, zero spec nodes, zero callers).
   - Remaining quarantined orphan crates that serve `wildfire-v1` (such as `fid-capture`, `fid-auto-segment`, `fid-fcf-verify`, `fid-ooc-stream`, `fid-io-iges`, `fid-scan-sect`, `fid-scan-edge`, `fid-view-cmd`) shall be wired into `fid-desktop`/`fid` during `W1-M1`–`W1-M5` or retired if unused.

5. **Real-world B-Rep stress gate on `D-024`:**
   - Before committing to multi-year pure-Rust B-Rep healing for `W1-M3`, `fid-geo-cad` / `fid-io-step` shall be benchmarked against 20 locked real-world industrial STEP AP242 files in `audit/oracles/manifest.json`. If clean-room pure-Rust tessellation/topology fails on real trimmed NURBS/fillets, an isolated out-of-process geometry/tessellation worker over a clean process boundary shall be evaluated via a dedicated follow-up decision while keeping all fitting, GD&T, uncertainty, and verification kernels 100% pure Rust.

## Consequences

- `spec/viz/shell/spktree/NODE.md` clears `built_in:` and `built_pr:` in this PR (exact `D-072` §4 precedent) so `crates/fid-spike-ui` can be deleted cleanly without failing `tools/scope.py check`.
- A dedicated follow-up pure-CI PR wires `tools/factory.py gate` and `tools/tests/test_factory.py` into GitHub Actions after PR `#998` lands.
- A dedicated follow-up cleanup PR deletes `fid-spike-ui`, `fid-ct-voxel`, `fid-io-ct`, `fid-hal-ipp-dme`, and `fid-hal-telemetry` (~20.6k LOC of dead/saved-for-later Rust), updates `layers.toml` and `Cargo.lock`, and ratchets `factory.toml` `legacy_orphan_quarantine` from 26 down to 21.
- Clean PR boundaries are preserved: this PR contains only `decisions/D-073-...md` and `spec/viz/shell/spktree/NODE.md` (zero Rust code, zero tooling, zero CI edits).
