---
id: TRUST.REPLAY.RUN
title: Verifier replay command
level: 3
parent: TRUST.REPLAY
kind: feature
status: leaf
phase: P1a
size: S
owners: []
claimed_by:
satisfies: [REQ-TRUST.REPLAY-001]
covers: []
depends_on: [TRUST.REPLAY.VALUE, TRUST.REPLAY.SELECT, TRUST.REPLAY.SANDBOX, TRUST.REPLAY.COMPARE, TRUST.REPLAY.KART.LOOKUP]
side_effect: R1
determinism: D0
cli: [fid verify replay]
mcp: [verify_replay]
journal: [verify.replay@1]
updated: 2026-11-17
---

# TRUST.REPLAY.RUN: Verifier replay command

## Purpose

The `verify.replay@1` command: builds the plan (SELECT), obtains the kernel (KART), runs each call in the sandbox (SANDBOX), feeds recomputed results to the comparator (COMPARE) and returns per-result and package outcomes with reasons. It is the single replay entry point used by `fid-verify` and the main CLI.

## Scope

**In:**
- Registry entry, parameters and result schema
- Orchestration and budget handling across calls
- Mapping sandbox errors to result outcomes

**Out:**
- Each step's logic (siblings)
- Combining with signature and chain checks (`TRUST.VERIFY.REPORT`)

## Requirements

- **REQ-TRUST.REPLAY.RUN-001** `verify.replay@1` shall be class R1 and take `package` (handle), `rep1_table` (optional handle; default the table bundled with the verifier), `memory_limit` and `time_budget`.
- **REQ-TRUST.REPLAY.RUN-002** When a kernel call fails with a sandbox error and no earlier step of a result gave another output than the journal has, the command shall classify every result depending on that call `NOT_REPLAYABLE` with reason `SANDBOX_<error>` and continue with independent results.
- **REQ-TRUST.REPLAY.RUN-003** The command result shall list each result's outcome, reason, first differing field, the kernel artifact origin and digest, and the REP-1 table digest.
- **REQ-TRUST.REPLAY.RUN-004** When the package-level time budget runs out, the command shall mark all results not yet compared `NOT_REPLAYABLE` with reason `BUDGET`, except those of which an earlier step gave another output than the journal has, and return the partial report.
- **REQ-TRUST.REPLAY.RUN-005** When a package has `results/values.json`, the command shall say of each value in it what `TRUST.REPLAY.VALUE` finds, and shall classify each ResultRecord of the package `NOT_REPLAYABLE`.
- **REQ-TRUST.REPLAY.RUN-006** If a value is another one than the kernel's, or the project has another value since, then the command shall classify it `DIVERGENT`, and say that another processor or build of the kernel can be the cause of the first.
- **REQ-TRUST.REPLAY.RUN-007** The first lines of the report for a person shall say that names, uncertainty and decisions were not calculated again.
- **REQ-TRUST.REPLAY.RUN-008** Where the person gives a kernel with `--kernel`, the command shall calculate with it, shall say in its first line that the project did not name it, and shall give the package no better and no worse outcome than `NOT_REPLAYABLE`.
- **REQ-TRUST.REPLAY.RUN-009** `verify_replay` shall not take a kernel.
- **REQ-TRUST.REPLAY.RUN-010** If the entry of a value names no kernel, or another one than the package, and the person gave none, then the command shall classify the value `NOT_REPLAYABLE` and say so.

## Acceptance criteria

