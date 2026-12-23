---
id: CORE.JRN.ENTRY
title: Entry model, salted commitments and session entries
level: 3
parent: CORE.JRN
kind: task
status: leaf
phase: P0
size: M
owners: []
claimed_by:
built_in: [fid-journal]
built_pr: 54
satisfies: [REQ-CORE.JRN-002, REQ-CORE.JRN-005, REQ-CORE.JRN-014]
covers: []
depends_on: [CORE.JRN.CANON]
side_effect: R0
determinism: D0
cli: []
mcp: []
journal: []
updated: 2026-12-22
---

# CORE.JRN.ENTRY: Entry model, salted commitments and session entries

## Purpose

Defines what one journal entry contains and how it is hashed: the header fields, the separation of header and detachable payload, salted commitments for every detachable field, the human-assertion slot, and the two non-command entry kinds: the session header that pins the registry and kernel manifests in force, and the `principal_upgrade` entry that records a person confirming a CLI or script session (D-012). The published entry JSON schema is the contract the free verifier also implements.

## Scope

**In:** header fields; entry kinds `command`, `session_header`, `principal_upgrade`, `head_move`; header/payload separation; salted commitments (128-bit salt, SHA-256 over salt then canonical bytes); the human-assertion pre-image rule; consumed R1 result digests among input digests (D-031); the recorded source stage of every event and the `agent_coedited` flag (schema version 2); the committed replay record (schema version 3, D-076); the profile of a session (schema version 4); where a promoted command comes from (schema version 5, D-126); the state of the kernel (schema version 6, D-128); `entry.schema.json` (schema versions 1 to 6).
**Out:** canonical bytes and digests (`CORE.JRN.CANON`); appending and chaining (`CORE.JRN.CHAIN.APPEND`); producing human assertions and signatures (`TRUST`); Access Ledger extensions (`CORE.JRN.STREAM.LEDGER`); deciding when an upgrade happens (`CORE.BUS.PRIN`).

## Requirements

