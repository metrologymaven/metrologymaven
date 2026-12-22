---
id: D-076
title: Each command entry commits to a replay record (entry schema version 3)
status: accepted
raised_by: CORE.RPL.EXEC.SUBST (open question), CORE.RPL.EXEC.LOOP (open question), TRUST.REPLAY.RUN
blocks: []
decide_by: 2026-12-22
updated: 2026-12-22
---

# D-076: Each command entry commits to a replay record

**Status: ACCEPTED 2026-12-22, autonomous under founder delegation and D-052.**

## Question

A handler draws IDs, clock readings and file contents that the journal does not keep, so a replay draws other ones. The journal also keeps no decisions and no numeric output values to compare with. Where are they recorded, and how does a reader tell an entry that observed nothing from an entry that recorded nothing?

## Decision

1. **A new detachable field `replay`.** Its value, the *replay record*, lives in the entry payload with its own 128-bit salt. The header holds `command.replay_commit`, the same salted SHA-256 commitment as for the arguments (`CORE.JRN.ENTRY` REQ-003).
2. **Header schema version 3.** A `command` header that carries `replay_commit` is version 3 and also holds `agent_coedited`, whatever its value. It holds `command.event_sources` only when an event has a source other than `handler`: at about 10 bytes for each event the list would fill the 1 MiB header of a command with 100,000 events. Only `command` entries can be version 3. A version 1 or 2 header with `replay_commit`, or a version 3 header without it, is a `schema` error.
3. **The record is written even when it is empty.** The bus writes it for every command it commits. An empty record says "nothing was observed". A version 1 or 2 entry says nothing about observations, so it is not replayable.
4. **Form of the record**, RFC 8785 JSON with exactly these keys:

   ```json
   { "schema": "fid.replay-record/1",
     "context": { "namespace": "<uuid>" },
     "observations": [ { "kind": "clock", "value": <JSON> },
                       { "kind": "external_file", "blob": "sha256:..." } ],
     "gaps": [ "host.inspection" ],
     "decisions": [ "CONFORMS" ],
     "values": [ { "entity": "<id>", "quantity": "length", "value": "0x<16 hex>" } ] }
   ```

   - `observations` holds the class-N inputs in the order in which the handler read them. Kinds are those of `CORE.RPL.EXEC.SUBST`. An inline observation's bytes are the RFC 8785 form of `value`, and its digest is the SHA-256 of those bytes. A `blob` observation names a blob of the store, which the entry also references.
   - Time and random draws keep the journal form of `CORE.PRJ.CONT.ID`: `{"kind": "now_ms", ...}` under kind `clock`, `{"kind": "random_bits", ...}` under kind `random_bits`.
   - A command that reads the journal itself, beyond the state of its branch, records the hash of the newest entry under kind `journal_tail`. A command that puts its session in an event records the number under kind `session`.
   - The numbers in `values` are finite. NaN and infinity are a `schema` error.
   - `context` holds inputs that are the same for every handler of the project. `namespace` is needed because a project without an identity entry takes it from its folder.
   - `gaps` names, sorted and without duplicates, inputs that the command read and the journal does not hold. An entry with a gap is not replayable.
   - `decisions` are conformance decisions in order. `values` are scalar output values, at most one per entity of the header's outputs, as IEEE 754 bit patterns.
5. **Bounds.** At most 4,096 observations, 1 MiB of inline observation bytes, 64 gaps, 65,536 decisions and 65,536 values. A command over the bound on observations still commits: its observations are dropped and the gap `observations.limit` is recorded. A replay then reports it as not replayable.
   More decisions or values than that are left out and the gap `results.limit` is recorded.
   The record must never be the reason why a command cannot commit. If the payload with the record is over 8 MiB, or the entry with its observed blobs has more than 4,096 blobs, the bus replaces the record by one that holds only its context and the gap `record.limit`. The bounds of the record that `CORE.JRN.ENTRY` REQ-018 refuses are a check on the writer, which the bus never reaches.
6. **Salts are observations too.** A command can put the salted commitment of its entry's principal in an event (imports do, as provenance). A replay therefore gives the handler the salts of the recorded payload, besides the observations.
7. **Old journals.** No entry is rewritten. Versions 1 and 2 keep their bytes and still verify. Replaying them from a store gives `NOT_REPLAYABLE`, with the missing item `record <entry hash>`, never `IDENTICAL`.

