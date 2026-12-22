---
id: IO.CAD.PMI.READ
title: AP242 PMI entity graph extraction and semantic or graphic classification
level: 4
parent: IO.CAD.PMI
kind: task
status: leaf
phase: P1b
size: M
owners: []
claimed_by:
built_in: [fid-io-pmi]
built_pr: 597
satisfies: [REQ-IO.CAD.PMI-003, REQ-IO.CAD.PMI-004]
covers: []
depends_on: [IO.CAD.STEP.P21, IO.CAD.STEP.HDR]
side_effect: R1
determinism: D0
cli: []
mcp: []
journal: []
updated: 2026-12-22
---

# IO.CAD.PMI.READ: AP242 PMI entity graph extraction and classification

## Purpose

Walks a parsed AP242 file and extracts every PMI item into a neutral `PmiGraph`: semantic tolerances, dimensions, datum features, datums and datum systems with the shape aspects and faces they reference, and every presentation (graphic) item with its link to semantics, if any. It classifies each item as `semantic`, `graphic_only` or `unsupported` before any QIF mapping happens, so nothing can be dropped silently later.

## Scope

**In:**
- Semantic entities: `shape_aspect` and its subtypes, `geometric_tolerance` subtypes and the `_with_datum_reference`, `_with_modifiers`, `_with_defined_unit`, `_with_defined_area_unit` complex forms, `datum_feature`, `datum`, `datum_target`, `datum_system`, `datum_reference_compartment`, `datum_reference_element`, `dimensional_size`, `dimensional_location`, `dimensional_characteristic_representation`, `plus_minus_tolerance`, `tolerance_value`, `limits_and_fits` [unverified: complete entity list to confirm against CAx-IF recommended practices]
- Links: `item_identified_representation_usage` and `geometric_item_specific_usage` from shape aspects to faces and edges by entity number
- Presentation: annotation occurrences (tessellated and polyline) and `draughting_model_item_association` linking presentation to semantics
- Classification: `semantic` (supported construct), `graphic_only` (presentation with no semantic link), `unsupported` (semantic construct the reader does not model), each with entity number and type
- Tolerance and dimension values kept as authored lexemes with their unit context

**Out:**
- Mapping to QIF (`IO.CAD.PMI.TOL`, `.DIM`, `.DAT`)
- Rendering graphic PMI (VIZ)

## Requirements

