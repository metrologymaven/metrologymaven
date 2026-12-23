---
id: CORE.RPL.EXEC.REPORT
title: Replay Report schema and replay commands
level: 4
parent: CORE.RPL.EXEC
kind: feature
status: leaf
phase: P0
size: M
owners: []
claimed_by:
satisfies: [REQ-CORE.RPL.EXEC-006]
covers: []
depends_on: [CORE.RPL.EXEC.LOOP, CORE.RPL.EXEC.SUBST, CORE.RPL.EXEC.VERIFY, CORE.RPL.CLASS, CORE.RPL.BISECT]
uses_artifacts: [UNC.RDL.REP]
side_effect: [R1, R1]
determinism: D0
cli: [fid journal replay-exact, fid journal replay-verify]
mcp: [journal_replay_exact, journal_replay_verify]
journal: [journal.replay_exact@1, journal.replay_verify@1]
updated: 2026-12-22
---

# CORE.RPL.EXEC.REPORT: Replay Report schema and replay commands

## Purpose

The user-facing end of exact and verifier replay: the two R1 commands `journal.replay_exact@1` and `journal.replay_verify@1`, and the Replay Report they return. The report gives one outcome per entry and per characteristic, the aggregate outcome, migrations applied, missing items, the first divergence with its attribution, the kernel artifacts used and their sources (D-020), and the REP-1 table version used. TRUST signs and packages it; RPT renders it.

## Scope