8. **What `IDENTICAL` means.** The outputs follow from the recorded arguments, observations and state. It does not mean that the observations are true: whoever can rewrite an unsigned journal can invent a clock reading or a file and compute everything after it. A replay is therefore always reported together with two facts about its journal: whether a signature over its head was checked, and whether the head equals one that the reader trusts. A report that has not checked them says `not_checked`, and no surface may show `IDENTICAL` without them. `CORE.RPL.EXEC.REPORT` owns the fields.
9. **Reads that nobody declared.** A record is only as good as the wrapper around the handler, and the wrapper sees the clock, the random source and the files that are read through it. So a record without a gap is written only for commands that have been audited. The composition keeps a list of them; every other command gets the gap `reads.unaudited`. A command is on the list when the test of `AUTO.SURF.COMPOSE` AC-18 has replayed it from its entry alone, or when its reads were checked there in another way that the list names. A second test searches the source of the crates that `fid` is built from for the usual calls that read files, the environment, the network, a clock or a random source, and names each file that has one with its reason. It is a help for review and no proof: it finds neither an unusual call nor a new one in a file that is already named.
10. **Erased is a state of its own.** Verification fails with `blob/missing` for a referenced blob that is absent, and that stays so. A person can erase the copy of a source file with `journal.erase_blob@1` (`CORE.JRN.ERASE`). Its entry names the blob as a tombstone in the header, under the hash chain. A verification that finds a blob absent and such an entry in the journal counts it as erased, and reports `complete: false`: the journal is intact, but not everything it names is there. An entry of erasure can be written by whoever can write the journal; it says who and when, not that it was right.
11. **What stays out of the general form.** A command that changes a rule and marks the results that depend on it must record what it marked: for each affected characteristic the number of its results and the SHA-256 over their sorted `<plan>/<result>` IDs at the parent head. That belongs in the event of that command, not in the replay record. The replay record holds what a replay needs of every command; this is a statement of one command about the state, which a replay checks by computing it again from the state at the parent head. The general form stays small, and the statement is under the chain through the commitment of the events.
12. **Who wrote an event.** The entry header has the kind of its principal and its branch, but a handler that folds project events could not see them. The state view gives them with each event, taken from the verified header, so that an agent's entry can be told from a person's when a state is rebuilt. This is no change of the format.

## Alternatives rejected

- **Trust every handler that the wrapper runs.** An empty record would then say "nothing was observed" for a handler that reads a file by itself.
- **Let a missing blob pass when the journal is otherwise sound.** A verifier could then not tell an erased file from evidence that was removed.

- **Store the observations in an unhashed `entry_blobs` row.** Nothing would commit to them, so a changed ID could not be told from a recorded one.
- **Put them in the event bodies.** Some inspection commands do. Events are the state, every fold would have to skip the extra field, and commands without events could not record anything.
- **Record the digest only.** A digest of 74 random bits cannot be inverted, so nothing could be substituted.
- **Write version 3 only when something was observed.** This would save about 200 bytes per entry, but an entry of an older program that did observe something would look the same as a new one that did not.

## Consequences

- **Copies of input files.** A file is hashed before the command and copied into the store after the command has accepted it, so a refused file leaves no copy. If the commit itself fails afterwards, or the record has the gap `record.limit`, the copy stays as an unreferenced blob, which `journal.erase_blob@1` can remove as well.
- **Hash chain.** The commitment is hashed with the header, so the record is covered by the chain and by every checkpoint. Verification checks it like any other commitment.
- **Privacy.** The record can hold file digests, clock readings and IDs. It is detached with the rest of the payload, after which the header still verifies and the entry is not replayable. **Every import keeps a copy of its source file in the folder `blobs` of the project**, also when only a few values were taken from it. Whoever gets the project gets the file. The descriptions of the import commands say so. Deleting the file by hand makes the verification of the journal fail; `journal.erase_blob@1` is the way to remove it. The entry is then not replayable.
- **Size.** A header grows by about 115 bytes (the commitment and `agent_coedited`), and a payload by about 230 bytes plus 100 to 170 bytes for each ID drawn. `crates/fid-journal/tests/append.rs` measures the header and the ID.
- **Older programs** refuse a version 3 header (`schema`, `hash/unknown_version`). They cannot open a project that a newer program has written to, which is what the version number is for.
- **Which bus writes records.** Only a bus whose composition sets a replay context (`Bus::set_replay_context`). `fid-compose` does, because it runs every handler inside a call that records its readings. Any other bus writes version 1 and 2 entries, so it claims nothing.
- **What is still a gap in `fid-compose`:** inputs the host supplies when it opens the project (`host.geometry`, `host.scan`, `host.viewports`, `host.inspection`), other projects read by every catalog command except a query (`host.projects`), the answer of `egress.send@1` (`egress.response`) and an input file over 8 MiB (`external_file.size`). The `fid` program supplies none of the first four. An entry that a replay itself commits has the gap `replayed`, because its readings are in the first entry only.
- **What the record does not cover:** every entry still attests no kernel manifest, so the pre-flight scan of `CORE.RPL.EXEC.SUBST` lists the kernel for each step. The commands of `CORE.PRJ.CONT.LIFE` append their entries themselves and write no record yet.
- The one-encoding rule holds: version 3 exactly when a replay record is present, version 2 and 1 as before.
