---
id: RPT.BALLOON.ENTRY.RECORD
title: Single manual reading entry, voiding and listing
level: 4
parent: RPT.BALLOON.ENTRY
kind: feature
status: leaf
phase: P1a
size: M
owners: []
claimed_by:
built_in: [fid-report]
built_pr: 831
satisfies: [REQ-RPT.BALLOON.ENTRY-001, REQ-RPT.BALLOON.ENTRY-002, REQ-RPT.BALLOON.ENTRY-003, REQ-RPT.BALLOON.ENTRY-004, REQ-RPT.BALLOON.ENTRY-005, REQ-RPT.BALLOON.ENTRY-006, REQ-RPT.BALLOON.ENTRY-007, REQ-RPT.BALLOON.ENTRY-008]
covers: []
depends_on: [RPT.BALLOON.GAUGE, GDT.CHAR.RECORD, CORE.BUS.UNIT, CORE.BUS.PRIN, CORE.BUS.PIPE]
side_effect: [W2, W2, R0]
determinism: D0
cli: [fid report enter-reading, fid report void-reading, fid report list-reading]
mcp: [report_enter_reading, report_void_reading, report_list_reading]
journal: [report.enter_reading@1, report.void_reading@1, report.list_reading@1]
updated: 2026-12-15
---

# RPT.BALLOON.ENTRY.RECORD: Single manual reading entry, voiding and listing

## Purpose

The core of manual entry: an operator types one reading taken with a hand gauge for one characteristic in one run, and the system validates it and records it as a journaled ResultRecord with evaluation basis `DIRECT_READING`, the value and unit exactly as typed, the cited gauge, the operator and the entry time. Readings are a person's observation, so the entry and void commands are `human_only` (CONSTITUTION §3, D-031): the bus refuses agent and script principals. This leaf also voids a reading with a reason and lists readings.

## Scope

**In:**
- `report.enter_reading@1` (W2, `human_only`), `report.void_reading@1` (W2, `human_only`), `report.list_reading@1` (R0)
- Bounded parsing of the typed value through `CORE.BUS.UNIT` (decimal literal plus unit), unit compatibility with the characteristic's quantity
- Gauge checks through `RPT.BALLOON.GAUGE`: gauge required, retired gauge refused, overdue flag, decimals versus resolution warning, uncertainty class
- ResultRecord assembly through the `GDT.CHAR.RECORD` builder with basis `DIRECT_READING`; the decision comes from UNC through that builder
- `ManualReading` record type (reading ID, characteristic, run, value as typed, gauge, flags, operator, entry time, note) and its void state

**Out** (and which node owns it instead):
- Entering one value per part across a multi-part run (`RPT.BALLOON.ENTRY.SERIES`)
- The gauge register (`UNC.INST.LIB`) and gauge checks (`RPT.BALLOON.GAUGE`)
- Decision rules and uncertainty evaluation (`UNC.DEC`, `UNC.INST`)
- Driver-connected gauge input (`HAL.DRV`)

## Requirements

- **REQ-RPT.BALLOON.ENTRY.RECORD-001** When a human enters a valid reading, the system shall commit one `report.enter_reading@1` event holding a ResultRecord with basis `DIRECT_READING`, the value literal and unit exactly as typed, the SI value from one journaled rounding, the gauge ID, the operator principal and the entry time.
- **REQ-RPT.BALLOON.ENTRY.RECORD-002** If the reading cites no gauge, then the command shall fail with error `report.reading_without_gauge` and journal nothing.
- **REQ-RPT.BALLOON.ENTRY.RECORD-003** If the cited gauge is retired or unknown, then the command shall fail with error `report.gauge_retired` or `report.gauge_unknown` and journal nothing.
- **REQ-RPT.BALLOON.ENTRY.RECORD-004** If the gauge's calibration was overdue on the entry date, then the system shall record the reading with flag `gauge_calibration_overdue` and return warning `report.gauge_calibration_overdue`.
- **REQ-RPT.BALLOON.ENTRY.RECORD-005** If the typed value has more decimal places than the gauge's resolution supports in the typed unit, then the system shall return warning `report.reading_exceeds_resolution`, add flag `exceeds_resolution`, and keep the value as typed.
- **REQ-RPT.BALLOON.ENTRY.RECORD-006** The record shall carry the uncertainty class reported by `RPT.BALLOON.GAUGE` for the cited gauge, which is UEC-0 unless the gauge links an accepted instrument model.
- **REQ-RPT.BALLOON.ENTRY.RECORD-007** If the typed value is longer than 64 bytes, is not a decimal literal, or carries a unit not compatible with the characteristic's quantity, then the command shall fail with error `report.reading_invalid` and journal nothing.
- **REQ-RPT.BALLOON.ENTRY.RECORD-008** `report.enter_reading@1` and `report.void_reading@1` shall be declared `human_only: true`, so that the bus refuses agent and script principals with its policy error and MCP projects them as request-only.
- **REQ-RPT.BALLOON.ENTRY.RECORD-009** When a human voids a reading with a reason of 1 to 500 bytes, the system shall journal the void, keep the original event, and mark the reading `voided` so that reports and data sets exclude it.
- **REQ-RPT.BALLOON.ENTRY.RECORD-010** `report.list_reading@1` shall be R0 and return the readings of a run, or of a characteristic across runs, ordered by characteristic, run and entry journal position, including voided readings with their reasons.
- **REQ-RPT.BALLOON.ENTRY.RECORD-011** If the characteristic already has a result in the run, then the command shall fail with error `report.reading_exists` and journal nothing.
- **REQ-RPT.BALLOON.ENTRY.RECORD-012** If the gauge check reports an accepted model and UNC gives no statement of its class, then the command shall fail with error `report.uncertainty_mismatch` and journal nothing.