- **REQ-CORE.JRN.ENTRY-001** Every entry header shall contain schema version, entry kind, stream, sequence, previous hash, branch, logical parent, time, principal kind, principal commitment, `on_behalf_of` commitment when present, AI-assistance level, kernel manifest digest and registry manifest digest; a `command` entry shall also contain command ID and major, side-effect and determinism class, seed, input digests, output digests and algorithm IDs.
- **REQ-CORE.JRN.ENTRY-002** The entry hash shall be the SHA-256 of the RFC 8785 form of the header with the `hash` field omitted, formatted by `CORE.JRN.CANON`.
- **REQ-CORE.JRN.ENTRY-003** The header shall hold each detachable field (arguments, event bodies, reason, principal identity) only as a commitment equal to SHA-256 over a fresh 128-bit salt followed by the field's canonical bytes, with the salt kept in the payload.
- **REQ-CORE.JRN.ENTRY-004** The AI-assistance level shall be mandatory and take exactly one of `none`, `suggested`, `authored` or `executed`.
- **REQ-CORE.JRN.ENTRY-005** The entry time shall hold the UTC instant, the monotonic timestamp in nanoseconds as a decimal string, and the clock-sync state as recorded by the host.
- **REQ-CORE.JRN.ENTRY-006** When a session starts, the journal shall write a `session_header` entry recording the registry manifest digest, the kernel manifest digest and the application version in force.
- **REQ-CORE.JRN.ENTRY-007** A `principal_upgrade` entry shall hold the session ID, the confirmation method (`gui_prompt` or `os_presence`), the commitment to the confirming identity and the confirmation time.
- **REQ-CORE.JRN.ENTRY-008** When a W-class command consumed R1 results, its input digests shall include each consumed result digest tagged `r1_result`.
- **REQ-CORE.JRN.ENTRY-012** Each output digest of a `command` entry that belongs to an entity shall carry that entity's stable ID, and a deleted entity shall be recorded with the reserved tombstone digest `sha256:` followed by 64 zeros.
- **REQ-CORE.JRN.ENTRY-009** A human assertion shall be computed over the entry hash obtained with the `human_assertion` field empty.
- **REQ-CORE.JRN.ENTRY-010** When an entry's payload is removed, the entry's header hash and every header commitment shall still verify.
- **REQ-CORE.JRN.ENTRY-011** The entry model shall be published as `entry.schema.json`, and if a header does not validate against it, then building the entry shall fail with a typed `schema` error.
- **REQ-CORE.JRN.ENTRY-013** (maintainer decision, 2026-11-21) A `command` entry header of schema version 2 shall record, in `command.event_sources`, the pipeline stage that added each committed event (`handler`, `bus_route`, `bus_release` or `bus_approval`), one per event in event order, and readers shall take an event's source only from this record, never from the event body.
- **REQ-CORE.JRN.ENTRY-014** (maintainer decision, 2026-11-21) An entry header of schema version 2 shall record `agent_coedited` (a boolean): `true` for an agent commit the bus routed to a non-agent branch under a human opt-in (`CORE.BUS.ROUTE` REQ-002).
- **REQ-CORE.JRN.ENTRY-015** (maintainer decision, 2026-11-21) A header shall be written as schema version 2 exactly when it records `agent_coedited: true` or an event source other than `handler`, and as schema version 1, without either field, otherwise; readers shall accept both versions, read an absent field as `handler` and `false`, and refuse with `schema` a version 2 header that records only those defaults.
- **REQ-CORE.JRN.ENTRY-016** (D-076) When a `command` entry records a replay record, its header shall be schema version 3 and shall hold `command.replay_commit`, the salted commitment to that record, together with `agent_coedited`; it shall hold `command.event_sources` exactly when an event has a source other than `handler`.
- **REQ-CORE.JRN.ENTRY-017** (D-076) If a header of schema version 1 or 2 holds `replay_commit`, or a header of schema version 3 lacks it or is not a `command` header, then validation shall fail with `schema`.
- **REQ-CORE.JRN.ENTRY-018** (D-076) If a replay record is not in the form of D-076 or exceeds its bounds, then building the entry shall fail with `schema`.
- **REQ-CORE.JRN.ENTRY-019** Of a parameter that is a path of this computer, an entry shall hold the file name only, as `file:<name>`, in its arguments and in its events (D-110).
- **REQ-CORE.JRN.ENTRY-020** (TRUST.PROFILE.GATE.STAMP) Where the program knows the profile that governs a project when a session starts, the `session_header` entry shall record the digest of that profile as `session.profile_digest`, and its header shall be schema version 4.
- **REQ-CORE.JRN.ENTRY-021** If a header of another schema version than 4 holds `profile_digest`, or a header of schema version 4 lacks it, is not a `session_header`, or has `agent_coedited: true`, then validation shall fail with `schema`.
- **REQ-CORE.JRN.ENTRY-022** If an entry has a whole-number schema version above those that the program knows and its `hash` is that of its canonical header, then reading it shall fail with `newer_version` and say in words that a newer version of the program wrote it, whatever else the entry holds; if its `hash` is another, reading it shall fail with `hash_mismatch`, as for damage of any other member.
- **REQ-CORE.JRN.ENTRY-023** (D-126) When a `command` entry is a promoted copy, its header shall be schema version 5 and shall hold `promoted_from`, the head of the source branch that was promoted, and `promoted_entry`, the entry of that branch that it is a copy of, together with all that version 3 requires.
- **REQ-CORE.JRN.ENTRY-024** (D-126) If a header of another schema version than 5 holds `promoted_from` or `promoted_entry`, or a header of schema version 5 lacks one of them, holds the zero digest in one, lacks `replay_commit` or is not a `command` header, then validation shall fail with `schema`.
- **REQ-CORE.JRN.ENTRY-025** (D-128) When an entry names a kernel that has not been released, its header shall be schema version 6 and shall hold `manifests.kernel_state: "development"`; whatever else it says shall be there in the members that versions 2 to 5 brought, each present exactly when it says something, on every kind of entry.
- **REQ-CORE.JRN.ENTRY-026** (D-128) If a header of another schema version than 6 holds `kernel_state`, or a header of schema version 6 lacks it, holds another value in it, names the reserved digest of no kernel, lacks `agent_coedited`, or holds a member that says nothing or one without which another has no meaning, then validation shall fail with `schema`.
- **REQ-CORE.JRN.ENTRY-027** (D-128) A kernel in development shall count as attested for no reader: neither the kernel of an entry nor its equality with another shall be given for it.

