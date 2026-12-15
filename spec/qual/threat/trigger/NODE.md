---
id: QUAL.THREAT.TRIGGER
title: PR-level threat-model review trigger
level: 3
parent: QUAL.THREAT
kind: task
status: leaf
phase: P1a
size: S
owners: []
claimed_by:
built_in: [fid-xtask]
built_pr: 879
satisfies: [REQ-QUAL.THREAT-005]
covers: []
depends_on: []
uses_artifacts: [CORE.REG.MAN, ECO.CI.GATES]
side_effect: R0
determinism: D0
cli: []
mcp: []
journal: []
updated: 2026-12-15
---

# QUAL.THREAT.TRIGGER: PR-level threat-model review trigger

## Purpose

A CI check on every PR that detects architecture changes the threat model must answer for (a new command of class M1, S1, W3, X1 or A0, a new network listener, a new trust boundary) and requires either a threat-register change in the same PR or a linked issue labelled `threat-model`. It makes out-of-cycle reviews happen when the architecture changes rather than only at minor releases.

## Scope

**In:**
- Command trigger: compare the Registry Manifest of the PR's base and head; any command added, or whose class changed, to M1, S1, W3, X1 or A0 triggers; a new major counts as a new command
- Listener trigger: a change to `security/listeners.toml` (inventory of crates that open listening sockets), plus a scan of the changed Rust files of the product for a fixed list of listening-socket API names in crates that the inventory does not have
- Boundary trigger: a change to `security/threat/boundaries.toml`
- Check trigger: a change to the source of this check
- Satisfaction: the PR changes `security/threat/register.toml`, or its text links an open issue of this repository with the label `threat-model`
- Registration of the check in `ci-gates.toml` for the relevant globs

**Out** (and which node owns it instead):
- Register content and check (owned by `QUAL.THREAT.REG`)
- Generating the Registry Manifest (owned by `CORE.REG.MAN`)
- Selecting gates per PR (owned by `ECO.CI.GATES`)

## Requirements

- **REQ-QUAL.THREAT.TRIGGER-001** When a PR's head manifest contains a command of class M1, S1, W3, X1 or A0 that is absent from the base manifest or had another class there, the check shall report a `command` trigger naming the command.
- **REQ-QUAL.THREAT.TRIGGER-002** When a PR changes `security/listeners.toml`, `security/listener-apis.txt` or `security/threat/boundaries.toml`, or contains a listed listening-socket API in a changed product file of a crate not in the listener inventory, the check shall report a `listener` or `boundary` trigger.
- **REQ-QUAL.THREAT.TRIGGER-003** If a trigger fires and the PR neither changes `security/threat/register.toml` nor links an open issue labelled `threat-model`, then the check shall fail and list every trigger.
- **REQ-QUAL.THREAT.TRIGGER-004** The check shall treat the PR body and the issues as untrusted data, and read the body only from the CI-provided event file and the labels only from an export of the issues.
- **REQ-QUAL.THREAT.TRIGGER-005** When a PR changes a source file of this check, the check shall report a `check` trigger naming the file.
- **REQ-QUAL.THREAT.TRIGGER-006** If the base or the head manifest has no command, then the check shall fail as for an input that cannot be read.

## Acceptance criteria

- **AC-1** Given fixture `fixtures/qual/threat/trigger/new-x1/` (head manifest adds `demo.upload@1` of class X1, no register change, no link), when `cargo xtask qual threat trigger --base base-manifest.json --head head-manifest.json --changed changed.txt --event event.json --issues issues.json --root tree` runs, then it exits 1 and names `demo.upload@1`.
- **AC-2** Given the same with `security/threat/register.toml` in `changed.txt`, then it exits 0.
- **AC-3** Given the same with an event linking issue 42, which is open and has the label `threat-model` in the export, then it exits 0; an issue without the label, a closed one, and a number in a comment, in code or in a quote do not answer.
- **AC-4** Given `listener/` (a changed file in crate `fid-demo` calls `TcpListener::bind`, crate absent from `listeners.toml`), then it exits 1 with a `listener` trigger.
- **AC-5** Given `w2-only/` (new W2 command), then it exits 0 with no trigger.

