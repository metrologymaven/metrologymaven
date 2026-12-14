---
id: GDT.CHAR.MODEL.TYPES
title: Characteristic and FCF types with JSON Schemas
level: 4
parent: GDT.CHAR.MODEL
kind: task
status: leaf
phase: P1a
size: M
owners: []
claimed_by:
built_in: [fid-gdt]
built_pr: 805
satisfies: [REQ-GDT.CHAR.MODEL-001, REQ-GDT.CHAR.MODEL-002, REQ-GDT.CHAR.MODEL-004]
covers: [PCD.DIM.02]
depends_on: [IO.QIF, GEO.FRAME.UNITS]
side_effect: R1
determinism: D0
cli: []
mcp: []
journal: []
updated: 2026-12-13
---

# GDT.CHAR.MODEL.TYPES: Characteristic and FCF types with JSON Schemas

## Purpose

The Rust types every GDT child reads: `Characteristic` (definition, nominal, item, measurement), `CharacteristicKind` with one variant per QIF 3.0 characteristic type, `FeatureControlFrame`, `DatumReference`, `CompositeSegment`, `SimultaneousGroup`, plus an `Extension` variant that carries a characteristic owned by another domain (for example SCAN comparison points) as an opaque payload. Types are data only: no evaluation and no interpretation. Their JSON Schemas (2020-12) are the MCP output schemas.

## Scope

**In:** the types above; `CharacteristicKind` checked by a test against the pinned QIF 3.0 schema; FCF fields (symbol, tolerance value, zone shape, material modifiers on the toleranced feature and on datum references, other QIF modifier enumerations, composite segments up to the QIF maximum, simultaneous-requirement group ID); authored values as `AuthoredQuantity` (exact decimal text plus unit); the `Extension { owner, kind, schema_version, payload }` variant; structural validation limited to what the QIF 3.0 XSD itself constrains; JSON Schema export.
**Out:** mapping to and from QIF model types (owned by `GDT.CHAR.MODEL.QIFMAP`); create and edit commands (owned by `GDT.CHAR.MODEL.CMDS`); governing spec (owned by `GDT.CHAR.SPEC`); identity (owned by `GDT.CHAR.IDENT`); the content and meaning of extension payloads (owned by their owner, for example `SCAN.CMP.CPT`); any rule about which modifier combinations are legal under a dialect (owned by DMT rows via `GDT.RES`).

## Requirements

- **REQ-GDT.CHAR.MODEL.TYPES-001** `CharacteristicKind` shall have exactly one variant per characteristic type in the pinned QIF 3.0 characteristic schema, verified by a CI test that fails when the pinned schema contains a characteristic type with no variant.
- **REQ-GDT.CHAR.MODEL.TYPES-002** `FeatureControlFrame` shall represent every QIF 3.0 modifier enumeration value, zone shape, datum-reference material boundary modifier and composite segment up to the QIF maximum segment count, verified by a test that enumerates the generated enumerations.
- **REQ-GDT.CHAR.MODEL.TYPES-003** Every authored tolerance value, limit and nominal size shall be stored as an `AuthoredQuantity` (exact decimal text and unit), never as an f64; a value in a unit that only the document defines keeps its text and the name of that unit.
- **REQ-GDT.CHAR.MODEL.TYPES-004** If a constructor receives a structure the QIF 3.0 XSD forbids (for example more composite segments than the QIF maximum, or a datum reference with an empty label), then it shall return `invalid_fcf{reason}` and no value.
- **REQ-GDT.CHAR.MODEL.TYPES-005** The `Extension` variant shall carry an owner tag from a closed registry list, a kind string of at most 64 characters, a schema version and a canonical-JSON payload that GDT code never reads.
- **REQ-GDT.CHAR.MODEL.TYPES-006** Each public type shall export a JSON Schema 2020-12 document whose bytes are identical across platforms.

## Acceptance criteria

