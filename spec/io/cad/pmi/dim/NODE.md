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
built_in: [fid-io-pmi]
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
- **REQ-IO.CAD.PMI.DIM-009** If a value has no known unit, or a unit or a measure of another quantity than its dimension, then the dimension shall be reported `unsupported` with cause `unit_unresolved`, `unit_mismatch` or `measure_mismatch`.
- **REQ-IO.CAD.PMI.DIM-010** If a value read is implausible by itself, then the result shall say so in `doubts` (closed list in the Design), and the value shall stay as the file has it.
- **REQ-IO.CAD.PMI.DIM-011** If one of the features of a dimension leads to no face or edge that the reader can assign to it, a dimension between two features names one twice, or a feature or a member of it is of a type that the reader does not model, then the dimension shall be `unsupported` and name the feature.
- **REQ-IO.CAD.PMI.DIM-012** What the file says about a dimension and the characteristic model has no member for shall be listed with the dimension in `remarks`, with entity number and text, also the names, descriptions and texts of its features.
- **REQ-IO.CAD.PMI.DIM-013** If the result would need more memory than the caller allows, then the mapper shall fail with `limit_exceeded` before it uses it.
- **REQ-IO.CAD.PMI.DIM-014** If the nominal value of a diameter or a radius differs by more than one part in a thousand from that of a face of the dimension whose radius the file states, and the value of the face is outside the limits of the dimension, then `doubts` shall have `differs_from_model` if that holds for every such face, else `face_of_other_size`; if a face of it is a plane and none is a round face of that size, then `plane_in_round_size`.
- **REQ-IO.CAD.PMI.DIM-015** If a distance between two features or a thickness lies on plane faces only, some of them parallel, and no pair (of the two features, or of the thickness) is as far apart as the nominal value or the limits say, to one part in a thousand, then `doubts` shall have `differs_from_model`; for a distance the middle between the outermost parallel planes of one feature counts as a plane of it; if a curve length lies on plane faces only, then `curve_length_on_planes`.
- **REQ-IO.CAD.PMI.DIM-016** Every plus-minus tolerance, tolerance value, fit and dimension representation of the graph that no dimension uses shall be listed in `unused` with entity number, reason and its values, so that a limit whose dimension is undefined is not lost; the same for everything that the reader lists as loose (`IO.CAD.PMI.READ`, REQ-017).
- **REQ-IO.CAD.PMI.DIM-017** If a value has a unit that was read by its factor alone, or its limits have another unit than its nominal value, then `doubts` shall say so.
- **REQ-IO.CAD.PMI.DIM-018** If a dimension has neither a value nor a limit, then `doubts` shall have `without_value`.
- **REQ-IO.CAD.PMI.DIM-021** If the file has the text of a callout about a dimension (`IO.CAD.PMI.READ`, REQ-020), then it shall be compared with the dimension as `IO.CAD.PMI.TOL` says under Callouts: `doubts` shall have `differs_from_callout` if a value, a limit, a fit, a sign or a mark differs or the dimension lacks a tolerance that the callout has, and `callout_says_more` if it has anything that no dimension it is about has; with either, the text shall be a remark.
- **REQ-IO.CAD.PMI.DIM-019** Where a value is written with two or more decimals, the comparisons of REQ-014 and REQ-015 shall allow half of its last digit, if that is more than one part in a thousand.
- **REQ-IO.CAD.PMI.DIM-020** If the two features of a dimension belong to different product definitions, as far as the file names them, then `doubts` shall have `features_of_two_products`; then, and where the comparison would exceed the bounds of the Design (`model_not_compared`), no comparison with the model shall be made.

## Acceptance criteria

