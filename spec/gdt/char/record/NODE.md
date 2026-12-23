---
id: GDT.CHAR.RECORD
title: ResultRecord assembly and decision binding
level: 3
parent: GDT.CHAR
kind: feature
status: leaf
phase: P1a
size: M
owners: []
claimed_by:
satisfies: [REQ-GDT.CHAR-006, REQ-GDT.CHAR-007, REQ-GDT.CHAR-008]
covers: []
depends_on: [GDT.CHAR.SPEC, UNC.DEC, UNC.UEC]
side_effect: R0
determinism: D0
cli: [fid gdt get-result]
mcp: [gdt_get_result]
journal: [gdt.get_result@1]
updated: 2026-12-15
---

# GDT.CHAR.RECORD: ResultRecord assembly and decision binding

## Purpose

Every GDT evaluation ends in exactly one ResultRecord, and so does every value that is read directly from an instrument. This leaf owns the builder that every evaluating child calls, so the CONSTITUTION §5 minimum fields, the GDT-specific fields (DMT row ID, operator-chain digest, DMT digest) and the rule "GDT never decides conformance" are enforced once. It also offers the read command `gdt.get_result@1`.

## Scope

**In:** `ResultRecordBuilder` with typed required fields; binding of the UNC decision and uncertainty statement; `NOT_DECIDABLE` with a reason code when no decision is available; evaluation-basis pass-through without upgrade; one-record-per-characteristic-per-run check, or one for each stage of the run; `gdt.get_result@1` (R0).
**Out:** computing values (owned by the evaluating children); decision rules and uncertainty values (owned by `UNC.DEC` and `UNC.UEC`); QIF Results export (owned by `IO.QIF`); kernel envelope digests (owned by `KRN.MAN`).

## Requirements

- **REQ-GDT.CHAR.RECORD-001** The builder shall refuse to finish a ResultRecord that lacks any CONSTITUTION §5 minimum field or any of DMT row ID, operator-chain digest and DMT digest, returning `incomplete_result{field}`; REQ-008 is the only exception.
- **REQ-GDT.CHAR.RECORD-002** The builder shall accept a decision only as a value returned by a UNC decision rule (a typed `UncDecision` carrying the rule ID); it shall expose no API that sets an outcome directly.
- **REQ-GDT.CHAR.RECORD-003** If no decision rule is bound to the characteristic, or UNC returns no decision, then the builder shall set outcome `NOT_DECIDABLE` with reason code `no_rule_bound` or `unc_no_decision`.
- **REQ-GDT.CHAR.RECORD-004** If UEC is UEC-0, then the record shall carry UEC-0 and no uncertainty value; the builder shall reject an uncertainty value paired with UEC-0.
- **REQ-GDT.CHAR.RECORD-005** The builder shall store `evaluation_basis` exactly as declared by the caller and shall reject a later attempt to change it within the same build.
- **REQ-GDT.CHAR.RECORD-006** If a second ResultRecord is committed for the same characteristic in the same run, then the system shall reject it with `duplicate_result`, unless both name a stage and the stages differ, or the second one supersedes the first ([D-105](../../../../decisions/D-105-one-gdt-state-for-each-branch.md)).
- **REQ-GDT.CHAR.RECORD-007** `gdt.get_result@1` shall return the stored ResultRecord for (run, characteristic), and for the stage if one is given, in canonical JSON, or `not_found`.
- **REQ-GDT.CHAR.RECORD-008** If the evaluation basis is `DIRECT_READING` and none of DMT row ID, operator-chain digest and DMT digest is given, then the builder shall finish a record in which the three are null and whose only interpretation rule is the defaults profile.
- **REQ-GDT.CHAR.RECORD-009** When a direct reading is voided, the store shall keep its record apart, no longer return it as the result, and accept another record for the same (run, characteristic) and stage; a record with any other basis shall be refused with `not_voidable`, and a record that is not the one in place with `not_current`.
- **REQ-GDT.CHAR.RECORD-010** Where a result belongs to one stage of a run, the builder shall finish a record that names the stage, with the schema `fid.gdt-result/4`.
- **REQ-GDT.CHAR.RECORD-011** Where a rule is bound and the evaluating command doubts the data it read, the builder shall set outcome `NOT_DECIDABLE` with reason code `shape_changed`, `doubtful_registration`, `points_outside_tolerance`, `points_not_checked`, `too_few_points_left`, `exclusion_not_accepted`, `side_not_measured`, `points_swapped` or `decision_not_released` and the name of the rule, and shall accept no other reason from a command.
- **REQ-GDT.CHAR.RECORD-012** Where measured points at the evaluated place were left out by name, the record shall state how many of how many and whether a person or an agent did it; where none were, its canonical JSON shall not have that member.