## Design

- **Registry command(s):** none; repository tool `cargo xtask qual threat trigger --base <manifest> --head <manifest> --changed <file> --event <json> --issues <json> [--root <dir>]` (R0: reads only).
- **Data structures:** `Trigger::{Command(id@major, class, class before), Listener(text), Boundary(text), Check(text)}`; listener API list in `security/listener-apis.txt` (for example `TcpListener::bind`, `UdpSocket::bind`, `UnixListener::bind`) [heuristic].
- **Issues:** the event of GitHub has the text of the PR but not the labels of the issues that it links. So the labels come from an export, in the form that `QUAL.EVID.ANOM` reads.
- **Content, not diff:** the changed files are read as they are now. A test keeps every crate that listens today in the inventory, so a name found elsewhere is new, and no diff has to be parsed. Tests, benches, examples and comment lines are left out.
- **Manifests:** `fid-registry-build` writes the manifest of a commit.
- **What it is for:** it reminds people who mean well. The PR brings its own lists, its own head manifest and its own copy of the check, so this is no barrier for somebody who wants to get past it. That is what reviews are for.
- **Algorithm:** load both manifests (Registry Manifest JSON from `CORE.REG.MAN`), map command ID to class; diff; scan changed `.rs` files for listed API names and map files to crates by path prefix; read the linked numbers (`#42`, or the address of an issue of this repository) from the event file and look up their labels.
- **Errors:** `TRIGGER-PARSE(file)`; exit 0 pass, 1 unanswered trigger, 2 bad input.
- **Determinism:** D0.
- **Performance budget:** under 2 s.
- **Crate:** `fid-xtask` (module `qual::threat`, file `trigger.rs`).

## Test fixtures

`fixtures/qual/threat/trigger/{new-x1,listener,w2-only}/` with synthetic manifests, change lists and event files; CC-BY-4.0.

## Build prompt

> In `fid-xtask` module `qual::threat`, add `qual threat trigger --base <manifest.json> --head <manifest.json> --changed <file> --event <json> --issues <json> [--root <dir>]`. Triggers: a command in head of class M1, S1, W3, X1 or A0 that is new or changed class versus base (Registry Manifest JSON, commands with id and side-effect class); a change to `security/listeners.toml`, `security/listener-apis.txt`, `security/threat/boundaries.toml` or the source of the check; a changed `.rs` file of the product using an API from `security/listener-apis.txt` in a crate not listed in `security/listeners.toml`. Satisfied if `security/threat/register.toml` is in the changed list or the event links an open issue that has the label `threat-model` in the export. Treat PR body and labels as untrusted. Exit 0/1/2. Add a gate entry to `ci-gates.toml` (globs: manifest sources, `security/**`, `**/*.rs`). No panics, deny unwrap/expect. Tests: AC-1..AC-5 of spec node QUAL.THREAT.TRIGGER.

## Open questions

- **Maintainer waiver of AGENTS rule 1, 2026-12-15:** this page and its code are one change, because the page records what the code does.
- The listening-socket API scan is a heuristic; a listener opened through a third-party crate is caught only through the inventory.
- What the search for names does not see: a function imported under another name, a call that a macro builds, a file that does not end in `.rs`, a crate inside of a listed one, a function of a listed crate that opens the socket for another, and what a listed crate changes in its own listeners. What it reports without need: test code inside of `src/`, a name in a string or in a block comment, and sockets used for outgoing traffic only.
- A change of class is compared, not a change of who can reach a command (`mcp_projection`, `exposure`, `network`), and the classes D1 and I1 ask nothing, as in REQ-QUAL.THREAT-005. Whether they should is a question for the parent.
- Any change to the register answers, and so does any open issue with the label. Whether the answer fits is for the reviewer to judge.
- `boundaries.toml` is written by hand. Nothing compares it with the drawing in `PREAMBLE.md` or with the boundaries named in the register.
- A merge queue has events without a pull request; the check exits with 2 there.
- The gate is in `ci-gates.toml`, which CI does not run yet (`ECO.CI.WF`). The job has to make the manifests and the export first.

## Children

_Leaf: none._
