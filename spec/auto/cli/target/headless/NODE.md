---
id: AUTO.CLI.TARGET.HEADLESS
title: Headless project session with locking and human upgrade
level: 4
parent: AUTO.CLI.TARGET
kind: task
status: leaf
phase: P0
size: M
owners: []
claimed_by:
satisfies: [REQ-AUTO.CLI.TARGET-001, REQ-AUTO.CLI.TARGET-003, REQ-AUTO.CLI.TARGET-004]
covers: []
depends_on: [AUTO.CLI.TARGET.SELECT, AUTO.SURF.JOBS, AUTO.SURF.ROOTS, CORE.BUS.API]
side_effect: R0
determinism: N
cli: []
mcp: []
journal: []
updated: 2026-12-15
built_in: [fid-cli, fid-compose]
built_pr: 857
---

# AUTO.CLI.TARGET.HEADLESS: Headless project session with locking and human upgrade

## Purpose

Runs a `fid` command in an in-process session on a project file without any window: resolve the project reference, open it with the storage lock, run the command through the shared invocation tracker, and release the project on every exit path including interrupt. It also carries the CLI side of the D-012 human upgrade for headless sessions (an OS user-presence check), because the session is where the principal lives.

## Scope

**In:**
- Resolving `--project` / `FID_PROJECT` values: a root handle for any principal, a raw path only for a session already upgraded to `human`
- Opening the project for reading (R0/R1 commands) or writing (W commands) through `CORE.STO.LAYOUT`
- Turning a `locked` error into `conflict` naming the holder
- Releasing the lock on normal exit, error and interrupt
- `--confirm-human`: asking `CORE.BUS.PRIN` for the OS user-presence upgrade of this session's principal

**Out:**
- Target choice (`AUTO.CLI.TARGET.SELECT`)
- The running-app target (`AUTO.CLI.TARGET.APP`)
- Lock file format and stale-lock rules (`CORE.STO.LAYOUT`)
- The upgrade mechanism and the user-presence check itself (`CORE.BUS.PRIN`, `TRUST.SIGN.UV`)
- Interrupt handling and progress rendering (`AUTO.CLI.JOB`)

## Requirements

- **REQ-AUTO.CLI.TARGET.HEADLESS-001** When the headless target is selected, the CLI shall open the project in an in-process session, run the command through the `AUTO.SURF.JOBS` tracker and close the session before exiting.
- **REQ-AUTO.CLI.TARGET.HEADLESS-002** When the process exits after a normal finish, a failure or an interrupt, the CLI shall release the project's write lock before the process ends.
- **REQ-AUTO.CLI.TARGET.HEADLESS-003** If the project has to be opened for writing and the storage layer reports it `locked`, then the CLI shall exit 4 with `conflict` naming the process ID and host of the holder and shall not open a second writer.
- **REQ-AUTO.CLI.TARGET.HEADLESS-004** When the command is of class R0 or R1 and `--confirm-human` is not given, the CLI shall open the project read-only and shall not take the write lock.
- **REQ-AUTO.CLI.TARGET.HEADLESS-008** When the command is of any other class that can be sent, the CLI shall open the project for writing.
- **REQ-AUTO.CLI.TARGET.HEADLESS-009** When `--confirm-human` is given, the CLI shall open the project for writing whatever the class, because the confirmation is an entry of the project's journal.
- **REQ-AUTO.CLI.TARGET.HEADLESS-010** If `--confirm-human` is given and no project is selected, then the CLI shall exit 2 with `confirmation_needs_project` and ask nobody.
- **REQ-AUTO.CLI.TARGET.HEADLESS-005** If the project value is a raw path and the session principal is not `human`, then the CLI shall exit 3 with `raw_path_refused` and open nothing.
- **REQ-AUTO.CLI.TARGET.HEADLESS-011** (D-134) If a project is damaged so that its state cannot be read, then a command that needs it shall be refused with the damage; when `--damaged` is given and the command only reads, it shall run on what is left of the project, and a warning on standard error shall name the damage, the number of entries that are missing, and the elements that a missing entry changed.
- **REQ-AUTO.CLI.TARGET.HEADLESS-006** When `--confirm-human` is given, the CLI shall request the OS user-presence upgrade from `CORE.BUS.PRIN` before opening the project, and if the check fails or is unavailable, then it shall exit 3 with `human_confirmation_failed` and run nothing.
- **REQ-AUTO.CLI.TARGET.HEADLESS-007** The headless target shall produce envelopes through the same `AUTO.SURF.ENV` encoder as the app target, with no target-specific fields.

