---
id: KRN.OUT.SEL
title: Point-selection command
level: 3
parent: KRN.OUT
kind: feature
status: leaf
phase: P1b
size: S
owners: []
claimed_by:
satisfies: [REQ-KRN.OUT-008, REQ-KRN.OUT-009]
covers: [PW.CON.06]
depends_on: [KRN.OUT.POL, KRN.OUT.DISC]
side_effect: W2
determinism: D0
cli: [fid fit select-points]
mcp: [fit_select_points]
journal: [fit.select_points@1]
updated: 2026-12-01
---

# KRN.OUT.SEL: Point-selection command

## Purpose

Chooses which points of an input set a fit uses, by an index set already resolved on the CPU (from a GUI pick or lasso, or an agent's semantic query) or by extraction source (probing hits, section points, surface-patch points, as tagged by the producing domain). The selection is recorded like any exclusion, so a fit on a subset is always auditable.

## Scope

**In:** the `fit.select_points@1` command; selection by explicit index set, by index ranges, and by source tag; validation that every reference is inside the input; the resulting `ExclusionRecord` (complement of the selection).
**Out:** resolving picks, lassos and semantic queries into index sets (`VIZ`, `GEO.SEL`); producing tagged point sets (`SCAN`, `HAL`, `CMM`); outlier policies (`KRN.OUT.RUN`).

## Requirements

- **REQ-KRN.OUT.SEL-001** When `fit.select_points` runs, the system shall produce a selection from an explicit index set, a list of index ranges, or a set of source tags, given as exactly one of these.
- **REQ-KRN.OUT.SEL-002** If any index or range refers to a point outside the input set, or a source tag is absent from the input, then the command shall fail with a typed error naming the first offending reference and journal nothing.
- **REQ-KRN.OUT.SEL-003** The result shall be a selected-index set in ascending order plus an `ExclusionRecord` for its complement with policy ID `filter.select.<method>@<semver>`.
- **REQ-KRN.OUT.SEL-004** When the command is committed, the system shall journal one `fit.select_points@1` event with the selection method, its parameters, the excluded-set digest and the output digest.

## Acceptance criteria

- **AC-1** Given fixture `fixtures/out/sel-tagged-v1` (3 000 points tagged `probe`, `section` and `surface`), when `fid fit select-points --source section --json` runs, then exactly the 1 000 section-tagged indices are selected in ascending order and the complement record lists the other 2 000.
- **AC-2** Given index ranges [0..10) and [20..25), then 15 indices are selected.
- **AC-3** (error path) Given index 3 000 for 3 000 points, then the command fails with `IndexOutOfRange{index: 3000}` and journals nothing; given two selection modes at once, it fails with `InvalidParameter`.
- **AC-4** (replay) Given the committed entry from AC-1, when replayed in exact mode, then the outcome is `IDENTICAL`.

## Design

- **Registry command(s):** `fit.select_points@1`, class W2 (dry-run R1), determinism D0; params: point-set handle, one of {index set, index ranges, source tags}; result: selected indices, `ExclusionRecord`.
- **Data structures:** `enum Selection { Indices(Vec<u32>), Ranges(Vec<(u32, u32)>), Sources(Vec<SourceTag>) }`; source tags come with the `PointsView` as a parallel u16 array defined by the producing domain.
- **Algorithm:** validation, then set construction with sorting and deduplication.
- **Errors:** `PolicyError::{IndexOutOfRange, UnknownSource, InvalidParameter}`.
- **Determinism:** D0.
- **Performance budget:** 1 M points < 20 ms [unverified until measured].
- **Crate:** `fid-filter` (module `select`), plus the command data row.

## Test fixtures

`fixtures/out/sel-tagged-v1`: synthetic tagged points, CC-BY-4.0.

## Build prompt

> In crate `fid-filter`, create module `select` with `pub fn select_points(pts: &PointsView, tags: Option<&[u16]>, sel: &Selection) -> Result<(Vec<u32>, ExclusionRecord), PolicyError>`, where `Selection` is exactly one of explicit indices, index ranges or source tags. Validate every reference (typed errors with the first offending reference), sort and deduplicate, and build the complement `ExclusionRecord` (module `disclose`) with policy ID `filter.select.<method>@1.0.0`. Add the registry data row for `fit.select_points@1` (W2, dry-run R1, D0; CLI `fid fit select-points`; MCP `fit_select_points`; journal one event with method, parameters, excluded-set digest and output digest). Tests: `fixtures/out/sel-tagged-v1` source selection, ranges, out-of-range and mixed-mode errors with no journal entry, exact replay IDENTICAL. KNP-1: no FMA, no HashMap/HashSet (use sorted vectors or BTreeSet), no `unsafe`, no I/O; deny `unwrap`/`expect`/`panic`. Acceptance: AC-1..AC-4 of spec node KRN.OUT.SEL.

## Open questions

- The source-tag vocabulary is owned by the producing domains; agree a shared u16 registry with `GEO.TYPES` (per-point attributes).
- **Build attempt stopped (2026-12-01).** No code was written. Facts checked at commit `ca206e66`:
  - **The command cannot be registered, handled or journaled** (AC-1, AC-3 "journals nothing", the journal clause of REQ-002, REQ-004). `SOURCES` in `crates/fid-registry-build/src/lib.rs` lists 22 crates, none of them `fid-fit`, `fid-construct` or `fid-filter`, and the manifest that `fid-registry-build` prints has no `fit.*` or `construct.*` command. `HANDLER_SOURCES` in `crates/fid-compose/src/sources.rs` registers handlers only for `fid-project-cmd`. No code outside `fid-fit` and `fid-construct` reads a `CommandRow` (`CORE.REG.MAN` records this gap in its Open questions).
  - **The command cannot be written in the named crate.** `layers.toml` puts `fid-filter` in `kernel`, below `fid-registry` and `fid-journal` (`model`), `fid-bus` and `fid-replay` (`engine`) and `fid-cli` (`app`), and a crate depends only on its own or lower layers. The only crate that depends on `fid-filter` is `fid-align-solve` (kernel). `SCAN.MESHOP.CUT.INVERT` met the same rule with an engine-layer adapter crate, `fid-scan-mesh-cmd`.
  - **AC-1's command line cannot run.** `fid` embeds `fixtures/cli/min-classes.tree.json` by default (`crates/fid-cli/build.rs`), which has no `fit` domain: `fid fit select-points --source section --json` fails with `usage_error`. A command that is in the tree fails with `precondition_failed`, "this build has no bus transport" (`crates/fid-compose/src/bin/fid.rs`). `ArgParser` in `crates/fid-cli/src/dispatch.rs` has no implementation outside tests, and `AUTO.CLI.ARGS` has no `built_in`.
  - **AC-4 needs exact-mode replay, which is not built.** `CORE.RPL.EXEC.LOOP` and `CORE.RPL.EXEC.REPORT` (`journal.replay_exact@1`) have no `built_in`, and `crates/fid-replay/src/lib.rs` has the modules `bisect`, `classify`, `fold`, `snapshot` and `subst` and no re-execution loop.
  - **REQ-003 conflicts with the built `KRN.OUT.DISC`.** `ExclusionRecord::new` in `crates/fid-filter/src/disclose.rs`, the only constructor, needs parameters that decode as an outlier `PolicySpec` (with a target primitive and `max_excluded_fraction` below 1), an algorithm ID `filter.outlier.<method>`, the `KRN.OUT.POL` guards and, when any point is excluded, the fits before and after (REQ-KRN.OUT.DISC-002). `select_points(pts, tags, sel)` is given no fit and no `PolicySpec`. Tried for AC-1's complement (2 000 of 3 000 points): the ID `filter.select.sources@1.0.0` is refused with `method_mismatch`, and an outlier-shaped call without fits with `ImpactMissing`. `KRN.OUT.DISC`'s Open questions expect new IDs and a parameter encoding for this leaf and say nothing about the impact. `policy::select_algorithm_id` already exists.
  - **No row format can declare the command.** `CommandRow::validate` in `crates/fid-fit/src/contract/rows.rs` returns `CommandMismatch` unless the algorithm's module is `fit` and the command is `fit.<method>_<primitive>`, and a row holds one algorithm. The row in `crates/fid-construct/src/contract/rows.rs` accepts only `construct.*` commands.
  - **AC-1's source names are defined nowhere.** `AttributeSet` in `crates/fid-geo-types/src/points.rs` has the channels normal, intensity, colour, scanner_id, timestamp_ns and quality, and `PointsView` in `crates/fid-fit/src/contract/points.rs` holds coordinates and normals only. No file under `spec/`, `seeds/`, `decisions/`, `crates/` or `schemas/` maps `probe`, `section` or `surface` to a u16 tag.
  - **Smaller gaps.** `PolicyError` in `crates/fid-filter/src/policy/error.rs` has no `UnknownSource` variant. `crates/fid-filter/tests/api_surface.rs` fails for any new public function that takes a `PointsView` until it is listed in `ALLOWED`. The Design's `enum Selection` cannot hold AC-3's "two selection modes at once". `fixtures/out/sel-tagged-v1` does not exist yet.
  - **Precedent is split.** No leaf whose `journal:` names a `fit.*` command has `built_in`; `KRN.LSQ.LIN`, `KRN.LSQ.RND`, `KRN.LSQ.AXIS.CYL` and `KRN.ENV.MCC.CYL` record partial builds with the command layer open. `KRN.CONS.ELEM.PRIM` and `KRN.CONS.ELEM.SHAPE` have `built_in: [fid-construct]` with criteria of the same shape; PRIM's replay test compares the event payload bytes of two runs (`crates/fid-construct/tests/elem_prim.rs`).
  - **Options (not decisions).** Option 1: a decision limits this leaf to the kernel function (AC-1 as a call of `select_points` on the fixture, AC-3 as the typed error with no event, AC-4 as byte-identical output on a second run) and moves the CLI, MCP, journal and exact-replay criteria to a command-adapter leaf in an engine-layer crate; the same decision could cover the other kernel command leaves. Option 2: build the missing chain first (a leaf that turns kernel command rows into registry declarations with handlers, `CORE.RPL.EXEC.LOOP`, a point set with source tags that a handler can read, `AUTO.CLI.ARGS`, a bus transport for `fid`, a command tree with the `fit` domain), then this leaf as worded. Option 3: a partial build as for `KRN.LSQ.LIN`, with the leaf left unmarked. Each option also needs a ruling on the record: a selection constructor in `disclose` with its own parameter encoding, no guards and no impact, with REQ-KRN.OUT.DISC-002 limited to outlier policies; or the selection is given both fits; or a separate record type and a changed REQ-003. Each also needs the source-tag registry of the Open question above (a kernel-only build could pin numeric tags in its fixture and say so) and a row format for a `fit.*` command with `filter.select.*` algorithms.

## Children

_Leaf: none._
