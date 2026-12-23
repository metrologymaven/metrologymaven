---
id: IO.CAD.PMI.TOL
title: Geometric tolerances to characteristics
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
depends_on: [IO.CAD.PMI.READ, IO.CAD.PMI.DIM, IO.CAD.PMI.DAT, GDT.CHAR.MODEL.TYPES]
side_effect: R1
determinism: D0
cli: []
mcp: []
journal: []
updated: 2026-12-22
---

# IO.CAD.PMI.TOL: Geometric tolerances to characteristics

## Purpose

Takes each geometric tolerance of a `PmiGraph` over as a characteristic of `GDT.CHAR.MODEL.TYPES` with its feature control frame: value as authored, zone, modifiers, the datum system of `IO.CAD.PMI.DAT`, and the toleranced faces. What the file does not say is asked for. Everything stays a proposal: read from the file, not confirmed.

## Scope

**In:**
- The tolerance types that the reader knows, each to one kind of characteristic
- Value, zone form, projected zone, displacement of an unequal zone, value per unit length or area, maximum value
- Modifiers through a checked-in table
- Composite frames: tolerances that the file ties as composite become the segments of one frame
- What cannot be taken over, by entity number and reason

**Out:**
- Dimensions (`IO.CAD.PMI.DIM`), datums and datum systems (`IO.CAD.PMI.DAT`)
- Meaning and evaluation (GDT); whether a frame is good practice (`GDT` lint)
- A tolerance on the whole part, such as the profile of a general note

## Requirements

- **REQ-IO.CAD.PMI.TOL-001** Every geometric tolerance of the graph shall be a segment of exactly one mapped tolerance, or be reported `unsupported` with entity number and reason.
- **REQ-IO.CAD.PMI.TOL-002** A tolerance shall refer to the datum system that the file names; if `IO.CAD.PMI.DAT` could not take that system over, then the tolerance shall be `unsupported` with cause `datum_system_unsupported`.
- **REQ-IO.CAD.PMI.TOL-003** Every value shall keep the digits and the unit of the file.
- **REQ-IO.CAD.PMI.TOL-004** If the type, a modifier, a zone form or a companion of a tolerance has no row in the tables, or two of them contradict each other, then the tolerance shall be `unsupported` with the missing name; the same if a toleranced aspect or a member of it is of a type that the reader does not model, or an instance has another number of attributes than its type.
- **REQ-IO.CAD.PMI.TOL-005** Tolerances of one kind and one set of faces that the file ties as `composite` (in any case, with or without spaces around it), once or several times, shall become the segments of one frame in the order of the file; if one of them is unsupported or the order is not clear, then all of them shall be `unsupported`.
- **REQ-IO.CAD.PMI.TOL-006** The displacement of an unequal zone shall be kept as authored, and its meaning (the part of the zone outside the material, or the shift of its middle) shall be named in `asks`, as shall the referenced component of datums; the characteristic shall be made only with the answers.
- **REQ-IO.CAD.PMI.TOL-007** If the file has no zone for a tolerance whose kind needs one, then the mapper shall take the zone that has no diameter sign and, where a toleranced face is a cylinder or a sphere, say so in `doubts`.
- **REQ-IO.CAD.PMI.TOL-008** If a value has another length unit than most values of the dimensions of the file (also if two units are equally frequent there), a unit at least a hundred times that of the geometry, or a unit read by its factor alone, is negative, is zero without a material modifier, a lower segment is larger than the one above, a kind that needs a datum has none, or the datum system has doubts, then `doubts` shall say so.
- **REQ-IO.CAD.PMI.TOL-015** If a tolerance is tied to another by a relationship with a name other than `composite`, then `doubts` of both shall have `relationship_unknown`.
- **REQ-IO.CAD.PMI.TOL-016** If a datum that a tolerance refers to, a feature or a target of it, or the datum system has a text of the drawing, then `doubts` of the tolerance shall have `text_at_datum`.
- **REQ-IO.CAD.PMI.TOL-017** If the maximum of a tolerance is below its value, the displacement of an unequal zone is larger than the zone, or two lengths of one frame have different units, then `doubts` shall have `maximum_below_tolerance`, `displacement_beyond_zone` or `units_differ`.
- **REQ-IO.CAD.PMI.TOL-018** If the file has the text of a callout or a list of datums about a tolerance (`IO.CAD.PMI.READ`, REQ-020), then it shall be compared with the tolerance as the Design says under Callouts: `doubts` shall have `differs_from_callout` if kind, value, sign, modifier or datum differs, and `callout_says_more` if it has anything that no tolerance it is about has; with either, the text shall be a remark.
- **REQ-IO.CAD.PMI.TOL-009** What the file says about a tolerance and the characteristic has no member for shall be listed in `remarks`, also what it says about the toleranced aspect, its members, the features of a toleranced dimension or datum, the zone, its boundaries and the relationships.
- **REQ-IO.CAD.PMI.TOL-012** If the file has a text at the tolerance or its feature, or at another aspect whose faces are all among the toleranced ones and that is no datum label, then `doubts` shall have `text_at_feature`, because the text can limit the tolerance; the same if the text cannot be read.
- **REQ-IO.CAD.PMI.TOL-013** If two mapped tolerances that are not tied as composite have one kind, one set of faces, one datum system with the same modifiers and the same free state, statistical, common zone, tangent plane, radial element and convexity modifiers, and neither is per unit, then `doubts` of both shall have `second_frame_alike`.
- **REQ-IO.CAD.PMI.TOL-010** Every zone, zone form, projected zone and relationship of tolerances that no tolerance uses shall be listed in `unused`.
- **REQ-IO.CAD.PMI.TOL-011** If the result would need more memory than the caller allows, then the mapper shall fail with `limit_exceeded` before it uses it.
- **REQ-IO.CAD.PMI.TOL-014** Every text of the file that is in no remark of a dimension, datum or tolerance shall be listed by `texts_left` with the entity it is tied to, also the text of a callout that was not found to agree with everything it is about, except one whose words another entry has (lists of datums are not listed); a line break that an exporter writes as the two characters `\n`, or as `/n` between spaces, shall be a line break.