## Acceptance criteria

- **AC-1** Given fixture `fixtures/core/jrn/entry/vectors.json` (at least 30 header and payload pairs of every entry kind with expected entry hashes and commitments, computed by an independent reference script), when hashed, then every hash and commitment matches.
- **AC-2** Given an entry from AC-1, when its payload is deleted, then the header hash still verifies and `verify_commitment(header, field, salt, value)` fails only because salt and value are gone.
- **AC-3** (error path) Given a header missing `ai_assistance` or with value `maybe`, then building fails with `schema`.
- **AC-4** Given an entry with `human_assertion` set, when the assertion pre-image is computed, then it equals the hash of the same header with `human_assertion` empty.
- **AC-5** Given a session start with known manifest digests, then the first entry is a `session_header` with those digests and the app version.
- **AC-6** Given a W2 draft with `consumed_r1: ["sha256:ab..."]`, then the header's input digests contain that digest tagged `r1_result`.
- **AC-7** (replay) Given a recorded entry, when rebuilt from its draft and recorded salts, then the hash is identical.
- **AC-8** (compatibility) Given the version 1 vectors of AC-1 and the 103 version 1 entries of `fixtures/core/jrn/chain/append/chain.json`, then each still verifies byte for byte, reads back as version 1 and records every event as `handler`, not co-edited.
- **AC-9** Given the version 2 vectors (`fixtures/core/jrn/entry/vectors.json` from `36_v2_command` on) and the `v2_entries` of `chain.json` appended after the version 1 entries, then every header equals the reference byte for byte, `EntryHeader::from_value` reads it back to the same header, and `event_sources` and `agent_coedited` are as drafted; a draft whose sources are all `handler` and not co-edited is written as version 1.
- **AC-10** (error path) Given a version 1 header with `agent_coedited` or `event_sources`, a version 2 header without them, with an unknown source, or with only default values, then validation fails with `schema`; a source list that is not one per event fails to build with `schema`; a recorded source rewritten without rehashing fails with `hash_mismatch`.
- **AC-11** (forged source) Given an entry whose header records an agent `BranchCreated` as the handler's (a handler claiming to be the route stage), when its events are folded with `EntryOrigin::of_event`, then `Branches::apply` refuses it (`internal/invariant_violated`); recorded as `bus_route` it folds; `BranchProtected{release}` folds only when recorded as `bus_release`.
- **AC-12** (D-076) Given the version 3 vectors of `fixtures/core/jrn/entry/replay_record.json` (written by the independent reference script), when each draft is built with its recorded salts, then the header equals the reference byte for byte, reads back to the same header, and the payload's record verifies against `replay_commit`; the same draft without a record is written as version 1 or 2, byte for byte as before.
- **AC-13** (error path, D-076) Given `replay_commit` in a version 1 or 2 header, a version 3 header without it, with `event_sources` that are all `handler`, or on a `session_header`, or a record with an unknown key, an unsorted gap, a malformed observation, a value that is NaN or infinite, or too many observations, then `schema`.
- **AC-14** Given the version 4 vectors of `fixtures/core/jrn/entry/profile_digest.json` (written by the independent reference script `make_profile.py`), when each draft is built with its recorded salts, then the header equals the reference byte for byte and reads back to the same header; the same draft without the digest is written as version 1, byte for byte as before, and reads as `None`, which means "not recorded". (error path) Each of its twelve malformed headers fails with `schema`.
- **AC-15** (error path) Given a project whose last entry, or an entry before an older one, has schema version 7 and a member that this program does not know, when it is opened for writing, for reading or by `project.open_project@1`, then the message says that a newer version of the program wrote it and names neither damage nor a schema, and no file changes. The same holds if that entry is a command with an event that this program does not know. (error path) An entry whose version was changed to 7 without a new `hash` is reported as damage.
- **AC-16** (D-126) Given the version 5 vectors of `fixtures/core/jrn/entry/promoted.json` (written by the independent reference script `make_promoted.py`), when each draft is built with its recorded salts, then the header equals the reference byte for byte and reads back to the same header; the same draft without the origin is written as version 3, byte for byte as before. (error path) Each of its malformed headers fails with `schema`.
- **AC-17** (D-128) Given the version 6 vectors of `fixtures/core/jrn/entry/development.json` (written by the independent reference script `make_development.py`: every kind of entry, a command with and without a replay record, with a bus event, co-edited and as a promoted copy, a session with and without a profile), when each draft is built with its recorded salts, then the header equals the reference byte for byte and reads back to the same header; the same draft without the state is written in its older version, byte for byte as before. (error path) Each of its malformed headers fails with `schema`. (REQ-027) Two entries of the same kernel in development are not of the same attested kernel, and a replay of one is not attested.