## Acceptance criteria

- **AC-1** Given fixture `fixtures/gdt/record/flatness_inputs.json` (value, unit, chain digests, a bound UNC rule stub returning `CONFORMS`), when the builder finishes, then the record has all §5 fields, the three DMT identifiers and `decision.rule` equal to the stub's rule ID.
- **AC-2** (error path) Given the same inputs minus `operator_chain_digest`, then the build fails with `incomplete_result{field: operator_chain_digest}`.
- **AC-3** Given no bound rule, then outcome is `NOT_DECIDABLE` with reason `no_rule_bound`.
- **AC-4** (error path) Given UEC-0 plus an uncertainty value, then the build fails with `uec0_with_value`.
- **AC-5** (error path) Given a record already committed for (run R, char C), when a second is committed, then it fails with `duplicate_result`.
- **AC-6** Given AC-1 committed, when `fid gdt get-result --run R --char C --json` runs, then the output is byte-identical to the stored canonical JSON.
- **AC-7** (compile-time) A test crate that tries to construct a decision outcome without `UncDecision` does not compile (trybuild test).
- **AC-8** Given the inputs of AC-1 with the basis `DIRECT_READING` and without DMT row, chain digest and DMT digest, then the record equals `expected/direct_reading.json` with the schema `fid.gdt-result/3`; given only one or two of the three, then the build fails with `incomplete_result`.
- **AC-9** Given a committed direct reading, when it is voided, then `gdt.get_result@1` returns `not_found`, the voided record can still be listed, and a second reading is committed; given the same call again after that, then it fails with `not_current`; given a record with the basis `POINTS`, then voiding fails with `not_voidable`.
- **AC-10** Given the inputs of AC-1 and of AC-8 with the stage `stage-1`, then the records equal `expected/stage_conforms.json` and `expected/stage_reading.json`; given records of two stages, then both are committed and `gdt.get_result@1` returns each under its stage and `not_found` without one; given a third record for one of the stages or for the whole run, then it fails with `duplicate_result`.
- **AC-11** Given the inputs of AC-1 with a doubt instead of the decision, then the record says `NOT_DECIDABLE`, the reason and the rule, and has no decision basis; given a doubt and a decision, or `unc_no_decision` as the doubt, then the build fails.
- **AC-12** Given the inputs of AC-1 with 3 of 200 points left out, then the record says so in one sentence and its digest differs; without points left out it has the bytes of AC-1.

## Design