## Acceptance criteria

- **AC-1** Given fixture `fixtures/rpt/balloon/entry_run` (characteristic C1 diameter 12.000 mm +0.018/0 ASME with a bound rule, run R1, gauge G-02 resolution 0.001 mm due 2026-06-30 with an accepted model) and a CLI session upgraded to human, when `fid report enter-reading --char C1 --run R1 --value "12.009 mm" --gauge G-02 --json` runs on 2026-05-01, then one event is journaled whose ResultRecord has basis `DIRECT_READING`, literal `12.009 mm`, gauge G-02, its class UEC-1 and the outcome UNC returns; with gauge G-01, which has no model, then UEC-0.
- **AC-2** (error path) When the same command runs without `--gauge`, then it fails with `report.reading_without_gauge` and the journal length is unchanged; with `--value "12.0O9 mm"`, it fails with `report.reading_invalid`; with `--value "12.009 s"`, it fails with `report.reading_invalid`.
- **AC-3** Given the entry date 2026-07-01, then the reading is recorded with flag `gauge_calibration_overdue` and the warning is returned.
- **AC-4** Given `--value "12.0091 mm"` with G-02, then warning `report.reading_exceeds_resolution` is returned and the literal is stored as `12.0091 mm`.
- **AC-5** (principal) Given an MCP agent principal, or a CLI session that is not upgraded (script principal), when `enter-reading` or `void-reading` is called, then the bus refuses it and nothing is journaled.
- **AC-6** Given AC-1, when the reading is voided with reason "gauge dropped", then `list-reading --run R1` shows it as `voided` with the reason, the original event is still in the journal, and a report generated at the new head excludes it.
- **AC-7** (replay) Given the journal after AC-6, when replayed in exact mode, then the outcome is `IDENTICAL`.

## Design

- **Registry commands:**
  - `report.enter_reading@1(char: CharId, run: RunId, value: Untrusted<Text>, gauge: Option<GaugeId>, note: Option<Untrusted<Text>>) -> { reading: ManualReading, warnings: Vec<Warning>, dry_run }`: W2, `human_only: true`, `--json`, `--dry-run`.
  - `report.void_reading@1(reading: ReadingId, reason: Untrusted<Text>) -> { reading: ManualReading, dry_run }`: W2, `human_only: true`.
  - `report.list_reading@1(run: Option<RunId>, char: Option<CharId>) -> { readings: Vec<ManualReading> }`: R0; at least one of the two.
- **Data structures:** `ManualReading { id: ReadingId (UUIDv7), characteristic, run, value: Untrusted<Text> (as typed), gauge: GaugeId, flags: BTreeSet<ReadingFlag>, operator: PrincipalIdentity, entered_at: Utc, note, stage: Option<StageId> }`, where the stage is there only in a series (`RPT.BALLOON.ENTRY.SERIES`); `Reading { reading: ManualReading, record: ResultRecord, void: Option<VoidInfo { reason, by, at }> }`; `ReadingFlag = GaugeCalibrationOverdue | ExceedsResolution`. A listed reading shows of its result the basis, digest, decision, class and interpretation.
- **Result record:** the `DIRECT_READING` form of `GDT.CHAR.RECORD` (its REQ-008): no DMT row. The SI value is the one rounding of `CORE.BUS.UNIT` (a zero has no sign), which is also the record's algorithm; the input digest is that of the canonical `ManualReading`; the measurand is `reading(<kind>)`. A geometric deviation is a length. A characteristic that is neither a length nor an angle is `report.char_type_unsupported`. The record goes into the same result store as every other result.
- **Typed value:** digits with an optional sign and point (`.4727 in` and `120. um` are numbers), then spaces or none, then one unit symbol. Nothing is cut off or corrected: `12.0O9 mm`, `12,009 mm` and `1.2e1 mm` are refused.
- **Event:** `{ kind, reading, record }`; `record` is the result record without `journal_entry`, which is the hash of the entry that holds the event. The entry lists the SHA-256 of the canonical `record` among its outputs; `TRUST.CHAIN.RESLINK` links a reading by that digest alone. Entering is therefore two steps, plan and commit, as for the evaluations of GDT.
- **Algorithm (enter):** bus authorises (`human_only`) → length and literal check, then `CORE.BUS.UNIT` parse and unit-quantity check → gauge check (`RPT.BALLOON.GAUGE`) on the UTC date of the entry time → build the ResultRecord with the `GDT.CHAR.RECORD` builder (basis `DIRECT_READING`, UEC from the gauge check, decision from UNC through the builder) → commit one event. Void: the record is voided in the result store (`GDT.CHAR.RECORD` REQ-009), so the characteristic can be read again; the reading stays in the list.
- **Run with stages:** a single reading is for the whole run, so a characteristic with results for stages is refused with `report.reading_exists`.
- **Errors:** `report.reading_without_gauge`, `report.gauge_unknown`, `report.gauge_retired`, `report.reading_invalid { reason }`, `report.reading_exists`, `report.char_type_unsupported`, `report.uncertainty_mismatch`, `report.not_found`, `report.already_voided`, `report.text_invalid`, the codes of the gauge check and those of the governing spec; bus `policy` refusal for non-human principals, and `report.human_required` from the handler itself.
- **Determinism:** D0; the entry time and IDs are journaled values read back on replay.
- **Performance budget:** under 5 ms per entry excluding journal I/O [unverified until measured].
- **Crate:** `fid-report` (module `balloon::entry`).