## Design

- **Registry command(s):** none; library types.
- **Data structures:** `EntryHeader { schema_version (1 or 2, derived), kind, stream, seq: U64, prev, branch, logical_parent, time: { utc, mono_ns: U64, sync }, principal: { kind, commit, on_behalf_of_commit? }, ai_assistance, command?: { id, major, class, determinism, seed, inputs: [TaggedDigest], outputs: [{ entity?: EntityId, digest }], algorithms: [AlgorithmId] }, manifests: { registry, kernel }, reason_commit?, human_assertion?, agent_coedited (v2), hash }` with `command.event_sources: [EventSource]` (v2) (signatures are detached and not part of the hashed header; they belong to `TRUST`); `EntryPayload { salts, args, events, reason, identity }`; `EntryDraft` (what the bus supplies, without seq, prev and hash); `Commitment::new(value, rng) -> (commit, salt)`.
- **Algorithm:** build the header from the draft, compute commitments with a CSPRNG salt, validate against the schema, hash with `fid-canon`. Replay passes recorded salts instead of drawing new ones.
- **Errors:** `schema`, `non_finite_number` (from canon).
- **Determinism:** D0 given salts; salt generation is class N and the salts are recorded in the payload.
- **Performance budget:** build and hash a 4 KiB header in < 50 µs [unverified until measured].
- **Crate:** `fid-journal` (module `entry`).
- **Schema version 2 (maintainer decision, REQ-013..REQ-015).** Encoding: `agent_coedited` is a top-level boolean; `command.event_sources` is a parallel array of wire strings, one per element of the committed `events` array, in the same order. Both are hashed with the header (RFC 8785, like every other field); the payload and its commitments are unchanged, so detaching the payload leaves the sources verifiable. Because the header holds no event count, the count is checked when the payload is opened: `EntryHeader::event_sources(n)` returns the sources of `n` events or `schema`. Versioning: a header is version 2 only when it records something version 1 cannot (a non-`handler` source or `agent_coedited: true`); otherwise it is written as version 1 byte for byte, so the 1:1 content-to-bytes rule of CONSTITUTION §6 holds and no old entry is rewritten or re-hashed. Readers (`validate_header_value`, `verify_header_value`, `EntryHeader::from_value`, `CORE.JRN.CHAIN.VERIFY`) accept versions 1 and 2. `EventSource` lives in module `entry` and is re-exported as `fid_journal::branch::EventSource`. Fold: `EntryOrigin::of_event(header, i)` / `EntryOrigin::of_entry(header, n)` build each event's origin from a header read with `EntryHeader::from_value` (which checks the hash), so `Branches::apply` and release protection see the recorded source. Drafts: `CommandDraft.event_sources` (empty = every event from the handler, else one per event) and `EntryDraft.agent_coedited`.
- **Schema version 3 (D-076, REQ-016 to REQ-018).** `CommandDraft.replay: Option<ReplayRecord>` (module `entry::replay`); `None` writes version 1 or 2 as before. The record is payload field `replay` (`Field::Replay`), committed as `command.replay_commit`. `ReplayRecord { context, observations, gaps, decisions, values }` has one JSON form, checked when it is built and when it is read.
- **Schema version 6 (D-128, REQ-025 to REQ-027).** `Manifests.kernel_state: Option<KernelState>`; `None` writes versions 1 to 5 as before. `agent_coedited` always stands. `event_sources` stands exactly if an event has another source than `handler`; `replay_commit` with a replay record; `promoted_from` and `promoted_entry` both or neither, on a command with a replay record; `session.profile_digest` on a session whose profile is known. `KernelAttestation::Development(digest)` is not attested and gives no digest; whoever shows the kernel reads it from there and says that it is not released.
- **Reserved no-kernel digest.** The SHA-256 of the empty string (`sha256:e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855`) is reserved as the value of `manifests.kernel` meaning "no kernel manifest attested". It is `fid_journal::NO_KERNEL_MANIFEST` (re-exported as `fid_compose::NO_KERNEL_MANIFEST`), a valid header value, so such entries build, hash and verify as usual. Readers take the kernel only through `Manifests::kernel_attestation()` (`KernelAttestation::Unattested` for the reserved digest, `Attested(d)` for any other) or `Manifests::attested_kernel()` (`None` when unattested), never from the raw digest. Verify (`CORE.JRN.CHAIN.VERIFY`) counts the verified entries that attest no kernel (`Checked::without_kernel`). Replay: `same_attested_kernel(recorded, replayed)` is true only when both attest a kernel and the digests are equal, so two unattested entries never count as the same kernel; replay pre-flight (`CORE.RPL.EXEC.SUBST`) lists the reserved digest as a missing kernel and never asks a kernel source for it.
- **Unchained streams:** the schema's `prev` is required on every entry, but only chained streams link it. Stream `activity` (the P0 Activity Log, `CORE.JRN.STREAM.ALOG`) is unchained: every `activity` entry carries `prev` = `sha256:` followed by 64 zeros and its `seq` only counts lines. Chaining of the Activity Log is P1b (`CORE.JRN.STREAM.COMPACT`).