- **AC-1** Given `fixtures/replay/run/points.zip` (three results as in the golden package, with a test kernel that exists), when `fid-verify replay points.zip --json` runs, then the package outcome is `IDENTICAL` and three results are listed.
- **AC-2** Given `fixtures/replay/run/tampered-value.zip` (one packaged value changed, signatures removed), then that result is `DIVERGENT` with first differing field `value`.
- **AC-3** (error path) Given a plan whose second call traps, then dependent results are `NOT_REPLAYABLE` with `SANDBOX_trap` and the others keep their outcomes.
- **AC-4** Given `--time-budget 0s`, then every result is `NOT_REPLAYABLE` with `BUDGET` and the command ends with a report (exit code 8, no error).
- **AC-5** (MCP) Given AC-1 inputs as handles, when `verify_replay` is called, then the result equals the CLI JSON.
- **AC-6** Given a package with a value of a real project and no kernel named in the entry, then the value is `NOT_REPLAYABLE` with `KERNEL_UNNAMED`; with `--kernel` and the reference kernel the value is found the same, the first line says that the project did not name this kernel, and the exit code is 8.
- **AC-7** (adversary) Given AC-6 with a changed number and every digest made anew, then the value is named as another one, and the exit code is still 8, because the kernel is not the project's.
- **AC-8** Given a package whose entries name the packaged kernel, then a value that is the same gives `IDENTICAL`, and a changed one `DIVERGENT` with exit code 4. Given entries that name another kernel, then `KERNEL_UNAVAILABLE`.
- **AC-9** Given `fid-verify <package> --replay` for a package with values, then its replay section is `NOT_REPLAYABLE` and names the command that judges them.
- **AC-H1** Hypothesis: `fid verify replay` achieves a package outcome equal to `expect.json` on 100 % of packages in the frozen replay conformance corpus `fixtures/replay/corpus/<kernel-version>/` (TRUST.REPLAY.CORPUS) for the first released kernel version across the six CI host targets (Windows, Linux, macOS × x86-64, arm64), with the per-result report (excluding timing fields) byte-identical between targets, measured by running the command with `--json` on each target and comparing canonical digests; falsified if any outcome mismatches or any report digest differs.
- **AC-H2** Hypothesis: a third party who installs only the released `fid-verify` binary on a clean host with no network achieves the same package outcomes as CI on 100 % of the frozen replay conformance corpus `fixtures/replay/corpus/<kernel-version>/` (TRUST.REPLAY.CORPUS) for the first released kernel version, measured by a scripted clean-room run (fresh VM, no project checkout, network disabled) diffing its JSON reports against CI's; falsified if any outcome differs or the run needs a network or project file.

## Design

- **Registry command(s):** `verify.replay@1`, R1; result `ReplayReport { package_outcome, results: Vec<ResultOutcome>, kernel: { digest, origin }, rep1_sha256 }`. Activity Log only when run inside `fid`.
- **Algorithm:** SELECT → KART → SANDBOX per call in plan order (outputs cached in memory by digest for the run only, never persisted; REQ-CORE.RPL-014 forbids the memo cache) → COMPARE → aggregate.
- **Errors:** passthrough `pkg.*`, `rep1.malformed`.
- **Determinism:** D0 (budget exhaustion is reported, never silently changes outcomes).
- **Performance budget:** dominated by kernel calls; overhead under 5 % [unverified until measured].
- **Crate:** `fid-vreplay` (module `run`), command registered by `fid-verify`.

## Test fixtures

- `fixtures/replay/run/*`, with a hand-written test kernel and hand-written labels; `fixtures/man/asm/golden-v1.txt` for the real kernel.

## Build prompt

> In crate `fid-vreplay`, add module `run` and register `verify.replay@1` (R1; CLI `fid verify replay`; MCP `verify_replay`). Params: package handle, optional REP-1 table handle (default: bundled), memory limit, time budget. Pipeline: `select::plan` → `ArtifactSource::get` → `sandbox` call per plan entry (in-run memory only, no persistent cache) → `compare` → aggregate. Sandbox errors make dependent results `NOT_REPLAYABLE` with `SANDBOX_<error>`; budget exhaustion marks the rest `NOT_REPLAYABLE` with `BUDGET` and returns a partial report. Result includes per-result outcome, reason, first differing field, kernel digest and origin, and REP-1 table digest. Tests: the five acceptance criteria. Constraints: CONSTITUTION §4 replay outcomes, §8, D0, no network (artifact source must be offline unless explicitly opted in).

## Open questions