- **Registry command(s):** `gdt.get_result@1`, R0; params `run: RunId`, `char: CharId`, optional `stage: StageId`; result `ResultRecord`.
- **Data structures:** typestate `ResultRecordBuilder<Missing...>` so required fields are checked at compile time where possible and at `finish()` otherwise; `UncDecision` is constructible only by `UNC.DEC`'s crate (sealed type); `NotDecidableReason { NoRuleBound, UncNoDecision, ShapeChanged, DoubtfulRegistration, PointsOutsideTolerance }`, each with one plain sentence. A doubt can only take a decision away, never make one.
- **Algorithm:** collect fields, validate, canonicalise (RFC 8785), return; commit is done by the evaluating command, which checks uniqueness per (run, characteristic, stage).
- **One state (pinned, [D-105](../../../../decisions/D-105-one-gdt-state-for-each-branch.md)).** Everybody commits to and reads the same records of a branch, whoever makes the call. In a project a check of the same inputs adds no record and says who had the existing one made. A check after a change of its inputs adds a record that supersedes the old one, which stays in the journal. `ResultStore` itself refuses a second record; the project journal decides which one counts.
- **Decisions ([D-122](../../../../decisions/D-122-recorded-decisions-on-results.md)).** The record of a check has no decision. `check.decide_result@1` (R1) works one out and stores nothing. `check.record_decision@1` (W2) works out the same one and stores it for the result with that digest. `gdt.list_results@1` (R0) gives every result with the decision in force and all earlier ones.
- **Surfaces.** `gdt.get_result@1` has a registry definition (`CommandDef`, R0, D0, exposure CLI and MCP) and library entry points for `fid gdt get-result --run R --char C [--stage S] [--json]` and the MCP tool `gdt_get_result`, in the pattern of the `fid-align` reads; both return the stored canonical bytes.
- **Direct readings:** a value read from a caliper or an indicator is not the result of an operator chain, so there is no DMT row to name, and naming one would claim an evaluation that did not happen. Such a record has the schema `fid.gdt-result/3`: the fields of `/2`, with null for the three. All other records keep `/2` and their bytes. If a reading is evaluated through a row all the same, all three are required, and the record has the schema `/2`. `algorithm` is what made the value from the text that was read, `core.unit.normalise@1.0.0`, because nothing was evaluated. A reader refuses a `/3` record that names a row or has another basis (`reading_is_whole`).
- **Stages (built 2026-12-15; REQ-010).** A run can measure several parts, one for each stage (`CORE.PRJ.STAGE`), so each can have a result for the same characteristic. The record names the stage in `stage`, next to `run`; it has the schema `fid.gdt-result/4` and otherwise the fields of `/2` or, for a direct reading, of `/3`. A record without a stage is the result of the whole run and keeps its schema, its bytes and its digest. A characteristic has one or the other in a run, never both, because a reader could not tell which of them counts. The builder does not check that the stage belongs to the run: the store of results does not know the project, so the calling command checks it. The evaluating commands measure in the active stage and give it, if it belongs to the run (2026-12-23). `gdt.get_result@1` and `check.decide_result@1` take `stage` as an ID, a label or `active`; without it they read the active stage of the run, or the only result there is. `get-result` without `--stage` does not say that stages have results. A record with another schema that has a `stage` is refused (`reading_is_whole`), so that the result of a stage never passes for that of the run. An evaluating command answers `duplicate_result` before it computes if a stage has a result. `ResultStore::commit_all` commits the records of several stages or none of them.
- **Version of the command (maintainer decision, 2026-12-15).** For `CORE.REG.VER.COMPAT` the optional parameter `stage` without a default and a new value of `schema` in the result are breaking changes, as `fid.gdt-result/3` was. The major stays 1, because the build gate (`CORE.REG.VER.GATE`) compares with the manifest of the last release and there has been none. After the first release each such change needs a new major. A default for `stage` would be wrong: no value stands for "the whole run".
- **Voiding** (`ResultStore::void`): only the record that the caller holds, compared by digest, so that a repeated call does not void the next reading. The basis decides: any direct reading can be voided, also one that was evaluated through a row, because what a person read can be wrong. Results from points, features or other results are not voided. They are evaluated again when an input changed, because the same inputs give the same result. Who may void, the reason and the journal entry belong to the calling command (`RPT.BALLOON.ENTRY.RECORD`).
- **Errors:** `incomplete_result{field}`, `uec0_with_value`, `basis_changed`, `duplicate_result`, `not_voidable`, `not_current`, `not_found`.
- **Determinism:** D0.
- **Performance budget:** < 20 µs per record excluding I/O [unverified].
- **Crate:** `fid-gdt`.

## Test fixtures

Synthetic JSON inputs and a UNC decision-rule stub defined in the test module; CC0.

## Build prompt