- **AC-1** Given `fixtures/io/cad/pmi/dim/dia_pm.stp` (diameter 20 with +0.1 and -0.05 mm on a cylinder face), when mapped, then one diameter characteristic with target `20`, limits `0.1` and `-0.05` in mm as deviations, and the face in its item.
- **AC-2** Given `fixtures/io/cad/pmi/dim/distance_between.stp` (distance 50 +/-0.2 between two planes), then one `DistanceBetween` characteristic with both faces, no nominal record, the value `50` mm beside it, and `analysis_mode` in `asks`.
- **AC-3** Given `fixtures/io/cad/pmi/dim/fit_h7.stp`, then the characteristic keeps form `H`, grade `7` and zone hole, and no numeric limits are invented.
- **AC-4** Given `fixtures/io/cad/pmi/dim/basic_only.stp`, then no characteristic is created and a basic value is recorded; given the same without the mark, then the dimension is `untoleranced`.
- **AC-5** (error path) Given `fixtures/io/cad/pmi/dim/unknown_kind.stp`, then the dimension is `unsupported` naming the kind; the same for an unknown modifier.
- **AC-6** Given the dimension parts of `fixtures/io/cad/pmi/occt/`, which an independent program wrote, then each dimension is in exactly one of the four lists with the faces of the case, and values as the file has them.
- **AC-7** Given the spellings `20.`, `5.E-02`, `-5.E-02`, `1.25E1`, `0.`, `007.50`, then `20`, `0.05`, `-0.05`, `12.5`, `0`, `7.50`; a spelling with more digits than the model holds makes the dimension `unsupported`, never rounded.
- **AC-8** Given `fixtures/io/cad/pmi/occt/limits.stp`, then limits of size `9.95` and `10.05`; given `angle.stp`, in which that exporter wrote 90 with the unit radian, then the value stays 90 rad and `doubts` has `angle_over_half_turn`.
- **AC-9** (error path) Given a dimension of a type or a mix of types outside the tables, a value with an unknown name or qualifier, a measure of another quantity than its unit, or a distance of which one feature has no face, then the dimension is `unsupported` and never missing; given a qualified value tied by `MEASURE_QUALIFICATION`, then the qualifier counts.
- **AC-10** Given an untoleranced dimension with modifiers, an angular dimension with a selection, a location with a description or a fit with a source, then `remarks` has each of them.
- **AC-11** (error path) Given 100 dimensions on one aspect with 1000 faces and an allowance of 1 MiB, then `limit_exceeded`.
- **AC-12** Given a value with a number format, or a hole whose feature has a face and also a curve, then the dimension is a characteristic with a remark; given a feature that has only a curve, then it is `unsupported`; given a directed location, a size that is a datum feature or the qualifier `designed`, then the characteristic is that of the plain form and a remark says so.
- **AC-13** Given the 17 AP242 files of the NIST MBE PMI project in a local folder (they are not in the repository, D-038), then their digests and their dimensions are those of `fixtures/io/cad/pmi/nist/expected.txt`, which was compared with the drawings and indexes of NIST by hand.
- **AC-14** Given a diameter of 8 inch on a cylindrical face of radius 4 mm, then `differs_from_model`; given 8 mm, or a face whose size is within the limits of the dimension, then no such doubt; given a second face of another radius, then `face_of_other_size`; the same for a radius and a sphere.
- **AC-15** Given a distance of 50 mm between planes 50 mm apart, then no doubt; given planes 0 or 40 mm apart, then `differs_from_model`; the same for a thickness; planes that are not parallel give no doubt.
- **AC-16** (error path) Given a plus-minus tolerance whose dimension is undefined, or a tolerance value that nothing names, then `unused` has it with its values and the dimension itself is as the file has it.
- **AC-17** Given 100 mm with limits of 0.06 m, or 20 mm with 0.02 m, then `large_tolerance` and `units_differ`; given a unit of unknown name, then `unit_by_factor`.
- **AC-18** (error path) Given a diameter of at most 20 mm whose qualification `maximum` names an undefined entity, a representation, a dimension or another value, or is missing, or whose upper limit is no longer listed, then `unused` has the qualification, the qualifier or the limit; given a representation that nothing names, or a characteristic representation that is missing or names a face, then `unused` has the representation and the dimension has `without_value`.
- **AC-19** Given a distance of 50 mm from a plane to a slot with walls at 45 and 55 mm, .156, .062, .031, .438 or .19 inch on faces of 5/32, 1/16, 1/32, 7/16 and 3/16, 0.2 mm with +0.1, 270 degrees, or a hole of the right size with a flat bottom, then no doubt; given 2 rad, or limits of 0.5 rad without a nominal value, then `short_number_in_radians`; given a diameter of 3 mm on an `ORIENTED_FACE` of radius 10, then `differs_from_model`; given features of two products, then `features_of_two_products` alone.
- **AC-20** Given 20,000 distances between features of 100 planes each, then the mapping ends in less than 5 s in a release build.

