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
updated: 2026-12-22
built_in: [fid-cli, fid-surface-gen]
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
- **Performance budget:** completion response < 100 ms in bash with 5,000 commands (measured in `bash_answers_within_the_budget`).
- **Crate:** `fid-cli` (module `completion`); the emitter that writes the scripts is `CompletionsEmitter` in `fid-surface-gen`. REQ-001's "CLI emitter" is met by this emitter over the same `CliTree` as `CliEmitter`: a surface of its own keeps the `cli` surface's index and file set as they are, so the completion scripts can change without regenerating the CLI documents.
- **Surface.** The scripts are a surface of their own, `completions`, beside `cli`: `<out>/completions/fid.bash`, `_fid`, `fid.fish`, `fid.ps1` and its `surface-index.json`. Its index lists the command majors the scripts offer (`completion::covers`): those `AUTO.CLI.DISPATCH` shows to a human. The header is three `#` lines at the top, as AC-1 asks, so zsh cannot find a `#compdef` line there: `_fid` is loaded with `source _fid` after `compinit`, not from `fpath`.
- **What is completed.** First word: the domains, the host subcommands `ctrl` and `mcp`, and `--help`, `--version` and `help`. Second: the verb-objects of the domain. Then the flags of the command: the reserved flags and one per parameter that has a flag, over every live major. A flag's value: for a quantity (or an array of quantities) the typed number followed by each unit of its kind (`3` gives `3cm` ... `3um`), the number read by the grammar of `AUTO.CLI.ARGS`; `true` and `false` for a boolean; the live majors for `--major`; file names for a `path_like` parameter and `--project`; `-` for `--params`, which reads standard input or a handle, never a path (a handle such as `@root:in/p.json` is typed in full); nothing for any other value. A kind whose only unit is `1` offers none, because that unit may be left out.
- **Lifecycle.** A major is offered when `dispatch::visible` shows it to a human: one whose lifecycle is `hidden` or `removed` is absent, and a command without another major is not offered.
- **`--flag=value` in bash.** bash splits a word at `=` and `:` (`COMP_WORDBREAKS`). After `--flag=` the value is completed as after `--flag`; after a `:` (as in `root:`) nothing is offered. File names are offered with `compopt -o filenames`, one per line, so directories get their `/` and a name with a space stays one word.
- **Quoting.** Every offered word is made of `A-Z a-z 0-9 . _ + -` and does not start with `+` or `.`, so no script quotes anything; a tree with another word fails generation (`emit_failed`).

## Test fixtures

`fixtures/manifest/min-classes.json`, `fixtures/manifest/cli-args.json`; bash tests run on Linux CI only, PowerShell tests on Windows CI. `fixtures/cli/completions/make_fixtures.py` writes the four scripts of `min-classes.json` from the golden tree `fixtures/cli/min-classes.tree.json`, independently of the Rust code. It follows the same templates, so it checks the wiring rather than the meaning; the tests that run the scripts in bash and PowerShell check what is offered. `fixtures/surfaces/make_fixtures.py` puts them, with the header, in the `completions` surface of its trees.

## Build prompt

> In crate `fid-cli`, extend the CLI surface emitter to write completion scripts for bash (`fid.bash`), zsh (`_fid`), fish (`fid.fish`) and PowerShell (`fid.ps1`) from `CliTree`, with the generated header. Complete domains, verb-objects, flags, enum values and, for quantity parameters, the registry-declared unit symbols. Acceptance: the four cases in the spec; byte-identical regeneration. Constraints: no panic, no `unsafe`, deny `unwrap`/`expect`/`panic`/`todo`/`unimplemented`/`unreachable`; no hand-written command names in templates.

## Open questions

- **Listed texts (solved 2026-12-22).** The tree of the program carries the texts that a parameter's `enum` lists (`choices`), and the scripts offer them after its flag. A text that a script would have to quote is not offered, and the help shows all of them.
- **2026-12-24, the budget in bash is not met here:** `bash_answers_within_the_budget` (5,000 made-up commands) needed 100 to 171 ms for its first or second question in six runs on the build machine, 131 ms in a run of its own; the budget is 100 ms. The answers themselves are right. The program has 523 commands; its time has not been measured. The test stays red. Next: make the script look up a command without going through all of them, or measure on a named reference machine.
- **zsh and fish** scripts are checked byte for byte against the independent generator, but no test loads them in zsh or fish: CI has neither shell.
- **The host subcommands** `ctrl` and `mcp` are offered as first words; their own arguments are not completed.
- **Windows PowerShell 5.1** does not call a native completer for a bare `-` or `--`, so `--<Tab>` offers nothing there (`--o<Tab>` works). Where a script offers nothing (a free value, an empty number), PowerShell falls back to file names.
- **zsh, fish and PowerShell** do not complete the `--flag=value` form; they offer nothing after it.
- **A value that looks like a flag** (`--note --offset 3`) is read by the scripts as a flag, so units are offered where the CLI reads the value of `--note`.

Maintainer waiver 2026-12-19 (AGENTS rule 1), by the maintainer's agent under the standing delegation of such decisions: this page's Design, Test fixtures and Open questions were changed in the PR with the code, to record the decisions the build had to make (the separate surface, the header and zsh, the value rules, `--flag=value` in bash, quoting).

## Children

_Leaf: none._