- **AC-1** Given the characteristic types of the pinned QIF 3.0 schema, read by `fid-qif-gen`, when the test runs, then every type maps to one `CharacteristicKind` variant; removing one variant makes the test fail.
- **AC-2** Given fixture `fixtures/gdt/model/fcf_all_modifiers.json` (every value of every enumeration a frame uses, every zone shape, and for each kind a composite FCF at its maximum segment count), when deserialised and re-serialised, then the output equals the input byte for byte (RFC 8785 canonical JSON).
- **AC-3** (error path) Given an FCF with one segment more than the QIF maximum for its kind, then construction fails with `invalid_fcf{reason: composite_segment_limit}`.
- **AC-4** Given tolerance text `0.050` in mm, then the stored value keeps the text `0.050` and unit `mm`, and no f64 field appears in the serialised characteristic.
- **AC-5** Given an `Extension` with owner `scan.cmp` and an arbitrary payload, then it round-trips unchanged; given an owner not in the registry list, then `unknown_extension_owner`.
- **AC-6** Given the exported JSON Schemas, when validated against AC-2's fixture with a 2020-12 validator, then validation passes, and the schema bytes are identical on all CI platforms.

## Design

- **Registry command(s):** none (types).
- **Data structures:** `Characteristic` (checked) over `CharacteristicParts { id, kind, definition, what_to_measure?, fcf?, dimension?, nominal?, item?, measurement?, simultaneous_groups, ext_attrs }`; `CharacteristicKind` = `Qif(QifKind)` (73 kinds) or `Extension { owner, kind, schema_version, payload }`; `FeatureControlFrame` (checked) over `FcfParts { symbol, segments }`; `CompositeSegment` with one optional member for each QIF element of a tolerance; `DatumReference { precedence, datum }` where the datum is one datum with its modifiers, a compound datum (nested if need be), a nominal feature or a measured feature; `DimensionSpec` with limits, a fit, shared limits or "not toleranced"; `SimultaneousGroup { id, requirement, level? }`, named by each characteristic in it (QIF lets a characteristic without a frame be a member, and lets one characteristic be in several groups, one for each segment level).
- **Structure rules:** one table (`fcf::segment_rule`) says for each kind, and separately for its first and its lower segments, which members must and may be there, which zone shapes with which details, and which per-unit tolerances. The limits read from the pinned schema: 4 segments for position and the profiles, 3 for symmetry, 1 for every other kind; 5 datum boxes; 6 degrees of freedom per datum. No rule of a standard is in the table.
- **Nominal rules:** `QifKind::nominal_member` names the one member that QIF demands of the nominal of ten kinds: the direction of a coordinate, the analysis mode of a distance or angle between features, the distance of a taper, the vector of a line profile, and the target with limits of a characteristic that has its own unit. A characteristic without a nominal needs none of them.
- **Limits that QIF does not have**, so that every value that a constructor accepts can be read back: 1024 characters for a text, 16 384 for a note, 4096 entries for a list, 8 levels of compound datums, 64 levels in a payload; no control characters. A length or an angle has a digit on both sides of the point and at most 40 significant digits (the grammar of `fid-geo-frame`); an exponent is refused, as in `xs:decimal`.
- **Wire form:** strict JSON. An optional member is left out when absent, a list when empty; unknown members and empty lists are refused. A choice is an object with one member that names the case. A quantity is `{"text", "unit"}`. `true`, `false` and absent are three different things for a flag, as in QIF.
- **Algorithm:** struct, reader, writer and JSON Schema of a type come from one macro call over `fid_canon::CValue`, so they cannot drift apart (the repository has no serde derive). `crates/fid-qif-gen/tests/gdt_char_model.rs` reads the pinned schema and compares kinds, enumerations, records, zones and segments with it; for each kind it tries every content the schema allows and every change of one member. It is in the generator's crate because no lower layer may depend on a tool, not even in tests.
- **Errors:** `invalid_fcf{reason}`, `unknown_extension_owner`, `field_too_long`, and `invalid_characteristic{at, reason}` for every other malformed part.
- **Determinism:** D0 (no arithmetic).
- **Performance budget:** not critical; deserialise 10 000 characteristics < 100 ms [unverified].
- **Crate:** `fid-gdt` (module `chars::model`).

