---
id: D-057
title: Scoped ttf-parser advisory exception and MSRV 1.100 allowance for the GPUI spike
status: accepted
raised_by: VIZ.SHELL.SPKGPUI preparation (D-055), cargo-deny and MSRV checks
amends: [D-044, D-055]
blocks: []
decide_by: 2026-12-02
updated: 2026-12-12
---

# D-057: Scoped ttf-parser advisory exception and MSRV 1.100 allowance for the GPUI spike

**Status: ACCEPTED 2026-12-02, autonomous under founder delegation and D-052.** Amends `D-044` and `D-055`.

## Question

Live crates.io GPUI packages (`gpui-fast 0.1.20` and `gpui-pre 0.3.15`) both still depend on `ttf-parser 0.25.1` (`RUSTSEC-2026-0192`, *unmaintained*, not a vulnerability) and require Rust `1.100.0` standard library APIs (`std::mem::DropGuard`, `str::trim_prefix`), whereas the workspace MSRV is `1.89` (`Cargo.toml`) and `D-044` restricts `RUSTSEC-2026-0192` solely to `fid-spike-ui -> epaint`. Which GPUI crate should `VIZ.SHELL.SPKGPUI` (`crates/fid-spike-gpui`) pin, how should `deny.toml`, `fid_xtask::deny_scope`, and CI MSRV gates scope those exceptions without weakening `D-044` or `D-056`, and how should the legacy `egui` spike dependencies and `D-044` Linux `zbus` ignores be retired once `VIZ.SHELL.SPKGPUI` passes?

## Context

Live crates.io, local registry, and `rustsec/advisory-db` audits on `2026-12-02` established the exact supply-chain, MSRV, and headless-accessibility matrix for published GPUI crates:

| Crate | Version | Licence | Real MSRV (verified in source) | Built-in `accesskit` | Active RustSec advisories (all targets, all features) | Linux `oo7` / `zbus 5` | `wgpu` |
|---|---|---|---|---|---|---|---|
| `gpui-fast` (core + `test-support` or safe headless platform) | `0.1.20` | `Apache-2.0` | `1.100.0` (`DropGuard`, `trim_prefix`) | `0.24.1` (headless `GPUI_A11Y_ACTIVE=1` built in) | **1 only:** `RUSTSEC-2026-0192` (`ttf-parser 0.25.1`, unmaintained); uses `jiff 1.0.3` (`Unlicense OR MIT`), **zero `chrono`** | **None** | **None** (`fid-render` keeps `wgpu 27`) |
| `gpui-pre` (core) | `0.3.15` | `Apache-2.0` | `1.100.0` (`DropGuard`, `trim_prefix`) | `0.25.2` (`TestWindow` lacks `a11y_init`) | **2:** `RUSTSEC-2026-0192` (`ttf-parser 0.25.1`) and **`RUSTSEC-2026-0543`** (`chrono 0.4`, unmaintained `2026-09-14`, `patched = []`) | **None** | **None** |
| `gpui-pre-linux` / `gpui-pre-platform` / `gpui-kit` | `0.3.15` / `0.12.0` | `Apache-2.0` | `1.100.0` | via `gpui-pre` + optional `accesskit_unix` | `0192`, `0543`, and **`0370` / `0371` / `0372`** (`zvariant`, `zbus_names`, `zvariant_derive`) | **Yes** (`oo7 ^0.6` -> `zbus 5`) | via platform (`wgpu 30` optional) |
| `gpui-pre-wgpu` | `0.3.15` | `Apache-2.0` | `1.100.0` | via `gpui-pre` | `0192` and `0543` | **None** | `wgpu ^30.0.1` (conflicts with `fid-render` `wgpu 27`) |
| `gpui` (standalone) | `0.2.2` | `Apache-2.0` | ed2024 | **None** | legacy `cosmic-text` / `oo7 ^0.5` | **Yes** (`oo7 ^0.5`) | legacy |

Five constraints shape the decision:

