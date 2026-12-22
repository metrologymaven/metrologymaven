---
id: IO.DMIS.OUT
title: DMIS output-file reader for measured results
level: 3
parent: IO.DMIS
kind: task
status: leaf
phase: P1a
size: M
owners: []
claimed_by:
satisfies: [REQ-IO.DMIS-003, REQ-IO.DMIS-006]
covers: []
depends_on: [IO.DMIS.PARSE.GDEF, IO.DMIS.PARSE.TREE]
uses_artifacts: [IO.CORP.MANIF]
side_effect: R1
determinism: D0
cli: []
mcp: []
journal: []
updated: 2026-12-22
---

# IO.DMIS.OUT: DMIS output-file reader

## Purpose

Turns a parsed DMIS output file (`.dmo`) into a typed list of reported feature actuals and tolerance results, exactly as written, plus the header facts the transcription importer needs (producing software if stated, units in force). It interprets nothing: values stay authored lexemes with the unit text in force at that statement, and status flags are passed through. `IO.RES.TRANS.DMIS` turns the rows into transcription records.

## Scope

**In:**
- Walking the `DmisTree` in order with a unit state (length and angle units from each `UNITS` statement)
- Feature actuals (`FA(label)=FEAT/...`): label, feature kind, actual values as lexemes, unit text
- Tolerance results (`TA(label)=TOL/...`): label, tolerance kind, the numbers as written, those of the matching `T(label)` definition in the same file if present, `INTOL`/`OUTOL` flag, datum labels, the feature actuals written directly before it, unit text
- Header facts: values of `DMISMN`, `DMISMD` and `FILNAM` as untrusted text [unverified: which of these name the producing software and version]
- QPIds present on output statements carried onto rows unchanged
- Read report: every statement not mapped (excluding pure bookkeeping), with line and statement class or `Unknown` keyword

**Out:**
- The `import.results_dmis@1` command and transcription records (`IO.RES.TRANS.DMIS`)
- Parsing (`IO.DMIS.PARSE`), program semantics (`IO.DMIS.PROG`)

## Requirements

- **REQ-IO.DMIS.OUT-001** When a DMIS output file is read, each reported feature actual and tolerance result shall be extracted with its label, numbers, unit and out-of-tolerance flag as written, with absent fields left empty rather than computed. The reader shall not say whether a number is a measured size or a deviation: no source that the project may cite settles it.
- **REQ-IO.DMIS.OUT-002** Numeric values shall keep their authored lexeme and the length or angle unit text in force at their statement.
- **REQ-IO.DMIS.OUT-003** QPIds present on output statements shall be carried onto the extracted rows unchanged.
- **REQ-IO.DMIS.OUT-004** Output statements the reader does not map shall be listed with line number and statement class (or `Unknown` keyword) in the read report.
- **REQ-IO.DMIS.OUT-005** Each tolerance row shall list the feature actuals that stand directly before it, after the tolerance results of other features, and for each datum label whether the file says which feature it is. That these features are the ones the tolerance is for is the habit of one known program and shall not be stated as a fact.
- **REQ-IO.DMIS.OUT-007** If a statement with a known keyword has a form that the grammar does not know, then the reader shall list it as unread and go on.
- **REQ-IO.DMIS.OUT-008** If a value stands before the first `UNITS` statement, then its row shall have no unit.
- **REQ-IO.DMIS.OUT-009** If a statement for units, a feature, a tolerance or a datum is not understood, then what earlier statements said about the same thing shall not count for later rows.
- **REQ-IO.DMIS.OUT-010** When `ENDFIL` or a further `DMISMN` is read, no unit, definition, datum or feature from before it shall count for later rows.
- **REQ-IO.DMIS.OUT-006** Header statement values shall be returned as untrusted text, and the reader shall not infer a software name from any other content.

## Acceptance criteria

