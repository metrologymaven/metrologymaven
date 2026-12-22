---
id: IO.CAD.PMI.DIM
title: Dimensions with plus-minus, limits and fits to characteristics
level: 4
parent: IO.CAD.PMI
kind: task
status: leaf
phase: P1b
size: M
owners: []
claimed_by:
satisfies: [REQ-IO.CAD.PMI-001, REQ-IO.CAD.PMI-004, REQ-IO.CAD.PMI-005]
covers: []
depends_on: [IO.CAD.PMI.READ, GDT.CHAR.MODEL.TYPES]
side_effect: R1
determinism: D0
cli: []
mcp: []
journal: []
updated: 2026-12-22
---

# IO.CAD.PMI.DIM: Dimensions to characteristics

## Purpose

Maps semantic dimensions (sizes such as diameter, radius, length, angle and thickness; locations such as distance and angle between two features) into characteristics of `GDT.CHAR.MODEL.TYPES` (whose kinds and members are those of QIF 3.0) with tolerance (plus-minus, limits, or fit code), nominal value and the faces of the features involved, keeping every value as authored. What the file does not say is asked for and never filled in.

## Scope

**In:**
- `dimensional_size` with named size kinds; `dimensional_location` (and angular location) between two shape aspects
- Tolerances: `plus_minus_tolerance` with `tolerance_value` (upper and lower lexemes), `limits_and_fits` (fit code kept as text), basic (theoretically exact) dimensions flagged as basic and producing no characteristic
- Modifiers on dimensions (e.g. controlled radius, statistical, square) through a fixed table; others `unsupported`
- The faces and edges by entity number, which is the imported ID of the body (`IO.CAD.STEP.BREP`)

**Out:**
- Geometric tolerances (`IO.CAD.PMI.TOL`); datums (`IO.CAD.PMI.DAT`)
- Computing limits from fit codes (GDT; the code is kept as authored text)

## Requirements

- **REQ-IO.CAD.PMI.DIM-001** For each toleranced semantic dimension, the mapper shall create exactly one characteristic whose item names the involved faces and edges.
- **REQ-IO.CAD.PMI.DIM-002** Nominal values and limits shall keep the digits and the unit of the file: the number is written without an exponent and without a bare point, by moving digits and never through a binary number, and the spelling of the file is kept beside it.
- **REQ-IO.CAD.PMI.DIM-003** A dimension that the file marks as theoretically exact shall be recorded as a basic value of the referenced features and shall create no characteristic.
- **REQ-IO.CAD.PMI.DIM-004** If a dimension kind, location kind, modifier or qualifier has no row in the mapping tables, then the dimension shall be reported `unsupported` with entity number and missing name, and no characteristic shall be created for it.
- **REQ-IO.CAD.PMI.DIM-005** A fit code shall be stored as untrusted authored text with the dimension and shall not be converted to limits here.
- **REQ-IO.CAD.PMI.DIM-006** If a dimension has neither a tolerance nor a mark as theoretically exact, then it shall be reported `untoleranced` with entity number, value and faces, and no tolerance shall be supplied for it.
- **REQ-IO.CAD.PMI.DIM-007** Where the characteristic model demands a member that the file does not state, the mapper shall leave the member's record out and name what is missing in `asks`.
- **REQ-IO.CAD.PMI.DIM-008** Every result shall carry the entity number of the dimension, the SHA-256 of the file and the state `read_from_file_not_confirmed`.
- **REQ-IO.CAD.PMI.DIM-009** If a value has no known unit, or a unit of another quantity than its dimension, then the dimension shall be reported `unsupported` with cause `unit_unresolved` or `unit_mismatch`.
- **REQ-IO.CAD.PMI.DIM-010** If a value read is implausible by itself (an angle above a full turn, a limit or a deviation larger than the dimension), then the result shall say so in `doubts`, and the value shall stay as the file has it.

## Acceptance criteria

- **AC-1** Given `fixtures/io/cad/pmi/dim/dia_pm.stp` (diameter 20 with +0.1 and -0.05 mm on a cylinder face), when mapped, then one diameter characteristic with target `20`, limits `0.1` and `-0.05` in mm as deviations, and the face in its item.
- **AC-2** Given `fixtures/io/cad/pmi/dim/distance_between.stp` (distance 50 +/-0.2 between two planes), then one `DistanceBetween` characteristic with both faces, no nominal record, the value `50` mm beside it, and `analysis_mode` in `asks`.
- **AC-3** Given `fixtures/io/cad/pmi/dim/fit_h7.stp`, then the characteristic keeps form `H`, grade `7` and zone hole, and no numeric limits are invented.
- **AC-4** Given `fixtures/io/cad/pmi/dim/basic_only.stp`, then no characteristic is created and a basic value is recorded; given the same without the mark, then the dimension is `untoleranced`.
- **AC-5** (error path) Given `fixtures/io/cad/pmi/dim/unknown_kind.stp`, then the dimension is `unsupported` naming the kind; the same for an unknown modifier.
- **AC-6** Given the dimension parts of `fixtures/io/cad/pmi/occt/`, which an independent program wrote, then each dimension is in exactly one of the four lists with the faces of the case, and values as the file has them.
- **AC-7** Given the spellings `20.`, `5.E-02`, `-5.E-02`, `1.25E1`, `0.`, `007.50`, then `20`, `0.05`, `-0.05`, `12.5`, `0`, `7.50`; a spelling with more digits than the model holds makes the dimension `unsupported`, never rounded.
- **AC-8** Given `fixtures/io/cad/pmi/occt/limits.stp`, then limits of size `9.95` and `10.05`; given `angle.stp`, in which that exporter wrote 90 with the unit radian, then the value stays 90 rad and `doubts` has `angle_over_full_turn`.