1. **North Star hygiene floor (`D-056`, `PLAT.HW.SUITE.NSTAR`):** `deny.toml` currently holds four `D-044` ignores (`RUSTSEC-2026-0192`, `-0370`, `-0371`, `-0372`), and `p6.hygiene.deny_advisory_ignores` enforces a CI floor of `4`. Pinning `gpui-pre 0.3.15` would pull direct non-optional `chrono 0.4` (`RUSTSEC-2026-0543`, unmaintained, no patched release), pushing `deny_advisory_ignores` to `5` while `D-044` remains active. By contrast, `gpui-fast 0.1.20` shares the `gpui-pre-* =0.3.15` core crates (`gpui-pre-collections`, `gpui-pre-shared-string`, `gpui-pre-util`, `gpui-pre-http-client`, `gpui-pre-refineable`, `gpui-pre-sum-tree`), replaces `chrono` with `jiff 1.0.3` (`Unlicense OR MIT`, zero advisories), and pulls only `RUSTSEC-2026-0192` (`ttf-parser 0.25.1`), which is already present in `deny.toml`.
2. **Headless AccessKit activation (`VIZ.SHELL.SPKGPUI` AC-3):** In `gpui-pre 0.3.15`, `TestWindow` does not override `PlatformWindow::a11y_init`, so headless `debug_a11y_tree_json()` stays inactive without custom cross-platform `Platform`/`PlatformWindow` glue. In `gpui-fast 0.1.20`, `fast::retained::begin_frame` invokes `fast::a11y::new_frame` before `a11y.sync_active_flag()`, activating AccessKit natively in headless contexts when `GPUI_A11Y_ACTIVE=1` is set.
3. **`D-044` rule 4 and single-root `deny_scope`:** `D-044` rule 4 prohibits widening an existing ignore entry without a new decision, and `crates/fid-xtask/src/deny_scope.rs` currently hardcodes one `SCOPED_ROOT = "fid-spike-ui"` and one flat `targets` set for `escaped_scope`. Naively skipping both spike crates in a single flat set would allow `fid-spike-gpui` to pull `zvariant`, `zbus_names`, and `zvariant_derive` (`RUSTSEC-2026-0370/371/372`).
4. **Workspace MSRV `1.89` vs GPUI MSRV `1.100`:** Both `gpui-fast 0.1.20` and `gpui-pre 0.3.15` use `std::mem::DropGuard` (`src/app.rs`) and `str::trim_prefix` (`derive_inspector_reflection.rs`), stabilized in Rust `1.100.0` (matching upstream `rust-toolchain.toml = "1.100.0"`). `[workspace.package] rust-version = "1.89"` (`Cargo.toml`) and `kernel-build/rust-toolchain.toml` (`1.89.0`, `KRN.MAN.REPRO`) govern all existing workspace crates and the `.github/workflows/rust.yml` `msrv` job. Raising the workspace MSRV to `1.100` for a throwaway spike would trigger MSRV-gated clippy churn across all existing crates and diverge from the reproducible kernel toolchain pin. Under `ECO.CI.GATES` (`REQ-ECO.CI.GATES-003`, `CI-MIXED` in `crates/fid-xtask/src/ci_plan.rs`), `.github/workflows/rust.yml` edits must live in a dedicated pure CI PR.
5. **Retiring `egui` without violating `tools/scope.py` or PR boundaries:** `spec/viz/shell/spktree/NODE.md` declares `built_in: [fid-spike-ui]` and `built_pr: 208`; `tools/scope.py check` errors if `crates/fid-spike-ui/Cargo.toml` is deleted while `built_in` still names it. In `crates/fid-spike-ui/Cargo.toml`, `egui`, `egui-winit`, `egui-wgpu`, `wgpu`, `winit`, and `pollster` are strictly `[dev-dependencies]` for `examples/{tree10k,rptcanvas,chartable}.rs`, while the library itself depends only on `fid-hal-idl`.

## Options

| Option | For | Against |
|---|---|---|
| A. Wait for a future standalone `gpui` release with zero `ttf-parser` and MSRV `1.89` | Zero changes to `deny_scope` or `msrv` CI | Indefinitely stalls `VIZ.SHELL.SPKGPUI` and `D-055`; upstream moved off Rust `1.89` in early 2026 and already pins `1.100.0` |
| B. Pin `gpui-pre 0.3.15` (or `gpui-kit`), add `RUSTSEC-2026-0543` (`chrono`) to `deny.toml`, and raise workspace MSRV to `1.100` | Tracks `gpui-pre` directly | Breaks `p6.hygiene.deny_advisory_ignores <= 4` floor (`4 -> 5`); `TestWindow` lacks `a11y_init`; `gpui-kit` re-introduces `oo7`/`zbus 5` (`0370..0372`); triggers workspace-wide clippy/MSRV churn |
| C. **Pin `gpui-fast 0.1.20` core, scope `RUSTSEC-2026-0192` strictly to `fid-spike-gpui -> gpui-fast` with unchanged expiry `2027-03-01`, generalize `deny_scope` per advisory, allow `rust-version = "1.100"` strictly on `fid-spike-gpui` with a pure CI PR, and authorize immediate post-spike `egui` + `zbus` retirement** (Accepted) | Keeps `deny_advisory_ignores == 4` during transition and ratchets `4 -> 1` immediately after `SPKGPUI`; keeps `0370..0372`/`chrono`/`wgpu 30` provably out of `fid-spike-gpui`; preserves Rust `1.89` across all existing crates and `kernel-build`; isolates GPUI behind `ExternalViewportSurface` + `PanelUi` | Keeps one scoped, dated `ttf-parser` unmaintained ignore (`<= 2027-03-01`) and a per-crate `1.100` MSRV exclusion for `fid-spike-gpui` until upstream drops `ttf-parser` |

