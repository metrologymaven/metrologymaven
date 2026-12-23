---
id: IO.CAD.PMI.DAT
title: Datums, datum targets and datum reference frames as proposals
level: 4
parent: IO.CAD.PMI
kind: task
status: leaf
phase: P1b
size: M
owners: []
claimed_by:
built_in: [fid-io-pmi]
satisfies: [REQ-IO.CAD.PMI-002, REQ-IO.CAD.PMI-004]
covers: []
depends_on: [IO.CAD.PMI.READ, IO.CAD.PMI.DIM, GDT.CHAR.MODEL.TYPES, GDT.DRF.DATUM]
side_effect: R1
determinism: D0
cli: []
mcp: []
journal: []
updated: 2026-12-22
---

# IO.CAD.PMI.DAT: Datums and datum reference frames as proposals

## Purpose

Takes the datums of a `PmiGraph` over into the types that GDT works with: labels with the faces and targets that establish them, and datum systems whose boxes keep order, common datums and modifiers as the file has them. What a modifier means is GDT's job. Everything stays a proposal: read from the file, not confirmed.

## Scope

**In:**
- Datum: label, datum features with their faces, datum targets
- Datum target: number, form, sizes, position and directions as authored
- Datum system: boxes in order, single and common datums, modifiers through a checked-in table
- Everything of these that cannot be taken over, by entity number and reason

**Out:**
- Tolerances that refer to a datum system (`IO.CAD.PMI.TOL`)
- Meaning and evaluation of datums (GDT)
- The measured feature that a datum is bound to, and the command that declares the datum (`IO.CAD.PMI.CMD` with `GDT.DRF.DATUM`)

## Requirements

- **REQ-IO.CAD.PMI.DAT-001** Every datum of the file shall be listed once with its label, its datum features, the faces of each feature, and the faces that the file ties to the datum itself, by entity number.
- **REQ-IO.CAD.PMI.DAT-002** Every datum system shall be listed once, with its boxes in the order of the file, the datums of each box, and the modifiers of each.
- **REQ-IO.CAD.PMI.DAT-003** If a modifier, a label or the form of a target has no row in the tables, something that a system or target refers to is undefined, or an instance has another number of attributes than its type, then the system, datum or target shall be reported `unsupported` with entity number and reason, and no part of a system shall be created.
- **REQ-IO.CAD.PMI.DAT-004** Sizes and positions of datum targets shall keep the digits and the unit of the file.
- **REQ-IO.CAD.PMI.DAT-005** The same graph and digest shall give the same IDs, which are those of `IO.CAD.PMI.DIM`.
- **REQ-IO.CAD.PMI.DAT-006** Where the datum reference of the characteristic model demands a member that the file does not state, the mapper shall name it in `asks` and make the reference only when the caller supplies it.
- **REQ-IO.CAD.PMI.DAT-007** Every datum feature, datum, datum target, datum system and datum reference of the graph shall be part of a listed datum or system or be reported `unsupported`; none shall be missing.
- **REQ-IO.CAD.PMI.DAT-008** If two datums have one label (also if one of them is unsupported), a datum has no feature or more than one, a feature belongs to two datums, a datum has a face of its own beside those of its feature, a feature or a target leads to no face with all or a part of it, a target has no position or lacks a size of its form, its position is in another context than the geometry of the part, a target of a datum is unsupported, two targets of a datum have one number, a size is not positive, a size or position has a unit that was read by its factor alone, or a system names a datum twice, then the result shall say so in `doubts` and keep what the file has.
- **REQ-IO.CAD.PMI.DAT-009** What the file says about a datum, target or system and the result has no member for shall be listed in `remarks`, with entity number and text.
- **REQ-IO.CAD.PMI.DAT-011** If two datums share a face, a datum and its feature or a system and its datum belong to different product definitions, as far as the file names them, or the length of a projected datum modifier is not positive or has a unit that was read by its factor alone, then `doubts` shall say so.
- **REQ-IO.CAD.PMI.DAT-012** If the file has a callout about a datum or its feature that is a datum label and another one than that of the datum, then `doubts` shall have `differs_from_callout` and the text shall be a remark.
- **REQ-IO.CAD.PMI.DAT-010** If the result would need more memory than the caller allows, then the mapper shall fail with `limit_exceeded` before it uses it.

## Acceptance criteria

