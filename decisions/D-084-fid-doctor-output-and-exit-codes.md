---
id: D-080
title: fid doctor prints its report and exits with the outcome of the check
status: accepted
raised_by: Implementation of PLAT.DOCTOR.CMD
blocks: []
decide_by: 2026-12-22
updated: 2026-12-22
---

# D-080: `fid doctor` prints its report and exits with the outcome of the check

**Status: ACCEPTED 2026-12-22, by the implementing agent under D-052, subject to the independent review of the pull request.**

## Question

`AUTO.CLI.OUT` gives every `fid` command one table of exit codes and, with `--json`, one result envelope on standard output. `PLAT.DOCTOR.CMD` asks for something else: `--json` prints exactly the report document, and the exit code is the outcome of the check (0 to 4), with 64 for a usage error and 70 for an internal error. Codes 1 to 4 mean different things in the two tables. Which one does `fid doctor` follow?

## Context

- The doctor is run by installers, deployment scripts and support staff, often on a computer where the rest of the program does not start. They branch on "supported or not", and pass the report file on to somebody else, who opens it with `fid doctor show-report`.
- A diagnosis that needs a session, the command tree and the settings cannot diagnose a computer on which one of them fails.
- `fid canon` already runs before the command tree. `accept.check_fixes@1` already has an exit code of its own in `AUTO.CLI.OUT`.

## Options

| Option | For | Against |
|---|---|---|
| A. The common table and envelope | One rule for every command | The acceptance criteria of `PLAT.DOCTOR.CMD` cannot hold; a script has to dig the outcome out of JSON; the saved file is an envelope, not a report |
| B. **`fid doctor` follows its own node** (accepted) | Works when nothing else does; the exit code answers the question; the saved file is the report | One documented exception to the common table |

## Decision

Option B, for the command line only. The `fid` program answers `fid doctor`, `fid doctor run-check` and `fid doctor show-report` itself, before it builds the command tree. The two registry commands exist as well and go through the bus like any other: an agent gets the usual envelope with the same report in it, always redacted. `docs/cli/exit-codes.md` names the exception.

## Consequences

- `--include-identifying` exists on the command line only. It is not a parameter of `doctor.run_check@1`, so no agent can ask for it.
- A command added to the `doctor` domain later (`run-benchmark`) follows the common table unless its node says otherwise.
- The number D-080 leaves a gap on purpose: several sessions were adding decisions at the time.