## Decision

**Accepted (option C), 2026-12-02, autonomous under founder delegation and D-052.** Amends `D-044` (rule 4 and single-root `SCOPED_ROOT` scope for `RUSTSEC-2026-0192` only) and `D-055` (§3 spike gate allowances and §4 retirement path).

1. **Pin `gpui-fast 0.1.20` core for `crates/fid-spike-gpui`:**
   - `VIZ.SHELL.SPKGPUI` (`crates/fid-spike-gpui`) pins `gpui-fast 0.1.20` (`Apache-2.0`, core + `test-support` or a safe headless platform implementation, built on `gpui-pre-* =0.3.15` core crates, `accesskit 0.24.1`, `jiff 1.0.3`, zero `chrono`, zero `oo7`/`zbus 5`, zero `wgpu 30`) behind `D-055`'s toolkit-neutral `ExternalViewportSurface` and `PanelUi` traits.
   - `gpui-pre 0.3.15` is rejected for `VIZ.SHELL.SPKGPUI` because non-optional `chrono` (`RUSTSEC-2026-0543`, unmaintained) would push `p6.hygiene.deny_advisory_ignores` past the CI floor (`4`) and `TestWindow` lacks `a11y_init`.
   - `gpui-pre-linux`, `gpui-pre-platform`, and `gpui-kit` are rejected for `VIZ.SHELL.SPKGPUI` because `oo7`/`zbus 5` would pull `RUSTSEC-2026-0370/371/372`; `gpui-pre-wgpu` is excluded so `fid-render` remains on a single `wgpu 27` stack.