## Test fixtures

`fixtures/core/jrn/entry/vectors.json`, produced by an independent reference script committed beside it (`make_vectors.py`, which writes the version 1 vectors unchanged and appends the version 2 cases); `fixtures/core/jrn/entry/no_kernel.json` (reserved no-kernel digest: a verified chain mixing unattested and attested kernels, relabelled kernels, same-kernel pairs), from `make_no_kernel.py` there; `fixtures/core/jrn/chain/append/chain.json` (`v2_entries`, from `make_fixtures.py` there); CC-BY-4.0.

## Build prompt

> In crate `fid-journal`, add module `entry` with `EntryHeader`, `EntryPayload`, `EntryDraft` and entry kinds `command`, `session_header`, `principal_upgrade`, `head_move`. Header fields: schema version 1, kind, stream, sequence (decimal string), previous hash, branch, logical parent, time (UTC, monotonic ns as decimal string, clock-sync state), principal kind plus salted identity commitment and optional `on_behalf_of` commitment, mandatory AI-assistance level (`none|suggested|authored|executed`), registry and kernel manifest digests; for `command` entries also command ID and major, class, determinism, seed, tagged input digests (including `r1_result` digests from `consumed_r1`), output digests tagged with the entity ID they belong to (tombstone `sha256:` + 64 zeros for a deletion) and algorithm IDs. Detachable fields (arguments, event bodies, reason, identity) appear in the header only as SHA-256 over a 128-bit CSPRNG salt then the canonical bytes; salts live in the payload; replay supplies recorded salts. Entry hash = SHA-256 of the RFC 8785 header without `hash`, via `fid-canon`. Publish `entry.schema.json` and validate every header (`schema` error). Tests: AC-1..AC-7 with `fixtures/core/jrn/entry/vectors.json`. Constraints: CONSTITUTION §6 (RFC 8785 + SHA-256), §3 Reads (D-031), §8 (no panic, no unsafe, deny unwrap/expect).

## Open questions