- **REQ-IO.CAD.PMI.READ-001** Every PMI-related entity in the file shall appear in the `PmiGraph` exactly once with a classification of `semantic`, `graphic_only` or `unsupported`, its entity number and its entity type.
- **REQ-IO.CAD.PMI.READ-002** A presentation item with no association to a semantic item shall be classified `graphic_only` and shall carry no characteristic data.
- **REQ-IO.CAD.PMI.READ-003** A semantic item whose entity type or complex-entity combination is not in the reader's supported table shall be classified `unsupported` with its full entity-type list.
- **REQ-IO.CAD.PMI.READ-004** Each semantic item shall list the entity numbers of the faces and edges its shape aspects resolve to, and if a reference cannot be resolved, then the item shall carry `link_unresolved` with the dangling entity number.
- **REQ-IO.CAD.PMI.READ-005** Numeric tolerance and dimension values shall be carried as the authored lexeme from the file plus their unit: that of the representation context that assigns the unit entity, else the one that the unit entity itself defines.
- **REQ-IO.CAD.PMI.READ-006** The words and qualifiers in the representation of a dimension, and every other entry in it that is no value, shall be listed on the item with entity number, type and text; each value shall carry the name the file gives it.
- **REQ-IO.CAD.PMI.READ-007** A tolerance zone and its form shall be `semantic` items, and the zone shall refer to its tolerances and its form.
- **REQ-IO.CAD.PMI.READ-008** If a shape aspect of an item leads to no geometry (also through an empty list or through groups that hold only each other), or an identified item is neither a face nor an edge, then the item shall list its entity number in `link_gaps`.
- **REQ-IO.CAD.PMI.READ-009** Each qualifier of a value shall be listed on every item that has the value, whichever of the two ways of the schema ties it to the value.
- **REQ-IO.CAD.PMI.READ-010** A datum shall list the datum features and datum targets that establish it, and a datum target the shape aspects that a `FEATURE_FOR_DATUM_TARGET_RELATIONSHIP` gives it, as entity numbers in `defined_by`; a target shall have no geometry through any other relationship, and no feature that of a target.
- **REQ-IO.CAD.PMI.READ-012** Where a relationship described as `datum feature` runs from a datum feature to another shape aspect, the feature shall have the geometry of that aspect.
- **REQ-IO.CAD.PMI.READ-013** A relationship of a datum, a datum feature or a datum target that adds no geometry, or that has a name or a description, shall be listed on the item with both ends and its texts.
- **REQ-IO.CAD.PMI.READ-011** The sizes that the shape representation of a datum target has shall be values of the target with their names, its position and directions shall be listed with the authored digits and the unit of their context, and any other entry of that representation shall be a note.
- **REQ-IO.CAD.PMI.READ-014** The radius of each cylindrical or spherical face that a usage names shall be listed with the authored digits and the unit of the representation that the usage names, and the point and normal of each plane face likewise as numbers.
- **REQ-IO.CAD.PMI.READ-015** The unit entities that the header read by their factor alone (`IO.CAD.STEP.HDR`, REQ-006), and the contexts that assign one, shall be listed.
- **REQ-IO.CAD.PMI.READ-016** A projected zone, the definition and direction of a runout zone, an unequally disposed tolerance, a tolerance with a maximum value and a relationship between tolerances shall be `semantic` items, and the length units of the representations that the usages name shall be listed.
- **REQ-IO.CAD.PMI.READ-017** Every shape dimension representation, every qualification of a value, every type qualifier, and every value with a qualifier of its own or named as a limit or nominal value, that no item of the graph uses, shall be listed in `loose` with entity number, types, texts and numbers, so that a limit whose link is broken is not lost.
- **REQ-IO.CAD.PMI.READ-018** Each text that a property named `semantic text` (in any case, with or without spaces around it) ties to an entity shall be listed in `texts` under the number of that entity, and each shape aspect shall list in `members` the aspects whose geometry it has; a property whose text cannot be read shall be listed without one.
- **REQ-IO.CAD.PMI.READ-020** The whole text of a callout (`equivalent unicode string`) and the list of its datums (`datum references`) that a property named `pmi validation property` has shall be listed in `callouts` with the PMI items that it is about: the entity that the property names, or for a presentation item the items that this item presents; names are compared as in REQ-018, and a text about shape aspects only, unless it is a datum label, shall be a text of these aspects as well.
- **REQ-IO.CAD.PMI.READ-019** The product definition behind each product definition shape shall be listed, where the file names one.

## Acceptance criteria

