---
id: CORE.JRN.CHAIN.VERIFY
title: Verify and list commands
level: 4
parent: CORE.JRN.CHAIN
kind: feature
status: leaf
phase: P0
size: M
owners: []
claimed_by:
built_pr: 351
satisfies: [REQ-CORE.JRN.CHAIN-006, REQ-CORE.JRN.CHAIN-007, REQ-CORE.JRN.CHAIN-008]
covers: []
depends_on: [CORE.JRN.CHAIN.APPEND, CORE.JRN.CHAIN.CKPT, CORE.JRN.ENTRY, CORE.STO.CAS, CORE.REG.DEF]
side_effect: [R0, R0, W2]
determinism: D0
cli: [fid journal accept-loss, fid journal list-entries, fid journal verify-chain]
mcp: [journal_accept_loss, journal_list_entries, journal_verify_chain]
journal: [journal.accept_loss@1, journal.list_entries@1, journal.verify_chain@1]
updated: 2026-12-15
---

# CORE.JRN.CHAIN.VERIFY: Verify and list commands

## Purpose

The two read commands over the physical journal. `journal.verify_chain@1` recomputes every entry hash, checks every previous-hash link and every referenced blob digest, and checks each checkpoint against the chain, reporting the first failure or success with counts. `journal.list_entries@1` lists entry headers with filters. Both are R0: they never touch the Record Journal and appear in the Activity Log only while recording or as a program step (D-031).

## Scope

**In:** both commands, their parameters, result schemas, filters and paging; the verification algorithm; payload-optional verification (headers verify without payloads).
**Out:** signature checks on checkpoints (`TRUST.VERIFY`); entry hashing rules (`CORE.JRN.ENTRY`); the independent verifier binary (`TRUST`).

## Requirements

- **REQ-CORE.JRN.CHAIN.VERIFY-001** When `journal.verify_chain@1` runs, the journal shall recompute each entry hash, check each previous-hash link and sequence step, and check each referenced blob's digest, in sequence order.
- **REQ-CORE.JRN.CHAIN.VERIFY-002** When verification fails, the result shall name the stream, sequence and kind (`hash`, `link`, `sequence`, `blob`, `checkpoint`) of the first failure.
- **REQ-CORE.JRN.CHAIN.VERIFY-003** When verification succeeds, the result shall report `ok` with the number of entries, blobs and checkpoints checked.
- **REQ-CORE.JRN.CHAIN.VERIFY-004** When a checkpoint is present, verification shall check that its head hash and count equal the chain at its sequence.
- **REQ-CORE.JRN.CHAIN.VERIFY-005** When `journal.list_entries@1` runs, the journal shall return entry headers filtered by stream, branch, sequence range, command ID and principal kind, in sequence order, at most 1,000 per page with a continuation token. If the state of the project cannot be read because it is damaged, or what is left of a damaged project is open, the result shall say in its member `incomplete` that entries may be missing.
- **REQ-CORE.JRN.CHAIN.VERIFY-006** `journal.verify_chain@1` and `journal.list_entries@1` shall be side-effect class R0 and shall write nothing to the Record Journal.
- **REQ-CORE.JRN.CHAIN.VERIFY-007** When payloads have been removed, verification shall still pass for headers and blobs and shall report the number of entries without payload.