## Acceptance criteria

- **AC-1** Given a project `p` under the approved root `work`, when `fid project create-part --project root:work/p --label P --json` runs, then the envelope outcome is `committed`, the project journal grows by one entry and the lock record is empty after the exit.
- **AC-2** Given the same project locked by another writer, when a W2 command runs headless, then exit 4 with `conflict` naming its process ID and host, and the journal is unchanged.
- **AC-3** Given the locked project of AC-2, when R0 `project.list_elements@1` runs headless, then it succeeds read-only and the lock record is unchanged.
- **AC-4** (interrupt) Given a long fixture command `demo.slow_job@1`, when SIGINT (Ctrl+C on Windows) arrives mid-run, then the job is cancelled and the lock file is gone when the process exits.
- **AC-5** (error path) Given principal `script` and `--project C:\data\min.fid`, then exit 3 with `raw_path_refused` and nothing is opened.
- **AC-6** (error path) Given `--confirm-human` and a fake user-presence provider that denies, then exit 3 with `human_confirmation_failed`; given one that approves and a raw path, the command runs and the journal entry's principal kind is `human`.
- **AC-9** (D-134) Given a project in which the payload of one group is damaged, when its elements are listed, then the command is refused; with `--damaged`, then the other elements are listed, the group and what is in it are not, and standard error names the damaged entry; given a parameter that names the group, then the refusal names its entry; given a command that writes, then it is refused with and without the flag.
- **AC-7** Given an approving provider, when R0 `project.list_elements@1` runs with `--confirm-human` on a handle and on a raw path, then it succeeds and the journal grows by one `principal_upgrade` entry each time; given no project, then exit 2 with `confirmation_needs_project` and the provider is not asked.
- **AC-8** Given a command with a major 1 for everyone and a major 2 that only a `human` may see, when it is given with `--confirm-human`, then major 1 is checked and sent, and every usage error reads as without the flag.

## Design

- **Registry command(s):** none.
- **Data structures:** `trait Connector { principal_kind(&self); confirm_human(&mut self) -> Result<(), ApiError>; runs_without_project(&self, &CommandId) -> bool; open(self: Box<Self>, ProjectRef, OpenMode) -> Result<Box<dyn TargetTransport>, OpenError>; without_project(self: Box<Self>) -> Box<dyn TargetTransport>; }`, defined in `fid-cli` (module `target`) and implemented by `HostConnector` of `fid-compose` over `InProcessHost` (`AUTO.SURF.COMPOSE`). The returned transport holds that host's `HostTransport` (an `InProcTransport` over a `LocalPort`, with the project guard), so dropping it closes the session and then releases the lock. `fid-cli` holds no bus, store, presence or grant type.
- **Algorithm:** (1) all checks of `AUTO.CLI.DISPATCH` and `AUTO.CLI.GATE` that need no project, so a command that is refused anyway opens nothing and asks nobody. With `--confirm-human` they are made as for a `human`, but over the tree of the session as it is, so a command or a newer major that only a `human` may see stays absent. (2) The target (`AUTO.CLI.TARGET.SELECT`); a raw path is refused here unless `--confirm-human` is given. (3) `confirm_human()`, which takes no provider: `InProcessHost` runs the `CORE.BUS.PORT` upgrade with the provider the composition root installed, and the confirmation stays pending until the project is open. (4) The mode from the command's class, or for writing with `--confirm-human`. A dry run follows its class too and takes the lock for a write command: it commits nothing, but checks against a project that nobody changes meanwhile. (5) `open(project, mode)`: `InProcessHost` resolves the handle, applies the raw-path rule again, opens through `CORE.STO.LAYOUT`, and commits a pending upgrade before returning. (6) The session that comes back must have the principal kind that the command was checked for; otherwise `human_confirmation_failed`. (7) One invocation through the tracker. (8) The transport is dropped before the function returns. A relative path is taken from the current folder.
- **Errors:** the exit code follows from the envelope's error code by the one table of `AUTO.CLI.OUT`: `conflict` (4, `cli_error: locked`), `raw_path_refused` (3), `policy_refused` with `cli_error: human_confirmation_failed` (3), `usage_error` with `cli_error: confirmation_needs_project` (2), `precondition_failed` with `cli_error: project_not_opened` and the storage layer's code (4), and the bus's refusals of a handle as `AUTO.SURF.INPROC` maps them.
- **Determinism:** N (file locks, OS prompts); command results keep the determinism of the command.
- **Performance budget:** open plus close of `min.fid` < 150 ms on reference hardware [unverified until measured].
- **Crate:** `fid-cli` (the target logic and `Connector`); the session, the upgrade and the project open run in `fid-compose` (`AUTO.SURF.COMPOSE`), which `fid-cli` cannot link (REQ-CORE.BUS.LINT-004).

