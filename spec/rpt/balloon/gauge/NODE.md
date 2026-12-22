---
id: RPT.BALLOON.GAUGE
title: Gauge citation checks for manual readings
level: 3
parent: RPT.BALLOON
kind: feature
status: leaf
phase: P1a
size: S
owners: []
claimed_by:
built_in: [fid-report]
built_pr: 807
satisfies: [REQ-RPT.BALLOON-006, REQ-RPT.BALLOON-007, REQ-RPT.BALLOON-008]
covers: []
depends_on: [UNC.INST.LIB, UNC.INST.SCHEMA]
side_effect: R0
determinism: D0
cli: [fid report check-gauge]
mcp: [report_check_gauge]
journal: [report.check_gauge@1]
updated: 2026-12-13
---

# RPT.BALLOON.GAUGE: Gauge citation checks for manual readings

## Purpose

Manual readings must cite the gauge they were taken with. The gauge register itself (gauge ID, type, resolution, range, calibration due date, certificate reference, status, optional uncertainty model) is owned by `UNC.INST.LIB`, as agreed at review, so that hand entry here and driver input in `HAL.DRV` share one register. This leaf only **references** that register: it answers the three questions reading entry needs about a cited gauge on a given date (is it usable, how many decimals its resolution supports in the entered unit, which uncertainty class its readings get) as a library for `RPT.BALLOON.ENTRY` and as one R0 command so a person or script can check a gauge before entering readings.

## Scope

**In:**
- `GaugeCheck` library: lookup of a gauge by ID in the `UNC.INST.LIB` register (including retired gauges, so past readings still resolve)
- Calibration status on a date: `current`, `overdue` or `no_due_date`
- Maximum supported decimal places of a gauge's resolution in a requested unit, by exact rational arithmetic
- Uncertainty status: UEC-0 unless the gauge links an instrument model that `UNC.INST.SCHEMA` reports as accepted
- Command `report.check_gauge@1` (R0)

**Out** (and which node owns it instead):
- The gauge register, its records and its add, update and retire commands (`UNC.INST.LIB`)
- Instrument uncertainty models and their acceptance (`UNC.INST.SCHEMA`)
- Wired, wireless and keyboard-wedge gauge input (`HAL.DRV`)
- Recording readings, flags and warnings (`RPT.BALLOON.ENTRY`)

## Requirements

- **REQ-RPT.BALLOON.GAUGE-001** When asked about a gauge ID on a date, the library shall resolve the state in force on that date in the `UNC.INST.LIB` register, including retired gauges, and if the ID is unknown on that date, then it shall return error `report.gauge_unknown`.
- **REQ-RPT.BALLOON.GAUGE-002** The library shall report calibration status `overdue` for a date strictly later than the gauge's calibration due date, `current` for a date on or before it, and `no_due_date` when the register holds none.
- **REQ-RPT.BALLOON.GAUGE-003** The library shall report the maximum supported decimal places in a unit as the smallest integer d ≥ 0 for which 10^−d of that unit is not larger than the gauge resolution expressed in that unit, computed with exact rational unit factors; where one of the two units is a whole multiple of the other and the resolution has at most nine decimals in the requested unit, it is instead the number of those decimals.
- **REQ-RPT.BALLOON.GAUGE-004** The library shall report uncertainty class UEC-0 for a gauge's readings unless the gauge links an instrument model that `UNC.INST.SCHEMA` reports as accepted, in which case it shall report the model reference and the class that UNC assigns to it.
- **REQ-RPT.BALLOON.GAUGE-005** The library shall report whether the gauge is retired, so that entry can refuse new readings with a retired gauge while past readings still resolve.
- **REQ-RPT.BALLOON.GAUGE-006** `report.check_gauge@1` shall be side-effect class R0 and return, for a gauge ID, a date and an optional unit, the status, calibration status, maximum decimals, uncertainty class and the digest of the state of the entry that the answer rests on.

## Acceptance criteria

- **AC-1** Given fixture `fixtures/rpt/balloon/gauge_register` (a caliper G-01 with resolution 0.01 mm due 2026-12-31, a micrometer G-02 with resolution 0.001 mm due 2026-06-30, a retired height gauge G-03), when `fid report check-gauge --gauge G-01 --date 2026-12-31 --unit mm --json` runs, then the result is `current`, 2 decimals, UEC-0.
- **AC-2** Given the same fixture, when G-01 is checked on 2027-01-01, then calibration status is `overdue`; when G-02 is checked with `--unit in`, then max decimals is 5 (0.001 mm is about 0.0000394 in).
- **AC-3** Given G-02 linked to an accepted instrument model in the fixture, then the result carries the model reference and the class UNC assigns; given G-01 with no model, UEC-0.
- **AC-4** Given G-03, then status `retired` is reported; given `G-99`, then error `report.gauge_unknown`.
- **AC-5** (journal) When `check-gauge` runs, then nothing is written to the Record Journal (R0; Activity Log only while recording, CONSTITUTION §3).

## Design

