---
id: PLAT.HW.SUITE.NSTAR
title: Holistic zero-human North Star benchmark, perceptual readability oracle and ratchet harness
level: 4
parent: PLAT.HW.SUITE
kind: task
status: leaf
phase: P1a
size: M
owners: []
claimed_by:
built_in: [fid-northstar]
built_pr: 717
satisfies: [REQ-PLAT.HW.SUITE-001, REQ-PLAT.HW.SUITE-004, REQ-PLAT.HW.SUITE-005]
covers: []
depends_on: [KRN.NUM.FMT, TRUST.PKG.READER, UX.SYSTEM.PKG]
uses_artifacts: [PLAT.HW.SCHEMA, UX.TOKENS.CHECK, UX.TOKENS.COLOR, UX.SYSTEM.PRINC, ECO.DATA.CAT]
side_effect: R1
determinism: D1
cli: []
mcp: []
journal: []
updated: 2026-11-30
---

# PLAT.HW.SUITE.NSTAR: Holistic zero-human North Star benchmark, perceptual readability oracle and ratchet harness

## Purpose

Implements **D-056**: a 100 % automated, zero-human, toolkit-agnostic benchmark and perceptual quality harness (`crates/fid-northstar`) that evaluates Metrology Maven holistically across six measured pillars (P1 speed/scale and deterministic resource counters, P2 pixel-verified visual readability and layout hygiene, P3 prose/error/report readability, P4 headless ergonomics and AccessKit completeness, P5 metrology truth and bit-exact determinism, and P6 anti-bloat and memory discipline) governed by a seventh pillar (P7 autonomous Floor-vs-Moonshot ratchet and scoreboard). Every metric carries a hard **Floor** (CI non-regression gate) and an ambitious **Moonshot** target in `benchmarks/targets.toml`, emitting a ranked `benchmarks/SCOREBOARD.md` and canonical `benchmarks/scoreboard.json` that autonomous optimization agents drive monotonically toward perfection.

## Scope

**In:** `crates/fid-northstar` (`tool` layer in `layers.toml`, linking only non-`tool` crates and reading `design/` tokens and schemas as artifacts; never depended on by any other workspace crate), `benchmarks/targets.toml`, `benchmarks/baseline.json`, and generated `benchmarks/SCOREBOARD.md` / `benchmarks/scoreboard.json`:
1. **P1 Speed, Scale & Deterministic Counters:** end-to-end `fid-slice` pipeline, large-scale `fid-fit` plane/cylinder/ellipse solves, `fid-gps` DRF + tolerance zone evaluation, and `fid-pkg` build + fail-closed verify, recording median/p95 wall time, throughput, deterministic payload/operation/iteration counters, safe OS RSS sampling, and bit-exact `D0` anti-gaming output digests.
2. **P2 Pixel-Verified Visual Readability & Layout Hygiene:** pure-Rust perceptual engine computing **APCA (Lc)** and **WCAG 2.2** contrast on rendered RGBA buffers and `design/tokens` artifacts, **Machado 2009 CVD (Protanopia/Deuteranopia/Tritanopia) + grayscale separability**, 2D layout bounding-box **zero-clipping / zero-overlap / minimum touch-target / 0.0 px tabular-numeral decimal alignment** checks, and **3D callout overlap + leader-line crossing** checks on dense 500-label scenes, guarded by non-trivial pixel-coverage anti-gaming hashes.
3. **P3 Prose, Error & Report Readability:** automated structural actionability audit on typed error strings, reserved-word lint against `design/reserved-words.json`, Flesch-Kincaid / sentence-length readability checks, and 100 % numeric round-trip verification of exported AS9102 Form 3 CSV / report payloads against the canonical journal.
4. **P4 Headless Ergonomics & AccessKit Invariants:** declarative widget-tree and workflow auditor checking 100 % keyboard reachability, 100 % AccessKit role/name/state completeness (`Tree`/`Table` containers), and KLM action-count budgets.
5. **P5 Metrology Truth & Determinism Oracle:** closed-form analytical ground-truth residual checks (sub-picometre exact geometry; nanometre-class noisy/outlier stress) and multi-run bit-exact `D0` SHA-256 package invariance.
6. **P6 Anti-Bloat & Hygiene Audit:** static workspace hygiene audit (`unsafe_code = "forbid"`, panic/unwrap denials, payload and RSS ceilings).
7. **P7 Autonomous Floor-vs-Moonshot Ratchet & Scoreboard:** `run`, `check`, and `ratchet` CLI subcommands reading `benchmarks/targets.toml` and `benchmarks/baseline.json` and emitting canonical `scoreboard.json` and `SCOREBOARD.md`.
**Out:** physical hardware reference-machine dispatch (`PLAT.HW.RUN.PIPE`), external dataset hosting (`ECO.DATA`), GUI toolkit rendering (`VIZ.SHELL`), linking any `tool`-layer crate (`LAYER-TOOL`).

