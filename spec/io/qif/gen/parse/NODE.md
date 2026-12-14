---
id: IO.QIF.GEN.PARSE
title: XSD parser into the Schema IR
level: 4
parent: IO.QIF.GEN
kind: task
status: leaf
phase: P0
size: M
owners: []
claimed_by:
satisfies: [REQ-IO.QIF.GEN-004]
covers: []
depends_on: [IO.QIF.GEN.PIN, IO.QIF.XML.PARSE, IO.REG.LIMITS]
side_effect: R1
determinism: D0
cli: []
mcp: []
journal: []
built_in: [fid-qif-gen]
built_pr: 457
updated: 2026-12-13
---

# IO.QIF.GEN.PARSE: XSD parser into the Schema IR

## Purpose

Reads the verified XSD bytes from `IO.QIF.GEN.PIN` into a raw Schema IR that names every construct the QIF 3.0 schema set uses, with its source file and line. It refuses constructs it cannot represent instead of guessing, so the emitters downstream never see a silent gap.

## Scope

**In:**
- Bounded XML reading of XSD files (no DTD, no external entities)
- IR nodes for: complex and simple types; `sequence`, `choice`, `all` with occurrence bounds; the wildcard `any`; groups and attribute groups; element and attribute declarations and references; substitution groups and abstract heads; `extension` and `restriction`; facets (enumeration, pattern, length, min/max, totalDigits, fractionDigits, whiteSpace); `list` and `union`; `key`, `keyref`, `unique` with selector and field XPaths kept as strings; `annotation/documentation` text; default and fixed values
- Resolution of `include` and `import` through `PinnedSet` only
- Source positions (file, line, column) on every IR node

**Out:**
- Flattening, naming of anonymous types and validation tables (`IO.QIF.GEN.FLAT`)
- Emitting code or schemas (`IO.QIF.GEN.RUST`, `IO.QIF.GEN.JSCHEMA`)

## Requirements

- **REQ-IO.QIF.GEN.PARSE-001** The parser shall produce a raw IR in which every top-level and nested declaration of the pinned set appears exactly once, with its source file, line and column.
- **REQ-IO.QIF.GEN.PARSE-002** If an XSD element or attribute in the `xs` namespace is not in the supported construct list, then the parser shall fail with `xsd_construct_unsupported` naming the construct, file and line.
- **REQ-IO.QIF.GEN.PARSE-003** The parser shall resolve `include` and `import` only through `PinnedSet` and shall process each pinned file at most once, whatever the include graph.
- **REQ-IO.QIF.GEN.PARSE-004** If a type, element, group or attribute reference names no declaration in the pinned set, then the parser shall fail with `xsd_unresolved_ref` naming the reference and its position, except as REQ-IO.QIF.GEN.PARSE-007 allows.
- **REQ-IO.QIF.GEN.PARSE-005** The parser shall read XSD files under `IO.REG.LIMITS` with DTDs and external entities disabled, and shall fail with `xml_forbidden_construct` if one is present.
- **REQ-IO.QIF.GEN.PARSE-006** The raw IR shall keep declaration order as it appears in the files, and file order shall follow the sorted manifest order, so two runs on the same set give an equal IR.
- **REQ-IO.QIF.GEN.PARSE-007** Where the manifest lists an imported schema as external, the parser shall read nothing of that schema and accept only its listed types, only as the type of an element, keeping each by name and marking it external in the IR.

## Acceptance criteria