- **Registry command:** `report.check_gauge@1(gauge: GaugeId, date: Date, unit: Option<UnitId>) -> GaugeCheckResult` (R0, `--json`).
- **Library:** `trait GaugeRegister { fn get(&self, id: &GaugeId, date: Date) -> Option<GaugeRecordView>; }` implemented over the `UNC.INST.LIB` register (its `entry_at`); `fn check(reg, units: &dyn QuantityCatalogue, id, date, unit) -> Result<GaugeCheckResult, GaugeError>`. The date selects the state: a reading taken before a later calibration or retirement is judged by the state it was taken in.
- **Data structures:** `GaugeCheckResult { gauge, status: Active | Retired, calibration: Current | Overdue | NoDueDate, max_decimals: Option<u8>, uncertainty: Uec0 | Model { model_ref, uec } }`. `GaugeRecordView { status, resolution, calibration_due, model }` is the read view of the UNC-owned record; the certificate reference is not read, because no answer depends on it. A `Resolution` is a positive decimal with at most nine significant digits and a last digit between 10^−12 and 10^3, with its unit.
- **Algorithm:** convert resolution to the requested unit as an exact rational using the unit catalogue factors; increase d from 0 until the rule of REQ-003 holds; cap at 9 (`report.resolution_too_fine` if exceeded). Between radians and another angle unit the factor holds π: the resolution is compared with its upper bound from 3.14159265358 < π < 3.14159265359.
- **Why two rules for decimals:** a gauge with resolution 0.25 mm shows 1.25 mm, so it supports two decimals in mm, while the smallest d with 10^−d ≤ 0.25 is 1 and would mark that reading as too fine. In the same way 15 arcmin is exactly 0.25 deg and supports two decimals in degrees, so the rule covers all units that are whole multiples of each other (mm and m, in and ft, arcsec, arcmin and deg). Between millimetres and inches, or where the converted decimals do not end (1 arcmin = 0.01666… deg), the size decides: 0.0005 in is 0.0127 mm, and nobody reads such a gauge in steps of 0.0001 mm.
- **Too fine:** `report.resolution_too_fine` fails the whole check, so the status and calibration are not returned. A caller that only needs those leaves out the unit. Dates are calendar dates; the caller supplies the entry date.
- **Errors:** `report.bad_params`, `report.gauge_unknown`, `report.unit_incompatible` (unit not a length or angle compatible with the gauge's resolution), `report.resolution_too_fine`.
- **Determinism:** D0; rational integer arithmetic only.
- **Performance budget:** under 0.1 ms per check [unverified until measured].
- **Crate:** `fid-report` (module `balloon::gauge`).

## Test fixtures

- `fixtures/rpt/balloon/gauge_register`: `make_fixture.py` writes seven invented gauges (three with an instrument model, two of them accepted; one calibrated again and later retired), the expected result of 20 calls, and the decimals of 27 resolutions for every pair of units of a kind, computed in Python with fractions; CC-BY-4.0. Until `UNC.INST.LIB.REG` is built, tests read it through a stub `GaugeRegister`.

## Build prompt

> In crate `fid-report`, module `balloon::gauge`, implement gauge citation checks over the gauge register owned by the UNC instrument library (do not create a second register).
>
> Provide a `GaugeRegister` read trait (implemented over the UNC register; stub it in tests) and `check(reg, gauge_id, date, unit)` returning: active or retired; calibration `current` (date on or before due date), `overdue` (date after it) or `no_due_date`; maximum decimals by REQ-003, using the exact unit factors of the catalogue (1 in = 25.4 mm exactly), capped at 9; uncertainty UEC-0 unless the gauge links an instrument model the UNC schema module reports as accepted, then that model reference and its UNC-assigned class. Expose it as `report.check_gauge@1` (R0, `--json`; CLI `fid report check-gauge`). Errors: `report.gauge_unknown`, `report.unit_incompatible`, `report.resolution_too_fine`.
>
> **Acceptance tests:** AC-1 to AC-5 (fixture `fixtures/rpt/balloon/gauge_register`).
>
> **Constraints:** CONSTITUTION §8 (no panic, no `unsafe`, no `unwrap`/`expect`); no floating point; no writes of any kind. Spec: `spec/rpt/balloon/gauge/NODE.md`.

## Open questions

- **Cross-domain:** `UNC.INST.LIB` (status open) must add gauge records to its register (ID, type, resolution with unit, range, calibration due date, certificate reference, active or retired, optional model link) and the commands to maintain them; this leaf assumes those fields. The former `report.add_gauge@1`, `report.update_gauge@1` and `report.retire_gauge@1` commands are dropped from RPT.
- `UNC.INST.LIB.REG` is not built, so no real register implements `GaugeRegister` yet, and the registered command has no handler in `fid-compose`: calling it answers `handler not wired`.
- `UNC.INST.LIB.REG` REQ-005 describes its own `resolution_decimals`. One of the two should go when that leaf is built; its rule asks for a whole multiple in every unit, which no inch value of a millimetre gauge meets.
- `UNC.INST.LIB.REG` REQ-001 stores the resolution "as an SI quantity". This check needs the decimal and unit as authored, as the parent `UNC.INST.LIB` REQ-005 says: from 0.000635 m nobody can tell that the gauge reads 0.025 in. The register leaf has to keep both.
- `unc.add_instrument@1` has no date from which an entry holds, so a reading taken before its gauge was registered is `report.gauge_unknown`. A shop that registers its gauges late needs a way to say since when the entry is true.
- Calendar date of an entry: the UTC date of the entry timestamp is assumed; a site time-zone setting may be needed for shops near midnight UTC.

## Children

_Leaf: none._
