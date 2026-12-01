---
id: KRN.NUM.PRED.CHECK
title: Single-implementation check for exact predicates
level: 4
parent: KRN.NUM.PRED
kind: task
status: leaf
phase: P0
size: S
owners: []
claimed_by:
satisfies: [REQ-KRN.NUM.PRED-003]
covers: []
depends_on: [KRN.NUM.PRED.MIGR]
uses_artifacts: [ECO.REPO.LAYERS]
side_effect: R0
determinism: D0
cli: []
mcp: []
journal: []
updated: 2026-12-01
---

# KRN.NUM.PRED.CHECK: Single-implementation check for exact predicates

## Purpose

A requirement that four users share one predicate module holds only while something fails when a fifth copy appears. This leaf is that check: a repository tool that scans the crates of the kernel graph and of the geometry users for a second exact-predicate implementation and fails the build when it finds one that is not on a reviewed list.

## Scope

**In:** the scan rule (what counts as an exact-predicate implementation outside `fid-num`); the reviewed exception list with a reason and an owning node per entry; the `cargo xtask` subcommand; its fixtures.
**Out:** the KNP-1 lint and its banned-API rules (`KRN.NUM.LINT`); removing the copy in `fid-fit` (`KRN.NUM.PRED.MIGR`); the crate layer map this check reads (`ECO.REPO.LAYERS`); wiring the subcommand into the CI workflows (`ECO.CI.WF`).

## Requirements

- **REQ-KRN.NUM.PRED.CHECK-001** When the check runs over the workspace, it shall report every source file outside `fid-num`, in a crate of the kernel, geometry or scan layers of the layer map, that defines a function named `orient2d`, `orient3d`, `incircle` or `insphere` with a body other than a single call into `fid_num::pred`, or that contains the Veltkamp splitter constant `134217729`.
- **REQ-KRN.NUM.PRED.CHECK-002** If the check reports a file that is not on the exception list, then it shall exit with status 1 and print one line per finding with the file, the line and the rule.
- **REQ-KRN.NUM.PRED.CHECK-003** The exception list shall hold, for each entry, a repository-relative file, the owning spec node and a reason.
- **REQ-KRN.NUM.PRED.CHECK-004** If an exception entry names a file that does not exist, has an empty reason or matches no finding, then the check shall exit with status 1 and name the entry.
- **REQ-KRN.NUM.PRED.CHECK-005** If a scanned source file is larger than 4 MiB, then the check shall report it as a finding and read no more than 4 MiB of it.
- **REQ-KRN.NUM.PRED.CHECK-006** The check shall never build or execute the code it scans.

## Acceptance criteria

- **AC-1** Given the workspace after `KRN.NUM.PRED.MIGR`, when `cargo xtask pred-single` runs, then it exits 0 and lists the reviewed exceptions it matched.
- **AC-2** (error path) Given fixture `fixtures/num/pred/check/dup` (a small crate tree holding a copied `orient2d` with its own splitter constant), when the check runs on it, then it exits 1 and names the file, the line and both rules.
- **AC-3** Given fixture `fixtures/num/pred/check/wrapper` (a function `orient2d` whose body is one call into `fid_num::pred`), when the check runs, then it reports nothing.
- **AC-4** (error path) Given exception lists naming a missing file, carrying an empty reason, and naming a file with no finding, then each run exits 1 and names the entry.
- **AC-5** Given a 5 MiB source file in a scanned crate, when the check runs, then it exits 1 with a finding for the oversized file and does not read past the bound.

## Design

- **Registry command(s):** none; `cargo xtask pred-single [--workspace <dir>] [--map <layers.toml>] [--exceptions <toml>]`.
- **Data structures:** `Finding { file, line, rule }` with rules `predicate_definition` and `splitter_constant`; `Exception { file, node, reason }` read from `pred-exceptions.toml` at the repository root.
- **Algorithm:** take the crates of the layers named in REQ-001 from the layer map; walk their `src/` trees in sorted order; tokenise each file enough to skip comments and string literals; match `fn <name>` items and the integer or float literal of the splitter; a body is a wrapper when it holds exactly one path call ending in `pred::<same name>` or `pred::<same name>_traced`. Compare findings with the exception list in both directions.
- **Errors:** exit 1 with findings; exit 2 for a usage error or an unreadable map or list.
- **Determinism:** D0; output sorted by file and line.
- **Performance budget:** under 2 s on the workspace [unverified until measured].
- **Crate:** `fid-xtask` (module `pred_single`).

## Test fixtures

`fixtures/num/pred/check/`: three small crate trees (`dup`, `wrapper`, `clean`) and four exception lists, written by hand; each is a few lines of Rust that is never compiled. CC-BY-4.0.

## Build prompt

> In crate `fid-xtask`, add module `pred_single` and the subcommand `cargo xtask pred-single [--workspace <dir>] [--map <layers.toml>] [--exceptions <toml>]`. It scans the `src/` trees of the crates in the kernel, geometry and scan layers of the layer map, except `fid-num`, for (a) a function named `orient2d`, `orient3d`, `incircle` or `insphere` whose body is not a single call into `fid_num::pred`, and (b) the Veltkamp splitter constant `134217729`, skipping comments and string literals, reading at most 4 MiB per file and never compiling anything. Findings not on `pred-exceptions.toml` (entries: `file`, `node`, `reason`) exit 1 with `file:line rule` lines; an exception with a missing file, an empty reason or no matching finding also exits 1. Seed the list with the exceptions that exist when the leaf is built (at least `crates/fid-geo-cad/src/topo/trim/exact.rs`, node `GEO.CAD.TOPO.TRIM`). Tests: AC-1..AC-5 of spec node KRN.NUM.PRED.CHECK with `fixtures/num/pred/check/`. Add the command to the comment list in `.cargo/config.toml`. No panic, no `unsafe`.

## Open questions

- A name-and-constant scan finds copies of the known implementations, not an independent reimplementation under other names. A stronger rule (for example, banning the pattern of an error-free product outside `fid-num`) can replace it if copies appear that it misses.
- Which CI job runs the subcommand belongs to `ECO.CI.WF`; until then it is run by hand and by this leaf's tests.

## Children

_Leaf: none._