**In:** `replay-report.schema.json` v1, report assembly from LOOP, SUBST, VERIFY, CLASS and BISECT outputs, the two commands with their parameters, results and errors.
**Out:** signing (`TRUST`); rendering (`RPT`); the tolerance table (`UNC.RDL.REP`, read as an artifact); writing the report to a file (a W1 export under an approved root, `fs_effect: write_root`, owned by the surface's export command, not here).

## Requirements

- **REQ-CORE.RPL.EXEC.REPORT-001** The Replay Report shall validate against `replay-report.schema.json` v1 and hold mode, span, source branch and head, registry manifest digest, recorded and used kernel manifest digests with artifact sources, REP table version, aggregate outcome, per-entry outcomes and per-characteristic outcomes.
- **REQ-CORE.RPL.EXEC.REPORT-002** The report shall list, per entry, the migrator IDs applied or `hidden_major` where applicable, and every missing item with its kind and identifier.
- **REQ-CORE.RPL.EXEC.REPORT-003** When the aggregate outcome is `DIVERGENT`, the report shall hold the first divergent entry and its primary and secondary causes from `CORE.RPL.BISECT`.
- **REQ-CORE.RPL.EXEC.REPORT-004** `journal.replay_exact@1` shall be class R1 and replay a span under the recorded kernel in the calling process with the memo cache allowed.
- **REQ-CORE.RPL.EXEC.REPORT-005** `journal.replay_verify@1` shall be class R1, run through the verifier worker, and accept an optional kernel manifest digest to use instead of the recorded one.
- **REQ-CORE.RPL.EXEC.REPORT-006** Neither command shall append to the Record Journal; each shall be logged to the Activity Log only under the D-031 rules (recording session active or Command Program step).
- **REQ-CORE.RPL.EXEC.REPORT-007** Two runs of either command on the same inputs and kernel shall return byte-identical reports apart from the `run_started` and `run_finished` fields.
- **REQ-CORE.RPL.EXEC.REPORT-008** (D-076) Every report shall carry `signature` (`not_checked`, `valid`, `invalid` or `none`) and `trusted_head` (`not_checked`, `same` or `other`) for the journal it replayed, and every surface that shows the outcome shall show both with it.
- **REQ-CORE.RPL.EXEC.REPORT-009** The aggregate shall be `IDENTICAL` only if everything on the list "What is proven" of the Design holds, and `NOT_REPLAYABLE` if anything on it does not hold or was not looked at and no entry is `DIVERGENT`. An entry that was not carried out shall be named with the reason. Entries on other branches shall be listed. The report shall count the entries by outcome.
- **REQ-CORE.RPL.EXEC.REPORT-014** If a payload or a blob that an entry of the span names is missing from the project, is not listed for the entry, or has other bytes than its digest says, or a row of the journal names another stream than the record or does not fit its header, then the report shall name the entry with the reason, and the aggregate shall not be `IDENTICAL`.
- **REQ-CORE.RPL.EXEC.REPORT-015** Before anything is replayed, the command shall check the whole journal of the project from its first to its last entry, whatever branch or span was named, as `journal.verify_chain@1` does, and that every entry has its payload and lists the blobs that its payload names and no others. The report shall name the first failure of this check with its code and its entry.
- **REQ-CORE.RPL.EXEC.REPORT-016** If an entry or a blob is damaged, then no entry from the damaged one on shall be `DIVERGENT`: it shall be `NOT_REPLAYABLE`, and the reason shall name the damage. A payload that does not give the commitments of its header is damage.
- **REQ-CORE.RPL.EXEC.REPORT-017** If the replay cannot write its own copy of the project, or a command fails that writes a file, or a command ends with an internal error, then the entry shall be `NOT_REPLAYABLE` and not `DIVERGENT`.
- **REQ-CORE.RPL.EXEC.REPORT-018** The report shall say in words what its outcome does not show: that what a command read from outside is copied from the recording and not computed again; that only the span was replayed, if the caller named an end of it; which tables of the project were not looked at; that entries cut from the end are only seen by a checkpoint after them, unless the last entry of the journal was replayed and has the trusted hash, with the number of entries after the last checkpoint; and that without a signature a journal rewritten as a whole can be `IDENTICAL`.
- **REQ-CORE.RPL.EXEC.REPORT-019** An entry of `project.create_project@1` or `project.save_project_as@1` shall not be carried out again. Its parameters, event, output and record, the project and the namespace it names and, for a copy, the source project and the head it was copied at shall be compared with what the project holds, and the whole entry with what the command writes from them. Parameters that the command refuses, a whole path in them, and a kind of principal that may not run the command shall make the entry `NOT_REPLAYABLE`. If all agree, then the report shall list it as checked, and it shall not keep the aggregate from being `IDENTICAL`; else the report shall name the difference.
- **REQ-CORE.RPL.EXEC.REPORT-020** The report shall list the projects that the journal comes from with the first entry of each. If the project is a copy, then the report shall say in words from which entry on the journal is its own. If the check of the journal stopped at damage, then it shall say that the list may lack this project.
- **REQ-CORE.RPL.EXEC.REPORT-021** The report shall list the digests of the profiles that the sessions of the span name: for each entry of the span, on whatever branch it is, the last session header at or before it in the journal, also if that header lies before the span or on another branch; where the program knows the profile under which it runs, the report shall give that one too and say in words if a recorded one is another. A difference shall change no outcome, because no command reads the profile.
- **REQ-CORE.RPL.EXEC.REPORT-022** If the check of the journal ends at an entry that a newer version of the program wrote, then the report shall say that in words, shall give the state of the journal as `not_checked`, and shall call neither the journal nor that entry damaged.
- **REQ-CORE.RPL.EXEC.REPORT-023** The report shall list the versions of the program that the sessions of the span name and the version that replays, and shall say in words if they differ. Where the result of a command names the version of the program, the replay shall put in the recorded one, so that another version alone makes no entry `DIVERGENT`.
- **REQ-CORE.RPL.EXEC.REPORT-024** If an entry of another version of the program has no replay record and its command, one of the domains `construct`, `fit`, `geo` and `project`, reads nothing but new IDs, then the replay shall take these IDs from the event of the entry, calculate everything else again and compare the whole entry; the report shall give the number of these IDs for the entry and say in words how many such entries there are. If the command asks for anything else, or the events differ and more than one ID was taken or the entry was copied from another project, then the entry shall be `NOT_REPLAYABLE`. An entry that names the commands of this very program and has no replay record shall be `NOT_REPLAYABLE`.
- **REQ-CORE.RPL.EXEC.REPORT-025** If another version of the program recorded an entry, then a call that this program refuses shall make it `NOT_REPLAYABLE`, and the reason of a difference shall say that it may be one between the versions.
- **REQ-CORE.RPL.EXEC.REPORT-010** When `trusted_head` is given, the report shall say whether the last replayed entry has that hash.
- **REQ-CORE.RPL.EXEC.REPORT-011** Both commands shall work on a project in a root for imports, whose folder can only be read, shall write nothing below it, and shall need no approved root but the one that leads to it.
- **REQ-CORE.RPL.EXEC.REPORT-012** A replayed command shall reach no file, folder or network address that its entry names; it shall get the recorded bytes and an empty folder instead.
- **REQ-CORE.RPL.EXEC.REPORT-013** (D-107) No replay shall confirm a person or give anything that can be committed. It shall run a change with the kind of principal that its entry names, and the report shall list these kinds and say of a person that this was not checked and that the outcome confirms the calculation and not an approval.
- **REQ-CORE.RPL.EXEC.REPORT-028** If the events of an entry come out differently, then the reason shall name the members that are different or only in the replay, with both values of a number, count those that only the entry has without repeating their names, name every digest that differs and whose content is not in the entry, and say that all numbers are the same only if nothing that differs can hold a number or be the digest of one.
- **REQ-CORE.RPL.EXEC.REPORT-029** When a change of the program adds, removes or renames a member of a result, the change shall raise a version of the form of that result which its event names; the version of an algorithm says how numbers are calculated, is part of their digest, and shall not be raised for a change of the form alone.

## Acceptance criteria

- **AC-1** Given fixture project `fixtures/core/rpl/exec/report/session_50`, when `fid journal replay-exact --branch main --json` runs, then the report validates against the schema, the aggregate is `IDENTICAL` and there are 50 entry outcomes.
- **AC-2** Given `fixtures/core/rpl/exec/report/divergent` (a fixture handler changed so entry 17 flips a decision), when `fid journal replay-verify --json` runs, then the aggregate is `DIVERGENT`, the first divergence is entry 17 and the primary cause is `kernel` with note `no_input_difference`.
- **AC-3** (error path) Given a project missing one observation blob, when replayed, then the aggregate is `NOT_REPLAYABLE` and the missing item lists that digest.
- **AC-4** Given AC-1, when the Record Journal is inspected, then its entry count and head hash are unchanged; with a recording session active, the Activity Log holds one `journal.replay_exact@1` record.
- **AC-5** Given AC-1 run twice, then the reports are byte-identical except the two timing fields.
- **AC-6** (agent) Given an MCP agent session, when it calls `journal_replay_verify`, then the call succeeds (R1 is exposed) and nothing is written to any branch.
- **AC-7** Given the projects of `AUTO.SURF.COMPOSE` AC-18, when `journal.replay_exact@1` runs on each, then every entry without a gap is `IDENTICAL`, except those of W3 and the exports of a person; every other entry is `NOT_REPLAYABLE` with a reason, and so is the aggregate of a project with one.
- **AC-8** Given a project in a root for imports, when either command runs through `fid`, then every file of the project is as before, and the exit code is 0 if all is identical, 9 for a difference or another trusted head, and 10 if something was not checked (`AUTO.CLI.OUT` REQ-005).
- **AC-9** (error path) Given a journal in which one recorded value differs by one unit in the last place, with fitting digests and commitments, then exactly that entry is `DIVERGENT`.
- **AC-10** (error path) Given a project made by the program with two sessions, an import of blobs, an undo and a checkpoint, when each column of each row of its tables is changed and each row and each blob is removed, one at a time, then no replay is `IDENTICAL` unless the column is on the list "Columns that do not count" of the Design, and none is `DIVERGENT`.
- **AC-11** (error path) Given a journal whose last entries were deleted while a checkpoint after them stayed, or one from which an entry between two others is gone, or one with another payload for the header of a session, or a changed payload with a row that names it, when either command runs, also with `--branch main`, then the aggregate is `NOT_REPLAYABLE` and the report names the entry and the damage.
- **AC-12** (error path) Given a folder for temporary files that becomes full, when a command that needs more space is replayed, then its entry is `NOT_REPLAYABLE` and the reason says that the copy could not be written.
- **AC-13** Given a project that the program created, into which a file was imported and fitted, and which was saved under another name, when it and its copy are opened again and replayed, then both are `IDENTICAL`, the entries that made them are listed as checked, and the report of the copy names both projects and its own first entry; given the same with another label, another source project or another head of the source in the store, then none is `IDENTICAL` and the report names the entry.
- **AC-14** Given a project with sessions without a profile and one under the profile `lean`, when it is replayed by a program that knows no profile, one under `lean` and one under another, then each report lists `lean` once and is IDENTICAL, only the last two name the profile in use, and only the last one has the note. A replay of only the last entry of the session under `lean` lists `lean`, and one of only the entries before it lists nothing.
- **AC-15** (error path) Given a project whose last entry a newer version of the program wrote, when it is replayed exactly and verified, then no entry is IDENTICAL, the state of the journal is `not_checked`, the reason names the newer version, and the word `damage` is nowhere in the report.
- **AC-16** Given projects in which people, scripts and agents worked in turn, each in a session of its own, with confirmations that no work followed, promotions, undos and redos in any order, when each branch of each project is replayed, then there is a report, in which every entry except promotions is `IDENTICAL`; after every step `main` holds what a model of undo, redo and promotion says.
- **AC-17** (REQ-023) Given a project in which another version of the program exported a report and a STEP file that name it, when it is replayed, then every entry is `IDENTICAL`, and the report lists both versions and says that they differ.
- **AC-18** (REQ-024) Given an entry of another version without a replay record, then it is `IDENTICAL` with the number of IDs from its event, and `DIVERGENT` if a value in the event, the parent or another member of the header was changed; given the same entry with the digest of this program's commands, then it is `NOT_REPLAYABLE`.
- **AC-19** (REQ-025) Given an entry of another version whose parameters this program refuses, then it is `NOT_REPLAYABLE`; given one with another event, then it is `DIVERGENT` and the reason names the versions; given both with the digest of this program's commands, then both are `DIVERGENT` without that.
- **AC-22** (REQ-028) Given the project of the older program, then its fit is `DIVERGENT` and the reason names `value.optimum` as only in the replay and says that all numbers are the same; given another number, one written as text or by its bits, another unit, a digest of a result that the entry does not hold, or a renamed member with a number, then the reason does not say so; given names and texts that only the entry has, then the reason does not repeat them.

## Design

**What is proven.** `IDENTICAL` is said only if all of these hold. What is not on the list, or could not be looked at, is no reason to say it.

1. The chain of the whole journal is sound up to its last entry: sequence numbers, links, hashes, columns, commitments of the payload of every entry of every kind, rows of blobs, every blob, every checkpoint and the table of heads (`CORE.JRN.CHAIN.VERIFY`).
2. Every entry has its payload, and the blobs that it lists are those that its payload names. No row of another table names an entry or a checkpoint that is not there, and every column that a replay reads has the type that the program writes.
3. Every entry of the span on the branch was visited, as many as the check of the journal counted, and each is one that was carried out again, one that was checked (REQ-019) or one without a change.
4. Every command, undo and redo among them ran to its end and gave the recorded entry with its hash.
5. No entry is on another branch, unless the caller named the branch. They are those of the span, and beyond an end that the caller did not name those of the whole journal.
6. Nothing was cancelled and no bound was reached.
7. At least one change was carried out again. A project that was only created or copied gives `NOT_REPLAYABLE` with this reason, and its entries are listed as checked.

**Columns that do not count.** A change of one of these may leave the outcome `IDENTICAL`, because no replay reads them: the row number of a checkpoint; a checkpoint that is gone; the reason and the time in its body; the table `heads` as far as it names an older entry of the same branch or none; and the tables `idempotency`, `settings_current`, `snapshots`, `anchors` and `schema_meta`, as long as no row of them names an entry that is gone. The report cannot tell that entries were cut off after the last checkpoint together with every row that names them; it says so.

- **Registry command(s):**
  - `journal.replay_exact@1`: R1, projection `exposed`, D0 orchestration, `fs_effect: none`, `web: unavailable` (needs project storage; note "desktop and server only"); params `{ branch: string (x-ref branch), from_seq?: integer, to_seq?: integer, trusted_head?: string }`; result `ReplayReport`.
  - `journal.replay_verify@1`: R1, projection `exposed`, `web: unavailable` (same note); params as above plus `kernel?: string` (kernel manifest digest); result `ReplayReport`. Runs as a cancellable job.
- **Data structures:** `ReplayReport { schema: "replay-report@1", mode, span, head, registry_digest, kernels: [{ role, digest, origin }], rep_table, aggregate, entries: [{ seq, command, outcome, annotations, migrators, missing }], characteristics: [{ id, outcome, annotations }], first_divergence?, os_network_denial?, run_started, run_finished }`.
- **Algorithm:** pre-flight (SUBST) → run (LOOP in-process, or VERIFY worker) → classify each step and characteristic (CLASS, with REP-1 via the trait) → aggregate → BISECT on `DIVERGENT` → assemble, sort entries by sequence and characteristics by ID.
- **Errors:** `branch_not_found`, `span_invalid`, `kernel_unavailable` (reported as `NOT_REPLAYABLE`, not a command failure), `cancelled`.
- **Determinism:** D0 for the report given the same inputs (timing fields excluded).
- **Performance budget:** report assembly < 50 ms for 10,000 entries [unverified until measured].
- **Crate:** `fid-replay` (module `report`).

## Test fixtures

Synthetic projects under `fixtures/core/rpl/exec/report/` from the seeded fixture generator; a stand-in REP table fixture (synthetic, not normative). CC-BY-4.0.

## Build prompt

> In crate `fid-replay`, add module `report` and register two commands with the registry macros: `journal.replay_exact@1` (R1, exposed, params branch/from_seq/to_seq, in-process run, memo cache allowed) and `journal.replay_verify@1` (R1, exposed, extra optional `kernel` digest, runs through the `verify` worker as a cancellable job). Both return `ReplayReport` validating against `schemas/replay-report.schema.json` v1: mode, span, head, registry digest, kernels with origin (D-020), REP table version, aggregate outcome, per-entry outcomes with migrators and missing items, per-characteristic outcomes, first divergence with BISECT causes. Neither appends to the Record Journal; Activity Log only per D-031. Output deterministic except `run_started`/`run_finished`. CLI `fid journal replay-exact | replay-verify` and MCP `journal_replay_exact | journal_replay_verify` are generated from the registry. Tests AC-1..AC-6. Constraints: CONSTITUTION §3 (R1 not in the Record Journal), §4 (outcomes; any decision change is DIVERGENT), C3, §8.

## Open questions

- **Old projects, open:** those of 468a48c95 and 54f4681a3 were not replayed with this version. Those of f450c4d70 and c2fbdc2a5 were, with the state of 6a976fb10: the only differences were the version of the scan reports and two entries that a test had forged.
- **If the header of an entry differs as well as its events,** the reason names the members of the header only and begins with "events and outputs are the same", which is not true then.
- **REQ-029** has no check yet that a change of a result raises the version of its form.
- **Numbers:** REQ-024, REQ-025, AC-18 and AC-19 have the numbers of other requirements on `claude/mm-core`; those here move when the two are merged.
- **Promotion onto a moved `main`** (D-126) is not built: the engine is in `fid-replay/src/rebase.rs`, the interface of `fid_journal::promote` is not.
- **Partial build (2026-12-22; not marked `built_in`).** Both commands work on a project: `fid journal replay-exact | replay-verify [--branch B] [--from-seq N] [--to-seq N] [--trusted-head H]`. The definitions are in `fid-journal` (`replay`), the handlers in `fid-journal-cmd`, and the replay itself in `fid-compose` (`compose/replay.rs`, `compose/worker.rs`), because only the composition root has the handlers of every command.
- **How an entry is replayed.** Its command goes the whole way through the bus to the commit, with the recorded observations, salts and seed, on a scratch project that holds the recorded entries before it. The journal at the end keeps the new entry and appends nothing. If events, outputs and decisions are the same, the entry is built once more with the time, manifests and replay record of the recording, and its hash has to be the recorded one. So nothing in an entry can differ unnoticed. An undo or redo is planned again in the same way.
- **Not built:** the published JSON Schema file (the registry has the schema of the result); per-characteristic outcomes; causes from `CORE.RPL.BISECT` (the report has only the sequence of the first divergence); migrators; the REP table version; the fixture projects of AC-1 to AC-3; the check of a signature.
- **What is `NOT_REPLAYABLE`.** An entry of an older program, which has no replay record, except those that REQ-024 calculates again; one whose record has a gap, such as the four catalog commands that commit; a command that this program has not audited, whatever its entry says of itself; a change that an agent wrote on a branch of others with the permission of a person; an entry on the branch of a program run, which has a bus of its own; an export to a path of the computer that recorded it. The report names each with the reason.
- **Damage and difference.** `CORE.RPL.EXEC.LOOP` passes a payload that does not fit its commitments on as a divergent input. The report does not: it calls that damage, because `DIVERGENT` has to mean that sound inputs gave another result.
- **Cost of the check of the journal.** It reads every entry and every blob of the project once, also for a short span, up to a million entries and a million blobs; beyond that nothing is `IDENTICAL`. It can be cancelled between entries and inside a blob. It holds the connection of the open project all the while, as `journal.verify_chain@1` does, so other calls on the same open project wait. A debug build needed 32 s for a journal of 601 entries with 57 MB; a release build was not measured [unverified].
- **People (D-107).** A change runs with the kind of principal that its entry names, on `fid_bus::recorded_run`, which can commit nothing. Entries of W3 and the exports of a person are not run. An entry that its kind could not have made by the registry and the matrix of rights is `DIVERGENT` if it names the same ones. Any other rule that refuses a command makes the entry `NOT_REPLAYABLE`.
- **Bounds.** One replay takes at most 10,000 sequence numbers and holds at most 64 entries and 16 MiB of payloads at a time, or one larger entry (a payload has at most 8 MiB). The state of the project is held as in an open project, with up to 64 earlier states that share what did not change, and the source files of one command, 8 MiB each. A project of 1 GB therefore takes up to 1 GB of disk space for the scratch project and about the memory that opening it takes, not 1 GB more [unverified: no project of that size was tried]. Undo and redo take their place in one tree that grows with the replay. States further back than the last 64 are folded again, for at most a million commands in all; then the entries that need more are `NOT_REPLAYABLE`. The table of branches is read from the start of the journal again after an entry on another branch, a command `journal.*` or a release on `main`. That may read a million entries in all, not counting the first time. With changes throughout the journal, about 1,400 of them in a journal of as many entries are enough to reach it. A reason that begins with `resource:` means such a bound. **It is a limit of the replay and no damage in the project**, and the reason says so. A process that is killed from outside leaves its scratch folder `fid-replay-<process>-*` in the folder for temporary files, with what it had copied of the project; a stopped worker leaves nothing. The scratch project takes as much disk space as the entries and blobs up to the end of the span. The cancellation is looked at between entries and while blobs are copied, but nobody can set it yet for a direct call (`CORE.BUS`, D-093).
- **Export roots.** A project in a root for exports is opened as one that others may write to, and SQLite then puts an empty `-wal` and a `-shm` file beside the database.
- **Kernel.** No kernel manifest is released, so `kernel.attested` is false for every build of today. `IDENTICAL` then means: this program gives the same bits as the recording, not: under a named kernel.
- **A journal beside a project (asked by `OUTR.CONTENT.REPRO.RUN`).** The commands take a project folder and no journal file. No format of an exported journal holds what a replay needs: the payloads, the kept source files and the entries before the span are blobs and rows of the project. To check that a folder holds the journal that a page names, the page gives the hash of its last entry, and `--trusted-head` compares it. That needs no second input and no second code path. The overall outcome is `aggregate` in the `result` of the envelope; the `outcome` of the envelope is about the call.
- Whether `TRUST.REPLAY` adopts this schema for its own package-level report, or maps it, is for TRUST to say; the schema is published so it can.

- **Why the entries of a new project are not carried out again.** `project.create_project@1` and `project.save_project_as@1` append their own entry (`CORE.PRJ.CONT.LIFE`), a copy even in another project, and they draw the IDs that they write. What they write follows from these IDs and their parameters, and that is what is compared, with the same reading of the identity that opening the project uses (`fid_project::lifecycle`). It cannot tell whether the source of a copy still exists or still holds these entries.

## Children

_Leaf: none._