- **AC-1** Given `fixtures/io/cad/pmi/dat/abc_drf.stp` (datums A, B, C on three faces; system A|B|C), when mapped, then three datums with one feature each on its face, and one system with the boxes A, B, C of ranks primary, secondary, tertiary.
- **AC-2** Given `fixtures/io/cad/pmi/dat/common_ab_mmb.stp` (first box A-B, each with the maximum material modifier; second box C), then the first reference is a compound of A and B, both with material `MAXIMUM`, the second a single datum with material `NONE`.
- **AC-3** Given `fixtures/io/cad/pmi/dat/targets.stp` (two point targets and a rectangular one of 10 x 5 mm on datum A), then the datum has the targets `A1`, `A2`, `A3` of kinds point, point, area, with sizes `10` and `5` mm and positions as authored.
- **AC-4** (error path) Given `fixtures/io/cad/pmi/dat/unknown_modifier.stp`, then the system is `unsupported` with its entity number, the entity and the name of the modifier, and no system is listed; the same for a modifier that the model has no member for.
- **AC-5** Mapping the same graph twice gives equal results; another digest gives other IDs.
- **AC-6** Given each modifier of the table on a single datum, then the reference has exactly the member of its row; given two modifiers for one member, then the system is `unsupported`.
- **AC-7** Given a system without an answer for the referenced component, then `asks` has `referenced_component` and references exist only through a call that supplies it.
- **AC-8** Given each fault of REQ-008 in a hand-made file, then its doubt is there and the value unchanged; given an undefined reference, a feature without a datum, a target of two datums, a reference outside a system or a datum type that the reader does not model, then it is `unsupported`, never missing; the same for one attribute more or less than the type has, in a simple or a complex instance.
- **AC-13** Given each fault of REQ-011, then its doubt: `face_of_two_datums`, `other_product`, `size_not_positive`, `unit_by_factor`.
- **AC-9** Given the parts of `fixtures/io/cad/pmi/occt/` with datums, which an independent program wrote, then datums, faces, boxes, modifiers and targets are those the case asked for, or what README.md there says the program made of them.
- **AC-10** (error path) Given 100 datums on one feature with 1000 faces and an allowance of 1 MiB, then `limit_exceeded`; the same for a box with long type names that many systems share.
- **AC-11** Given the 17 AP242 files of the NIST MBE PMI project in a local folder (not in the repository, D-038), then their datums and systems are those of `fixtures/io/cad/pmi/nist/expected-datums.txt`, which was compared with the drawings and indexes of NIST by hand.
- **AC-12** Given arbitrary bytes, then reading PMI and mapping dimensions and datums never panics, and every dimension and datum item is in a result (a fuzz target, and a test that changes the fixtures at many places).

## Design

- **Registry commands:** none (library, document-process side).
- **API:** `map_datums(&PmiGraph, &Digest) -> Result<DatMapOut, PmiError>` and `map_datums_with(.., &PmiOptions)`. `DatMapOut { file, state, interpretation, datums, systems, unsupported }`, each list ascending by entity number. `MappedDatum { entity, label: DatumLabel, faces, features: Vec<DatumFeature { entity, faces }>, targets: Vec<MappedTarget>, remarks, doubts }`. `MappedTarget { entity, target: DatumTargetRef, form, sizes, placement, faces, remarks, doubts }`. `MappedSystem { entity, boxes: Vec<DatumBox>, remarks, asks, doubts }` with `references(ReferencedComponent) -> Vec<DatumReference>`.
- **No `DatumDefinition`:** `GDT.DRF.DATUM` binds a datum to a measured feature of a plan and to its type. Neither is in the PMI of the file, so the command makes the definition once the feature exists.
- **Modifier table** (`interpretation: provisional`; only rows whose names correspond one to one). Maximum and least material requirement: `material`; any cross section, any longitudinal section: `section` ACS, ALS; point, line, plane: `reduced` PT, SL, PL; major, minor, pitch diameter: `diameter` MD, LD, PD; degree of freedom constraint x, y, z, u, v, w: `degrees_of_freedom`; basic: `simulator_size`; contacting feature, distance variable, translation: the member of that name; orientation: `constrain_orientation`; projected with a value: `projected`. Without a material modifier the member is `NONE`, which says only that the file has none.
- **No row, so `unsupported`:** free state (no member for one datum), and the values circular or cylindrical, spherical and distance (no one-to-one member).
- **Common datums:** each element keeps its own modifiers. Of the modifiers on the box as a whole only `reduced` has a member; any other is `unsupported` (`modifier_on_common_datum`), because to put it on every element would be an interpretation.
- **Target forms:** `point`; `line` with `target length`; `rectangle` with `target length` and `target width`; `circle` with `target diameter`; `area`, whose shape is that of its faces. A form other than `area` needs its sizes if it has a position; without a position it needs a face, edge or other identified item, and what is missing is a doubt. The position is the placement named `orientation` or not named; one of another name is a remark. The ID is the label and the number, and must be one of `GDT.DRF.DATUM`.
- **Faces of the datum itself:** four files of the NIST MBE PMI project tie the face to the datum and leave the feature without one. Then `feature_without_face` is no doubt, because the face is known; the faces stay apart, because the file says it so.
- **Errors:** `limit_exceeded` (REQ-010; type names and parts of instances count too, because results repeat them); everything else is an `unsupported` entry.
- **Determinism:** D0.
- **Performance budget:** 10^5 pairs of a datum and a face in < 1 s.
- **Crate:** `fid-io-pmi`, module `dat`.

## Test fixtures

Hand-written AP242 fixtures under `fixtures/io/cad/pmi/dat/` (CC-BY-4.0), made by `make_cases.py` there; parts of an independent exporter under `fixtures/io/cad/pmi/occt/`.

## Build prompt

> In crate `fid-io-pmi`, module `dat`, implement `map_datums` from `PmiGraph` as the Design says: datums with label, features and targets; systems with ordered boxes, common datums and modifiers through the checked-in table. Nothing is supplied that the file does not say. Any name without a row makes its datum, target or system `unsupported` with entity number; nothing is missing. Do not interpret modifiers. CONSTITUTION section 8: no panic, no unwrap; BTreeMap only. Tests AC-1..AC-12, with a fuzz target for the reader and both mappers.

## Open questions

- 2026-12-22: the target was changed from the QIF types to those of GDT, as for `IO.CAD.PMI.DIM`; the way to QIF is `GDT.CHAR.MODEL.QIFMAP`.
- The names of modifiers and target forms are those that an independent exporter and the files of the NIST MBE PMI project use [unverified: against the CAx-IF recommended practices].
- Modifier rows that are no one-to-one correspondence go to GDT and the DMT process (D-009) instead of being guessed here.
- The position of a target is taken to be in the coordinate system of the part. A representation with a context of its own is not transformed.
- `circular curve` as the form of a target (seen in files of NIST) has no kind in `GDT.DRF.DATUM`, whose line target is straight.

## Children

_Leaf: none._