## Design

- **Registry commands:** none (library, document-process side).
- **API:** `map_dimensions(&PmiGraph, &Digest) -> DimMapOut { characteristics: Vec<MappedDimension>, basics, untoleranced, unsupported }`, each ascending by entity number. `MappedDimension { entity, characteristic: fid_gdt Characteristic, value: Option<AuthoredValue>, faces, asks: Vec<Ask>, doubts: Vec<Doubt> }`. `AuthoredValue { quantity, lexeme }`.
- **Identity:** the characteristic ID is `step.<first 32 hex digits of the digest>.<entity>`; a face or edge is `step.<the same>.<its entity>`. The command (`IO.CAD.PMI.CMD`) gives the identity in the project.
- **Tables** (checked in, `interpretation: provisional`: the words are those that an independent exporter writes [unverified: against the CAx-IF recommended practices]).
  - Sizes: `diameter`, `radius`, `spherical diameter`, `spherical radius`, `thickness`, `curve length`; an angular size is `Angle`. Toroidal sizes have no kind in QIF 3.0 and are `unsupported`.
  - Locations: `linear distance` is `DistanceBetween`, an angular location is `AngleBetween`. The forms that say inner, outer or centre, and `curved distance`, are `unsupported`, because the model has no place for what they add.
  - Modifiers: `statistical`, `free state condition`, `controlled radius` (radius only), `square` (kind `Square`), `common tolerance`, `continuous feature`; how the size is found (`two point size` LP, `local size defined by a sphere` LS, `least squares association criteria` GG, `maximum inscribed association criteria` GX, `minimum circumscribed association criteria` GN, circumference, area and volume diameter CC, CA, CV); which size counts (`maximum`, `minimum`, `average`, `median`, `mid range`, `range` `rank order size`: SX, SN, SA, SM, SD, SR); `any cross section` ACS, `specific fixed cross section` SCS. Two modifiers for one member are `unsupported` (`modifier_conflict`).
  - `theoretical` marks a theoretically exact dimension; `auxiliary` a reference dimension, which is reported as `untoleranced` with that word.
- **Tolerances:** a plus-minus tolerance on the dimension gives deviations. Values named `upper limit` and `lower limit`, or qualified `maximum` and `minimum`, give limits of size; one of them alone is a one-sided limit. Both ways at once, or two plus-minus tolerances, are `unsupported` (`tolerance_conflict`).
- **Doubts (closed list):** `angle_over_full_turn`, `tolerance_over_value`.
- **Asks (closed list):** `analysis_mode` (whether a distance or an angle between features is taken along a line, in a plane or in space). The standard that applies is asked for once per file by the command, from `IO.CAD.PMI.CTX`.
- **Algorithm:** ascending entity number; table lookup; the parts go through `Characteristic::new`, whose refusal makes the dimension `unsupported` with its reason.
- **Errors:** none fatal; `unsupported` entries.
- **Determinism:** D0.
- **Performance budget:** negligible.
- **Crate:** `fid-io-pmi` (depends on `fid-gdt`, same layer; `fid-gdt` does not depend on it).

## Test fixtures

Hand-written AP242 fixtures under `fixtures/io/cad/pmi/dim/` (CC-BY-4.0).

## Build prompt

> In crate `fid-io-pmi`, module `dim`, implement `map_dimensions` from `PmiGraph` to `fid_gdt::chars::model::Characteristic` as the Design says: sizes and locations, plus-minus, limits of size and fits, modifiers through checked-in tables, every dimension in exactly one of `characteristics`, `basics`, `untoleranced`, `unsupported`. Values keep the digits of the file (exact decimal shift, no f64). Nothing is supplied that the file does not say: a missing member goes to `asks`. CONSTITUTION section 8: no panic, no unwrap; BTreeMap only. Tests AC-1..AC-7.

## Open questions

- 2026-12-22: the target was changed from the QIF types to the characteristic model of GDT, with the agreement of the coordinating session, because that is what the rest of the program evaluates. The way to QIF is `GDT.CHAR.MODEL.QIFMAP`. The parent node still speaks of QIF characteristics.
- The words of modifiers other than those an independent exporter writes (`theoretical`, `auxiliary`) are from memory [unverified].

## Children

_Leaf: none._
