---
id: RPT.CATALOG.IMPORT
title: Historical results import
level: 3
parent: RPT.CATALOG
kind: module
status: split
phase: P1b
size: L
owners: []
claimed_by:
satisfies: [REQ-RPT.CATALOG-005, REQ-RPT.CATALOG-006]
covers: []
depends_on: [IO.RES.TRANS.MODEL, IO.RES.CSV, IO.RES.AQDEF, IO.RES.QIFR, IO.REG.ROOTS, IO.REG.LIMITS, RPT.CATALOG.STORE, CORE.PRJ.CONT]
cli: [fid stats import-history]
mcp: [stats_import_history]
journal: [stats.import_history@1]
updated: 2026-12-22
---

# RPT.CATALOG.IMPORT: Historical results import

## Purpose

Brings years of results from earlier systems into the catalog: CSV (with a column map), Q-DAS AQDEF and QIF Statistics files are read by IO's results readers and stored as transcription records in the open project (D-115). IO owns parsing.

## Scope

**In:**
- Files of a folder or a list of files into the open project, in as many calls as their size needs
- Mapping of imported files to parts, revisions, runs and characteristics, preserving source characteristic IDs, timestamps and source-software name
- Duplicate-file detection by SHA-256
- Fail-closed behaviour and size limits

**Out** (and which node owns it instead):
- Parsing CSV, AQDEF and QIF files and creating transcription ResultRecords (`IO.RES`)
- Approved import roots and handles (`IO.REG`)

## Requirements

- **REQ-RPT.CATALOG.IMPORT-001** When the user imports historical results, the system shall store them as transcription records with basis `RESULTS_ONLY` in the open project, preserving the source file's characteristic IDs, timestamps and source-software name.
- **REQ-RPT.CATALOG.IMPORT-002** `stats.import_history@1` shall be side-effect class W2 and shall accept files only through approved import-root handles for agent principals.
- **REQ-RPT.CATALOG.IMPORT-003** If an import file is malformed or exceeds the configured size limit, then the import shall fail closed, report every faulty file with its first offending line or element, and journal nothing, unless the caller asks to leave faulty files out.
- **REQ-RPT.CATALOG.IMPORT-004** If a file with the same SHA-256 digest was already imported into the same project, then the system shall skip it and report it as a duplicate.
- **REQ-RPT.CATALOG.IMPORT-005** The imported results shall be part of the statistics of the project at once, and of the catalog on the next catalog command if the project is registered.

## Interfaces

- **Offers:** `stats.import_history@1` (W2).
- **Consumes:** results readers and transcription records (`IO.RES`), import roots (`IO.REG`), catalog registration (`RPT.CATALOG.STORE`), project model (`CORE.PRJ`).

## Decomposition hints

MAP (file to part, run and characteristic mapping), BATCH (multi-file import, duplicates and limits).

## Open questions

- Resolved by D-115: the open project takes the results. `RPT.CATALOG.IMPORT.MAP` plans a project layout of its own and is not used by the command.
- **Cross-domain:** the IO results readers (`IO.RES.CSV`, `IO.RES.AQDEF`, `IO.RES.QIFR`) are still open; `RPT.CATALOG.IMPORT.BATCH` assumes bounded readers returning transcription records with a first-error location.

## Children

| ID | Title | Satisfies | Covers |
|---|---|---|---|
| RPT.CATALOG.IMPORT.MAP | Mapping historical results into a historical-results project (leaf) | 001 | none |
| RPT.CATALOG.IMPORT.BATCH | Historical import command, duplicates and limits (leaf) | 002 003 004 005 | none |