## Acceptance criteria

- **AC-1** Given `fixtures/io/cad/pmi/tol/position_mmc_abc.stp` (position of diameter 0.1 at maximum material to A|B|C on a hole), when mapped, then one position with value `0.1` mm, a diametrical zone, material `MAXIMUM`, the datums A, B, C, and the face of the hole.
- **AC-2** Given `fixtures/io/cad/pmi/tol/profile_unequal.stp` (surface profile 0.4 with the displacement 0.1), then both values, `asks` has the meaning of the displacement, and each answer sets its own member of the frame.
- **AC-3** Given `fixtures/io/cad/pmi/tol/flatness_per_area.stp` (0.01 for each 25 x 20 mm), then a value per area with both sizes and no value for the whole; the same for a round and a square area, and for straightness per length.
- **AC-4** (error path) Given a modifier, zone form or type without a row, then the tolerance is `unsupported` with the name.
- **AC-5** (error path) Given a tolerance whose datum system is unsupported, then `datum_system_unsupported` and the system's entity.
- **AC-6** Given `fixtures/io/cad/pmi/tol/composite.stp` (position 0.5 to A|B|C over 0.2 to A), then one frame with two segments in this order; given a third tied to the second, then three; given another kind, other faces, a ring or two lower ones for one upper, then all are `unsupported`.
- **AC-7** Given each modifier of the table on a kind that has its member, then that member is set; on another kind the tolerance is `unsupported`.
- **AC-8** Given a position without a zone on a hole, then `no_diameter_sign`; on planes, then no such doubt; the same for a straightness.
- **AC-9** Given each fault of REQ-008, then its doubt, and the value unchanged; given 0.05 with the unit metre on a part in millimetres, then `unit_beyond_part`; given a tolerance in millimetres in a file whose dimensions are in inches, then `unit_not_of_dimensions`; given a part in millimetres with all PMI in inches, then neither.
- **AC-10** Given the parts of `fixtures/io/cad/pmi/occt/` with tolerances, then kind, value as written, zone, modifiers, datums and faces are those the case asked for, and `unit_beyond_part` marks the wrong unit that this exporter writes.
- **AC-11** Given the 17 AP242 files of the NIST MBE PMI project in a local folder (not in the repository, D-038), then their tolerances are those of `fixtures/io/cad/pmi/nist/expected-tolerances.txt`, which was compared with the drawings and indexes of NIST.
- **AC-12** Given changed fixtures and arbitrary bytes, then no panic, every tolerance is in a result, and every zone and relationship is in `unused` or names a tolerance.
- **AC-14** (error path) Given a toleranced aspect of a type that is not modelled (between, continuous, centre of symmetry, derived, or an unknown one), directly, in a group or behind a toleranced dimension or datum, then `unsupported` with the type; given names and descriptions on the aspect, a member, the zone or the relationship, boundaries of a projected or runout zone, or a member that is all around, then a remark for each.
- **AC-15** Given a `semantic text` on the toleranced aspect or a member, then a remark with the text and `text_at_feature`; the same on another aspect with the same faces or some of them, as `text_on_these_faces`; given a text on the whole part, a zone or a face, or on an aspect with more faces, then `texts_left` has it; given two positions of one hole to A|B|C that nothing ties, then `second_frame_alike` on both; given one of them to A only, a flatness beside one per unit area, or the two tied as composite, then not.
- **AC-17** Given a file whose dimensions are in inches except one in millimetres and whose tolerances are in millimetres, then `unit_not_of_dimensions` on every tolerance; the same for one dimension of each unit.
- **AC-18** Given the names ` Composite` and `composite `, then one frame; given another name, then `relationship_unknown` on both; given a text at the feature of datum C, then `text_at_datum` on a position to A|B|C and not on one to A|B; given each fault of REQ-017, then its doubt and the values unchanged.
- **AC-19** Given a callout with the same symbol, value, sign, modifiers and datums as the tolerance, tied to it or to its presentation, in one row or as the second of two, then no doubt; given one of them changed, then `differs_from_callout` and the text; given an additional word, symbol or row, then `callout_says_more`; the same for a dimension with its limits, a fit, a thread and a count.
- **AC-20** (error path) Given thousands of texts on one aspect, or long callouts beside long texts, then the reading and mapping end in seconds, with a result or `limit_exceeded`.
- **AC-16** Given 30,000 tolerances in one zone with 30,000 projections, then the mapping ends in less than 5 s in a release build, with a result or `limit_exceeded`.
- **AC-13** (error path) Given many tolerances on one large feature and a small allowance, then `limit_exceeded`.