## Design

- **Registry commands:** none (library, document-process side).
- **API:** `map_dimensions(&PmiGraph, &Digest) -> Result<DimMapOut, PmiError>` and `map_dimensions_with(.., &PmiOptions)`. `DimMapOut { file, state, interpretation, characteristics: Vec<MappedDimension>, basics, untoleranced, unsupported }`, each list ascending by entity number. `MappedDimension { entity, characteristic: fid_gdt Characteristic, value: Option<AuthoredValue>, faces, sides, remarks, asks: Vec<Ask>, doubts: Vec<Doubt> }`; `sides` has the faces of the first and of the second feature of a dimension between two. `AuthoredValue { quantity, lexeme }`.
- **Identity:** the characteristic ID is `step.<first 32 hex digits of the digest>.<entity>`; a face or edge is `step.<the same>.<its entity>`. The command (`IO.CAD.PMI.CMD`) gives the identity in the project.
- **Tables** (checked in, `interpretation: provisional`: the words are those that an independent exporter writes [unverified: against the CAx-IF recommended practices]).
  - Sizes: `diameter`, `radius`, `spherical diameter`, `spherical radius`, `thickness`, `curve length`; an angular size is `Angle`. Toroidal sizes have no kind in QIF 3.0 and are `unsupported`.
  - Locations: `linear distance` is `DistanceBetween`, an angular location is `AngleBetween`. The forms that say inner, outer or centre, and `curved distance`, are `unsupported`, because the model has no place for what they add.
  - Modifiers: `statistical`, `free state condition`, `controlled radius` (radius only), `square` (kind `Square`), `common tolerance`, `continuous feature`; how the size is found (`two point size` LP, `local size defined by a sphere` LS, `least squares association criteria` GG, `maximum inscribed association criteria` GX, `minimum circumscribed association criteria` GN, circumference, area and volume diameter CC, CA, CV); which size counts (`maximum`, `minimum`, `average`, `median`, `mid range`, `range` `rank order size`: SX, SN, SA, SM, SD, SR); `any cross section` ACS, `specific fixed cross section` SCS. Two modifiers for one member are `unsupported` (`modifier_conflict`).
  - `theoretical` marks a theoretically exact dimension; `auxiliary` a reference dimension, which is reported as `untoleranced` with that word.