## Test fixtures

Synthetic fixtures `fixtures/gdt/model/*.json` (CC0, in-repo), written by `make_fixtures.py`, which reads the enumeration values and types from the pinned schema files itself; the pinned schema in `crates/fid-qif-gen/xsd/qif3`.

## Build prompt

> In crate `fid-gdt`, module `model`, define the characteristic data types: `Characteristic`, `CharacteristicKind` (exactly one variant per QIF 3.0 characteristic type; add a test against the pinned schema in `fid-qif-gen`), `FeatureControlFrame`, `CompositeSegment` (up to the QIF maximum count), `DatumReference` (with material boundary modifiers), `SimultaneousGroup`, and `Extension { owner, kind (<= 64 chars), schema_version, payload: canonical JSON }` whose owner comes from a closed list (initially `scan.cmp`) and whose payload GDT never reads. Authored values use `AuthoredQuantity` from `fid-geo-frame` (exact decimal text plus unit; no f64). Constructors enforce only structural limits the QIF XSD imposes and return `invalid_fcf{reason}`. Export JSON Schema 2020-12 per public type. Tests per acceptance criteria (canonical JSON round-trip of `fixtures/gdt/model/fcf_all_modifiers.json`, error paths, schema validation, identical schema bytes across platforms). Constraints: CONSTITUTION §8 (no `unwrap`/`expect`/`panic`/`unsafe`; all input hostile), no std `HashMap`/`HashSet`; no dialect rules in this crate module (those are DMT data).

## Open questions

- Resolved: the maximum segment count was read from the pinned schema and is different for each kind (see Design).
- Quantities other than length and angle: `AuthoredQuantity` has no units for area, force, mass, pressure, speed, temperature and time, so the user-defined kinds of those quantities keep their name, description and references but not their limits. Their values cannot be held before the unit catalogue has them.
- Kinds held without their own details: surface texture, thread and the 17 weld kinds.
- Parts of a QIF definition that are not in the model: criticality, the UUID and the balloon of a designator (balloons: `RPT.BALLOON`), the filter of a reference feature, features and section planes of a datum target, and the attributes every QIF number may carry (significant figures, validity, uncertainty). `GDT.CHAR.MODEL.QIFMAP` has to report each of them when it finds one, not drop it.
- Nominal, item and measurement hold a subset of QIF: their id, target value, what QIF demands of the nominal, features, devices, algorithm, status and nonconformance. The complete list of the elements left out is in `crates/fid-qif-gen/tests/gdt_char_model.rs` (`NOMINAL_LEFT_OUT`, `ITEM_LEFT_OUT`, `MEASUREMENT_LEFT_OUT`); the test fails on an element that is neither held nor listed. In short: name, designator and description of a nominal, entity ids, feature pairs and zones, origin, vertex and coordinate system of a distance or angle, the angle of an angularity, the zone direction of a runout, pass and fail values, events, time stamp, process, component, location on the drawing, virtual measurement, **every measured value**, and all weld and surface-texture details. Also left out: the name, description and coordinate system of a datum reference frame. QIF allows several items and measurements for one definition; here each is a characteristic of its own. `GDT.CHAR.MODEL.QIFMAP` has to report what it cannot hold, and decides what else it needs.
- QIF numbers that the model refuses: `xs:decimal` allows `.5`, `1.` and more than 40 digits in a length or an angle. `GDT.CHAR.MODEL.QIFMAP` has to decide between writing `0.5` (the text is then no longer exactly as authored) and refusing the document.
- QIF allows a third composite segment without a second. The model has a list of segments and cannot express the gap.
- The JSON validator of `fid-bus` is limited to a smaller nesting than the JSON reader; the limit of 8 compound levels is below both.
- Datum labels: QIF refers to a datum definition by id, and that definition holds the label. The model holds the label, an `xs:NMTOKEN` of at most 64 characters. Which labels a standard allows is not checked here.

## Children

_Leaf: none._