## Design

- **Registry commands:** none (library, document-process side).
- **API:** `map_tolerances(&PmiGraph, &DatMapOut, &Digest) -> Result<TolMapOut, PmiError>` and `map_tolerances_with(.., &PmiOptions)`. `TolMapOut { file, state, interpretation, tolerances, unsupported, unused }`. `MappedTolerance { entity, id, kind, definition, segments: Vec<MappedSegment>, faces, remarks, asks, doubts }`, `MappedSegment { entity, segment: CompositeSegment, value, displacement, system }`, where `segment` has every member that the file states and no datums. `MappedTolerance::characteristic(&DatMapOut, &Answers) -> Result<Characteristic, ToleranceError>` puts in the datums and the answers; without a needed answer it fails with the question. The mapper tries it with every answer, so a refusal of the model is an `unsupported` entry and no surprise later.
- **Identity:** as `IO.CAD.PMI.DIM`, by the first segment.
- **Tables** (`interpretation: provisional`; names as an independent exporter and the files of the NIST MBE PMI project have them [unverified: against the CAx-IF recommended practices]).
  - Types: one row for each of the 15; roundness is `Circularity`.
  - Modifiers: maximum and least material requirement (`material`); reciprocity requirement beside one of them; free state, statistical tolerance, common zone (members of the definition); tangent plane, each radial element, not convex (members of the segment). Separate requirement is a remark, because a group for it can only be made where all tolerances are known. Any other is `unsupported`.
  - Zone forms: `cylindrical or circular`, `within a cylinder`, `within a circle`: diametrical. `spherical`, `within a sphere`: spherical. `between two equidistant surfaces`, `between two parallel planes`, `between two equidistant curves`: no diameter sign. `between two concentric circles`, `between two coaxial cylinders`: the zone of a kind whose frame has none; on any other kind `zone_not_for_this_tolerance`. On a kind whose frame has no zone the form is a remark.
  - The angle of a runout zone, for which the frame has no member, is a remark (`runout_direction`).
  - Relationships: `composite`, from the upper to the lower segment. A relationship of another name is a remark on both.