- **Whole source files travel with a project (D-076).** Every import keeps a copy of its file in the project, and every copy, package or shared folder of the project contains it, also what the import did not use. No command says so before it copies or packages a project. `CORE.PRJ.CONT.LIFE` (copy) and `TRUST.PKG` have to tell the user, with the names and sizes of the files, before anything leaves the computer.
- **Resolved with `CORE.RPL.EXEC`'s expectations:** salts are class N and replay substitutes the recorded salts.
- `TRUST.CHAIN` consumes `entry.schema.json`; it should declare `uses_artifacts: [CORE.JRN.ENTRY]` when next changed.
- `journal.verify_chain@1` does not report the `without_kernel` count (it is in the library `Checked` only), because `CORE.JRN.CHAIN.VERIFY` pins the result's `checked` shape; adding it there is that node's call.
- **Follow-up: a `job_lifecycle` entry kind.** The Activity Log writes job lifecycle changes as `command` entries with the reserved command ID `job.lifecycle` (R0, determinism N, principal kind `system`), because the schema has no kind for them (`CORE.JRN.STREAM.ALOG`, PR #307). A dedicated kind `job_lifecycle` with a readable body (job ID, command, from, to, error) would remove the reserved ID and show the transition in the header; it needs a schema change here. Until then `fid-registry-build` tests that no registry command takes the ID `job.lifecycle`.

## Change log

- 2026-11-21 (maintainer decision): schema version 2 adds `command.event_sources` and `agent_coedited` to the hashed header (REQ-013, REQ-014, REQ-015; AC-8 to AC-11), unblocking release protection (`CORE.JRN.BR.NAME` REQ-006) and the `agent_coedited` flag of `CORE.BUS.ROUTE` REQ-002. Version 1 entries are unchanged and still verify; `entry.schema.json` accepts both versions. Source `bus_approval` records the `RequestApproved` event the bus adds to an approval (`CORE.BUS.PIPE.STAGE` "Deferred"). `CORE.JRN.CHAIN.VERIFY`'s `hash/unknown_version` now means a version other than 1 or 2. No REQ ID was renumbered.
- 2026-11-25 (maintainer decision, recording what `fid-compose` does): the SHA-256 of the empty string is reserved as the `manifests.kernel` value meaning "no kernel manifest attested" (`fid_compose::NO_KERNEL_MANIFEST`); replay and verify must treat it as "no kernel attested", never as a real attestation. No REQ ID was renumbered.
- 2026-11-26: verify/replay handling of the reserved no-kernel digest implemented (`fid-journal` `KernelAttestation`, `same_attested_kernel`, `Checked::without_kernel`; `fid-replay` pre-flight); the reservation moved from Open questions to Design. No REQ ID was renumbered.

- 2026-12-22 (D-076): schema version 3 adds `command.replay_commit` (REQ-016 to REQ-018, AC-12, AC-13). Versions 1 and 2 are unchanged. AC-10's "schema version 3" case becomes version 4: 3 is now a version. No REQ ID was renumbered.
- 2026-12-22: schema version 4 adds `session.profile_digest` (REQ-020, REQ-021, AC-14), asked by `TRUST.PROFILE.GATE.STAMP`. Versions 1 to 3 are unchanged, and a header without the digest is version 1 as before. An unknown higher version is no longer a `schema` error but `newer_version` (REQ-022, AC-15). A program built before this one still says `schema` or `unknown_version`; it cannot be changed any more.
- 2026-12-22 (D-126): schema version 5 adds `promoted_from` and `promoted_entry` (REQ-023, REQ-024, AC-16). Several folds read `promoted_from` before, but no entry could hold it. It is the source head, as `CORE.JRN.BR` REQ-004 has it. Versions 1 to 4 are unchanged. The unknown version in the fixtures of AC-15 becomes 6.
- 2026-12-23 (D-128): schema version 6 adds `manifests.kernel_state` (REQ-025 to REQ-027, AC-17). It is not one more form beside the others: with it every optional member stands exactly when it says something, so a later member needs no new combination. Versions 1 to 5 are unchanged. The unknown version in the fixtures of AC-15 becomes 7. Nothing writes the version yet; the bus does as soon as the composition names a kernel in development (D-128, 4).

## Children

_Leaf: none._
