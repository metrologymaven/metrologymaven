---
id: AUTO.CLI.JOB
title: Terminal progress and interrupt-to-cancel
level: 3
parent: AUTO.CLI
kind: task
status: leaf
phase: P0
size: S
owners: []
claimed_by:
satisfies: [REQ-AUTO.CLI-006]
covers: []
depends_on: [AUTO.SURF.JOBS, AUTO.SURF.INPROC, AUTO.CLI.OUT, CORE.BUS.WATCH]
side_effect: R0
determinism: N
cli: []
mcp: []
journal: []
updated: 2026-12-22
---

# AUTO.CLI.JOB: Terminal progress and interrupt-to-cancel

## Purpose

Shows on the terminal what a command does while it runs, and turns Ctrl+C into the wish to stop. It shows the steps of the handle that the in-process transport gives out, or the progress events of the running app or of a job (D-124), and sets the cancel flag of the call (D-093). A second Ctrl+C ends the program without waiting, and the exit code says that the outcome is unknown.

## Scope

**In:**
- One line on standard error, only on a terminal
- First interrupt (Ctrl+C, SIGINT, console control event): ask to stop and wait
- Second interrupt: end with the `no_reply` code

**Out:**
- The steps and their sentence (`CORE.BUS.WATCH`)
- Where a call stops (D-093)
- Invocation tracking and timeout classification (`AUTO.SURF.JOBS`)
- Job cancellation semantics (`CORE.JOB`)

## Requirements

- **REQ-AUTO.CLI.JOB-001** While a command runs for more than 2 s and standard error is a terminal, the CLI shall show the sentence of the last step on one line of standard error, written over at least once and at most 5 times per second.
- **REQ-AUTO.CLI.JOB-002** When the user interrupts once while a command runs, the CLI shall ask the command to stop, say that it stops after this step and that a second Ctrl+C ends at once, and wait for its end; it shall then exit with the code of the real outcome, or, if the command was cancelled, exit 5 and show the text that the command gave about what stays, or `Stopped. The project was not changed.` if it gave none.
- **REQ-AUTO.CLI.JOB-003** When the user interrupts a second time, the CLI shall end at once with exit code 7 (`no_reply`), and, if standard error can be written at once, name the job if there is one and say that the journal shows whether the command was carried out and that the files of an export have to be checked. With `--json` standard output stays empty; the exit code is the answer.
- **REQ-AUTO.CLI.JOB-004** The CLI shall never exit 0 after an interrupt unless the final state is committed, computed or dry_run.
- **REQ-AUTO.CLI.JOB-005** If standard error is not a terminal, or `--json` is given, then the CLI shall write no progress and nothing about an interrupt but the final outcome.
- **REQ-AUTO.CLI.JOB-006** While a command that has told no step runs for more than 2 s, the CLI shall show `Still working` with the seconds since its start, and it shall add them to the sentence of a step that has not changed for 10 s, as in `Reading results: 12,000 of 100,000 (30 s)`.
- **REQ-AUTO.CLI.JOB-007** When the command ends, the CLI shall clear the line before it writes the answer, and the line shall not delay the end of the program by more than 20 ms.
- **REQ-AUTO.CLI.JOB-008** The CLI shall cut the line to one column less than the terminal is wide, so that it never becomes two.
- **REQ-AUTO.CLI.JOB-009** The time shall count from the moment when the project is opened or the call begins, and not while the program reads standard input or waits for an answer of a person.
- **REQ-AUTO.CLI.JOB-010** If the user interrupts before the call begins, then the CLI shall end at once with exit code 5, and the command shall not have run. The change from before to running is one atomic step, so an interrupt either ends the program or sets the flag. With `--json` standard output stays empty.
- **REQ-AUTO.CLI.JOB-011** While a command runs, the program shall hold no lock on standard output or standard error, so that the line and the interrupt can always be written.

## Acceptance criteria