- **AC-1** Given `fixtures/io/cad/pmi/read/flatness_semantic.stp` (one flatness tolerance on one face, with linked presentation), when read, then the graph has one `semantic` tolerance linked to the face's entity number, value lexeme `0.05`, unit mm, and its presentation is linked, not `graphic_only`.
- **AC-2** Given `fixtures/io/cad/pmi/read/graphic_only.stp` (polyline annotation with no semantics), then exactly one `graphic_only` item exists and no semantic item.
- **AC-3** Given `fixtures/io/cad/pmi/read/unknown_complex.stp` (a tolerance with an unmodelled complex-entity leaf), then one `unsupported` item lists all leaf types.
- **AC-4** Given `fixtures/io/cad/pmi/read/dangling_aspect.stp`, then the item carries `link_unresolved` with the dangling number.
- **AC-5** Given any fixture, the count of graph items equals the count of PMI-related entities found by an independent entity-type scan (completeness check).
- **AC-6** Given `fixtures/io/cad/pmi/occt/position_mmc_abc.stp`, whose tolerance value has a unit entity that no context lists, then the unit of the value is the one that entity defines, the zone and its form are `semantic`, and the zone refers to the tolerance.
- **AC-7** Given `fixtures/io/cad/pmi/occt/dim_modifiers.stp` and `dim_max.stp`, then the dimension representations list the texts `statistical`, `free state condition` and `maximum`; given `limits.stp`, then its three values have the names `nominal value`, `lower limit` and `upper limit`.
- **AC-8** Given a shape aspect without a usage or with an empty one, or a usage that names a point, then the dimension on it lists the aspect or the point in `link_gaps`; given a group whose members hold only each other, then the group lists itself; faces and edges of every kind are no gap.
- **AC-9** Given a value with a qualifier tied by either way, then every item with that value lists the qualifier.
- **AC-10** Given `fixtures/io/cad/pmi/read/datum_targets.stp` (a datum with a group of faces as its feature and two targets on other faces; a second datum whose feature has its face through another aspect), then the first datum lists the three in `defined_by`, the group has only its own faces, the second feature has the face of that aspect, and each target has its faces, sizes and position as the oracle of the fixtures has them; a group that has a target as a member gives it no faces and is listed in `relations`.
- **AC-11** Given a usage of a cylindrical and one of a spherical face, then `radii` has both radii as spelled, with the unit of the context; a face of another surface is not there; `planes` has the plane faces.
- **AC-12** (error path) Given `fixtures/io/cad/pmi/dim/dia_pm.stp` with a qualification that names no value of an item, a qualifier that nothing names, a shape dimension representation that no dimension names, or an upper limit that no representation lists, then `loose` has it once and names the entity it should belong to; given the files as they are, then `loose` is empty.
- **AC-14** Given a property `pmi validation property` on a tolerance, or on a presentation item that presents a dimension and its feature, then `callouts` has its text with these items; the same for `PMI Validation Property ` and `Equivalent Unicode String`; given one on a presentation of a shape aspect alone, then the aspect has the text in `texts`.
- **AC-13** Given a property `semantic text` with two descriptive items on a shape aspect, then `texts` has both under the aspect; given a group of two aspects, then its `members` are these two; given an `ORIENTED_FACE` of a cylindrical face, or a cylindrical surface as a complex instance, then `radii` has its radius.

## Design

- **Registry commands:** none (library; runs inside the CAD worker when PMI is requested).
- **Data structures:** `PmiGraph { items: BTreeMap<u64, PmiItem> }`; `PmiItem { entity: u64, types: Vec<EntityName>, class: Semantic|GraphicOnly|Unsupported, kind: Tolerance|Dimension|DatumFeature|Datum|DatumTarget|DatumSystem|Presentation, links: Vec<u64>, values: Vec<Lexeme>, unit_ctx: Option<u64>, raw: Vec<Param> }`.
- **Algorithm:** index instances by entity type; walk semantic roots; resolve shape aspects to geometry through usage entities; then mark presentations linked via associations; finally sweep all remaining PMI-typed instances into `unsupported` or `graphic_only`.
- **Errors:** `malformed` for structurally impossible references; everything else is a classification.
- **Determinism:** D0 (ascending entity numbers).
- **Performance budget:** 10^4 PMI items in < 1 s [unverified until measured].
- **Crate:** `fid-io-pmi`.

### Pinned at build (crate `fid-io-pmi`)

These pins were made when the leaf was built. Where one differs from the text above, the pin wins, and the reason is given.