2. **Scoped `RUSTSEC-2026-0192` (`ttf-parser`) exception; zero `zbus` expansion:**
   - `RUSTSEC-2026-0192` (`ttf-parser 0.25.1`, unmaintained, not a vulnerability) is scoped to `fid-spike-gpui` strictly through `gpui-fast` alongside `D-044`'s transitional `fid-spike-ui -> epaint` path.
   - The expiry stays **2027-03-01** (not extending `D-044`'s `LATEST_EXPIRY`) or upstream removal of `ttf-parser`, whichever comes first.
   - `RUSTSEC-2026-0370` (`zvariant`), `RUSTSEC-2026-0371` (`zbus_names`), and `RUSTSEC-2026-0372` (`zvariant_derive`) remain strictly confined to `fid-spike-ui -> accesskit_unix` and are provably forbidden from `fid-spike-gpui` and every other workspace crate.
   - Total ignored advisories in `deny.toml` remain `4` during transition (zero new advisory IDs added).
3. **Fail-closed enforcement via generalized `fid_xtask::deny_scope` (separate pure tooling PR):**
   - In its own pure tooling PR (never mixed with spec or spike crate code), generalize `crates/fid-xtask/src/deny_scope.rs` (plus unit/integration tests and `deny.toml` reason text for `RUSTSEC-2026-0192`) to enforce per-advisory `(root, via)` pairs and `escaped_scope` grouped by each advisory's `allowed_roots` set.
   - `fid-spike-gpui` must fail `bypass_path` if it reaches `ttf-parser` without going through `gpui-fast` (including by depending on `fid-spike-ui`), and must fail `escaped_scope` if it reaches `zvariant`, `zbus_names`, or `zvariant_derive`.
   - All existing `D-044` `relaxed_config` invariants remain unchanged: no new keys in `[advisories]` or `[graph]`, `yanked = "deny"`, `all-features = true`, `stale_ignore`, `unlisted_ignore`, and monotonic `effective_today` expiry checks remain fail-closed.
4. **Scoped `rust-version = "1.100"` allowance on `crates/fid-spike-gpui` and pure CI PR:**
   - Authorize `rust-version = "1.100"` strictly in `crates/fid-spike-gpui/Cargo.toml` (required by `std::mem::DropGuard` and `str::trim_prefix` in `gpui-fast 0.1.20` / `gpui-pre 0.3.15`).
   - Keep `[workspace.package] rust-version = "1.89"` (`Cargo.toml`) and `kernel-build/rust-toolchain.toml` (`1.89.0`, `KRN.MAN.REPRO`) intact across all existing workspace crates.
   - Authorize a dedicated 1-file pure CI PR (obeying `ECO.CI.GATES` `CI-MIXED` isolation) excluding `fid-spike-gpui` from the Rust `1.89` `msrv` job in `.github/workflows/rust.yml`, while building and testing `fid-spike-gpui` on Rust `1.100`/stable in CI.
5. **Retiring `egui` and `RUSTSEC-2026-0370/371/372` immediately after `VIZ.SHELL.SPKGPUI` passes:**
   - Once `VIZ.SHELL.SPKGPUI` passes all acceptance criteria, retire `egui` (`egui`, `egui-winit`, `egui-wgpu`, `winit`, `pollster`) and remove `RUSTSEC-2026-0370`, `-0371`, and `-0372` from `deny.toml` and `fid_xtask::deny_scope`, narrowing `RUSTSEC-2026-0192` solely to `fid-spike-gpui -> gpui-fast` and ratcheting `p6.hygiene.deny_advisory_ignores` down (`4 -> 1`, and `-> 0` once upstream removes `ttf-parser`).
   - Either of two `scope.py`-clean retirement sequences is authorized (never mixing spec edits with code/tooling edits in one PR):
     - **Option 5A (single code/tooling PR, literal `D-055` §4):** strip `[dev-dependencies]` (`egui`, `egui-winit`, `egui-wgpu`, `wgpu`, `winit`, `pollster`) and `examples/` from `crates/fid-spike-ui/`, preserving its 1-dependency (`fid-hal-idl`) pure-Rust archive library so `spec/viz/shell/spktree/NODE.md` (`built_in: [fid-spike-ui]`, `built_pr: 208`) remains valid under `tools/scope.py check`.
     - **Option 5B (optional later full crate removal, two separate PRs):** first merge a pure spec PR removing `built_in:` and `built_pr:` and adding a retirement note on `spec/viz/shell/spktree/NODE.md` (keeping `status: leaf`), then merge a code/tooling PR deleting `crates/fid-spike-ui/` and its `layers.toml` entry.

## Consequences

- **Strict PR separation preserved:** this pure spec/decision PR updates only `decisions/D-057-gpui-spike-ttf-parser-scope.md` and `spec/viz/shell/spkgpui/NODE.md`; `.github/workflows/rust.yml` lands in a 1-file pure CI PR (`ECO.CI.GATES`), `deny.toml` + `fid-xtask::deny_scope` land in a pure tooling PR, `crates/fid-spike-gpui` lands in the `VIZ.SHELL.SPKGPUI` leaf build PR, and `egui` / `0370..0372` retirement lands in its follow-up cleanup PR.
- **No silent supply-chain escape:** no shipped crate (kernel, model, engine, services, or production viewer) may reach `ttf-parser` or any `zbus` crate; `fid-spike-gpui` cannot reach `zvariant`, `zbus_names`, `zvariant_derive`, or `chrono`; `cargo test -p fid-xtask --test deny_scope` fails closed on any violation.
- **Hard expiry and monotonic ratchet:** on `2027-03-02`, or when upstream drops `ttf-parser`, CI fails until `RUSTSEC-2026-0192` is removed (or renewed by a new decision). Retiring `egui` after `VIZ.SHELL.SPKGPUI` cuts `p6.hygiene.deny_advisory_ignores` from `4` to `1`, moving directly toward the `0` Moonshot (`D-056`).
- **Workspace MSRV `1.89` protected:** all existing workspace crates and `kernel-build/rust-toolchain.toml` stay on Rust `1.89` with zero MSRV clippy churn.
- **Follow-up spec update in this PR:** `spec/viz/shell/spkgpui/NODE.md`.

## Addendum 2026-12-12 (independent review of the stack)

Added when this record was merged with the code that cites it. It changes no rule above.

- **`gpui-fast` is a fork.** The record calls `gpui-fast` and `gpui-pre` "live crates.io GPUI packages". Both are community forks published by one crates.io owner (repository `longbridge/gpui-fast`); neither is the upstream `gpui` crate. The options table weighs forks from that one owner against each other. The pin is acceptable only because it is confined to the throwaway `fid-spike-gpui` crate.
- **The hygiene metric steered the choice.** `gpui-pre` was rejected largely because it would add a `chrono` ignore and breach the `p6.hygiene.deny_advisory_ignores` floor. A supply-chain choice for a product crate must weigh ownership and maintenance first, not the ignore count.
- **No product crate may depend on `gpui-fast` or `gpui-pre`** without a new decision that names the crate, its owner and the fallback. Today `deny_scope` enforces this only through the `ttf-parser` path; a `[bans]` entry in `deny.toml` is a follow-up.
- **Open conflict with `D-055`.** `D-055` puts GPUI inside `fid-shell`; this record keeps `fid-shell` on Rust `1.89`, and GPUI needs `1.100`. `fid-shell` is therefore a headless model with no GPUI dependency. Wiring GPUI in needs a separate adapter crate and its own decision.
- **ID.** Two unmerged branches reused `D-057` for other decisions. This record keeps the number; those must be renumbered before they merge.
