---
id: D-056
title: Holistic zero-human North Star benchmark and perceptual quality suite
status: accepted
raised_by: founder
amends: [D-052]
blocks: []
decide_by: 2026-11-30
updated: 2026-11-30
---

# D-056: Holistic zero-human North Star benchmark and perceptual quality suite

**Status: ACCEPTED 2026-11-30, founder delegated under D-052.**

## Question

How should Metrology Maven measure, verify, and continuously drive whole-product excellence—including aggressive performance targets and qualities traditionally left to subjective human review such as visual readability, layout hygiene, prose clarity, and workflow ergonomics—with **100 % automated, zero-human, toolkit-agnostic verifiability**?

## Context

Under `D-052`, autonomous engineering agents build and review Metrology Maven without human build-time bottlenecks. Existing suites cover focused slices (`UNC.RDL.GEN` numerical oracles, `fid-design` static token contrast, `fid-shlint` GPU readback lints, `fid-xtask bench` dataset provenance), but lack a **unified, holistic, adversarial fitness function** that:

1. Measures the entire system end-to-end across speed, memory, visual readability, prose/report readability, ergonomics, metrology truth, and anti-bloat hygiene.
2. Drives autonomous agents toward ambitious ("stretch / Moonshot") engineering targets without stalling or allowing regressions.
3. Remains **100 % future-proof and toolkit-agnostic**: even as UI frameworks (`D-055`), GPU backends (`D-051`), and AI agents evolve rapidly, physical time, heap allocations, pixel luminance contrast, bounding-box geometry, mathematical error vs. analytical oracles, and canonical SHA-256 digests remain invariant truths.

## Options

| Option | For | Against |
|---|---|---|
| A. Keep isolated per-domain microbenchmarks and manual visual reviews | Low upfront harness work | Leaves blind spots between crates; subjective qualities ("readability", "snappiness") drift without machine-verifiable assertions; no unified optimization target for agents |
| B. **Unified 7-pillar zero-human North Star benchmark and perceptual quality suite with Floor-vs-Moonshot ratchets (`fid-northstar`)** (Accepted) | Turns both speed and perceptual quality into deterministic, un-gameable tests; gives autonomous agents a single ranked scoreboard of Moonshot gaps; prevents regressions via monotonic Floors and anti-gaming invariants | Requires disciplined separation between hardware-dependent wall-clock metrics and deterministic counters so CI never flakes |

## Decision

**Accepted (option B), 2026-11-30, autonomous under founder delegation and D-052.**

1. **Six measured zero-human pillars (P1–P6) plus the autonomous ratchet and scoreboard (P7) (`PLAT.HW.SUITE.NSTAR`):**
   - **P1 Speed & Scale + Deterministic Counters:** Cold/warm latency and throughput for ingest, fitting, GD&T/DRF evaluation, packaging, verification, and 3D/UI rendering, paired with **zero-`unsafe`, hardware-independent deterministic counters** (points processed, solver iterations, payload/output bytes, render pass counts) and safe OS RSS sampling (`/proc/self/statm` or `/proc/self/status`) so CI regressions are flake-free.
   - **P2 Pixel-Verified Visual Readability & Layout Hygiene:** Pure-Rust perceptual checks executed headlessly over rendered RGBA buffers, layout trees, and 3D overlay scenes:
     - pixel-sampled **APCA (Lc)** and **WCAG 2.2** luminance contrast across all themes (`light`, `dark`, `high-contrast`, `shop-floor`) and UI scales (`75%`–`200%`);
     - **zero text clipping, truncation, or sibling bounding-box overlap** and **0.0 px tabular-numeral decimal-column jitter**;
     - **Brettel/Viénot colorblindness (Protanopia, Deuteranopia, Tritanopia) and pure-grayscale separability** (`P-NOCOLOR`);
     - **3D callout legibility** (zero overlapping label boxes, bounded leader-line crossings on 500-label scenes) and minimum click/touch target sizes (`>= 24×24 px` desktop, `>= 44×44 px` kiosk).
   - **P3 Prose, Error & Report Readability:** Automated checks over user-facing errors, docs, and generated inspection reports/CSVs/PDFs: structural actionability (`what failed`, concrete value/limit, remediation), zero raw `Debug`/internal leaks, compliance with `design/reserved-words.json`, Flesch-Kincaid/sentence-length bands, and **100 % numeric round-trip fidelity** between exported report text and the canonical journal.
   - **P4 Headless Ergonomics & AccessKit Completeness:** Automated action-count (KLM) budgets for end-to-end acceptance workflows, 100 % keyboard reachability, 100 % AccessKit role/name/state coverage (including `Tree`/`Table` containers), and crash/power-loss journal recovery.
   - **P5 Metrology Truth & Cross-Platform Determinism:** Maximum residual error against closed-form analytical and arbitrary-precision mathematical ground truth (sub-picometre on exact synthetic geometries; nanometre-class on adversarial stress cases) plus bit-exact `D0` SHA-256 replay invariance across repeated runs and platforms.
   - **P6 Anti-Bloat & Memory Discipline:** Binary size budgets, peak RSS / payload-byte ceilings, zero memory growth across repeated project cycles, and workspace hygiene (`unsafe`, `unwrap`/`expect`/`panic`, `deny.toml` zero-exception steady state).
   - **P7 Autonomous Floor-vs-Moonshot Ratchet & Scoreboard:** All P1–P6 metrics are governed by `benchmarks/targets.toml` (defining each metric's direction, hard **Floor** gate, and ambitious **Moonshot** target) and `benchmarks/baseline.json`. Running `fid-northstar` produces canonical `benchmarks/scoreboard.json` and `benchmarks/SCOREBOARD.md` ranked by Moonshot gap.
2. **Mandatory Anti-Gaming Invariants:**
   - Every performance benchmark MUST assert bit-exact (or oracle-verified) output digests so agents can never trade mathematical accuracy for speed.
   - Every visual/frame benchmark MUST assert non-trivial rendered pixel coverage and non-empty layout hashes so agents can never pass readability or frame-time gates by hiding elements or drawing blank frames.
   - Every CI-gating metric MUST either be hardware-independent (counts, bytes, pixels, errors, digests) or carry a generous deterministic Floor alongside its aggressive Moonshot target so CI stays green while optimization agents push performance monotonically forward.
3. **Layering & Implementation (`PLAT.HW.SUITE.NSTAR`):** Implemented in `crates/fid-northstar` (`tool` layer in `layers.toml`, never imported by any other workspace crate, linking only non-`tool` crates and reading `design/` and other tool outputs as artifacts; `#![forbid(unsafe_code)]`, zero panics, zero unvetted dependencies), wired into `PLAT.HW.SUITE`.
