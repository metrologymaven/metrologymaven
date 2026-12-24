---
id: D-070
title: Native fid-desktop host separation, official upstream Zed gpui 0.3.0 spike migration path, and Rust Edition 2024 readiness
status: accepted
raised_by: Wave 4 desktop architecture and D-057 Addendum resolution (VIZ.SHELL, PLAT)
amends: [D-055, D-057]
blocks: []
decide_by: 2026-12-24
updated: 2026-12-24
---

# D-070: Native fid-desktop host separation, official upstream Zed gpui 0.3.0 spike migration path, and Rust Edition 2024 readiness

**Status: ACCEPTED 2026-12-24, autonomous under founder delegation and D-052.** Amends `D-055` and `D-057`.

## Question

The `D-057` Addendum (2026-12-12) recorded two unresolved architectural tensions: (1) `D-055` placed GPUI inside `fid-shell`, whereas `D-057` kept `fid-shell` on Rust `1.89` with zero GPUI or `ttf-parser` dependency, leaving desktop integration requiring a separate host/adapter crate and decision; and (2) `fid-spike-gpui` pinned the single-owner community fork `gpui-fast 0.1.20`, which is forbidden in product crates. With official upstream Zed standalone `gpui 0.3.0` now published on crates.io (`2026-12-09`), how should Metrology Maven structure its native desktop host (`fid-desktop`), define a safe migration path off the `gpui-fast` fork without widening shipped-crate advisory exposure or breaking `deny_scope` CI, and preserve the Rust `1.89` MSRV alongside an eventual Rust Edition 2024 workspace migration?

## Context