## Test fixtures

- `fixtures/rpt/balloon/entry_run`: 59 calls with the event or the error each must give, from an independent Python reference; the characteristics of `fixtures/rpt/balloon/char` and the gauges of `fixtures/rpt/balloon/gauge_register`; CC-BY-4.0.

## Build prompt

> In crate `fid-report`, module `balloon::entry`, implement manual reading entry: `report.enter_reading@1` (W2, `human_only: true`), `report.void_reading@1` (W2, `human_only: true`) and `report.list_reading@1` (R0), each with `--json`; CLI `fid report enter-reading`, `void-reading`, `list-reading`; MCP names derived (the human-only ones project as request-only).
>
> Enter: reject values over 64 bytes or not a decimal literal with a unit compatible with the characteristic's quantity (`report.reading_invalid`); parse through the authored-literal normaliser so the literal is kept exactly and the SI value comes from one journaled rounding. Require a gauge (`report.reading_without_gauge`); refuse unknown or retired gauges; use the gauge-check library for calibration (overdue → flag `gauge_calibration_overdue` and warning), decimals versus resolution (too many → warning `report.reading_exceeds_resolution`, flag, value kept) and the uncertainty class (UEC-0 unless an accepted model is linked). Build the ResultRecord with the GDT ResultRecord builder, basis `DIRECT_READING`; the decision comes only from UNC through that builder. Commit one event. Void: reason 1–500 bytes, keep the original event, mark the reading voided so reports and data sets exclude it. List: ordered by characteristic, run, journal position, voided readings included.
>
> **Acceptance tests:** AC-1 to AC-7 (fixture `fixtures/rpt/balloon/entry_run`), including the principal refusal test and exact replay giving `IDENTICAL`.
>
> **Constraints:** CONSTITUTION §8 (no panic, no `unsafe`, no `unwrap`/`expect`); C1 (no decision or uncertainty computed here); C6 (typed values and notes are untrusted); `BTreeMap`/`BTreeSet` only. Spec: `spec/rpt/balloon/entry/record/NODE.md`.

## Open questions

- Resolved: `GDT.CHAR.RECORD` has a form for direct readings, which have no DMT row (REQ-008), and a voided reading makes room for another one (REQ-009).
- What UNC says reaches the handler through the trait `ReadingUnc` (statement, rule, decision) and the gauges through `GaugeRegister`; nothing implements either yet, so the commands have no handler in `fid-compose`.
- No list of runs exists yet: any well-formed run ID is accepted. Whether the operator may measure in that run is not checked.
- A reading with the wrong sign for its kind, such as a negative diameter, is not refused, nor one far from the nominal value, such as `12.009 m` typed for `12.009 mm`. A warning for both is proposed for the entry form.
- The parent (REQ-007) names `report.reading_by_agent_forbidden`, marked as to be confirmed. The refusal here is the policy error of the bus, with `report.human_required` behind it.
- The handler has to check that the operator in a replayed event is the principal of its journal entry.
- Replay reads the gauges, the characteristics and the status register as they were at the time of the events; a journal that changes them in between needs them in step.
- A voided record is no longer the result of its characteristic, so a report that is generated afterwards does not find it. A value binding names a record by its digest, though. Nothing looks records up in that way yet; whoever builds it (`RPT.MODEL.BIND`) has to leave out the voided ones.
- Voiding is made `human_only` here as well as entry, because it removes an operator's observation from reports; confirm with maintainers.

## Children

_Leaf: none._
