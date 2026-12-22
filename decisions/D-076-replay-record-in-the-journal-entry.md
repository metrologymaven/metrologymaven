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
2. **Header schema version 3.** A `command` header that carries `replay_commit` is version 3 and also holds `agent_coedited` and `command.event_sources`, whatever their values. Only `command` entries can be version 3. A version 1 or 2 header with `replay_commit`, or a version 3 header without it, is a `schema` error.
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
   - `context` holds inputs that are the same for every handler of the project. `namespace` is needed because a project without an identity entry takes it from its folder.
   - `gaps` names, sorted and without duplicates, inputs that the command read and the journal does not hold. An entry with a gap is not replayable.
   - `decisions` are conformance decisions in order. `values` are scalar output values, at most one per entity of the header's outputs, as IEEE 754 bit patterns.
5. **Bounds.** At most 4,096 observations, 1 MiB of inline observation bytes, 64 gaps, 65,536 decisions and 65,536 values. A command over the bound on observations still commits: its observations are dropped and the gap `observations.limit` is recorded. A replay then reports it as not replayable.
   More decisions or values than that are left out and the gap `results.limit` is recorded.
6. **Salts are observations too.** A command can put the salted commitment of its entry's principal in an event (imports do, as provenance). A replay therefore gives the handler the salts of the recorded payload, besides the observations.
7. **Old journals.** No entry is rewritten. Versions 1 and 2 keep their bytes and still verify. Replaying them from a store gives `NOT_REPLAYABLE`, with the missing item `record <entry hash>`, never `IDENTICAL`.

## Alternatives rejected

- **Store the observations in an unhashed `entry_blobs` row.** Nothing would commit to them, so a changed ID could not be told from a recorded one.
- **Put them in the event bodies.** Some inspection commands do. Events are the state, every fold would have to skip the extra field, and commands without events could not record anything.
- **Record the digest only.** A digest of 74 random bits cannot be inverted, so nothing could be substituted.
- **Write version 3 only when something was observed.** This would save about 200 bytes per entry, but an entry of an older program that did observe something would look the same as a new one that did not.

## Consequences

- **Copies of input files.** A file is hashed before the command and copied into the store after the command has accepted it, so a refused file leaves no copy. If the commit itself fails afterwards, the copy stays as an unreferenced blob.
- **Payload bound.** The record counts toward the 8 MiB bound of a payload. A command whose arguments, events and result came within the size of its record of that bound is now refused, where it was committed before.
- **Hash chain.** The commitment is hashed with the header, so the record is covered by the chain and by every checkpoint. Verification checks it like any other commitment.
- **Privacy.** The record can hold file digests, clock readings and IDs. It is detached with the rest of the payload, after which the header still verifies and the entry is not replayable. A file observation keeps a copy of the source file in the project; removing that blob makes the entry not replayable and breaks nothing else in the payload.
- **Size.** A header grows by about 140 bytes (the commitment, `agent_coedited`, `event_sources`), and a payload by about 230 bytes plus 100 to 170 bytes for each ID drawn. `crates/fid-journal/tests/append.rs` measures the header and the ID.
- **Older programs** refuse a version 3 header (`schema`, `hash/unknown_version`). They cannot open a project that a newer program has written to, which is what the version number is for.
- **Which bus writes records.** Only a bus whose composition sets a replay context (`Bus::set_replay_context`). `fid-compose` does, because it runs every handler inside a call that records its readings. Any other bus writes version 1 and 2 entries, so it claims nothing.
- **What is still a gap in `fid-compose`:** inputs the host supplies when it opens the project (`host.geometry`, `host.scan`, `host.viewports`, `host.inspection`), other projects read by every catalog command except a query (`host.projects`), the answer of `egress.send@1` (`egress.response`) and an input file over 8 MiB (`external_file.size`). The `fid` program supplies none of the first four. An entry that a replay itself commits has the gap `replayed`, because its readings are in the first entry only.
- **What the record does not cover:** every entry still attests no kernel manifest, so the pre-flight scan of `CORE.RPL.EXEC.SUBST` lists the kernel for each step. The commands of `CORE.PRJ.CONT.LIFE` append their entries themselves and write no record yet.
- The one-encoding rule holds: version 3 exactly when a replay record is present, version 2 and 1 as before.