1. **Toolkit-neutral `fid-shell` is built and verified on Rust `1.89`:** `crates/fid-shell` (`viewer` layer, `[surfaces]` crate) currently implements `DockHost`, `ThemeRuntime` / `ThemeTokens` / `UiScale` (4 themes × 6 scale steps `75%–200%`), `PaletteIndex`, `GuiActionRegistry`, `ResultsPanel`, `ProblemsPanel` with `FixService`, `AccessKit` tree export, `ExternalViewportSurface`, `ShellBus`, and the 4×4 `audit-ui` matrix exporter (`MATRIX_SCALES`) with zero `unsafe`, zero GPUI dependency, zero `ttf-parser` dependency, and strict Rust `1.89` MSRV compliance. (`VIZ.SHELL.TREE.ELTREE` is not yet built.)
2. **Official upstream Zed `gpui 0.3.0` core vs. windowed platform crates (verified `2026-12-24` via crates.io API):**
   - **Core crate (`gpui 0.3.0`):** licence `Apache-2.0`, repository `https://github.com/zed-industries/gpui`, published `2026-12-09`, owned by `github:zed-industries:crates-io` (Zed Industries maintainers). Its direct normal dependencies include `image ^0.25.1` with `default_features = false` (avoiding `avif`/`rav1e`/`paste` `RUSTSEC-2024-0436`), `jiff ^0.2` (no direct `chrono`), `accesskit ^0.24.0`, `taffy =0.16.1`, `resvg ^0.49`, and `ttf-parser ^0.25` (`RUSTSEC-2026-0192`, unmaintained, not a vulnerability), with `rust_version: null`. Full transitive `cargo deny check all` compliance across all targets/features, exact MSRV, and headless `a11y_init` support for `gpui 0.3.0` have not yet been tested in this repository `[unverified]`.
   - **OS windowing & GPU crates remain blocked for zero-advisory product builds:** `gpui 0.3.0` core exposes no native OS windowing backend (`wayland` and `font-kit` are empty stub features, and `x11 = ["scap?/x11"]` forwards only to optional screen capture). Zed's companion crate `gpui_platform_linux 0.3.0` enables `accesskit_unix ^0.22` (which pulls `zbus ^5.5` and `atspi ^0.29` -> `RUSTSEC-2026-0370/371/372`) and `gpui_renderer_wgpu =0.3.0` under its default `wayland`/`x11` features (and under `deny.toml`'s `[graph] all-features = true`), while `gpui_renderer_wgpu 0.3.0` pulls `wgpu ^31.0.1` (conflicting with `fid-render`'s `wgpu 27`) plus direct `ttf-parser ^0.25` (and `notify-rust 4.19.1` carries optional macOS `chrono ^0.4` relevant under `all-features = true`). Those crates therefore cannot enter shipped crates without re-introducing retired `D-044` advisories or splitting the `wgpu` stack.
3. **Need for a live end-to-end native desktop host on Rust `1.89` without advisory ignores:** Metrology Maven needs a shippable, testable native desktop composition host (`fid-desktop`, obeying `ECO.APPS.POLICY` thin `app`-layer entry point rules) that wires `fid-shell` (including its `NoAdapter` `PresentedFrame::SoftwareRgba` fallback) + `fid-render` (visibility-buffer `wgpu 27` compute point splatting, OKLab Eye-Dome Lighting, and `Backend::Software` adapter support, paired with `fid-render-oracle` for deterministic CPU reference rasterization) + `fid-bus` / `fid-slice` / `services`-layer `fid-io-*` / `fid-pkg` / `fid-verify` end-to-end while staying on Rust `1.89`, zero `unsafe`, and zero `deny.toml` advisory ignores.
4. **Rust Edition 2024 compatibility with Rust `1.89` MSRV:** Rust Edition 2024 stabilized in Rust `1.85.0`, strictly below our workspace MSRV (`1.89`) and `kernel-build/rust-toolchain.toml` (`1.89.0`, `KRN.MAN.REPRO`). Migrating the workspace to `edition = "2024"` keeps `1.89` MSRV intact, provided existing test calls to `std::env::set_var` / `remove_var` (`crates/fid-bus/tests/port.rs` and `crates/fid-compose/tests/identity.rs`), which become `unsafe` in Edition 2024 and are forbidden by `[workspace.lints.rust] unsafe_code = "forbid"`, are replaced with safe isolated checks.

## Options

| Option | For | Against |
|---|---|---|
| A. Pull `gpui 0.3.0` + `gpui_platform` directly into `fid-shell` and bump workspace MSRV to `1.100` | Matches literal pre-Addendum `D-055` wording | Breaks Rust `1.89` MSRV across `fid-shell`; re-introduces `accesskit_unix`/`zbus 5` (`RUSTSEC-2026-0370/371/372`) and `wgpu 31` conflict; leaks `ttf-parser` into `viewer` layer |
| B. Keep `gpui-fast 0.1.20` indefinitely and build no `app`-layer desktop host until upstream drops `ttf-parser` and `zbus 5` | Zero `deny_scope` churn | Leaves `D-057` Addendum unresolved (community fork pin, no end-to-end native desktop host wiring `fid-shell` + `fid-render` + live kernel) |
| C. **Keep `fid-shell` strictly headless on Rust `1.89`, authorize `fid-desktop` (`app` layer, Rust `1.89`, zero advisories), restrict `RUSTSEC-2026-0192` strictly to `fid-spike-gpui` with a transitional `gpui-fast` -> official Zed `gpui 0.3.0` core path, and gate any shipped GPUI windowing adapter on upstream clearing `ttf-parser`/`accesskit_unix` (`zbus 5`)/`wgpu`** (Accepted) | Resolves both `D-057` Addendum items cleanly; delivers a shippable end-to-end `fid-desktop` host immediately with zero `unsafe`, zero advisories, and Rust `1.89` MSRV; keeps `D-044`/`D-057` shipped-crate zero-advisory guarantee intact; avoids CI breakage during spike migration | Defers shipped native GPUI OS windowing chrome to a dedicated future adapter once upstream clears `ttf-parser`, `accesskit_unix`/`zbus 5`, and `wgpu` version alignment |

## Decision

**Accepted (option C), 2026-12-24, autonomous under founder delegation and D-052.** Amends `D-055` (§2 isolation boundary) and `D-057` (upstream crate preference and product separation). Does **not** relax `D-044` rules 3–4 or `D-057` Consequences' prohibition on `ttf-parser` in shipped crates.

1. **`fid-shell` stays strictly headless, toolkit-neutral, and Rust `1.89` (`viewer` layer):**
   - `crates/fid-shell` shall never depend on any GPUI crate (`gpui`, `gpui-fast`, or `gpui-pre`) or any advisory-ignored crate (`ttf-parser`). It remains the single source of truth for `DockHost`, `PanelUi`, `ExternalViewportSurface`, `ShellBus`, `ThemeRuntime`/`ThemeTokens`/`UiScale`, `ResultsPanel`, `ProblemsPanel`, `PaletteIndex`, `GuiActionRegistry`, `AccessKit` tree export, and `audit-ui` matrix export (plus future `VIZ.SHELL.*` panels such as `VIZ.SHELL.TREE.ELTREE`).
2. **Authorize `crates/fid-desktop` (`app` layer, Rust `1.89`, zero advisories, zero `unsafe`):**
   - `fid-desktop` is the live native desktop host binary sitting in `layers.toml` at layer `app` (strictly never linked by `kernel`/`model`/`viewer` crates and never linking `tool`-layer crates such as `fid-northstar` or `fid-io-corp`, obeying `LAYER-TOOL`). Reusable desktop host logic may live in a `viewer`-layer helper crate so `crates/fid-desktop/src/main.rs` remains a thin composition root complying with `ECO.APPS.POLICY` (`cargo xtask apps-policy`).
   - `fid-desktop` composes `fid-shell` + `fid-render` (`wgpu 27` GPU + `Backend::Software`, with `fid-render-oracle` for deterministic CPU reference rasterization and `fid-shell`'s `PresentedFrame::SoftwareRgba` `NoAdapter` fallback) + `fid-bus` / `fid-slice` / `services`-layer `fid-io-*` / `fid-pkg` / `fid-verify`, obeying `CONSTITUTION C1`/`C2`/`C3` (values of record computed on deterministic CPU via typed command handlers; GPU strictly presentation-only; shell mutations routed through `ShellBus` / `fid-bus`).
   - `fid-desktop` inherits `[lints] workspace = true` (`unsafe_code = "forbid"`, zero non-test `unwrap`/`expect`/`panic`, `BTreeMap`/`BTreeSet` only) and introduces **zero** `deny.toml` advisory ignores.
3. **Spike-only migration path from `gpui-fast` fork to official upstream Zed `gpui 0.3.0`:**
   - The `gpui-fast` and `gpui-pre` community forks remain forbidden in all product crates (with a follow-up `[bans]` entry in `deny.toml` once `fid-spike-gpui` migrates off `gpui-fast`).
   - `RUSTSEC-2026-0192` (`ttf-parser`, unmaintained, not a vulnerability, unchanged `LATEST_EXPIRY = 2027-03-01`) remains **strictly confined to the throwaway spike crate `fid-spike-gpui`**. No shipped crate (including `fid-shell`, `fid-desktop`, or any future `fid-desktop-gpui` windowed adapter) may pull `ttf-parser`, `accesskit_unix`/`zbus 5` (`RUSTSEC-2026-0370/371/372`), `chrono` (`RUSTSEC-2026-0543`), or a second major `wgpu` version without upstream resolution or a separate explicit decision.
   - Migrating `fid-spike-gpui` from `gpui-fast 0.1.20` to official Zed `gpui 0.3.0` core (after verifying `cargo deny check all`, MSRV, and headless `a11y_init` on `gpui 0.3.0`) shall follow a CI-safe, non-breaking PR sequence:
     1. **Pure tooling PR 1:** update `deny.toml` and `crates/fid-xtask/src/deny_scope.rs` to permit `fid-spike-gpui` to reach `ttf-parser` transitionally via either `gpui-fast` or `gpui` (preserving `deny_scope` pass on the existing workspace graph and keeping total ignores `== 1` and `LATEST_EXPIRY = 2027-03-01`).
     2. **Spike code PR:** switch `crates/fid-spike-gpui/Cargo.toml` from `gpui-fast` to official Zed `gpui 0.3.0` core and pass all `VIZ.SHELL.SPKGPUI` tests.
     3. **Pure tooling PR 2:** remove `gpui-fast` from `deny.toml` and `crates/fid-xtask/src/deny_scope.rs` (and ban `gpui-fast` / `gpui-pre` in `[bans]`).
     4. **Pure CI PR (only if needed):** if MSRV exclusions in `.github/workflows/rust.yml` change, land them in a dedicated pure CI PR (`ECO.CI.GATES` `CI-MIXED`).
   - As soon as upstream `gpui` removes `ttf-parser`, `RUSTSEC-2026-0192` shall be deleted from `deny.toml` and `fid_xtask::deny_scope`, ratcheting `p6.hygiene.deny_advisory_ignores` to `0` (`D-056` Moonshot).
4. **Rust Edition 2024 migration rules:**
   - Workspace migration to `edition = "2024"` shall keep `[workspace.package] rust-version = "1.89"` and `kernel-build/rust-toolchain.toml` (`1.89.0`) intact, eliminate all `std::env::set_var` / `remove_var` test calls without adding any `unsafe` exception, and land in its own clean choreography PR (never mixed with feature or spec changes).

## Consequences

- **Immediate unblock of Wave 4 native desktop host:** `crates/fid-desktop` can be built and verified on Rust `1.89` with zero advisory exceptions, zero CI workflow edits, and full `fid-northstar` compliance.
- **Zero shipped-crate supply-chain relaxation:** `D-044` and `D-057`'s hard guarantee that zero shipped crates reach `ttf-parser` or `zbus 5` remains intact; `gpui_platform_linux` and `gpui_renderer_wgpu` remain blocked from shipped crates until upstream resolves `accesskit_unix`/`zbus 5`, `ttf-parser`, optional `chrono`, and `wgpu` alignment.
- **CI-safe fork retirement:** Transitional dual-via scoping in `fid_xtask::deny_scope` guarantees zero CI failures while migrating `fid-spike-gpui` off the single-owner `gpui-fast` fork onto official upstream Zed `gpui 0.3.0`.
- **Clean PR boundaries preserved:** This PR contains only `decisions/D-070-desktop-app-host-and-official-gpui.md` (zero code, tooling, or CI edits).
- **Follow-up spec updates:** `spec/CONSTITUTION.md` §2 (when `fid-desktop` / future windowed adapter is wired into the architecture diagram) and `spec/viz/shell/spkgpui/NODE.md` (when `fid-spike-gpui` migrates to `gpui 0.3.0`).