- **API.** `read_pmi(&P21File, &StepHeaderInfo) -> Result<PmiGraph, PmiError>` and `read_pmi_with(.., &PmiOptions)` (deviation: a `Result`, because structurally impossible references are `malformed` and the walk is bounded). Bounds: `max_items` (1,000,000), `max_alloc_bytes` (1 GiB of tracked allocation: items, raw parameters, lists, values, indexes and transient visited sets, each charged a nominal cost at least its real size, asserted by a test) and `max_work` (20,000,000 steps; the largest NIST MBE PMI file needs less than a tenth). Exceeding one is `limit_exceeded` naming the bound. The walk is iterative; nothing panics.
- **Item.** `PmiItem { entity, types, class, kind, unsupported: Option<reason>, links, link_unresolved, link_gaps, refs, presented_by, values: Vec<PmiValue>, notes, raw }`. Deviations: `link_unresolved`, `refs` (the PMI items an item refers to) and `presented_by` are explicit lists; the unit context sits on each value (`PmiValue { measure, name, measure_type, lexeme, unit_entity, unit_ctx, unit }`), not once per item, because one tolerance can carry values in two units. `kind` adds `dimension_representation`, `plus_minus`, `tolerance_value`, `limits_and_fits`, `shape_aspect`, `datum_reference` and `unknown`, so every PMI-related entity has a kind.
- **Which instances are items.** An instance is an item when any part name is PMI-related. A presentation name is `DRAUGHTING_CALLOUT`, any `*_CALLOUT`, any `*ANNOTATION_OCCURRENCE`, or `ANNOTATION_*_OCCURRENCE`. A semantic name is any other name that is in the supported table, in a short extra list (`EXTERNALLY_DEFINED_DIMENSION_DEFINITION`, `APEX`, `CENTRE_OF_SYMMETRY`, `EXTENSION`, `GEOMETRIC_ALIGNMENT`, `GEOMETRIC_INTERSECTION`, `PARALLEL_OFFSET`, `PERPENDICULAR_TO`, `TANGENT`), ends in `SHAPE_ASPECT`, or has the word `TOLERANCE`, `DATUM` or `DIMENSIONAL` between underscores, except `DIMENSIONAL_EXPONENTS` [unverified: lists to confirm against the CAx-IF recommended practices]. Link entities (`*_USAGE`, the draughting-model item associations, `SHAPE_ASPECT_RELATIONSHIP`, measures, representations) are traversed, never items.
- **Supported table.** Kinds: the 15 geometric tolerance types and `GEOMETRIC_TOLERANCE` with its `_WITH_DATUM_REFERENCE`, `_WITH_MODIFIERS`, `_WITH_DEFINED_UNIT` and `_WITH_DEFINED_AREA_UNIT` forms (tolerance); `DIMENSIONAL_SIZE`, `DIMENSIONAL_LOCATION` (dimension); `DIMENSIONAL_CHARACTERISTIC_REPRESENTATION`; `PLUS_MINUS_TOLERANCE`; `TOLERANCE_VALUE`; `LIMITS_AND_FITS`; `SHAPE_ASPECT`, `COMPOSITE_SHAPE_ASPECT`, `COMPOSITE_GROUP_SHAPE_ASPECT`, `ALL_AROUND_SHAPE_ASPECT` (shape aspect); `DATUM_FEATURE`; `DATUM`; `DATUM_TARGET`; `DATUM_SYSTEM`; `DATUM_REFERENCE_COMPARTMENT`, `DATUM_REFERENCE_ELEMENT`, `GENERAL_DATUM_REFERENCE` (datum reference); `ANGULAR_SIZE`, `ANGULAR_LOCATION`, `DIRECTED_DIMENSIONAL_LOCATION`, `DIMENSIONAL_SIZE_WITH_DATUM_FEATURE` (dimension; the last is a datum feature as well and names itself as its feature) and `TOLERANCE_ZONE`, `TOLERANCE_ZONE_FORM` (tolerance zone), all added 2026-12-22. `PROJECTED_ZONE_DEFINITION`, `RUNOUT_ZONE_DEFINITION` and `RUNOUT_ZONE_ORIENTATION` (tolerance zone), `UNEQUALLY_DISPOSED_GEOMETRIC_TOLERANCE` and `GEOMETRIC_TOLERANCE_WITH_MAXIMUM_TOLERANCE` (tolerance) and `GEOMETRIC_TOLERANCE_RELATIONSHIP` (`tolerance_relation`) are supported for `IO.CAD.PMI.TOL`; `PmiGraph.body_units` has the units of REQ-016. `NON_UNIFORM_ZONE_DEFINITION` is a PMI name and stays `unsupported`; until this date it and the two of runout zones were not recognised as PMI, against REQ-001. A semantic instance is supported when every part name is in the table, the names agree on one kind (`shape_aspect` yields to any other), and it has at most one tolerance type. Otherwise it is `unsupported` with reason `type_not_supported`, `mixed_kinds` or `two_tolerance_types`, its full type list, and the kind its supported names agree on (else `unknown`). Presentation and semantic names in one instance: `unsupported`, `mixed_presentation`.
- **Attributes.** An attribute is read from the part that declares it in a complex instance, or from the only part of a simple one. A tolerance's toleranced aspect, a size dimension's aspect, a location dimension's two aspects, a usage's definition and identified items (one reference or a list), a relationship's two aspects, a measure's value and unit, a dimension representation's items and a linked callout's contents must have the right form, or the read fails `malformed` naming the instance.
- **Geometry (REQ-004).** For tolerances, dimensions, shape aspects, datum features, datums and datum targets, the reader walks from the item: the identified items of every non-association usage whose definition is the node go to `links`; a tolerance continues to its toleranced aspect, a dimension to its aspects, a composite aspect to the related side of its relationships, a datum to the relating side (its datum features). Each node is visited once. Undefined numbers met anywhere go to `link_unresolved`.
- **References and values (REQ-005).** Every reference in an item's parameters (depth-first, in order) goes to `link_unresolved` (undefined), `refs` (a PMI item) or, for supported items only, `values` (a measure with unit). A dimension representation's values are its representation's measure items. The lexeme is the authored real token, or the decimal form of an integer (the parser keeps no integer spelling). `unit_ctx` is the representation's context for those, else the lowest-numbered context whose unit assignment lists the measure's unit. The unit is that context's effective length unit or plane-angle unit (from `IO.CAD.STEP.HDR`). When no context assigns the unit entity, its own definition counts (2026-12-22: exporters write a unit entity for the values of tolerances alone), unless its conversion factor contradicts its name. `unresolved` is left for a unit that is undefined, of another kind or not known.
- **Notes (REQ-006, REQ-009, 2026-12-22).** `PmiItem.notes: Vec<PmiNote { entity, types, name, text, measure }>`: on dimension representations each descriptive item with its text, a compound item that has a name or no members, the representation itself if it has a name, and any other item with its types and no text; on every item with values, each qualifier of a value (`QUALIFIED_REPRESENTATION_ITEM` or `MEASURE_QUALIFICATION`) with its name or number format and the value it belongs to, and a `MEASURE_QUALIFICATION` itself when it has a name or a description (as `text`). A list of qualifiers that is none is `malformed`. `PmiValue` has `name`, the name of the representation item that carries it (none where it is empty or missing). All of it is untrusted text and is not interpreted here.
- **Gaps (REQ-008, 2026-12-22).** A face is an entity whose type name ends in `FACE`, or `FACE_SURFACE`; an edge one whose type name ends in `EDGE`, or `EDGE_CURVE`. Another identified item stays in `links` and is also in `link_gaps`. The identified items of a usage are one reference, a list, or a list typed `SET_REPRESENTATION_ITEM` or `LIST_REPRESENTATION_ITEM`, as exporters of CAD systems write it (NIST MBE PMI files).
- **Datums and targets (REQ-010, REQ-011, 2026-12-22).** `PmiItem` has `defined_by` (the relating sides of the relationships of a datum or a datum target) and `placements: Vec<PmiPlacement { entity, location, axis, ref_direction, unit_ctx, unit }>`. `PLACED_DATUM_TARGET_FEATURE` is a datum target and `DATUM_REFERENCE_MODIFIER_WITH_VALUE` a datum reference; `FEATURE_FOR_DATUM_TARGET_RELATIONSHIP` is a link entity like `SHAPE_ASPECT_RELATIONSHIP` and no item. `PmiPlacement` has its name; `PmiItem.relations` has the relationships of REQ-013; `PmiGraph.body_contexts` has the contexts of the representations whose items the usages name. The representation of a target is found through `PROPERTY_DEFINITION` (or `PRODUCT_DEFINITION_SHAPE`) and `SHAPE_DEFINITION_REPRESENTATION`, or the latter alone if it names the target; a representation tied by a plain `PROPERTY_DEFINITION_REPRESENTATION` (validation properties) is not read. A position that is not three numbers is a note. The description `datum feature` (REQ-012) was seen in three files of the NIST MBE PMI project [unverified: against the CAx-IF recommended practices]; a relationship of a datum feature with any other description adds no geometry unless the feature is a group.
- **Radii (REQ-014, 2026-12-22).** `PmiGraph.radii: BTreeMap<u64, PmiRadius { lexeme, unit }>` by face, from the surface that the face names (`CYLINDRICAL_SURFACE`, `SPHERICAL_SURFACE`); no geometry is computed. `PmiGraph.planes: BTreeMap<u64, PmiPlane { point, normal, unit }>` are binary numbers, because they serve a comparison only. `PmiGraph.guessed_units` has the entities of REQ-015.
- **Loose entities (REQ-017, 2026-12-22).** `PmiGraph.loose: Vec<PmiLoose { entity, what, types, text, of, values }>` by entity number. An entity is used if an item refers to it or has it among its values or notes; a qualification (`MEASURE_QUALIFICATION`) is used only if the value it names is a value of an item. What a representation of another kind has, such as that of a roughness, belongs there and is not listed. What a listed entity has below it is told with it and not listed again. A listed entity with attributes of the wrong form is listed without numbers; it does not refuse the file.
- **Texts (REQ-018, 2026-12-22).** `PmiGraph.texts: BTreeMap<u64, Vec<PmiText { entity, texts }>>`, from `PROPERTY_DEFINITION`, `PROPERTY_DEFINITION_REPRESENTATION` and the descriptive items of the representation. Members of compound items count. The files of the NIST MBE PMI project have 96 such properties [the name is that of their exporters, unverified: against the CAx-IF recommended practices]; some of them limit the tolerance they stand beside, such as `L1<#h>L2` or `EACH LINE ELEMENT`.
- **Callouts (REQ-020, 2026-12-22).** `PmiGraph.callouts: Vec<PmiCallout { entity, on, about, what, text }>` by entity number. The presentation item is named by a `CHARACTERIZED_ITEM_WITHIN_REPRESENTATION`; the items are the definitions of its associations, shape aspects included. Other entries of a validation property (counts, lengths, areas, centre points) check the transfer of the file and are not read. The names are those of the exporters of the NIST MBE PMI files [unverified: against the CAx-IF recommended practices].
- **Presentations (REQ-002).** A draughting-model item association whose definition is a characteristic links its presentation items (and, for a callout, the presentation items among its contents) to it: the presentation's `refs` and the item's `presented_by`. A linked presentation is `semantic`; an unlinked one is `graphic_only` with no links, refs or values (an association to an undefined definition leaves `link_unresolved` on it). An undefined presentation in an association goes to the definition's `link_unresolved`. A characteristic is a supported or unsupported semantic item whose kind is not `shape_aspect` or `unknown` and whose reason is not `mixed_presentation`; so a presentation associated only with a bare shape aspect (which may have its own usage to a face) stays `graphic_only` [unverified: against the CAx-IF recommended practices] (review of #597).
- **Fixtures.** `fixtures/io/cad/pmi/read/make_cases.py` (stdlib only) writes 7 invented `.stp` files and `expected.txt` from its own instance model and oracle, plus a separate top-level name scan of the emitted text for AC-5. That scan parses the text on its own but shares the oracle's name rules (`is_presentation_name`, `is_semantic_name`), so it checks that every instance those rules select reaches the graph, not the rules themselves. CI runs it with `--check`. Malformed and bound cases are hand-labelled in the tests. No third-party CAD files and no standards text (D-038).

