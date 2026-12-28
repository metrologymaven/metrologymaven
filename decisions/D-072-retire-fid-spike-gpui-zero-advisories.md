---
id: D-072
title: Retire fid-spike-gpui spike crate and enforce zero cargo-deny advisory ignores
status: accepted
raised_by: Milestone M4 zero-advisory hygiene (D-044, D-056, D-057, D-070, VIZ.SHELL.SPKGPUI)
amends: [D-044, D-055, D-057, D-070]
blocks: []
decide_by: 2026-12-28
updated: 2026-12-28
---

# D-072: Retire fid-spike-gpui spike crate and enforce zero cargo-deny advisory ignores

**Status: ACCEPTED 2026-12-28, autonomous under D-052.** Amends D-044, D-055, D-057, and D-070.

## Question

The throwaway GPUI toolkit gate spike `crates/fid-spike-gpui` (`VIZ.SHELL.SPKGPUI`, PR `#734`) has already fulfilled its gate role and been superseded by production Rust `1.89` crates `fid-shell`, `fid-desktop-host`, and `fid-desktop` ([D-070](D-070-desktop-app-host-and-official-gpui.md)), yet it remains the sole workspace crate requiring Rust `1.100`, pinning the single-owner community fork `gpui-fast 0.1.20`, and pulling `ttf-parser 0.25.1` (`RUSTSEC-2026-0192`)—the last remaining ignore entry in `deny.toml` (`p6.hygiene.deny_advisory_ignores = 1` vs. Moonshot `0`, [D-056](D-056-north-star-zero-human-benchmarks.md)). Should Metrology Maven retire and delete `crates/fid-spike-gpui` outright now, drop `RUSTSEC-2026-0192` atomically to achieve zero `cargo-deny` advisory ignores and 100% workspace Rust `1.89` MSRV enforcement, and ban `gpui-fast`/`gpui-pre` in `deny.toml` while preserving `D-070` §3's supply-chain gate for any future shipped GPUI windowing adapter?

## Context

1. **`fid-spike-gpui` has zero dependents and has been superseded by production Rust `1.89` crates:**
   - `VIZ.SHELL.SPKGPUI` (`spec/viz/shell/spkgpui/NODE.md`) was built as a throwaway gate spike (`publish = false`, never linked by product crates) in PR `#734` (`crates/fid-spike-gpui/REPORT-GPUI.md`), validating the dirty-keyed `ExternalViewportSurface` cache contract, virtualised 10k-tree and 100k-table keyboard workflows, headless AccessKit container roles, and `fid-northstar audit-ui` perceptual checks under a software renderer.
   - Its production architecture is now implemented cleanly on Rust `1.89` with zero GPUI and zero advisory-ignored dependencies across `crates/fid-shell` (canonical `ExternalViewportSurface`, `SharedGpuContext`, `FidRenderViewport`, `PanelUi`, `DockHost`, `ShellBus`, themes/scales/a11y/panels), `crates/fid-desktop-host` (`viewer` layer), and `crates/fid-desktop` (`app` layer, [D-070](D-070-desktop-app-host-and-official-gpui.md)).
   - Verification of `Cargo.lock` on `main` confirms `fid-spike-gpui` has **zero** workspace reverse dependents and is the sole workspace path reaching `gpui-fast 0.1.20` and `ttf-parser 0.25.1` (`fid-spike-gpui -> gpui-fast 0.1.20 -> ttf-parser 0.25.1`). Removing `fid-spike-gpui` drops **278 exclusive external `(name, version)` package entries** (spanning **243 distinct crate names** absent from the rest of the workspace, including `gpui-fast`, `gpui-fast-macros`, `gpui-fast-scheduler`, `gpui-pre-* 0.3.15`, `accesskit 0.24.1`, `taffy 0.15.1`, `jiff 1.1.0`, and `ttf-parser 0.25.1`).