- **Per unit:** the value is that per unit and none is for the whole, because the file has one value. Straightness per length; flatness per area, whose circular size is a diameter. Any other kind is `unsupported`.
- **Callouts** (`interpretation: provisional`; the notation is that of the exporters of the NIST MBE PMI files [unverified: against the CAx-IF recommended practices]). A backslash and a letter part the text: `\w` fields, `\n` rows, `\u` stacked parts, `\x` blocks; a block begins with `FCF` (frame), `DIM`, `DTM` (datum label), `TXT` or `NOTE` (words) or `AAS` (all around).
  - A row of a frame is a symbol (first row; it may be missing), a value with its signs, and the datums. Compared are the symbol, the value, the diameter sign, the material condition, the projected length, the size of a unit, the displacement, the statistical, free state and tangent plane signs, and the datums with their order, common datums and material conditions. Reciprocity, common zone, not convex and the maximum are compared as well. Each tolerance needs a row that agrees, and each row a tolerance; the segments of a composite frame have to stand in their order, and each in one of the callouts of the frame, whichever segment the callout is tied to. What the data has and the callout lacks is a difference, also the mark of all around (or these words) where the frame itself has that extent, and any other modifier of a datum than a material condition. Each radial element and separate requirements are not compared, because drawings write them as words. Where a row has something unknown, its symbol and value are compared all the same.
  - Of a dimension each size is compared with what belongs to it: the sign in front of it, and the deviations, second limit or fit behind it. In a stacked callout several signs come first, then the sizes, then the deviations; they belong together in that order, and deviations that are fewer than the sizes belong to the last ones. Two deviations may have one sign, and a zero may stand without a sign or be missing (`0/-0.1`, `-0.1/-0.2`). Every dimension has to be a size of the text, and every size a dimension. A decimal comma, `+/-`, two limits below each other, a unit behind a number and a second size in brackets in the other of inch and millimetre are read. The sizes in a code of a thread are not. A nominal value may be rounded as in `IO.CAD.PMI.DIM` REQ-019; nothing else may. A sign of a diameter or radius has to be that of the dimension, and a depth is no diameter; brackets need a basic and parentheses a reference dimension. A basic or reference dimension that the callout shows without them is no difference, because exporters leave them out.
  - A count such as `4X` is not compared. Signs for the form of a hole (depth, counterbore, countersink) and a stroke between numbers are known and not compared, except that of a depth.
  - Words, unknown signs and codes such as those of a thread are `callout_says_more`, except words that the result has as a remark already.
  - If one of the items that a callout is about is unsupported, then a part that fits none of the others is no doubt; `texts_left` has the text.
- **Extent:** an aspect that is all around makes the extent of a profile `ALL_AROUND`; on another kind it is a remark.
- **Errors:** `limit_exceeded` (REQ-011); everything else is an `unsupported` entry.
- **Determinism:** D0.
- **Crate:** `fid-io-pmi`, module `tol`.

## Test fixtures

Hand-written AP242 fixtures under `fixtures/io/cad/pmi/tol/` (CC-BY-4.0), made by `make_cases.py` there; parts of an independent exporter under `fixtures/io/cad/pmi/occt/`.

## Build prompt

> In crate `fid-io-pmi`, module `tol`, implement `map_tolerances` from `PmiGraph` and `DatMapOut` as the Design says. Values keep the digits of the file. Nothing is supplied that the file does not say, except the zone without a diameter sign (REQ-007). Any name without a row makes the tolerance `unsupported`; nothing is missing. Do not interpret. CONSTITUTION section 8: no panic, no unwrap; BTreeMap only. Tests AC-1..AC-20; the fuzz target `pmi_map` covers this mapper too.

## Open questions

- 2026-12-22: the target was changed from the QIF types to the characteristic model of GDT, as for `IO.CAD.PMI.DIM`. An acceptance criterion with a value for the whole and one per area in one tolerance was dropped, because the file has one value for a tolerance.
- The displacement: the three unequal profiles of the NIST files have the number that stands after the U sign on the drawing. Whether other exporters write the shift of the middle there is not known, so it is asked for.
- The unit of most dimensions counts, because one corrected dimension would else silence the doubt for all tolerances. A file with a few tolerances in the unit of a few dimensions gets a doubt that is wrong; that is the smaller harm.
- One NIST file (`ftc_09`) has its dimensions in inches and all geometric tolerances with the inch numbers in millimetres, 25 times too small. The doubt `unit_not_of_dimensions` answers it. Four files have the geometry in millimetres and all PMI in inches, which is no fault.
- A straightness on a cylinder without a zone can be that of its lines, for which no sign is right. `no_diameter_sign` says only that the file does not tell the two apart.
- That a missing zone means no diameter sign is a reading of how exporters write files [unverified].

## Children

_Leaf: none._