- **AC-1** Given `fixtures/io/qif/gen/parse/constructs.xsd` (one instance of every supported construct), when parsed, then the IR contains one node per declaration and a golden JSON dump of the IR equals `constructs.ir.json`.
- **AC-2** (error path) Given `fixtures/io/qif/gen/parse/redefine.xsd` using `xs:redefine`, then parsing fails `xsd_construct_unsupported` with file `redefine.xsd` and the line of the element.
- **AC-3** (error path) Given `fixtures/io/qif/gen/parse/dangling.xsd` referencing `type="q:Missing"`, then parsing fails `xsd_unresolved_ref`.
- **AC-4** Given `fixtures/io/qif/gen/parse/cycle/` where `a.xsd` includes `b.xsd` and `b.xsd` includes `a.xsd`, then each file is processed once and parsing succeeds.
- **AC-5** (error path) Given an XSD with a DOCTYPE, then parsing fails `xml_forbidden_construct`.
- **AC-6** Given the pinned DMSC QIF 3.0 set, when parsed, then parsing succeeds and the IR's declaration counts, at the top level and at every depth, equal the counts from an independent script over the same files (committed as `fixtures/io/qif/gen/parse/qif3-real-counts.json`).
- **AC-7** (error path) Given an import listed as external with one type, then that type is accepted as an element's type, and another type of that schema, or the listed type as a base, an attribute type, a list item type or a union member, fails `xsd_unresolved_ref`.

## Design

- **Registry commands:** none (build-time library).
- **Data structures:** `RawIr { files: Vec<FileId>, external_types: Vec<QName>, decls: Vec<Decl> }`; `Decl` enum (ComplexType, SimpleType, Element, Attribute, Group, AttributeGroup) with `Particle` trees, `Facet` list, `IdentityConstraint { kind, name, selector, fields, refer }`, `Annotation { text }`, `Pos { file, line, col }`. Names are `QName { ns, local }`. Maps are `BTreeMap`.
- **Algorithm:** pull-parse each file in manifest order with `fid-xml` (`IO.QIF.XML.PARSE`); build declarations; queue includes and imports through `PinnedSet::resolve`; after all files, resolve references in one pass and report the first unresolved one in source order.
- **Errors:** `xsd_construct_unsupported`, `xsd_unresolved_ref`, `xml_forbidden_construct`, `malformed{at}`, `limit_exceeded`.
- **Determinism:** D0.
- **Performance budget:** full QIF 3.0 set parsed in < 3 s [unverified until measured].
- **Crate:** `fid-qif-gen` (module `parse`).

## Test fixtures

Hand-written XSDs under `fixtures/io/qif/gen/parse/` (CC-BY-4.0); the pinned DMSC QIF 3.0 set (Boost Software License 1.0); `qif3-counts.json` (synthetic bundle) and `qif3-real-counts.json` (DMSC set), produced by the independent counting script `count_decls.py` next to them.

## Build prompt

> In crate `fid-qif-gen`, add module `parse`: read the verified XSD bytes from `pin::PinnedSet` with the shared `fid-xml` hardened pull reader (no DTD, no external entities; fail `xml_forbidden_construct`) under the `fid-io-reg` limit harness, and build a `RawIr` holding complex and simple types, particles (`sequence`, `choice`, `all` and the wildcard `any`, with min/max occurs), groups, attribute groups, element and attribute declarations and references, substitution groups, abstract heads, `extension`/`restriction`, facets, `list`/`union`, `key`/`keyref`/`unique` (selector and fields as strings), annotations, default and fixed values, each with file, line and column. Resolve includes and imports only through `PinnedSet::resolve`, each file once; do not read an import the manifest lists as external, and accept its listed types only as element types. Fail `xsd_construct_unsupported` for any other `xs:` construct and `xsd_unresolved_ref` for unresolved names. Keep source order; use BTreeMap only. CONSTITUTION §8: no panics, no unwrap, no `unsafe`. Tests AC-1..AC-7.

## Open questions

- None. Every declaration of the pinned DMSC set is in the IR (3,228 at the top level in 22 files). Not kept, because nothing downstream needs them: the documentation of the 22 files as a whole, their `version="3.0.0"` attribute, and which file includes which. `xs:anyAttribute`, `xs:redefine` and `xs:notation` do not occur in it and stay refused.

## Children

_Leaf: none._
