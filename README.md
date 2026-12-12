# Metrology Maven

**Open-source dimensional metrology software**, built in the open at [metrologymaven.io](https://metrologymaven.io).

> **Stage:** pre-alpha. We define the full product as a tree of small, testable work orders. We are now building the first Rust crates (`crates/`) from it. Nothing is usable for measurement yet.

Metrology Maven is an open-source, QIF-native dimensional metrology platform. It serves independent machine shops, quality labs and engineers. Four focused apps share one core.

| App | Role |
|---|---|
| **Metrology Maven Report** | FAI, PPAP and SPC reporting |
| **Metrology Maven Inspect** | Scan-to-CAD inspection |
| **Metrology Maven Probe** | Open-standard CMM programming and execution over I++ DME and DMIS |
| **Metrology Maven Network** | Multi-instrument laser-tracker and portable networks |

The platform is MCP and CLI first, and it records every step. It renders on the GPU with `wgpu`. The apps and core are written in Rust, including the web build via WASM. Users write scripts in Python. Anyone can re-check results with the free verifier (`fid-verify`).

This one repository holds the whole project.

| Path | What |
|---|---|
| [`spec/`](spec/), [`seeds/`](seeds/), [`decisions/`](decisions/) | The specification tree, reference workflow inventories and decision records |
| [`crates/`](crates/) | The Rust workspace (`fid` CLI, `fid-*` crates) |
| [`site/`](site/) | The website, generated from the spec tree (`python site/build.py`) |
| [`fixtures/`](fixtures/) | Test data and conformance vectors |
| [`generated/`](generated/) | Reports generated from the tree (`INDEX.md`, `BUILT.md`, `COVERAGE.md`, `DECISIONS.md`) |

Coding agents run an automated build pipeline ([D-052](decisions/D-052-autonomous-zero-human-bottlenecks.md)). They write specs, run independent reviews and build code in parallel waves. Every change is checked against clean-room math oracles and CI gates. Unreviewed GD&T rules stay visibly labelled `interpretation: provisional` ([D-045](decisions/D-045-provisional-gdt-interpretation.md)). See [CONTRIBUTING.md](CONTRIBUTING.md) for the self-service guide.

The crate and CLI prefix `fid` comes from *fiducial*, a reference mark in metrology ([D-039](decisions/D-039-metrology-maven-name-and-public-home.md)).

## Build

```bash
cargo test --workspace                          # Rust crates
echo '{"b":1,"a":2}' | cargo run -q --bin fid -- canon
python site/build.py                            # website into site/dist/
```

## How the tree grows

```
spec/NODE.md                     L0  product
spec/<domain>/NODE.md            L1  26 domains (CORE, GEO, KRN, ALN, GDT, ...)
spec/<domain>/<sub>/NODE.md      L2  subsystems (usually one crate each)
...                              L3+ modules -> features -> tasks (leaves)
```

Each node is a single `NODE.md` file with typed frontmatter and a status.

| Status | Meaning |
|---|---|
| `open` | Needs work: it should either be split into children or finished as a leaf |
| `split` | Has children, and every one of its requirements is allocated to at least one child |
| `leaf` | Small enough to implement in one PR. It has acceptance criteria, a design and a self-contained build prompt |
| `decision` | Blocked on a human decision recorded in [`decisions/`](decisions/) |
| `frozen` | Accepted and locked; changes go through a decision record |

One rule drives the whole tree: **pick an open node and either split it or finish it as a leaf**. The full guide is in [prompts/expand-node.md](prompts/expand-node.md). Coding agents follow it exactly, and people can follow it too.

## Quick start

```bash
python tools/scope.py check          # validate the tree and coverage, regenerate generated/
python tools/scope.py open           # list open nodes at the shallowest open level
python tools/scope.py stats          # counts by level and status
```

```powershell
.\tools\grow.ps1 -DryRun             # show which nodes would be expanded next
.\tools\grow.ps1 -Parallel 4         # expand one level with coding agents, then level-check
```

## What keeps the tree honest

`tools/scope.py check` runs in CI on every PR. It checks six rules:

- Every parent requirement must be assigned to at least one child (`satisfies:`).
- Every reference workflow feature in [`seeds/`](seeds/) must be covered by a node or listed as out of scope.
- When a parent splits, its children must keep every covered feature from the parent.
- Every leaf must have acceptance criteria, a design and a build prompt. Each leaf must also fit within size M.
- Every user-facing feature leaf must name its CLI command, MCP tool and journal event.
- All node IDs, levels, parents and folder names must agree.

The generated reports live in [`generated/`](generated/). They list the tree (`INDEX.md`), leaves built in code (`BUILT.md`) and feature coverage (`COVERAGE.md`). The folder also holds `DECISIONS.md`, `EXPERT-QUEUE.md` and `milestones/launch-1.md`. Per [D-042](decisions/D-042-generated-reports-refreshed-on-main.md), we refresh them on `main` in separate update PRs, not on every feature PR.

## Map

| Path | What |
|---|---|
| [AGENTS.md](AGENTS.md) | Rules for every coding agent (Claude Code, Codex, and others) |
| [CONTRIBUTING.md](CONTRIBUTING.md) | How people contribute, with or without AI |
| [GOVERNANCE.md](GOVERNANCE.md) | Maintainers, decisions, how to become a maintainer |
| [spec/CONSTITUTION.md](spec/CONSTITUTION.md) | Cross-cutting rules every node obeys |
| [spec/](spec/) | The tree |
| [seeds/](seeds/) | Reference workflow inventories: the coverage checklist |
| [templates/](templates/) | Node, leaf and decision templates |
| [prompts/](prompts/) | The recursive expand prompt and the level check |
| [tools/](tools/) | `scope.py` (validator and reports) and `grow.ps1` (agent driver) |
| [decisions/](decisions/) | Decision records and the open queue |

## Background

The tree was seeded from the founder's earlier design baseline. When the open-source direction disagrees with it, we record a decision instead of resolving it silently.

## Licence

Code uses MIT OR Apache-2.0. Specs and docs use CC-BY-4.0. "Metrology Maven" is a trademark of its steward company and is not covered by these licences. See [LICENSE.md](LICENSE.md).