- **REQ-CORE.JRN.CHAIN.VERIFY-008** (D-076) While the payload of an entry is present, verification shall fail with kind `blob` unless the blobs in the rows of role `source` of the entry are exactly those that its replay record names.
- **REQ-CORE.JRN.CHAIN.VERIFY-009** (D-077) When verification succeeds, the result shall report the sequence of the last checkpoint of the journal, if there is one, and the number of verified entries after it; a failed verification shall report neither.
- **REQ-CORE.JRN.CHAIN.VERIFY-011** If an entry is the first that does not verify and a newer version of the program wrote it (`CORE.JRN.ENTRY` REQ-022), then the failure of a verification and the refusal of a listing shall say so in words, and the refusal shall be `precondition/false`, not damage.
- **REQ-CORE.JRN.CHAIN.VERIFY-012** An entry of a higher schema version shall count as one of a newer program (REQ-011) only if it follows from the entry before it, the entry after it follows from it, its columns name its hash and neither a checkpoint nor the trusted head contradicts it; else, and if anything before it does not verify, the project shall be called damaged, with the first entry that does not verify, and nobody shall be told that a newer program would help.
- **REQ-CORE.JRN.CHAIN.VERIFY-013** (D-134) When an entry does not verify, the verification behind `journal.verify_chain@1` shall go on after it and report every entry that does not verify, the first 1,000 by name and all as a count, and the entries whose payload is not there.
- **REQ-CORE.JRN.CHAIN.VERIFY-014** (D-134) When an entry does not verify or has no payload, the result shall report as dependants the later entries that name an entity or a digest which it or another dependant has written, in their arguments, events, inputs or outputs, and, if its header is lost, every later entry of its branch and what follows from one of these.
- **REQ-CORE.JRN.CHAIN.VERIFY-015** (D-134) If the database of a project opens, then `journal.verify_chain@1` shall run on it, whatever else in the project is damaged.
- **REQ-CORE.JRN.CHAIN.VERIFY-016** (D-134) When a row of another table names an entry that the journal does not have, the verification shall report it as damage of kind `link`.
- **REQ-CORE.JRN.CHAIN.VERIFY-017** (D-134) If something in a project names an entry after its last one, then opening the project for writing shall be refused, with the last entry that is there and the command that goes on without the lost ones, and shall leave everything that names them as it is.
- **REQ-CORE.JRN.CHAIN.VERIFY-018** (D-134) When `journal.accept_loss@1` runs with the number of the last entry that is there, the journal shall append an entry with the hashes of the lost entries that are still named; with another number, for a project without such a loss, or with other damage, it shall refuse. A session that is open for this command shall refuse every other one that writes, and a confirmation, since any other entry covers the loss. From then on a verification of the whole project shall fail with `link/lost_end` at that entry, also when nothing else names the lost entries any more.
- **REQ-CORE.JRN.CHAIN.VERIFY-019** (D-134) A column of an entry, or of a row that names its blobs, whose value has another type in the database than the schema gives it shall count as changed.
- **REQ-CORE.JRN.CHAIN.VERIFY-020** (D-134) If an entry in the range of a listing is not there, then `journal.list_entries@1` shall end with an error that names it.
- **REQ-CORE.JRN.CHAIN.VERIFY-021** (D-134) If the file of a blob cannot be read for a reason that can pass, as a missing permission, too many open files or a computer that does not answer, then the verification shall fail with that reason and shall not call the blob damaged.
- **REQ-CORE.JRN.CHAIN.VERIFY-010** (D-077) Verification shall check every checkpoint of the journal, whatever their number, in memory that does not grow with it.

## Acceptance criteria

- **AC-1** Given fixture `fixtures/core/jrn/chain/verify/good` (500 entries, 20 blobs, 2 checkpoints), when `fid journal verify-chain --json` runs, then the result is `ok` with counts 500, 20 and 2, and the Record Journal is unchanged.
- **AC-2** (error path) Given fixtures `bad_hash`, `bad_link`, `bad_blob` and `bad_checkpoint` (one byte changed at a known sequence), when verified, then each reports the expected kind and sequence.
- **AC-3** Given `good` with all payloads removed, then the result is `ok` and reports 500 entries without payload.
- **AC-4** Given `good`, when `fid journal list-entries --branch main --command project.set_tags@1 --json` runs, then exactly the matching headers are returned in sequence order; with 2,500 matches, three pages are returned.
- **AC-5** Given a recording session active, when `fid journal verify-chain` runs, then one Activity Log record exists and the Record Journal is unchanged.