> In crate `fid-gdt`, implement `ResultRecordBuilder` and the read command `gdt.get_result@1` (R0, CLI `fid gdt get-result`, MCP `gdt_get_result`, `--json`). The builder requires every CONSTITUTION §5 ResultRecord field (characteristic, measurand, evaluation_basis, value with unit, uncertainty with UEC-0..3, decision with rule ID and outcome, spec context with standard, edition and defaults profile, algorithm ID and version, kernel version, input digests, journal entry hash) plus `dmt_row`, `operator_chain_digest` and `dmt_digest`. Decisions enter only as the sealed `UncDecision` type from the UNC decision crate; with no rule bound or no decision returned, set `NOT_DECIDABLE` with reason `no_rule_bound` or `unc_no_decision`. Reject UEC-0 with a value, a changed evaluation basis, and a second record for the same (run, characteristic). Output is RFC 8785 canonical JSON. Tests per the acceptance criteria, including a trybuild test that direct outcome construction does not compile. Constraints: CONSTITUTION §8 (no `unwrap`/`expect`/`panic`/`unsafe`), no std `HashMap`/`HashSet`; GDT never computes a conformance outcome (REQ-GDT-007).

## Open questions

- **False CONFORMS outside the assumptions (counted 2026-12-23).** `check.decide_result@1` works out the whole surface from its points under stated assumptions: between the points a face only leans, bows and twists, and a bore has no more than the stated number of waves and only taper and barrel. The search in `crates/fid-gdt/tests/conform/search.rs` makes synthetic parts with known shape. Counted with random numbers that were not used to work out the rule (`FID_SEED=4`):
  - Within the assumptions, 120,000 parts: no false CONFORMS or NONCONFORMS, and no good part held back by the rule `points_not_smooth`.
  - Beyond them, 120,000 parts of which 32,304 are bad: 69 false CONFORMS (50 with a dent, 16 with more waves, 3 of the third degree). The rule holds back 82 more, which passed before it. A stated size that is too small, tilted cuts and errors that lean gave none.
  - In 53 of the 69, the best surface by least squares is within the stated error of every point, so the points do not show the fault. In 14 it is not, but the least error that the rule finds, less the terms of the second order that the calculation leaves out, is. In the last 2 the stated error of a point is 0 and 0.005 um, and what the points show (0.21 and 0.03 um) is hidden by those terms.
  - The price: 5,145 good parts beyond the assumptions have no verdict because of the rule, more than half of those that passed before it. They have a dent, a wave or a cubic shape too, only within the tolerance.
  - The decision names its assumptions in `holds_if`, and whoever shows the outcome shows them beside it. More points are the only help against a dent that no point lies in.
- **Built flag taken back.** `fid` keeps one result of a whole run: it has no direct readings, no voiding and no result of a stage, which AC-8 to AC-10 ask for, and AC-6 needs a result, for which a person has to adopt the rules (D-072).
- **Revise for D-035 (accepted 2026-11-17):** the ResultRecord **types** move to an L0 schema crate that every layer may use; this node keeps assembly and validation logic.
- The exact sealed-type mechanism depends on how `UNC.DEC` exposes decisions; if it exposes a plain struct, this leaf needs a constructor token from UNC instead.
- **UNC-issued constructor token.** `UNC.DEC.TYPE` exposes `Decision` with private fields and a public checked constructor, not a sealed type. Any crate, GDT included, can therefore call that constructor. Until UNC issues a constructor token that only its evaluating rules hold, a test in `fid-gdt` scans the crate's sources and fails on a call of the decision constructor or a written `CONFORMS`, `NONCONFORMS` or `INDETERMINATE` outcome. Adding the token is a change to `UNC.DEC.TYPE`.
- **Request to the gauge register (`UNC.INST.LIB.REG`, read by `RPT.BALLOON.GAUGE`):** a field for how far a single measured point can be from the surface: value as authored with its unit, date, source (certificate reference), and what it covers (stylus, length range, temperature range). `check.decide_result` gives no decision without this number (`point_error_unknown`) and cannot take it from anywhere, so a person types it for every decision. With the field, the machine that the run names supplies it, and the result says so in words: value, date and source. An overdue certificate supplies nothing. The register is not built, and its spec has no such field.
- **`fid` binary dispatch.** The `fid` binary (`fid-cli`) dispatches only `canon` today; no domain crate's command (for example `fid align get-alignment`) is wired into it, and there is no persistent result store to read from. `fid gdt get-result` exists as the library entry point; wiring it into the binary waits for that infrastructure (`AUTO.CLI` and the result store of the evaluating commands).

## Children

_Leaf: none._