- **Tolerances:** a plus-minus tolerance on the dimension gives deviations. Values named `upper limit` and `lower limit`, or qualified `maximum` and `minimum`, give limits of size; any other name than these and `nominal value` is `unsupported`; one of them alone is a one-sided limit. Both ways at once, or two plus-minus tolerances, are `unsupported` (`tolerance_conflict`).
- **Remarks:** `designed` (the qualifier of that name: the value is the one the design states), `direction` (a directed location runs from its first to its second feature), `datum_feature` (the dimension is a datum feature too, which `IO.CAD.PMI.DAT` takes over), `value_format` (how many decimals the author wants shown), `other_geometry` (an entity that the file ties to a feature beside its faces, such as the curves of a thread), `modifier` (on a dimension without a characteristic, which has no member for it), `angle_selection`, `name` (of an angular dimension, a representation, a descriptive or compound item, a tolerance value, a qualification), `description` (of a location or a qualification); the name `dimensional note` of a word is the usual one and no remark, `fit_source`.
- **Doubts (closed list):** `angle_over_half_turn` (a value, limit or deviation in radians, or one over a full turn in degrees; 5 written for degrees with the unit radian is 286 degrees), `short_number_in_radians` (a value in radians, or without one a limit, with at most three digits, as nobody would get it from degrees), `large_tolerance` (a limit is more than half as far from the nominal value as that value is large; a value of zero says nothing), `nominal_outside_limits` (limits of size), `zero_width` (both limits are one number), `negative_size`, `fit_letter_case` (a capital letter for a shaft or a small one for a hole), `features_share_a_face`, `differs_from_model` and `face_of_other_size` (REQ-014; the second was seen in a NIST file that ties a counterbore also to a wall of the smaller hole through it), `plane_in_round_size`, `curve_length_on_planes`, `units_differ`, `unit_by_factor`, `without_value`, `features_of_two_products`, `model_not_compared` (more than 10,000 pairs of planes in one dimension or 1,000,000 in a file).
- **Small numbers:** half of the last digit is much of a small number, so .01 on a size of .0149 raises no doubt (REQ-019). That is a choice: such a value says no more.
- **Not compared with the model:** cones, whose radius depends on the place.
- **Asks (closed list):** `analysis_mode` (whether a distance or an angle between features is taken along a line, in a plane or in space). The standard that applies is asked for once per file by the command, from `IO.CAD.PMI.CTX`.
- **Algorithm:** ascending entity number; table lookup; the parts go through `Characteristic::new`, whose refusal makes the dimension `unsupported` with its reason.
- **Errors:** `limit_exceeded` (REQ-013); everything else is an `unsupported` entry.
- **Determinism:** D0.
- **Performance budget:** 10^5 pairs of a dimension and a face in < 1 s. A result grows with dimensions times faces and with texts that several dimensions share, so all of it, type names included, is charged to `max_alloc_bytes` of the caller (REQ-013).
- **Crate:** `fid-io-pmi` (depends on `fid-gdt`, same layer; `fid-gdt` does not depend on it).

## Test fixtures

Hand-written AP242 fixtures under `fixtures/io/cad/pmi/dim/` (CC-BY-4.0).

## Build prompt

> In crate `fid-io-pmi`, module `dim`, implement `map_dimensions` from `PmiGraph` to `fid_gdt::chars::model::Characteristic` as the Design says: sizes and locations, plus-minus, limits of size and fits, modifiers through checked-in tables, every dimension in exactly one of `characteristics`, `basics`, `untoleranced`, `unsupported`. Values keep the digits of the file (exact decimal shift, no f64). Nothing is supplied that the file does not say: a missing member goes to `asks`. CONSTITUTION section 8: no panic, no unwrap; BTreeMap only. Tests AC-1..AC-13.

## Open questions

- 2026-12-22: the target was changed from the QIF types to the characteristic model of GDT, with the agreement of the coordinating session, because that is what the rest of the program evaluates. The way to QIF is `GDT.CHAR.MODEL.QIFMAP`. The parent node still speaks of QIF characteristics.
- `theoretical`, `auxiliary` and `statistical` were seen in files that CAD systems wrote (NIST MBE PMI test cases, 2026-12-22); the other words only in those of one exporter library. The qualifier `designed` occurs in one of them, on values that its drawing shows as plain nominal values and deviations; it is a remark.
- A plus-minus tolerance on something that is no dimension is in no list here; `IO.CAD.PMI.CMD` reports it with the rest of the graph.
- A feature that is a derived aspect (a centre plane, a tangent) makes the dimension `unsupported`, even if the file gives it a face, until the reader models those types.

## Children

_Leaf: none._