- **AC-6** (D-076) Given an entry whose record names two sources, when one of its `source` rows is removed together with its blob, renamed to `ref`, or joined by a row that the record does not name, then verification fails with kind `blob` at that entry; given the payload removed, then the rows are not compared.
- **AC-7** (D-077) Given a journal with 65,537 checkpoints, then verification is `ok`, counts them all and reports the last one with the entries after it; with the last of them naming another head, then it fails with kind `checkpoint`.
- **AC-8** (error path) Given a journal whose last entry has schema version 7 and the hash of its own header, when it is verified and listed, then the failure is at that entry with the reason `unknown_version` and a `note` that a newer version of the program wrote it, and the listing is refused with `precondition/false` and the same words; with the version changed and the old `hash`, then the failure is `hash_mismatch` without a note and the listing is refused with `internal/invariant_violated`.
- **AC-9** (error path) (REQ-012) Given a journal in which an entry was changed to a higher version with its own new hash, when the entry after it still names the old one, or the entry itself names another one before it, then the failure is `link/broken` at that entry; given an entry of a newer program at the end and a damaged entry before it, when the project is opened for writing, for reading or by `project.open_project@1`, then each refusal names the damaged entry and none says to update the program.
- **AC-10** (REQ-013, REQ-014) Given a journal in which the payload of entry 4 is cut short, a source blob of entry 8 is missing and one byte of the header of entry 10 is changed, when it is verified, then `failure` names entry 4, the list names 4, 8 and 10, and the dependants are the entries that name what 4 or 8 wrote and every later entry of the branch of 10; with 1,001 damaged entries, then 1,000 are named and 1,001 counted.
- **AC-11** (REQ-015) Given a project in which one payload is cut short, removed, or its header changed, or a row of `entries` is gone, when `fid journal verify-chain` runs, then it ends with a result that names the entry, and no other command changes the project.
- **AC-13** (REQ-017, REQ-018) Given a project without its last entry, or without its last three, when it is opened for writing three times, then each time is refused with the same words; when the loss is accepted with another number, then it is refused; with the right one, then new entries follow, reading needs no flag, and the verification fails and names the entry that accepted the loss; when the last entry is then removed again, then the project is refused again.
- **AC-14** (REQ-019, REQ-020, REQ-021) Given a project in which one column of an entry or of its payload row was stored as another type, when it is opened or verified, then it is damaged at that entry; given one whose entry is gone, when the entries are listed, then the list ends with an error at that entry; given a read error that can pass, then no damage is reported.
- **AC-12** (REQ-016) Given a row of `heads`, `entry_blobs`, `idempotency`, `snapshots`, `settings_current` or `checkpoints` whose entry is gone, then the verification fails with kind `link`.

## Design

- **Registry command(s):**
  - `journal.verify_chain@1` R0, D0, long-running for large journals; params `{ stream?: StreamId, from_seq?: U64 }`; result `{ ok: bool, failure?: { stream, seq, kind }, damage?: { count, first: [failure], dependants: { count, first: [seq] }, without_payload: { count, first: [seq] }, complete }, checked: { entries, blobs, checkpoints, without_payload } }`.
  - `journal.list_entries@1` R0, D0; params `{ stream?, branch?, from_seq?, to_seq?, command?, principal_kind?, page_token? }`; result `{ headers: [EntryHeader], incomplete?: string, next?: PageToken }`.
  - `journal.accept_loss@1` W2, D0, not undoable; params `{ last_entry: U64 }`; result `{ last_entry, known_lost }`; event `LostEntriesAccepted { last_entry, last_hash, entries: [Digest], known_to? }`.
- **Data structures:** `VerifyReport`; `PageToken` (opaque, encodes stream and next sequence).
- **Algorithm:** stream entries in sequence order with a bounded read buffer; recompute with `entry::hash`; compare links; hash each referenced blob through the store's verify call once per digest (sorted set); compare checkpoints.
- **Errors:** `not_found` (unknown stream or branch), `validation` (bad range or token), `cancelled`.
- **Determinism:** D0.
- **Performance budget:** verify 1 M entries in < 60 s excluding blob hashing [unverified until measured].
- **Crate:** `fid-journal` (module `verify`).

