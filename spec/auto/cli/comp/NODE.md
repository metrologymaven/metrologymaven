---
id: AUTO.CLI.COMP
title: Generated shell completions
level: 3
parent: AUTO.CLI
kind: task
status: leaf
phase: P0
size: S
owners: []
claimed_by:
satisfies: [REQ-AUTO.CLI-001, REQ-AUTO.CLI-009]
covers: []
depends_on: [AUTO.CLI.TREE]
side_effect: R0
determinism: D0
cli: []
mcp: []
journal: []
updated: 2026-12-19
---

# AUTO.CLI.COMP: Generated shell completions

## Purpose

Completion scripts for bash, zsh, fish and PowerShell, generated from the same CLI tree, so completion offers exactly the registered commands and their parameters, with units for quantity parameters.

## Scope

**In:**
- Completion scripts for bash, zsh, fish, PowerShell, written by the CLI emitter
- Static completion of domains, verb-objects, flags and enum values; unit symbols for quantity parameters

**Out:**
- Dynamic completion of element names or handles from a live session (later, not specified)
- Installing completions into a user's shell (`ECO` packaging)

## Requirements

- **REQ-AUTO.CLI.COMP-001** The CLI emitter shall write one completion script per supported shell, generated only from the CLI tree for the current manifest digest.
- **REQ-AUTO.CLI.COMP-002** Each completion script shall offer every command path in the tree and no path absent from it.
- **REQ-AUTO.CLI.COMP-003** For a quantity parameter, completion shall offer the unit symbols the registry declares for its quantity kind.

## Acceptance criteria

- **AC-1** Given fixture `fixtures/manifest/min-classes.json`, when surfaces are generated, then `completions/fid.bash`, `_fid`, `fid.fish` and `fid.ps1` exist and each starts with the generated header naming the manifest digest.
- **AC-2** Given the bash script loaded in a test shell, when completing `fid al`, then the candidates are exactly the fixture's domains starting with `al`.
- **AC-3** Given `fid demo set-offset --offset 3`, when completing, then bash offers the declared length units.
- **AC-4** Given two generations, then the scripts are byte-identical.

## Design

- **Registry command(s):** none.
- **Data structures:** none new; reads `CliTree`.
- **Algorithm:** template per shell over the ordered tree; quoting rules per shell.
- **Errors:** none at run time; generation errors propagate from the emitter.
- **Determinism:** D0.
- **Performance budget:** completion response < 100 ms in bash with 5,000 commands [unverified until measured].
- **Crate:** `fid-cli` (module `completion`); the emitter that writes the scripts is `CompletionsEmitter` in `fid-surface-gen`.
- **Surface.** The scripts are a surface of their own, `completions`, beside `cli`: `<out>/completions/fid.bash`, `_fid`, `fid.fish`, `fid.ps1` and its `surface-index.json`. Each script covers every command of the tree. The header is three `#` lines at the top, as AC-1 asks, so zsh cannot find a `#compdef` line there: `_fid` is loaded with `source _fid` after `compinit`, not from `fpath`.
- **What is completed.** First word: the domains and the host subcommands `ctrl` and `mcp`. Second: the verb-objects of the domain. Then the flags of the command: the reserved flags and one per parameter that has a flag, over every live major. A flag's value: for a quantity (or an array of quantities) the typed number followed by each unit of its kind (`3` gives `3cm` ... `3um`), the number read by the grammar of `AUTO.CLI.ARGS`; `true` and `false` for a boolean; the live majors for `--major`; file names for a `path_like` parameter, `--params` and `--project`; nothing for any other value. A kind whose only unit is `1` offers none, because that unit may be left out.
- **Lifecycle.** A major whose lifecycle is `hidden` or `removed` is absent, as in `AUTO.CLI.DISPATCH`; a command without another major is not offered.
- **Quoting.** Every offered word is made of `A-Z a-z 0-9 . _ + -` and does not start with `+` or `.`, so no script quotes anything; a tree with another word fails generation (`emit_failed`).

## Test fixtures

`fixtures/manifest/min-classes.json`, `fixtures/manifest/cli-args.json`; bash tests run on Linux CI only, PowerShell tests on Windows CI. `fixtures/cli/completions/make_fixtures.py` writes the four scripts of `min-classes.json` from the golden tree `fixtures/cli/min-classes.tree.json`, independently of the Rust code; `fixtures/surfaces/make_fixtures.py` puts them, with the header, in the `completions` surface of its trees.

## Build prompt

> In crate `fid-cli`, extend the CLI surface emitter to write completion scripts for bash (`fid.bash`), zsh (`_fid`), fish (`fid.fish`) and PowerShell (`fid.ps1`) from `CliTree`, with the generated header. Complete domains, verb-objects, flags, enum values and, for quantity parameters, the registry-declared unit symbols. Acceptance: the four cases in the spec; byte-identical regeneration. Constraints: no panic, no `unsafe`, deny `unwrap`/`expect`/`panic`/`todo`/`unimplemented`/`unreachable`; no hand-written command names in templates.

## Open questions

- **Enum values are not completed.** The CLI tree (`cli-tree-v4`) does not carry a parameter's `enum`, so the scripts cannot offer it. Completing enum values needs the tree to carry them first (a new tree schema, `AUTO.CLI.TREE`).
- **zsh and fish** scripts are checked byte for byte against the independent generator, but no test loads them in zsh or fish: CI has neither shell.
- **The host subcommands** `ctrl` and `mcp` are offered as first words; their own arguments are not completed.

## Partial build (not marked built)

`fid-cli` (module `completion`) and `fid-surface-gen` (`CompletionsEmitter`) write the four scripts; AC-1 to AC-4 are tested (AC-2 and AC-3 in bash on Linux and in Windows PowerShell). Open before this node counts as built:

- Enum values (Scope, In) are not completed; see Open questions.
- The performance budget (completion under 100 ms in bash with 5,000 commands) is not measured.

- Maintainer waiver 2026-12-19 (AGENTS rule 1), by the maintainer's agent under the standing delegation of such decisions: this page's Design, Test fixtures and Open questions were changed in the PR with the code, to record the decisions the build had to make (the separate surface, the header and zsh, the value rules, quoting).

## Children

_Leaf: none._