## Test fixtures

Hand-written AP242 fragments under `fixtures/io/cad/pmi/read/` (CC-BY-4.0); NIST MBE PMI models through the corpus (see `IO.CAD.PMI.CMD`).

## Build prompt

> In crate `fid-io-pmi`, implement `read_pmi(&P21File, &StepHeaderInfo) -> PmiGraph`. Extract semantic PMI (shape aspects and subtypes, geometric tolerances incl. complex forms with datum reference, modifiers and defined units, datum features, datums, datum targets, datum systems and compartments, dimensional size and location with plus-minus, value and limits-and-fits tolerances), resolve shape-aspect links to face and edge entity numbers (`link_unresolved` if dangling), and collect presentation items with their semantic associations. Classify every PMI entity exactly once as `semantic`, `graphic_only` or `unsupported` (with full entity-type list). Keep numeric values as authored lexemes plus unit context. No standards or recommended-practice text in code; entity names only. CONSTITUTION §8: no panic, no unwrap; BTreeMap only. Tests AC-1..AC-5.

## Open questions

- Exact supported-entity table to be built from CAx-IF recommended practices [unverified: edition and licence of those documents; cite by title only].
- Performance budget (10^4 PMI items < 1 s) is not yet measured on reference hardware; a smoke test reads 10^4 items within the default bounds.
- Presentation items are not yet resolved to their draughting model or annotation plane; `IO.CAD.PMI.CMD` may need that for its report.

## Children

_Leaf: none._