## Requirements

- **REQ-PLAT.HW.SUITE.NSTAR-001** When `fid-northstar run` executes, the harness shall run all registered zero-human benchmarks across measured pillars P1–P6 without network access or human input and emit canonical `scoreboard.json` and `SCOREBOARD.md` reports (P7).
- **REQ-PLAT.HW.SUITE.NSTAR-002** Every performance benchmark shall verify a deterministic mathematical oracle or bit-exact `D0` output digest alongside hardware-independent operation and byte counters, failing immediately with `NS-ANTI-GAME` on any digest mismatch.
- **REQ-PLAT.HW.SUITE.NSTAR-003** The perceptual readability engine shall compute APCA (Lc), WCAG 2.2 luminance contrast, 4-vision CVD + grayscale separability, 2D layout clipping/overlap/target-size/tabular-alignment findings, and 3D callout overlap/crossing counts over rendered RGBA buffers and layout descriptors, failing closed if pixel coverage drops below the anti-gaming minimum.
- **REQ-PLAT.HW.SUITE.NSTAR-004** The prose and report auditor shall verify error actionability, zero raw `Debug` leaks, `design/reserved-words.json` compliance, readability bands, and 100 % numeric round-trip fidelity between exported report CSV values and the canonical journal.
- **REQ-PLAT.HW.SUITE.NSTAR-005** When `fid-northstar check` compares measured results against `benchmarks/targets.toml` and `benchmarks/baseline.json`, the command shall exit non-zero on any CI-gated Floor violation while emitting a deterministic Moonshot-gap ranking.
- **REQ-PLAT.HW.SUITE.NSTAR-006** When `fid-northstar ratchet` updates `benchmarks/baseline.json`, the tool shall monotonically tighten Floors only when verified measurements improve with zero regressions and zero oracle failures.

## Acceptance criteria

- **AC-1** Given `benchmarks/targets.toml` and workspace fixtures, when `cargo run --release -p fid-northstar -- run --targets benchmarks/targets.toml --out <dir>` runs, then `scoreboard.json` and `SCOREBOARD.md` are written with measured values across pillars P1–P6 and zero oracle failures.
- **AC-2** (anti-gaming) Given a tampered benchmark output digest or a blank RGBA frame passed to the perceptual verifier, when evaluated, then the harness fails closed with `NS-ANTI-GAME`.
- **AC-3** (perceptual readability) Given synthetic rendered frames and layout trees with (a) low-contrast text, (b) clipped text outside parent bounds, (c) overlapping 3D callouts, (d) misaligned decimal columns, or (e) indistinguishable deuteranopia status chips, then each defect is detected deterministically with its exact finding code and coordinates.
- **AC-4** (report & error readability) Given `fid-slice` demo CSV + journal outputs and test error strings containing raw `Debug` leaks or missing remediation, then valid `fid-slice` outputs pass 100 % numeric round-trip while defective errors fail with typed `NS-READ-*` codes.
- **AC-5** (ratchet & floor gate) Given a result violating a Floor threshold in `targets.toml`, then `fid-northstar check` exits non-zero naming the regressed metric ID; given an improved verified result, `ratchet` tightens the baseline monotonically and never loosens a Floor.

## Design