- **AC-1** Given the fake bus job `J1` that publishes progress every 200 ms and honours cancel after 300 ms, when the test harness sends one interrupt, then `job.cancel_job@1` is sent once and the CLI exits 5.
- **AC-2** Given a command that commits before the wish to stop is seen, when interrupted once, then the CLI exits 0 and prints the journal entry hash.
- **AC-3** Given a job that ignores cancel, when interrupted twice, then the CLI exits 7 and standard error names `J1`; given a test command in this process that does so, then the CLI exits 7 and names the journal.
- **AC-4** Given the program on a pseudo terminal and a test command that tells steps for 3 s, then the output holds sentences with rising counts, not more than 5 for each second, the line is cleared before the answer, and with standard error in a file or with `--json` that file holds no progress.
- **AC-5** Given a clock of the test and a command that tells nothing, when 1.9 s have passed, then nothing is shown; after 2 s and after 30 s the line is `Still working (2 s)` and `Still working (30 s)`. Given a step that stays the same for 10 s, then its sentence ends with the seconds.
- **AC-6** Given the program and a command that tells steps, when it gets one real SIGINT after the first line (Unix), then it exits 5, says that the project was not changed, and the journal has as many entries as before.
- **AC-7** Given a terminal 20 columns wide and a longer sentence, then no line longer than 19 columns is written; given an unknown width, then none longer than 79.
- **AC-8** Given the program that waits for parameters on standard input or for the answer to a question, when it gets one SIGINT, then it ends with exit code 5 and has written no progress.
- **AC-9** Given the thread of the line while it waits, when it is told to end, then it has ended within 20 ms, the median of 100 runs [unverified until measured].
- **AC-10** Given the program while a command runs, then another thread can write to standard error; AC-4 and AC-6 run the program itself and would hang otherwise.

## Design

- **Registry command(s):** for a job `job.cancel_job@1` (W1) via `AUTO.SURF.JOBS`; none for a call in the process.
- **Data structures:** `InterruptState { None, CancelRequested, Detached }`; `Line`, a pure function from step, time and width to the text, so that the times and widths are tested without waiting and on every system.
- **Algorithm:** the program takes the handle before the send. The call runs on the main thread. A second thread shows the line. It waits on a condition with a time limit and is woken at the end, so it never sleeps through it. The program passes standard output and standard error unlocked, and each line is one write. Clearing is a carriage return, blanks up to the width less one, and a carriage return: no escape sequences, which not every console of Windows understands.
- **Interrupt:** `ctrlc`, whose handler can be set once for each process, so the command line does not set it for `fid mcp`, which has its own. With its feature `termination`, which the workspace uses, the end of a session and the closing of a console window count as an interrupt too. While a command runs, all writing to standard error goes through one mutex of the program. The handler uses `try_lock` on it at the second time: it writes if it gets it, and ends the process in any case, also when the terminal is stopped (Ctrl+S). The text after the first interrupt is written by the thread that shows the line.
- **Errors:** if the handler or the thread cannot be made, the command runs without it, and a warning is written if standard error is a terminal.
- **Determinism:** N (depends on time).
- **Performance budget:** rendering < 1 % CPU.
- **Crates:** `fid-cli`, and the program `fid` in `fid-compose`, which holds the locks on the output today

## Test fixtures

Fake bus job scripts; interrupts through a test hook, plus one test that sends a real SIGINT on Unix; a pseudo terminal of the system (`script` on Linux).

## Build prompt

> In crate `fid-cli`, show the progress events of a running command and handle interrupts as D-124 and D-093 say. A second thread writes, only if standard error is a terminal and `--json` is not given, one line that is written over: from 2 s on the sentence of the last step, or `Still working (N s)`; the seconds are added to a step that did not change for 10 s; the line is cut to the width less one and cleared before the answer without escape sequences. It waits on a condition and never delays the end. Hold no lock on standard output or standard error while a command runs. First interrupt while a command runs: set the cancel flag (for a job `job.cancel_job@1` through the tracker), say so, wait, exit 5 with "Stopped. The project was not changed." if cancelled, else the code of the real outcome. Before the call begins: exit 5 at once. Second interrupt: exit 7 at once and say how to find out what happened. Never exit 0 after an interrupt unless the command committed, computed or was a dry run. Write AC-1 to AC-10 as tests first, the times with a clock of the test. Constraints: no panic, no `unsafe` beyond what the signal crate encapsulates, deny `unwrap`/`expect`/`panic`/`todo`/`unimplemented`/`unreachable`. Spec: `spec/auto/cli/job/NODE.md`.

## Open questions

- `--wait-timeout <seconds>` for scripts stood in the Scope without a requirement. It is left out until somebody needs it.
- A command that commits more than once (`program.run@1`, a batch) has to say itself what stays when it is stopped; its node owns the words.

## Children

_Leaf: none._
