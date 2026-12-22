---
id: CORE.RPL.EXEC.SUBST
title: Observation substitution and missing-item detection
level: 4
parent: CORE.RPL.EXEC
kind: task
status: leaf
phase: P0
size: M
owners: []
claimed_by:
built_in: [fid-replay]
built_pr: 194
satisfies: [REQ-CORE.RPL.EXEC-001, REQ-CORE.RPL.EXEC-002]
covers: []
depends_on: [CORE.JRN.ENTRY, CORE.STO.CAS, CORE.REG.VER.LIFE]
side_effect: R1
determinism: D0
cli: []
mcp: []
journal: []
updated: 2026-12-22
---

# CORE.RPL.EXEC.SUBST: Observation substitution and missing-item detection

## Purpose

Makes a replay see exactly what the recording saw. Every class-N input (instrument data, wall clock readings, human-entered text, LLM output, external file contents, CSPRNG salts) is served from the record by digest through an `ObservationSource`, so nothing is regenerated. Before a replay starts, SUBST also checks that every blob, command major and kernel the span needs is available, and names each missing item so the step can be reported `NOT_REPLAYABLE`.

## Scope

**In:** the `ObservationSource` implementation over a recorded span, observation kinds, digest checks, the pre-flight availability scan, typed missing-item records.
**Out:** how handlers read observations (they call the bus's observation port, `CORE.BUS.PIPE`); kernel artifact lookup (`CORE.RPL.EXEC.VERIFY` supplies a `KernelSource` this leaf queries); classification (`CORE.RPL.CLASS`).

## Requirements

- **REQ-CORE.RPL.EXEC.SUBST-001** When a replayed handler requests a class-N observation, the source shall return the recorded value whose digest the entry holds, and shall never call a clock, random generator, device, LLM or file system for it.
- **REQ-CORE.RPL.EXEC.SUBST-002** When a replayed handler requests more observations, or a different kind, than the recording holds for that step, the source shall return `observation_mismatch` and the step shall be classified `DIVERGENT` with cause `input`.
- **REQ-CORE.RPL.EXEC.SUBST-003** When a recorded observation blob is read, the source shall verify its SHA-256 against the recorded digest, and if the blob is absent or fails the check, then it shall report the step `NOT_REPLAYABLE` naming the digest.
- **REQ-CORE.RPL.EXEC.SUBST-004** Commitment salts shall be served from the entry payload as class-N observations so that re-computed header commitments equal the recorded ones.
- **REQ-CORE.RPL.EXEC.SUBST-005** Before the first step, the pre-flight scan shall list every missing blob digest, every command major that is neither retained nor reachable by migrators, every detached payload, and every kernel digest the `KernelSource` cannot supply.
- **REQ-CORE.RPL.EXEC.SUBST-006** Each missing item shall be reported with its kind (`blob`, `command`, `payload`, `kernel`, `record`), its identifier and the sequence numbers of the steps that need it.
- **REQ-CORE.RPL.EXEC.SUBST-007** (D-076) If an entry holds no replay record, or its record names a gap, then the source shall report the step `NOT_REPLAYABLE` with a missing item of kind `record` identified by the entry hash followed by the names of its gaps, and the handler shall not run.

- **REQ-CORE.RPL.EXEC.SUBST-008** (D-076) A replay shall accept every record that the journal can hold, including one with 65,536 decisions.

- **REQ-CORE.RPL.EXEC.SUBST-009** (D-076) The conversion of a recorded entry for a replay shall apply REQ-007 to every entry of a command whose payload is present, whichever span source it comes from, and shall refuse an entry whose observations or decisions differ from its replay record.

## Acceptance criteria

- **AC-1** Given fixture `fixtures/core/rpl/exec/subst/clock_and_salt` (entries whose handlers read the clock and draw salts), when replayed with a clock and RNG that panic if called, then every step is `IDENTICAL` and neither is called.
- **AC-2** Given `fixtures/core/rpl/exec/subst/device_read` (an I1 simulator read recorded as an observation blob), when replayed, then the recorded blob is served and the step is `IDENTICAL`.
- **AC-3** (error path) Given the same fixture with the observation blob deleted from the store, then the pre-flight scan names `blob` with that digest and the step is `NOT_REPLAYABLE`.
- **AC-4** (error path) Given an entry whose command major is removed with no migrator, then the scan names `command` with ID and major.
- **AC-5** (error path) Given a handler changed to read two clock values where the recording has one, then the step is `DIVERGENT` with cause `input`.
- **AC-6** (error path, D-076) Given a stored entry of schema version 1 whose handler reads nothing, when it is replayed from the store, then the scan names `record` with the entry hash and the step is `NOT_REPLAYABLE`; given the same command recorded with an empty replay record, then the step is `IDENTICAL`; given a record with a gap, then `NOT_REPLAYABLE`, naming the gap.
- **AC-7** (D-076) Given a stored entry with 65,536 decisions, when it is replayed from the store, then the run does not stop at a limit.
- **AC-8** (error path, D-076) Given an entry without a replay record in a `MemSpanSource`, when it is replayed, then the step is `NOT_REPLAYABLE` and its handler does not run; given the workspace, then no crate enables the feature `test-support` of `fid-replay` outside its dev-dependencies.

## Design

- **Registry command(s):** none; library.
- **Data structures:** `ObservationKind { Clock, Salt, Device, HumanText, LlmOutput, ExternalFile, Other(String) }`; `RecordedObservations` per step as an ordered list of `(kind, digest, inline_or_blob)`; `MissingItem { kind, id, steps: Vec<u64> }`; `trait KernelSource { fn has(&self, digest) -> bool; }`.
- **Algorithm:** per step, a queue of recorded observations consumed in order; mismatch on kind or exhaustion; pre-flight walks the span once collecting needed blobs, majors, payload presence and kernel digests into ordered sets.
- **Errors:** `observation_mismatch`, `missing_item`.
- **Fail-closed rules (as built):** a step whose recorded observations or commitment salts are not all consumed at `finish()` is `observation_mismatch` (`DIVERGENT`, cause `input`), like an extra or wrong-kind request. A step opened twice is `observation_mismatch`, and a step queue dropped without `finish()` poisons the source; `ObservationSource::gate` and `gate_span` then refuse `IDENTICAL`/`EQUIVALENT` for that step and the span. An inline observation value (held in the entry payload) that is absent or fails its digest is reported as kind `payload` and named by the entry hash, as is a detached payload; blobs are named by digest. Pre-flight checks blob presence only; corruption is caught when `observe` re-hashes the value.
- **Determinism:** D0.
- **Performance budget:** pre-flight over 10,000 entries in < 500 ms [unverified until measured].
- **Crate:** `fid-replay` (module `subst`).

## Test fixtures

Synthetic journals and blobs under `fixtures/core/rpl/exec/subst/`, generated by the fixture generator with a fixed seed; CC-BY-4.0.

## Build prompt

> In crate `fid-replay`, add module `subst`: an `ObservationSource` built from a recorded span that serves each step's class-N observations (clock, salt, device, human text, LLM output, external file) in recorded order, verifying blob digests through `fid-store` CAS; never call a real clock, RNG, device, LLM or file system. Extra or differently-kinded requests return `observation_mismatch`. Add `preflight(span, &dyn KernelSource) -> Vec<MissingItem>` listing missing blobs, unreachable command majors (via `fid-registry` lifecycle and migrator records), detached payloads and unavailable kernels, each with the steps that need it. Tests AC-1..AC-5 with fixtures in `fixtures/core/rpl/exec/subst/`. Constraints: CONSTITUTION §4 (class-N substituted), §8, NaN is an error.

## Open questions

- Handlers must obtain observations only through a bus port; `CORE.BUS.PIPE` must name that port (clock, salt, device reads) so substitution covers everything (cross-node follow-up). Environment variables, network access and thread scheduling are not substituted: they are excluded by convention only (handlers must not read them), and `CORE.BUS.PIPE` should state that exclusion explicitly or route them through the port.
- **Deferred (as built in PR #194):** blob reads go through a `BlobSource` trait and `preflight` takes four arguments (`span`, `&dyn BlobSource`, `&CommandCatalog`, `&dyn KernelSource`) as a stand-in until a `fid-store` CAS adapter lands; the digest is re-checked at `observe` whatever the store returns.
- **Deferred:** the span model (`RecordedStep`) is a replay-side view; `CORE.RPL.EXEC.LOOP` must supply the `Entry` → `RecordedStep` mapping, including where observation digests live in the entry. **Resolved 2026-12-22 (D-076):** in the committed replay record of `CORE.JRN.ENTRY`.
- **Deferred:** the performance budget (pre-flight over 10,000 entries in < 500 ms) is unverified; the test measures and prints it but asserts only < 5 s to avoid flaky debug runs.
- **Deferred:** the unconsumed-is-mismatch rule and naming inline values by entry hash (see Design) are builder choices beyond the requirement text; confirm or change them in review of `CORE.RPL.EXEC.LOOP`.

- The value `context.namespace` of a replay record is recorded and not yet served to a handler by this crate. A replay that needs the namespace must take it from the record.
- An input file over 8 MiB is recorded as the gap `external_file.size`, never as a blob, so the 8 MiB limit of `StoreBlobSource` cannot make a recorded blob look missing.

## Children

_Leaf: none._