2. **Last remaining `deny.toml` ignore and last Rust `1.100` MSRV exception:**
   - Following PR `#735` (which retired `egui` and `D-044`'s three Linux `zbus` ignores, cutting `p6.hygiene.deny_advisory_ignores` from `4` to `1`), `deny.toml` holds exactly one ignore entry: `RUSTSEC-2026-0192` (`ttf-parser 0.25.1`, scoped by [D-057](D-057-gpui-spike-ttf-parser-scope.md) strictly to `fid-spike-gpui -> gpui-fast`, expiring `2027-03-01`).
   - `benchmarks/SCOREBOARD.md` currently lists `p6.hygiene.deny_advisory_ignores` (`1 count`, `FLOOR_OK`) as a top ranked Moonshot gap (`29/35` Moonshots met); dropping it to `0` achieves `MOONSHOT` (`30/35` Moonshots met).
   - `crates/fid-spike-gpui/Cargo.toml` is the sole crate in the workspace declaring a higher MSRV (`rust-version = "1.100"`) rather than `1.89` (`rust-version.workspace = true` across all other `crates/*` and `rust-version = "1.89"` in `vendor/fid-clarabel/crate/Cargo.toml`). Meanwhile `.github/workflows/rust.yml` (`msrv` job) already checks `if [ -f crates/fid-spike-gpui/Cargo.toml ]`, so deleting `crates/fid-spike-gpui` automatically switches the `msrv` job to full-workspace `cargo check --workspace --all-targets` on Rust `1.89` without touching `.github/workflows/rust.yml`.
3. **Upstream official `gpui 0.3.0` still depends on `ttf-parser`:**
   - As recorded in [D-070](D-070-desktop-app-host-and-official-gpui.md), official upstream Zed `gpui 0.3.0` core still pulls `ttf-parser ^0.25` (`RUSTSEC-2026-0192`), `gpui_platform_linux 0.3.0` pulls `accesskit_unix`/`zbus 5` (`RUSTSEC-2026-0370/371/372`), and `gpui_renderer_wgpu 0.3.0` pulls `wgpu 31` (conflicting with `fid-render`'s `wgpu 27`), direct `ttf-parser ^0.25`, and optional macOS `chrono` (`RUSTSEC-2026-0543`). Migrating a throwaway spike from `gpui-fast` to `gpui 0.3.0` would still keep `RUSTSEC-2026-0192` alive and deliver zero production capability beyond what `fid-shell` + `fid-desktop-host` + `fid-desktop` already ship.
4. **CI constraints governing `scope.py` and fail-closed `deny_scope` (`stale_ignore`):**
   - `tools/scope.py check` errors if any `NODE.md` lists a crate in `built_in:` whose `crates/<c>/Cargo.toml` does not exist, and warns if `built_pr:` is set when `built_in:` is empty. Therefore `spec/viz/shell/spkgpui/NODE.md` must clear `built_in:` and `built_pr:` in this pure spec/decision PR before `crates/fid-spike-gpui` is deleted (exact [D-057](D-057-gpui-spike-ttf-parser-scope.md) §5 Option 5B precedent; downstream `depends_on: [VIZ.SHELL.SPKGPUI]` nodes remain valid while `status: leaf` is preserved).
   - Deleting `crates/fid-spike-gpui` in one PR and clearing `deny.toml` / `fid_xtask::deny_scope` in a separate PR deadlocks CI on `main`: deleting the crate first triggers `fid_xtask::deny_scope` `stale_ignore` (`ttf-parser` no longer in graph while `RUSTSEC-2026-0192` is still ignored), whereas clearing `deny.toml` first triggers `cargo deny check all` failure on `RUSTSEC-2026-0192`. Merged PR `#735` established the exact atomic retirement + `deny.toml` + `fid_xtask::deny_scope` + `benchmarks/` ratchet precedent, keeping `stale_ignore` fail-closed at every commit on `main`.

## Options

| Option | For | Against |
|---|---|---|
| **A. Retire `fid-spike-gpui` outright & drop `RUSTSEC-2026-0192` atomically** (Accepted) | Eliminates `gpui-fast` community-fork pin and 278 exclusive external lockfile entries immediately; achieves `p6.hygiene.deny_advisory_ignores == 0` (`MOONSHOT`, `30/35`) and 100% workspace Rust `1.89` MSRV enforcement; adds `[bans]` protection against `gpui-fast`/`gpui-pre`; preserves fail-closed `deny_scope` (`stale_ignore` never weakened) and keeps `D-070` §3's supply-chain gate intact for future official `gpui` | Removes the throwaway spike crate from the active workspace (historical evidence and `REPORT-GPUI.md` remain preserved in git history and PR `#734`; `VIZ.SHELL.SPKGPUI` remains `status: leaf` with provenance note) |
| B. Keep `fid-spike-gpui` waiting for upstream `gpui` to drop `ttf-parser` (following `D-070` §3 migration path) | Retains throwaway spike crate in workspace | Keeps `RUSTSEC-2026-0192` active indefinitely (or forces renewal before `2027-03-01`); leaves `p6.hygiene.deny_advisory_ignores` stuck at `1` (`FLOOR_OK`); preserves the sole Rust `1.100` MSRV exclusion and 278 unused external dependencies for a spike already superseded by `fid-shell`, `fid-desktop-host`, and `fid-desktop` |
| C. Stub `fid-spike-gpui` without deleting the crate (like `fid-spike-ui` under `D-057` Option 5A) | Avoids clearing `built_in:` on `spec/viz/shell/spkgpui/NODE.md` | Leaves a dead empty placeholder crate in `crates/` and `layers.toml` indefinitely even though `VIZ.SHELL.SPKGPUI`'s production replacements (`fid-shell`, `fid-desktop-host`, `fid-desktop`) are already built and `D-057` §5 Option 5B already defines clean full removal |

## Decision

**Accepted (Option A), 2026-12-28, autonomous under [D-052](D-052-autonomous-zero-human-bottlenecks.md).** Amends [D-044](D-044-scoped-unmaintained-advisory-exception-egui-spike.md) (reducing active scoped advisory exceptions to zero while preserving every fail-closed `deny_scope` invariant), [D-055](D-055-gpui-primary-ui-architecture.md) (recording completion and retirement of the `VIZ.SHELL.SPKGPUI` gate spike), [D-057](D-057-gpui-spike-ttf-parser-scope.md) (retiring the `gpui-fast`, `RUSTSEC-2026-0192`, and Rust `1.100` spike allowances), and [D-070](D-070-desktop-app-host-and-official-gpui.md) (§3: replacing the `fid-spike-gpui` `gpui-fast -> gpui 0.3.0` spike migration with outright retirement while preserving §3's supply-chain gate for shipped crates).

1. **Retire and remove `crates/fid-spike-gpui/` and clear its `built_in` binding on `VIZ.SHELL.SPKGPUI`:**
   - Retire and remove the throwaway spike crate `crates/fid-spike-gpui/` (whose gate `VIZ.SHELL.SPKGPUI` was fulfilled in PR `#734` and superseded by production Rust `1.89` crates `fid-shell`, `fid-desktop-host`, and `fid-desktop` per [D-070](D-070-desktop-app-host-and-official-gpui.md)) and remove `"fid-spike-gpui" = "viewer"` (plus its comment) from `layers.toml`.
   - In this pure spec/decision PR (`decisions/` + `spec/` only), clear `built_in:` and `built_pr:` on `spec/viz/shell/spkgpui/NODE.md` while preserving `status: leaf`, all requirements (`REQ-VIZ.SHELL.SPKGPUI-001..005`), acceptance criteria, and all other frontmatter keys, and recording a retirement provenance note citing PR `#734` (completed gate) and `D-072` (retired in favor of `fid-shell`, `fid-desktop-host`, and `fid-desktop`). Also update `spec/CONSTITUTION.md` §2's UI toolkit bullet to reflect `D-070` and `D-072`.
   - Canonical production `ExternalViewportSurface`, `SharedGpuContext`, and `FidRenderViewport` remain in `crates/fid-shell/src/viewport.rs` (Rust `1.89`, zero GPUI/`ttf-parser`). Historical `crates/fid-spike-ui/` (`VIZ.SHELL.SPKTREE`, PR `#208`, 1-dep `fid-hal-idl`, Rust `1.89`, zero advisories) is unaffected by this decision.

2. **Authorize a single atomic retirement + zero-advisory hygiene + North Star ratchet PR (`chore/retire-fid-spike-gpui-zero-advisories`):**
   - Following [D-057](D-057-gpui-spike-ttf-parser-scope.md) §5 Option 5B and merged PR `#735` precedent so `fid_xtask::deny_scope` `stale_ignore` is never weakened even temporarily and `main` remains 100% green at every commit, authorize **one atomic PR** performing all of the following together:
     - delete `crates/fid-spike-gpui/**`;
     - remove `"fid-spike-gpui" = "viewer"` from `layers.toml`;
     - refresh `Cargo.lock` (dropping `fid-spike-gpui` and all exclusive transitive external dependencies—verified at 278 external `(name, version)` package entries across 243 distinct crate names on `main`, including `gpui-fast 0.1.20`, `gpui-pre-* 0.3.15`, and `ttf-parser 0.25.1`);
     - update `deny.toml` `[advisories]` to `ignore = []` (preserving `version = 2`, `yanked = "deny"`, `[graph] all-features = true`, and leaving `[licenses]` untouched);
     - ban unofficial GPUI forks in `deny.toml` `[bans]` using canonical `cargo-deny` v2 (`0.21.0`) syntax:
       `deny = [{ crate = "gpui-fast", reason = "..." }, { crate = "gpui-pre", reason = "..." }]`;
     - update `crates/fid-xtask/src/deny_scope.rs` and `crates/fid-xtask/tests/deny_scope.rs` to `ALLOWED_ROOTS = &[]` and `EXCEPTIONS = &[]`, keeping live workspace checks fail-closed on zero ignores (`unlisted_ignore`, `relaxed_config`) while retaining full synthetic fail-closed rule-engine test coverage (`escaped_scope`, `bypass_path`, `expired`, `bad_reason`, `stale_ignore`, `egui_upgraded`, `relaxed_config`) via `check_with`;
     - run `fid-northstar ratchet` and commit the updated `benchmarks/{baseline.json,scoreboard.json,SCOREBOARD.md}` ratcheting `p6.hygiene.deny_advisory_ignores` from `1` to `0` (`MOONSHOT`, while leaving `benchmarks/targets.toml` unchanged per [D-056](D-056-north-star-zero-human-benchmarks.md)).
   - **Strict lane isolation:** That atomic PR **MUST NOT** modify `spec/**`, `decisions/**`, `.github/workflows/**`, or `.github/actions/**` (obeying `ECO.CI.GATES` `CI-MIXED` and `AGENTS.md` pure-lane rules), and MUST merge only after (or stacked on) this `D-072` pure spec/decision PR.

3. **Enforce Rust `1.89` MSRV across 100% of workspace crates:**
   - With `crates/fid-spike-gpui` removed, every crate in the workspace obeys Rust `1.89` MSRV (`[workspace.package] rust-version = "1.89"` in `Cargo.toml`, `rust-version = "1.89"` in `vendor/fid-clarabel/crate/Cargo.toml`, and `kernel-build/rust-toolchain.toml` `1.89.0` for `KRN.MAN.REPRO`), with zero per-crate MSRV exceptions.
   - `.github/workflows/rust.yml`'s `msrv` job (`if [ -f crates/fid-spike-gpui/Cargo.toml ]`) automatically switches to full-workspace `cargo check --workspace --all-targets` on Rust `1.89` once `crates/fid-spike-gpui/Cargo.toml` is deleted. Removing the now-dead `fid-spike-gpui` shell branch and `D-057` comment from `.github/workflows/rust.yml` is strictly optional and, if done later, MUST land in a standalone 1-file pure CI PR (`.github/workflows/rust.yml` only, per `ECO.CI.GATES` `CI-MIXED`).

4. **Preserve `D-070` §3's supply-chain gate for any future shipped GPUI windowing adapter:**
   - `D-070` §3's transitional `fid-spike-gpui` migration path (`gpui-fast -> gpui 0.3.0`) is retired as moot, while its supply-chain gate for shipped crates remains strictly binding.
   - Neither `gpui-fast` nor `gpui-pre` may enter any workspace crate (enforced directly by `deny.toml` `[bans]`, with `fid_xtask::deny_scope` also failing closed on any new advisory ignore).
   - Any future shipped GPUI windowing adapter for `fid-shell` / `fid-desktop` MUST use official upstream `gpui` (`https://github.com/zed-industries/gpui`), ONLY after upstream resolves `ttf-parser` (`RUSTSEC-2026-0192`), `accesskit_unix`/`zbus 5` (`RUSTSEC-2026-0370/371/372`), `chrono` (`RUSTSEC-2026-0543`), and `wgpu` version alignment with `fid-render`, and ONLY when authorized by a dedicated future decision record. Until then, `fid-shell`, `fid-desktop-host`, and `fid-desktop` remain strictly Rust `1.89`, zero-`unsafe`, and zero-advisory-ignore.

## Consequences

- **Zero `cargo-deny` advisory ignores (`D-056` Moonshot):** Once the authorized atomic retirement PR lands, `deny.toml` holds `ignore = []`, `fid_xtask::deny_scope` enforces `ALLOWED_ROOTS = &[]` and `EXCEPTIONS = &[]` fail-closed (any new advisory ignore fails `unlisted_ignore` unless backed by a new accepted decision), and `p6.hygiene.deny_advisory_ignores` ratchets from `1` to `0` (`MOONSHOT`, `30/35` Moonshots met).
- **100% workspace Rust `1.89` MSRV and slimmer lockfile:** Every remaining workspace crate compiles under Rust `1.89` with zero MSRV exclusions, and `Cargo.lock` drops 278 exclusive external package entries (243 distinct crate names) including `gpui-fast`, `gpui-pre-*`, and `ttf-parser 0.25.1`.
- **Clean permanent ban on unofficial GPUI forks:** `deny.toml` `[bans]` blocks `gpui-fast` and `gpui-pre` from re-entering any workspace crate, fulfilling the `D-057` Addendum and `D-070` §3 follow-up.
- **Strict PR lane discipline preserved:** This PR modifies only `decisions/D-072-retire-fid-spike-gpui-zero-advisories.md`, `spec/viz/shell/spkgpui/NODE.md`, and `spec/CONSTITUTION.md` (zero code, tooling, CI, or `generated/` edits). The atomic retirement PR touches zero `spec/`, `decisions/`, or `.github/workflows/` files, and any later `.github/workflows/rust.yml` `msrv` cleanup stays in a standalone pure CI PR.