- **Registry command(s):** none (tooling harness, `tool` layer, invoked via `fid-northstar` CLI; never linked by other crates under `LAYER-TOOL`).
- **Data structures:** `TargetSpec { id, pillar, unit, direction: LowerIsBetter | HigherIsBetter, floor, moonshot, ci_gated, anti_gaming }`; `MetricMeasurement { id, value, unit, status: MoonshotMet | FloorMet | FloorFailed, gap_pct, digest, detail }`; `RgbaImage { width, height, pixels: Vec<u8> }`; `LayoutBox { id, parent_id, rect, text_bounds, role, accessible_name, keyboard_reachable, decimal_anchor_x }`; `Callout3d { id, box_rect, anchor, tip }`; `Scoreboard { schema, revision, pillars, metrics, ranked_gaps }`.
- **Algorithm:** pure-Rust APCA W3 0.0.98G-4g contrast and WCAG 2.2 relative luminance; Machado et al. 2009 sRGB dichromacy simulation (as implemented in `fid-design`) + CIELAB ΔE76/luminance separation; exact 2D AABB clipping/overlap and segment-segment intersection for 3D leader-line crossings; Flesch-Kincaid syllable estimator and structural error rubric; deterministic SplitMix64 synthetic point-cloud and 500-callout scene generators; zero-`unsafe` resource telemetry via deterministic payload/operation/iteration counters plus safe OS RSS reading (`/proc/self/status` on Linux); canonical RFC 8785 JSON via `fid-canon`.
- **Errors:** typed `NorthStarError` (`NS-CONFIG`, `NS-ANTI-GAME`, `NS-FLOOR-FAIL`, `NS-ORACLE`, `NS-READ`, `NS-IO`).
- **Determinism:** D1 for perceptual/oracle/counter/report checks (`BTreeMap` only, rounded deterministic formatting); N for wall-clock timings (paired with deterministic operation/byte counters for flake-free CI Floors).
- **Performance budget:** full `fid-northstar run` completes in `< 15 s` in release mode on CI runners [unverified until measured].
- **Crate:** `fid-northstar` (`tool` layer in `layers.toml`).

## Test fixtures

Project-authored deterministic generators (SplitMix64) inside `fid-northstar`, `fid-slice` demo inspection pipeline, and `design/tokens` + `design/reserved-words.json` read as repository artifacts (zero external downloads).

## Build prompt

> Create crate `fid-northstar` (`tool` layer in `layers.toml`, linking only non-`tool` crates—never `fid-design`, `fid-platform`, or `fid-rdl-gen` under `LAYER-TOOL`—and never imported by any other workspace crate) plus `benchmarks/targets.toml`, `benchmarks/baseline.json`, and initial generated `benchmarks/SCOREBOARD.md` implementing `D-056`:
> 1. P1 Speed/Scale + zero-`unsafe` deterministic operation/payload-byte counters and safe OS RSS sampling over real `fid-slice`, `fid-fit`, `fid-gps`, `fid-num`, `fid-kdec`, and `fid-pkg` pipelines with bit-exact `D0` anti-gaming digest checks;
> 2. P2 Pure-Rust perceptual visual readability engine (APCA Lc + WCAG 2.2 pixel contrast over RGBA buffers and `design/tokens` artifacts, Machado 2009 Protanopia/Deuteranopia/Tritanopia + grayscale separability, 2D layout zero-clipping/zero-overlap/target-size/0.0 px tabular-decimal-alignment checks, and 500-label 3D callout overlap + leader-line crossing checks) with pixel-coverage anti-gaming guard;
> 3. P3 Prose, error-message actionability, `design/reserved-words.json` compliance, Flesch-Kincaid readability, and 100 % `fid-slice` CSV-vs-journal numeric round-trip auditor;
> 4. P4 Headless ergonomics & AccessKit completeness auditor (keyboard reachability, container roles `Tree`/`Table`, KLM action-count budget);
> 5. P5 Metrology truth oracle (closed-form analytical exact & noisy synthetic plane/cylinder/DRF residuals + multi-run `D0` package digest invariance);
> 6. P6 Anti-bloat & hygiene auditor (workspace `unsafe`/`unwrap` checks, payload/RSS ceilings) and P7 Floor-vs-Moonshot ratchet evaluator (`run`, `check`, `ratchet`) writing canonical `scoreboard.json` and `SCOREBOARD.md`.
> Verify AC-1..AC-5 with unit and integration tests. Rules: CONSTITUTION §8 (`#![forbid(unsafe_code)]`, `[lints] workspace = true`, zero `unwrap`/`expect`/`panic` in non-test code, `BTreeMap` only), zero unvetted third-party crates, passes `cargo test`, `cargo clippy -- -D warnings`, `cargo fmt --check`, `cargo xtask layers`, `cargo xtask lint-crate-graph`, `cargo xtask kernel-allow`, and `python3 tools/scope.py check`.

## Open questions

- Future PRs (`VIZ.SHELL.SPKGPUI`, `VIZ.SHELL.DOCK.HOST`, `PLAT.HW.SUITE.RENDER`, `RPT.FORMS`) export live rendered RGBA buffers, AccessKit dumps, PDF rasterisations, and binary sizes as artifacts audited out-of-process by `fid-northstar` without changing the Floor/Moonshot schema.

## Children

_Leaf: none._
