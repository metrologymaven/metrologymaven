---
id: OUTR.CONTENT.TUT.START
title: From installation to the first report: a page that runs
level: 4
parent: OUTR.CONTENT.TUT
kind: task
status: leaf
phase: P1a
size: S
owners: []
claimed_by:
satisfies: [REQ-OUTR.CONTENT.TUT-004, REQ-OUTR.CONTENT.TUT-005]
covers: []
depends_on: []
uses_artifacts: [ECO.REL.PKG]
side_effect: R0
determinism: D1
cli: []
mcp: []
journal: []
updated: 2026-12-22
---

# OUTR.CONTENT.TUT.START: From installation to the first report: a page that runs

## Purpose

The first page a new user follows after installing `fid`: one small job from the settings that allow a folder to a report, with made-up numbers and no measuring machine. Its command boxes are its test: a tool types them into the shell of the system with the installed program and compares every answer with the one on the page. What the program cannot do yet is said on the page, at the step where the user meets it, so the page also measures how much of the product can be used.

It needs no published release, no example project and no replay, unlike `OUTR.CONTENT.TUT.CORE`, so it can be kept true from the first package on.

## Scope

**In:**
- The page `docs/cli/first-report.md`
- `cargo xtask page-run`, which does what a page says and compares the answers
- Running the page with the built packages on Linux, Windows and macOS

**Out:**
- The tutorial on the journal, replay and verification (`OUTR.CONTENT.TUT.CORE`)
- Tutorials of the apps (`OUTR.CONTENT.TUT.REPORT` and its siblings)
- The commands that the page uses (their own nodes)

## Requirements

- **REQ-OUTR.CONTENT.TUT.START-001** The page shall lead from the installed program through allowing a folder, creating a project, entering points, fitting features, measuring a distance, importing a table and undoing a step to a report.
- **REQ-OUTR.CONTENT.TUT.START-002** Every command on the page shall be followed by the answer that the program gives, in which text may be left out visibly and IDs have names.
- **REQ-OUTR.CONTENT.TUT.START-003** When the page is run, the tool shall type each command into `sh`, or on Windows into PowerShell, in the order of the page, and shall fail at the first command whose exit code is not 0 or whose answer is not the one on the page, naming the line of the page.
- **REQ-OUTR.CONTENT.TUT.START-004** If a page has a block that the tool cannot do or check, then the tool shall refuse the page.
- **REQ-OUTR.CONTENT.TUT.START-005** Where the program cannot do what a user expects at a step, the page shall say so at that step.
- **REQ-OUTR.CONTENT.TUT.START-006** The page shall need no knowledge of the project's own terms: each is explained where it is first used.

## Acceptance criteria

- **AC-1** Given the built packages installed as a user would, when the page is run on Linux, Windows and macOS, then every command gives the answer of the page.
- **AC-2** (error path) Given a page with a wrong answer, a missing line, an extra line or a command that fails, when it is run, then the tool exits 1 and names the command.
- **AC-3** (error path) Given a page with a command without an answer, an unknown kind of block or a variable set for one shell only, then the tool exits 2 and runs nothing.
- **AC-4** Given the page, when it is parsed, then no line of an answer is left out as a whole.
- **AC-5** Given the page, when its last step is run, then a report exists as a file that the user can open.

## Design

- **Registry command(s):** none; repository tool `cargo xtask page-run --page <md> --folder <dir> [--settings]`.
- **Page format:** fenced blocks; the info string says what a block is: `sh` (one command, or `export`), `powershell` (the same variable), `text` (the answer), `json settings`, `json <file>`, `csv <file>`. In an answer `…` stands for any text within a line and `<name>` for an ID, the same one each time.
- **Settings:** written only with `--settings`, by an administrator, to the path that the page's own table names, and only if there is none.
- **Determinism:** D1: IDs and digests of the journal differ between runs; the measured values on the page do not.
- **Crate:** `fid-xtask` (module `page_run`); `packaging/{linux,macos}/page.sh` and `packaging/windows/page.ps1`; workflow `packages.yml`.

## Test fixtures

None beyond the page itself and a stand-in program written by the test.

## Build prompt

> Write `docs/cli/first-report.md` for someone who has just installed `fid` and never used it: allow a folder, create a project, enter points, fit two planes and a circle, measure a height with limits, import a CSV table, undo, check the journal, make a report. Plain words, every term explained where it first occurs, and every gap of the program stated where the user meets it. Every command is a fenced `sh` block followed by a `text` block with its answer. Add `cargo xtask page-run --page <md> --folder <dir> [--settings]` to `fid-xtask`, which runs the blocks in order in the shell of the system, binds `<name>` to IDs, treats `…` as any text within a line, and refuses what it does not know. Run the page with the installed packages in the `packages` workflow on all three systems. Tests: AC-1 to AC-5. Constraints: no panics, no network.

## Open questions

- AC-5 cannot pass yet: the report commands do not work from the command line. The page says so at that step.
- REQ-OUTR.CONTENT.TUT-005 asks for the time a new user needs. Nobody has measured it, so the page gives none.
- The page is not in the packages; its links lead to pages that are not there either.

## Children

_Leaf: none._