## Test fixtures

Projects are created by the tests through `CORE.STO.LAYOUT`. `crates/fid-cli/tests/target.rs` uses a fake `Connector` that writes down what is asked of it; `crates/fid-compose/tests/cli.rs` uses the real one on a real project, with a fake user-presence provider for AC-6.

## Build prompt

> In crate `fid-cli`, module `target`, implement `run` (one `fid` argv from its checks to its envelope) over `trait Connector`; in `fid-compose`, implement `Connector` over `InProcessHost` and use it in the `fid` entry point. Follow the order of the Algorithm above: refuse whatever can be refused before anybody is asked or anything is opened; then `--confirm-human`; then open read-only for R0/R1 and for writing otherwise; check the principal kind of the session that comes back; run one invocation through `fid_surface` tracking; drop the transport before returning. `fid-cli` never opens the project or runs the upgrade itself. Acceptance: AC-1..AC-3, AC-5 and AC-6 on a real project, and the order of the steps with a fake connector. Constraints: no panic, no `unsafe`, deny `unwrap`/`expect`/`panic`/`todo`/`unimplemented`/`unreachable`; raw paths stay refused for `script` (CONSTITUTION §3, D-012).

## Open questions

- **Amended 2026-11-25 (AUTO.SURF.COMPOSE, CORE.BUS.PORT):** `fid-cli` may link no CORE crate but the bus API (REQ-CORE.BUS.LINT-004), so it cannot call the `CORE.BUS.PRIN` upgrade or `CORE.STO.LAYOUT` itself. It now receives an `InProcessHost` transport through a connector. The upgrade takes no provider from `fid-cli`, and the raw-path rule is also enforced where the project is opened. Requirements are unchanged.
- **Amended 2026-12-15 (built):** the lock record has the process ID and the host, not the app, so `conflict` names those. `conflict` has exit 4 in the table of `AUTO.CLI.OUT`, which is the only place that gives exit codes; this node said 3. REQ-008 states the mode of the classes that REQ-003 and REQ-004 left out.
- **AC-4 and the interrupt part of REQ-002** belong to `AUTO.CLI.JOB`. An in-process call cannot be cancelled yet. When Ctrl+C ends the process, the operating system releases the lock, and the next writer takes the stale record over (`CORE.STO.LAYOUT`).
- `--confirm-human` fails closed in the shipped program: no user-presence provider is listed (`AUTO.SURF.COMPOSE`).
- `--params @root:…` is refused: nothing reads a file behind a handle for the command line yet.

## Children

_Leaf: none._