- **Built 2026-12-22, not marked `built_in`:** REQ-001..004 and AC-1..AC-5 have passing tests. AC-H1 and AC-H2 are open: they need the corpus of a released kernel and six systems. Only Linux x86-64 was tried.
- **AC-1 was changed.** The golden package names a kernel digest that no module has, so nobody can replay it; it gives `NOT_REPLAYABLE` with `KERNEL_UNAVAILABLE`, which is tested.
- **The real kernel (hypothesis, measured once by hand):** the interpreter of the verifier gives the bytes of the native build for 100 % of the calls of `fixtures/man/asm/golden-v1.txt`. Result on 2026-12-22: 27 of 27, Linux x86-64, 33 s with a release build. One other byte falsifies it. The test `tests/real_kernel.rs` needs the sealed module and is ignored; a CI job that builds the module could run it.
- **What a result is (open for CORE and GDT).** No node says how the output of a kernel relates to a ResultRecord. The replay reads one form, `verify-result@1` (module `run`), and gives `NOT_REPLAYABLE` with `OUTPUT_NOT_A_RESULT` for every other. The fits give features, not results, so a result from a real fit is not replayable yet, although its steps can be compared with the journal (`calls_same`). Whoever writes the exporter must let a kernel algorithm give this form, or say how a measurand follows from a feature.
- **The outputs in the journal: wrong for real projects.** A call with one output whose digest differs makes the result `DIVERGENT` (`OUTPUT_CHANGED`). This takes the output digest of the entry as that of the kernel's output bytes. In a project it is the digest of an entity (REQ-CORE.JRN.ENTRY-012). It holds for the fixtures only; D-127 proposes what to do instead.
- **Every algorithm counts as D0.** TRUST.REPLAY.COMPARE wants the class from a source outside the package, and the verifier has no catalogue. So `EQUIVALENT` cannot occur yet, and a D3 algorithm would be judged too strictly, never too loosely.
- **Limits (after a review).** A package of 81 kB made the first version take 10.8 GB, because many records named one call with a long output, and copies were kept for all. Now an output of more than 16 KiB is no result, the results are compared one after the other as soon as their call is done, outputs for later calls are kept up to 256 MiB, and the time also covers the reading of inputs. The same package takes 54 MB. A second review found two more: the version in the kernel manifest was repeated for every record (29 kB took 11.4 GB, now 16 MB), and the arguments of all journal entries were kept as value trees (304 kB took more than 10 GB, now 422 MB). What is left: `results/records.json` of 64 MB is read as one tree of up to 8 million values. A package of 37 kB with 2.7 million small objects in one record took 3.65 GB. A journal line of more than 1048576 values and names makes the package `pkg.malformed`. A client of the MCP server can only lower the limits.
- **An earlier step outweighs a later failure.** If a step gave another output than the journal has, a result behind it is `DIVERGENT`, also when a later call then fails or the time is over (REQ-002 and REQ-004 were amended). The detail names both.
- **Seeds.** An entry always has a seed. A kernel refuses the seed of an algorithm that draws nothing; only the seed `0` is then left out and the call repeated.
- **Whose kernel.** A package may bring its kernel, and its manifest names the digest. A forger can so deliver a kernel that gives whatever the records say. The report therefore names the origin, with the limitation `kernel_from_package` or `kernel_from_cache`. Only a kernel beside the verifier (`bundled`) is vouched for by whoever gave out the verifier. No kernel is bundled yet.
- **What the sandbox prevents.** The same on every system: the module runs in an interpreter in safe Rust and can only call five functions (read the call, write the answer, end, and two that say the environment is empty), none of which gives a file, a network, a clock, randomness or a variable of the environment. The operating system adds no second wall (no seccomp, no AppContainer, no separate process), so a fault in the interpreter would not be caught by one. Fuel, memory and time are limited. `verify_replay` runs at most 120 s if the caller names no budget, and the server answers nothing else meanwhile.
- **Not compared:** characteristic, measurand, standards, `input_digests` and kernel version of a record. So a record can borrow the call of another one. The points, and recorded outputs of steps that are no kernel calls (`substituted` of SELECT), are taken as they are. The limitation `other_fields_not_compared` says so.

- Depends on `TRUST.REPLAY.KART.LOOKUP` (D-020 option C) only through the `ArtifactSource` trait; the opt-in network fetch (`TRUST.REPLAY.KART.FETCH`) is a separate `fid` command and is never linked here.
- Boundary with CORE.RPL: this is the standalone verifier replayer working from a package only; `CORE.RPL.EXEC` (including `CORE.RPL.EXEC.VERIFY`) is the in-app replay engine over a project store. They share outcome definitions (`CORE.RPL.CLASS`) as artifacts, not code.

## Children

_Leaf: none._