## Test fixtures

`fixtures/core/jrn/chain/verify/` (`good`, `bad_hash`, `bad_link`, `bad_blob`, `bad_checkpoint`), generated by a committed script with a fixed seed; CC-BY-4.0. `TRUST` may reuse them.

## Build prompt

> In crate `fid-journal`, add module `verify` and register `journal.verify_chain@1` (R0, D0, long-running; CLI `fid journal verify-chain`, MCP `journal_verify_chain`) and `journal.list_entries@1` (R0, D0; CLI `fid journal list-entries`, MCP `journal_list_entries`). Verify: in sequence order recompute each header hash, check `prev` and sequence step, verify each referenced blob digest once, and check checkpoints' head and count; stop at the first failure and report stream, sequence and kind (`hash|link|sequence|blob|checkpoint`); on success report counts, including entries without payload. List: filter by stream, branch, sequence range, command ID and principal kind; sequence order; pages of at most 1,000 with an opaque token. Neither command writes the Record Journal. Tests: AC-1..AC-5 with `fixtures/core/jrn/chain/verify/`. Constraints: CONSTITUTION §3 Reads (D-031), §6, §8.

## Open questions

- Build: module `verify` of `fid-journal`. The verifier core (`verify_rows`, `list_rows`) is storage-free; with feature `store` it reads the project database (`verify_store`, `list_store`, `Journal::verify_chain`, `Journal::list_entries`) on a read-only open and needs no `Journal` (whose open refuses a broken chain). `command_defs()` declares both commands (R0, D0, CLI and MCP).
- Build: the result's `failure` adds `reason` (a finer cause within the five REQ-002 kinds, e.g. `hash/non_canonical`, `hash/unknown_version`, `sequence/gap`, `sequence/header_seq`, `link/genesis`, `blob/payload_mismatch`, `checkpoint/truncated`) and `checkpoint` (row id). Non-canonical header bytes and an unknown `schema_version` are kind `hash`; a dropped, reordered or swapped entry is `sequence`. The full ordered check list is pinned in the module documentation and in `fixtures/core/jrn/chain/verify/make_fixtures.py`.
- Build: a checkpoint row that fails on its own (row id below 1, malformed body, unknown format, foreign stream, columns differing from the body) is reported before the entry walk with `seq: null`; the row id is reported as stored.
- Build (#351 re-review): `from_seq` > 1 fails closed. It needs the caller's trusted head at exactly `from_seq - 1` (anchor `trusted`). Anything else is refused with `validation/bad_range`. Stored checkpoints never anchor: they are not authenticated, so anyone who can edit the rows can insert one matching a forged hash (oracle case `from_forged_checkpoint_attack`). The anchoring row itself must pass the row checks and hash to the trusted head; otherwise the refusal is `internal/invariant_violated`, located at `from_seq - 1`. The result carries `from_seq` and the anchor (`genesis` or `trusted`).
- Follow-up: once TRUST.VERIFY verifies checkpoint signatures, a signed stored checkpoint at `from_seq - 1` can become a third anchor kind.
- Build (#351 review): after a successful walk the `heads` cache is checked. A row naming no entry is `link/head_past_chain`; a row naming an entry of another branch is `link/head_branch` (`seq: null`). Stale rows naming an older entry of their branch are allowed, as CKPT pins.
- Build: a truncated tail is visible only through a checkpoint above the end (`checkpoint/truncated`) or a caller's trusted head (`VerifyOptions::trusted`, e.g. a signed checkpoint held by TRUST). A journal truncated below every checkpoint it still holds verifies; the fixture case `truncate_tail_no_checkpoint` records this.
- Build (#351 review): "blobs verified" covers the stored reference set, not an authenticated one. An entry's `entry_blobs` rows are not committed in its header, so a removed or added reference row cannot be detected. Follow-up for CORE.JRN.ENTRY / CORE.JRN.CHAIN.APPEND: commit the sorted referenced-blob digests in the header (for example `command.blobs_commit`), so that VERIFY can check the set.
- Build (#351 review): verification holds the store's connection mutex for the whole walk, blob checks included. Appends and reads through the same open project wait until it returns; other processes read their WAL snapshot. Follow-up: bounded-window verification that releases the lock between windows and re-anchors each window on the hash verified last.
- Build: every unverified column is read with a byte cap of its longest valid length plus one, and an oversize header is never loaded.
- Build: the payload is checked when present: it must hash to its digest and reproduce every header commitment (`blob/payload_mismatch`); an absent payload file counts as `without_payload` (REQ-007), a missing payload row is a failure.
- Build: a verification failure is a successful call with `ok: false`; callers that must refuse on it (`Bus::execute`, replay, the extract adapter) use `internal/invariant_violated`. Command refusals map to catalogue v3: `not_found/unknown_stream|unknown_branch`, `validation/bad_range|bad_token|stale_token|schema|input_limit`, `cancelled/requested`, `internal/storage`. A listed row that does not verify on its own is `internal/invariant_violated`, never listed.
- Build: list pages scan at most 100,000 rows; a page can carry a token with fewer than 1,000 headers. The token binds 16 hex digits of the query digest (`stale_token` for another query). Parameters `from_seq`/`to_seq` are decimal strings, as every u64 in the journal.
- On the bus since 2026-12-15: the handlers are in `fid-journal-cmd` (module `history`), `fid-compose` hands them the project's store (`AUTO.SURF.COMPOSE` AC-15), and both commands are in the registry manifest, so `fid journal verify-chain | list-entries` work as typed. A failed verification is a result, not an error. The walk stops with `validation/input_limit` at 10,000,000 entries or 1,000,000 distinct blobs, for an agent at 1,000,000 entries or 500,000 blobs (`VerifyOptions::for_caller`). Every entry has a payload of its own, so the bound on blobs comes first. Who waits: the walk holds the connection that only reads. In a project open for writing the commands on branches and on the history wait, and commits do not; in one open for reading every call waits. Opening another session waits in both. The walk reads one snapshot, so a commit in between cannot make it fail. Nothing can cancel a call yet: the bus gives a token that can be cancelled only to jobs, `journal.verify_chain@1` is not registered as one and `fid-compose` has no scheduler. The handler passes the token on, so that will work once there is one. An entry in the list has its schema from the shapes of `CORE.JRN.ENTRY`, so an agent gets hashes, numbers and command IDs as they are, and only names that somebody chose are marked as untrusted. Not covered yet: AC-5 (one Activity Log record while recording). AC-1 and AC-4 are tested at library level with the fixtures; the read-only property (REQ-006) is tested by comparing every table before and after.
- Performance budget (1 M entries in < 60 s) not measured.

- Build (D-134, 2026-12-23): `verify_rows` still stops at the first failure and is what every caller uses that only has to refuse. `verify_whole_store` runs it and then, if something failed or a payload is missing, a second walk (`verify::damage`) that goes on. `failure` is always in the list. Checkpoints and rows without an entry come after the entries in the list; of the latter, one failure for each table.
- Dependants are found by name. An entry that used something without naming it, as the active stage or the active alignment, is not among them. The entries written before this decision have no other trace of it, since `inputs` of a header is empty for nearly every command [verified for the commands of the test project only].
- A project whose state cannot be read opens for reading on the command line and for an agent (`InProcessHost::reading_damaged`): the two commands of this node and those that need no project work, every other one is refused with the damage in words. The desktop app does not ask for this yet and shows the refusal. An agent gets such a project read-only.
- Not covered by any digest, so changed without a failure: see D-134, part 5.

## Children

_Leaf: none._