- **AC-1** Given `fixtures/io/dmis/out/twelve_results.dmo` (project-written: header, units mm, 6 feature actuals, 12 tolerance results, 2 `OUTOL`), when read, then 6 feature rows and 12 tolerance rows are returned, 2 flagged out of tolerance, all values as lexemes with unit `MM`.
- **AC-2** Given `fixtures/io/dmis/out/units_switch.dmo` (units change from mm to inch midway), then rows after the switch carry unit `INCH` and values unchanged.
- **AC-3** Given `fixtures/io/dmis/out/qpids.dmo`, then each row carries its QPId exactly.
- **AC-4** Given `fixtures/io/dmis/out/with_unknown.dmo` (one vendor statement), then the read report lists it with its line and keyword and the other rows are returned.
- **AC-5** Given `F1` and `F2` before two tolerance results and `F3` before a third, then the first two rows list `F1` and `F2` and the third `F3`; a datum label without a `DATDEF` in the file is marked as unknown.
- **AC-7** Given a `TOL` statement of an unknown form and a value before `UNITS`, then the first is listed as unread with its line and the second has no unit.
- **AC-6** Given every `accept` output-file entry of `corpus/dmis.toml`, then row counts match the manifest.

## Design

- **Registry commands:** none (library; the command is `import.results_dmis@1` in `IO.RES.TRANS.DMIS`).
- **Data structures:** `DmisOutput { header: HeaderFacts { dmismn?, dmismd?, filnam?: Untrusted }, features: Vec<FeatRow>, tolerances: Vec<TolRow>, report: ReadReport }`; `FeatRow { label, kind, values: Vec<Lexeme>, unit: UnitText, qpid?, line }`; `TolRow { label, kind, values: Vec<Lexeme>, words, defined: Option<Definition { values, words, line, unit }>, flag, datums: Vec<(Label, Option<Label>)>, before: Vec<Label>, unit?, line }`.
- **Algorithm:** single pass; definitions `T(label)` remembered in a `BTreeMap` to supply nominal and limits to later `TA(label)`; unit state updated on `UNITS`.
- **Errors:** none beyond parse errors; unmapped items are report entries.
- **Determinism:** D0.
- **Performance budget:** 10^5 rows in < 1 s [unverified until measured].
- **Crate:** `fid-io-dmis`.

## Test fixtures

Project-written output files under `fixtures/io/dmis/out/` (CC-BY-4.0); output-file entries in `corpus/dmis.toml` (`IO.CORP.MANIF`), including files exported from incumbents by volunteers with permission [unverified].

## Build prompt

> In crate `fid-io-dmis`, implement `read_dmis_output(&DmisTree) -> DmisOutput`: walk statements in order with a unit state; extract feature actuals (label, kind, lexeme values, unit text, line) and tolerance results (label, kind, values, the values of a same-file `T(label)` definition if present, INTOL/OUTOL flag, datum labels, the feature actuals directly before, unit text, line), never computing or interpreting a field; return header statement values as untrusted text; list unmapped statements with line and class or keyword. CONSTITUTION §8: no panic, no unwrap; BTreeMap only. Tests AC-1..AC-6.

## Open questions

- Two forms of real files end the reading of the whole file, with the line: an angle written with colons under `ANGDMS`, and a datum label of two datums with a hyphen. Both belong to the lexer (`IO.DMIS.LEX`).
- Labels are compared as written; whether `T(d1)` and `TA(D1)` are the same is `[unverified]`.
- Which header statements carry the producing software's name and version [unverified; shared with `IO.RES.TRANS.DMIS`].
- QPIds (REQ-003, AC-3) wait for `IO.DMIS.PARSE.GDEF-004`: the form of the statements that carry them is not confirmed.
- Whether the number of a size or distance result is the measured size or its deviation from nominal is open. A search on 2026-12-22 found no public text or file. NIST IR 6012 and 6252 describe an interpreter that writes output files but show none. PC-DMIS writes the features directly before their tolerance results, according to its help pages. A file of a real CMM would settle both. `[unverified]`
- Resolved in level-3 review: the single command is `import.results_dmis@1` in `IO.RES.TRANS.DMIS`; this leaf is a library.

## Children

_Leaf: none._
